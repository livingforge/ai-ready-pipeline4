//! Originals moved to other document IDs, and the records citing them.
//!
//! A source's ID is the hash of its document's ID and its place in the
//! extraction, so a document moved to another ID has other source IDs. The
//! snapshots holding it are made again as a capture of the same extraction
//! at the new ID would make them, and the records citing them follow with
//! their approvals: the document, its version and every text they quote are
//! the same.
use super::*;

/// Where a document moved: its new ID and its original's project path.
pub struct Moved {
    pub to: String,
    pub path: String,
}

/// The registry `r` after the documents `moved`, by their earlier IDs, have
/// moved, as one revision by `actor` for `reason`: each snapshot holding one
/// of them is replaced by the same capture of it at its new ID, and the
/// records citing the snapshot cite the new one, the sources they quote by
/// their new IDs. A snapshot the judgments of an archive name stays as well,
/// as the record of what they were made on. None when no snapshot holds one
/// of the documents.
pub fn relocate(
    mut r: Registry,
    moved: &BTreeMap<String, Moved>,
    actor: &str,
    reason: &str,
) -> Result<Option<Registry>> {
    nonempty(actor)?;
    nonempty(reason)?;
    let parent = fingerprint(&r)?;
    // Each replaced snapshot by its key, the new one's key and contents.
    let mut replaced: BTreeMap<String, String> = BTreeMap::new();
    let mut added: BTreeMap<String, Value> = BTreeMap::new();
    // Each source of a moved document by its earlier ID: its new ID.
    let mut ids: BTreeMap<String, String> = BTreeMap::new();
    let mut documents: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in &r.inputs {
        let mut input = spec::Input::deserialize(value)?;
        let held: BTreeSet<&str> = input
            .revisions
            .keys()
            .map(String::as_str)
            .chain(input.sources.iter().map(|s| s.document.as_str()))
            .filter(|document| moved.contains_key(*document))
            .collect();
        if held.is_empty() {
            continue;
        }
        for target in moved.values() {
            ensure!(
                !input.revisions.contains_key(&target.to)
                    && input.sources.iter().all(|s| s.document != target.to),
                "the registry snapshot {key} already holds a document at {}; retire the records citing it before moving another document there",
                target.to
            );
        }
        for document in held {
            documents.insert(document.to_owned(), moved[document].to.clone());
        }
        relocate_input(&mut input, moved, key, &mut ids)?;
        let value = serde_json::to_value(&input)?;
        let new = hash(&encoded(&value));
        replaced.insert(key.clone(), new.clone());
        added.insert(new, value);
    }
    if replaced.is_empty() {
        return Ok(None);
    }
    let mut repointed = vec![];
    for (id, entry) in r.entries.iter_mut() {
        if !entry
            .evidence
            .iter()
            .any(|ev| replaced.contains_key(&ev.snapshot))
        {
            continue;
        }
        let mut value = serde_json::to_value(&*entry)?;
        for ev in value["evidence"].as_array_mut().into_iter().flatten() {
            if let Some(new) = ev["snapshot"].as_str().and_then(|key| replaced.get(key)) {
                ev["snapshot"] = json!(new);
            }
        }
        rename_spans(&mut value, &ids);
        *entry = serde_json::from_value(value)?;
        repointed.push(id.clone());
    }
    for (key, value) in added {
        r.manifest.evidence.insert(key.clone());
        r.inputs.insert(key, value);
    }
    r.manifest.revision += 1;
    r.manifest.parent = Some(parent.clone());
    r.manifest.last_change = ChangeRecord {
        revision: r.manifest.revision,
        parent: Some(parent),
        actor: actor.into(),
        reason: reason.into(),
        changed: vec![],
        impacted: vec![],
        approved: vec![],
        aliases: BTreeMap::new(),
        resolved_issues: BTreeMap::new(),
        repointed,
        moved_documents: documents,
    };
    refresh(&mut r)?;
    validate(&r)?;
    Ok(Some(r))
}

/// Makes the snapshot `input`, filed under `key`, the capture of its moved
/// documents at their new IDs, adding the new ID of each of their sources to
/// `ids`. Its sources stay in their order within each document, and the
/// documents in the order of their IDs, as capture gives them.
fn relocate_input(
    input: &mut spec::Input,
    moved: &BTreeMap<String, Moved>,
    key: &str,
    ids: &mut BTreeMap<String, String>,
) -> Result<()> {
    fn rename<T>(map: &mut BTreeMap<String, T>, moved: &BTreeMap<String, Moved>) {
        let held: Vec<String> = map
            .keys()
            .filter(|document| moved.contains_key(*document))
            .cloned()
            .collect();
        for document in held {
            let value = map.remove(&document).unwrap();
            map.insert(moved[&document].to.clone(), value);
        }
    }
    rename(&mut input.revisions, moved);
    rename(&mut input.structure_requirements, moved);
    rename(&mut input.merges, moved);
    rename(&mut input.structures, moved);
    for (document, structure) in input.structures.iter_mut() {
        if let Some(target) = moved.values().find(|target| &target.to == document) {
            crate::document_structure::relocate(structure, &target.to, &target.path);
        }
    }
    for warning in &mut input.warnings {
        for (document, target) in moved {
            if let Some(rest) = warning.strip_prefix(&format!("{document}: ")) {
                *warning = format!("{}: {rest}", target.to);
                break;
            }
        }
    }
    for source in &mut input.sources {
        let Some(target) = moved.get(&source.document) else {
            continue;
        };
        ensure!(
            source.id == hash(&encoded(&json!([source.document, source.location]))),
            "source {} of the registry snapshot {key} is not named by its document and place, so it cannot follow the move",
            source.id
        );
        let id = hash(&encoded(&json!([target.to, source.location])));
        ids.insert(source.id.clone(), id.clone());
        source.document = target.to.clone();
        source.id = id;
    }
    input.sources.sort_by(|a, b| a.document.cmp(&b.document));
    Ok(())
}

/// Names each source the spans in `value` quote by its new ID in `ids`. A
/// span is an object with the `source` it quotes and the `quote`.
fn rename_spans(value: &mut Value, ids: &BTreeMap<String, String>) {
    match value {
        Value::Object(members) => {
            if members.contains_key("quote")
                && let Some(new) = members
                    .get("source")
                    .and_then(Value::as_str)
                    .and_then(|source| ids.get(source))
            {
                members.insert("source".into(), json!(new));
            }
            for member in members.values_mut() {
                rename_spans(member, ids);
            }
        }
        Value::Array(items) => {
            for item in items {
                rename_spans(item, ids);
            }
        }
        _ => {}
    }
}

/// The records not retired that quote a source of one of `documents`, by
/// ID, with the documents each quotes.
pub fn citing(
    r: &Registry,
    documents: &BTreeSet<String>,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    // The sources of the documents in each snapshot, by ID.
    let mut snapshots: BTreeMap<&str, BTreeMap<String, String>> = BTreeMap::new();
    let mut citing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (id, entry) in &r.entries {
        if entry.status == Status::Retired {
            continue;
        }
        let quoted = cited(entry);
        for ev in &entry.evidence {
            let sources = match snapshots.entry(ev.snapshot.as_str()) {
                std::collections::btree_map::Entry::Occupied(held) => held.into_mut(),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    let input = r
                        .inputs
                        .get(&ev.snapshot)
                        .context("unknown evidence snapshot")?;
                    let mut held = BTreeMap::new();
                    for source in input["sources"].as_array().into_iter().flatten() {
                        if let (Some(source_id), Some(document)) =
                            (source["id"].as_str(), source["document"].as_str())
                            && documents.contains(document)
                        {
                            held.insert(source_id.to_owned(), document.to_owned());
                        }
                    }
                    slot.insert(held)
                }
            };
            for source in &quoted {
                if let Some(document) = sources.get(*source) {
                    citing
                        .entry(id.clone())
                        .or_default()
                        .insert(document.clone());
                }
            }
        }
    }
    Ok(citing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::{applied, capture, change, fixture, message, source_id};

    fn moves(from: &str, to: &str) -> BTreeMap<String, Moved> {
        BTreeMap::from([(
            from.to_owned(),
            Moved {
                to: to.into(),
                path: format!("docs/{to}.md"),
            },
        )])
    }

    /// The fixture's specification as a new record `key` quoting the source
    /// of `document` in the snapshot `snapshot`.
    fn quoting(r: &Registry, key: &str, document: &str, snapshot: &str) -> Value {
        let source = source_id(document, "/cell");
        let mut entry = serde_json::to_value(&r.entries["SPEC-000001"]).unwrap();
        entry["id"] = json!(key);
        entry["subject"] = json!(format!("バックアップ {key}"));
        entry["value"]["basis"]["source"] = json!(source);
        entry["evidence"][0]["snapshot"] = json!(snapshot);
        entry["evidence"][0]["span"]["source"] = json!(source);
        entry
    }

    /// `r` with the record `key` quoting `document` in the capture `input`.
    fn with_capture(r: Registry, key: &str, document: &str, input: Value) -> Registry {
        let input: spec::Input = serde_json::from_value(input).unwrap();
        let snapshot = hash(&bytes(&input).unwrap());
        let c = change(
            &r,
            json!({"entries":[quoting(&r, key, document, &snapshot)]}),
        );
        apply(r, c, vec![input]).unwrap()
    }

    /// One capture of `doc` and `other`, with a warning about each.
    fn shared() -> Value {
        let mut input = capture("doc");
        let other = capture("other");
        input["revisions"]["other"] = other["revisions"]["other"].clone();
        input["structure_requirements"]["other"] = json!([]);
        input["sources"]
            .as_array_mut()
            .unwrap()
            .push(other["sources"][0].clone());
        input["warnings"] = json!(["doc: note", "other: note", "docx: unrelated"]);
        input
    }

    #[test]
    fn records_citing_a_moved_document_cite_a_capture_of_it_at_its_new_id() {
        let mut spec = serde_json::to_value(&fixture().entries["SPEC-000001"]).unwrap();
        spec["acceptance"] = json!(["保管世代数を確認する"]);
        let r = applied(
            fixture(),
            json!({"entries":[spec],"approve":[{"id":"SPEC-000001","reason":"checked"}]}),
        );
        let initial = r.inputs.keys().next().unwrap().clone();
        let parent = fingerprint(&r).unwrap();
        let approval = serde_json::to_value(&r.entries["SPEC-000001"].approval).unwrap();
        let moved = relocate(r, &moves("doc", "moved"), "mover", "renamed the file")
            .unwrap()
            .unwrap();
        let change = &moved.manifest.last_change;
        assert_eq!(moved.manifest.revision, 3);
        assert_eq!(change.parent.as_deref(), Some(parent.as_str()));
        assert_eq!(
            (change.actor.as_str(), change.reason.as_str()),
            ("mover", "renamed the file")
        );
        assert_eq!(change.repointed, ["SPEC-000001"]);
        assert_eq!(
            change.moved_documents,
            BTreeMap::from([("doc".into(), "moved".into())])
        );
        assert!(change.changed.is_empty() && change.impacted.is_empty());

        let e = &moved.entries["SPEC-000001"];
        assert_eq!(e.status, Status::Approved);
        assert_eq!(serde_json::to_value(&e.approval).unwrap(), approval);
        let snapshot = &e.evidence[0].snapshot;
        assert_ne!(snapshot, &initial);
        let new = source_id("moved", "/cell");
        assert_eq!(e.evidence[0].span.source, new);
        let AtomicValue::Quantity { basis, .. } = &e.value else {
            panic!("a quantity")
        };
        assert_eq!(basis.as_ref().unwrap().source, new);

        let input = &moved.inputs[snapshot];
        assert_eq!(input["revisions"], json!({"moved":"b".repeat(64)}));
        assert_eq!(input["structure_requirements"], json!({"moved":[]}));
        assert_eq!(input["sources"][0]["document"], "moved");
        assert_eq!(input["sources"][0]["id"], json!(new));
        assert_eq!(input["sources"][0]["text"], "7世代");
        // The capture the judgments were made on stays as their record.
        assert!(moved.inputs.contains_key(&initial));
        assert_eq!(moved.inputs.len(), 2);
    }

    #[test]
    fn a_registry_holding_none_of_the_moved_documents_is_not_changed() {
        assert!(
            relocate(fixture(), &moves("elsewhere", "moved"), "mover", "renamed")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_move_needs_an_actor_and_a_reason() {
        assert!(
            message(relocate(fixture(), &moves("doc", "moved"), " ", "r"))
                .contains("empty required text")
        );
        assert!(
            message(relocate(fixture(), &moves("doc", "moved"), "a", ""))
                .contains("empty required text")
        );
    }

    #[test]
    fn records_citing_other_documents_keep_their_capture() {
        let r = with_capture(fixture(), "new:other", "other", capture("other"));
        let kept = serde_json::to_value(&r.entries["SPEC-000002"]).unwrap();
        let other = r.entries["SPEC-000002"].evidence[0].snapshot.clone();
        let moved = relocate(r, &moves("doc", "moved"), "mover", "renamed")
            .unwrap()
            .unwrap();
        assert_eq!(moved.manifest.last_change.repointed, ["SPEC-000001"]);
        assert_eq!(
            serde_json::to_value(&moved.entries["SPEC-000002"]).unwrap(),
            kept
        );
        assert!(moved.inputs.contains_key(&other));
    }

    /// In a capture of several documents only the sources of the moved one
    /// get new IDs; every record citing the capture follows it.
    #[test]
    fn in_a_shared_capture_only_the_moved_document_is_renamed() {
        let r = with_capture(fixture(), "new:doc", "doc", shared());
        let r = with_capture(r, "new:other", "other", shared());
        let moved = relocate(r, &moves("doc", "zz"), "mover", "renamed")
            .unwrap()
            .unwrap();
        assert_eq!(
            moved.manifest.last_change.repointed,
            ["SPEC-000001", "SPEC-000002", "SPEC-000003"]
        );
        let doc = &moved.entries["SPEC-000002"].evidence[0];
        let other = &moved.entries["SPEC-000003"].evidence[0];
        assert_eq!(doc.snapshot, other.snapshot);
        assert_eq!(doc.span.source, source_id("zz", "/cell"));
        assert_eq!(other.span.source, source_id("other", "/cell"));
        let input = &moved.inputs[&doc.snapshot];
        // Capture orders the documents by their IDs.
        let documents: Vec<_> = input["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["document"].as_str().unwrap())
            .collect();
        assert_eq!(documents, ["other", "zz"]);
        assert_eq!(
            input["revisions"],
            json!({"other":"b".repeat(64),"zz":"b".repeat(64)})
        );
        assert_eq!(
            input["warnings"],
            json!(["zz: note", "other: note", "docx: unrelated"])
        );
    }

    #[test]
    fn a_move_onto_a_document_a_capture_already_holds_is_refused() {
        let r = with_capture(fixture(), "new:doc", "doc", shared());
        let error = message(relocate(r, &moves("doc", "other"), "mover", "renamed"));
        assert!(
            error.contains("already holds a document at other"),
            "{error}"
        );
    }

    /// A source ID that is not the hash of its document and place cannot be
    /// worked out again for the new ID, so the move is refused rather than
    /// guessed.
    #[test]
    fn a_source_not_named_by_its_document_and_place_cannot_follow_a_move() {
        let mut input = capture("other");
        input["sources"][0]["id"] = json!("a".repeat(64));
        let r = fixture();
        let parsed: spec::Input = serde_json::from_value(input).unwrap();
        let snapshot = hash(&bytes(&parsed).unwrap());
        let mut entry = quoting(&r, "new:odd", "other", &snapshot);
        entry["value"]["basis"]["source"] = json!("a".repeat(64));
        entry["evidence"][0]["span"]["source"] = json!("a".repeat(64));
        let c = change(&r, json!({"entries":[entry]}));
        let r = apply(r, c, vec![parsed]).unwrap();
        let error = message(relocate(r, &moves("other", "moved"), "mover", "renamed"));
        assert!(
            error.contains("is not named by its document and place"),
            "{error}"
        );
    }

    #[test]
    fn renaming_spans_changes_only_the_sources_of_quoting_spans_that_moved() {
        let ids = BTreeMap::from([("earlier".to_owned(), "later".to_owned())]);
        let mut value = json!({
            "evidence":[{"snapshot":"s","span":{"source":"earlier","start":0,"end":1,"quote":"x"}}],
            "value":{"basis":{"source":"earlier","quote":"x"},"cells":[{"source":"kept","quote":"y"}]},
            "reference":{"source":"earlier"},
        });
        rename_spans(&mut value, &ids);
        assert_eq!(value["evidence"][0]["span"]["source"], "later");
        assert_eq!(value["value"]["basis"]["source"], "later");
        assert_eq!(value["value"]["cells"][0]["source"], "kept");
        // An object without a quote is no span.
        assert_eq!(value["reference"]["source"], "earlier");
    }

    #[test]
    fn records_citing_a_document_are_found_by_the_sources_they_quote() {
        let r = with_capture(fixture(), "new:doc", "doc", shared());
        let r = with_capture(r, "new:other", "other", capture("other"));
        let documents = |names: &[&str]| names.iter().map(|s| s.to_string()).collect();
        let found = citing(&r, &documents(&["doc"])).unwrap();
        assert_eq!(
            found,
            BTreeMap::from([
                ("SPEC-000001".into(), documents(&["doc"])),
                ("SPEC-000002".into(), documents(&["doc"])),
            ])
        );
        // SPEC-000002's capture also holds `other`, but it quotes only `doc`.
        let found = citing(&r, &documents(&["other"])).unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), ["SPEC-000003"]);
        assert!(citing(&r, &documents(&["unknown"])).unwrap().is_empty());

        let r = applied(r, json!({"retire":["SPEC-000002"]}));
        let found = citing(&r, &documents(&["doc"])).unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), ["SPEC-000001"]);
    }

    #[test]
    fn finding_records_citing_a_document_refuses_a_snapshot_the_registry_lacks() {
        let mut r = fixture();
        r.entries.get_mut("SPEC-000001").unwrap().evidence[0].snapshot = "c".repeat(64);
        let error = message(citing(&r, &BTreeSet::from(["doc".to_owned()])));
        assert!(error.contains("unknown evidence snapshot"), "{error}");
    }
}
