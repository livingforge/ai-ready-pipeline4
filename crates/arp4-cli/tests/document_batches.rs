//! `documents record`, `adopt` and `review` on a folder ID or `--all` take every
//! document that awaits the step, skip the others with their state, and go on
//! past a document that fails.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    process::Command,
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn run(root: &Path, args: &[&str], expected_success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(root)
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

const RECORD: [&str; 6] = [
    "--model",
    "test",
    "--actor",
    "test",
    "--prompt",
    "prompt.txt",
];

fn record(root: &Path, args: &[&str], expected_success: bool) -> Value {
    let mut all = vec!["record"];
    all.extend_from_slice(args);
    all.extend_from_slice(&RECORD);
    run(root, &all, expected_success)
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    run(&root, &["init"], true);
    fs::write(root.join("prompt.txt"), "Automated fixture; no LLM.").unwrap();
    (temp, root)
}

fn original(root: &Path, id: &str, bytes: &[u8]) {
    let path = root.join("docs").join(id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn states(root: &Path) -> Vec<(String, String)> {
    run(root, &["status", "--full"], true)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["document_id"].as_str().unwrap().to_owned(),
                row["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// A workbook whose one sheet holds `value` in A1.
fn book(value: &str) -> Vec<u8> {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let sheet = format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>{value}</t></is></c></row></sheetData></worksheet>"#
    );
    let workbook = format!(
        r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="S" sheetId="1" r:id="r1"/></sheets></workbook>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#,
        ),
        ("xl/workbook.xml", workbook.as_str()),
        ("xl/_rels/workbook.xml.rels", rels.as_str()),
        ("xl/worksheets/sheet1.xml", sheet.as_str()),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn a_folder_or_all_takes_the_documents_awaiting_the_step_and_skips_the_rest() {
    let (_temp, root) = project();
    original(&root, "x/a.md", b"# A\n");
    original(&root, "x/y/b.md", b"# B\n");
    original(&root, "z/c.xlsx", &book("first"));
    run(&root, &["import", "docs"], true);
    // A proposal changed after import awaits its record.
    edit_a1(&root, "z/c.xlsx", "first", "second");

    // A folder takes the proposals below it; the one outside stays as it was.
    let recorded = record(&root, &["x"], true);
    assert_eq!(recorded["recorded"], json!(["x/a.md", "x/y/b.md"]));
    assert_eq!(recorded["skipped"], json!([]));
    assert_eq!(recorded["failed"], json!([]));
    assert_eq!(recorded["state"], "recorded");
    assert_eq!(
        recorded["summary"],
        json!({"recorded":2,"skipped":0,"failed":0})
    );
    // Recorded proposals are not recorded again.
    let again = record(&root, &["x"], true);
    assert_eq!(again["recorded"], json!([]));
    assert_eq!(
        again["skipped"],
        json!([
            {"document_id":"x/a.md","state":"ready_to_adopt"},
            {"document_id":"x/y/b.md","state":"ready_to_adopt"}
        ])
    );
    assert_eq!(again["state"], "unchanged");

    // --all adopts what is ready and lists the proposal that still needs a record.
    let adopted = run(&root, &["adopt", "--all"], true);
    assert_eq!(adopted["adopted"], json!(["x/a.md", "x/y/b.md"]));
    assert_eq!(
        adopted["skipped"],
        json!([{"document_id":"z/c.xlsx","state":"needs_record"}])
    );
    assert_eq!(adopted["state"], "needs_review");
    assert!(!root.join(".arp/documents/x/a.md/review.json").exists());
    assert_eq!(
        states(&root),
        [
            ("x/a.md".into(), "needs_review".into()),
            ("x/y/b.md".into(), "needs_review".into()),
            ("z/c.xlsx".into(), "needs_record".into()),
        ]
    );
    // Adoption removed the proposal folders it emptied.
    assert!(!root.join(".arp/changes/x").exists());
    assert!(!root.join(".arp/work").exists());

    // A blocked proposal is skipped with its blockers.
    original(&root, "z/c.xlsx", &book("changed"));
    let blocked = record(&root, &["--all"], true);
    assert_eq!(blocked["recorded"], json!([]));
    assert_eq!(
        blocked["skipped"],
        json!([{"document_id":"z/c.xlsx","state":"blocked","blockers":["source_changed"]}])
    );

    // One document keeps its one-document behaviour and errors.
    let error = run(&root, &["adopt", "z/c.xlsx"], false);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains(
                "the proposal of z/c.xlsx is not recorded and holds more than import extracted: `documents record z/c.xlsx"
            ),
        "{error}"
    );
    let error = run(&root, &["adopt", "none"], false);
    assert_eq!(
        error["error"]["message"],
        "missing proposal: none; documents status lists the document IDs"
    );
    // A folder with no document is refused.
    fs::create_dir_all(root.join("docs/empty")).unwrap();
    let error = run(&root, &["adopt", "empty"], false);
    assert_eq!(error["error"]["message"], "no document at or below empty");
    let error = run(&root, &["adopt", "x", "--all"], false);
    assert_eq!(error["error"]["code"], "invalid_arguments", "{error}");
}

#[test]
fn a_document_that_fails_is_listed_and_the_others_are_taken() {
    let (_temp, root) = project();
    original(&root, "a.md", b"# A\n");
    original(&root, "b.md", b"# B\n");
    run(&root, &["import", "docs"], true);
    // Recording writes prompt.txt into the proposal; a folder there makes it fail.
    fs::create_dir(root.join(".arp/changes/a.md/prompt.txt")).unwrap();

    let result = record(&root, &["--all"], false);
    assert_eq!(result["error"]["code"], "operation_failed", "{result}");
    assert_eq!(result["recorded"], json!(["b.md"]));
    let failed = result["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 1, "{result}");
    assert_eq!(failed[0]["document_id"], "a.md");
    assert!(!failed[0]["reason"].as_str().unwrap().is_empty());
    assert_eq!(
        result["summary"],
        json!({"recorded":1,"skipped":0,"failed":1})
    );

    // Running it again takes only what is left.
    fs::remove_dir(root.join(".arp/changes/a.md/prompt.txt")).unwrap();
    let again = record(&root, &["--all"], true);
    assert_eq!(again["recorded"], json!(["a.md"]));
    assert_eq!(
        again["skipped"],
        json!([{"document_id":"b.md","state":"ready_to_adopt"}])
    );
}

#[test]
fn a_plan_limits_the_step_to_the_documents_and_content_it_lists() {
    let (_temp, root) = project();
    original(&root, "x/a.md", b"# A\n");
    original(&root, "x/b.md", b"# B\n");
    run(&root, &["import", "docs"], true);

    let planned = record(&root, &["x", "--dry-run", "--out", "plan.json"], true);
    assert_eq!(planned["state"], "planned");
    assert_eq!(planned["planned"], json!(["x/a.md", "x/b.md"]));
    assert_eq!(planned["summary"], json!({"planned":2,"skipped":0}));
    let path = root.join("plan.json");
    assert_eq!(
        dunce::canonicalize(planned["plan"].as_str().unwrap()).unwrap(),
        path
    );
    let plan = arp4_cli::data::read(&path, Some("batch-plan")).unwrap();
    assert_eq!(plan["action"], "record");
    assert_eq!(plan["documents"].as_array().unwrap().len(), 2);
    // The dry run wrote nothing else, and a plan is never overwritten.
    assert_eq!(
        states(&root),
        [
            ("x/a.md".into(), "needs_record".into()),
            ("x/b.md".into(), "needs_record".into()),
        ]
    );
    let error = record(&root, &["x", "--dry-run", "--out", "plan.json"], false);
    assert_eq!(error["error"]["message"], "plan already exists");
    let error = record(&root, &["x", "--out", "other.json"], false);
    assert_eq!(error["error"]["code"], "invalid_arguments", "{error}");
    // Hashes are listed on request.
    let hashed = record(&root, &["x", "--dry-run", "--include-hashes"], true);
    assert_eq!(hashed["planned"], plan["documents"]);

    // After the plan: a.md changed, c.md arrived.
    original(&root, "x/a.md", b"# A changed\n");
    original(&root, "x/c.md", b"# C\n");
    run(&root, &["import", "docs"], true);

    let error = run(&root, &["adopt", "x", "--expect", "plan.json"], false);
    assert_eq!(
        error["error"]["message"],
        "the plan is for \"record\", not adopt"
    );
    let recorded = record(&root, &["x", "--expect", "plan.json"], true);
    assert_eq!(recorded["recorded"], json!(["x/b.md"]));
    assert_eq!(
        recorded["skipped"],
        json!([
            {"document_id":"x/a.md","state":"needs_record","reason":"changed_since_plan"},
            {"document_id":"x/c.md","state":"needs_record","reason":"not_planned"}
        ])
    );
    // --expect also narrows one document ID.
    let one = record(&root, &["x/c.md", "--expect", "plan.json"], true);
    assert_eq!(one["recorded"], json!([]));
    assert_eq!(one["skipped"][0]["reason"], "not_planned");
}

#[test]
fn review_takes_the_adopted_documents_whose_edits_need_a_review() {
    let (_temp, root) = project();
    original(&root, "a.xlsx", &book("before"));
    original(&root, "b.xlsx", &book("kept"));
    run(&root, &["import", "docs"], true);
    record(&root, &["--all"], true);
    run(&root, &["adopt", "--all"], true);
    assert_eq!(
        states(&root),
        [
            ("a.xlsx".into(), "needs_review".into()),
            ("b.xlsx".into(), "needs_review".into()),
        ]
    );
    let initially_reviewed = run(&root, &["review", "--all", "--reviewer", "test"], true);
    assert_eq!(initially_reviewed["reviewed"], json!(["a.xlsx", "b.xlsx"]));

    let content = root.join(".arp/documents/a.xlsx/content/S.yml");
    let text = fs::read_to_string(&content).unwrap();
    assert!(text.contains("before"), "{text}");
    fs::write(&content, text.replace("before", "after")).unwrap();

    let reviewed = run(&root, &["review", "--all", "--reviewer", "test"], true);
    assert_eq!(reviewed["reviewed"], json!(["a.xlsx"]));
    assert_eq!(
        reviewed["skipped"],
        json!([{"document_id":"b.xlsx","state":"reviewed"}])
    );
    assert_eq!(reviewed["state"], "reviewed");
    assert_eq!(
        states(&root),
        [
            ("a.xlsx".into(), "reviewed".into()),
            ("b.xlsx".into(), "reviewed".into()),
        ]
    );
}

/// The value edits of `id` that change A1 of sheet S from `before` to `after`.
fn edit_a1(root: &Path, id: &str, before: &str, after: &str) {
    let status = run(root, &["status", id, "--include-hashes"], true);
    let source = arp4_cli::data::hash(&fs::read(root.join("docs").join(id)).unwrap());
    let edits = json!({"base":status["items"][0]["content"],"source_sha256":source,
        "actor":"fixture","reason":"Fixture edit",
        "edits":[{"sheet":"S","cell":"A1","before":before,"after":after}]});
    fs::write(root.join("edits.json"), serde_json::to_vec(&edits).unwrap()).unwrap();
    run(root, &["values", id, "--input", "edits.json"], true);
}

#[test]
fn adopt_takes_a_proposal_import_made_that_nobody_changed_as_extracted() {
    let (_temp, root) = project();
    original(&root, "x/a.xlsx", &book("first"));
    original(
        &root, "y/b.md", b"# B
",
    );
    original(&root, "y/c.xlsx", &book("first"));

    let imported = run(&root, &["import", "docs/x/a.xlsx"], true);
    assert_eq!(
        imported["next_actions"],
        json!(["arp4 documents adopt x/a.xlsx"]),
        "{imported}"
    );
    let adopted = run(&root, &["adopt", "x/a.xlsx"], true);
    assert_eq!(adopted["state"], "adopted_as_extracted", "{adopted}");
    assert!(!root.join(".arp/documents/x/a.xlsx/prompt.txt").exists());

    let imported = run(&root, &["import", "docs/y"], true);
    assert_eq!(
        imported["next_actions"],
        json!(["arp4 documents adopt y"]),
        "{imported}"
    );
    assert!(
        imported["summary"].get("next_actions").is_none(),
        "{imported}"
    );
    // Read before it is changed, it is told to be adopted before an edit.
    let read = run(&root, &["extraction-read", "y/c.xlsx", "--proposal"], true);
    assert_eq!(
        read["next_actions"],
        json!(["arp4 documents adopt y/c.xlsx"]),
        "{read}"
    );
    // A proposal changed after import is formed, and recorded before adoption.
    edit_a1(&root, "y/c.xlsx", "first", "second");
    let read = run(&root, &["extraction-read", "y/c.xlsx", "--proposal"], true);
    assert!(
        read["next_actions"][0]
            .as_str()
            .is_some_and(|action| action.starts_with("arp4 documents values y/c.xlsx --proposal")),
        "{read}"
    );
    // A cell not in the extraction of a document edited since is told where
    // what was edited is read.
    let missing = run(
        &root,
        &["extraction-read", "y/c.xlsx", "--proposal", "--cell", "Z9"],
        true,
    );
    assert_eq!(missing["missing"], json!(["Z9"]), "{missing}");
    assert!(
        missing["detail"]
            .as_str()
            .is_some_and(|message| message.contains("documents view y/c.xlsx --format md")),
        "{missing}"
    );
    let adopted = run(&root, &["adopt", "y"], true);
    assert_eq!(adopted["adopted"], json!(["y/b.md"]), "{adopted}");
    assert_eq!(
        adopted["skipped"][0]["document_id"], "y/c.xlsx",
        "{adopted}"
    );
    let refused = run(&root, &["adopt", "y/c.xlsx"], false);
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("holds more than import extracted")),
        "{refused}"
    );
    assert_eq!(
        states(&root),
        [
            ("x/a.xlsx".into(), "adopted_as_extracted".into()),
            ("y/b.md".into(), "adopted_as_extracted".into()),
            ("y/c.xlsx".into(), "needs_record".into()),
        ]
    );
}

#[test]
fn import_adopt_makes_documents_without_record_or_review() {
    let (_temp, root) = project();
    original(&root, "x/a.xlsx", &book("first"));
    original(&root, "x/b.md", b"# B\n");

    let imported = run(&root, &["import", "docs", "--adopt", "--full"], true);
    assert_eq!(imported["imported"], json!(["x/a.xlsx", "x/b.md"]));
    assert_eq!(imported["adopted"], json!(["x/a.xlsx", "x/b.md"]));
    assert_eq!(imported["not_adopted"], json!([]));
    assert_eq!(imported["state"], "adopted_as_extracted");
    assert!(!root.join(".arp/changes").exists());
    assert!(!root.join(".arp/work").exists());
    let formation: Value = serde_json::from_slice(
        &fs::read(root.join(".arp/documents/x/b.md/formation.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(formation["by"], "import");
    assert!(formation.get("actor").is_none());
    assert!(!root.join(".arp/documents/x/b.md/prompt.txt").exists());
    assert_eq!(
        states(&root),
        [
            ("x/a.xlsx".into(), "adopted_as_extracted".into()),
            ("x/b.md".into(), "adopted_as_extracted".into()),
        ]
    );
    // Nothing awaits a review, and the documents are not reviewed.
    let reviewed = run(&root, &["review", "--all", "--reviewer", "fixture"], true);
    assert_eq!(reviewed["reviewed"], json!([]));
    run(&root, &["check", "--require-reviewed"], false);
    let unchanged = run(&root, &["import", "docs", "--adopt"], true);
    assert_eq!(unchanged["state"], "unchanged");

    // A changed original is imported and adopted again.
    original(&root, "x/a.xlsx", &book("second"));
    let again = run(&root, &["import", "docs/x/a.xlsx", "--adopt"], true);
    assert_eq!(again["state"], "adopted_as_extracted", "{again}");
    assert_eq!(again["document"], ".arp/documents/x/a.xlsx");
    assert!(again.get("proposal").is_none());
    assert_eq!(
        states(&root)[0],
        ("x/a.xlsx".into(), "adopted_as_extracted".into())
    );

    // An edit makes it a document to review, which a new import does not replace.
    edit_a1(&root, "x/a.xlsx", "second", "edited");
    assert_eq!(states(&root)[0], ("x/a.xlsx".into(), "needs_review".into()));
    original(&root, "x/a.xlsx", &book("third"));
    let kept = run(&root, &["import", "docs/x/a.xlsx", "--adopt"], true);
    assert_eq!(kept["state"], "needs_record", "{kept}");
    assert_eq!(kept["not_adopted"], "edited");
    assert_eq!(kept["proposal"], ".arp/changes/x/a.xlsx");
    run(&root, &["discard", "x/a.xlsx"], true);

    // A reviewed document is kept too; the folder lists it with the reason.
    run(&root, &["review", "x/b.md", "--reviewer", "fixture"], true);
    assert_eq!(states(&root)[1], ("x/b.md".into(), "reviewed".into()));
    original(&root, "x/b.md", b"# B changed\n");
    original(&root, "x/c.md", b"# C\n");
    let folder = run(&root, &["import", "docs/x", "--adopt"], true);
    assert_eq!(folder["imported"], json!(["x/a.xlsx", "x/b.md", "x/c.md"]));
    assert_eq!(folder["adopted"], json!(["x/c.md"]));
    assert_eq!(
        folder["not_adopted"],
        json!([
            {"document_id":"x/a.xlsx","reason":"edited"},
            {"document_id":"x/b.md","reason":"reviewed"}
        ])
    );
    assert_eq!(folder["state"], "needs_record");
    // The lengths of the lists, which stay when a large response leaves them out.
    assert_eq!(
        folder["summary"],
        json!({"imported":3,"unchanged":0,"pending_proposals":0,"skipped":0,"failed":0,
               "unprotected":0,"converted":0,"missing":0,"adopted":1,"not_adopted":2})
    );
    // A kept proposal goes on through record and adopt as before.
    record(&root, &["x/b.md"], true);
    run(&root, &["adopt", "x/b.md"], true);
    let rows = states(&root);
    assert!(
        rows.contains(&("x/b.md".into(), "needs_review".into())),
        "{rows:?}"
    );
    assert!(
        rows.contains(&("x/c.md".into(), "adopted_as_extracted".into())),
        "{rows:?}"
    );
}

/// Rewrites the extraction of the adopted document `id` as the version
/// `version` of ARP would have stored it, with document.yml naming the stored
/// bytes: the parser it records names the program, so the bytes differ and
/// what the document reads as does not.
fn store_as_version(root: &Path, id: &str, version: &str) {
    let dir = root.join(".arp/documents").join(id);
    let path = dir.join("extraction.json");
    let text = fs::read_to_string(&path).unwrap();
    let current = format!("arp4-rust/{};", env!("CARGO_PKG_VERSION"));
    assert!(text.contains(&current), "{text}");
    let before = arp4_cli::data::hash(text.as_bytes());
    let text = text.replace(&current, &format!("arp4-rust/{version};"));
    fs::write(&path, &text).unwrap();
    let document = dir.join("document.yml");
    let record = fs::read_to_string(&document).unwrap();
    assert!(record.contains(&before), "{record}");
    let after = arp4_cli::data::hash(text.as_bytes());
    fs::write(&document, record.replace(&before, &after)).unwrap();
}

fn review_record(root: &Path, id: &str) -> Value {
    let path = root.join(".arp/documents").join(id).join("review.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn adopting_what_reads_as_the_reviewed_content_keeps_the_review() {
    let (_temp, root) = project();
    original(&root, "a.xlsx", &book("first"));
    original(&root, "b.md", b"# B\n");
    run(&root, &["import", "docs", "--adopt"], true);
    // Stored by an earlier version of ARP, and reviewed.
    for id in ["a.xlsx", "b.md"] {
        store_as_version(&root, id, "0.0.0-earlier");
        run(&root, &["review", id, "--reviewer", "fixture"], true);
    }
    let reviewed = review_record(&root, "a.xlsx");

    // Imported again by this version, the document is stored otherwise and
    // reads the same: it is adopted with its review.
    let again = run(
        &root,
        &["import", "docs/a.xlsx", "--force", "--adopt"],
        true,
    );
    assert_eq!(again["state"], "reviewed", "{again}");
    assert_eq!(again["document"], ".arp/documents/a.xlsx");
    let kept = review_record(&root, "a.xlsx");
    assert_eq!(kept["schema_version"], "2");
    assert_eq!(kept["reviewer"], "fixture");
    assert_eq!(kept["reading"], reviewed["reading"]);
    assert_ne!(kept["content"], reviewed["content"]);
    let formation: Value = serde_json::from_slice(
        &fs::read(root.join(".arp/documents/a.xlsx/formation.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(formation["by"], "import");
    run(&root, &["check", "a.xlsx", "--require-reviewed"], true);

    // A folder lists the documents whose review was kept; one imported as it
    // is stored already is unchanged.
    let folder = run(&root, &["import", "docs", "--force", "--adopt"], true);
    assert_eq!(folder["adopted"], json!(["b.md"]), "{folder}");
    assert_eq!(folder["reviews_kept"], json!(["b.md"]));
    assert_eq!(
        states(&root),
        [
            ("a.xlsx".into(), "reviewed".into()),
            ("b.md".into(), "reviewed".into()),
        ]
    );

    // Recorded and adopted, a proposal that reads the same keeps it too.
    store_as_version(&root, "b.md", "0.0.0-earlier");
    run(&root, &["review", "b.md", "--reviewer", "fixture"], true);
    run(&root, &["import", "docs/b.md", "--force"], true);
    record(&root, &["b.md"], true);
    let adopted = run(&root, &["adopt", "b.md"], true);
    assert_eq!(adopted["state"], "reviewed", "{adopted}");
    assert_eq!(adopted["review"], "kept");
    assert_eq!(states(&root)[1], ("b.md".into(), "reviewed".into()));

    // An import that reads otherwise than the reviewed content, without the
    // edit reviewed, is left to record.
    edit_a1(&root, "a.xlsx", "first", "edited");
    run(&root, &["review", "a.xlsx", "--reviewer", "fixture"], true);
    let edited = run(
        &root,
        &["import", "docs/a.xlsx", "--force", "--adopt"],
        true,
    );
    assert_eq!(edited["state"], "needs_record", "{edited}");
    assert_eq!(edited["not_adopted"], "reviewed");
    run(&root, &["discard", "a.xlsx"], true);

    // A review another version recorded lapses, and the document is
    // reviewed again.
    let path = root.join(".arp/documents/a.xlsx/review.json");
    let mut earlier = review_record(&root, "a.xlsx");
    earlier["schema_version"] = json!("1");
    earlier.as_object_mut().unwrap().remove("reading");
    fs::write(&path, serde_json::to_vec(&earlier).unwrap()).unwrap();
    assert_eq!(states(&root)[0], ("a.xlsx".into(), "needs_review".into()));
    run(&root, &["review", "a.xlsx", "--reviewer", "fixture"], true);
    assert_eq!(states(&root)[0], ("a.xlsx".into(), "reviewed".into()));
}

/// Exports `id`, confirms the layout of the exported workbook and applies it.
fn apply(root: &Path, id: &str) -> Value {
    let out = root.join(".arp/cache/export/out.xlsx");
    let _ = fs::remove_file(&out);
    let _ = fs::remove_file(root.join(".arp/cache/export/out.xlsx.report.json"));
    run(
        root,
        &["export", id, "--out", out.to_str().unwrap(), "--no-render"],
        true,
    );
    run(
        root,
        &[
            "apply",
            id,
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        true,
    )
}

#[test]
fn applying_no_edit_leaves_no_proposal() {
    let (_temp, root) = project();
    original(&root, "a.xlsx", &book("first"));
    run(&root, &["import", "docs", "--adopt"], true);
    run(&root, &["review", "a.xlsx", "--reviewer", "fixture"], true);

    // An original written back as it was is neither replaced nor extracted again.
    let before = fs::read(root.join("docs/a.xlsx")).unwrap();
    let unchanged = apply(&root, "a.xlsx");
    assert_eq!(unchanged["state"], "unchanged", "{unchanged}");
    assert!(unchanged.get("proposal").is_none(), "{unchanged}");
    assert!(!root.join(".arp/changes").exists());
    assert_eq!(fs::read(root.join("docs/a.xlsx")).unwrap(), before);
    assert_eq!(states(&root), [("a.xlsx".into(), "reviewed".into())]);

    // An applied edit is extracted again and adopted, leaving no proposal.
    edit_a1(&root, "a.xlsx", "first", "second");
    run(&root, &["review", "a.xlsx", "--reviewer", "fixture"], true);
    let applied = apply(&root, "a.xlsx");
    assert_eq!(applied["state"], "adopted", "{applied}");
    assert!(applied.get("proposal").is_none(), "{applied}");
    assert!(!root.join(".arp/changes").exists());
}

#[test]
fn saved_status_rows_follow_every_file_they_were_made_from() {
    let (_temp, root) = project();
    original(&root, "a.md", b"# A\n\nfirst\n");
    original(&root, "b.md", b"# B\n\nsecond\n");
    run(&root, &["import", "docs", "--adopt"], true);
    let state = |id: &str| {
        states(&root)
            .into_iter()
            .find(|(row, _)| row == id)
            .map(|(_, state)| state)
    };
    let first = states(&root);
    assert!(root.join(".arp/cache/status/rows.json").is_file());
    assert_eq!(states(&root), first);
    // The original changes and changes back.
    original(&root, "a.md", b"# A\n\nchanged\n");
    assert_eq!(state("a.md").as_deref(), Some("blocked"));
    original(&root, "a.md", b"# A\n\nfirst\n");
    assert_eq!(state("a.md").as_deref(), Some("adopted_as_extracted"));
    // A managed file of the document changes.
    let mappings = root.join(".arp/documents/b.md/mappings.yml");
    let saved = fs::read(&mappings).unwrap();
    fs::write(&mappings, b"not: [a mapping").unwrap();
    let invalid = run(&root, &["status", "b.md", "--full"], false);
    assert_eq!(invalid["items"][0]["state"], "invalid");
    // The row of a document that cannot be read tells the error, not where
    // the project lies on this machine.
    let invalid = run(&root, &["status", "b.md"], false);
    assert_eq!(invalid["items"][0]["state"], "invalid");
    assert!(invalid["items"][0]["error"].is_string(), "{invalid}");
    assert!(invalid["items"][0].get("directory").is_none(), "{invalid}");
    fs::write(&mappings, &saved).unwrap();
    assert_eq!(state("b.md").as_deref(), Some("adopted_as_extracted"));
    // A proposal follows the adopted document it is based on.
    original(&root, "a.md", b"# A\n\nproposed\n");
    run(&root, &["import", "docs/a.md"], true);
    let proposal = |root: &Path| -> String {
        run(root, &["status", "a.md", "--proposal", "--full"], true)["items"][0]["state"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let before = proposal(&root);
    let adopted = root.join(".arp/documents/a.md");
    let moved = root.join(".arp/documents/a.md.away");
    fs::rename(&adopted, &moved).unwrap();
    assert_ne!(proposal(&root), before);
    fs::rename(&moved, &adopted).unwrap();
    assert_eq!(proposal(&root), before);
    // The rows of a removed document go with it.
    fs::remove_file(root.join("docs/b.md")).unwrap();
    run(&root, &["remove", "b.md"], true);
    states(&root);
    let rows = fs::read_to_string(root.join(".arp/cache/status/rows.json")).unwrap();
    assert!(!rows.contains("b.md"), "{rows}");
}

#[test]
fn diff_pages_read_the_saved_changes_until_a_file_changes() {
    let (_temp, root) = project();
    let lines = |word: &str| -> Vec<u8> {
        (0..12)
            .map(|i| format!("# {word} {i}\n\n{word} line {i}.\n"))
            .collect::<String>()
            .into_bytes()
    };
    original(&root, "a.md", &lines("first"));
    run(&root, &["import", "docs/a.md", "--adopt"], true);
    original(&root, "a.md", &lines("second"));
    run(&root, &["import", "docs/a.md"], true);
    let full = run(&root, &["diff", "a.md", "--proposal", "--full"], true);
    let changes: Vec<Value> = full["comparisons"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["changes"].as_array().unwrap().clone())
        .collect();
    assert!(changes.len() > 3, "{full}");
    let page = |offset: usize| {
        run(
            &root,
            &[
                "diff",
                "a.md",
                "--proposal",
                "--limit",
                "2",
                "--offset",
                &offset.to_string(),
            ],
            true,
        )
    };
    let mut paged = vec![];
    let mut offset = Some(0);
    while let Some(at) = offset {
        let result = page(at);
        paged.extend(result["items"].as_array().unwrap().iter().map(|item| {
            let mut item = item.clone();
            item.as_object_mut().unwrap().remove("comparison");
            item
        }));
        offset = result["page"]["next_offset"].as_u64().map(|o| o as usize);
    }
    assert_eq!(paged, changes);
    assert_eq!(
        fs::read_dir(root.join(".arp/cache/diff")).unwrap().count(),
        1
    );
    // A change to the proposal is a new comparison.
    let first = page(0)["items"].clone();
    original(&root, "a.md", &lines("third"));
    run(&root, &["import", "docs/a.md", "--force"], true);
    assert_ne!(page(0)["items"], first);
    assert_eq!(
        fs::read_dir(root.join(".arp/cache/diff")).unwrap().count(),
        2
    );
}

#[test]
fn status_rows_tell_only_what_holds_and_take_folders_and_documents_not_adopted() {
    let (_tmp, root) = project();
    original(&root, "x/a.md", b"# A\n");
    original(&root, "x/b.md", b"# B\n");
    original(&root, "y/c.md", b"# C\n");
    // A project with nothing imported is told the import that starts it.
    let fresh = run(&root, &["status"], true);
    assert_eq!(
        fresh["next_actions"],
        json!(["arp4 documents import docs --adopt"]),
        "{fresh}"
    );
    run(&root, &["import", "docs", "--adopt"], true);
    assert!(run(&root, &["status"], true).get("next_actions").is_none());
    // A text document, edited in its original, is read with no value edit.
    let text = run(&root, &["extraction-read", "x/a.md"], true);
    assert!(text["base"].is_string(), "{text}");
    assert!(text.get("value_edit").is_none(), "{text}");
    assert!(text.get("values").is_none(), "{text}");
    original(&root, "x/b.md", b"# B\n\nchanged\n");
    original(&root, "x/new.md", b"# New\n");
    run(&root, &["import", "docs"], true);

    // A flag that is false, a count of none and an empty list are not shown.
    // The rows that tell their document and state alone are listed by state,
    // the adopted documents apart from the proposals; a row that tells more
    // stays an item.
    let all = run(&root, &["status"], true);
    assert_eq!(
        all["documents"],
        json!({"adopted_as_extracted":["x/a.md","y/c.md"]}),
        "{all}"
    );
    assert_eq!(
        all["proposals"],
        json!({"needs_record":["x/b.md","x/new.md"]}),
        "{all}"
    );
    assert_eq!(
        all["items"],
        json!([{"document_id":"x/b.md","state":"blocked","blockers":["source_changed"]}]),
        "{all}"
    );
    assert_eq!(all["page"]["returned"], 5);
    assert_eq!(
        all["summary"],
        json!({"adopted_as_extracted":2,"blocked":1,"needs_record":2})
    );
    // A page of two rows lists them the same way, with the next one named.
    let page = run(&root, &["status", "--limit", "2"], true);
    assert_eq!(
        page["documents"],
        json!({"adopted_as_extracted":["x/a.md"]}),
        "{page}"
    );
    assert_eq!(page["items"][0]["document_id"], "x/b.md");
    assert_eq!(page["page"]["next_offset"], 2);
    // More than twenty rows come on one page.
    for n in 0..25 {
        original(&root, &format!("many/{n:02}.md"), b"# M\n");
    }
    run(&root, &["import", "docs/many", "--adopt"], true);
    let many = run(&root, &["status", "many"], true);
    assert_eq!(
        many["documents"]["adopted_as_extracted"]
            .as_array()
            .unwrap()
            .len(),
        25
    );
    assert_eq!(many["page"]["next_offset"], Value::Null);
    assert!(many.get("items").is_none(), "{many}");
    // --full keeps every member.
    let full = run(&root, &["status", "--full"], true);
    let row = &full["items"][0];
    for key in [
        "no_changes",
        "structure_ready",
        "structure_outdated",
        "blockers",
        "pending",
    ] {
        assert!(row.get(key).is_some(), "{key}: {row}");
    }

    // A folder ID takes the documents and proposals below it.
    let folder = run(&root, &["status", "x"], true);
    assert_eq!(folder["page"]["total"], 4, "{folder}");
    assert_eq!(
        folder["summary"],
        json!({"adopted_as_extracted":1,"blocked":1,"needs_record":2})
    );
    let folder = run(&root, &["check", "y/"], true);
    // The row of a page of one stays an item.
    assert_eq!(
        folder["items"],
        json!([{"document_id":"y/c.md","state":"adopted_as_extracted"}])
    );

    // A document with a proposal too is shown by both rows; the adopted
    // document alone with --adopted, its proposal alone with --proposal.
    let both = run(&root, &["status", "x/b.md"], true);
    assert_eq!(both["page"]["total"], 2, "{both}");
    assert_eq!(
        both["proposals"]["needs_record"],
        json!(["x/b.md"]),
        "{both}"
    );
    let adopted = run(&root, &["status", "x/b.md", "--adopted"], true);
    assert_eq!(adopted["page"]["total"], 1, "{adopted}");
    assert!(adopted["items"][0].get("proposal").is_none(), "{adopted}");
    let proposal = run(&root, &["status", "x/b.md", "--proposal"], true);
    assert_eq!(proposal["page"]["total"], 1, "{proposal}");
    assert_eq!(proposal["items"][0]["proposal"], true, "{proposal}");
    // A document not adopted yet is shown by its proposal, as view shows it,
    // also when named by the path of its original.
    for name in ["x/new.md", "docs/x/new.md", "docs\\x\\new.md"] {
        let proposed = run(&root, &["check", name, "--include-hashes"], true);
        let row = &proposed["items"][0];
        assert_eq!(row["document_id"], "x/new.md", "{name}: {proposed}");
        assert_eq!(row["proposal"], true, "{proposed}");
        assert_eq!(row["state"], "needs_record");
        assert!(row["content"].is_string() && row["source_sha256"].is_string());
    }

    // An ID that names nothing tells what to name instead.
    let unknown = run(&root, &["status", "c.md"], false);
    assert_eq!(unknown["items"][0]["state"], "invalid");
    assert_eq!(
        unknown["items"][0]["error"],
        "no document or folder of that ID; the documents of that name are y/c.md"
    );
    original(&root, "y/later.md", b"# Later\n");
    // An original not imported yet is told so, with the command importing it,
    // named by its ID or its path.
    for name in ["y/later.md", "docs/y/later.md"] {
        let unread = run(&root, &["status", name], true);
        assert_eq!(
            unread["items"],
            json!([{"document_id":"y/later.md","original":"docs/y/later.md","state":"not_imported"}]),
            "{unread}"
        );
        assert_eq!(
            unread["next_actions"],
            json!(["arp4 documents import docs/y/later.md --adopt"])
        );
    }
    // check --require-reviewed does not take it as reviewed.
    run(&root, &["check", "y/later.md", "--require-reviewed"], false);
    let none = run(&root, &["status", "z/none.md"], false);
    assert_eq!(
        none["items"][0]["error"],
        "no document or folder of that ID; documents status lists the document IDs"
    );
    assert!(none["items"][0].get("directory").is_none(), "{none}");
}

#[test]
fn a_document_named_alone_is_the_one_of_its_proposal_and_adopted_document_it_has() {
    let (_tmp, root) = project();
    original(&root, "x/a.md", b"# A\n");
    original(&root, "x/b.md", b"# B\n");
    run(&root, &["import", "docs", "--adopt"], true);
    original(&root, "x/b.md", b"# B\n\nchanged\n");
    original(&root, "x/new.md", b"# New\n");
    run(&root, &["import", "docs"], true);
    let read = |id: &str, flags: &[&str], expected: bool| {
        let _ = fs::remove_file(root.join("read.json"));
        let mut args = vec!["extraction-read", id, "--out", "read.json"];
        args.extend(flags);
        run(&root, &args, expected)
    };
    let text = || fs::read_to_string(root.join("read.json")).unwrap();

    // A document with only a proposal, or only an adopted document, is that one.
    read("x/new.md", &[], true);
    assert!(text().contains("New"), "{}", text());
    read("x/a.md", &[], true);
    assert!(text().contains("A"), "{}", text());
    // A document with both is refused until one of the two is named.
    let refused = read("x/b.md", &[], false);
    assert_eq!(refused["error"]["code"], "ambiguous_document", "{refused}");
    let actions = refused["error"]["next_actions"].as_array().unwrap();
    assert_eq!(actions.len(), 2, "{refused}");
    for (action, flag) in actions.iter().zip(["--proposal", "--adopted"]) {
        let action = action.as_str().unwrap();
        assert!(
            action.ends_with(&format!("extraction-read x/b.md --out read.json {flag}")),
            "{action}"
        );
    }
    read("x/b.md", &["--proposal"], true);
    assert!(text().contains("changed"), "{}", text());
    read("x/b.md", &["--adopted"], true);
    assert!(!text().contains("changed"), "{}", text());
    // --adopted names nothing for a document not adopted yet.
    let none = read("x/new.md", &["--adopted"], false);
    assert!(
        none["error"]["message"]
            .as_str()
            .unwrap()
            .contains("x/new.md is not adopted yet: leave out --adopted"),
        "{none}"
    );
}

#[test]
fn folder_import_lists_what_needs_a_step_and_counts_the_rest() {
    let (_tmp, root) = project();
    original(&root, "a.md", b"# A\n");
    original(&root, "b.md", b"# B\n");
    let first = run(&root, &["import", "docs"], true);
    assert_eq!(first["imported"], json!(["a.md", "b.md"]));
    // A list of none is left out; the summary counts every list.
    for key in [
        "unchanged",
        "skipped",
        "failed",
        "missing",
        "unprotected",
        "pending_proposals",
    ] {
        assert!(first.get(key).is_none(), "{key}: {first}");
        assert_eq!(first["summary"][key], 0, "{first}");
    }
    assert_eq!(first["summary"]["imported"], 2);

    // Originals left as they were are counted, not listed; the proposals
    // that wait are.
    original(&root, "c.md", b"# C\n");
    let again = run(&root, &["import", "docs"], true);
    assert_eq!(again["imported"], json!(["c.md"]));
    assert!(again.get("unchanged").is_none(), "{again}");
    assert_eq!(again["summary"]["unchanged"], 2);
    assert_eq!(again["pending_proposals"], json!(["a.md", "b.md"]));
    let full = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(full["unchanged"], json!(["a.md", "b.md", "c.md"]));
    assert_eq!(full["imported"], json!([]));
}
