//! `documents script`: a Python script that reads a workbook, chooses among
//! its cells and writes values and edit commands together, a failed script
//! that records nothing, runs undone and done again, and a script kept from
//! the host's files.
use arp4_cli::documents::Store;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path, process::Command};

/// A project holding the order workbook, adopted.
fn project() -> (tempfile::TempDir, Store) {
    let name = "order.xlsx";
    let bytes = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures")
            .join(name),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(temp.path().join("docs").join(name), bytes).unwrap();
    store.import(&temp.path().join("docs").join(name)).unwrap();
    fs::write(temp.path().join("prompt.txt"), "Synthetic fixture").unwrap();
    store
        .record(name, "fixture", "fixture", &temp.path().join("prompt.txt"))
        .unwrap();
    store.adopt(name).unwrap();
    (temp, store)
}

fn cli(store: &Store, args: &[&str], expected: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(&store.root)
        .args(["documents"])
        .args(args)
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(output.status.success(), expected, "{args:?}: {reply}");
    reply
}

/// Runs `script` on the order workbook.
fn run(store: &Store, script: &str, more: &[&str], expected: bool) -> Value {
    fs::write(store.root.join("edit.py"), script).unwrap();
    let mut args = vec![
        "script",
        "run",
        "order.xlsx",
        "--file",
        "edit.py",
        "--reason",
        "試験",
    ];
    args.extend(more);
    cli(store, &args, expected)
}

fn files(store: &Store) -> BTreeMap<String, Vec<u8>> {
    arp4_cli::data::files(&store.document("order.xlsx").unwrap())
        .unwrap()
        .into_iter()
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect()
}

fn content(store: &Store) -> String {
    fs::read_to_string(
        store
            .document("order.xlsx")
            .unwrap()
            .join("content/受注.yml"),
    )
    .unwrap()
}

/// A script reads the records of a table by their headings, chooses among
/// them and writes values without naming a cell or the value it held, runs
/// an edit command, and writes a formula to the row that command added.
#[test]
fn script_reads_chooses_and_writes_together() {
    let (_temp, store) = project();
    let reply = run(
        &store,
        r#"
changed = 0
for record in table("受注"):
    if record["商品"] == args["product"]:
        update(record, {"数量": record["数量"] + 2, "備考": "変更後"})
        changed += 1
added = run("rows insert", sheet="受注", after=3, count=1, style_from=3)
write("受注", "A4", "追加の商品")
write("受注", "E4", "=B4*C4", formula=True)
print(f"{changed} record, {added['operation']['kind']}")
"#,
        &["--arg", "product=保持する商品"],
        true,
    );
    assert_eq!(reply["state"], "written", "{reply}");
    // Two values of the record, and the two cells of the row added.
    assert_eq!(reply["values"], 4, "{reply}");
    assert_eq!(reply["commands"][0]["command"], "rows insert", "{reply}");
    assert_eq!(reply["output"][0], "1 record, insert_rows", "{reply}");
    assert_eq!(reply["run"], 1, "{reply}");
    let written = content(&store);
    assert!(
        written.contains("数量: 5")
            && written.contains("備考: 変更後")
            && written.contains("商品: 追加の商品")
            // The formula of the row added follows those above it: the
            // content tells the three rows the formula fills down.
            && written.contains("fill_down:\n        金額: 3"),
        "{written}"
    );
    // A product of floats is written without the noise of binary arithmetic:
    // 530 * 1.1 is 583, and 1200.5 * 1.1 is 1320.55.
    let rounded = run(
        &store,
        "write(\"受注\", \"C3\", 530 * 1.1)\nwrite(\"受注\", \"C2\", 1200.5 * 1.1)\n",
        &[],
        true,
    );
    assert_eq!(rounded["written"]["edits"][0]["after"], 583, "{rounded}");
    assert_eq!(
        rounded["written"]["edits"][1]["after"], 1320.55,
        "{rounded}"
    );
    // A script that sets what the cells hold writes nothing and keeps no run.
    let again = run(
        &store,
        "for record in table(\"受注\"):\n    update(record, {\"商品\": record[\"商品\"]})\n",
        &[],
        true,
    );
    assert_eq!(again["state"], "unchanged", "{again}");
    assert!(again.get("run").is_none(), "{again}");
    // --dry-run reports what the script would write and writes none of it.
    let before = files(&store);
    let planned = run(&store, "write(\"受注\", \"B2\", 9)\n", &["--dry-run"], true);
    assert_eq!(planned["state"], "planned", "{planned}");
    assert_eq!(planned["values"], 1, "{planned}");
    assert_eq!(files(&store), before);
}

/// A script that fails after it wrote leaves the document as it was: the
/// refusal names the line, the Python error and the refusal of the function
/// that failed, and no run is kept.
#[test]
fn failed_script_records_nothing() {
    let (_temp, store) = project();
    let before = files(&store);
    let refused = run(
        &store,
        r#"records = table("受注")
update(records[0], {"数量": 99})
run("rows insert", sheet="受注", after=3, count=1)
update(records[1], {"無い見出し": 1})
"#,
        &[],
        false,
    );
    let error = &refused["error"];
    assert_eq!(error["code"], "script_failed", "{refused}");
    assert_eq!(error["line"], 4, "{refused}");
    assert_eq!(error["error"]["code"], "heading_not_found", "{refused}");
    assert!(
        error["error"]["headings"]
            .as_array()
            .is_some_and(|headings| headings.iter().any(|heading| heading == "数量")),
        "{refused}"
    );
    assert_eq!(files(&store), before);
    // A value the workbook refuses when the script ends is refused the same.
    let refused = run(&store, "write(\"受注\", \"B2\", \"文字\")\n", &[], false);
    assert_eq!(refused["error"]["code"], "script_failed", "{refused}");
    assert_eq!(
        refused["error"]["error"]["code"], "value_type_mismatch",
        "{refused}"
    );
    assert_eq!(files(&store), before);
    // A script that does not parse names its line.
    let refused = run(
        &store,
        "for record in table(\"受注\")\n    pass\n",
        &[],
        false,
    );
    assert_eq!(refused["error"]["code"], "script_failed", "{refused}");
    assert_eq!(refused["error"]["line"], 1, "{refused}");
    let history = cli(&store, &["script", "history", "order.xlsx"], true);
    assert_eq!(history["runs"], serde_json::json!([]), "{history}");
    assert_eq!(history["can_undo"], false, "{history}");
}

/// A run is undone and done again: undo brings back the files before the
/// run, redo the files after it, and each is refused when the document
/// changed after the run. A new run drops the runs undone before it.
#[test]
fn script_runs_are_undone_and_redone() {
    let (_temp, store) = project();
    let before = files(&store);
    run(&store, "write(\"受注\", \"B2\", 7)\n", &[], true);
    let first = files(&store);
    run(&store, "write(\"受注\", \"B3\", 8)\n", &[], true);
    let second = files(&store);
    assert_ne!(first, second);

    let undone = cli(&store, &["script", "undo", "order.xlsx"], true);
    assert_eq!(undone["state"], "undone", "{undone}");
    assert_eq!(undone["run"], 2, "{undone}");
    assert_eq!(files(&store), first);
    cli(&store, &["script", "undo", "order.xlsx"], true);
    assert_eq!(files(&store), before);
    let nothing = cli(&store, &["script", "undo", "order.xlsx"], false);
    assert_eq!(nothing["error"]["code"], "nothing_to_undo", "{nothing}");

    let history = cli(&store, &["script", "history", "order.xlsx"], true);
    assert_eq!(history["runs"][0]["state"], "undone", "{history}");
    assert_eq!(history["can_redo"], true, "{history}");
    // The script of a run is kept to run again.
    let kept = store
        .root
        .join(history["runs"][0]["script"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(kept).unwrap(),
        "write(\"受注\", \"B2\", 7)\n"
    );

    let redone = cli(&store, &["script", "redo", "order.xlsx"], true);
    assert_eq!(redone["state"], "redone", "{redone}");
    assert_eq!(redone["run"], 1, "{redone}");
    assert_eq!(files(&store), first);
    cli(&store, &["script", "redo", "order.xlsx"], true);
    assert_eq!(files(&store), second);
    let nothing = cli(&store, &["script", "redo", "order.xlsx"], false);
    assert_eq!(nothing["error"]["code"], "nothing_to_redo", "{nothing}");

    // An edit after the run is not discarded by undo.
    let checked = cli(&store, &["check", "--include-hashes", "order.xlsx"], true);
    let row = &checked["items"][0];
    fs::write(
        store.root.join("values.json"),
        serde_json::json!({"base":row["content"],"source_sha256":row["source_sha256"],
            "actor":"fixture","reason":"後の編集",
            "edits":[{"sheet":"受注","cell":"F2","before":"変更前","after":"後の編集"}]})
        .to_string(),
    )
    .unwrap();
    cli(
        &store,
        &["values", "order.xlsx", "--input", "values.json"],
        true,
    );
    let later = files(&store);
    let refused = cli(&store, &["script", "undo", "order.xlsx"], false);
    assert_eq!(refused["error"]["code"], "document_changed", "{refused}");
    assert_eq!(files(&store), later);

    // A new run after an undo drops the run undone: it is not done again.
    let (_temp, store) = project();
    run(&store, "write(\"受注\", \"B2\", 7)\n", &[], true);
    cli(&store, &["script", "undo", "order.xlsx"], true);
    run(&store, "write(\"受注\", \"B3\", 8)\n", &[], true);
    let history = cli(&store, &["script", "history", "order.xlsx"], true);
    assert_eq!(
        history["runs"].as_array().map(Vec::len),
        Some(1),
        "{history}"
    );
    assert_eq!(history["can_redo"], false, "{history}");
}

/// A script reaches the document alone: it opens no file of the host and
/// lists no folder, and what it wrote before is not recorded.
#[test]
fn script_reaches_no_file_of_the_host() {
    let (_temp, store) = project();
    let before = files(&store);
    for script in [
        "write(\"受注\", \"B2\", 7)\nopen(\"docs/order.xlsx\", \"rb\")\n",
        "write(\"受注\", \"B2\", 7)\nopen(\"stolen.txt\", \"w\").write(\"x\")\n",
        "import os\nwrite(\"受注\", \"B2\", 7)\nprint(os.listdir(\".\"))\n",
        "import subprocess\n",
    ] {
        let refused = run(&store, script, &[], false);
        assert_eq!(
            refused["error"]["code"], "script_failed",
            "{script}: {refused}"
        );
        assert_eq!(files(&store), before, "{script}");
    }
    assert!(!store.root.join("stolen.txt").exists());
    // What a script writes passes the checks of a value edit: a formula
    // reaching outside the workbook is refused as it is there.
    let refused = run(
        &store,
        "write(\"受注\", \"F2\", '=WEBSERVICE(\"https://example.com/\")', formula=True)\n",
        &[],
        false,
    );
    assert_eq!(refused["error"]["code"], "script_failed", "{refused}");
    assert!(refused["error"]["error"]["code"].is_string(), "{refused}");
    assert_eq!(files(&store), before);
}

/// A run writing another number of values than --expect-values names is
/// refused with the values it wrote, and records nothing; a script's own
/// assert refuses the run the same way a failing script does.
#[test]
fn a_run_writing_other_than_the_values_expected_records_nothing() {
    let (_temp, store) = project();
    let before = files(&store);
    let every = "for record in table(\"受注\"):\n    update(record, {\"備考\": \"確認\"})\n";
    let refused = run(&store, every, &["--expect-values", "1"], false);
    let error = &refused["error"];
    assert_eq!(error["code"], "values_differ", "{refused}");
    assert_eq!(error["expected"], 1, "{refused}");
    assert_eq!(error["values"], 2, "{refused}");
    assert_eq!(error["written"][1]["target"]["cell"], "F3", "{refused}");
    assert_eq!(files(&store), before);
    // A dry run is held to the number too.
    let refused = run(&store, every, &["--expect-values", "1", "--dry-run"], false);
    assert_eq!(refused["error"]["code"], "values_differ", "{refused}");
    assert_eq!(files(&store), before);
    let refused = run(
        &store,
        "records = table(\"受注\")\nassert len(records) == 1, f\"{len(records)} records\"\n",
        &[],
        false,
    );
    assert_eq!(refused["error"]["code"], "script_failed", "{refused}");
    assert_eq!(refused["error"]["line"], 2, "{refused}");
    let history = cli(&store, &["script", "history", "order.xlsx"], true);
    assert_eq!(history["runs"], serde_json::json!([]), "{history}");

    let written = run(&store, every, &["--expect-values", "2"], true);
    assert_eq!(written["state"], "written", "{written}");
    assert_eq!(written["values"], 2, "{written}");
}

/// A run with --export records the review, exports the document and hands
/// apply as the next step, which writes the original. An output the export
/// would refuse is refused before the script records anything, and an
/// export refused after the run leaves the run recorded with what to do.
#[test]
fn a_run_exports_what_it_wrote() {
    let (_temp, store) = project();
    let export = |out: &str| {
        vec![
            "--export".to_owned(),
            format!(".arp/cache/export/{out}"),
            "--reviewer".to_owned(),
            "試験者".to_owned(),
            "--no-render".to_owned(),
        ]
    };
    let args = export("first.xlsx");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let reply = run(&store, "write(\"受注\", \"B2\", 7)\n", &args, true);
    assert_eq!(reply["state"], "written", "{reply}");
    assert_eq!(reply["run"], 1, "{reply}");
    assert_eq!(reply["export"]["state"], "written", "{reply}");
    assert_eq!(
        reply["export"]["output"], ".arp/cache/export/first.xlsx",
        "{reply}"
    );
    assert!(store.root.join(".arp/cache/export/first.xlsx").is_file());
    assert!(
        reply["next_actions"][0]
            .as_str()
            .is_some_and(|step| step.starts_with("arp4 documents apply order.xlsx")),
        "{reply}"
    );
    assert!(reply.get("check").is_none(), "{reply}");
    let applied = cli(
        &store,
        &[
            "apply",
            "order.xlsx",
            "--reviewer",
            "試験者",
            "--reason",
            "試験",
            "--layout-reviewed",
        ],
        true,
    );
    assert_eq!(applied["state"], "adopted", "{applied}");
    assert_eq!(applied["written"]["changes"][0]["cell"], "B2", "{applied}");

    // The output is taken: refused before the script runs.
    let before = files(&store);
    let refused = run(&store, "write(\"受注\", \"B2\", 8)\n", &args, false);
    assert_eq!(refused["error"]["code"], "output_exists", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("give --export")),
        "{refused}"
    );
    assert_eq!(files(&store), before);
    let history = cli(&store, &["script", "history", "order.xlsx"], true);
    assert_eq!(
        history["runs"].as_array().map(Vec::len),
        Some(1),
        "{history}"
    );
    // --export needs --reviewer, and is not given with --dry-run.
    let refused = run(
        &store,
        "write(\"受注\", \"B2\", 8)\n",
        &["--export", ".arp/cache/export/second.xlsx"],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_arguments", "{refused}");
    let args = export("second.xlsx");
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    args.push("--dry-run");
    let refused = run(&store, "write(\"受注\", \"B2\", 8)\n", &args, false);
    assert_eq!(refused["error"]["code"], "invalid_arguments", "{refused}");
    assert_eq!(files(&store), before);
}

/// A value edit with --export does as a run with it: the review is recorded,
/// the document exported, and apply, the next step, writes the original. An
/// output the export would refuse is refused before the edit is recorded.
#[test]
fn a_value_edit_exports_what_it_wrote() {
    let (_temp, store) = project();
    let hashes = cli(&store, &["check", "order.xlsx", "--include-hashes"], true);
    let item = &hashes["items"][0];
    let request = store.root.join("edit.json");
    std::fs::write(
        &request,
        serde_json::json!({"actor":"試験者","reason":"試験","base":item["content"],
            "source_sha256":item["source_sha256"],
            "edits":[{"sheet":"受注","cell":"B2","before":2,"after":7}]})
        .to_string(),
    )
    .unwrap();
    let input = request.to_str().unwrap();
    let edit = |out: &str, expected: bool| {
        cli(
            &store,
            &[
                "values",
                "order.xlsx",
                "--input",
                input,
                "--export",
                out,
                "--reviewer",
                "試験者",
                "--no-render",
            ],
            expected,
        )
    };
    let reply = edit(".arp/cache/export/value.xlsx", true);
    assert_eq!(reply["state"], "written", "{reply}");
    assert_eq!(reply["export"]["state"], "written", "{reply}");
    assert!(store.root.join(".arp/cache/export/value.xlsx").is_file());
    assert!(
        reply["next_actions"][0]
            .as_str()
            .is_some_and(|step| step.starts_with("arp4 documents apply order.xlsx")),
        "{reply}"
    );
    // apply writes it back for the reviewer the export recorded.
    let applied = cli(
        &store,
        &[
            "apply",
            "order.xlsx",
            "--reason",
            "試験",
            "--layout-reviewed",
        ],
        true,
    );
    assert_eq!(applied["state"], "adopted", "{applied}");
    assert_eq!(applied["reviewer"], "試験者", "{applied}");
    assert_eq!(applied["written"]["changes"][0]["cell"], "B2", "{applied}");
    // Without a review there is no reviewer to take.
    let refused = cli(
        &store,
        &[
            "apply",
            "order.xlsx",
            "--reason",
            "試験",
            "--layout-reviewed",
        ],
        false,
    );
    assert_eq!(refused["ok"], false, "{refused}");

    // The output is taken: refused before the edit is read.
    let before = files(&store);
    let refused = edit(".arp/cache/export/value.xlsx", false);
    assert_eq!(refused["error"]["code"], "output_exists", "{refused}");
    assert_eq!(files(&store), before);
}

/// Every command that edits a document takes --export: a row inserted, and
/// the steps of documents edit, are exported by the command recording them.
#[test]
fn a_row_edit_and_the_steps_of_an_edit_export_what_they_wrote() {
    let (_temp, store) = project();
    let reply = cli(
        &store,
        &[
            "rows",
            "insert",
            "order.xlsx",
            "--sheet",
            "受注",
            "--after",
            "3",
            "--reason",
            "試験",
            "--export",
            ".arp/cache/export/row.xlsx",
            "--reviewer",
            "試験者",
            "--no-render",
        ],
        true,
    );
    assert_eq!(reply["state"], "written", "{reply}");
    assert_eq!(reply["export"]["state"], "written", "{reply}");
    assert!(
        reply["next_actions"][0]
            .as_str()
            .is_some_and(|step| step.starts_with("arp4 documents apply order.xlsx")),
        "{reply}"
    );
    fs::write(
        store.root.join("steps.json"),
        r#"{"steps":[{"command":"rows insert","sheet":"受注","after":"2","reason":"試験"}]}"#,
    )
    .unwrap();
    let reply = cli(
        &store,
        &[
            "edit",
            "order.xlsx",
            "--steps",
            "steps.json",
            "--export",
            ".arp/cache/export/steps.xlsx",
            "--reviewer",
            "試験者",
            "--no-render",
        ],
        true,
    );
    assert_eq!(reply["export"]["state"], "written", "{reply}");
    assert!(store.root.join(".arp/cache/export/steps.xlsx").is_file());
    // A step takes no --export of its own.
    fs::write(
        store.root.join("steps.json"),
        r#"{"steps":[{"command":"rows insert","sheet":"受注","after":"2","reason":"試験","export":"x.xlsx","reviewer":"r"}]}"#,
    )
    .unwrap();
    let refused = cli(
        &store,
        &["edit", "order.xlsx", "--steps", "steps.json"],
        false,
    );
    assert_eq!(refused["ok"], false, "{refused}");
    // --dry-run writes nothing to export.
    let refused = cli(
        &store,
        &[
            "rows",
            "insert",
            "order.xlsx",
            "--sheet",
            "受注",
            "--after",
            "3",
            "--reason",
            "試験",
            "--dry-run",
            "--export",
            ".arp/cache/export/dry.xlsx",
            "--reviewer",
            "試験者",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_arguments", "{refused}");
}
