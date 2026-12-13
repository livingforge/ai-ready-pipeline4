use arp4_cli::{
    data::{encoded, hash},
    documents::Store,
    extraction::Extraction,
    native_text,
    registry::{Entry, Registry},
    source_impact,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

fn extraction(text: &str) -> Extraction {
    Extraction::from_value(json!({"document_id":"doc","source":{"sha256":hash(text.as_bytes())},"sheets":[native_text::markdown(text).unwrap().to_value()]})).unwrap()
}
fn changes(a: &str, b: &str) -> Vec<Value> {
    source_impact::compare(&extraction(a), &extraction(b), None).unwrap()["changes"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn moved_text_is_distinguished_from_reordering_and_context_changes() {
    let a = "# A\n\nfirst\n\nsecond\n";
    let moved = changes(a, "\n\n# A\n\nfirst\n\nsecond\n");
    assert!(
        moved
            .iter()
            .all(|c| c["kind"] == "moved" && c["review_required"] == false)
    );
    assert_eq!(moved.len(), 3);
    let reordered = changes(a, "# A\n\nsecond\n\nfirst\n");
    assert_eq!(
        reordered
            .iter()
            .filter(|c| c["kind"] == "reordered")
            .count(),
        2
    );
    let context = changes(a, "# B\n\nfirst\n\nsecond\n");
    assert_eq!(
        context
            .iter()
            .filter(|c| c["kind"] == "context_changed")
            .count(),
        2
    );
    assert!(changes(a, a).is_empty());
}

#[test]
fn duplicate_text_and_multiple_edits_are_not_guessed() {
    let duplicated = changes("# A\n\nsame\n\nsame\n", "\n# A\n\nsame\n\nsame\n");
    let ambiguous = duplicated
        .iter()
        .find(|c| c["kind"] == "ambiguous")
        .unwrap();
    assert_eq!(ambiguous["correspondence"], "requires_confirmation");
    assert_eq!(ambiguous["before"].as_array().unwrap().len(), 2);
    let modified = changes("# A\n\nlimit 5\n", "# A\n\nlimit 3\n");
    assert_eq!(modified.len(), 1);
    assert_eq!(modified[0]["kind"], "modified_candidate");
    assert_eq!(modified[0]["review_required"], true);
    let unrelated = changes("# A\n\nx\n\ny\n", "# A\n\na\n\nb\n");
    assert!(unrelated.iter().any(|c| c["kind"] == "ambiguous"));
}

fn entry(id: &str, evidence: Value, requirements: Vec<&str>) -> Entry {
    serde_json::from_value(json!({"id":id,"name":id,"category":"specification","module":"test","status":"proposed","subject":id,"property":"rule","condition":{"basis":"unspecified"},"value":{"kind":"text","text":"rule"},"statement":"rule","acceptance":[],"requirements":requirements,"related":[],"evidence":evidence,"approval":null})).unwrap()
}

#[test]
#[ignore = "manual source evidence lookup performance measurement"]
fn measure_shared_snapshot_evidence() {
    use std::time::Instant;

    for count in [500, 2_000] {
        let before = extraction("body");
        let sources: Vec<_> = (0..count)
            .map(|index| json!({"id":hash(index.to_string().as_bytes()),"document":"doc"}))
            .collect();
        let input = json!({"revisions":{"doc":arp4_cli::extraction::hash(&before).unwrap()},"sources":sources});
        let snapshot = hash(&encoded(&input));
        let entries = sources.iter().enumerate().map(|(index, source)| {
            let id = format!("SPEC-{index:06}");
            let evidence = json!([{"snapshot":snapshot,"span":{"source":source["id"],"start":0,"end":1,"quote":"x"}}]);
            (id.clone(), entry(&id, evidence, vec![]))
        }).collect();
        let registry = Registry {
            manifest: serde_json::from_value(json!({"schema_version":1,"project":"bench","revision":1,"parent":null,"modules":{},"open_issues":[],"records":{},"evidence":[],"archives":{},"issued":[],"last_change":{"revision":1,"parent":null,"actor":"bench","reason":"bench","changed":[],"impacted":[],"approved":[],"aliases":{},"resolved_issues":{}}})).unwrap(),
            entries,
            inputs: BTreeMap::from([(snapshot, input)]),
            archives: BTreeMap::new(),
        };
        let mut durations = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            let report = source_impact::compare(&before, &before, Some(&registry)).unwrap();
            assert!(report["changes"].as_array().unwrap().is_empty());
            durations.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        durations.sort_by(f64::total_cmp);
        eprintln!(
            "shared_snapshot_evidence count={count} median_ms={:.3}",
            durations[2]
        );
    }
}

#[test]
#[ignore = "manual source impact performance measurement"]
fn measure_many_source_changes_and_dependencies() {
    use std::time::Instant;

    let mut before_cells = Vec::new();
    let mut after_cells = Vec::new();
    let mut sources = Vec::new();
    for section in 0..50 {
        for cell in 0..20 {
            let index = before_cells.len();
            let position =
                json!({"kind":"cell","headings":[format!("section-{section}")],"columns":[]});
            before_cells.push(json!({"value":format!("old-{section}-{cell}"),"type":"string","position":position,"address":format!("A{}",index+1)}));
            after_cells.push(json!({"value":format!("new-{section}-{cell}"),"type":"string","position":position,"address":format!("A{}",index+1)}));
            if cell == 0 {
                sources.push(hash(&encoded(&json!([
                    "doc",
                    format!("/sheets/0/cells/{index}/value")
                ]))));
            }
        }
    }
    let before = Extraction::from_value(
        json!({"document_id":"doc","source":{"sha256":"old"},"sheets":[{"cells":before_cells}]}),
    )
    .unwrap();
    let after = Extraction::from_value(
        json!({"document_id":"doc","source":{"sha256":"new"},"sheets":[{"cells":after_cells}]}),
    )
    .unwrap();
    let input = json!({"revisions":{"doc":arp4_cli::extraction::hash(&before).unwrap()},"sources":sources.iter().map(|id|json!({"id":id,"document":"doc"})).collect::<Vec<_>>()});
    let snapshot = hash(&encoded(&input));
    let mut entries = BTreeMap::new();
    for (section, source) in sources.iter().enumerate().take(50) {
        for level in 0..20 {
            let id = format!("SPEC-{:06}", section * 20 + level + 1);
            let previous = format!("SPEC-{:06}", section * 20 + level);
            let evidence = if level == 0 {
                json!([{"snapshot":snapshot,"span":{"source":source,"start":0,"end":1,"quote":"x"}}])
            } else {
                json!([])
            };
            entries.insert(
                id.clone(),
                entry(
                    &id,
                    evidence,
                    if level == 0 { vec![] } else { vec![&previous] },
                ),
            );
        }
    }
    let registry = Registry {
        manifest: serde_json::from_value(json!({"schema_version":1,"project":"bench","revision":1,"parent":null,"modules":{},"open_issues":[],"records":{},"evidence":[],"archives":{},"issued":[],"last_change":{"revision":1,"parent":null,"actor":"bench","reason":"bench","changed":[],"impacted":[],"approved":[],"aliases":{},"resolved_issues":{}}})).unwrap(),
        entries,
        inputs: BTreeMap::from([(snapshot, input)]),
        archives: BTreeMap::new(),
    };
    let mut durations = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let report = source_impact::compare(&before, &after, Some(&registry)).unwrap();
        assert_eq!(report["changes"].as_array().unwrap().len(), 50);
        durations.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    durations.sort_by(f64::total_cmp);
    eprintln!("source_impact_median_ms={:.3}", durations[2]);
}

#[test]
fn review_impact_follows_registry_dependencies_without_modifying_evidence() {
    let before = extraction("# A\n\nlimit 5\n\n## Child\n\nchild claim\n\n# Unrelated\n\nother\n");
    let after = extraction("# A\n\nlimit 3\n\n## Child\n\nchild claim\n\n# Unrelated\n\nother\n");
    let id = hash(&encoded(&json!(["doc", "/sheets/0/cells/1/value"])));
    let child = hash(&encoded(&json!(["doc", "/sheets/0/cells/3/value"])));
    let unrelated = hash(&encoded(&json!(["doc", "/sheets/0/cells/5/value"])));
    let input = json!({"revisions":{"doc":arp4_cli::extraction::hash(&before).unwrap()},"sources":[{"id":id,"document":"doc"},{"id":unrelated,"document":"doc"},{"id":child,"document":"doc"}]});
    let snapshot = hash(&encoded(&input));
    let evidence = |source: &str| json!([{"snapshot":snapshot,"span":{"source":source,"start":0,"end":1,"quote":"l"}}]);
    let mut registry = Registry {
        manifest: serde_json::from_value(json!({"schema_version":1,"project":"test","revision":1,"parent":null,"modules":{},"open_issues":[],"records":{},"evidence":[],"archives":{},"issued":[],"last_change":{"revision":1,"parent":null,"actor":"test","reason":"test","changed":[],"impacted":[],"approved":[],"aliases":{},"resolved_issues":{}}})).unwrap(),
        entries: BTreeMap::from([
            ("SPEC-000001".into(), entry("SPEC-000001", evidence(&id), vec![])),
            ("SPEC-000002".into(), entry("SPEC-000002", json!([]), vec!["SPEC-000001"])),
            ("SPEC-000003".into(), entry("SPEC-000003", evidence(&unrelated), vec![])),
            ("SPEC-000004".into(), entry("SPEC-000004", evidence(&child), vec![])),
        ]),
        inputs: BTreeMap::from([(snapshot.clone(), input)]), archives: BTreeMap::new(),
    };
    let unchanged = serde_json::to_value(&registry.entries).unwrap();
    let report = source_impact::compare(&before, &after, Some(&registry)).unwrap();
    let changed = report["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "modified_candidate")
        .unwrap();
    assert_eq!(
        changed["affected_entries"],
        json!(["SPEC-000001", "SPEC-000002", "SPEC-000004"])
    );
    assert_eq!(serde_json::to_value(&registry.entries).unwrap(), unchanged);
    // The same source in a different snapshot must use that snapshot's revision;
    // sources belonging to another document must not become stale for this one.
    let mut prior_input = registry.inputs[&snapshot].clone();
    prior_input["revisions"]["doc"] = json!("b".repeat(64));
    let foreign = hash(b"foreign source");
    prior_input["sources"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":foreign,"document":"other"}));
    let prior_snapshot = hash(&encoded(&prior_input));
    registry.inputs.insert(prior_snapshot.clone(), prior_input);
    let prior_evidence = |source: &str| json!([{"snapshot":prior_snapshot,"span":{"source":source,"start":0,"end":1,"quote":"l"}}]);
    registry.entries.insert(
        "SPEC-000005".into(),
        entry("SPEC-000005", prior_evidence(&id), vec![]),
    );
    registry.entries.insert(
        "SPEC-000006".into(),
        entry("SPEC-000006", prior_evidence(&foreign), vec![]),
    );
    let report = source_impact::compare(&before, &before, Some(&registry)).unwrap();
    assert_eq!(report["changes"].as_array().unwrap().len(), 1);
    assert_eq!(report["changes"][0]["kind"], "stale_evidence");
    assert_eq!(
        report["changes"][0]["affected_entries"],
        json!(["SPEC-000005"])
    );
    registry.inputs.get_mut(&snapshot).unwrap()["revisions"]["doc"] = json!("a".repeat(64));
    let report = source_impact::compare(&before, &after, Some(&registry)).unwrap();
    assert!(
        report["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "stale_evidence")
    );
}

#[test]
fn reimport_diff_exposes_source_correspondence_through_cli() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let path = root.join("docs/source.md");
    fs::write(&path, "# A\n\nlimit 5\n").unwrap();
    let first = store.import(&path).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "Automated test fixture review").unwrap();
    let id = first["document_id"].as_str().unwrap();
    store.record(id, "test", "test", &prompt).unwrap();
    store.adopt(id).unwrap();
    fs::write(&path, "\n# A\n\nlimit 3\n").unwrap();
    let second = store.import(&path).unwrap();
    let id = second["document_id"].as_str().unwrap();
    assert_eq!(id, "source.md");
    assert_eq!(first["proposal"], second["proposal"]);
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(&root)
        .args(["diff", id, "--proposal", "--full"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let diff: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(diff["comparisons"][1]["kind"], "source_impact");
    assert!(
        diff["comparisons"][1]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "modified_candidate")
    );
    let proposal = Path::new(second["proposal"].as_str().unwrap());
    let report = root.join("changes.md");
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(&root)
        .args(["diff", id, "--proposal", "--format", "markdown", "--out"])
        .arg(&report)
        .output()
        .unwrap();
    assert!(output.status.success());
    let report = fs::read_to_string(report).unwrap();
    assert!(
        report.contains("source_impact")
            && report.contains("review_required: true")
            && report.contains("affected_entries")
    );
    assert!(!store.inspect(proposal, false).unwrap().reviewed);
    assert_eq!(
        arp4_cli::extraction::read(&root.join(".arp/documents/source.md/extraction.json"))
            .unwrap()
            .sheets[0]
            .cells
            .get(1)
            .unwrap()
            .value(),
        "limit 5"
    );
}
