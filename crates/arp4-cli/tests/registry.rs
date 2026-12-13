use arp4_cli::{
    data::{encoded, hash},
    registry::{self, Category, Registry, Status},
    specification_ids, specifications as spec,
};
use serde_json::{Value, json};
use std::{fs, process::Command, time::Instant};

// Run explicitly with `cargo test --release --test integration registry::registry_scaling -- --ignored --nocapture`.
#[test]
#[ignore]
fn registry_scaling() {
    let mut r = fixture();
    let count = 600;
    for i in 1..=count {
        let req_id = format!("REQ-{i:06}");
        let mut req = authored(&req_id, "requirement");
        req["subject"] = json!(format!("subject {i}"));
        let req: registry::Entry = serde_json::from_value(req).unwrap();
        r.manifest.issued.insert(req_id.clone());
        r.manifest.records.insert(
            req_id.clone(),
            hash(&encoded(&serde_json::to_value(&req).unwrap())),
        );
        r.entries.insert(req_id, req);

        let spec_id = format!("SPEC-{:06}", i + 1);
        let mut spec = authored(&spec_id, "specification");
        spec["subject"] = json!(format!("spec subject {i}"));
        spec["requirements"] = json!([format!("REQ-{i:06}")]);
        if i > 1 {
            spec["related"] = json!([format!("SPEC-{i:06}")]);
        }
        let spec: registry::Entry = serde_json::from_value(spec).unwrap();
        r.manifest.issued.insert(spec_id.clone());
        r.manifest.records.insert(
            spec_id.clone(),
            hash(&encoded(&serde_json::to_value(&spec).unwrap())),
        );
        r.entries.insert(spec_id, spec);
    }
    let start = Instant::now();
    registry::validate(&r).unwrap();
    eprintln!(
        "registry_scaling validate_ms={}",
        start.elapsed().as_millis()
    );

    let temp = tempfile::tempdir().unwrap();
    let start = Instant::now();
    registry::render(&r, &temp.path().join("view")).unwrap();
    eprintln!("registry_scaling render_ms={}", start.elapsed().as_millis());

    let c = change(&r, json!({"retire":["REQ-000001"]}));
    let start = Instant::now();
    let next = registry::apply(r, c, vec![]).unwrap();
    eprintln!("registry_scaling apply_ms={}", start.elapsed().as_millis());
    assert_eq!(next.manifest.last_change.impacted.len(), count as usize);
}

// Run explicitly with `cargo test --release --test integration registry::measure_snapshot_generations -- --ignored --nocapture`.
#[test]
#[ignore = "manual registry snapshot generation performance measurement"]
fn measure_snapshot_generations() {
    let base = fixture();
    let mut base_input = base.inputs.values().next().unwrap().clone();
    // A snapshot holds every source of the documents captured with it.
    for index in 0..300 {
        base_input["sources"].as_array_mut().unwrap().push(json!({
            "id":hash(format!("filler {index}").as_bytes()),"document":"doc",
            "location":format!("/cell/{index}"),"text":"保管する世代数と復元の確認方法を定める。".repeat(3)}));
    }
    let base_entry = serde_json::to_value(&base.entries["SPEC-000001"]).unwrap();
    // A change adding an entry that cites a source of its own in a new
    // capture. A capture of other parts holds that source only; a recapture
    // of the same document also holds those of the earlier generations.
    let step = |r: &Registry, generation: usize, carried: &[usize]| {
        let source = |g: usize| hash(format!("source {g}").as_bytes());
        let mut input = base_input.clone();
        input["sources"][0]["id"] = json!(source(generation));
        input["sources"][0]["location"] = json!(format!("/generation/{generation}"));
        for &g in carried {
            input["sources"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":source(g),
                "document":"doc","location":format!("/generation/{g}"),"text":"7世代"}));
        }
        let snapshot = hash(&encoded(&input));
        let mut entry = base_entry.clone();
        entry["id"] = json!(format!("new:g{generation}"));
        entry["subject"] = json!(format!("バックアップ {generation}"));
        entry["value"]["basis"]["source"] = json!(source(generation));
        entry["evidence"] = json!([{"snapshot":snapshot,"span":{"source":source(generation),"start":0,"end":3,"quote":"7世代"}}]);
        let input: spec::Input = serde_json::from_value(input).unwrap();
        (change(r, json!({"entries":[entry]})), input)
    };
    let median = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    };
    for recapture in [false, true] {
        let mut r = fixture();
        let mut generations = vec![];
        for generation in 1..=200 {
            let carried = if recapture {
                generations.clone()
            } else {
                vec![]
            };
            let (c, input) = step(&r, generation, &carried);
            r = registry::apply(r, c, vec![input]).unwrap();
            generations.push(generation);
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("registry");
        registry::save(&r, &root).unwrap();
        let mut validate = vec![];
        let mut load = vec![];
        let mut update = vec![];
        for run in 0..5 {
            let start = Instant::now();
            registry::validate(&r).unwrap();
            validate.push(start.elapsed().as_secs_f64() * 1000.0);
            let start = Instant::now();
            let current = registry::load(&root).unwrap();
            load.push(start.elapsed().as_secs_f64() * 1000.0);
            let carried = if recapture {
                generations.clone()
            } else {
                vec![]
            };
            let (c, input) = step(&current, 1000 + run, &carried);
            let start = Instant::now();
            registry::update(&root, c, vec![input]).unwrap();
            update.push(start.elapsed().as_secs_f64() * 1000.0);
            generations.push(1000 + run);
        }
        let first_load = load[0];
        eprintln!(
            "snapshot_generations recapture={recapture} snapshots={} validate_ms={:.1} first_load_ms={:.1} load_ms={:.1} update_ms={:.1}",
            r.inputs.len(),
            median(validate),
            first_load,
            median(load),
            median(update)
        );
    }
}

fn fixture() -> Registry {
    let input:spec::Input=serde_json::from_value(json!({"schema_version":1,"structure_requirements":{"doc":[]},"revisions":{"doc":"b".repeat(64)},"sources":[{"id":"a".repeat(64),"document":"doc","location":"/cell","text":"7世代"}],"warnings":[]})).unwrap();
    let model:spec::Model=serde_json::from_value(json!({"schema_version":1,"input_hash":hash(&encoded(&serde_json::to_value(&input).unwrap())),"items":[{
        "id":"tmp","name":"保管世代","kind":"specification","subject":"バックアップ","property":"保管世代","condition":{"basis":"unspecified"},
        "value":{"kind":"quantity","amount":7,"unit":"世代","comparison":"eq","interpretation":{"kind":"canonical"},"basis":{"source":"a".repeat(64),"start":0,"end":3,"quote":"7世代"}},
        "statement":"7世代を保管する","verification":"原文を照合","requirements":[],"evidence":[{"source":"a".repeat(64),"start":0,"end":3,"quote":"7世代"}]
    }],"exclusions":[],"audits":[{"source":"a".repeat(64),"reviewer":"test","rationale":"保管世代を確認"}],"decisions":[]})).unwrap();
    let (model, ledger) = specification_ids::assign(
        model,
        serde_json::from_value(
            json!({"reviewer":"test","items":{"tmp":{"action":"new","reason":"initial"}}}),
        )
        .unwrap(),
        None,
    )
    .unwrap();
    registry::import(input,model,ledger,serde_json::from_value(json!({"actor":"test","reason":"classify","modules":{"backup":"バックアップ"},"open_issues":[],"open_issue_documents":{},"entries":{"SPEC-000001":{"category":"specification","module":"backup","requirements":[],"related":[],"reason":"原資料は仕様のみ。対応要件の登録が必要"}}})).unwrap(),"example".into()).unwrap()
}
fn change(r: &Registry, body: Value) -> registry::Change {
    let mut v = json!({"base_hash":registry::fingerprint(r).unwrap(),"actor":"reviewer","reason":"reviewed change"});
    v.as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}
fn authored(id: &str, category: &str) -> Value {
    json!({"id":id,"name":"復元確認","category":category,"module":"backup","status":"proposed","subject":"復元","property":"確認方式","condition":{"basis":"unspecified"},"value":{"kind":"text","text":"リストア試験"},"statement":"リストア試験で復元可能性を確認する","verification":"復元試験結果を確認","acceptance":["保存データと復元結果の一致を確認する"],"requirements":[],"related":[],"evidence":[],"rationale":"新規の設計判断。変更履歴の確認者が根拠を記録","approval":null})
}
#[test]
fn canonical_import_preserves_evidence_and_never_auto_approves() {
    let r = fixture();
    assert_eq!(r.entries["SPEC-000001"].status, Status::Proposed);
    assert_eq!(r.entries["SPEC-000001"].category, Category::Specification);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("v1");
    registry::save(&r, &root).unwrap();
    let loaded = registry::load(&root).unwrap();
    assert_eq!(
        registry::fingerprint(&r).unwrap(),
        registry::fingerprint(&loaded).unwrap()
    );
    assert!(registry::save(&r, &root).is_err());
    let record = root.join("records/SPEC-000001.json");
    let original = fs::read(&record).unwrap();
    fs::write(&record, b"{}").unwrap();
    assert!(registry::load(&root).is_err());
    fs::write(&record, original).unwrap();
    let evidence = root
        .join("evidence")
        .join(format!("{}.json", r.manifest.evidence.first().unwrap()));
    fs::write(evidence, b"{}").unwrap();
    assert!(registry::load(&root).is_err());
}

#[test]
fn absent_classification_reason_does_not_authorize_an_unsupported_judgment() {
    let r = fixture();
    let mut entry = authored("new:unsupported", "reference");
    entry.as_object_mut().unwrap().remove("rationale");
    let c = change(&r, json!({"entries":[entry]}));
    assert!(registry::apply(r, c, vec![]).is_err());
}
#[test]
fn approval_changes_invalidate_transitive_dependents_and_ids_never_recycle() {
    let r = fixture();
    let req = authored("new:restore", "requirement");
    let mut s = authored("new:test", "specification");
    s["requirements"] = json!(["new:restore"]);
    let mut downstream = authored("new:report", "specification");
    downstream["related"] = json!(["new:test"]);
    downstream["property"] = json!("結果記録");
    let c = change(
        &r,
        json!({"entries":[req,s,downstream],"approve":[{"id":"new:restore","reason":"reviewed"},{"id":"new:test","reason":"test procedure accepted"},{"id":"new:report","reason":"report accepted"}]}),
    );
    let r = registry::apply(r, c, vec![]).unwrap();
    assert_eq!(r.entries["SPEC-000002"].requirements, vec!["REQ-000001"]);
    assert_eq!(r.entries["SPEC-000002"].status, Status::Approved);
    let mut req = serde_json::to_value(&r.entries["REQ-000001"]).unwrap();
    req["status"] = json!("proposed");
    req["approval"] = Value::Null;
    req["statement"] = json!("復元結果と件数を照合する");
    let c = change(&r, json!({"entries":[req]}));
    let r = registry::apply(r, c, vec![]).unwrap();
    assert_eq!(r.entries["SPEC-000002"].status, Status::Proposed);
    assert_eq!(r.entries["SPEC-000003"].status, Status::Proposed);
    assert_eq!(
        r.manifest.last_change.impacted,
        vec!["SPEC-000002", "SPEC-000003"]
    );
    let c = change(&r, json!({"retire":["REQ-000001"]}));
    let r = registry::apply(r, c, vec![]).unwrap();
    let c = change(
        &r,
        json!({"entries":[authored("new:replacement","requirement")]}),
    );
    let r = registry::apply(r, c, vec![]).unwrap();
    assert!(r.entries.contains_key("REQ-000002"));
    assert_eq!(r.entries["REQ-000001"].status, Status::Retired);
    let c = change(
        &r,
        json!({"entries":[authored("REQ-000001","requirement")]}),
    );
    assert!(registry::apply(r, c, vec![]).is_err());
}
#[test]
fn registry_conflicts_compare_claims_as_spec_check_does() {
    let r = fixture();
    // spec check keeps the space between words, so these are two subjects.
    let mut a = authored("new:a", "requirement");
    a["subject"] = json!("復元 手順");
    let mut b = authored("new:b", "requirement");
    b["subject"] = json!("復元手順");
    b["value"]["text"] = json!("別方式");
    // Only runs of white space and case are normalized: the same claim.
    let mut c = authored("new:c", "requirement");
    c["subject"] = json!("復元  手順");
    c["value"]["text"] = json!("別方式");
    let change = change(&r, json!({"entries":[a,b,c]}));
    let r = registry::apply(r, change, vec![]).unwrap();
    let conflicts = registry::summary(&r).unwrap()["conflict_candidates"].clone();
    assert_eq!(conflicts.as_array().unwrap().len(), 1, "{conflicts}");
    let group = conflicts[0].as_array().unwrap();
    assert_eq!(group.len(), 2, "{conflicts}");
    assert!(
        group
            .iter()
            .all(|id| r.entries[id.as_str().unwrap()].subject != "復元手順"),
        "{conflicts}"
    );
}

#[test]
fn issues_and_conflicts_require_explicit_resolution_before_approval() {
    let r = fixture();
    let a = authored("new:a", "requirement");
    let mut b = authored("new:b", "requirement");
    b["value"]["text"] = json!("別方式");
    let c = change(&r, json!({"entries":[a,b]}));
    let r = registry::apply(r, c, vec![]).unwrap();
    assert_eq!(
        registry::summary(&r).unwrap()["conflict_candidates"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let c = change(
        &r,
        json!({"approve":[{"id":"REQ-000001","reason":"checked"},{"id":"REQ-000002","reason":"checked"}]}),
    );
    assert!(registry::apply(r, c, vec![]).is_err());
    let r = fixture();
    let c = change(
        &r,
        json!({"entries":[authored("new:a","requirement")],"approve":[{"id":"new:a","reason":"reviewed"}]}),
    );
    let r = registry::apply(r, c, vec![]).unwrap();
    let c = change(
        &r,
        json!({"add_issues":["unresolved source inconsistency"]}),
    );
    let r = registry::apply(r, c, vec![]).unwrap();
    assert_eq!(r.entries["REQ-000001"].status, Status::Proposed);
    let c = change(
        &r,
        json!({"resolve_issues":{"unresolved source inconsistency":"source owner confirmed the corrected record"},"approve":[{"id":"REQ-000001","reason":"rechecked"}]}),
    );
    let r = registry::apply(r, c, vec![]).unwrap();
    assert_eq!(r.entries["REQ-000001"].status, Status::Approved);
    assert_eq!(r.manifest.last_change.resolved_issues.len(), 1);
}
#[test]
fn unsafe_or_unreviewed_changes_are_rejected() {
    for which in [
        "stale",
        "unknown",
        "self",
        "dangling",
        "wrong_kind",
        "missing_acceptance",
        "open_issue",
        "bad_quote",
        "bad_number",
        "unsafe_module",
    ] {
        let r = fixture();
        let mut e = authored("new:trial", "specification");
        let mut body = json!({"entries":[]});
        match which {
            "unknown" => e["id"] = json!("SPEC-999999"),
            "self" => e["related"] = json!(["new:trial"]),
            "dangling" => e["related"] = json!(["SPEC-999999"]),
            "wrong_kind" => e["requirements"] = json!(["SPEC-000001"]),
            "missing_acceptance" => {
                e["acceptance"] = json!([]);
                body["approve"] = json!([{"id":"new:trial","reason":"attempted"}]);
            }
            "open_issue" => {
                body["add_issues"] = json!(["source contradiction"]);
                body["approve"] = json!([{"id":"new:trial","reason":"attempted"}]);
            }
            "unsafe_module" => {
                e["module"] = json!("../escape");
                body["modules"] = json!({"../escape":"invalid"});
            }
            "bad_quote" | "bad_number" => {
                e = serde_json::to_value(&r.entries["SPEC-000001"]).unwrap();
                if which == "bad_quote" {
                    e["evidence"][0]["span"]["quote"] = json!("8世代");
                } else {
                    e["value"]["amount"] = json!(8);
                }
            }
            _ => {}
        }
        body["entries"] = json!([e]);
        let mut c = change(&r, body);
        if which == "stale" {
            c.base_hash = "0".repeat(64);
        }
        assert!(registry::apply(r, c, vec![]).is_err(), "{which}");
    }
}
#[test]
fn canonical_views_separate_proposals_reference_and_evidence_and_cli_checks() {
    let r = fixture();
    let c = change(
        &r,
        json!({"entries":[authored("new:measured","observation")]}),
    );
    let r = registry::apply(r, c, vec![]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    arp4_cli::project::init(dir.path(), "docs").unwrap();
    let root = dir.path().join(".arp/registry");
    registry::save(&r, &root).unwrap();
    let view = dir.path().join("view");
    registry::render(&r, &view).unwrap();
    let text = fs::read_to_string(view.join("modules/backup.md")).unwrap();
    assert!(text.contains("提案中の要件・仕様"));
    assert!(text.contains("実績・試算・参考情報"));
    assert!(!text.contains("/cell"));
    assert!(
        fs::read_to_string(view.join("evidence/backup.md"))
            .unwrap()
            .contains("/cell")
    );
    assert!(view.join("appendices/traceability.md").exists());
    registry::render(&r, &view).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "registry", "check", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
}

/// A capture holding `texts` of the fixture's document under sources of
/// their own, with the document at `revision`, and its snapshot hash.
fn capture(r: &Registry, texts: &[&str], revision: &str) -> (Value, String) {
    let mut input = r.inputs.values().next().unwrap().clone();
    input["revisions"]["doc"] = json!(revision);
    input["sources"] = json!(
        texts
            .iter()
            .enumerate()
            .map(|(i, text)| json!({"id":hash(format!("source {i}").as_bytes()),"document":"doc","location":format!("/cell/{i}"),"text":text}))
            .collect::<Vec<_>>()
    );
    let snapshot = hash(&encoded(&input));
    (input, snapshot)
}

/// The fixture's specification as a new entry `key` citing source `index`
/// of the capture `snapshot`, with acceptance criteria so it can be approved.
fn citing(r: &Registry, key: &str, snapshot: &str, index: usize) -> Value {
    let source = hash(format!("source {index}").as_bytes());
    let mut entry = serde_json::to_value(&r.entries["SPEC-000001"]).unwrap();
    entry["id"] = json!(key);
    entry["subject"] = json!(format!("バックアップ {key}"));
    entry["acceptance"] = json!(["保管世代数を確認する"]);
    entry["value"]["basis"]["source"] = json!(source);
    entry["evidence"] =
        json!([{"snapshot":snapshot,"span":{"source":source,"start":0,"end":3,"quote":"7世代"}}]);
    entry
}

#[test]
fn records_follow_a_recapture_holding_their_sources_unchanged() {
    let r = fixture();
    let initial = r.manifest.evidence.first().unwrap().clone();
    let revision = "b".repeat(64);
    let (first, earlier) = capture(&r, &["7世代"], &revision);
    let c = change(
        &r,
        json!({"entries":[citing(&r, "new:kept", &earlier, 0)],
            "approve":[{"id":"new:kept","reason":"reviewed"}]}),
    );
    let r = registry::apply(r, c, vec![serde_json::from_value(first).unwrap()]).unwrap();
    let kept = r.manifest.last_change.aliases["new:kept"].clone();
    assert_eq!(r.entries[&kept].status, Status::Approved);

    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("saved");
    registry::save(&r, &saved).unwrap();

    // A recapture of another version, or with the text changed, leaves the
    // records on the capture they quote.
    for (texts, version) in [
        (&["7世代", "7世代の復元"][..], "c".repeat(64)),
        (&["8世代", "7世代の復元"][..], revision.clone()),
    ] {
        let (input, other) = capture(&r, texts, &version);
        let c = change(&r, json!({"entries":[citing(&r, "new:other", &other, 1)]}));
        let next = registry::apply(
            registry::load(&saved).unwrap(),
            c,
            vec![serde_json::from_value(input).unwrap()],
        )
        .unwrap();
        assert!(next.manifest.last_change.repointed.is_empty());
        assert_eq!(next.entries[&kept].evidence[0].snapshot, earlier);
        assert!(next.inputs.contains_key(&earlier));
    }

    // A recapture of the same version holding the source as it was takes
    // the records; the earlier capture leaves, the approval stays, and the
    // initial capture the judgments were made on is kept.
    let (mut input, _) = capture(&r, &["7世代", "7世代の復元"], &revision);
    // It also holds the source of the initial judgments as it was.
    let original = r.inputs[&initial]["sources"][0].clone();
    input["sources"].as_array_mut().unwrap().push(original);
    let later = hash(&encoded(&input));
    let c = change(&r, json!({"entries":[citing(&r, "new:added", &later, 1)]}));
    let r = registry::apply(r, c, vec![serde_json::from_value(input).unwrap()]).unwrap();
    assert_eq!(r.manifest.last_change.repointed, vec![kept.clone()]);
    assert_eq!(r.entries[&kept].evidence[0].snapshot, later);
    assert_eq!(r.entries[&kept].status, Status::Approved);
    assert!(!r.inputs.contains_key(&earlier));
    assert!(r.inputs.contains_key(&initial));
    assert_eq!(
        r.entries["SPEC-000001"].evidence[0].snapshot, initial,
        "the snapshot of the initial judgments stays cited"
    );
    let root = dir.path().join("registry");
    registry::save(&r, &root).unwrap();
    let loaded = registry::load(&root).unwrap();
    assert_eq!(loaded.manifest.last_change.repointed, vec![kept]);
    assert_eq!(loaded.inputs.len(), 2);
}

#[test]
fn current_registry_drops_unreferenced_old_evidence() {
    let mut r = fixture();
    // No remaining initial judgments refer to the old capture in this case.
    r.archives.clear();
    r.manifest.archives.clear();
    let mut input = r.inputs.values().next().unwrap().clone();
    input["sources"][0]["text"] = json!("8世代");
    let snapshot = hash(&encoded(&input));
    let mut entry = serde_json::to_value(&r.entries["SPEC-000001"]).unwrap();
    entry["value"]["amount"] = json!(8);
    entry["value"]["basis"]["quote"] = json!("8世代");
    entry["evidence"][0]["snapshot"] = json!(snapshot);
    entry["evidence"][0]["span"]["quote"] = json!("8世代");
    entry["statement"] = json!("8世代を保管する");
    let c = change(&r, json!({"entries":[entry]}));
    let r = registry::apply(r, c, vec![serde_json::from_value(input).unwrap()]).unwrap();
    assert_eq!(r.inputs.len(), 1);
    assert_eq!(r.entries.len(), 1);
    assert!(
        r.inputs
            .values()
            .all(|v| v["sources"][0]["text"] == "8世代")
    );
    let dir = tempfile::tempdir().unwrap();
    arp4_cli::project::init(dir.path(), "docs").unwrap();
    let root = dir.path().join(".arp/registry");
    registry::save(&r, &root).unwrap();
    assert_eq!(registry::load(&root).unwrap().inputs.len(), 1);
}

#[test]
fn current_registry_replaces_in_place_and_rejects_stale_or_unowned_data() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("registry");
    let current = fixture();
    registry::save(&current, &root).unwrap();
    let edit = change(
        &current,
        json!({"entries":[authored("new:restore", "requirement")]}),
    );
    let next = registry::apply(current, edit, vec![]).unwrap();
    fs::write(root.join("keep.txt"), "unmanaged").unwrap();
    assert!(registry::save(&next, &root).is_err());
    assert_eq!(
        fs::read_to_string(root.join("keep.txt")).unwrap(),
        "unmanaged"
    );
    fs::remove_file(root.join("keep.txt")).unwrap();
    registry::save(&next, &root).unwrap();
    assert_eq!(registry::load(&root).unwrap().entries.len(), 2);
    assert!(registry::save(&next, &root).is_err());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    let manifest = fs::read_to_string(root.join("registry.json")).unwrap();
    assert!(!manifest.contains("\"history\""));
    assert!(!root.join("archive/extraction-model.json").exists());
}

#[test]
fn assumptions_can_be_proposed_but_not_approved() {
    let r = fixture();
    let mut e = serde_json::to_value(&r.entries["SPEC-000001"]).unwrap();
    e["condition"] =
        json!({"basis":"assumed","text":"毎日実行する場合","reason":"実行条件を担当者へ確認中"});
    e["acceptance"] = json!(["保存世代を確認"]);
    let c = change(&r, json!({"entries":[e]}));
    let r = registry::apply(r, c, vec![]).unwrap();
    let c = change(
        &r,
        json!({"approve":[{"id":"SPEC-000001","reason":"attempted"}]}),
    );
    assert!(registry::apply(r, c, vec![]).is_err());
}
