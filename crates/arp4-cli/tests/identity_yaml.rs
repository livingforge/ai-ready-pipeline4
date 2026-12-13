//! Fixed identities are verified against body bytes, Git diff and reread source
//! cells. These tests only mutate synthetic originals in temporary projects.
use crate::support::document_fixture;
use crate::support::export_confirmation;
use arp4_cli::{
    documents::{Axis, EditKind, Position, SheetEdit, Store},
    excel::Workbook,
};
use serde_json::json;
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
    process::Command,
};
use zip::{ZipWriter, write::SimpleFileOptions};
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

fn book(duplicate: bool, formula: bool) -> Vec<u8> {
    workbook(&worksheet(duplicate, formula))
}
fn worksheet(duplicate: bool, formula: bool) -> String {
    let text = |cell: &str, value: &str| {
        format!("<c r=\"{cell}\" t=\"inlineStr\"><is><t>{value}</t></is></c>")
    };
    format!(
        "<worksheet xmlns=\"{NS}\"><dimension ref=\"A1:C2\"/><cols><col min=\"1\" max=\"1\" width=\"20\" customWidth=\"1\"/><col min=\"2\" max=\"2\" width=\"30\" customWidth=\"1\"/></cols><sheetData><row r=\"1\">{}{}{}</row><row r=\"2\">{}{}{} </row></sheetData></worksheet>",
        text("A1", "名前"),
        text("B1", if duplicate { "名前" } else { "状態" }),
        text("C1", "備考"),
        text("A2", "alpha"),
        text("B2", "beta"),
        if formula {
            "<c r=\"C2\"><f>A2&amp;B2</f><v>0</v></c>".to_owned()
        } else {
            text("C2", "gamma")
        }
    )
}
/// A book of one sheet, `Sheet1`, whose worksheet part is `sheet`.
fn workbook(sheet: &str) -> Vec<u8> {
    let workbook = format!(
        "<workbook xmlns=\"{NS}\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"r1\"/></sheets></workbook>"
    );
    let rels = "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>";
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        (
            "[Content_Types].xml",
            "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"xml\" ContentType=\"application/xml\"/></Types>",
        ),
        ("xl/workbook.xml", workbook.as_str()),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/worksheets/sheet1.xml", sheet),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn project(duplicate: bool, formula: bool) -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(temp.path().join("docs/book.xlsx"), book(duplicate, formula)).unwrap();
    store.import(&temp.path().join("docs/book.xlsx")).unwrap();
    adopt(&store);
    (temp, store)
}
fn adopt(store: &Store) {
    let prompt = store.root.join("prompt.txt");
    fs::write(&prompt, "synthetic fixed identity test").unwrap();
    store
        .record("book.xlsx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("book.xlsx").unwrap();
}
fn body(store: &Store, proposal: bool) -> std::path::PathBuf {
    (if proposal {
        store.proposal("book.xlsx")
    } else {
        store.document("book.xlsx")
    })
    .unwrap()
    .join("content/Sheet1.yml")
}
fn edit(kind: EditKind) -> SheetEdit {
    SheetEdit {
        axis: Axis::Columns,
        kind,
        sheet: "Sheet1".into(),
        id: Some("test-operation".into()),
        reason: "synthetic fixture".into(),
        base: None,
        dry_run: false,
        vba_unchanged: false,
    }
}
fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn git_baseline(store: &Store) {
    git(&store.root, &["init", "-q"]);
    git(&store.root, &["add", ".arp/documents"]);
    git(
        &store.root,
        &[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "fixture",
        ],
    );
}
#[test]
fn unchanged_reimport_body_is_byte_identical() {
    let (_temp, store) = project(false, false);
    let before = fs::read(body(&store, false)).unwrap();
    // Reextracted byte for byte, the document leaves no proposal.
    let forced = store
        .import_with_force(&store.root.join("docs/book.xlsx"), true)
        .unwrap();
    assert_eq!(forced["state"], "unchanged", "{forced}");
    assert!(store.proposal("book.xlsx").is_err());
    assert_eq!(fs::read(body(&store, false)).unwrap(), before);
}
#[test]
fn one_value_changes_one_git_line_and_correct_source_cell() {
    let (_temp, store) = project(false, false);
    git_baseline(&store);
    let inspected = store
        .inspect(&store.document("book.xlsx").unwrap(), false)
        .unwrap();
    let request = json!({"base":inspected.fingerprint,"source_sha256":inspected.meta["source"]["sha256"],"actor":"fixture","reason":"fixture","edits":[{"sheet":"Sheet1","cell":"B2","before":"beta","after":"changed"}]});
    store
        .edit_values("book.xlsx", false, &request, false)
        .unwrap();
    let delta = git(
        &store.root,
        &[
            "diff",
            "--numstat",
            "--",
            ".arp/documents/book.xlsx/content/Sheet1.yml",
        ],
    );
    assert!(delta.starts_with("1\t1\t"), "{delta}");
    let semantic = store.diff(None, Some("book.xlsx")).unwrap();
    assert_eq!(
        semantic["comparisons"][0]["semantic_changes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        semantic["comparisons"][0]["semantic_changes"][0]["kind"],
        "value_changed"
    );
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let written = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    assert_eq!(
        written.cells[0]
            .iter()
            .find(|c| &*c.address == "B2")
            .unwrap()
            .value,
        "changed"
    );
    assert_eq!(
        written.cells[0]
            .iter()
            .find(|c| &*c.address == "A2")
            .unwrap()
            .value,
        "alpha"
    );
}
#[test]
fn insertion_preserves_id_values_and_only_adds_body_lines_after_apply() {
    let (_temp, store) = project(false, false);
    git_baseline(&store);
    let before = document_fixture::read(&body(&store, false), None).unwrap();
    store
        .edit_sheet(
            "book.xlsx",
            false,
            &edit(EditKind::Insert {
                position: Position::After("A".into()),
                count: Some(1),
                style_from: None,
                no_merges: false,
                values: Some(json!([{"r1":"追加","r2":"new"}])),
            }),
        )
        .unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    adopt(&store);
    let after = document_fixture::read(&body(&store, false), None).unwrap();
    for row in ["r1", "r2"] {
        for col in ["A", "B", "C"] {
            assert_eq!(
                before["blocks"]["table-1"]["rows"][row][col],
                after["blocks"]["table-1"]["rows"][row][col]
            );
        }
    }
    assert_eq!(
        after["blocks"]["table-1"]["rows"]["r2"]["test-operation-1"],
        "new"
    );
    let delta = git(
        &store.root,
        &[
            "diff",
            "--numstat",
            "--",
            ".arp/documents/book.xlsx/content/Sheet1.yml",
        ],
    );
    assert!(!delta.is_empty(), "{delta}");
    let written = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    assert_eq!(
        written.cells[0]
            .iter()
            .find(|c| &*c.address == "C2")
            .unwrap()
            .value,
        "beta"
    );
    let semantic = store.diff(None, Some("book.xlsx")).unwrap();
    assert!(
        semantic["comparisons"][0]["semantic_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "column_added")
    );
}
#[test]
fn column_move_updates_reading_order_and_preserves_values() {
    let (_temp, store) = project(false, false);
    git_baseline(&store);
    let before = fs::read(body(&store, false)).unwrap();
    store
        .edit_sheet(
            "book.xlsx",
            false,
            &edit(EditKind::Move {
                from: "C".into(),
                count: 1,
                position: Position::Before("A".into()),
            }),
        )
        .unwrap();
    assert_ne!(fs::read(body(&store, false)).unwrap(), before);
    let semantic = store.diff(None, Some("book.xlsx")).unwrap();
    assert!(
        semantic["comparisons"][0]["semantic_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "column_moved")
    );
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    adopt(&store);
    assert_ne!(fs::read(body(&store, false)).unwrap(), before);
    assert!(
        !git(
            &store.root,
            &["diff", "--", ".arp/documents/book.xlsx/content"]
        )
        .is_empty()
    );
    let semantic = store.diff(None, Some("book.xlsx")).unwrap();
    assert!(
        semantic["comparisons"][0]["semantic_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "column_moved")
    );
    let layout = document_fixture::read(
        &store.document("book.xlsx").unwrap().join("layout.yml"),
        Some("document-layout"),
    )
    .unwrap();
    // Applied, the column identities are stored in the order of the columns
    // they are now at: C at A, then A and B one column further on.
    assert_eq!(
        layout["sheets"]["sheet-1"]["columns"],
        json!(["C -2", "A..B +1"])
    );
    let written = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    assert_eq!(
        written.cells[0]
            .iter()
            .find(|c| &*c.address == "A2")
            .unwrap()
            .value,
        "gamma"
    );
    assert_eq!(
        written.cells[0]
            .iter()
            .find(|c| &*c.address == "B2")
            .unwrap()
            .value,
        "alpha"
    );
    let before = document_fixture::read(&body(&store, false), None).unwrap();
    let checked = store
        .inspect(&store.document("book.xlsx").unwrap(), false)
        .unwrap();
    store.edit_values("book.xlsx", false, &json!({"base":checked.fingerprint,"source_sha256":checked.meta["source"]["sha256"],"actor":"fixture","reason":"after move","edits":[{"sheet":"Sheet1","cell":"B2","before":"alpha","after":"updated"}]}),false).unwrap();
    let after = document_fixture::read(&body(&store, false), None).unwrap();
    assert_eq!(after["blocks"]["table-1"]["rows"]["r2"]["A"], "updated");
    assert_eq!(
        before["blocks"]["table-1"]["rows"]["r2"]["C"],
        after["blocks"]["table-1"]["rows"]["r2"]["C"]
    );
}
#[test]
fn duplicate_headers_do_not_authorize_external_matching() {
    let (_temp, store) = project(true, false);
    let source = store.root.join("docs/book.xlsx");
    let original = Workbook::open(&source).unwrap();
    let changed = store.root.join("swapped.xlsx");
    original
        .patch(
            &changed,
            &[
                json!({"sheet":"Sheet1","cell":"A2","after":"beta"}),
                json!({"sheet":"Sheet1","cell":"B2","after":"alpha"}),
            ],
        )
        .unwrap();
    fs::copy(&changed, &source).unwrap();
    let adopted = fs::read(body(&store, false)).unwrap();
    assert!(
        format!("{:#}", store.import(&source).unwrap_err()).contains("ambiguous correspondence")
    );
    assert_eq!(fs::read(body(&store, false)).unwrap(), adopted);
    assert!(!store.arp.join("changes/book.xlsx").exists());
}
#[test]
fn original_saved_again_unchanged_keeps_its_extraction_and_layout() {
    let (_temp, store) = project(false, false);
    let source = store.root.join("docs/book.xlsx");
    let adopted = store.document("book.xlsx").unwrap();
    let read = |name: &str| fs::read(adopted.join(name)).unwrap();
    let (extraction, layout) = (read("extraction.json"), read("layout.yml"));
    let meta = || arp4_cli::data::read(&adopted.join("document.yml"), None).unwrap();
    let before = meta();
    // Other bytes, the same workbook: a writer that stores no dimension.
    fs::write(
        &source,
        workbook(&worksheet(false, false).replace("<dimension ref=\"A1:C2\"/>", "")),
    )
    .unwrap();
    store.import(&source).unwrap();
    adopt(&store);
    let after = meta();
    assert_ne!(after["source"]["sha256"], before["source"]["sha256"]);
    assert_eq!(after["extraction"], before["extraction"]);
    assert_eq!(read("extraction.json"), extraction);
    assert_eq!(read("layout.yml"), layout);
}
#[test]
fn formatting_only_cells_a_writer_adds_do_not_block_a_one_cell_edit() {
    let (_temp, store) = project(false, false);
    let source = store.root.join("docs/book.xlsx");
    let text = |cell: &str, value: &str| {
        format!("<c r=\"{cell}\" t=\"inlineStr\"><is><t>{value}</t></is></c>")
    };
    // The book as a writer saves it that stores the empty cells of a merged
    // range, here in a row and a column that held no cell before.
    let save = |a2: &str, b2: &str, more: &str, merges: &str| {
        fs::write(
            &source,
            workbook(&format!(
                "<worksheet xmlns=\"{NS}\"><sheetData><row r=\"1\">{}{}{}<c r=\"D1\"/></row><row r=\"2\">{}{}{}</row><row r=\"4\"><c r=\"A4\"/></row>{more}</sheetData>{merges}</worksheet>",
                text("A1", "名前"),
                text("B1", "状態"),
                text("C1", "備考"),
                text("A2", a2),
                text("B2", b2),
                text("C2", "gamma"),
            )),
        )
        .unwrap();
    };
    let ambiguous =
        || format!("{:#}", store.import(&source).unwrap_err()).contains("ambiguous correspondence");
    // A new merge is a structural change.
    save(
        "alpha",
        "edited",
        "",
        "<mergeCells count=\"1\"><mergeCell ref=\"A4:B4\"/></mergeCells>",
    );
    assert!(ambiguous());
    save("alpha", "edited", "", "");
    store.import(&source).unwrap();
    adopt(&store);
    let content = document_fixture::read(&body(&store, false), None).unwrap();
    assert_eq!(content["blocks"]["table-1"]["rows"]["r2"]["B"], "edited");
    // One value typed into a row and a column that held no cell.
    save(
        "alpha",
        "edited",
        &format!("<row r=\"6\">{}</row>", text("E6", "new")),
        "",
    );
    store.import(&source).unwrap();
    adopt(&store);
    let content = document_fixture::read(&body(&store, false), None).unwrap();
    assert_eq!(content["blocks"]["table-1"]["rows"]["r6"]["E"], "new");
    // An empty string, which Excel saves as a cell without a value, is no
    // value either way.
    let typed = format!("<row r=\"6\">{}</row>", text("E6", "new"));
    save(
        "alpha",
        "edited",
        &format!("{typed}<row r=\"7\">{}</row>", text("A7", "")),
        "",
    );
    store.import(&source).unwrap();
    adopt(&store);
    save(
        "alpha",
        "edited",
        &format!("{typed}<row r=\"7\"><c r=\"A7\"/></row>"),
        "",
    );
    store.import(&source).unwrap();
    adopt(&store);
    // Two edited cells remain ambiguous.
    save(
        "beta",
        "alpha",
        &format!("<row r=\"6\">{}</row>", text("E6", "new")),
        "",
    );
    assert!(ambiguous());
}
#[test]
fn formula_move_reference_change_is_proven_and_other_edits_are_not_hidden() {
    let (_temp, store) = project(false, true);
    git_baseline(&store);
    store
        .edit_sheet(
            "book.xlsx",
            false,
            &edit(EditKind::Move {
                from: "C".into(),
                count: 1,
                position: Position::Before("A".into()),
            }),
        )
        .unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let diff = store.diff(Some("book.xlsx"), None).unwrap();
    let changes = diff["comparisons"][0]["semantic_changes"]
        .as_array()
        .unwrap();
    assert!(
        changes
            .iter()
            .any(|c| c["kind"] == "formula_reference_changed" && c["equivalence_proven"] == true),
        "{diff}"
    );
    let written = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    assert_eq!(
        written.cells[0]
            .iter()
            .find(|c| &*c.address == "A2")
            .unwrap()
            .formula
            .as_deref(),
        Some("B2&C2")
    );
    adopt(&store);
    let path = body(&store, false);
    let mut page = document_fixture::read(&path, None).unwrap();
    page["blocks"]["formulas"]["rows"]["c-1-C2"]["formula"] = json!("=B2");
    document_fixture::write(&path, &page).unwrap();
    let diff = store.diff(None, Some("book.xlsx")).unwrap();
    assert!(
        diff["comparisons"][0]["semantic_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "formula_changed" && c["equivalence_proven"] == false)
    );
}

#[test]
fn applied_operation_ids_are_reserved_and_second_insert_keeps_first_identity() {
    let (_temp, store) = project(false, false);
    let mut insertion = edit(EditKind::Insert {
        position: Position::After("A".into()),
        count: Some(1),
        style_from: None,
        no_merges: false,
        values: Some(json!([{"r1":"first","r2":"value"}])),
    });
    insertion.id = None;
    let first = store.edit_sheet("book.xlsx", false, &insertion).unwrap();
    assert_eq!(first["operation"]["id"], "add-cols-1");
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    adopt(&store);
    insertion.id = Some("add-cols-1".into());
    assert!(store.edit_sheet("book.xlsx", false, &insertion).is_err());
    insertion.id = None;
    let second = store.edit_sheet("book.xlsx", false, &insertion).unwrap();
    assert_eq!(second["operation"]["id"], "add-cols-2");
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    adopt(&store);
    let page = document_fixture::read(&body(&store, false), None).unwrap();
    assert_eq!(
        page["blocks"]["table-1"]["rows"]["r2"]["add-cols-1-1"],
        "value"
    );
    assert_eq!(
        page["blocks"]["table-1"]["rows"]["r2"]["add-cols-2-1"],
        "value"
    );
}

#[test]
fn expanded_formula_range_remains_a_formula_change_and_cache_stays_outside_body() {
    let (_temp, store) = project(false, true);
    let path = body(&store, false);
    let mut page = document_fixture::read(&path, None).unwrap();
    page["blocks"]["formulas"]["rows"]["c-1-C2"]["formula"] = json!("=SUM(A2:B2)");
    document_fixture::write(&path, &page).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    adopt(&store);
    assert!(
        document_fixture::read(&body(&store, false), None).unwrap()["blocks"]["table-1"]["rows"]["r2"]
            .get("C")
            .is_none()
    );
    let insertion = edit(EditKind::Insert {
        position: Position::After("A".into()),
        count: Some(1),
        style_from: None,
        no_merges: false,
        values: Some(json!([{"r1":"added","r2":"new"}])),
    });
    store.edit_sheet("book.xlsx", false, &insertion).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let diff = store.diff(Some("book.xlsx"), None).unwrap();
    assert!(
        diff["comparisons"][0]["semantic_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "formula_changed" && c["equivalence_proven"] == false),
        "{diff}"
    );
    let mut page = document_fixture::read(&body(&store, true), None).unwrap();
    assert!(page["blocks"]["table-1"]["rows"]["r2"].get("C").is_none());
    page["blocks"]["table-1"]["rows"]["r2"]["C"] = json!(999);
    document_fixture::write(&body(&store, true), &page).unwrap();
    assert!(
        store
            .inspect(&store.proposal("book.xlsx").unwrap(), false)
            .is_err()
    );
}

#[test]
fn move_refuses_order_changes_inside_formula_ranges_before_writing() {
    let (_temp, store) = project(false, true);
    let path = body(&store, false);
    let mut page = document_fixture::read(&path, None).unwrap();
    page["blocks"]["formulas"]["rows"]["c-1-C2"]["formula"] = json!("=INDEX(A1:C1,1,1)");
    document_fixture::write(&path, &page).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    adopt(&store);
    let original = fs::read(store.root.join("docs/book.xlsx")).unwrap();
    let layout = fs::read(store.document("book.xlsx").unwrap().join("layout.yml")).unwrap();
    let before = fs::read(body(&store, false)).unwrap();
    let movement = edit(EditKind::Move {
        from: "C".into(),
        count: 1,
        position: Position::Before("A".into()),
    });
    assert!(store.edit_sheet("book.xlsx", false, &movement).is_err());
    assert_eq!(
        fs::read(store.root.join("docs/book.xlsx")).unwrap(),
        original
    );
    assert_eq!(fs::read(body(&store, false)).unwrap(), before);
    assert_eq!(
        fs::read(store.document("book.xlsx").unwrap().join("layout.yml")).unwrap(),
        layout
    );
}
/// Rows are stored as runs of identities by their keys, which an operation
/// recorded before them does not change: recording it rewrites none of the
/// rows it moves, and the inserted row follows from the operation. Applied,
/// the inserted row takes its key and the moved rows are one run further on.
#[test]
fn recording_a_row_insertion_adds_one_row_to_the_stored_layout() {
    let (_temp, store) = project(false, false);
    let layout = || {
        document_fixture::read(
            &store.document("book.xlsx").unwrap().join("layout.yml"),
            Some("document-layout"),
        )
        .unwrap()["sheets"]["sheet-1"]["rows"]
            .clone()
    };
    let before = layout();
    let rows = before[0].as_str().unwrap().to_owned();
    assert!(rows.starts_with("r1.."), "{before}");
    let mut insert = edit(EditKind::Insert {
        position: Position::Before("1".into()),
        count: Some(1),
        style_from: None,
        no_merges: false,
        values: None,
    });
    insert.axis = Axis::Rows;
    store.edit_sheet("book.xlsx", false, &insert).unwrap();
    assert_eq!(layout(), before);

    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    adopt(&store);
    assert_eq!(
        layout(),
        json!(["test-operation-1=r1", format!("{rows} +1")])
    );
}

/// A row a recorded deletion removes keeps its identity in the stored layout
/// until the deletion is applied: the correction journal names the cells of
/// the extraction by these identities.
#[test]
fn recording_a_row_deletion_keeps_the_stored_rows_until_applied() {
    let (_temp, store) = project(false, false);
    let layout = || {
        document_fixture::read(
            &store.document("book.xlsx").unwrap().join("layout.yml"),
            Some("document-layout"),
        )
        .unwrap()["sheets"]["sheet-1"]["rows"]
            .clone()
    };
    let before = layout();
    let rows = before[0].as_str().unwrap().to_owned();
    let last: u32 = rows.rsplit("..r").next().unwrap().parse().unwrap();
    let mut delete = edit(EditKind::Delete {
        from: "1".into(),
        count: 1,
    });
    delete.axis = Axis::Rows;
    store.edit_sheet("book.xlsx", false, &delete).unwrap();
    assert_eq!(layout(), before);

    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    adopt(&store);
    let moved = if last == 2 {
        "r2 -1".to_owned()
    } else {
        format!("r2..r{last} -1")
    };
    assert_eq!(layout(), json!([moved]));
}

/// Records an earlier version of ARP wrote are not read: `import --force`
/// makes the document anew from the original and says why it left them.
#[test]
fn import_force_makes_a_document_anew_when_its_records_are_from_an_earlier_version() {
    let (_temp, store) = project(false, false);
    let layout = store.document("book.xlsx").unwrap().join("layout.yml");
    let earlier = fs::read_to_string(&layout)
        .unwrap()
        .replace("schema_version: \"14\"", "schema_version: \"13\"");
    fs::write(&layout, earlier).unwrap();
    let original = store.root.join("docs/book.xlsx");
    let result = store.import_with_force(&original, true).unwrap();
    assert!(
        result["discarded_records"]
            .as_str()
            .unwrap()
            .contains("document-layout"),
        "{result}"
    );
    adopt(&store);
    store
        .inspect(&store.document("book.xlsx").unwrap(), false)
        .unwrap();
}
