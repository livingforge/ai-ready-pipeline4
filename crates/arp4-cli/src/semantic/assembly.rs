use super::*;

pub(super) fn span_in(input: spec::Indexed, value: &Value, rows: &[&Source]) -> Result<Value> {
    let alias = value
        .as_str()
        .or_else(|| value["source"].as_str())
        .context("evidence selector required")?;
    if let Some((document, reference)) = alias.rsplit_once('/') {
        ensure!(
            value.is_object(),
            "cross-document evidence requires an exact quote"
        );
        let mut value = value.clone();
        value["source"] = json!(reference);
        packet::span_from(&value, input.row_at(document)?)
    } else {
        span(value, rows)
    }
}

pub(crate) fn expand_item(input: spec::Indexed, item: &mut Value, rows: &[&Source]) -> Result<()> {
    let mut selectors = item["evidence"]
        .as_array()
        .context("item evidence array required")?
        .clone();
    for field in ["basis", "unit_basis", "semantics_basis"] {
        if let Some(selector) = item["value"].get(field) {
            selectors.push(selector.clone());
        }
    }
    if let Some(evidence) = item["condition"]["evidence"].as_array() {
        selectors.extend(evidence.iter().cloned());
    }
    if item["value"]["kind"] == "table" {
        for field in ["title", "description", "cells", "notes"] {
            let selected = item["value"][field]
                .as_array()
                .context("table part array required")?
                .clone();
            selectors.extend(selected.iter().cloned());
            item["value"][field] = json!(
                selected
                    .iter()
                    .map(|e| span_in(input, e, rows))
                    .collect::<Result<Vec<_>>>()?
            );
        }
    }
    let mut evidence = Vec::new();
    // The spans kept so far, so that a table's cells are not compared with each other.
    let mut kept = HashSet::default();
    for span in selectors
        .iter()
        .map(|e| span_in(input, e, rows))
        .collect::<Result<Vec<_>>>()?
    {
        if kept.insert(span.to_string()) {
            evidence.push(span);
        }
    }
    ensure!(!evidence.is_empty(), "item requires source evidence");
    item["evidence"] = json!(evidence);
    if matches!(
        item["condition"]["basis"].as_str(),
        Some("stated" | "composed")
    ) {
        let expanded = item["condition"]["evidence"]
            .as_array()
            .context("condition evidence required")?
            .iter()
            .map(|e| span_in(input, e, rows))
            .collect::<Result<Vec<_>>>()?;
        item["condition"]["evidence"] = json!(expanded);
    }
    for field in ["basis", "unit_basis", "semantics_basis"] {
        if let Some(selection) = item["value"].get(field) {
            item["value"][field] = span_in(input, selection, rows)?;
        }
    }
    if item.get("statement").is_none() {
        // Mechanical display only. Never invent a rationale or an omitted role/detail.
        let value: crate::specifications::AtomicValue =
            serde_json::from_value(item["value"].clone())?;
        let condition: crate::specifications::Condition =
            serde_json::from_value(item["condition"].clone())?;
        item["statement"] = json!(format!(
            "{} / {} / {} / {}",
            item["subject"].as_str().unwrap_or(""),
            item["property"].as_str().unwrap_or(""),
            condition.text(),
            value.display()
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub packet: String,
    pub document: String,
    pub modules: BTreeMap<String, String>,
    pub items: Vec<Value>,
    pub exclusions: Vec<Value>,
    pub open_issues: Vec<String>,
}

/// Creates temporary, namespaced item keys. Persistent IDs remain the assign-ids/registry job.
/// No audits, exclusions, conditions, classifications or acceptance tests are invented.
pub fn assemble(
    input: &Input,
    replies: Vec<Reply>,
    actor: &str,
) -> Result<(Model, Catalog, Value)> {
    ensure!(!crate::data::blank(actor), "actor required");
    assemble_in(spec::InputIndex::new(input)?.of(input), replies, actor)
}

/// [`assemble`] against an input already indexed.
pub(crate) fn assemble_in(
    input: spec::Indexed,
    replies: Vec<Reply>,
    actor: &str,
) -> Result<(Model, Catalog, Value)> {
    ensure!(!crate::data::blank(actor), "actor required");
    let mut documents = BTreeSet::new();
    let mut model = json!({"schema_version":1,"input_hash":input.hash(),"items":[],"exclusions":[],"audits":[],"decisions":[]});
    let mut catalog = Catalog {
        actor: actor.into(),
        reason: "Classification supplied with semantic extraction".into(),
        modules: BTreeMap::new(),
        open_issues: vec![],
        open_issue_documents: BTreeMap::new(),
        entries: BTreeMap::new(),
    };
    let mut plan = json!({"reviewer":actor,"items":{},"retire":{}});
    let mut replies = replies;
    replies.sort_by(|a, b| a.document.cmp(&b.document));
    for reply in replies {
        ensure!(
            documents.insert(reply.document.clone()),
            "duplicate document reply"
        );
        ensure!(
            packet_in(input, &reply.document)?["packet"] == reply.packet,
            "stale or mismatched semantic packet"
        );
        let rows = input.rows(&reply.document)?;
        for (module, name) in reply.modules {
            ensure!(
                !module.is_empty()
                    && module
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                    && !name.trim().is_empty(),
                "invalid module"
            );
            if let Some(old) = catalog.modules.insert(module, name.clone()) {
                ensure!(old == name, "inconsistent module names");
            }
        }
        for issue in reply.open_issues {
            // An issue is listed once, when its documents are first recorded.
            match catalog.open_issue_documents.entry(issue.clone()) {
                std::collections::btree_map::Entry::Occupied(mut documents) => {
                    documents.get_mut().insert(reply.document.clone());
                }
                std::collections::btree_map::Entry::Vacant(documents) => {
                    documents.insert(BTreeSet::from([reply.document.clone()]));
                    catalog.open_issues.push(issue);
                }
            }
        }
        for mut item in reply.items {
            let object = item
                .as_object_mut()
                .context("semantic item must be object")?;
            let key = object.remove("key").context("item key required")?;
            let key = key.as_str().context("key must be string")?;
            ensure!(
                !key.is_empty()
                    && key
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
                "invalid local item key"
            );
            let id = format!("{}/{key}", reply.document);
            let classification = object
                .remove("classification")
                .context("classification required")?;
            let mut classification: Classification = serde_json::from_value(classification)?;
            ensure!(
                catalog.modules.contains_key(&classification.module)
                    && classification
                        .reason
                        .as_ref()
                        .is_none_or(|r| !crate::data::blank(r)),
                "known classification module and nonempty reason (when supplied) required"
            );
            // Cross-document relationships are deferred to the global semantic review.
            let qualify = |keys: &mut Vec<String>| {
                for key in keys {
                    if !key.contains('/') {
                        *key = format!("{}/{key}", reply.document);
                    }
                }
            };
            qualify(&mut classification.requirements);
            qualify(&mut classification.related);
            ensure!(
                !object.contains_key("id")
                    && !object.contains_key("kind")
                    && !object.contains_key("requirements"),
                "ID/kind/requirements are generated from key/classification"
            );
            object.insert("id".into(), json!(id));
            object.insert(
                "kind".into(),
                serde_json::to_value(&classification.category)?,
            );
            object.insert("requirements".into(), json!(classification.requirements));
            ensure!(
                catalog.entries.insert(id.clone(), classification).is_none(),
                "duplicate item key"
            );
            plan["items"][&id] = json!({"action":"new","reason":"Initial semantic extraction; no prior identity asserted"});
            expand_item(input, &mut item, &rows)?;
            model["items"].as_array_mut().unwrap().push(item);
        }
        for mut exclusion in reply.exclusions {
            exclusion["evidence"] = span(&exclusion["evidence"], &rows)?;
            model["exclusions"].as_array_mut().unwrap().push(exclusion);
        }
    }
    ensure!(
        documents
            == input
                .input
                .sources
                .iter()
                .map(|s| s.document.clone())
                .collect(),
        "one reply per input document required; missing replies are not exclusions"
    );
    for classification in catalog.entries.values() {
        for id in classification
            .requirements
            .iter()
            .chain(&classification.related)
        {
            ensure!(
                catalog.entries.contains_key(id),
                "unknown item relationship: {id}"
            );
        }
        for id in &classification.requirements {
            ensure!(
                catalog.entries[id].category == crate::registry::Category::Requirement,
                "requirements must reference requirement category"
            );
        }
    }
    let model: Model = serde_json::from_value(model)?;
    input.check(&model)?; // Structural validity only; missing review/coverage stay blocked.
    Ok((model, catalog, plan))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An input holding `documents`, each with its source texts in order.
    fn input(documents: &[(&str, &[&str])]) -> Input {
        let mut sources = Vec::new();
        for (document, texts) in documents {
            for (i, text) in texts.iter().enumerate() {
                let location = format!("/sheets/0/cells/{i}/value");
                sources.push(json!({"id":hash(&encoded(&json!([document, location]))),
                    "document":document,"location":location,"text":text,
                    "context":{"sheet":"表","cell":format!("A{}", i + 1),"row":i + 1,"column":1,"number_format":"General"}}));
            }
        }
        let names: Vec<&str> = documents.iter().map(|(document, _)| *document).collect();
        serde_json::from_value(json!({"schema_version":1,
            "structure_requirements":names.iter().map(|d| (d.to_string(), json!([]))).collect::<serde_json::Map<_,_>>(),
            "revisions":names.iter().map(|d| (d.to_string(), json!("a".repeat(64)))).collect::<serde_json::Map<_,_>>(),
            "warnings":[],"sources":sources}))
        .unwrap()
    }

    /// A specification item stating the whole text of source `alias`.
    fn item(key: &str, alias: &str, text: &str) -> Value {
        json!({"key":key,"name":key,"section":"process","subject":"画面","property":key,
            "condition":{"basis":"unspecified"},"value":{"kind":"text","text":text},
            "statement":text,"evidence":[alias],
            "classification":{"category":"specification","module":"app","requirements":[],"related":[]}})
    }

    fn reply(input: &Input, document: &str, items: Vec<Value>) -> Value {
        json!({"packet":packet(input, document).unwrap()["packet"],"document":document,
            "modules":{"app":"Application"},"items":items,"exclusions":[],"open_issues":[]})
    }

    fn replies(values: &[Value]) -> Vec<Reply> {
        values
            .iter()
            .map(|v| serde_json::from_value(v.clone()).unwrap())
            .collect()
    }

    fn error(input: &Input, values: &[Value]) -> String {
        format!(
            "{:#}",
            assemble(input, replies(values), "author").unwrap_err()
        )
    }

    fn two_documents() -> Input {
        input(&[("a", &["enabled"]), ("b", &["visible"])])
    }

    #[test]
    fn replies_are_assembled_in_document_order_whatever_order_they_arrive_in() {
        let input = two_documents();
        let a = reply(&input, "a", vec![item("x", "s1", "enabled")]);
        let b = reply(&input, "b", vec![item("x", "s1", "visible")]);
        let (model, catalog, plan) = assemble(&input, replies(&[b, a]), "author").unwrap();
        let ids: Vec<&str> = model.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["a/x", "b/x"]);
        assert_eq!(catalog.entries.keys().collect::<Vec<_>>(), ["a/x", "b/x"]);
        // The same local key in two documents names two items.
        assert_eq!(model.items[0].evidence[0].source, input.sources[0].id);
        assert_eq!(model.items[1].evidence[0].source, input.sources[1].id);
        for id in ["a/x", "b/x"] {
            assert_eq!(plan["items"][id]["action"], "new");
        }
        assert_eq!(plan["retire"], json!({}));
    }

    #[test]
    fn a_second_reply_for_one_document_is_refused() {
        let input = two_documents();
        let a = reply(&input, "a", vec![item("x", "s1", "enabled")]);
        let b = reply(&input, "b", vec![item("x", "s1", "visible")]);
        assert!(error(&input, &[a.clone(), b, a]).contains("duplicate document reply"));
    }

    /// Leaving a document out is not a way to exclude its text.
    #[test]
    fn a_document_without_a_reply_is_refused() {
        let input = two_documents();
        let a = reply(&input, "a", vec![item("x", "s1", "enabled")]);
        assert!(error(&input, &[a]).contains("one reply per input document required"));
    }

    #[test]
    fn a_reply_to_a_packet_the_input_no_longer_gives_is_refused() {
        let input = two_documents();
        let mut a = reply(&input, "a", vec![item("x", "s1", "enabled")]);
        let b = reply(&input, "b", vec![item("x", "s1", "visible")]);
        // The packet of another document is not this document's.
        a["packet"] = b["packet"].clone();
        assert!(error(&input, &[a, b]).contains("stale or mismatched semantic packet"));
    }

    #[test]
    fn a_module_slug_must_be_lowercase_and_named() {
        let input = input(&[("a", &["enabled"])]);
        for (slug, name) in [("App", "Application"), ("", "Application"), ("app", " ")] {
            let mut a = reply(&input, "a", vec![]);
            a["modules"] = json!({ slug: name });
            assert!(error(&input, &[a]).contains("invalid module"), "{slug}");
        }
    }

    #[test]
    fn two_documents_may_share_a_module_only_under_one_name() {
        let input = two_documents();
        let a = reply(&input, "a", vec![item("x", "s1", "enabled")]);
        let mut b = reply(&input, "b", vec![item("x", "s1", "visible")]);
        assert!(assemble(&input, replies(&[a.clone(), b.clone()]), "author").is_ok());
        b["modules"]["app"] = json!("Another application");
        assert!(error(&input, &[a, b]).contains("inconsistent module names"));
    }

    #[test]
    fn an_item_must_name_a_module_its_replies_declare() {
        let input = input(&[("a", &["enabled"])]);
        let mut x = item("x", "s1", "enabled");
        x["classification"]["module"] = json!("unknown");
        assert!(
            error(&input, &[reply(&input, "a", vec![x])]).contains("known classification module")
        );
    }

    #[test]
    fn a_local_key_is_letters_digits_hyphens_and_underscores() {
        let input = input(&[("a", &["enabled"])]);
        for key in ["", "a/x", "a x", "鍵"] {
            let x = item(key, "s1", "enabled");
            assert!(
                error(&input, &[reply(&input, "a", vec![x])]).contains("invalid local item key"),
                "{key}"
            );
        }
        let x = item("Ok_key-1", "s1", "enabled");
        assert!(assemble(&input, replies(&[reply(&input, "a", vec![x])]), "author").is_ok());
    }

    #[test]
    fn a_key_given_twice_in_one_document_is_refused() {
        let input = input(&[("a", &["enabled", "visible"])]);
        let a = reply(
            &input,
            "a",
            vec![item("x", "s1", "enabled"), item("x", "s2", "visible")],
        );
        assert!(error(&input, &[a]).contains("duplicate item key"));
    }

    /// The ID and kind come from the key and classification, so an item
    /// supplying its own could disagree with them.
    #[test]
    fn an_item_may_not_supply_its_own_id_kind_or_requirements() {
        let input = input(&[("a", &["enabled"])]);
        for field in ["id", "kind", "requirements"] {
            let mut x = item("x", "s1", "enabled");
            x[field] = json!("a/x");
            assert!(
                error(&input, &[reply(&input, "a", vec![x])]).contains("generated from key"),
                "{field}"
            );
        }
    }

    #[test]
    fn local_relationships_are_qualified_by_their_document() {
        let input = input(&[("a", &["enabled", "visible"])]);
        let mut x = item("x", "s1", "enabled");
        x["classification"]["related"] = json!(["y"]);
        let (model, catalog, _) = assemble(
            &input,
            replies(&[reply(&input, "a", vec![x, item("y", "s2", "visible")])]),
            "author",
        )
        .unwrap();
        assert_eq!(catalog.entries["a/x"].related, ["a/y"]);
        assert_eq!(model.items.len(), 2);
    }

    #[test]
    fn a_relationship_to_an_unknown_item_is_refused() {
        let input = input(&[("a", &["enabled"])]);
        let mut x = item("x", "s1", "enabled");
        x["classification"]["related"] = json!(["missing"]);
        assert!(
            error(&input, &[reply(&input, "a", vec![x])])
                .contains("unknown item relationship: a/missing")
        );
    }

    #[test]
    fn a_requirement_link_must_name_a_requirement() {
        let input = input(&[("a", &["enabled", "visible"])]);
        let mut x = item("x", "s1", "enabled");
        x["classification"]["requirements"] = json!(["y"]);
        let y = item("y", "s2", "visible");
        assert!(
            error(&input, &[reply(&input, "a", vec![x.clone(), y.clone()])])
                .contains("requirements must reference requirement category")
        );
        let mut y = y;
        y["classification"]["category"] = json!("requirement");
        let (model, _, _) =
            assemble(&input, replies(&[reply(&input, "a", vec![x, y])]), "author").unwrap();
        assert_eq!(model.items[0].requirements, ["a/y"]);
    }

    #[test]
    fn an_open_issue_raised_by_two_documents_is_listed_once_for_both() {
        let input = two_documents();
        let mut a = reply(&input, "a", vec![item("x", "s1", "enabled")]);
        let mut b = reply(&input, "b", vec![item("x", "s1", "visible")]);
        a["open_issues"] = json!(["shared question", "only in a"]);
        b["open_issues"] = json!(["shared question"]);
        let (_, catalog, _) = assemble(&input, replies(&[b, a]), "author").unwrap();
        assert_eq!(catalog.open_issues, ["shared question", "only in a"]);
        assert_eq!(
            catalog.open_issue_documents["shared question"],
            BTreeSet::from(["a".to_owned(), "b".to_owned()])
        );
        assert_eq!(
            catalog.open_issue_documents["only in a"],
            BTreeSet::from(["a".to_owned()])
        );
    }

    #[test]
    fn a_blank_actor_is_refused() {
        let input = input(&[("a", &["enabled"])]);
        let a = reply(&input, "a", vec![item("x", "s1", "enabled")]);
        assert!(assemble(&input, replies(&[a]), " ").is_err());
    }

    #[test]
    fn evidence_in_another_document_needs_an_exact_quote() {
        let input = two_documents();
        let mut x = item("x", "s1", "enabled");
        x["evidence"] = json!(["s1", "b/s1"]);
        let b = reply(&input, "b", vec![item("y", "s1", "visible")]);
        assert!(
            error(&input, &[reply(&input, "a", vec![x.clone()]), b.clone()])
                .contains("cross-document evidence requires an exact quote")
        );
        x["evidence"] = json!(["s1", {"source":"b/s1","quote":"visible"}]);
        let (model, _, _) =
            assemble(&input, replies(&[reply(&input, "a", vec![x]), b]), "author").unwrap();
        let sources: Vec<&str> = model.items[0]
            .evidence
            .iter()
            .map(|span| span.source.as_str())
            .collect();
        assert_eq!(sources, [&input.sources[0].id, &input.sources[1].id]);
    }

    /// A selector given as evidence and again as a value's basis is one span.
    #[test]
    fn evidence_repeated_by_a_basis_is_kept_once_and_a_missing_statement_is_mechanical() {
        let input = input(&[("a", &["上限5回"])]);
        let mut x = item("x", "s1", "上限5回");
        x["value"] = json!({"kind":"quantity","amount":5,"unit":"回","comparison":"lte",
            "interpretation":{"kind":"canonical"},"semantics":"scalar","basis":"s1"});
        x["evidence"] = json!(["s1", "s1"]);
        x.as_object_mut().unwrap().remove("statement");
        let (model, _, _) =
            assemble(&input, replies(&[reply(&input, "a", vec![x])]), "author").unwrap();
        assert_eq!(model.items[0].evidence.len(), 1);
        assert_eq!(model.items[0].evidence[0].quote, "上限5回");
        assert!(
            model.items[0].statement.starts_with("画面 / x / "),
            "{}",
            model.items[0].statement
        );
    }

    #[test]
    fn an_item_without_any_evidence_is_refused() {
        let input = input(&[("a", &["enabled"])]);
        let mut x = item("x", "s1", "enabled");
        x["evidence"] = json!([]);
        assert!(error(&input, &[reply(&input, "a", vec![x])]).contains("requires source evidence"));
    }
}
