//! `documents rows` and `documents columns`: one command records the operation
//! and its content, validates them like check, and leaves nothing written when
//! it refuses.
use crate::support::document_fixture;
use crate::support::export_confirmation;
use crate::support::vba_project::vba_project;
use arp4_cli::{data, documents::Store, excel::Workbook};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    process::Command,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// An issue list on 課題 (header, three rows with a merged C3:C4, a total) and
/// 集計 referring to it. Style 1 is a bold bordered header, 2 a bordered cell
/// and 3 a bordered date.
fn issue_book(extra: &[(&str, &str)]) -> Vec<u8> {
    let text = |address: &str, style: u32, value: &str| {
        format!(r#"<c r="{address}" s="{style}" t="inlineStr"><is><t>{value}</t></is></c>"#)
    };
    let issues = format!(
        r#"<worksheet xmlns="{MAIN}"><dimension ref="A1:D5"/><sheetData><row r="1">{}{}{}{}</row><row r="2">{}<c r="B2" s="3"><v>45000</v></c>{}<c r="D2" s="2"><v>3</v></c></row><row r="3">{}<c r="B3" s="3"><v>45001</v></c>{}<c r="D3" s="2"><v>5</v></c></row><row r="4">{}<c r="B4" s="3"><v>45002</v></c><c r="C4" s="2"/><c r="D4" s="2"/></row><row r="5">{}<c r="D5" s="1"><f>SUM(D2:D4)</f><v>8</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="C3:C4"/></mergeCells></worksheet>"#,
        text("A1", 1, "No"),
        text("B1", 1, "起票日"),
        text("C1", 1, "区分"),
        text("D1", 1, "件数"),
        text("A2", 2, "1"),
        text("C2", 2, "仕様"),
        text("A3", 2, "2"),
        text("C3", 2, "外部"),
        text("A4", 2, "3"),
        text("A5", 1, "計"),
    );
    let summary = format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><f>課題!D5</f><v>8</v></c></row><row r="2"><c r="A2"><f>SUM(課題!D2:D4)</f><v>8</v></c></row></sheetData></worksheet>"#
    );
    let workbook = format!(
        r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="課題" sheetId="1" r:id="r1"/><sheet name="集計" sheetId="2" r:id="r2"/></sheets></workbook>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="r2" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="r3" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<styleSheet xmlns="{MAIN}"><fonts count="2"><font><sz val="11"/></font><font><b/><sz val="11"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="2"><border/><border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/></border></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="1" applyBorder="1"/><xf numFmtId="0" fontId="0" fillId="0" borderId="1" applyBorder="1"/><xf numFmtId="14" fontId="0" fillId="0" borderId="1" applyNumberFormat="1" applyBorder="1"/></cellXfs></styleSheet>"#
    );
    let mut parts = vec![
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#,
        ),
        ("xl/workbook.xml", workbook.as_str()),
        ("xl/_rels/workbook.xml.rels", rels.as_str()),
        ("xl/styles.xml", styles.as_str()),
        ("xl/worksheets/sheet1.xml", issues.as_str()),
        ("xl/worksheets/sheet2.xml", summary.as_str()),
    ];
    parts.extend_from_slice(extra);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A project holding `book` as `docs/<name>`, imported and, unless
/// `proposal_only`, adopted.
fn project(name: &str, book: Vec<u8>, proposal_only: bool) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    fs::write(root.join("docs").join(name), book).unwrap();
    let store = Store::open(root).unwrap();
    store.import(&root.join("docs").join(name)).unwrap();
    if !proposal_only {
        let prompt = root.join("prompt.txt");
        fs::write(&prompt, "sheet edit test").unwrap();
        store.record(name, "test", "test", &prompt).unwrap();
        store.adopt(name).unwrap();
    }
    temp
}

fn run(root: &Path, args: &[&str]) -> (bool, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "invalid JSON: {}; stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert!(output.stdout.len() <= 16 * 1024);
    assert_eq!(output.status.success(), value["ok"] == true, "{value}");
    (output.status.success(), value)
}

fn success(root: &Path, args: &[&str]) -> Value {
    let _candidate =
        (args.first() == Some(&"apply")).then(|| export_confirmation::prepare(root, args[1]));
    let (ok, value) = run(root, args);
    assert!(ok, "{args:?}: {value}");
    value
}

/// Runs a command that must be refused with `code` and leave the document as it was.
fn refused(root: &Path, document: &Path, args: &[&str], code: &str) -> Value {
    let before = records(document);
    let (ok, value) = run(root, args);
    assert!(!ok, "{args:?} was accepted: {value}");
    assert_eq!(value["error"]["code"], code, "{args:?}: {value}");
    assert_eq!(records(document), before, "{args:?} changed the document");
    value
}

/// Every file of a document directory.
fn records(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    data::files(dir)
        .unwrap()
        .into_iter()
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect()
}

fn values_file(root: &Path, name: &str, yaml: &str) -> String {
    let path = root.join(name);
    fs::write(&path, yaml).unwrap();
    path.to_string_lossy().into_owned()
}

fn part(package: &[u8], name: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(package)).unwrap();
    let mut text = String::new();
    archive
        .by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// Each cell of a sheet as (address, value, formula).
fn cells(book: &Workbook, sheet: usize) -> Vec<(String, Value, Value)> {
    book.sheet_values()[sheet]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["address"].as_str().unwrap().to_owned(),
                c["value"].clone(),
                c["formula"].clone(),
            )
        })
        .collect()
}

fn cell(address: &str, value: Value) -> (String, Value, Value) {
    (address.to_owned(), value, Value::Null)
}

fn formula(address: &str, value: Value, formula: &str) -> (String, Value, Value) {
    (address.to_owned(), value, json!(formula))
}

#[test]
fn inserted_rows_reach_the_original_with_typed_values_formats_and_moved_references() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let document = root.join(".arp/documents/issues.xlsx");
    // A number for the text column A, a date for the date column B and text
    // for the number column D all take the type of their column.
    let values = values_file(
        root,
        "row.yml",
        "- {A: 4, B: 2025/11/21, C: 仕様, D: \"8\"}\n",
    );
    let insert = [
        "rows",
        "insert",
        "issues.xlsx",
        "--sheet",
        "課題",
        "--after",
        "r4",
        "--id",
        "add-4",
        "--reason",
        "課題No.4を追加",
        "--values",
        &values,
    ];
    let before = records(&document);
    let planned = success(root, &[&insert[..], &["--dry-run"]].concat());
    assert_eq!(planned["state"], "planned");
    assert_eq!(records(&document), before, "a dry run writes nothing");
    assert_eq!(
        planned["operation"],
        json!({"id":"add-4","kind":"insert_rows","sheet":"課題","at":5,"count":1,"style_from":4,"reason":"課題No.4を追加"})
    );
    assert_eq!(
        planned["converted"],
        json!([
            {"key":"add-4-1/A","from":4,"to":"4"},
            {"key":"add-4-1/B","from":"2025/11/21","to":45982},
            {"key":"add-4-1/D","from":"8","to":8},
        ])
    );
    assert_eq!(planned["neighbors"]["above"]["key"], "r4");
    assert_eq!(planned["neighbors"]["below"]["key"], "r5");
    // The reply tells the values each new row is given, as written.
    let given = planned["written"]["add-4-1"].as_object().unwrap();
    assert_eq!(given["A"], "4", "{planned}");
    assert_eq!(given["D"], 8, "{planned}");

    let written = success(root, &insert);
    assert_eq!(written["state"], "written");
    assert_eq!(written["check"], json!({"state":"needs_review"}));
    assert_eq!(written["span"], json!({"first":"5","last":"5"}));
    assert!(
        written.get("content").is_none(),
        "hashes need --include-hashes"
    );
    let page = document_fixture::read(&document.join("content/課題.yml"), Some("content")).unwrap();
    assert_eq!(
        page["blocks"]["table-1"]["rows"]["add-4-1"],
        json!({"A":"4","B":45982,"C":"仕様","D":8})
    );
    // Repeating the command, e.g. after a timeout, changes nothing.
    let after = records(&document);
    let repeated = success(root, &insert);
    assert_eq!(repeated["state"], "unchanged");
    assert_eq!(records(&document), after);

    success(root, &["review", "issues.xlsx", "--reviewer", "reviewer"]);
    let applied = success(
        root,
        &[
            "apply",
            "issues.xlsx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
    );
    assert_eq!(applied["state"], "adopted", "{applied}");
    let original = fs::read(root.join("docs/issues.xlsx")).unwrap();
    let book = Workbook::from_bytes(original.clone()).unwrap();
    assert_eq!(
        cells(&book, 0)[14..],
        [
            cell("A5", json!("4")),
            cell("B5", json!(45982)),
            cell("C5", json!("仕様")),
            cell("D5", json!(8)),
            cell("A6", json!("計")),
            formula("D6", Value::Null, "SUM(D2:D4)"),
        ]
    );
    assert_eq!(
        cells(&book, 1),
        [
            formula("A1", json!(8), "課題!D6"),
            formula("A2", json!(8), "SUM(課題!D2:D4)"),
        ]
    );
    let sheet = part(&original, "xl/worksheets/sheet1.xml");
    // The new row takes the formats of row 4, including its empty cells, and
    // the recorded used range covers it.
    assert!(sheet.contains(r#"<c r="B5" s="3""#), "{sheet}");
    assert!(sheet.contains(r#"<c r="A5" s="2""#), "{sheet}");
    assert!(sheet.contains(r#"<dimension ref="A1:D6"/>"#), "{sheet}");
    assert!(sheet.contains(r#"<mergeCell ref="C3:C4"/>"#), "{sheet}");
    let adopted = document_fixture::read(
        &root.join(".arp/documents/issues.xlsx/content/課題.yml"),
        Some("content"),
    )
    .unwrap();
    assert_eq!(
        adopted["blocks"]["table-1"]["rows"]["add-4-1"],
        json!({"A":"4","B":45982,"C":"仕様","D":8})
    );
}

/// A new row keyed by the headings of its table goes in the columns of those
/// headings, so an agent writes it without reading the sheet for its letters.
#[test]
fn inserted_rows_take_values_by_the_headings_of_their_table() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let document = root.join(".arp/documents/issues.xlsx");
    let insert = |values: &str| {
        vec![
            "rows".to_owned(),
            "insert".to_owned(),
            "issues.xlsx".to_owned(),
            "--sheet".to_owned(),
            "課題".to_owned(),
            "--after".to_owned(),
            "r4".to_owned(),
            "--id".to_owned(),
            "add-4".to_owned(),
            "--reason".to_owned(),
            "課題No.4を追加".to_owned(),
            "--values".to_owned(),
            values.to_owned(),
            "--dry-run".to_owned(),
        ]
    };
    fn args(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    let by_headings = values_file(
        root,
        "row.yml",
        "- {No: 4, 起票日: 2025/11/21, 区分: 仕様, 件数: \"8\"}\n",
    );
    let planned = success(root, &args(&insert(&by_headings)));
    assert_eq!(
        planned["written"]["add-4-1"],
        json!({"A":"4","B":45982,"C":"仕様","D":8}),
        "{planned}"
    );

    // A key that is no heading of the table is refused and names the way out.
    let unknown = values_file(root, "unknown.yml", "- {No: 4, 担当: 佐藤}\n");
    let refusal = refused(root, &document, &args(&insert(&unknown)), "invalid_values");
    let message = refusal["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("担当") && message.contains("column letters"),
        "{message}"
    );

    // --export given without a file exports to the original's name in
    // .arp/cache/export, and the next export to a numbered one beside it.
    let mut write = insert(&by_headings);
    write.pop();
    write.extend(["--export", "--reviewer", "agent", "--no-render"].map(String::from));
    let written = success(root, &args(&write));
    assert!(
        root.join(".arp/cache/export/issues.xlsx").is_file(),
        "{written}"
    );
    let again = success(root, &["export", "issues.xlsx", "--out", "--no-render"]);
    assert!(
        root.join(".arp/cache/export/issues-2.xlsx").is_file(),
        "{again}"
    );
    // A bare file name goes there too, not into the working folder; the
    // document is named without its extension.
    let named = success(
        root,
        &["export", "issues", "--out", "ledger.xlsx", "--no-render"],
    );
    assert!(
        root.join(".arp/cache/export/ledger.xlsx").is_file(),
        "{named}"
    );
    assert!(!root.join("ledger.xlsx").exists());
    // and a name without an extension takes the original's.
    let bare = success(
        root,
        &["export", "issues", "--out", "ledger-2", "--no-render"],
    );
    assert!(
        root.join(".arp/cache/export/ledger-2.xlsx").is_file(),
        "{bare}"
    );
}

#[test]
fn empty_cells_of_the_style_row_are_formatted_too() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let values = values_file(root, "row.yml", "- {A: \"4\"}\n");
    success(
        root,
        &[
            "rows",
            "insert",
            "issues.xlsx",
            "--sheet",
            "課題",
            "--after",
            "r4",
            "--reason",
            "add",
            "--values",
            &values,
        ],
    );
    success(root, &["review", "issues.xlsx", "--reviewer", "reviewer"]);
    let output = root.join(".arp/cache/export/styled.xlsx");
    success(
        root,
        &[
            "export",
            "issues.xlsx",
            "--out",
            output.to_str().unwrap(),
            "--no-render",
        ],
    );
    let sheet = part(&fs::read(output).unwrap(), "xl/worksheets/sheet1.xml");
    let row = &sheet[sheet.find(r#"<row r="5""#).unwrap()..];
    let row = &row[..row.find("</row>").unwrap()];
    assert!(row.contains(r#"<c r="B5" s="3"/>"#), "{row}");
    assert!(row.contains(r#"<c r="C5" s="2"/>"#), "{row}");
    assert!(row.contains(r#"<c r="D5" s="2"/>"#), "{row}");
}

#[test]
fn row_edits_refuse_mistakes_without_writing() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let document = root.join(".arp/documents/issues.xlsx");
    let row = |yaml: &str| values_file(root, "row.yml", yaml);
    let insert = |after: &str, values: &str, extra: &[&str]| -> Vec<String> {
        let mut args: Vec<String> = [
            "rows",
            "insert",
            "issues.xlsx",
            "--sheet",
            "課題",
            "--after",
            after,
            "--reason",
            "add",
            "--values",
            values,
        ]
        .map(str::to_owned)
        .to_vec();
        args.extend(extra.iter().map(|a| (*a).to_owned()));
        args
    };
    let call = |args: Vec<String>, code: &str| {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        refused(root, &document, &args, code)
    };
    let one = values_file(root, "one.yml", "- {A: \"4\"}\n");
    let error = call(
        [
            "rows",
            "insert",
            "issues.xlsx",
            "--sheet",
            "Sheet9",
            "--after",
            "last",
            "--reason",
            "add",
        ]
        .map(str::to_owned)
        .to_vec(),
        "sheet_not_found",
    );
    assert_eq!(error["error"]["sheets"], json!(["課題", "集計"]));
    let error = call(
        insert("r4", &row("- {D: 多い}\n"), &[]),
        "value_type_mismatch",
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("add-rows-1-1/D"),
        "{error}"
    );
    call(
        insert("r4", &row("- {B: 11月}\n"), &[]),
        "value_type_mismatch",
    );
    // Inserted inside C3:C4, the new row 4 is covered by the grown merge.
    let error = call(
        insert("r3", &row("- {C: 外部}\n"), &[]),
        "merged_non_anchor",
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("C3:C5"),
        "{error}"
    );
    call(insert("r4", &one, &["--count", "2"]), "count_mismatch");
    call(insert("r9", &one, &[]), "invalid_position");
    call(
        insert("r4", &one, &["--id", "bad id"]),
        "invalid_operation_id",
    );
    call(
        insert("r4", &one, &["--base", &"0".repeat(64)]),
        "base_changed",
    );
    call(insert("r4", &row("- {A: [1]}\n"), &[]), "invalid_values");
    call(insert("r4", &row("- {r4: \"4\"}\n"), &[]), "invalid_values");
    call(
        [
            "rows",
            "delete",
            "issues.xlsx",
            "--sheet",
            "課題",
            "--from",
            "add-rows-1-1",
            "--reason",
            "drop",
        ]
        .map(str::to_owned)
        .to_vec(),
        "invalid_position",
    );

    // The same ID with other settings is refused; the recorded one stays.
    success(
        root,
        &insert("r4", &one, &["--id", "add"])
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    );
    let error = call(
        insert("r2", &one, &["--id", "add"]),
        "operation_id_conflict",
    );
    assert_eq!(error["error"]["recorded"]["at"], 5);

    // --base accepts the content hash check reports.
    let checked = success(root, &["check", "issues.xlsx", "--include-hashes"]);
    let base = checked["items"][0]["content"].as_str().unwrap().to_owned();
    let written = success(
        root,
        &insert("last", &one, &["--base", &base, "--include-hashes"])
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    );
    // After the total row (row 6 once row 5 is inserted), formatted like it.
    assert_eq!(written["operation"]["at"], 7);
    assert_eq!(written["operation"]["style_from"], 5);
    assert_eq!(written["operation"]["id"], "add-rows-1");
    assert_eq!(written["content"].as_str().unwrap().len(), 64);
    call(insert("r4", &one, &["--base", &base]), "base_changed");
}

/// `book` with `bytes` added as the part `name`.
fn with_binary_part(book: Vec<u8>, name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(book)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        zip.raw_copy_file(archive.by_index(index).unwrap()).unwrap();
    }
    zip.start_file(name, SimpleFileOptions::default()).unwrap();
    zip.write_all(bytes).unwrap();
    zip.finish().unwrap().into_inner()
}

fn part_bytes(book: &[u8], name: &str) -> Vec<u8> {
    let mut bytes = vec![];
    ZipArchive::new(Cursor::new(book))
        .unwrap()
        .by_name(name)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

#[test]
fn macro_workbooks_take_row_and_column_edits_once_their_code_is_accepted() {
    let project_bytes = vba_project(&[
        (
            "Module1",
            "Sub 集計()\n    ' Range(\"D5\") は合計\n    Worksheets(\"課題\").Range(\"D5\").Value = 0\n    MsgBox \"完了\"\n    Cells(i + 1, 4) = 1\nEnd Sub\n",
        ),
        ("Sheet1", "Private Sub Worksheet_Activate()\nEnd Sub\n"),
    ]);
    let temp = project(
        "macro.xlsm",
        with_binary_part(issue_book(&[]), "xl/vbaProject.bin", &project_bytes),
        false,
    );
    let root = temp.path();
    let document = root.join(".arp/documents/macro.xlsm");
    let insert = |extra: &[&str]| -> Vec<String> {
        [
            "rows",
            "insert",
            "macro.xlsm",
            "--sheet",
            "課題",
            "--after",
            "r4",
            "--reason",
            "add",
            "--id",
            "add-row",
        ]
        .iter()
        .chain(extra)
        .map(|s| s.to_string())
        .collect()
    };
    let args = insert(&[]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let error = refused(root, &document, &args, "vba_not_updated");
    let vba = &error["error"]["vba"];
    assert_eq!(
        vba["modules"],
        json!([{"name":"Module1","references":2},{"name":"Sheet1","references":0}]),
        "{error}"
    );
    assert_eq!(
        vba["references"],
        json!([
            {"module":"Module1","line":3,"text":"Worksheets(\"課題\").Range(\"D5\").Value = 0"},
            {"module":"Module1","line":5,"text":"Cells(i + 1, 4) = 1"},
        ])
    );
    assert_eq!(vba["references_total"], 2);
    refused(
        root,
        &document,
        &[
            "columns",
            "delete",
            "macro.xlsm",
            "--sheet",
            "課題",
            "--from",
            "B",
            "--reason",
            "drop",
        ],
        "vba_not_updated",
    );

    let args = insert(&["--vba-unchanged"]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let written = success(root, &args);
    assert_eq!(written["operation"]["vba_unchanged"], true);
    assert_eq!(written["vba"]["references_total"], 2);
    assert_eq!(success(root, &args)["state"], "unchanged");

    success(root, &["review", "macro.xlsm", "--reviewer", "reviewer"]);
    let output = root.join(".arp/cache/export/macro.xlsm");
    let report = success(
        root,
        &[
            "export",
            "macro.xlsm",
            "--out",
            output.to_str().unwrap(),
            "--no-render",
        ],
    );
    assert_eq!(report["vba"]["references_total"], 2, "{report}");
    let exported = fs::read(&output).unwrap();
    // The project stays byte for byte, while the cells below the row move.
    assert_eq!(part_bytes(&exported, "xl/vbaProject.bin"), project_bytes);
    let summary = part(&exported, "xl/worksheets/sheet2.xml");
    assert!(summary.contains("<f>課題!D6</f>"), "{summary}");
}

#[test]
fn vba_acceptance_needs_a_vba_project_that_is_reported_even_unread() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let error = refused(
        root,
        &root.join(".arp/documents/issues.xlsx"),
        &[
            "rows",
            "insert",
            "issues.xlsx",
            "--sheet",
            "課題",
            "--after",
            "r4",
            "--reason",
            "add",
            "--vba-unchanged",
        ],
        "invalid_arguments",
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no VBA project"),
        "{error}"
    );

    let temp = project(
        "macro.xlsm",
        issue_book(&[("xl/vbaProject.bin", "not a compound file")]),
        false,
    );
    let root = temp.path();
    let error = refused(
        root,
        &root.join(".arp/documents/macro.xlsm"),
        &[
            "rows",
            "insert",
            "macro.xlsm",
            "--sheet",
            "課題",
            "--after",
            "r4",
            "--reason",
            "add",
        ],
        "vba_not_updated",
    );
    assert!(
        error["error"]["vba"]["unreadable"]
            .as_str()
            .unwrap()
            .contains("not an OLE compound file"),
        "{error}"
    );
}

#[test]
fn deleted_rows_and_columns_leave_the_content_and_inserted_columns_enter_it() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let content = root.join(".arp/documents/issues.xlsx/content/課題.yml");
    let deleted = success(
        root,
        &[
            "rows",
            "delete",
            "issues.xlsx",
            "--sheet",
            "課題",
            "--from",
            "2",
            "--reason",
            "課題No.1を削除",
        ],
    );
    assert_eq!(deleted["check"]["state"], "needs_review");
    assert_eq!(deleted["neighbors"]["above"]["key"], "r1");
    assert_eq!(deleted["neighbors"]["below"]["key"], "r3");
    let rows =
        &document_fixture::read(&content, Some("content")).unwrap()["blocks"]["table-1"]["rows"];
    assert!(rows.get("r2").is_none(), "{rows}");
    // Row 2 is gone, so a value for it is refused.
    let refused_values = values_file(root, "column.yml", "- {r1: 備考, r2: x}\n");
    let (ok, error) = run(
        root,
        &[
            "columns",
            "insert",
            "issues.xlsx",
            "--sheet",
            "課題",
            "--after",
            "D",
            "--reason",
            "備考列",
            "--values",
            &refused_values,
        ],
    );
    assert!(!ok);
    assert_eq!(error["error"]["code"], "invalid_values");
    let values = values_file(root, "column.yml", "- {r1: 備考, r3: 確認中}\n");
    let inserted = success(
        root,
        &[
            "columns",
            "insert",
            "issues.xlsx",
            "--sheet",
            "課題",
            "--after",
            "D",
            "--id",
            "note",
            "--reason",
            "備考列",
            "--values",
            &values,
        ],
    );
    assert_eq!(inserted["span"], json!({"first":"E","last":"E"}));
    assert_eq!(inserted["keys"], json!(["note-1"]));
    success(
        root,
        &[
            "columns",
            "delete",
            "issues.xlsx",
            "--sheet",
            "課題",
            "--from",
            "b",
            "--reason",
            "起票日列を削除",
        ],
    );
    let rows =
        &document_fixture::read(&content, Some("content")).unwrap()["blocks"]["table-1"]["rows"];
    assert_eq!(
        rows["r1"],
        json!({"A":"No","C":"区分","D":"件数","note-1":"備考"})
    );
    assert_eq!(
        rows["r3"],
        json!({"A":"2","C":"外部","D":5,"note-1":"確認中"})
    );

    success(root, &["review", "issues.xlsx", "--reviewer", "reviewer"]);
    let output = root.join(".arp/cache/export/edited.xlsx");
    success(
        root,
        &[
            "export",
            "issues.xlsx",
            "--out",
            output.to_str().unwrap(),
            "--no-render",
        ],
    );
    let book = Workbook::open(&output).unwrap();
    assert_eq!(
        cells(&book, 0),
        [
            cell("A1", json!("No")),
            cell("B1", json!("区分")),
            cell("C1", json!("件数")),
            cell("D1", json!("備考")),
            cell("A2", json!("2")),
            cell("B2", json!("外部")),
            cell("C2", json!(5)),
            cell("D2", json!("確認中")),
            cell("A3", json!("3")),
            cell("A4", json!("計")),
            formula("C4", Value::Null, "SUM(C2:C3)"),
        ]
    );
    assert_eq!(
        cells(&book, 1),
        [
            formula("A1", json!(8), "課題!C4"),
            formula("A2", json!(8), "SUM(課題!C2:C3)"),
        ]
    );
}

#[test]
fn proposals_take_row_edits_before_record() {
    let temp = project("issues.xlsx", issue_book(&[]), true);
    let root = temp.path();
    let values = values_file(root, "row.yml", "- {A: \"5\", D: 1}\n- {A: \"6\"}\n");
    let written = success(
        root,
        &[
            "rows",
            "insert",
            "issues.xlsx",
            "--proposal",
            "--sheet",
            "課題",
            "--before",
            "r5",
            "--reason",
            "追加",
            "--values",
            &values,
        ],
    );
    assert_eq!(written["proposal"], true);
    assert_eq!(written["check"]["state"], "needs_record");
    // The edit saves the status it reports; inspecting again gives the same.
    let status = |root: &Path| {
        success(
            root,
            &[
                "status",
                "issues.xlsx",
                "--proposal",
                "--full",
                "--include-hashes",
            ],
        )["items"][0]
            .clone()
    };
    let saved = status(root);
    fs::remove_dir_all(root.join(".arp/cache/status")).unwrap();
    assert_eq!(status(root), saved);
    assert_eq!(written["span"], json!({"first":"5","last":"6"}));
    assert_eq!(written["keys"], json!(["add-rows-1-1", "add-rows-1-2"]));
    // Before row 5, the rows take the formats of row 4 above them.
    assert_eq!(written["operation"]["style_from"], 4);
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "rows added while shaping").unwrap();
    success(
        root,
        &[
            "record",
            "issues.xlsx",
            "--model",
            "test",
            "--actor",
            "test",
            "--prompt",
            prompt.to_str().unwrap(),
        ],
    );
    success(root, &["adopt", "issues.xlsx"]);
    success(root, &["review", "issues.xlsx", "--reviewer", "test"]);
    let output = root.join(".arp/cache/export/shaped.xlsx");
    success(
        root,
        &[
            "export",
            "issues.xlsx",
            "--out",
            output.to_str().unwrap(),
            "--no-render",
        ],
    );
    let book = Workbook::open(&output).unwrap();
    assert_eq!(
        cells(&book, 0)[14..],
        [
            cell("A5", json!("5")),
            cell("D5", json!(1)),
            cell("A6", json!("6")),
            cell("A7", json!("計")),
            formula("D7", Value::Null, "SUM(D2:D4)"),
        ]
    );
}

#[test]
fn images_add_records_a_picture_that_export_places_over_its_cells() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let document = root.join(".arp/documents/issues.xlsx");
    let image = b"\x89PNG\r\n\x1a\nsynthetic image";
    fs::create_dir_all(document.join("assets")).unwrap();
    fs::write(document.join("assets/logo.png"), image).unwrap();
    let add = |args: &[&'static str]| {
        let mut all = vec![
            "images",
            "add",
            "issues.xlsx",
            "--asset",
            "assets/logo.png",
            "--reason",
            "ロゴを追加",
        ];
        all.extend_from_slice(args);
        all
    };
    refused(
        root,
        &document,
        &add(&["--sheet", "無い", "--from", "F2", "--to", "H6"]),
        "sheet_not_found",
    );
    refused(
        root,
        &document,
        &add(&["--sheet", "課題", "--from", "H6", "--to", "F2"]),
        "invalid_image",
    );
    let mut missing = add(&["--sheet", "課題", "--from", "F2", "--to", "H6"]);
    missing[4] = "assets/none.png";
    refused(root, &document, &missing, "invalid_asset");
    let planned = success(
        root,
        &add(&["--sheet", "課題", "--from", "F2", "--to", "H6", "--dry-run"]),
    );
    assert_eq!(planned["state"], "planned");
    // A dry run stages nothing that outlives it; caches of what was read stay.
    assert!(!root.join(".arp/cache/export").exists());
    let args = add(&[
        "--sheet", "課題", "--from", "F2", "--to", "H6", "--id", "logo",
    ]);
    let written = success(root, &args);
    assert_eq!(written["state"], "written");
    assert_eq!(written["check"]["state"], "needs_review");
    assert_eq!(
        written["operation"],
        json!({"id":"logo","sheet":"課題","reason":"ロゴを追加","kind":"add_image",
            "asset":"assets/logo.png","anchor":{"from":{"cell":"F2"},"to":{"cell":"H6"}}})
    );
    assert_eq!(success(root, &args)["state"], "unchanged");
    let mut other = args.clone();
    other[10] = "G2";
    refused(root, &document, &other, "operation_id_conflict");
    success(root, &["review", "issues.xlsx", "--reviewer", "test"]);
    let output = root.join(".arp/cache/export/pictured.xlsx");
    success(
        root,
        &[
            "export",
            "issues.xlsx",
            "--out",
            output.to_str().unwrap(),
            "--no-render",
        ],
    );
    let package = fs::read(&output).unwrap();
    let mut media = vec![];
    ZipArchive::new(Cursor::new(&package))
        .unwrap()
        .by_name("xl/media/logo.png")
        .unwrap()
        .read_to_end(&mut media)
        .unwrap();
    assert_eq!(media, image);
    let drawing = part(&package, "xl/drawings/drawing1.xml");
    assert!(
        drawing.contains(
            "<xdr:from><xdr:col>5</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row>"
        ),
        "{drawing}"
    );
}

/// A Word document: a title, a paragraph, a table (a header and one shaded
/// row), a paragraph ending a section and a table whose two rows share a
/// vertically merged cell.
fn word_document() -> Vec<u8> {
    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let cell = |properties: &str, text: &str| {
        format!(
            r#"<w:tc><w:tcPr>{properties}</w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>{text}</w:t></w:r></w:p></w:tc>"#
        )
    };
    let body = format!(
        r#"<w:document xmlns:w="{W}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"><w:body><w:p w14:paraId="00000001"><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>表題</w:t></w:r></w:p><w:p w14:paraId="00000002"><w:r><w:rPr><w:i/></w:rPr><w:t>本文一</w:t></w:r></w:p><w:tbl><w:tr><w:trPr><w:tblHeader/></w:trPr>{}{}{}</w:tr><w:tr w14:paraId="00000003">{}{}{}</w:tr></w:tbl><w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>章末</w:t></w:r></w:p><w:tbl><w:tr>{}</w:tr><w:tr>{}</w:tr></w:tbl><w:sectPr/></w:body></w:document>"#,
        cell("", "品名"),
        cell("", "数量"),
        cell("", "単価"),
        cell(r#"<w:shd w:val="clear" w:fill="EEEEEE"/>"#, "既存品"),
        cell("", "1"),
        cell("", "100"),
        cell(r#"<w:vMerge w:val="restart"/>"#, "結合"),
        cell("<w:vMerge/>", ""),
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in [
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        ),
        ("word/document.xml", body),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Apply through the public protocol and adopt the freshly extracted proposal.
/// The confirmation is a synthetic protocol attestation, never a visual review.
fn scenario_apply(root: &Path, id: &str, round: u32) -> Vec<u8> {
    let source = root.join("docs").join(id);
    let original = fs::read(&source).unwrap();
    assert!(
        !run(
            root,
            &[
                "apply",
                id,
                "--reviewer",
                "fixture",
                "--reason",
                "fixture",
                "--layout-reviewed"
            ]
        )
        .0,
        "unreviewed apply accepted"
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    success(root, &["review", id, "--reviewer", "scenario"]);
    assert!(
        !run(
            root,
            &[
                "apply",
                id,
                "--reviewer",
                "fixture",
                "--reason",
                "fixture",
                "--layout-reviewed"
            ]
        )
        .0,
        "unconfirmed apply accepted"
    );
    let candidate = root.join(".arp/cache/export").join(format!("{round}-{id}"));
    success(
        root,
        &[
            "export",
            id,
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
    );
    let bytes = fs::read(&candidate).unwrap();
    assert_eq!(fs::read(&source).unwrap(), original);
    let (ok, applied) = run(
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
    );
    assert!(ok, "{applied}");
    assert_eq!(applied["state"], "adopted", "{applied}");
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(
        !run(
            root,
            &[
                "apply",
                id,
                "--reviewer",
                "fixture",
                "--reason",
                "fixture",
                "--layout-reviewed"
            ]
        )
        .0,
        "repeated apply accepted"
    );
    assert_eq!(fs::read(&source).unwrap(), bytes);
    success(root, &["check", id]);
    bytes
}

fn scenario_insert(root: &Path, id: &str, sheet: &str, after: &str, key: &str, values: &str) {
    let file = values_file(root, &format!("{key}.yml"), values);
    let args = [
        "rows",
        "insert",
        id,
        "--sheet",
        sheet,
        "--after",
        after,
        "--id",
        key,
        "--values",
        &file,
        "--reason",
        "compound scenario",
    ];
    let document = root.join(".arp/documents").join(id);
    let before = records(&document);
    success(root, &[&args[..], &["--dry-run"]].concat());
    assert_eq!(records(&document), before);
    success(root, &args);
    let written = records(&document);
    assert_eq!(success(root, &args)["state"], "unchanged");
    assert_eq!(records(&document), written);
}

fn xml_texts(package: &[u8], name: &str) -> Vec<String> {
    let xml = part(package, name);
    roxmltree::Document::parse(&xml)
        .unwrap()
        .descendants()
        .filter(|n| n.has_tag_name("t"))
        .filter_map(|n| n.text().map(str::to_owned))
        .collect()
}

#[test]
fn compound_excel_changes_survive_two_apply_cycles() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let original = fs::read(root.join("docs/issues.xlsx")).unwrap();
    scenario_insert(
        root,
        "issues.xlsx",
        "課題",
        "r2",
        "first",
        "- {A: 新規一, B: 2025/11/21, C: 内部, D: 7}\n",
    );
    scenario_insert(
        root,
        "issues.xlsx",
        "課題",
        "r4",
        "second",
        "- {A: 新規二, B: 2025/11/22, C: 仕様, D: 9}\n",
    );
    let first = scenario_apply(root, "issues.xlsx", 1);
    let sheet = part(&first, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("C4:C5"), "{sheet}");
    assert!(sheet.contains("SUM(D2:D5)"), "{sheet}");
    assert!(part(&first, "xl/worksheets/sheet2.xml").contains("課題!D7"));
    assert_eq!(
        part(&first, "xl/styles.xml"),
        part(&original, "xl/styles.xml")
    );
    scenario_insert(
        root,
        "issues.xlsx",
        "課題",
        "r2",
        "third",
        "- {A: 新規三, B: 2025/11/23, C: 内部, D: 11}\n",
    );
    let second = scenario_apply(root, "issues.xlsx", 2);
    let texts = xml_texts(&second, "xl/worksheets/sheet1.xml");
    for expected in ["新規一", "新規二", "新規三", "外部", "計"] {
        assert_eq!(texts.iter().filter(|s| s.as_str() == expected).count(), 1);
    }
    let sheet = part(&second, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("C5:C6"), "{sheet}");
    assert!(sheet.contains("SUM(D2:D6)"), "{sheet}");
    assert!(part(&second, "xl/worksheets/sheet2.xml").contains("課題!D8"));
    assert_eq!(
        part(&second, "xl/styles.xml"),
        part(&original, "xl/styles.xml")
    );
}

/// An Excel table Tbl on 明細 (A1:C3) whose 小計 column is calculated.
fn calculated_table_book() -> Vec<u8> {
    const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let row = |r: u32, name: &str, quantity: u32| {
        format!(
            r#"<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>{name}</t></is></c><c r="B{r}"><v>{quantity}</v></c><c r="C{r}"><f>Tbl[[#This Row],[数量]]*2</f><v>{}</v></c></row>"#,
            quantity * 2
        )
    };
    let sheet = format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><dimension ref="A1:C3"/><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>品名</t></is></c><c r="B1" t="inlineStr"><is><t>数量</t></is></c><c r="C1" t="inlineStr"><is><t>小計</t></is></c></row>{}{}</sheetData><tableParts count="1"><tablePart r:id="t1"/></tableParts></worksheet>"#,
        row(2, "既存一", 1),
        row(3, "既存二", 2)
    );
    let parts = [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#.to_owned(),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="明細" sheetId="1" r:id="s1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="{PKG}"><Relationship Id="s1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
            ),
        ),
        ("xl/worksheets/sheet1.xml", sheet),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(
                r#"<Relationships xmlns="{PKG}"><Relationship Id="t1" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/tables/table1.xml",
            format!(
                r#"<table xmlns="{MAIN}" id="1" name="Tbl" displayName="Tbl" ref="A1:C3"><autoFilter ref="A1:C3"/><tableColumns count="3"><tableColumn id="1" name="品名"/><tableColumn id="2" name="数量"/><tableColumn id="3" name="小計"><calculatedColumnFormula>Tbl[[#This Row],[数量]]*2</calculatedColumnFormula></tableColumn></tableColumns></table>"#
            ),
        ),
    ];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Apply fills the calculated column into a row inserted in a table; the
/// re-extraction gives that new formula an identity instead of failing.
#[test]
fn rows_inserted_in_a_table_with_a_calculated_column_survive_two_apply_cycles() {
    let temp = project("table.xlsx", calculated_table_book(), false);
    let root = temp.path();
    let formulas = |package: &[u8]| {
        part(package, "xl/worksheets/sheet1.xml")
            .matches("<f>Tbl[[#This Row],[数量]]*2</f>")
            .count()
    };
    scenario_insert(
        root,
        "table.xlsx",
        "明細",
        "r2",
        "first",
        "- {A: 新規一, B: 5}\n",
    );
    let first = scenario_apply(root, "table.xlsx", 1);
    assert_eq!(formulas(&first), 3);
    scenario_insert(
        root,
        "table.xlsx",
        "明細",
        "r3",
        "second",
        "- {A: 新規二, B: 7}\n",
    );
    let second = scenario_apply(root, "table.xlsx", 2);
    assert_eq!(formulas(&second), 4);
    let texts = xml_texts(&second, "xl/worksheets/sheet1.xml");
    for expected in ["既存一", "新規一", "新規二", "既存二"] {
        assert_eq!(texts.iter().filter(|s| s.as_str() == expected).count(), 1);
    }
}

#[test]
fn compound_word_changes_survive_two_apply_cycles() {
    let temp = project("memo.docx", word_document(), false);
    let root = temp.path();
    scenario_insert(
        root,
        "memo.docx",
        "document",
        "r2",
        "paragraph",
        "- {A: 追記本文}\n",
    );
    scenario_insert(
        root,
        "memo.docx",
        "document",
        "r4",
        "product",
        "- {A: 追加品, B: '2', C: '250'}\n",
    );
    let first = scenario_apply(root, "memo.docx", 1);
    assert_eq!(
        xml_texts(&first, "word/document.xml"),
        [
            "表題",
            "本文一",
            "追記本文",
            "品名",
            "数量",
            "単価",
            "既存品",
            "1",
            "100",
            "追加品",
            "2",
            "250",
            "章末",
            "結合"
        ]
    );
    scenario_insert(
        root,
        "memo.docx",
        "document",
        "r2",
        "followup",
        "- {A: 再取込後の追記}\n",
    );
    let second = scenario_apply(root, "memo.docx", 2);
    assert_eq!(
        xml_texts(&second, "word/document.xml"),
        [
            "表題",
            "本文一",
            "再取込後の追記",
            "追記本文",
            "品名",
            "数量",
            "単価",
            "既存品",
            "1",
            "100",
            "追加品",
            "2",
            "250",
            "章末",
            "結合"
        ]
    );
    let xml = part(&second, "word/document.xml");
    let parsed = roxmltree::Document::parse(&xml).unwrap();
    for (tag, count) in [("sectPr", 2), ("vMerge", 2), ("tblHeader", 1), ("shd", 2)] {
        assert_eq!(
            parsed.descendants().filter(|n| n.has_tag_name(tag)).count(),
            count,
            "{tag}"
        );
    }
}

#[test]
fn compound_powerpoint_changes_survive_two_apply_cycles() {
    let deck = fs::read("tests/support/document-roundtrip/fixtures/order.pptx").unwrap();
    let temp = project("order.pptx", deck.clone(), false);
    let root = temp.path();
    success(
        root,
        &[
            "slides",
            "insert",
            "order.pptx",
            "--from",
            "slide-2",
            "--after",
            "slide-2",
            "--id",
            "appendix",
            "--reason",
            "keep a copy",
        ],
    );
    scenario_insert(
        root,
        "order.pptx",
        "slide-1",
        "r1",
        "subtitle",
        "- {A: 追加説明}\n",
    );
    scenario_insert(
        root,
        "order.pptx",
        "slide-1",
        "r3",
        "product",
        "- {A: 追加品, B: '3', C: '99'}\n",
    );
    success(
        root,
        &[
            "slides",
            "delete",
            "order.pptx",
            "--slide",
            "slide-2",
            "--reason",
            "replaced by appendix",
        ],
    );
    let first = scenario_apply(root, "order.pptx", 1);
    assert_eq!(
        xml_texts(&first, "ppt/slides/slide1.xml"),
        [
            "Synthetic order",
            "追加説明",
            "Product",
            "Quantity",
            "Price",
            "Original product",
            "2",
            "1200.5",
            "追加品",
            "3",
            "99"
        ]
    );
    scenario_insert(
        root,
        "order.pptx",
        "slide-1",
        "r1",
        "followup",
        "- {A: 再取込後の説明}\n",
    );
    let second = scenario_apply(root, "order.pptx", 2);
    assert_eq!(
        xml_texts(&second, "ppt/slides/slide1.xml"),
        [
            "Synthetic order",
            "再取込後の説明",
            "追加説明",
            "Product",
            "Quantity",
            "Price",
            "Original product",
            "2",
            "1200.5",
            "追加品",
            "3",
            "99"
        ]
    );
    let presentation = part(&second, "ppt/presentation.xml");
    assert_eq!(
        roxmltree::Document::parse(&presentation)
            .unwrap()
            .descendants()
            .filter(|n| n.has_tag_name("sldId"))
            .count(),
        2
    );
    for name in ["ppt/theme/theme1.xml", "ppt/slideMasters/slideMaster1.xml"] {
        assert_eq!(part(&second, name), part(&deck, name), "{name}");
    }
}

#[test]
fn word_paragraphs_and_table_rows_are_inserted_and_deleted_like_rows() {
    let temp = project("memo.docx", word_document(), false);
    let root = temp.path();
    let document = root.join(".arp/documents/memo.docx");
    let rows = |args: &[&str]| -> Vec<String> {
        let mut all = vec!["rows"];
        all.extend_from_slice(args);
        all.into_iter().map(str::to_owned).collect()
    };
    let paragraph = values_file(root, "paragraph.yml", "- {A: 本文二}\n");
    let row = values_file(root, "row.yml", "- {A: 新品, B: \"2\", C: \"250\"}\n");
    for args in [
        rows(&[
            "insert",
            "memo.docx",
            "--sheet",
            "document",
            "--after",
            "r2",
            "--values",
            &paragraph,
            "--reason",
            "add",
        ]),
        rows(&[
            "insert",
            "memo.docx",
            "--sheet",
            "document",
            "--after",
            "r4",
            "--values",
            &row,
            "--reason",
            "add",
        ]),
    ] {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_eq!(success(root, &args)["state"], "written");
    }
    for (args, message) in [
        (
            vec![
                "rows",
                "delete",
                "memo.docx",
                "--sheet",
                "document",
                "--from",
                "r5",
                "--reason",
                "drop",
            ],
            "ends a section",
        ),
        (
            vec![
                "rows",
                "delete",
                "memo.docx",
                "--sheet",
                "document",
                "--from",
                "r6",
                "--reason",
                "drop",
            ],
            "vertically merged",
        ),
    ] {
        let error = refused(root, &document, &args, "structural_edit_unsupported");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains(message),
            "{error}"
        );
    }
    refused(
        root,
        &document,
        &[
            "columns",
            "insert",
            "memo.docx",
            "--sheet",
            "document",
            "--after",
            "A",
            "--reason",
            "add",
        ],
        "unsupported_format",
    );
    success(
        root,
        &[
            "rows",
            "delete",
            "memo.docx",
            "--sheet",
            "document",
            "--from",
            "r1",
            "--reason",
            "drop",
        ],
    );

    let store = Store::open(root).unwrap();
    store.review("memo.docx", "reviewer").unwrap();
    let output = root.join(".arp/cache/export/memo.docx");
    store.export("memo.docx", Some(&output), false).unwrap();
    let written = fs::read(&output).unwrap();
    let body = part(&written, "word/document.xml");
    // The new paragraph copies the one above; the new row the shaded row, with
    // each cell's paragraph and run format and without its paragraph ID.
    assert!(
        body.contains(
            r#"<w:p><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">本文二</w:t></w:r></w:p>"#
        ),
        "{body}"
    );
    assert!(body.contains(r#"<w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">新品</w:t></w:r></w:p></w:tc>"#), "{body}");
    assert!(
        !body.contains("表題") && body.matches(r#"w14:paraId="00000003""#).count() == 1,
        "{body}"
    );
    let source = arp4_cli::document_source::Source::open(&output).unwrap();
    let values: Vec<_> = source.sheets()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            format!(
                "{} {}",
                c["address"].as_str().unwrap(),
                c["value"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        values,
        [
            "A1 本文一",
            "A2 本文二",
            "A3 品名",
            "B3 数量",
            "C3 単価",
            "A4 既存品",
            "B4 1",
            "C4 100",
            "A5 新品",
            "B5 2",
            "C5 250",
            "A6 章末",
            "A7 結合"
        ]
    );
}

#[test]
fn powerpoint_slides_are_copied_and_deleted_with_their_content_pages() {
    let deck = fs::read("tests/support/document-roundtrip/fixtures/order.pptx").unwrap();
    let temp = project("order.pptx", deck, false);
    let root = temp.path();
    let document = root.join(".arp/documents/order.pptx");
    let insert = |from: &str, extra: &[&str]| -> Vec<String> {
        let mut args = vec![
            "slides",
            "insert",
            "order.pptx",
            "--from",
            from,
            "--before",
            "slide-1",
            "--id",
            "cover",
            "--reason",
            "cover",
        ];
        args.extend_from_slice(extra);
        args.into_iter().map(str::to_owned).collect()
    };
    let args = insert("slide-1", &["--dry-run"]);
    let before = records(&document);
    let planned = success(root, &args.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(planned["state"], "planned", "{planned}");
    assert_eq!(records(&document), before);
    let args = insert("slide-1", &[]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let written = success(root, &args);
    assert_eq!(written["state"], "written", "{written}");
    assert_eq!(written["added_pages"], json!(["content/cover.yml"]));
    assert_eq!(written["slides"], json!(["cover", "slide-1", "slide-2"]));
    assert_eq!(success(root, &args)["state"], "unchanged");
    let other = insert("slide-2", &[]);
    let other: Vec<&str> = other.iter().map(String::as_str).collect();
    refused(root, &document, &other, "operation_id_conflict");
    let error = refused(
        root,
        &document,
        &[
            "slides",
            "delete",
            "order.pptx",
            "--slide",
            "cover",
            "--reason",
            "drop",
        ],
        "invalid_slide",
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("remove that operation"),
        "{error}"
    );
    refused(
        root,
        &document,
        &[
            "columns",
            "insert",
            "order.pptx",
            "--sheet",
            "slide-1",
            "--after",
            "A",
            "--reason",
            "add",
        ],
        "unsupported_format",
    );

    let cover = document.join("content/cover.yml");
    let text = fs::read_to_string(&cover).unwrap();
    fs::write(&cover, text.replace("Synthetic order", "Cover")).unwrap();
    let deleted = success(
        root,
        &[
            "slides",
            "delete",
            "order.pptx",
            "--slide",
            "slide-2",
            "--reason",
            "drop",
        ],
    );
    assert_eq!(deleted["removed_pages"], json!(["content/slide-2.yml"]));
    assert!(!document.join("content/slide-2.yml").exists());

    let store = Store::open(root).unwrap();
    store.review("order.pptx", "reviewer").unwrap();
    let output = root.join(".arp/cache/export/order.pptx");
    let report = store.export("order.pptx", Some(&output), false).unwrap();
    assert_eq!(report["slide_order"], json!(["cover", "slide-1"]));
    let source = arp4_cli::document_source::Source::open(&output).unwrap();
    let pages: Vec<Vec<String>> = source
        .sheets()
        .iter()
        .map(|sheet| {
            sheet["cells"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["value"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect();
    let page = |title: &str| -> Vec<String> {
        [
            title,
            "Product",
            "Quantity",
            "Price",
            "Original product",
            "2",
            "1200.5",
        ]
        .map(str::to_owned)
        .to_vec()
    };
    assert_eq!(pages, [page("Cover"), page("Synthetic order")]);

    let temp = project("issues.xlsx", issue_book(&[]), false);
    let book = temp.path().join(".arp/documents/issues.xlsx");
    refused(
        temp.path(),
        &book,
        &[
            "slides",
            "insert",
            "issues.xlsx",
            "--from",
            "slide-1",
            "--after",
            "slide-1",
            "--reason",
            "copy",
        ],
        "unsupported_format",
    );
}

#[test]
fn powerpoint_paragraphs_and_table_rows_are_inserted_and_deleted_like_rows() {
    let deck = fs::read("tests/support/document-roundtrip/fixtures/order.pptx").unwrap();
    let temp = project("order.pptx", deck, false);
    let root = temp.path();
    let document = root.join(".arp/documents/order.pptx");
    let paragraph = values_file(root, "paragraph.yml", "- {A: \"Subtitle\\nsecond line\"}\n");
    let row = values_file(root, "row.yml", "- {A: New product, B: \"3\", C: \"99\"}\n");
    let copied = values_file(root, "copied.yml", "- {A: Added to the copy}\n");
    for args in [
        vec![
            "rows",
            "insert",
            "order.pptx",
            "--sheet",
            "slide-1",
            "--after",
            "r1",
            "--values",
            &paragraph,
            "--reason",
            "add",
        ],
        vec![
            "rows",
            "insert",
            "order.pptx",
            "--sheet",
            "slide-1",
            "--after",
            "r3",
            "--values",
            &row,
            "--reason",
            "add",
        ],
        vec![
            "slides",
            "insert",
            "order.pptx",
            "--from",
            "slide-2",
            "--after",
            "slide-2",
            "--id",
            "copy2",
            "--reason",
            "copy",
        ],
        vec![
            "rows",
            "insert",
            "order.pptx",
            "--sheet",
            "copy2",
            "--after",
            "r1",
            "--values",
            &copied,
            "--reason",
            "add",
        ],
        vec![
            "rows",
            "delete",
            "order.pptx",
            "--sheet",
            "slide-2",
            "--from",
            "r1",
            "--reason",
            "drop",
            "--id",
            "empty-2",
        ],
    ] {
        assert_eq!(success(root, &args)["state"], "written", "{args:?}");
    }
    let error = refused(
        root,
        &document,
        &[
            "slides",
            "insert",
            "order.pptx",
            "--from",
            "slide-1",
            "--after",
            "slide-1",
            "--reason",
            "copy",
        ],
        "invalid_slide",
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("has row operations"),
        "{error}"
    );
    let deleted = success(
        root,
        &[
            "slides",
            "delete",
            "order.pptx",
            "--slide",
            "slide-2",
            "--reason",
            "drop",
        ],
    );
    assert_eq!(deleted["dropped_operations"], json!(["empty-2"]));

    let store = Store::open(root).unwrap();
    store.review("order.pptx", "reviewer").unwrap();
    let output = root.join(".arp/cache/export/order.pptx");
    let report = store.export("order.pptx", Some(&output), false).unwrap();
    assert_eq!(report["slide_order"], json!(["slide-1", "copy2"]));
    let source = arp4_cli::document_source::Source::open(&output).unwrap();
    let pages: Vec<Vec<String>> = source
        .sheets()
        .iter()
        .map(|sheet| {
            sheet["cells"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    format!(
                        "{} {}",
                        c["address"].as_str().unwrap(),
                        c["value"].as_str().unwrap()
                    )
                })
                .collect()
        })
        .collect();
    assert_eq!(
        pages,
        [
            vec![
                "A1 Synthetic order",
                "A2 Subtitle\nsecond line",
                "A3 Product",
                "B3 Quantity",
                "C3 Price",
                "A4 Original product",
                "B4 2",
                "C4 1200.5",
                "A5 New product",
                "B5 3",
                "C5 99",
            ],
            vec!["A1 Second slide unchanged", "A2 Added to the copy"],
        ]
        .map(|page| page.into_iter().map(str::to_owned).collect::<Vec<_>>())
    );
}

/// A date written YYYY/MM/DD for a cell holding a date is written as the
/// date's serial number, as Excel takes one typed in; the reply tells the
/// conversion. Text for a plain number is still refused.
#[test]
fn value_edits_take_dates_written_as_text_for_date_cells() {
    let temp = project("issues.xlsx", issue_book(&[]), false);
    let root = temp.path();
    let checked = success(root, &["check", "issues.xlsx", "--include-hashes"]);
    let item = &checked["items"][0];
    let request = |edits: Value| {
        let path = root.join(format!("edit-{}.json", edits[0]["cell"].as_str().unwrap()));
        fs::write(
            &path,
            json!({"actor":"test","reason":"日付を直す","base":item["content"],
                "source_sha256":item["source_sha256"],"edits":edits})
            .to_string(),
        )
        .unwrap();
        path.to_str().unwrap().to_owned()
    };
    let refused_number = request(json!([{"sheet":"課題","cell":"D2","before":3,"after":"三"}]));
    let (ok, value) = run(root, &["values", "issues.xlsx", "--input", &refused_number]);
    assert!(!ok);
    assert_eq!(value["error"]["code"], "value_type_mismatch", "{value}");
    let dated = request(json!([{"sheet":"課題","cell":"B2","before":45000,"after":"2025/11/21"}]));
    let written = success(root, &["values", "issues.xlsx", "--input", &dated]);
    assert_eq!(written["converted"][0]["to"], 45982, "{written}");
    assert_eq!(written["written"]["edits"][0]["after"], 45982, "{written}");
}
