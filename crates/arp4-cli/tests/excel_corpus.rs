use crate::support::excel_corpus;

use arp4_cli::excel::Workbook;
use serde_json::Value;
use std::fs;

/// The generated mixed workbook in the sources folder; its file name is its document ID.
const MIXED: &str = "設備保全_複合レイアウト.xlsx";

#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_windows_ocr_reads_imported_image() {
    let image = include_bytes!("support/excel_corpus/assets/label.png");
    let result = arp4_cli::ocr::recognize("label.png", image);
    assert_eq!(result["status"], "available", "{result}");
    assert!(
        result["text"].as_str().unwrap().contains("PUMP-03"),
        "{result}"
    );
}

#[test]
#[ignore = "requires Windows desktop Excel; renders a diagram and overwrites the clipboard"]
fn native_diagram_render_uses_visual_anchors() {
    use arp4_cli::{
        data,
        document_structure::{self as structure, StructureCommand},
        documents::Store,
    };
    use serde_json::json;
    use std::path::Path;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path(), "docs").unwrap();
    let generated = excel_corpus::generate_mixed(&dir.path().join("docs")).unwrap();
    let original = Path::new(generated["output"].as_str().unwrap());
    let before = fs::read(original).unwrap();
    let imported = store.import(original).unwrap();
    let extraction = Path::new(imported["proposal"].as_str().unwrap()).join("extraction.json");
    let ext = arp4_cli::extraction::read(&extraction).unwrap();
    let interpretation = dir.path().join("structure.yml");
    data::write(
        &interpretation,
        &structure::initialize(dir.path(), &ext).unwrap().to_value(),
    )
    .unwrap();
    let result = structure::execute(
        dir.path(),
        StructureCommand::Render {
            extraction,
            structure: interpretation.clone(),
            element: "diagram-2".into(),
            id: Some("flow-view".into()),
            image: Some("evidence/flow.png".into()),
            range: None,
            timeout: 120,
        },
    )
    .unwrap();
    assert_eq!(result["rendering"]["range"], "B7:X18");
    assert_eq!(result["rendering"]["sheet"], "障害対応スイムレーン");
    let value = data::read(&interpretation, None).unwrap();
    let visual = value["visuals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "diagram-2")
        .unwrap();
    assert_eq!(visual["evidence"], json!(["flow-view"]));
    assert_eq!(visual["state"], "not_examined");
    assert_eq!(before, fs::read(original).unwrap());
    assert!(
        fs::read(result["image_path"].as_str().unwrap())
            .unwrap()
            .len()
            > 33
    );
}

#[test]
fn edited_visuals_in_work_view_survive_save_and_capture() {
    use arp4_cli::{data, documents::Store, specifications};
    use serde_json::json;
    use std::{path::Path, process::Command};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path(), "docs").unwrap();
    let generated = excel_corpus::generate_mixed(&dir.path().join("docs")).unwrap();
    let original_path = Path::new(generated["output"].as_str().unwrap());
    let original = fs::read(original_path).unwrap();
    let imported = store.import(original_path).unwrap();
    assert_eq!(imported["document_id"], MIXED);
    let prompt = dir.path().join("prompt.txt");
    fs::write(&prompt, "mixed fixture import").unwrap();
    store
        .record(
            imported["document_id"].as_str().unwrap(),
            "test",
            "fixture",
            &prompt,
        )
        .unwrap();
    store
        .adopt(imported["document_id"].as_str().unwrap())
        .unwrap();
    let extraction = store.document(MIXED).unwrap().join("extraction.json");
    let ext = arp4_cli::extraction::read(&extraction).unwrap();
    let managed = dir.path().join(format!(".arp/work/structure/{MIXED}.yml"));
    fs::create_dir_all(managed.parent().unwrap()).unwrap();
    let run = |command: &str| {
        let mut process = Command::new(env!("CARGO_BIN_EXE_arp4"));
        match command {
            "read" => {
                process
                    .args(["documents", "structure-read", MIXED, "--root"])
                    .arg(dir.path())
                    .arg("--out")
                    .arg(&managed);
            }
            "check" | "review" | "edit" => {
                process
                    .args(["spec", "structure", "--root"])
                    .arg(dir.path())
                    .arg(command)
                    .arg("--extraction")
                    .arg(&extraction)
                    .arg("--structure")
                    .arg(&managed);
                if command == "edit" {
                    process.arg("--input").arg(dir.path().join("edits.json"));
                }
                if command == "review" {
                    process.args([
                        "--decision",
                        "accepted",
                        "--actor",
                        "scenario-reviewer",
                        "--reason",
                        "Checked generated fixture cells and visuals",
                    ]);
                }
            }
            "save" => {
                process
                    .args(["documents", "structure-save", MIXED, "--root"])
                    .arg(dir.path())
                    .arg("--input")
                    .arg(&managed);
            }
            _ => unreachable!(),
        }
        let output = process.output().unwrap();
        assert!(
            output.status.success(),
            "{command}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };

    run("read");
    let mut value = data::read(&managed, None).unwrap();
    let revision = data::hash(&data::encoded(&value));
    for element in value["elements"].as_array_mut().unwrap() {
        let sheet = ext
            .sheets
            .iter()
            .find(|sheet| sheet["name"] == element["sheet"])
            .unwrap();
        for cell in element["cells"].as_array_mut().unwrap() {
            let original_cell = sheet
                .cells
                .iter()
                .find(|source| cell["address"] == source.address())
                .unwrap();
            if cell["role"] == "unassigned" {
                cell["role"] = json!("text");
            }
            cell["text_state"] = json!(if (original_cell.value().is_null()
                || original_cell.value() == "")
                && original_cell.formula().is_none()
            {
                "empty"
            } else {
                "read"
            });
        }
    }
    assert!(
        value["visuals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "image")
    );
    assert!(
        value["visuals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "diagram")
    );
    for visual in value["visuals"].as_array_mut().unwrap() {
        visual["state"] = json!("read");
        visual["actor"] = json!("scenario-reader");
        visual["description"] = json!("Reviewed generated fixture visual");
        if visual["kind"] == "image" {
            visual["evidence"] = json!([visual["sources"][0]]);
            if visual["ocr"]["status"] == "not_examined" {
                visual["ocr"] = json!({"status":"unavailable","text":"",
                    "reason":"OCR unavailable in fixture test"});
            }
        } else {
            let sources = visual["sources"].clone();
            visual["graph"] = json!({
                "nodes":[{"id":"first","label":"First step","sources":[sources[0]]},
                         {"id":"second","label":"Second step","sources":[sources[2]]}],
                // A line without text is an edge without a label.
                "edges":[{"from":"first","to":"second","label":"Flow","sources":[sources[1]]},
                         {"from":"second","to":"first","sources":[sources[1]]}],
                "reading":{"method":"human","actor":"scenario-reader","reason":"Generated fixture flow"}
            });
        }
    }
    data::write(
        &dir.path().join("edits.json"),
        &json!({
            "revision":revision,
            "elements":{"upsert":value["elements"]},
            "visuals":{"upsert":value["visuals"]}
        }),
    )
    .unwrap();
    run("edit");
    assert_eq!(data::read(&managed, None).unwrap(), value);
    run("check");
    run("review");
    let reviewed = data::read(&managed, None).unwrap();
    run("save");
    assert!(!managed.exists());
    assert_eq!(
        store.structure(MIXED, false).unwrap().0.to_value(),
        reviewed
    );
    run("read");
    assert_eq!(
        data::read(&managed, None).unwrap()["visuals"],
        reviewed["visuals"]
    );
    store.review(MIXED, "reviewer").unwrap();
    let mut input = specifications::capture(std::slice::from_ref(&extraction), None).unwrap();
    arp4_cli::document_structure::attach(dir.path(), &ext, &reviewed, &mut input).unwrap();
    assert_eq!(input.structures[MIXED]["visuals"], reviewed["visuals"]);
    assert_eq!(fs::read(original_path).unwrap(), original);
}

#[test]
fn structure_reads_imported_images_and_captures_visual_graphs() {
    use arp4_cli::{
        data,
        document_structure::{self as structure, Decision, StructureCommand},
        documents::Store,
        semantic, specifications,
    };
    use serde_json::json;
    use std::path::Path;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path(), "docs").unwrap();
    let generated = excel_corpus::generate_mixed(&dir.path().join("docs")).unwrap();
    let imported = store
        .import(Path::new(generated["output"].as_str().unwrap()))
        .unwrap();
    let extraction = Path::new(imported["proposal"].as_str().unwrap()).join("extraction.json");
    let ext = arp4_cli::extraction::read(&extraction).unwrap();
    let interpretation = dir.path().join("structure.yml");
    let mut value = structure::initialize(dir.path(), &ext).unwrap().to_value();
    data::write(&interpretation, &value).unwrap();
    let read = || {
        structure::execute(
            dir.path(),
            StructureCommand::Read {
                extraction: extraction.clone(),
                structure: interpretation.clone(),
                sheet: vec![],
                range: None,
                whole: true,
            },
        )
    };
    let report = read().unwrap();
    // The cells are told as extraction-read tells them, in the element that
    // owns them: the font and style most cells of a sheet have once for the
    // sheet, a cell what is its own.
    let reading = arp4_cli::extraction::reading(&ext).unwrap();
    let sheet = &report["sheets"][0];
    assert_eq!(sheet["cell_font"], reading["sheets"][0]["cell_font"]);
    assert!(sheet.get("cells").is_none() && sheet.get("part").is_none());
    let cells: Vec<&serde_json::Value> = sheet["elements"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|element| element["cells"].as_array().unwrap())
        .collect();
    assert_eq!(
        cells.len(),
        reading["sheets"][0]["cells"].as_array().unwrap().len()
    );
    for original in reading["sheets"][0]["cells"].as_array().unwrap() {
        let cell = cells
            .iter()
            .find(|cell| cell["address"] == original["address"])
            .unwrap();
        for (member, value) in original.as_object().unwrap() {
            let member = if member == "id" { "source_id" } else { member };
            assert_eq!(&cell[member], value, "{cell}");
        }
    }
    assert!(
        cells
            .iter()
            .any(|cell| cell.get("font").is_none() && cell.get("style").is_none()),
        "{}",
        cells[0]
    );
    // What is unresolved is listed by state: IDs, not an entry for each.
    let unresolved = report["unresolved"].as_object().unwrap();
    assert!(!unresolved.is_empty(), "{report}");
    for (state, listed) in unresolved {
        let listed = listed.as_object().unwrap();
        assert!(!state.is_empty() && !listed.is_empty(), "{report}");
        for (kind, ids) in listed {
            match kind.as_str() {
                "cells" | "visuals" => {
                    assert!(ids.as_array().unwrap().iter().all(|id| id.is_string()))
                }
                "elements" => assert!(ids.as_object().unwrap().values().all(|c| c.is_array())),
                other => panic!("{other}: {report}"),
            }
        }
    }
    let objects: Vec<&serde_json::Value> = report["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|sheet| sheet["drawings"].as_array().into_iter().flatten())
        .collect();
    assert!(
        objects
            .iter()
            .any(|o| o["shape"] == "diamond" && o["text"] == "現場で異常を確認？")
    );
    assert!(
        objects
            .iter()
            .any(|o| o["position"]["from"]["cell"].is_string())
    );
    assert!(objects.iter().all(|o| o.get("name").is_none()
        && o.get("part").is_none()
        && o.get("sheet").is_none()
        && o.get("anchor").is_none()));
    // A member of a group is anchored where its group is, which it does not
    // repeat; outside a group the cells place a drawing.
    for object in &objects {
        let grouped = object.get("group").is_some();
        if grouped {
            assert!(object["position"]["transform"].is_object(), "{object}");
        }
        if object["kind"] != "group" && !grouped && object["position"].get("from").is_some() {
            let turned = object["position"]["transform"]
                .as_object()
                .is_some_and(|t| t.keys().any(|key| key != "off" && key != "ext"));
            assert_eq!(
                object["position"].get("transform").is_some(),
                turned,
                "{object}"
            );
        }
    }
    let image = objects.iter().find(|o| o["kind"] == "picture").unwrap();
    let image_entries = report["image_paths"].as_array().unwrap();
    assert!(image_entries.iter().all(|i| i.get("sha256").is_none()));
    let image_entry = image_entries
        .iter()
        .find(|i| i["source"] == image["source"])
        .unwrap();
    assert_eq!(image_entry["id"], image["image_id"]);
    // The drawing tells where the picture is.
    assert!(image_entry.get("sheet").is_none() && image_entry.get("position").is_none());
    let image_path = image_entry["path"].as_str().unwrap();
    assert_eq!(Path::new(image_path).file_name().unwrap(), "image-001.png");
    assert_eq!(ext["assets"].as_array().unwrap().len(), 2);
    let shared = image_entries
        .iter()
        .filter(|i| i["id"] == "image-002")
        .collect::<Vec<_>>();
    assert_eq!(shared.len(), 2);
    assert_eq!(shared[0]["path"], shared[1]["path"]);
    assert_ne!(shared[0]["source"], shared[1]["source"]);
    let bytes = fs::read(image_path).unwrap();
    let source = image["source"].clone();
    assert_eq!(
        data::hash(&bytes),
        ext.pointer(source.as_str().unwrap()).unwrap()["image"]["sha256"]
    );
    assert!(
        report["image_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["source"] == source)
    );
    // A direct extracted image is evidence without a screenshot or a region.
    for visual in value["visuals"].as_array_mut().unwrap() {
        visual["state"] = json!("read");
        visual["actor"] = json!("fixture-reader");
        visual["description"] = json!("Known generated fixture");
        if visual["kind"] == "image" {
            visual["ocr"] =
                json!({"status":"unavailable","text":"","reason":"Fixture test does not run OCR"});
        }
    }
    let image_index = value["visuals"]
        .as_array()
        .unwrap()
        .iter()
        .position(|v| v["sources"][0] == source)
        .unwrap();
    value["visuals"][image_index]["evidence"] = json!([source]);
    value["visuals"][image_index]["graph"] = json!({
        "nodes":[{"id":"label","label":"Fixture label","sources":[source]}],
        "edges":[],"reading":{"method":"vision","actor":"fixture-reader","reason":"Synthetic record for validation test"}
    });
    let diagram_index = value["visuals"]
        .as_array()
        .unwrap()
        .iter()
        .position(|v| v["kind"] == "diagram")
        .unwrap();
    let sources = value["visuals"][diagram_index]["sources"].clone();
    value["visuals"][diagram_index]["graph"] = json!({
        "nodes":[{"id":"receive","label":"警報受信","sources":[sources[0]]},{"id":"check","label":"現場確認","sources":[sources[2]]}],
        "edges":[{"from":"receive","to":"check","label":"次の処理","sources":[sources[1]]}],
        "reading":{"method":"human","actor":"fixture-reader","reason":"Known fixture flow"}
    });
    for element in value["elements"].as_array_mut().unwrap() {
        for cell in element["cells"].as_array_mut().unwrap() {
            if cell["role"] == "unassigned" {
                cell["role"] = json!("text");
            }
        }
    }
    data::write(&interpretation, &value).unwrap();
    structure::execute(
        dir.path(),
        StructureCommand::Review {
            extraction: extraction.clone(),
            structure: interpretation.clone(),
            decision: Decision::Accepted,
            actor: "fixture-reviewer".into(),
            reason: "Known fixture structure".into(),
        },
    )
    .unwrap();
    let accepted = data::read(&interpretation, None).unwrap();
    let mut input = specifications::capture(std::slice::from_ref(&extraction), None).unwrap();
    structure::apply(
        dir.path(),
        std::slice::from_ref(&interpretation),
        std::slice::from_ref(&extraction),
        &mut input,
    )
    .unwrap();
    let packet = semantic::packet(&input, MIXED).unwrap();
    assert!(
        packet["sources"]["tables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["structure"]["visuals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["graph"] == value["visuals"][diagram_index]["graph"]))
    );
    for (pointer, replacement) in [
        (
            format!("/visuals/{diagram_index}/graph/edges/0/to"),
            json!("missing"),
        ),
        (
            format!("/visuals/{diagram_index}/graph/nodes/1/id"),
            json!("receive"),
        ),
        (
            format!("/visuals/{diagram_index}/graph/edges/0/sources"),
            json!(["/sheets/99/drawings/0"]),
        ),
        (format!("/visuals/{image_index}/evidence"), json!([])),
    ] {
        let mut invalid = accepted.clone();
        *invalid.pointer_mut(&pointer).unwrap() = replacement;
        assert!(
            structure::validate(dir.path(), &ext, &invalid).is_err(),
            "{pointer}"
        );
        invalid["review"]["content_hash"] = json!(structure::json_content_hash(&invalid));
        assert!(
            structure::validate_snapshot(MIXED, &invalid).is_err(),
            "{pointer}"
        );
    }
    let mut changed = accepted.clone();
    changed["visuals"][diagram_index]["graph"]["edges"][0]["label"] = json!("Changed meaning");
    assert_eq!(
        structure::validate(dir.path(), &ext, &changed).unwrap()["ready"],
        false
    );
    // Registering a range on the diagram updates its evidence, not an unrelated cell element.
    fs::create_dir_all(dir.path().join("evidence")).unwrap();
    fs::write(dir.path().join("evidence/diagram.png"), &bytes).unwrap();
    structure::execute(
        dir.path(),
        StructureCommand::Region {
            extraction: extraction.clone(),
            structure: interpretation.clone(),
            element: value["visuals"][diagram_index]["id"]
                .as_str()
                .unwrap()
                .into(),
            id: Some("diagram-view".into()),
            image: "evidence/diagram.png".into(),
            range: Some("A1:XFD1048576".into()),
            bbox: vec![0.0, 0.0, 1.0, 1.0],
        },
    )
    .unwrap();
    let registered = data::read(&interpretation, None).unwrap();
    assert_eq!(
        registered["visuals"][diagram_index]["evidence"],
        json!(["diagram-view"])
    );
    assert_eq!(registered["review"]["status"], "pending");
    fs::write(image_path, b"changed asset").unwrap();
    assert!(
        read()
            .unwrap_err()
            .to_string()
            .contains("imported image hash mismatch")
    );
    data::write(&interpretation, &accepted).unwrap();
    let error = structure::apply(
        dir.path(),
        std::slice::from_ref(&interpretation),
        std::slice::from_ref(&extraction),
        &mut input,
    )
    .unwrap_err();
    assert!(error.to_string().contains("imported image hash mismatch"));
    fs::write(image_path, &bytes).unwrap();
    let mut escaped = ext.clone();
    escaped["assets"][0]["path"] = json!("../outside.png");
    data::write(&extraction, &escaped.to_value()).unwrap();
    data::write(
        &interpretation,
        &structure::initialize(dir.path(), &escaped)
            .unwrap()
            .to_value(),
    )
    .unwrap();
    assert!(read().is_err());
}

fn mixed_book(dir: &std::path::Path) -> Workbook {
    let report = excel_corpus::generate_mixed(dir).unwrap();
    Workbook::open(std::path::Path::new(report["output"].as_str().unwrap())).unwrap()
}

fn value_at<'a>(book: &'a Workbook, sheet: usize, address: &str) -> &'a Value {
    &book.cells[sheet]
        .iter()
        .find(|c| *c.address == *address)
        .unwrap()
        .value
}

#[test]
fn mixed_media_reads_cross_headers_sparse_cells_and_formula() {
    let dir = tempfile::tempdir().unwrap();
    let book = mixed_book(dir.path());
    assert_eq!(book.sheets.len(), 3);
    assert_eq!(value_at(&book, 0, "A5"), "18 / 20");
    assert_eq!(value_at(&book, 0, "H11"), "警報");
    assert_eq!(value_at(&book, 0, "F12"), "");
    assert_eq!(value_at(&book, 1, "G3"), "温度 80 ℃未満");
    assert_eq!(value_at(&book, 1, "M3"), "温度 80 ℃以上");
    for row in [6, 8, 10, 12, 14, 16] {
        assert_eq!(value_at(&book, 1, &format!("P{row}")), "緊急停止");
        assert_eq!(value_at(&book, 1, &format!("P{}", row + 1)), "保全員");
    }
    assert_eq!(value_at(&book, 1, "D24"), 6);
    assert!(
        book.sheets[1]["merges"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("A10:C13"))
    );
    assert_eq!(value_at(&book, 2, "R29"), "未確認");
    // These strings exist only as raster pixels, never as cell values or picture alt text.
    let cell_text = serde_json::to_string(&book.sheet_values()).unwrap();
    assert!(!cell_text.contains("IMG-ONLY-742"));
    assert!(!cell_text.contains("LABEL-ONLY-319"));
    for n in 1..=3 {
        let xml = std::str::from_utf8(&book.parts[&format!("xl/drawings/drawing{n}.xml")]).unwrap();
        let doc = roxmltree::Document::parse(xml).unwrap();
        let count = |tag| {
            doc.descendants()
                .filter(|node| node.tag_name().name() == tag)
                .count()
        };
        assert_eq!(count("pic"), 1);
        assert_eq!(count("sp"), [2, 1, 8][n - 1]);
    }
}

#[test]
fn mixed_media_scalar_writeback_preserves_all_visual_parts() {
    let dir = tempfile::tempdir().unwrap();
    let book = mixed_book(dir.path());
    let destination = dir.path().join("edited.xlsx");
    book.patch(
        &destination,
        &[serde_json::json!({"sheet":"障害対応スイムレーン","cell":"R29","after":"二名確認済み"})],
    )
    .unwrap();
    let edited = Workbook::open(&destination).unwrap();
    assert_eq!(value_at(&edited, 2, "R29"), "二名確認済み");
    for (name, bytes) in &book.parts {
        if name.starts_with("xl/drawings/")
            || name.starts_with("xl/media/")
            || name.ends_with(".rels")
        {
            assert_eq!(&edited.parts[name], bytes, "visual part changed: {name}");
        }
    }
    assert_eq!(edited.sheets[1]["merges"], book.sheets[1]["merges"]);
}

#[test]
fn mixed_media_row_and_column_insertion_moves_every_visual_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let book = mixed_book(dir.path());
    let destination = dir.path().join("shifted.xlsx");
    let operations: Vec<_> = book.sheets.iter().enumerate().flat_map(|(i,sheet)| [
        serde_json::json!({"id":format!("rows-{i}"),"sheet":sheet["name"],"reason":"mixed media regression","kind":"insert_rows","at":1,"count":2}),
        serde_json::json!({"id":format!("cols-{i}"),"sheet":sheet["name"],"reason":"mixed media regression","kind":"insert_columns","at":1,"count":1})
    ]).collect();
    book.patch_with_operations(&destination, &operations, &[])
        .unwrap();
    let shifted = Workbook::open(&destination).unwrap();
    assert_eq!(value_at(&shifted, 0, "B7"), "18 / 20");
    assert_eq!(value_at(&shifted, 2, "S31"), "未確認");
    assert!(
        shifted.sheets[1]["merges"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("B12:D15"))
    );
    for (name, bytes) in &book.parts {
        if name.starts_with("xl/media/") || name.ends_with(".rels") {
            assert_eq!(&shifted.parts[name], bytes);
        }
    }
    for n in 1..=3 {
        let key = format!("xl/drawings/drawing{n}.xml");
        let before =
            roxmltree::Document::parse(std::str::from_utf8(&book.parts[&key]).unwrap()).unwrap();
        let after =
            roxmltree::Document::parse(std::str::from_utf8(&shifted.parts[&key]).unwrap()).unwrap();
        for (tag, delta) in [("row", 2), ("col", 1)] {
            let coordinates = |doc: &roxmltree::Document| -> Vec<u32> {
                doc.descendants()
                    .filter(|node| node.tag_name().name() == tag)
                    .map(|node| node.text().unwrap().parse().unwrap())
                    .collect()
            };
            let expected: Vec<_> = coordinates(&before)
                .into_iter()
                .map(|v| v + delta)
                .collect();
            assert_eq!(coordinates(&after), expected, "{key}: {tag}");
        }
        // All shape text, geometry, picture references and ordering survive unchanged.
        let bodies = |doc: &roxmltree::Document| -> Vec<String> {
            doc.descendants()
                .filter(|node| matches!(node.tag_name().name(), "sp" | "pic"))
                .map(|node| doc.input_text()[node.range()].to_owned())
                .collect()
        };
        assert_eq!(bodies(&before), bodies(&after));
    }
}

#[test]
fn mixed_media_generation_is_reproducible_and_protects_manual_edits() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = mixed_book(a.path());
    let second = mixed_book(b.path());
    assert_eq!(first.raw, second.raw);
    assert_eq!(mixed_book(a.path()).raw, first.raw);
    let path = a.path().join("設備保全_複合レイアウト.xlsx");
    fs::write(&path, b"manual edit").unwrap();
    assert!(excel_corpus::generate_mixed(a.path()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"manual edit");
}

#[test]
fn native_mixed_import_extracts_visuals_assets_and_reviewable_tables() {
    use arp4_cli::{data, document_structure, documents::Store};
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("sources");
    let book = mixed_book(&source);
    let store = Store::init(dir.path(), "sources").unwrap();
    let imported = store
        .import(&source.join("設備保全_複合レイアウト.xlsx"))
        .unwrap();
    let proposal = std::path::PathBuf::from(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json"))
        .unwrap()
        .to_value();
    assert_eq!(extraction["assets"].as_array().unwrap().len(), 2);
    for asset in extraction["assets"].as_array().unwrap() {
        assert!(["available", "unavailable"].contains(&asset["ocr"]["status"].as_str().unwrap()));
        assert!(asset["ocr"]["text"].is_string());
        assert!(!asset["ocr"]["reason"].as_str().unwrap().is_empty());
    }
    let mut pictures = 0;
    let mut texts = vec![];
    for sheet in extraction["sheets"].as_array().unwrap() {
        for drawing in sheet["drawings"].as_array().unwrap() {
            if drawing["kind"] == "picture" {
                pictures += 1;
                let image = &drawing["image"];
                let bytes = fs::read(
                    proposal
                        .join("assets")
                        .join(image["asset"].as_str().unwrap()),
                )
                .unwrap();
                assert_eq!(bytes, book.parts[image["part"].as_str().unwrap()]);
                assert_eq!(data::hash(&bytes), image["sha256"]);
            }
            if drawing["text"] != "" {
                texts.push(drawing["text"].as_str().unwrap());
            }
        }
    }
    assert_eq!(pictures, 3);
    assert_eq!(texts.len(), 9);
    assert!(texts.contains(&"図形のみ: 二名で復旧確認"));
    let captured =
        arp4_cli::specifications::capture(&[proposal.join("extraction.json")], None).unwrap();
    let visual_sources: Vec<_> = captured
        .sources
        .iter()
        .filter(|s| s.location.contains("/drawings/"))
        .collect();
    assert_eq!(visual_sources.len(), 9);
    assert!(visual_sources.iter().all(|s| s.context.is_none()));
    assert!(
        visual_sources
            .iter()
            .any(|s| s.text == "図形のみ: 二名で復旧確認")
    );
    let structure = document_structure::initialize(dir.path(), &crate::support::typed(&extraction))
        .unwrap()
        .to_value();
    for visual in structure["visuals"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "image")
    {
        let source = visual["sources"][0].as_str().unwrap();
        let drawing = extraction.pointer(source).unwrap();
        let asset_name = drawing["image"]["asset"]
            .as_str()
            .or_else(|| drawing["path"].as_str())
            .unwrap();
        let asset = extraction["assets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|asset| asset["path"] == asset_name)
            .unwrap();
        // The reading is carried over; its layout stays with the asset.
        for key in ["status", "text", "reason"] {
            assert_eq!(visual["ocr"][key], asset["ocr"][key]);
        }
        assert!(visual["ocr"].get("layout").is_none());
        assert!(asset["ocr"]["layout"]["cells"].is_array());
    }
    let tables: Vec<_> = structure["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "table")
        .collect();
    assert_eq!(tables.len(), 4);
    let matrix = tables
        .iter()
        .find(|t| {
            t["sheet"] == "交差判定マトリクス"
                && t["cells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["address"] == "P6")
        })
        .unwrap();
    let cell = matrix["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == "P6")
        .unwrap();
    let headers: std::collections::BTreeSet<_> = cell["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h.as_str().unwrap())
        .collect();
    assert_eq!(
        headers,
        std::collections::BTreeSet::from(["s2-A6", "s2-D6", "s2-M3", "s2-P4", "s2-P5"])
    );
    assert_eq!(structure["review"]["status"], "pending");
    assert_eq!(
        document_structure::validate(dir.path(), &crate::support::typed(&extraction), &structure)
            .unwrap()["ready"],
        false
    );
    let asset = extraction["assets"][0]["path"].as_str().unwrap();
    fs::write(proposal.join("assets").join(asset), b"tampered").unwrap();
    assert!(store.inspect(&proposal, false).is_err());
}

/// The merge ranges regardless of order: the extraction sorts them, the
/// generator records them in the order it wrote them.
fn merge_set(merges: &Value) -> std::collections::BTreeSet<&str> {
    merges
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect()
}

#[test]
fn generated_design_documents_preserve_labeled_cells_and_layout_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let report = excel_corpus::generate(dir.path()).unwrap();
    assert_eq!(report["workbooks"], 6);
    assert_eq!(report["sheets"], 24);
    assert_eq!(report["logical_tables"], 60);
    let expected: Value =
        serde_json::from_slice(&fs::read(dir.path().join("expected.json")).unwrap()).unwrap();
    for book in expected["books"].as_array().unwrap() {
        let actual = Workbook::open(&dir.path().join(book["file"].as_str().unwrap())).unwrap();
        let sheets = actual.sheet_values();
        assert_eq!(sheets.len(), 4);
        for (index, sheet) in book["sheets"].as_array().unwrap().iter().enumerate() {
            let extracted = &sheets[index];
            assert_eq!(extracted["name"], sheet["name"]);
            assert_eq!(merge_set(&extracted["merges"]), merge_set(&sheet["merges"]));
            for table in sheet["tables"].as_array().unwrap() {
                for row in table["records"].as_array().unwrap() {
                    for field in row["fields"].as_array().unwrap() {
                        let cell = extracted["cells"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|c| c["address"] == field["anchor"]);
                        // Empty anchors may be absent in extraction; nonempty text must match exactly.
                        if field["value"] != "" || cell.is_some() {
                            assert_eq!(
                                cell.unwrap()["value"],
                                field["value"],
                                "{} / {} / {}",
                                book["file"],
                                sheet["name"],
                                field["anchor"]
                            );
                        }
                    }
                }
            }
            let part = &actual.parts[&format!("xl/worksheets/sheet{}.xml", index + 1)];
            let xml = roxmltree::Document::parse(std::str::from_utf8(part).unwrap()).unwrap();
            let breaks: Vec<_> = xml
                .descendants()
                .filter(|n| n.tag_name().name() == "brk")
                .map(|n| n.attribute("id").unwrap().parse::<usize>().unwrap())
                .collect();
            assert_eq!(serde_json::json!(breaks), sheet["manual_breaks_after_rows"]);
        }
    }
}

#[test]
fn regeneration_is_byte_identical_and_rejects_modified_workbooks() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    excel_corpus::generate(first.path()).unwrap();
    excel_corpus::generate(first.path()).unwrap();
    excel_corpus::generate(second.path()).unwrap();
    for entry in fs::read_dir(first.path()).unwrap() {
        let entry = entry.unwrap();
        assert_eq!(
            fs::read(entry.path()).unwrap(),
            fs::read(second.path().join(entry.file_name())).unwrap()
        );
    }
    let path = first.path().join("01_基本設計書.xlsx");
    fs::write(&path, b"manually modified").unwrap();
    assert!(excel_corpus::generate(first.path()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"manually modified");
}

#[test]
fn edge_corpus_keeps_partitions_and_labeled_cells_reproducible() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let counts = excel_corpus::generate_edges(first.path()).unwrap();
    excel_corpus::generate_edges(second.path()).unwrap();
    let mut names = std::collections::BTreeSet::new();
    for partition in ["development", "holdout"] {
        assert_eq!(counts[partition]["workbooks"], 4);
        assert_eq!(counts[partition]["sheets"], 5);
        let a = first.path().join(partition);
        let b = second.path().join(partition);
        let gold: Value =
            serde_json::from_slice(&fs::read(a.join("expected.json")).unwrap()).unwrap();
        for entry in fs::read_dir(&a).unwrap() {
            let entry = entry.unwrap();
            assert_eq!(
                fs::read(entry.path()).unwrap(),
                fs::read(b.join(entry.file_name())).unwrap()
            );
        }
        for book in gold["books"].as_array().unwrap() {
            let filename = book["file"].as_str().unwrap();
            assert!(
                names.insert(filename.to_owned()),
                "partitions must not reuse a workbook"
            );
            let sheets = Workbook::open(&a.join(filename)).unwrap().sheet_values();
            for (i, sheet) in book["sheets"].as_array().unwrap().iter().enumerate() {
                let parsed = &sheets[i];
                assert_eq!(merge_set(&parsed["merges"]), merge_set(&sheet["merges"]));
                for table in sheet["tables"].as_array().unwrap() {
                    for record in table["records"].as_array().unwrap() {
                        for field in record["fields"].as_array().unwrap() {
                            let cell = parsed["cells"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .find(|c| c["address"] == field["anchor"])
                                .unwrap();
                            assert_eq!(cell["value"], field["value"]);
                        }
                    }
                }
                for row in sheet["manual_breaks_after_rows"].as_array().unwrap() {
                    let row = row.as_u64().unwrap() as u32;
                    assert!(
                        sheet["merges"].as_array().unwrap().iter().any(|m| {
                            let (a, b) = m.as_str().unwrap().split_once(':').unwrap();
                            let a = arp4_cli::excel::coordinate(a).unwrap();
                            let b = arp4_cli::excel::coordinate(b).unwrap();
                            a.1 <= row && b.1 > row
                        }),
                        "edge page break must actually cross a merged cell"
                    );
                }
            }
        }
    }
}
