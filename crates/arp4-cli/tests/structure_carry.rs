//! `documents apply` carries a reviewed interpretation onto the original it
//! writes: rows and columns its operations insert or delete move the cells,
//! their IDs and header links, and rows or columns inserted into a table take
//! the shape of their neighbours, so the review stays valid.
use crate::support::document_fixture;
use crate::support::hard_cases;
use arp4_cli::{
    document_structure::{self as structure, Decision, StructureCommand},
    documents::Store,
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const ID: &str = "課題管理表.xlsx";
use crate::support::export_confirmation;
const SHEET: &str = "課題一覧";
const SUMMARY: &str = "集計";

/// The issue list (課題一覧: headers on rows 7-8 with merged groups, issues on
/// rows 9-15 grouped by the merged 工程 labels D9:D11 and D12:D15) adopted,
/// with its interpretation read by a person and, when `accept`, reviewed.
fn project(accept: bool) -> tempfile::TempDir {
    let original = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/office/issue-list.xlsx"),
    )
    .unwrap();
    project_with(ID, &original, accept)
}

/// `original` adopted as `id`, with its interpretation read by a person and,
/// when `accept`, reviewed.
fn project_with(id: &str, original: &[u8], accept: bool) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = Store::init(root, "docs").unwrap();
    fs::write(root.join("docs").join(id), original).unwrap();
    store.import(&root.join("docs").join(id)).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "carry test").unwrap();
    store.record(id, "test", "test", &prompt).unwrap();
    store.adopt(id).unwrap();
    let view = root.join("structure.yml");
    let mut value = store.structure(id, false).unwrap().0.to_value();
    for element in value["elements"].as_array_mut().unwrap() {
        element["reading"] =
            json!({"method":"human","actor":"reader","reason":"Checked against the original"});
        for cell in element["cells"].as_array_mut().unwrap() {
            if cell["role"] == "unassigned" {
                cell["role"] = json!("text");
            }
        }
    }
    document_fixture::write(&view, &value).unwrap();
    if accept {
        structure::execute(
            root,
            StructureCommand::Review {
                extraction: store.document(id).unwrap().join("extraction.json"),
                structure: view.clone(),
                decision: Decision::Accepted,
                actor: "structure-reviewer".into(),
                reason: "Checked tables and headers".into(),
            },
        )
        .unwrap();
    }
    store
        .save_structure(id, &document_fixture::read(&view, None).unwrap(), false)
        .unwrap();
    store.review(id, "test").unwrap();
    temp
}

fn documents(root: &Path, args: &[&str]) -> Value {
    let _candidate =
        (args.first() == Some(&"apply")).then(|| export_confirmation::prepare(root, args[1]));
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{args:?}: {value}");
    value
}

fn values(root: &Path, yaml: &str) -> String {
    let path = root.join("values.yml");
    fs::write(&path, yaml).unwrap();
    path.to_string_lossy().into_owned()
}

/// Reviews the edits, applies them, which adopts the new import, and returns
/// the apply response with the interpretation of the adopted document and its
/// replay report.
fn apply(root: &Path) -> (Value, Value, Value) {
    apply_to(root, ID)
}

fn apply_to(root: &Path, id: &str) -> (Value, Value, Value) {
    documents(root, &["review", id, "--reviewer", "reviewer"]);
    let applied = documents(
        root,
        &[
            "apply",
            id,
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
            "--full",
        ],
    );
    assert_eq!(applied["state"], "adopted", "{applied}");
    let store = Store::open(root).unwrap();
    let inspected = store.inspect(&store.document(id).unwrap(), false).unwrap();
    let (interpretation, report) = store
        .interpretation(&inspected)
        .unwrap()
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    let validation = structure::validate(root, &inspected.extraction, &interpretation).unwrap();
    assert_eq!(validation["valid"], true);
    let mut report = report;
    report["validation"] = validation;
    (applied, interpretation, report)
}

fn table(interpretation: &Value) -> &Value {
    interpretation["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["sheet"] == SHEET && e["kind"] == "table")
        .unwrap()
}

fn cell<'a>(element: &'a Value, address: &str) -> Option<&'a Value> {
    element["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == address)
}

fn headers(element: &Value, address: &str) -> Vec<String> {
    cell(element, address).unwrap_or_else(|| panic!("no cell {address}"))["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h.as_str().unwrap().to_owned())
        .collect()
}

/// The carried interpretation is ready: reviewed, every cell read, and no
/// element the parser had to infer again.
fn assert_carried(interpretation: &Value, report: &Value) {
    assert_eq!(interpretation["review"]["status"], "accepted", "{report}");
    assert_eq!(report["validation"]["ready"], true, "{report}");
    assert_eq!(report["validation"]["unresolved"], json!([]), "{report}");
    assert_eq!(report["conflicts"], json!([]), "{report}");
    assert!(
        interpretation["elements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| !e["id"].as_str().unwrap().contains("-fresh-")),
        "{interpretation}"
    );
    assert_eq!(report["carried"]["review"], "kept", "{report}");
}

/// The cells of the elements the carrying touched for `reason`.
fn carried_cells(carried: &Value, reason: &str) -> Vec<String> {
    let mut cells: Vec<String> = carried["affected"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "element" && item["reason"] == reason)
        .flat_map(|item| item["cells"].as_array().unwrap())
        .map(|cell| cell.as_str().unwrap().to_owned())
        .collect();
    cells.sort();
    cells
}

fn corrected_summary_project() -> tempfile::TempDir {
    let temp = project(false);
    let root = temp.path();
    let store = Store::open(root).unwrap();
    let mut interpretation = store.structure(ID, false).unwrap().0.to_value();
    assert!(
        interpretation["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|element| {
                element["sheet"] == SUMMARY
                    && element["kind"] == "table"
                    && cell(element, "B5").is_some()
            }),
        "the fixture must reproduce the parser's false table: {interpretation}"
    );

    for element in interpretation["elements"].as_array_mut().unwrap() {
        if element["sheet"] == SUMMARY && element["kind"] == "table" {
            element["kind"] = json!("text");
            element["reading"] = json!({
                "method": "human", "actor": "reader",
                "reason": "The summary is a labelled list, not a data table"
            });
            for cell in element["cells"].as_array_mut().unwrap() {
                cell["role"] = json!("text");
                cell["headers"] = json!([]);
            }
        }
    }
    let view = root.join("corrected-structure.yml");
    document_fixture::write(&view, &interpretation).unwrap();
    structure::execute(
        root,
        StructureCommand::Review {
            extraction: store.document(ID).unwrap().join("extraction.json"),
            structure: view.clone(),
            decision: Decision::Accepted,
            actor: "reviewer".into(),
            reason: "Checked the summary labels and values against the original".into(),
        },
    )
    .unwrap();
    store
        .save_structure(ID, &document_fixture::read(&view, None).unwrap(), false)
        .unwrap();
    temp
}

#[test]
fn a_false_table_stays_text_after_adding_a_row_and_reimporting_the_applied_original() {
    let temp = corrected_summary_project();
    let root = temp.path();
    let store = Store::open(root).unwrap();
    let row = values(root, "- {B: 合計, C: \"9\", D: \"9\"}\n");
    documents(
        root,
        &[
            "rows",
            "insert",
            ID,
            "--sheet",
            SUMMARY,
            "--after",
            "r8",
            "--id",
            "summary-total",
            "--reason",
            "集計行を追加",
            "--values",
            &row,
        ],
    );
    let (applied, reparsed, report) = apply(root);
    assert_eq!(applied["structure"]["by"], "apply", "{applied}");
    assert_eq!(report["conflicts"], json!([]), "{report}");
    let extraction = document_fixture::read(
        &store.document(ID).unwrap().join("extraction.json"),
        Some("extraction"),
    )
    .unwrap();
    let raw = structure::initialize(root, &crate::support::typed(&extraction))
        .unwrap()
        .to_value();
    assert!(
        raw["elements"].as_array().unwrap().iter().any(|element| {
            element["sheet"] == SUMMARY
                && element["kind"] == "table"
                && cell(element, "B5").is_some()
        }),
        "the fixture no longer reproduces the same raw parser error: {raw}"
    );
    assert!(
        !reparsed["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|element| { element["sheet"] == SUMMARY && element["kind"] == "table" }),
        "the parser's false table returned after apply: {reparsed}"
    );
    let corrected = reparsed["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["sheet"] == SUMMARY && cell(element, "B5").is_some())
        .unwrap();
    assert_eq!(corrected["kind"], "text");
    for address in ["B9", "C9", "D9"] {
        let added =
            cell(corrected, address).unwrap_or_else(|| panic!("missing {address}: {corrected}"));
        assert_eq!(added["role"], "text");
        assert_eq!(added["text_state"], "read");
    }
}

#[test]
fn a_column_inserted_into_a_corrected_false_table_stays_text() {
    let temp = corrected_summary_project();
    let root = temp.path();
    let column = values(root, "- {r5: 補足, r6: 確認中, r7: 対応中}\n");
    documents(
        root,
        &[
            "columns",
            "insert",
            ID,
            "--sheet",
            SUMMARY,
            "--after",
            "B",
            "--id",
            "summary-note",
            "--reason",
            "集計に補足列を追加",
            "--values",
            &column,
        ],
    );
    let (applied, interpretation, report) = apply(root);
    assert_eq!(applied["structure"]["by"], "apply", "{applied}");
    assert_eq!(report["conflicts"], json!([]), "{report}");
    assert!(
        !interpretation["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|element| element["sheet"] == SUMMARY && element["kind"] == "table"),
        "{interpretation}"
    );
    let corrected = interpretation["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["sheet"] == SUMMARY && cell(element, "B5").is_some())
        .unwrap();
    for address in ["C5", "C6", "C7"] {
        let added =
            cell(corrected, address).unwrap_or_else(|| panic!("missing {address}: {corrected}"));
        assert_eq!(added["role"], "text");
        assert_eq!(added["text_state"], "read");
    }
    assert_eq!(cell(corrected, "D5").unwrap()["role"], "text");
}

#[test]
fn editing_a_cell_in_a_corrected_false_table_keeps_the_correction_but_needs_review() {
    let temp = corrected_summary_project();
    let root = temp.path();
    let content = root
        .join(".arp/documents")
        .join(ID)
        .join("content/集計.yml");
    let mut page = document_fixture::read(&content, None).unwrap();
    page["blocks"]["table-1"]["rows"]["r6"]["B"] = json!("追加の課題");
    document_fixture::write(&content, &page).unwrap();
    let (applied, interpretation, report) = apply(root);
    assert_eq!(carried_cells(&applied["structure"], "changed"), ["s2-B6"]);
    assert_eq!(applied["structure"]["review"], "pending");
    assert_eq!(interpretation["review"]["status"], "pending");
    assert_eq!(report["conflicts"], json!([]), "{report}");
    let corrected = interpretation["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["sheet"] == SUMMARY && cell(element, "B6").is_some())
        .unwrap();
    assert_eq!(corrected["kind"], "text");
    assert_eq!(cell(corrected, "B6").unwrap()["role"], "text");
    assert_eq!(cell(corrected, "B6").unwrap()["text_state"], "read");
    assert!(
        !interpretation["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|element| element["sheet"] == SUMMARY && element["kind"] == "table")
    );
}

#[test]
fn a_corrected_false_table_survives_two_apply_and_reimport_cycles() {
    let temp = corrected_summary_project();
    let root = temp.path();
    let first = values(root, "- {B: 一回目, C: \"9\"}\n");
    documents(
        root,
        &[
            "rows",
            "insert",
            ID,
            "--sheet",
            SUMMARY,
            "--after",
            "r8",
            "--id",
            "summary-first",
            "--reason",
            "一回目の追加",
            "--values",
            &first,
        ],
    );
    let (_, first_interpretation, first_report) = apply(root);
    assert_eq!(first_report["conflicts"], json!([]), "{first_report}");
    assert!(
        first_interpretation["elements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|element| element["sheet"] != SUMMARY || element["kind"] != "table")
    );

    let second = values(root, "- {B: 二回目, C: \"10\"}\n");
    documents(
        root,
        &[
            "rows",
            "insert",
            ID,
            "--sheet",
            SUMMARY,
            "--after",
            "r9",
            "--id",
            "summary-second",
            "--reason",
            "二回目の追加",
            "--values",
            &second,
        ],
    );
    let (applied, interpretation, report) = apply(root);
    assert_eq!(applied["structure"]["by"], "apply", "{applied}");
    assert_eq!(report["conflicts"], json!([]), "{report}");
    assert!(
        interpretation["elements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|element| element["sheet"] != SUMMARY || element["kind"] != "table")
    );
    let corrected = interpretation["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["sheet"] == SUMMARY && cell(element, "B5").is_some())
        .unwrap();
    for address in ["B9", "C9", "B10", "C10"] {
        let added =
            cell(corrected, address).unwrap_or_else(|| panic!("missing {address}: {corrected}"));
        assert_eq!(added["role"], "text");
        assert_eq!(added["text_state"], "read");
    }
}

#[test]
fn a_row_added_below_a_table_joins_it_like_its_style_row() {
    let temp = project(true);
    let root = temp.path();
    let row = values(
        root,
        "- {B: \"8\", C: 2025/11/21, E: 仕様, F: 課題内容, J: 未着手}\n",
    );
    documents(
        root,
        &[
            "rows",
            "insert",
            ID,
            "--sheet",
            SHEET,
            "--after",
            "last",
            "--id",
            "add-8",
            "--reason",
            "課題No.8",
            "--values",
            &row,
        ],
    );
    let (applied, interpretation, report) = apply(root);
    documents(root, &["review", ID, "--reviewer", "test"]);
    assert_eq!(applied["structure"]["review"], "kept", "{applied}");
    assert_eq!(
        carried_cells(&applied["structure"], "added"),
        ["s1-B16", "s1-C16", "s1-E16", "s1-F16", "s1-J16"]
    );
    assert_carried(&interpretation, &report);
    let table = table(&interpretation);
    assert_eq!(headers(table, "B16"), ["s1-B7"]);
    // The row takes the links of row 15 on its own row: its No names it, and
    // the 工程 label merged over D12:D15 does not reach row 16, whose D16 is empty.
    assert_eq!(headers(table, "J16"), ["s1-G7", "s1-J8", "s1-B16"]);
    assert_eq!(cell(table, "J16").unwrap()["role"], "data");
    assert!(cell(table, "D16").is_none());

    // The interpretation stays a reviewed snapshot that capture accepts.
    let extraction = root.join(".arp/documents").join(ID).join("extraction.json");
    let captured = root.join("captured.json");
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "capture", "--root"])
        .arg(root)
        .arg("--extraction")
        .arg(&extraction)
        .args(["--document", ID, "--out"])
        .arg(&captured)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn a_row_inserted_inside_a_table_moves_the_rows_below_and_joins_the_merged_group() {
    let temp = project(true);
    let root = temp.path();
    let row = values(root, "- {B: \"4.5\", E: 仕様, F: 追加の課題, J: 未着手}\n");
    documents(
        root,
        &[
            "rows",
            "insert",
            ID,
            "--sheet",
            SHEET,
            "--after",
            "r12",
            "--id",
            "mid",
            "--reason",
            "途中に追加",
            "--values",
            &row,
        ],
    );
    let (applied, interpretation, report) = apply(root);
    assert_carried(&interpretation, &report);
    assert!(applied["structure"]["moved"].as_u64().unwrap() > 0);
    let table = table(&interpretation);
    // Rows 13-15 moved to 14-16 with their IDs and links.
    assert_eq!(headers(table, "G16"), ["s1-G7", "s1-G8", "s1-B16"]);
    assert!(cell(table, "G15").is_some_and(|c| c["id"] == "s1-G15"));
    // The new row 13 lies inside the grown D12:D16 and takes its own No.
    assert_eq!(headers(table, "J13"), ["s1-G7", "s1-J8", "s1-B13"]);
}

#[test]
fn an_element_whose_rows_are_all_deleted_is_removed_with_the_cells_it_lost() {
    let temp = project(true);
    let root = temp.path();
    documents(
        root,
        &[
            "rows",
            "delete",
            ID,
            "--sheet",
            SUMMARY,
            "--from",
            "r2",
            "--reason",
            "表題を削除",
        ],
    );
    let (applied, interpretation, report) = apply(root);
    assert_carried(&interpretation, &report);
    assert!(
        applied["structure"]["affected"]
            .as_array()
            .unwrap()
            .contains(
                &json!({"kind":"element","id":"sheet-2","reason":"removed","cells":["s2-B2"]})
            ),
        "{applied}"
    );
}

#[test]
fn deleted_rows_leave_the_table_and_the_rows_below_move_up() {
    let temp = project(true);
    let root = temp.path();
    documents(
        root,
        &[
            "rows",
            "delete",
            ID,
            "--sheet",
            SHEET,
            "--from",
            "r10",
            "--reason",
            "課題No.2を削除",
        ],
    );
    let (applied, interpretation, report) = apply(root);
    assert_carried(&interpretation, &report);
    assert_eq!(carried_cells(&applied["structure"], "removed").len(), 8);
    let table = table(&interpretation);
    // Issue 7, row 15 before, is row 14 now, with its No as its label.
    assert_eq!(cell(table, "B14").unwrap()["id"], "s1-B14");
    assert_eq!(headers(table, "J14"), ["s1-G7", "s1-J8", "s1-B14"]);
    assert!(cell(table, "B15").is_none());
}

#[test]
fn a_column_inserted_inside_a_header_group_joins_it() {
    let temp = project(true);
    let root = temp.path();
    let column = values(root, "- {r8: 確認者, r9: 佐藤, r15: 佐藤}\n");
    documents(
        root,
        &[
            "columns",
            "insert",
            ID,
            "--sheet",
            SHEET,
            "--after",
            "H",
            "--id",
            "checker",
            "--reason",
            "確認者の列",
            "--values",
            &column,
        ],
    );
    let (_, interpretation, report) = apply(root);
    assert_carried(&interpretation, &report);
    let table = table(&interpretation);
    // The new column I sits inside the grown 対応 group G7:K7.
    assert_eq!(cell(table, "I8").unwrap()["role"], "column_header");
    assert_eq!(headers(table, "I8"), ["s1-G7"]);
    assert_eq!(headers(table, "I9"), ["s1-G7", "s1-I8", "s1-B9"]);
    // The columns right of it moved with their links.
    assert_eq!(headers(table, "K15"), ["s1-G7", "s1-K8", "s1-B15"]);
}

#[test]
fn a_deleted_column_leaves_the_table_with_its_header_links() {
    let temp = project(true);
    let root = temp.path();
    documents(
        root,
        &[
            "columns",
            "delete",
            ID,
            "--sheet",
            SHEET,
            "--from",
            "D",
            "--reason",
            "工程の列を削除",
        ],
    );
    let (_, interpretation, report) = apply(root);
    assert_carried(&interpretation, &report);
    let table = table(&interpretation);
    // 対応 (G7:J7) is F7:I7 now, and no cell links to a 工程 label.
    assert_eq!(headers(table, "I15"), ["s1-F7", "s1-I8", "s1-B15"]);
}

#[test]
fn changed_values_and_cells_outside_the_tables_need_review_again() {
    // A value edit keeps its cell in the table, reading the new value; the
    // review is needed again to confirm the table still reads it right.
    let temp = project(true);
    let root = temp.path();
    let content = root
        .join(".arp/documents")
        .join(ID)
        .join("content/課題一覧.yml");
    let mut page = document_fixture::read(&content, None).unwrap();
    page["blocks"]["table-1"]["rows"]["r15"]["J"] = json!("完了");
    document_fixture::write(&content, &page).unwrap();
    let (applied, interpretation, _) = apply(root);
    assert_eq!(carried_cells(&applied["structure"], "changed"), ["s1-J15"]);
    assert_eq!(applied["structure"]["review"], "pending");
    assert_eq!(interpretation["review"]["status"], "pending");
    assert_eq!(
        cell(table(&interpretation), "J15").unwrap()["text_state"],
        "read"
    );
    assert!(
        applied["structure"]["affected"]
            .as_array()
            .unwrap()
            .contains(&json!({"kind":"element","id":table(&interpretation)["id"],"reason":"changed","cells":["s1-J15"]})),
        "{applied}"
    );
    assert!(
        interpretation["elements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| !e["id"].as_str().unwrap().contains("-fresh-"))
    );

    // A row inserted above the table is no part of it: the new cell joins the
    // text around it, and the review is needed again.
    let temp = project(true);
    let root = temp.path();
    let row = values(root, "- {B: 注記}\n");
    documents(
        root,
        &[
            "rows", "insert", ID, "--sheet", SHEET, "--after", "r4", "--reason", "注記",
            "--values", &row,
        ],
    );
    let (applied, interpretation, report) = apply(root);
    assert_eq!(applied["structure"]["review"], "pending", "{applied}");
    assert_eq!(interpretation["review"]["status"], "pending");
    assert_eq!(report["validation"]["valid"], true);
    // The table itself moved down a row, intact.
    assert_eq!(headers(table(&interpretation), "B16"), ["s1-B8"]);
}

#[test]
fn reimporting_unchanged_applied_excel_keeps_pending_carry_and_review() {
    let temp = project(true);
    let root = temp.path();
    let content = fs::read_dir(root.join(".arp/documents").join(ID).join("content"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| document_fixture::read(path, None).unwrap()["title"] == SHEET)
        .unwrap();
    let mut page = document_fixture::read(&content, None).unwrap();
    page["blocks"]["table-1"]["rows"]["r15"]["J"] = json!("complete");
    document_fixture::write(&content, &page).unwrap();
    let (applied, _, _) = apply(root);
    assert_eq!(applied["structure"]["review"], "pending");
    assert!(
        !applied["structure"]["affected"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let store = Store::open(root).unwrap();
    store.review(ID, "reviewer").unwrap();
    let current = store.document(ID).unwrap();
    let mappings = fs::read(current.join("mappings.yml")).unwrap();
    let review = fs::read(current.join("review.json")).unwrap();
    let repeated = documents(root, &["import", ID]);
    assert_eq!(repeated["state"], "unchanged");
    assert_eq!(repeated["pending_proposal"], false);
    assert_eq!(fs::read(current.join("mappings.yml")).unwrap(), mappings);
    assert_eq!(fs::read(current.join("review.json")).unwrap(), review);
    assert!(!root.join(".arp/changes").join(ID).exists());

    // Reextracted, the carried interpretation reproduces the adopted one.
    let forced = documents(root, &["import", ID, "--force"]);
    assert_eq!(forced["state"], "unchanged");
    assert!(!root.join(".arp/changes").join(ID).exists());
    assert_eq!(fs::read(current.join("mappings.yml")).unwrap(), mappings);
    assert_eq!(fs::read(current.join("review.json")).unwrap(), review);
}

#[test]
fn an_unreviewed_interpretation_is_carried_without_a_review() {
    let temp = project(false);
    let root = temp.path();
    let row = values(root, "- {B: \"8\", J: 未着手}\n");
    documents(
        root,
        &[
            "rows", "insert", ID, "--sheet", SHEET, "--after", "last", "--reason", "追加",
            "--values", &row,
        ],
    );
    let (applied, interpretation, report) = apply(root);
    assert_eq!(applied["structure"]["review"], "not_reviewed");
    assert_eq!(interpretation["review"]["status"], "pending");
    assert_eq!(report["conflicts"], json!([]));
    assert!(cell(table(&interpretation), "J16").is_some());
}

#[test]
fn a_row_inserted_inside_a_nested_table_joins_it_and_not_its_parent() {
    const NESTED: &str = "入れ子.xlsx";
    let case = hard_cases::cases()
        .into_iter()
        .find(|case| case.id == "N01")
        .unwrap();
    let temp = project_with(
        NESTED,
        &hard_cases::workbook(vec![("N01".into(), case.sheet)]),
        true,
    );
    let root = temp.path();
    let row = values(
        root,
        "- {D: 形式, E: 英数字以外, F: E004 顧客コードは英数字で入力してください}
",
    );
    documents(
        root,
        &[
            "rows",
            "insert",
            NESTED,
            "--sheet",
            "N01",
            "--after",
            "r5",
            "--id",
            "check",
            "--reason",
            "チェックを追加",
            "--values",
            &row,
        ],
    );
    let (_, interpretation, report) = apply_to(root, NESTED);
    assert_eq!(report["conflicts"], json!([]), "{report}");
    let tables: Vec<&Value> = interpretation["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "table")
        .collect();
    let owner = |address: &str| {
        tables
            .iter()
            .find(|t| cell(t, address).is_some())
            .map(|t| t["id"].as_str().unwrap())
    };
    let child = tables.iter().find(|t| cell(t, "D4").is_some()).unwrap();
    // The new row 6 is the child's; the parent keeps its own columns.
    for address in ["D6", "E6", "F6"] {
        assert_eq!(owner(address), child["id"].as_str(), "{address}");
    }
    assert_eq!(child["parent"]["element"].as_str(), owner("A3"));
    assert_eq!(headers(child, "F6"), ["s1-F4", "s1-D6"]);
    // The rows below moved, the second child with them.
    assert!(owner("D9").is_some_and(|id| id != child["id"]));
}
