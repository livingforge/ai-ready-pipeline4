//! Moving, renaming and deleting originals with the records kept of them.
use arp4_cli::{
    data::{self, encoded, hash},
    registry::{self, Status},
    specification_ids, specifications as spec,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn run(root: &Path, args: &[&str], expected_success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{args:?}: stdout={}, stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(
        output.status.success(),
        expected_success,
        "{args:?}: {result}"
    );
    result
}

fn message(result: &Value) -> &str {
    result["error"]["message"].as_str().unwrap()
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    run(&root, &["init"], true);
    fs::write(root.join("prompt.txt"), "Automated fixture; no LLM.").unwrap();
    (temp, root)
}

fn original(root: &Path, id: &str, text: &str) {
    let path = root.join("docs").join(id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn record(root: &Path, id: &str) {
    let prompt = root.join("prompt.txt");
    run(
        root,
        &[
            "record",
            id,
            "--model",
            "test",
            "--actor",
            "test",
            "--prompt",
            prompt.to_str().unwrap(),
        ],
        true,
    );
}

/// Imports, records, adopts and reviews the original `id`.
fn adopt(root: &Path, id: &str) {
    run(root, &["import", &format!("docs/{id}")], true);
    record(root, id);
    run(root, &["adopt", id], true);
    run(root, &["review", id, "--reviewer", "test"], true);
}

/// The status of each adopted document, by ID.
fn status(root: &Path) -> serde_json::Map<String, Value> {
    run(root, &["status", "--full"], true)["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item.get("proposal").is_none())
        .map(|item| {
            (
                item["document_id"].as_str().unwrap().to_owned(),
                item.clone(),
            )
        })
        .collect()
}

/// Every file below `root` with its bytes, but the work and cache folders
/// and the documents lock, which a refused or failed move need not keep.
fn tree(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    data::files(root)
        .unwrap()
        .into_iter()
        // The operation log records a refused move too, as an attempt.
        .filter(|(name, _)| {
            !name.starts_with(".arp/work/")
                && !name.starts_with(".arp/cache/")
                && !name.starts_with(".arp/log/")
        })
        .map(|(name, path)| {
            let bytes = fs::read(&path).unwrap();
            (name, bytes)
        })
        .collect()
}

/// A registry at the project `root` with one approved observation quoting
/// the adopted document `id`, whose original holds only `text`.
fn registry_citing(root: &Path, id: &str, text: &str) -> String {
    let extraction = root.join(format!(".arp/documents/{id}/extraction.json"));
    let input = spec::capture(&[extraction], Some(root)).unwrap();
    let source = input
        .sources
        .iter()
        .find(|source| source.text == text)
        .unwrap()
        .id
        .clone();
    let end = text.chars().count();
    let input_hash = hash(&encoded(&serde_json::to_value(&input).unwrap()));
    let model: spec::Model = serde_json::from_value(json!({"schema_version":1,"input_hash":input_hash,"items":[{
        "id":"tmp","name":"保管世代","kind":"observation","subject":"バックアップ","property":"保管世代",
        "condition":{"basis":"unspecified"},"value":{"kind":"text","text":text},"statement":text,
        "requirements":[],"evidence":[{"source":source,"start":0,"end":end,"quote":text}]
    }],"exclusions":[],"audits":input.sources.iter().map(|s| json!({"source":s.id,"reviewer":"test","rationale":"確認"})).collect::<Vec<_>>(),
    "decisions":[]}))
    .unwrap();
    let (model, ledger) = specification_ids::assign(
        model,
        serde_json::from_value(
            json!({"reviewer":"test","items":{"tmp":{"action":"new","reason":"initial"}}}),
        )
        .unwrap(),
        None,
    )
    .unwrap();
    let r = registry::import(
        input,
        model,
        ledger,
        serde_json::from_value(json!({"actor":"test","reason":"classify",
        "modules":{"backup":"バックアップ"},"open_issues":[],"open_issue_documents":{},
        "entries":{"OBS-000001":{"category":"observation","module":"backup"}}}))
        .unwrap(),
        "example".into(),
    )
    .unwrap();
    let change = serde_json::from_value(json!({"base_hash":registry::fingerprint(&r).unwrap(),
        "actor":"reviewer","reason":"reviewed","approve":[{"id":"OBS-000001","reason":"checked"}]}))
    .unwrap();
    let r = registry::apply(r, change, vec![]).unwrap();
    registry::save(&r, &root.join(".arp/registry")).unwrap();
    source
}

#[test]
fn a_renamed_document_keeps_its_review_and_the_registry_approvals_citing_it() {
    let (_temp, root) = project();
    original(&root, "a/spec.md", "世代管理で保管する\n");
    adopt(&root, "a/spec.md");
    let earlier = registry_citing(&root, "a/spec.md", "世代管理で保管する");
    let found = run(&root, &["search", "世代管理"], true);
    let listed = found["items"][0]["document"].as_str().unwrap();
    assert_eq!(
        found["documents"][listed]["document_id"], "a/spec.md",
        "{found}"
    );

    let moved = run(
        &root,
        &[
            "move",
            "a/spec.md",
            "b/仕様.md",
            "--actor",
            "tester",
            "--reason",
            "folder reorganized",
        ],
        true,
    );
    assert_eq!(moved["state"], "moved", "{moved}");
    assert_eq!(
        moved["moved"],
        json!([{"from":"a/spec.md","to":"b/仕様.md","reviewed":true,"original":"moved"}])
    );
    assert!(!root.join("docs/a/spec.md").exists());
    assert_eq!(
        fs::read_to_string(root.join("docs/b/仕様.md")).unwrap(),
        "世代管理で保管する\n"
    );
    assert!(!root.join(".arp/documents/a").exists());
    let meta = data::read(
        &root.join(".arp/documents/b/仕様.md/document.yml"),
        Some("document"),
    )
    .unwrap();
    assert_eq!(meta["document_id"], "b/仕様.md");
    assert_eq!(meta["source"]["path"], "docs/b/仕様.md");
    let documents = status(&root);
    assert_eq!(documents.len(), 1);
    assert_eq!(documents["b/仕様.md"]["reviewed"], true, "{documents:?}");
    assert_eq!(documents["b/仕様.md"]["source_current"], true);

    // The registry follows in one revision: the record keeps its approval
    // and quotes the source by the ID a capture at the new ID gives it.
    assert_eq!(moved["registry"]["revision"], 3);
    assert_eq!(
        moved["registry"]["moved_documents"],
        json!({"a/spec.md":"b/仕様.md"})
    );
    assert_eq!(moved["registry"]["repointed"], json!(["OBS-000001"]));
    let r = registry::load(&root.join(".arp/registry")).unwrap();
    let entry = &r.entries["OBS-000001"];
    assert_eq!(entry.status, Status::Approved);
    assert_eq!(r.manifest.last_change.actor, "tester");
    assert_eq!(r.manifest.last_change.reason, "folder reorganized");
    let recaptured = spec::capture(
        &[root.join(".arp/documents/b/仕様.md/extraction.json")],
        Some(&root),
    )
    .unwrap();
    let source = &recaptured.sources[0];
    assert_ne!(source.id, earlier);
    assert_eq!(entry.evidence[0].span.source, source.id);
    assert_eq!(
        r.inputs[&entry.evidence[0].snapshot]["revisions"]["b/仕様.md"],
        recaptured.revisions["b/仕様.md"]
    );
    // The initial judgments keep the capture they were made on.
    assert_eq!(r.inputs.len(), 2);

    // Search refreshes its index and finds the document at its new ID only.
    let found = run(&root, &["search", "世代管理"], true);
    let hits: Vec<&Value> = found["items"].as_array().unwrap().iter().collect();
    assert_eq!(hits.len(), 1, "{found}");
    let listed = hits[0]["document"].as_str().unwrap();
    assert_eq!(found["documents"][listed]["document_id"], "b/仕様.md");

    // Import finds the moved original unchanged and nothing missing.
    let imported = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(imported["unchanged"], json!(["b/仕様.md"]));
    assert_eq!(imported["missing"], json!([]));
}

#[test]
fn a_folder_moves_with_proposals_and_originals_moved_by_hand() {
    let (_temp, root) = project();
    original(&root, "x/a.md", "# A\n");
    original(&root, "x/c.md", "# C\n");
    original(&root, "x/y/b.md", "# B\n");
    original(&root, "x/y/picture.txt.bak", "not a document");
    adopt(&root, "x/a.md");
    adopt(&root, "x/c.md");
    run(&root, &["import", "docs/x/y/b.md"], true);
    // c.md is edited after adoption: its proposal is based on the adopted one.
    original(&root, "x/c.md", "# C\n\nmore\n");
    run(&root, &["import", "docs/x/c.md"], true);
    // a.md was moved by hand already.
    original(&root, "z/a.md", "# A\n");
    fs::remove_file(root.join("docs/x/a.md")).unwrap();

    let moved = run(
        &root,
        &["move", "x", "z", "--actor", "tester", "--reason", "rename"],
        true,
    );
    assert!(moved.get("registry").is_none());
    let items = moved["moved"].as_array().unwrap();
    let find = |to: &str, proposal: bool| {
        items
            .iter()
            .find(|item| item["to"] == to && item.get("proposal").is_some() == proposal)
            .unwrap_or_else(|| panic!("{to}: {moved}"))
    };
    assert_eq!(find("z/a.md", false)["original"], "already_moved");
    assert_eq!(find("z/c.md", false)["original"], "moved");
    assert_eq!(find("z/c.md", false)["reviewed"], true);
    assert!(find("z/c.md", true).get("original").is_none());
    assert_eq!(find("z/y/b.md", true)["original"], "moved");
    // The folder moved with every file in it.
    assert!(!root.join("docs/x").exists());
    assert!(root.join("docs/z/y/picture.txt.bak").is_file());
    assert!(!root.join(".arp/documents/x").exists());
    assert!(!root.join(".arp/changes/x").exists());
    let proposal = data::read(
        &root.join(".arp/changes/z/y/b.md/proposal.json"),
        Some("proposal"),
    )
    .unwrap();
    assert_eq!(proposal["document_id"], "z/y/b.md");

    let documents = status(&root);
    assert_eq!(documents["z/a.md"]["reviewed"], true);
    assert_eq!(documents["z/c.md"]["reviewed"], true);
    // The proposals are still based on what they were made from.
    record(&root, "z/c.md");
    let adopted = run(&root, &["adopt", "z/c.md"], true);
    assert_eq!(adopted["document_id"], "z/c.md", "{adopted}");
    record(&root, "z/y/b.md");
    run(&root, &["adopt", "z/y/b.md"], true);
    let imported = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(imported["missing"], json!([]));
    assert_eq!(imported["imported"], json!([]));
}

#[test]
fn a_move_that_cannot_be_made_is_refused_before_anything_changes() {
    let (_temp, root) = project();
    original(&root, "a.md", "# A\n");
    original(&root, "Other.md", "# O\n");
    original(&root, "f/b.md", "# B\n");
    adopt(&root, "a.md");
    adopt(&root, "Other.md");
    adopt(&root, "f/b.md");
    let before = tree(&root);
    let refused = |args: &[&str], expected: &str| {
        let mut command = vec!["move"];
        command.extend_from_slice(args);
        command.extend_from_slice(&["--actor", "tester", "--reason", "test"]);
        let error = run(&root, &command, false);
        assert!(message(&error).contains(expected), "{args:?}: {error}");
        assert!(tree(&root) == before, "{args:?} changed the project");
    };
    refused(&["a.md", "Other.md"], "already at Other.md");
    refused(&["a.md", "other.md"], "only in letter case");
    refused(&["a.md", "f"], "would be a file and a folder");
    refused(&["f", "f/g"], "inside itself");
    refused(&["a.md", "a.md"], "already at a.md");
    refused(
        &["missing.md", "b.md"],
        "no document at or below missing.md",
    );
    refused(&["a.md", "CON.md"], "reserved Windows device name");
    // A file at the new place that is not the original refuses the move.
    original(&root, "new.md", "# New\n");
    let before = tree(&root);
    let error = run(
        &root,
        &["move", "a.md", "new.md", "--actor", "t", "--reason", "r"],
        false,
    );
    assert!(message(&error).contains("both"), "{error}");
    assert!(tree(&root) == before);
    // An original found at neither place.
    fs::remove_file(root.join("docs/a.md")).unwrap();
    let error = run(
        &root,
        &["move", "a.md", "c.md", "--actor", "t", "--reason", "r"],
        false,
    );
    assert!(message(&error).contains("neither"), "{error}");
}

#[test]
fn a_document_is_renamed_in_letter_case_only() {
    let (_temp, root) = project();
    original(&root, "Docs/spec.md", "# A\n");
    adopt(&root, "Docs/spec.md");
    run(
        &root,
        &[
            "move",
            "Docs/spec.md",
            "Docs/Spec.md",
            "--actor",
            "t",
            "--reason",
            "r",
        ],
        true,
    );
    run(
        &root,
        &["move", "Docs", "docs2", "--actor", "t", "--reason", "r"],
        true,
    );
    run(
        &root,
        &["move", "docs2", "Docs2", "--actor", "t", "--reason", "r"],
        true,
    );
    let names: Vec<String> = fs::read_dir(root.join("docs/Docs2"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["Spec.md"]);
    let documents = status(&root);
    assert_eq!(
        documents["Docs2/Spec.md"]["reviewed"], true,
        "{documents:?}"
    );
    assert_eq!(documents.len(), 1);
}

#[test]
fn a_move_that_fails_part_way_puts_everything_back() {
    let (_temp, root) = project();
    original(&root, "a/spec.md", "世代管理で保管する\n");
    adopt(&root, "a/spec.md");
    registry_citing(&root, "a/spec.md", "世代管理で保管する");
    let before = tree(&root);
    // Another registry update holds the registry: saving it fails last.
    fs::write(root.join(".arp/registry.lock"), "").unwrap();
    let error = run(
        &root,
        &["move", "a", "b", "--actor", "t", "--reason", "r"],
        false,
    );
    assert!(
        message(&error).contains("registry update already running"),
        "{error}"
    );
    fs::remove_file(root.join(".arp/registry.lock")).unwrap();
    assert!(tree(&root) == before);
    assert!(!root.join("docs/b").exists());
    assert!(!root.join(".arp/documents/b").exists());
    assert_eq!(status(&root)["a/spec.md"]["reviewed"], true);
}

/// A workflow run of the project at `root`, `status`, whose input holds
/// the documents `documents`.
fn workflow_run(root: &Path, run_id: &str, status: &str, documents: &[&str]) {
    let dir = root.join(format!(".arp/work/workflow/{run_id}"));
    fs::create_dir_all(dir.join("objects")).unwrap();
    let revisions: serde_json::Map<String, Value> = documents
        .iter()
        .map(|document| ((*document).to_owned(), json!("0".repeat(64))))
        .collect();
    let mut input = serde_json::to_vec(&json!({"revisions":revisions})).unwrap();
    input.push(b'\n');
    let digest = hash(&input);
    fs::write(dir.join(format!("objects/{digest}.json")), input).unwrap();
    fs::write(
        dir.join("state.json"),
        serde_json::to_vec(&json!({"status":status,"input":digest})).unwrap(),
    )
    .unwrap();
}

#[test]
fn documents_a_workflow_run_holds_move_only_once_it_is_complete() {
    let (_temp, root) = project();
    original(&root, "a.md", "# A\n");
    adopt(&root, "a.md");
    workflow_run(&root, "current", "awaiting_replies", &["a.md"]);
    let args = ["move", "a.md", "b.md", "--actor", "t", "--reason", "r"];
    let error = run(&root, &args, false);
    assert!(message(&error).contains("current"), "{error}");
    let error = run(&root, &["remove", "a.md", "--delete-originals"], false);
    assert!(
        message(&error).contains("workflow runs not complete"),
        "{error}"
    );
    assert!(root.join("docs/a.md").is_file());

    workflow_run(&root, "current", "complete", &["a.md"]);
    let moved = run(&root, &args, true);
    assert_eq!(moved["workflows"][0]["run_id"], "current", "{moved}");
}

#[test]
fn remove_deletes_originals_holding_what_was_imported_and_lists_citing_records() {
    let (_temp, root) = project();
    original(&root, "a/spec.md", "世代管理で保管する\n");
    original(&root, "a/keep.md", "# Keep\n");
    adopt(&root, "a/spec.md");
    adopt(&root, "a/keep.md");
    registry_citing(&root, "a/spec.md", "世代管理で保管する");

    let error = run(&root, &["remove", "a/spec.md"], false);
    assert!(message(&error).contains("--delete-originals"), "{error}");
    original(&root, "a/spec.md", "別の方式で保管する\n");
    let error = run(&root, &["remove", "a/spec.md", "--delete-originals"], false);
    assert!(message(&error).contains("not imported"), "{error}");
    assert!(root.join(".arp/documents/a/spec.md").is_dir());

    original(&root, "a/spec.md", "世代管理で保管する\n");
    let removed = run(&root, &["remove", "a/spec.md", "--delete-originals"], true);
    assert_eq!(removed["removed"], json!(["a/spec.md"]));
    assert_eq!(removed["deleted_originals"], json!(["a/spec.md"]));
    assert_eq!(
        removed["registry_entries"],
        json!({"OBS-000001":["a/spec.md"]})
    );
    assert!(!root.join("docs/a/spec.md").exists());
    assert!(root.join("docs/a/keep.md").is_file());
    assert!(!root.join(".arp/documents/a/spec.md").exists());
    assert!(!root.join(".arp/work").exists());
    assert_eq!(status(&root).len(), 1);
}

#[test]
fn import_leaves_originals_moved_by_hand_for_move() {
    let (_temp, root) = project();
    original(&root, "a/spec.md", "# Spec\n");
    original(&root, "a/same.md", "# Same\n");
    adopt(&root, "a/spec.md");
    adopt(&root, "a/same.md");
    fs::create_dir_all(root.join("docs/b")).unwrap();
    fs::rename(root.join("docs/a/spec.md"), root.join("docs/b/spec.md")).unwrap();
    // Two copies of one moved original are not guessed between.
    fs::copy(root.join("docs/a/same.md"), root.join("docs/b/same1.md")).unwrap();
    fs::rename(root.join("docs/a/same.md"), root.join("docs/b/same2.md")).unwrap();

    let imported = run(&root, &["import", "docs/b"], true);
    assert_eq!(
        imported["moved"],
        json!([{"from":"a/spec.md","to":"b/spec.md"}]),
        "{imported}"
    );
    assert_eq!(imported["imported"], json!(["b/same1.md", "b/same2.md"]));
    assert!(!root.join(".arp/changes/b/spec.md").exists());
    let all = run(&root, &["import", "docs"], true);
    assert_eq!(all["missing"], json!(["a/same.md"]), "{all}");

    let moved = run(
        &root,
        &[
            "move",
            "a/spec.md",
            "b/spec.md",
            "--actor",
            "t",
            "--reason",
            "moved by hand",
        ],
        true,
    );
    assert_eq!(moved["moved"][0]["original"], "already_moved");
    assert_eq!(status(&root)["b/spec.md"]["reviewed"], true);
}
