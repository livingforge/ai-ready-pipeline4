//! Explicit, atomic item addition/splitting/merging, with identity and evidence checks.
use super::*;

pub fn schema() -> Value {
    let reply = crate::semantic_contract::reply_schema();
    let fields = patch::reply_schema();
    let mut result = json!({"type":"object","additionalProperties":false,"required":["bases"],"oneOf":[{"required":["replacements","mapping"],"not":{"anyOf":[{"required":["edits"]},{"required":["defer"]}]}},{"required":["edits","mapping"],"not":{"anyOf":[{"required":["replacements"]},{"required":["defer"]}]}},{"required":["defer"],"not":{"anyOf":[{"required":["edits"]},{"required":["replacements"]},{"required":["mapping"]}]}}],"properties":{
        "bases":{"type":"object","additionalProperties":{"type":"string"}},
        "defer":{"type":"object","additionalProperties":false,"required":["reason","kind"],"properties":{"reason":{"type":"string","minLength":1},"kind":{"enum":["information_required","validator_support","unresolved"]}}},
        "replacements":{"type":"array","minItems":1,"items":{"$ref":"#/$defs/reply"}},
        "edits":{"type":"array","minItems":1,"items":{"type":"object","additionalProperties":false,"required":["document","add","remove","changes"],"properties":{
            "document":{"type":"string"},"add":{"type":"array","items":{"$ref":"#/$defs/item"}},
            "remove":{"type":"array","uniqueItems":true,"items":{"type":"string"}},
            "changes":fields["oneOf"][0]["properties"]["changes"],
            "modules":reply["properties"]["modules"],"exclusions":reply["properties"]["exclusions"],"open_issues":reply["properties"]["open_issues"]}}},
        "mapping":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["from","to","reason"],"properties":{
            "from":{"type":"array","uniqueItems":true,"items":{"type":"string"}},"to":{"type":"array","uniqueItems":true,"items":{"type":"string"}},"reason":{"type":"string","minLength":1}}}}
    },"$defs":reply["$defs"]});
    let mut embedded = reply;
    embedded.as_object_mut().unwrap().remove("$defs");
    embedded.as_object_mut().unwrap().remove("$schema");
    result["$defs"]["reply"] = embedded;
    result
}

impl Workflow {
    pub(super) fn restructure_task(&self, findings: &[Value]) -> Result<Option<Task>> {
        let structural = |v: &Value| {
            v["repair"]["action"] == "scoped_restructure"
                || v["finding"]["action"] == "scoped_restructure"
        };
        let unresolved = self.unresolved()?;
        // The diagnostics a restructuring deferred, looked up rather than compared with each.
        let deferred: foldhash::HashSet<String> = unresolved
            .iter()
            .filter(|entry| entry["code"] == "restructure_deferred")
            .map(|entry| crate::data::value_key(&entry["diagnostic"]))
            .collect();
        let eligible = |v: &Value| !deferred.contains(&crate::data::value_key(v));
        if !findings.iter().any(|v| structural(v) && eligible(v)) {
            return Ok(None);
        }
        let selected: Vec<_> = findings
            .iter()
            .filter(|v| structural(v) || v["code"] == "grouped_field_repairs")
            .filter(|v| eligible(v))
            .cloned()
            .collect();
        if selected.is_empty() {
            return Ok(None);
        }
        // Include affected documents and both directions of their relationship dependencies.
        let mut documents = BTreeSet::new();
        for finding in &selected {
            if let Some(doc) = finding["document"].as_str() {
                documents.insert(doc.to_owned());
            }
            for items in [&finding["repair"]["items"], &finding["finding"]["items"]] {
                for id in items
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Some((doc, _)) = id.rsplit_once('/') {
                        documents.insert(doc.to_owned());
                    }
                }
            }
        }
        let unscoped = selected.iter().any(|finding| {
            structural(finding)
                && finding["document"].is_null()
                && [&finding["repair"]["items"], &finding["finding"]["items"]]
                    .iter()
                    .all(|items| items.as_array().is_none_or(Vec::is_empty))
        });
        if documents.is_empty() || unscoped {
            documents.extend(obj(&self.state.replies)?.keys().cloned());
        }
        loop {
            let before = documents.clone();
            for (doc, digest) in obj(&self.state.replies)? {
                let reply = self.store.json(s(digest)?)?;
                for item in arr(&reply["items"])? {
                    for link in item["classification"]["requirements"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .chain(
                            item["classification"]["related"]
                                .as_array()
                                .into_iter()
                                .flatten(),
                        )
                    {
                        if let Some((other, _)) = s(link)?.rsplit_once('/') {
                            if before.contains(doc) {
                                documents.insert(other.to_owned());
                            }
                            if before.contains(other) {
                                documents.insert(doc.clone());
                            }
                        }
                    }
                    for evidence in arr(&item["evidence"])? {
                        let alias = evidence
                            .as_str()
                            .or_else(|| evidence["source"].as_str())
                            .unwrap_or("");
                        if let Some((other, _)) = alias.rsplit_once('/')
                            && before.contains(doc)
                        {
                            documents.insert(other.to_owned());
                        }
                    }
                }
            }
            if before == documents {
                break;
            }
        }
        if self.state.round >= self.state.max_rounds {
            return Ok(None);
        }
        let mut replies = Map::new();
        let mut packets = Map::new();
        let mut bases = Map::new();
        for (doc, digest) in obj(&self.state.replies)? {
            if !documents.contains(doc) {
                continue;
            }
            bases.insert(doc.clone(), digest.clone());
            replies.insert(doc.clone(), self.store.json(s(digest)?)?);
            packets.insert(doc.clone(), self.store.json(s(&self.state.packets[doc])?)?);
        }
        let scope = json!({"bases":bases,"replies":replies,"packets":packets,"findings":selected});
        let text = format!(
            "{}\n{}\nReply schema: {}",
            instructions(),
            crate::semantic::PROMPT,
            schema()
        );
        Ok(Some(self.task(
            Stage::Restructure,
            text.as_bytes(),
            json!({"context":self.store.put_json(&scope)?,"bases":bases}),
        )?))
    }

    pub(super) fn restructure_candidate(&self, task: &Task, value: &Value) -> Result<Value> {
        ensure!(
            value["bases"] == task.bases
                && obj(&task.bases)?
                    .iter()
                    .all(|(doc, base)| self.state.replies[doc] == *base),
            "stale restructuring bases"
        );
        let mut next = self.state.replies.clone();
        if let Some(defer) = value.get("defer") {
            ensure!(
                !crate::data::blank(s(&defer["reason"])?),
                "deferral reason required"
            );
            return Ok(next);
        }
        let mut touched = BTreeSet::new();
        let mut replacements = value["replacements"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for edit in value["edits"].as_array().into_iter().flatten() {
            let doc = s(&edit["document"])?;
            ensure!(
                task.bases.get(doc).is_some(),
                "out-of-scope restructuring document"
            );
            let mut base = self.store.json(s(&task.bases[doc])?)?;
            let old_keys: BTreeSet<String> = arr(&base["items"])?
                .iter()
                .map(|i| s(&i["key"]).map(str::to_owned))
                .collect::<Result<_>>()?;
            let removed: BTreeSet<String> = arr(&edit["remove"])?
                .iter()
                .map(|i| s(i).map(str::to_owned))
                .collect::<Result<_>>()?;
            ensure!(removed.is_subset(&old_keys), "cannot remove unknown item");
            for item in arr(&edit["add"])? {
                ensure!(
                    !old_keys.contains(s(&item["key"])?),
                    "new item reuses an existing key; use changes to retain identity"
                );
            }
            base["items"]
                .as_array_mut()
                .unwrap()
                .extend(arr(&edit["add"])?.clone());
            let allowed: Vec<_> = old_keys.difference(&removed).cloned().collect();
            let scope = json!({"base":patch::fingerprint(&base),"allowed_keys":allowed});
            base = patch::apply(
                &base,
                &scope,
                &json!({"base":scope["base"],"changes":edit["changes"]}),
            )?;
            base["items"]
                .as_array_mut()
                .unwrap()
                .retain(|i| !removed.contains(i["key"].as_str().unwrap()));
            for field in ["modules", "exclusions", "open_issues"] {
                if let Some(value) = edit.get(field) {
                    base[field] = value.clone();
                }
            }
            replacements.push(base);
        }
        for reply in &replacements {
            let doc = s(&reply["document"])?;
            ensure!(
                task.bases.get(doc).is_some() && touched.insert(doc),
                "unknown or duplicate replacement document"
            );
            self.validate_reply(reply)?;
            next[doc] = json!(self.store.put_json(reply)?);
        }
        ensure!(next != self.state.replies, "restructure made no progress");
        let ids = |replies: &Value| -> Result<BTreeSet<String>> {
            let mut ids = BTreeSet::new();
            for (doc, digest) in obj(replies)? {
                for item in arr(&self.store.json(s(digest)?)?["items"])? {
                    ids.insert(format!("{doc}/{}", s(&item["key"])?));
                }
            }
            Ok(ids)
        };
        let old_ids = ids(&self.state.replies)?;
        let new_ids = ids(&next)?;
        let mut from = BTreeSet::new();
        let mut to = BTreeSet::new();
        for mapping in arr(&value["mapping"])? {
            ensure!(
                !crate::data::blank(s(&mapping["reason"])?),
                "identity mapping reason required"
            );
            ensure!(
                !arr(&mapping["from"])?.is_empty() || !arr(&mapping["to"])?.is_empty(),
                "empty identity mapping"
            );
            for id in arr(&mapping["from"])? {
                let id = s(id)?.to_owned();
                ensure!(
                    old_ids.contains(&id) && from.insert(id),
                    "unknown or duplicate predecessor"
                );
            }
            for id in arr(&mapping["to"])? {
                let id = s(id)?.to_owned();
                ensure!(
                    new_ids.contains(&id) && to.insert(id),
                    "unknown or duplicate successor"
                );
            }
        }
        ensure!(
            old_ids.difference(&new_ids).all(|id| from.contains(id))
                && new_ids.difference(&old_ids).all(|id| to.contains(id)),
            "every added/removed item needs explicit identity mapping"
        );
        let before = self.validate_replies(&self.state.replies)?;
        let after = self.validate_replies(&next)?;
        let missing = |issues: &Value| -> BTreeSet<(String, u64)> {
            issues
                .as_array()
                .unwrap()
                .iter()
                .filter(|i| i["code"] == "uncovered_text")
                .flat_map(|i| {
                    let source = i["source"].as_str().unwrap_or("").to_owned();
                    i["ranges"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(move |range| {
                            let source = source.clone();
                            (range[0].as_u64().unwrap()..range[1].as_u64().unwrap())
                                .map(move |position| (source.clone(), position))
                        })
                })
                .collect()
        };
        let old_missing = missing(&before);
        ensure!(
            missing(&after).is_subset(&old_missing),
            "restructure loses source coverage"
        );
        Ok(next)
    }
}

pub(super) fn instructions() -> &'static str {
    "Restructure claims only to address these findings. Return the supplied JSON schema. bases must copy all supplied references. Prefer sparse edits: each document entry has add (complete new items), remove (old local keys), changes (field patches for retained items), and optional complete modules/exclusions/open_issues. To defer without changing meaning, return only bases and defer: {kind: information_required|validator_support|unresolved, reason: a specific nonblank explanation}. Deferral remains unresolved and is not reissued while these bases stay unchanged. Do not echo unchanged items. Alternatively replacements contains complete replies for changed documents; never supply both edits and replacements. mapping explicitly relates old and new document/key IDs for every added or removed item; additions use empty from, deletions empty to with an evidence-based reason. Update all incoming relationships. Preserve every source claim, condition, exception, quantity and exclusion rationale. Never resolve a conflict by choosing an unsupported winner, weakening a condition, or hiding a quantity in text. Do not remove coverage. Review runs again after adoption."
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXTS: [&str; 2] = ["enabled", "visible"];

    fn item(key: &str, evidence: Value, text: &str) -> Value {
        json!({"key":key,"name":key,"section":"process","subject":"画面","property":key,
            "condition":{"basis":"unspecified"},"value":{"kind":"text","text":text},
            "statement":text,"evidence":evidence,
            "classification":{"category":"specification","module":"app","requirements":[],"related":[]}})
    }

    /// A run whose one document has two sources, stated by items `a` (s1)
    /// and `b` (s2).
    fn workflow(root: &Path) -> Workflow {
        let store = Store::open(root).unwrap();
        let sources: Vec<Value> = TEXTS
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let location = format!("/sheets/0/cells/{i}/value");
                json!({"id":hash(&crate::data::encoded(&json!(["doc", location]))),
                    "document":"doc","location":location,"text":text,
                    "context":{"sheet":"表","cell":format!("A{}", i + 1),"row":i + 1,"column":1,"number_format":"General"}})
            })
            .collect();
        let input = json!({"schema_version":1,"structure_requirements":{"doc":[]},
            "revisions":{"doc":"a".repeat(64)},"warnings":[],"sources":sources});
        let typed: crate::specifications::Input = serde_json::from_value(input.clone()).unwrap();
        let reply = json!({"packet":crate::semantic::packet(&typed, "doc").unwrap()["packet"],
            "document":"doc","modules":{"app":"Application"},"exclusions":[],"open_issues":[],
            "items":[item("a", json!(["s1"]), TEXTS[0]), item("b", json!(["s2"]), TEXTS[1])]});
        let state = WorkflowState {
            input: store.put_json(&input).unwrap(),
            replies: json!({"doc":store.put_json(&reply).unwrap()}),
            ..WorkflowState::test_state()
        };
        Workflow {
            store,
            state,
            validation_cache: Default::default(),
        }
    }

    fn task(flow: &Workflow) -> Task {
        serde_json::from_value(
            json!({"id":"restructure","stage":"restructure","state":"pending",
            "task":"unused","bases":flow.state.replies}),
        )
        .unwrap()
    }

    /// A reply editing the document with `add` and `remove`, under `mapping`.
    fn edit(flow: &Workflow, add: Value, remove: Value, mapping: Value) -> Value {
        json!({"bases":flow.state.replies,
            "edits":[{"document":"doc","add":add,"remove":remove,"changes":[]}],"mapping":mapping})
    }

    fn error(flow: &Workflow, value: &Value) -> String {
        format!(
            "{:#}",
            flow.restructure_candidate(&task(flow), value).unwrap_err()
        )
    }

    fn items(flow: &Workflow, replies: &Value) -> Vec<Value> {
        arr(&flow.store.json(s(&replies["doc"]).unwrap()).unwrap()["items"])
            .unwrap()
            .clone()
    }

    #[test]
    fn a_split_keeps_the_evidence_under_new_keys_named_by_its_mapping() {
        let temp = tempfile::tempdir().unwrap();
        let mut flow = workflow(temp.path());
        // Start from one item stating both sources.
        let mut base = flow
            .store
            .json(s(&flow.state.replies["doc"]).unwrap())
            .unwrap();
        base["items"] = json!([item("ab", json!(["s1", "s2"]), "enabled")]);
        flow.state.replies = json!({"doc":flow.store.put_json(&base).unwrap()});
        let reply = edit(
            &flow,
            json!([
                item("a", json!(["s1"]), TEXTS[0]),
                item("b", json!(["s2"]), TEXTS[1])
            ]),
            json!(["ab"]),
            json!([{"from":["doc/ab"],"to":["doc/a","doc/b"],"reason":"Two claims"}]),
        );
        let next = flow.restructure_candidate(&task(&flow), &reply).unwrap();
        let items = items(&flow, &next);
        let keys: Vec<&Value> = items.iter().map(|i| &i["key"]).collect();
        assert_eq!(keys, [&json!("a"), &json!("b")]);
        assert_eq!(items[0]["evidence"], json!(["s1"]));
        assert_eq!(items[1]["evidence"], json!(["s2"]));
    }

    #[test]
    fn a_merge_names_every_predecessor() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let add = json!([item("ab", json!(["s1", "s2"]), "enabled")]);
        let merged = |mapping: Value| edit(&flow, add.clone(), json!(["a", "b"]), mapping);
        let partial = merged(json!([{"from":["doc/a"],"to":["doc/ab"],"reason":"One claim"}]));
        assert!(
            error(&flow, &partial)
                .contains("every added/removed item needs explicit identity mapping")
        );
        let whole =
            merged(json!([{"from":["doc/a","doc/b"],"to":["doc/ab"],"reason":"One claim"}]));
        let next = flow.restructure_candidate(&task(&flow), &whole).unwrap();
        assert_eq!(items(&flow, &next).len(), 1);
    }

    /// A new item keeps no identity of a removed one: retaining it is a change.
    #[test]
    fn an_added_item_may_not_reuse_a_key_even_one_it_removes() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let reply = edit(
            &flow,
            json!([item("a", json!(["s1"]), TEXTS[0])]),
            json!(["a"]),
            json!([{"from":["doc/a"],"to":[],"reason":"Replaced"}]),
        );
        assert!(error(&flow, &reply).contains("reuses an existing key"));
    }

    #[test]
    fn removing_an_unknown_item_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let reply = edit(&flow, json!([]), json!(["missing"]), json!([]));
        assert!(error(&flow, &reply).contains("cannot remove unknown item"));
    }

    #[test]
    fn an_edit_of_a_document_outside_the_bases_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let mut reply = edit(&flow, json!([]), json!([]), json!([]));
        reply["edits"][0]["document"] = json!("other");
        assert!(error(&flow, &reply).contains("out-of-scope restructuring document"));
    }

    #[test]
    fn a_reply_to_bases_that_moved_on_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let mut flow = workflow(temp.path());
        let task = task(&flow);
        let reply = edit(&flow, json!([]), json!([]), json!([]));
        let mut other = reply.clone();
        other["bases"]["doc"] = json!("0".repeat(64));
        assert!(error(&flow, &other).contains("stale restructuring bases"));
        // The saved reply changed after the task was planned.
        let mut base = flow
            .store
            .json(s(&flow.state.replies["doc"]).unwrap())
            .unwrap();
        base["open_issues"] = json!(["changed"]);
        flow.state.replies = json!({"doc":flow.store.put_json(&base).unwrap()});
        let error = flow.restructure_candidate(&task, &reply).unwrap_err();
        assert!(format!("{error:#}").contains("stale restructuring bases"));
    }

    #[test]
    fn a_deferral_needs_a_reason_and_leaves_the_replies_as_they_are() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let defer = |reason: &str| json!({"bases":flow.state.replies,"defer":{"kind":"information_required","reason":reason}});
        assert!(error(&flow, &defer(" ")).contains("deferral reason required"));
        let next = flow
            .restructure_candidate(&task(&flow), &defer("The original is ambiguous"))
            .unwrap();
        assert_eq!(next, flow.state.replies);
    }

    #[test]
    fn identity_mappings_must_name_known_items_once_with_a_reason() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let add = json!([item("ab", json!(["s1", "s2"]), "enabled")]);
        for (mapping, message) in [
            (
                json!([{"from":["doc/a","doc/b"],"to":["doc/ab"],"reason":" "}]),
                "identity mapping reason required",
            ),
            (
                json!([{"from":["doc/a","doc/b"],"to":["doc/ab"],"reason":"Merged"},{"from":[],"to":[],"reason":"Nothing"}]),
                "empty identity mapping",
            ),
            (
                json!([{"from":["doc/a","doc/b","doc/c"],"to":["doc/ab"],"reason":"Merged"}]),
                "unknown or duplicate predecessor",
            ),
            (
                json!([{"from":["doc/a"],"to":["doc/ab"],"reason":"Merged"},{"from":["doc/a","doc/b"],"to":[],"reason":"Again"}]),
                "unknown or duplicate predecessor",
            ),
            (
                json!([{"from":["doc/a","doc/b"],"to":["doc/ab","doc/zz"],"reason":"Merged"}]),
                "unknown or duplicate successor",
            ),
        ] {
            let reply = edit(&flow, add.clone(), json!(["a", "b"]), mapping);
            assert!(error(&flow, &reply).contains(message), "{message}");
        }
    }

    /// Removing a claim with a mapping is still refused when its text is
    /// then stated by nothing.
    #[test]
    fn a_restructure_that_leaves_source_text_uncovered_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let reply = edit(
            &flow,
            json!([]),
            json!(["b"]),
            json!([{"from":["doc/b"],"to":[],"reason":"Duplicate"}]),
        );
        assert!(error(&flow, &reply).contains("restructure loses source coverage"));
    }

    #[test]
    fn a_restructure_that_changes_nothing_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let base = flow
            .store
            .json(s(&flow.state.replies["doc"]).unwrap())
            .unwrap();
        let reply = json!({"bases":flow.state.replies,"replacements":[base],"mapping":[]});
        assert!(error(&flow, &reply).contains("restructure made no progress"));
        let empty = edit(&flow, json!([]), json!([]), json!([]));
        assert!(error(&flow, &empty).contains("restructure made no progress"));
    }

    #[test]
    fn a_document_replaced_twice_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let mut base = flow
            .store
            .json(s(&flow.state.replies["doc"]).unwrap())
            .unwrap();
        base["open_issues"] = json!(["Which state is the default?"]);
        let reply =
            json!({"bases":flow.state.replies,"replacements":[base.clone(), base],"mapping":[]});
        assert!(error(&flow, &reply).contains("unknown or duplicate replacement document"));
    }

    #[test]
    fn a_restructure_reply_is_edits_replacements_or_a_deferral_alone() {
        let schema = schema();
        let valid = |value: Value| {
            crate::semantic_contract::errors(&schema, &value)
                .unwrap()
                .is_empty()
        };
        let edits = json!([{"document":"doc","add":[],"remove":["a"],"changes":[]}]);
        let defer = json!({"kind":"unresolved","reason":"Needs the author"});
        assert!(valid(json!({"bases":{},"edits":edits,"mapping":[]})));
        assert!(valid(json!({"bases":{},"defer":defer})));
        assert!(
            !valid(json!({"bases":{},"edits":edits})),
            "a mapping is required"
        );
        assert!(!valid(json!({"bases":{},"defer":defer,"mapping":[]})));
        assert!(!valid(
            json!({"bases":{},"edits":edits,"defer":defer,"mapping":[]})
        ));
        assert!(!valid(
            json!({"bases":{},"edits":edits,"replacements":[],"mapping":[]})
        ));
        assert!(
            !valid(json!({"edits":edits,"mapping":[]})),
            "bases are required"
        );
    }

    /// Documents `a`, `b` and `c` with one item each, `b/y` related to `a/x`.
    fn linked(root: &Path) -> Workflow {
        let store = Store::open(root).unwrap();
        let mut replies = Map::new();
        let mut packets = Map::new();
        for (document, key, related) in [
            ("a", "x", vec![]),
            ("b", "y", vec!["a/x"]),
            ("c", "z", vec![]),
        ] {
            let reply = json!({"document":document,"items":[{"key":key,"evidence":["s1"],
                "classification":{"requirements":[],"related":related}}]});
            replies.insert(document.into(), json!(store.put_json(&reply).unwrap()));
            packets.insert(
                document.into(),
                json!(store.put_json(&json!({"document":document})).unwrap()),
            );
        }
        Workflow {
            store,
            state: WorkflowState {
                replies: Value::Object(replies),
                packets: Value::Object(packets),
                ..WorkflowState::test_state()
            },
            validation_cache: Default::default(),
        }
    }

    fn restructure(items: &[&str]) -> Value {
        json!({"code":"semantic_finding","finding":{"action":"scoped_restructure","items":items,"message":"Split"}})
    }

    fn scoped(flow: &Workflow, findings: &[Value]) -> Option<Vec<String>> {
        flow.restructure_task(findings)
            .unwrap()
            .map(|task| obj(&task.bases).unwrap().keys().cloned().collect())
    }

    #[test]
    fn a_restructure_scope_follows_links_into_and_out_of_its_documents() {
        let temp = tempfile::tempdir().unwrap();
        let flow = linked(temp.path());
        // b links to a: restructuring a may break b's link.
        assert_eq!(scoped(&flow, &[restructure(&["a/x"])]).unwrap(), ["a", "b"]);
        // and restructuring b needs the item it links to.
        assert_eq!(scoped(&flow, &[restructure(&["b/y"])]).unwrap(), ["a", "b"]);
        assert_eq!(scoped(&flow, &[restructure(&["c/z"])]).unwrap(), ["c"]);
        // A finding naming no document or item concerns every document.
        assert_eq!(scoped(&flow, &[restructure(&[])]).unwrap(), ["a", "b", "c"]);
        let task = flow
            .restructure_task(&[restructure(&["c/z"])])
            .unwrap()
            .unwrap();
        assert_eq!(task.stage, Stage::Restructure);
        let context = flow.store.json(task.context.as_deref().unwrap()).unwrap();
        assert_eq!(context["findings"], json!([restructure(&["c/z"])]));
        assert_eq!(context["replies"]["c"]["items"][0]["key"], "z");
    }

    #[test]
    fn no_restructure_task_without_an_eligible_structural_finding() {
        let temp = tempfile::tempdir().unwrap();
        let mut flow = linked(temp.path());
        let field = json!({"code":"semantic_finding","finding":{"action":"field_repair","items":["a/x"],"message":"Fix"}});
        assert!(
            flow.restructure_task(std::slice::from_ref(&field))
                .unwrap()
                .is_none()
        );
        // A deferred restructuring is not asked for again.
        let finding = restructure(&["a/x"]);
        flow.state.unresolved = json!(
            flow.store
                .put_json(&json!([{"code":"restructure_deferred","diagnostic":finding}]))
                .unwrap()
        );
        assert!(flow.restructure_task(&[finding, field]).unwrap().is_none());
        assert_eq!(scoped(&flow, &[restructure(&["c/z"])]).unwrap(), ["c"]);
        // Nor after the last round.
        flow.state.round = flow.state.max_rounds;
        assert!(
            flow.restructure_task(&[restructure(&["c/z"])])
                .unwrap()
                .is_none()
        );
    }
}
