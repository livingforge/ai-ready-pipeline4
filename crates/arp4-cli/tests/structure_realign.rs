//! External Excel structural edits have no recorded identity transition and
//! must be rejected without changing adopted records. A single value edit and
//! Word interpretation replay remain supported.
use arp4_cli::{
    data,
    document_structure::{self as structure, Decision, StructureCommand},
    documents::Store,
    excel::Workbook,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
    process::Command,
};

const ID: &str = "課題管理表.xlsx";
const SHEET: &str = "課題一覧";
const SUMMARY: &str = "集計";

fn arp4(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(args)
        .args(["--root"])
        .arg(root)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{args:?}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert!(output.status.success(), "{args:?}: {value}");
    value
}

/// A valid 1x1 PNG.
fn png() -> Vec<u8> {
    "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082"
        .as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
        .collect()
}

/// The 1x1 PNG with a text chunk naming `label`, so each label is another image.
fn labeled_png(label: &str) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    let png = png();
    // After the signature (8 bytes) and the IHDR chunk (25 bytes).
    let mut chunk = b"tEXt".to_vec();
    chunk.extend_from_slice(b"Comment\0");
    chunk.extend_from_slice(label.as_bytes());
    let mut out = png[..33].to_vec();
    out.extend_from_slice(&((chunk.len() - 4) as u32).to_be_bytes());
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&crc32(&chunk).to_be_bytes());
    out.extend_from_slice(&png[33..]);
    out
}

/// Writes the original `id` as Excel would after the row/column `operations`
/// and cell `changes` (at their final addresses), outside ARP. Pictures are
/// added from `assets/picture.png`, the plain PNG, or `assets/<label>.png`.
fn edit_in_excel(root: &Path, id: &str, operations: &[Value], changes: &[Value]) {
    let original = root.join("docs").join(id);
    let book = Workbook::open(&original).unwrap();
    let edited = root.join("edited.xlsx");
    let assets: BTreeMap<String, Vec<u8>> = operations
        .iter()
        .filter_map(|o| o["asset"].as_str())
        .map(|asset| {
            let label = asset.trim_start_matches("assets/").trim_end_matches(".png");
            let bytes = if label == "picture" {
                png()
            } else {
                labeled_png(label)
            };
            (asset.to_owned(), bytes)
        })
        .collect();
    book.patch_with_operations_and_assets(&edited, operations, changes, &[], &assets)
        .unwrap();
    fs::rename(&edited, &original).unwrap();
}

/// Imports the original `id`, records and adopts it, then saves the
/// interpretation a reader made of it: every element read by a person, every
/// unassigned cell a text, every picture read, after `correct` makes the
/// reader's own corrections; and reviews it.
fn adopt_reviewed(root: &Path, id: &str, correct: impl FnOnce(&mut Value)) -> Store {
    let store = Store::open(root).unwrap();
    store.import(&root.join("docs").join(id)).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "realign test").unwrap();
    store.record(id, "test", "test", &prompt).unwrap();
    store.adopt(id).unwrap();
    let mut value = store.structure(id, false).unwrap().0.to_value();
    correct(&mut value);
    read_everything(&mut value);
    let view = root.join("structure.yml");
    data::write(&view, &value).unwrap();
    structure::execute(
        root,
        StructureCommand::Review {
            extraction: store.document(id).unwrap().join("extraction.json"),
            structure: view.clone(),
            decision: Decision::Accepted,
            actor: "structure-reviewer".into(),
            reason: "Checked tables, headers and pictures".into(),
        },
    )
    .unwrap();
    store
        .save_structure(id, &data::read(&view, None).unwrap(), false)
        .unwrap();
    fs::remove_file(&view).unwrap();
    store
}

/// What a reader does with cells and pictures the parser left open.
fn read_everything(value: &mut Value) {
    for element in value["elements"].as_array_mut().unwrap() {
        element["reading"] =
            json!({"method":"human","actor":"reader","reason":"Checked against the original"});
        for cell in element["cells"].as_array_mut().unwrap() {
            if cell["role"] == "unassigned" {
                cell["role"] = json!("text");
            }
        }
    }
    for visual in value["visuals"].as_array_mut().unwrap() {
        if visual["state"] == "read" {
            continue;
        }
        visual["state"] = json!("read");
        visual["actor"] = json!("reader");
        visual["description"] = json!(format!("Read {}", visual["id"]));
        if visual["kind"] == "image" {
            visual["ocr"] =
                json!({"status":"available","text":"","reason":"OCR executed; no text"});
        }
    }
}

fn import(root: &Path, id: &str) -> Value {
    arp4(
        root,
        &["documents", "import", &format!("docs/{id}"), "--full"],
    )
}

fn rejects_external_structure(root: &Path, id: &str) {
    let store = Store::open(root).unwrap();
    let dir = store.document(id).unwrap();
    let records = [
        "document.yml",
        "layout.yml",
        "mappings.yml",
        "extraction.json",
    ];
    let before: Vec<_> = records
        .iter()
        .map(|name| fs::read(dir.join(name)).unwrap())
        .collect();
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args([
            "documents",
            "import",
            &format!("docs/{id}"),
            "--full",
            "--root",
        ])
        .arg(root)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(!output.status.success(), "{value}");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ambiguous correspondence"),
        "{value}"
    );
    for (name, bytes) in records.iter().zip(before) {
        assert_eq!(fs::read(dir.join(name)).unwrap(), bytes, "{name}");
    }
    assert!(!root.join(".arp/changes").join(id).exists());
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

fn table<'a>(interpretation: &'a Value, sheet: &str) -> &'a Value {
    interpretation["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["sheet"] == sheet && e["kind"] == "table")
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

fn project() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    Store::init(temp.path(), "docs").unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/office/issue-list.xlsx"),
        temp.path().join("docs").join(ID),
    )
    .unwrap();
    temp
}

/// The review of the proposal a person does after an edit outside ARP,
/// through the CLI: read the proposal's interpretation, give the new cells a
/// role, accept it, save it into the proposal, record and adopt. No correction
/// is made again.
fn review_proposal(root: &Path, id: &str) -> Value {
    let view = root.join("proposal-structure.yml");
    let read = arp4(
        root,
        &[
            "documents",
            "structure-read",
            id,
            "--proposal",
            "--out",
            view.to_str().unwrap(),
        ],
    );
    let mut value = data::read(&view, None).unwrap();
    read_everything(&mut value);
    data::write(&view, &value).unwrap();
    let extraction = root.join(".arp/changes").join(id).join("extraction.json");
    arp4(
        root,
        &[
            "spec",
            "structure",
            "review",
            "--extraction",
            extraction.to_str().unwrap(),
            "--structure",
            view.to_str().unwrap(),
            "--decision",
            "accepted",
            "--actor",
            "structure-reviewer",
            "--reason",
            "Checked what the edit changed",
        ],
    );
    arp4(
        root,
        &[
            "documents",
            "structure-save",
            id,
            "--proposal",
            "--input",
            view.to_str().unwrap(),
        ],
    );
    let prompt = root.join("prompt.txt");
    arp4(
        root,
        &[
            "documents",
            "record",
            id,
            "--model",
            "test",
            "--actor",
            "test",
            "--prompt",
            prompt.to_str().unwrap(),
        ],
    );
    arp4(root, &["documents", "adopt", id]);
    read
}

/// The interpretation of the adopted document and its validation.
fn adopted(root: &Path, id: &str) -> (Value, Value) {
    let store = Store::open(root).unwrap();
    let inspected = store.inspect(&store.document(id).unwrap(), false).unwrap();
    let (interpretation, _) = store
        .interpretation(&inspected)
        .unwrap()
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    let validation = structure::validate(root, &inspected.extraction, &interpretation).unwrap();
    (interpretation, validation)
}

#[test]
fn a_row_inserted_above_a_reviewed_table_in_excel_moves_the_table_with_its_corrections_is_rejected_without_identity_proof()
 {
    let temp = project();
    let root = temp.path();
    adopt_reviewed(root, ID, |_| {});
    edit_in_excel(
        root,
        ID,
        &[json!({"id":"note","sheet":SHEET,"reason":"注記","kind":"insert_rows","at":5,"count":1})],
        &[json!({"sheet":SHEET,"cell":"B5","after":"注記"})],
    );
    rejects_external_structure(root, ID);
}

#[test]
fn a_value_edited_in_excel_keeps_the_table_and_reads_the_new_value() {
    let temp = project();
    let root = temp.path();
    let store = adopt_reviewed(root, ID, |_| {});
    edit_in_excel(
        root,
        ID,
        &[],
        &[json!({"sheet":SHEET,"cell":"J15","after":"完了"})],
    );
    let imported = import(root, ID);
    let carried = &imported["structure"];
    assert_eq!(carried["by"], "alignment");
    assert_eq!(carried["operations"], json!([]));
    assert_eq!(carried_cells(carried, "changed"), ["s1-J15"]);
    assert_eq!(carried["review"], "pending");
    let (interpretation, report) = store
        .structure(ID, true)
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    assert_eq!(report["conflicts"], json!([]));
    let table = table(&interpretation, SHEET);
    assert_eq!(cell(table, "J15").unwrap()["text_state"], "read");
    assert_eq!(headers(table, "J15"), ["s1-G7", "s1-J8", "s1-B15"]);
    assert!(
        carried["affected"].as_array().unwrap().contains(
            &json!({"kind":"element","id":table["id"],"reason":"changed","cells":["s1-J15"]})
        ),
        "{carried}"
    );
}

#[test]
fn a_row_inserted_inside_a_table_in_excel_joins_it_like_apply_does_is_rejected_without_identity_proof()
 {
    let temp = project();
    let root = temp.path();
    adopt_reviewed(root, ID, |_| {});
    edit_in_excel(
        root,
        ID,
        &[
            json!({"id":"mid","sheet":SHEET,"reason":"途中に追加","kind":"insert_rows","at":13,"count":1,"style_from":12}),
        ],
        &[
            json!({"sheet":SHEET,"cell":"B13","after":"4.5"}),
            json!({"sheet":SHEET,"cell":"E13","after":"仕様"}),
            json!({"sheet":SHEET,"cell":"F13","after":"追加の課題"}),
            json!({"sheet":SHEET,"cell":"J13","after":"未着手"}),
        ],
    );
    rejects_external_structure(root, ID);
}

#[test]
fn a_column_inserted_in_excel_joins_its_header_group_is_rejected_without_identity_proof() {
    let temp = project();
    let root = temp.path();
    adopt_reviewed(root, ID, |_| {});
    edit_in_excel(
        root,
        ID,
        &[
            json!({"id":"checker","sheet":SHEET,"reason":"確認者の列","kind":"insert_columns","at":9,"count":1}),
        ],
        &[
            json!({"sheet":SHEET,"cell":"I8","after":"確認者"}),
            json!({"sheet":SHEET,"cell":"I9","after":"佐藤"}),
            json!({"sheet":SHEET,"cell":"I15","after":"佐藤"}),
        ],
    );
    rejects_external_structure(root, ID);
}

#[test]
fn a_picture_reading_follows_the_picture_when_rows_move_and_pictures_are_added_is_rejected_without_identity_proof()
 {
    let temp = project();
    let root = temp.path();
    // The picture on the summary sheet, the only one when it was read.
    edit_in_excel(
        root,
        ID,
        &[
            json!({"id":"chart","sheet":SUMMARY,"reason":"図","kind":"add_image","asset":"assets/picture.png","anchor":{"from":{"cell":"B12"},"to":{"cell":"D16"}}}),
        ],
        &[],
    );
    adopt_reviewed(root, ID, |_| {});
    // In Excel: another picture added on the first sheet, which takes the
    // first image name, and two rows inserted above the read picture.
    edit_in_excel(
        root,
        ID,
        &[
            json!({"id":"logo","sheet":SHEET,"reason":"ロゴ","kind":"add_image","asset":"assets/logo.png","anchor":{"from":{"cell":"L2"},"to":{"cell":"M4"}}}),
            json!({"id":"rows","sheet":SUMMARY,"reason":"行","kind":"insert_rows","at":1,"count":2}),
        ],
        &[],
    );
    rejects_external_structure(root, ID);
}

#[test]
fn a_changed_picture_is_read_again() {
    let temp = project();
    let root = temp.path();
    edit_in_excel(
        root,
        ID,
        &[
            json!({"id":"chart","sheet":SUMMARY,"reason":"図","kind":"add_image","asset":"assets/picture.png","anchor":{"from":{"cell":"B12"},"to":{"cell":"D16"}}}),
        ],
        &[],
    );
    adopt_reviewed(root, ID, |_| {});
    // The picture replaced by another one in the same place.
    let original = root.join("docs").join(ID);
    let mut book = zip_entries(&original);
    let media = book
        .keys()
        .find(|name| name.starts_with("xl/media/"))
        .unwrap()
        .clone();
    let mut other = png();
    other.extend_from_slice(b"trailing bytes keep the PNG valid");
    book.insert(media, other);
    write_zip(&original, &book);
    let imported = import(root, ID);
    let carried = &imported["structure"];
    assert_eq!(carried["review"], "pending", "{carried}");
    assert!(
        carried["affected"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "visual" && item["reason"] == "changed"),
        "{carried}"
    );
    let store = Store::open(root).unwrap();
    let (interpretation, _) = store
        .structure(ID, true)
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    let visual = interpretation["visuals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "image")
        .unwrap();
    assert_eq!(visual["state"], "not_examined");
}

#[test]
fn a_replaced_workbook_falls_back_to_matching_cells_by_address_is_rejected_without_identity_proof()
{
    let temp = project();
    let root = temp.path();
    adopt_reviewed(root, ID, |_| {});
    // Another workbook saved over the original: its sheets are not these.
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.xlsx"),
        root.join("docs").join(ID),
    )
    .unwrap();
    rejects_external_structure(root, ID);
}

fn zip_entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut entries = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let mut bytes = vec![];
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(entry.name().unwrap().into_owned(), bytes);
    }
    entries
}

fn write_zip(path: &Path, entries: &BTreeMap<String, Vec<u8>>) {
    let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
    // [Content_Types].xml sorts first, as Office expects.
    for (name, bytes) in entries {
        writer
            .start_file(
                name.as_str(),
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
}

/// A table the parser found in a Word document, corrected by a reader to be
/// text, stays text after paragraphs are added before it in Word.
#[test]
fn a_corrected_table_in_word_stays_corrected_after_paragraphs_are_added_before_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    let id = "order.docx";
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.docx"),
        root.join("docs").join(id),
    )
    .unwrap();
    let store = adopt_reviewed(root, id, |value| {
        // The parser's table A3:C4 is no table to this reader.
        for element in value["elements"].as_array_mut().unwrap() {
            if element["kind"] == "table" {
                element["kind"] = json!("text");
                // Only a table lists descriptions.
                element.as_object_mut().unwrap().remove("descriptions");
                for cell in element["cells"].as_array_mut().unwrap() {
                    cell["role"] = json!("text");
                    cell["headers"] = json!([]);
                }
            }
        }
    });
    let before = store.structure(id, false).unwrap().0.to_value();
    let corrected = before["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["sheet"] == "document" && cell(e, "A3").is_some())
        .unwrap()
        .clone();
    assert_eq!(corrected["kind"], "text");

    // In Word: two paragraphs added after the title.
    let original = root.join("docs").join(id);
    let mut entries = zip_entries(&original);
    let document = String::from_utf8(entries["word/document.xml"].clone()).unwrap();
    let title_end = document.find("</w:p>").unwrap() + "</w:p>".len();
    let document = format!(
        "{}<w:p><w:r><w:t>Added note</w:t></w:r></w:p><w:p><w:r><w:t>Another note</w:t></w:r></w:p>{}",
        &document[..title_end],
        &document[title_end..]
    );
    entries.insert("word/document.xml".into(), document.into_bytes());
    write_zip(&original, &entries);

    let imported = import(root, id);
    let carried = &imported["structure"];
    assert_eq!(carried["by"], "alignment", "{imported}");
    assert!(carried_cells(carried, "changed").is_empty(), "{carried}");
    let (interpretation, report) = store
        .structure(id, true)
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    assert_eq!(report["conflicts"], json!([]), "{report}");
    let elements = interpretation["elements"].as_array().unwrap();
    assert!(
        !elements
            .iter()
            .any(|e| e["sheet"] == "document" && e["kind"] == "table"),
        "{interpretation}"
    );
    let still = elements
        .iter()
        .find(|e| e["id"] == corrected["id"])
        .unwrap();
    assert_eq!(still["kind"], "text");
    // Its cells moved two paragraphs down, the new ones stay the parser's.
    let addresses: Vec<&str> = still["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["address"].as_str().unwrap())
        .collect();
    assert_eq!(addresses, ["A5", "B5", "C5", "A6", "B6", "C6"]);

    review_proposal(root, id);
    let (_, validation) = adopted(root, id);
    assert_eq!(validation["ready"], true, "{validation}");
}

/// The correction journal of the adopted document.
fn journal(root: &Path, id: &str) -> Value {
    data::read(
        &root.join(".arp/documents").join(id).join("mappings.yml"),
        Some("mappings"),
    )
    .unwrap()["interpretation"]
        .clone()
}

/// The adopted extraction of `ID` with `edit` applied, as the extraction of
/// a new version of the original, whose bytes change so that its hash does.
fn next_version(root: &Path, edit: impl FnOnce(&mut Value)) -> Value {
    let store = Store::open(root).unwrap();
    let mut extraction =
        arp4_cli::extraction::read(&store.document(ID).unwrap().join("extraction.json"))
            .unwrap()
            .to_value();
    edit(&mut extraction);
    let original = root.join("docs").join(ID);
    let mut bytes = fs::read(&original).unwrap();
    bytes.push(0);
    fs::write(&original, &bytes).unwrap();
    extraction["source"]["sha256"] = json!(data::hash(&bytes));
    extraction
}

fn add_cells(extraction: &mut Value, cells: &[(&str, &str)]) {
    let sheet = extraction["sheets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["name"] == SHEET)
        .unwrap();
    let template = sheet["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == "J15")
        .unwrap()
        .clone();
    for (address, value) in cells {
        let mut cell = template.clone();
        cell["address"] = json!(address);
        cell["value"] = json!(value);
        sheet["cells"].as_array_mut().unwrap().push(cell);
    }
}

#[test]
fn a_table_the_parser_got_right_is_recorded_as_its_reading_only() {
    let temp = project();
    let root = temp.path();
    let store = adopt_reviewed(root, ID, |_| {});
    let interpretation = store.structure(ID, false).unwrap().0.to_value();
    let table = table(&interpretation, SHEET);
    assert_eq!(table["reading"]["method"], "human");
    let journal = journal(root, ID);
    // The reader only read the table, so no correction of it is recorded,
    // only its reading, bound to its first cell.
    assert!(
        !journal["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["element"]["id"] == table["id"]),
        "{journal}"
    );
    let reading = journal["readings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["element"] == table["id"])
        .unwrap();
    assert_eq!(reading["reading"], table["reading"]);
    assert_eq!(reading["anchor"], table["cells"][0]["address"]);
    // The text elements, whose roles the reader assigned, are corrections.
    assert!(
        journal["elements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["element"]["kind"] == "text"),
        "{journal}"
    );
    // No text_state differs from what the parser reads.
    assert_eq!(journal["cell_states"], json!([]));
}

#[test]
fn a_table_the_parser_got_right_is_inferred_again_with_new_rows_and_keeps_its_reading() {
    let temp = project();
    let root = temp.path();
    let store = adopt_reviewed(root, ID, |_| {});
    let before = store.structure(ID, false).unwrap().0.to_value();
    let journal = journal(root, ID);
    // A new issue right below the table, matched by address only.
    let current = next_version(root, |extraction| {
        add_cells(
            extraction,
            &[("B16", "8"), ("F16", "課題内容"), ("J16", "未着手")],
        );
    });
    let (replayed, report) = structure::replay_corrections(
        root,
        &journal,
        &crate::support::typed(&current),
        &structure::Axes::default(),
    )
    .map(|(s, r)| (s.to_value(), r))
    .unwrap();
    let table = table(&replayed, SHEET);
    // The parser's table takes the new row, and the reading stays with it.
    assert!(cell(table, "J16").is_some(), "{table}");
    assert_eq!(cell(table, "J16").unwrap()["role"], "data");
    assert_eq!(table["reading"], table_reading(&before));
    assert!(
        !report["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "reading"),
        "{report}"
    );
}

fn table_reading(interpretation: &Value) -> Value {
    table(interpretation, SHEET)["reading"].clone()
}

#[test]
fn a_cell_a_reader_found_unreadable_stays_so_until_it_changes() {
    let temp = project();
    let root = temp.path();
    let store = Store::open(root).unwrap();
    store.import(&root.join("docs").join(ID)).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "realign test").unwrap();
    store.record(ID, "test", "test", &prompt).unwrap();
    store.adopt(ID).unwrap();
    let mut value = store.structure(ID, false).unwrap().0.to_value();
    let table_id = table(&value, SHEET)["id"].clone();
    for element in value["elements"].as_array_mut().unwrap() {
        if element["id"] == table_id {
            for cell in element["cells"].as_array_mut().unwrap() {
                if cell["address"] == "F12" {
                    cell["text_state"] = json!("unreadable");
                }
            }
        }
    }
    store.save_structure(ID, &value, false).unwrap();
    let journal = journal(root, ID);
    // Only the state is recorded; the table itself is the parser's.
    assert!(
        !journal["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["element"]["id"] == table_id)
    );
    assert_eq!(journal["cell_states"].as_array().unwrap().len(), 1);
    assert_eq!(journal["cell_states"][0]["text_state"], "unreadable");

    // An unrelated change leaves it unreadable.
    let current = next_version(root, |extraction| {
        add_cells(extraction, &[("L20", "memo")]);
    });
    let (replayed, _) = structure::replay_corrections(
        root,
        &journal,
        &crate::support::typed(&current),
        &structure::Axes::default(),
    )
    .map(|(s, r)| (s.to_value(), r))
    .unwrap();
    assert_eq!(
        cell(table(&replayed, SHEET), "F12").unwrap()["text_state"],
        "unreadable"
    );

    // A change of the cell itself has it examined again.
    let current = next_version(root, |extraction| {
        for sheet in extraction["sheets"].as_array_mut().unwrap() {
            if sheet["name"] != SHEET {
                continue;
            }
            for cell in sheet["cells"].as_array_mut().unwrap() {
                if cell["address"] == "F12" {
                    cell["value"] = json!("書き直した課題");
                }
            }
        }
    });
    let (replayed, report) = structure::replay_corrections(
        root,
        &journal,
        &crate::support::typed(&current),
        &structure::Axes::default(),
    )
    .map(|(s, r)| (s.to_value(), r))
    .unwrap();
    let f12 = cell(table(&replayed, SHEET), "F12").unwrap();
    assert_eq!(f12["text_state"], "not_examined");
    assert!(
        report["conflicts"]
            .as_array()
            .unwrap()
            .contains(&json!({"kind":"cell","id":f12["id"],"reason":"source_cells_changed"})),
        "{report}"
    );
}

/// Writes `text` into the empty cell `address` on `row` of the worksheet
/// `part`, as an application that fills a blank cell does: the cell element,
/// when the sheet keeps one for its format, takes the text.
fn write_text_cell(root: &Path, id: &str, part: &str, row: u32, address: &str, text: &str) {
    let original = root.join("docs").join(id);
    let mut entries = zip_entries(&original);
    let sheet = String::from_utf8(entries[part].clone()).unwrap();
    let start = sheet.find(&format!("<row r=\"{row}\"")).unwrap();
    let row_end = start + sheet[start..].find("</row>").unwrap();
    let written = format!("<c r=\"{address}\" t=\"inlineStr\"><is><t>{text}</t></is></c>");
    let sheet = match sheet[start..row_end].find(&format!("<c r=\"{address}\"")) {
        Some(at) => {
            let at = start + at;
            let end = at + sheet[at..].find("/>").unwrap() + 2;
            assert!(!sheet[at..end].contains("<v>"), "{address} is not empty");
            format!("{}{written}{}", &sheet[..at], &sheet[end..])
        }
        None => format!("{}{written}{}", &sheet[..row_end], &sheet[row_end..]),
    };
    entries.insert(part.to_owned(), sheet.into_bytes());
    write_zip(&original, &entries);
}

/// Corrects the parser's table on `sheet` to text, as a reader who finds it
/// no table does.
fn not_a_table(sheet: &'static str) -> impl FnOnce(&mut Value) {
    move |value: &mut Value| {
        for element in value["elements"].as_array_mut().unwrap() {
            if element["kind"] == "table" && element["sheet"] == sheet {
                element["kind"] = json!("text");
                // Only a table lists descriptions.
                element.as_object_mut().unwrap().remove("descriptions");
                for cell in element["cells"].as_array_mut().unwrap() {
                    cell["role"] = json!("text");
                    cell["headers"] = json!([]);
                }
            }
        }
    }
}

fn element_holding<'a>(interpretation: &'a Value, sheet: &str, address: &str) -> &'a Value {
    interpretation["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["sheet"] == sheet && cell(e, address).is_some())
        .unwrap_or_else(|| panic!("no element holds {sheet}!{address}"))
}

#[test]
fn a_table_corrected_to_text_in_excel_takes_what_is_added_inside_it_is_rejected_without_identity_proof()
 {
    let temp = project();
    let root = temp.path();
    adopt_reviewed(root, ID, not_a_table(SUMMARY));
    // In Excel: a row added below the block and a note in its empty C4.
    edit_in_excel(
        root,
        ID,
        &[
            json!({"id":"total","sheet":SUMMARY,"reason":"行","kind":"insert_rows","at":9,"count":1,"style_from":8}),
        ],
        &[
            json!({"sheet":SUMMARY,"cell":"B9","after":"合計"}),
            json!({"sheet":SUMMARY,"cell":"C9","after":"9"}),
            json!({"sheet":SUMMARY,"cell":"D9","after":"9"}),
        ],
    );
    write_text_cell(root, ID, "xl/worksheets/sheet2.xml", 4, "C4", "注");
    rejects_external_structure(root, ID);
}

#[test]
fn a_new_table_apart_from_the_corrected_elements_stays_the_parsers_is_rejected_without_identity_proof()
 {
    let temp = project();
    let root = temp.path();
    adopt_reviewed(root, ID, not_a_table(SUMMARY));
    // In Excel: a new block well below the summary.
    edit_in_excel(
        root,
        ID,
        &[
            json!({"id":"block","sheet":SUMMARY,"reason":"表","kind":"insert_rows","at":20,"count":2}),
        ],
        &[
            json!({"sheet":SUMMARY,"cell":"B20","after":"項目"}),
            json!({"sheet":SUMMARY,"cell":"C20","after":"値"}),
            json!({"sheet":SUMMARY,"cell":"B21","after":"件数"}),
            json!({"sheet":SUMMARY,"cell":"C21","after":"3"}),
        ],
    );
    rejects_external_structure(root, ID);
}

/// A table a reader corrected to text in Word takes a row added to it in
/// Word, instead of the parser finding the table again in the new row.
#[test]
fn a_table_corrected_to_text_in_word_takes_a_row_added_to_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    let id = "order.docx";
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.docx"),
        root.join("docs").join(id),
    )
    .unwrap();
    let store = adopt_reviewed(root, id, not_a_table("document"));
    let corrected = element_holding(
        &store.structure(id, false).unwrap().0.to_value(),
        "document",
        "A3",
    )
    .clone();

    let original = root.join("docs").join(id);
    let mut entries = zip_entries(&original);
    let document = String::from_utf8(entries["word/document.xml"].clone()).unwrap();
    let end = document.find("</w:tbl>").unwrap();
    let row = "<w:tr><w:tc><w:p><w:r><w:t>Added product</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>5</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>99</w:t></w:r></w:p></w:tc></w:tr>";
    let document = format!("{}{row}{}", &document[..end], &document[end..]);
    entries.insert("word/document.xml".into(), document.into_bytes());
    write_zip(&original, &entries);

    let imported = import(root, id);
    let carried = &imported["structure"];
    assert_eq!(carried["by"], "alignment", "{imported}");
    let (interpretation, _) = store
        .structure(id, true)
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    assert!(
        !interpretation["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["sheet"] == "document" && e["kind"] == "table"),
        "{interpretation}"
    );
    let text = element_holding(&interpretation, "document", "A5");
    assert_eq!(text["id"], corrected["id"]);
    assert_eq!(text["cells"].as_array().unwrap().len(), 9);
    assert!(
        text["cells"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["role"] == "text")
    );
    review_proposal(root, id);
    let (_, validation) = adopted(root, id);
    assert_eq!(validation["ready"], true, "{validation}");
}
