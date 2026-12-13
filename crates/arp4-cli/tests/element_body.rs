//! Persisted element bodies, independent of the writer's grid fixture builder.
use crate::support::export_confirmation;
use arp4_cli::{data, documents::Store, excel::Workbook};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Write},
};
use zip::{ZipWriter, write::SimpleFileOptions};
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

#[test]
fn all_document_formats_require_separate_layout_and_value_only_elements() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/document-roundtrip/fixtures");
    for ext in ["xlsx", "docx", "pptx", "pdf", "txt", "md", "csv", "tsv"] {
        let name = format!("order.{ext}");
        let source = temp.path().join("docs").join(&name);
        match ext {
            "txt" | "md" => fs::write(&source, "見出し\n本文\n").unwrap(),
            "csv" => fs::write(&source, "名前,数量\n商品,2\n").unwrap(),
            "tsv" => fs::write(&source, "名前\t数量\n商品\t2\n").unwrap(),
            _ => {
                fs::copy(fixtures.join(&name), &source).unwrap();
            }
        }
        store.import(&source).unwrap();
        let dir = store.proposal(&name).unwrap();
        let inspected = store.inspect(&dir, false).unwrap();
        let layout_path = dir.join("layout.yml");
        let layout = data::read(&layout_path, Some("document-layout")).unwrap();
        assert_eq!(
            layout["sheets"].as_object().unwrap().len(),
            inspected.page_files.len(),
            "{ext}"
        );
        for (id, file) in &inspected.page_files {
            let path = dir.join(file);
            let page = data::read(&path, Some("content")).unwrap();
            assert_eq!(page["schema_version"], "10", "{ext}");
            assert!(page.get("blocks").is_none(), "{ext}");
            // Only fonts other than the extraction's are stored.
            assert!(
                layout["sheets"][id]
                    .get("fonts")
                    .is_none_or(Value::is_array),
                "{ext}"
            );
            assert!(layout["sheets"][id].get("bindings").is_none(), "{ext}");
            let mut damaged = page.clone();
            damaged["elements"]
                .as_array_mut()
                .unwrap()
                .push(json!({"text":"unbound"}));
            data::write(&path, &damaged).unwrap();
            assert!(
                store.inspect(&dir, false).is_err(),
                "{ext}: unbound element accepted"
            );
            damaged.as_object_mut().unwrap().remove("elements");
            damaged["schema_version"] = json!("1");
            damaged["blocks"] = json!({"table-1":{"rows":{"r1":{"A":"text"}}}});
            data::write(&path, &damaged).unwrap();
            assert!(
                store.inspect(&dir, false).is_err(),
                "{ext}: obsolete body accepted"
            );
            data::write(&path, &page).unwrap();
        }
        let bytes = fs::read(&layout_path).unwrap();
        fs::remove_file(&layout_path).unwrap();
        assert!(
            store.inspect(&dir, false).is_err(),
            "{ext}: missing layout accepted"
        );
        fs::write(&layout_path, bytes).unwrap();
        store.inspect(&dir, false).unwrap();
    }
}

fn book(duplicate: bool, formula: bool) -> Vec<u8> {
    let text = |cell: &str, value: &str| {
        format!("<c r=\"{cell}\" t=\"inlineStr\"><is><t>{value}</t></is></c>")
    };
    let sheet = format!(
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
    );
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
        ("xl/worksheets/sheet1.xml", sheet.as_str()),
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

/// The values of the text and formula elements of `page`.
fn values(page: &Value) -> Vec<&Value> {
    let mut out = vec![];
    for e in page["elements"].as_array().unwrap() {
        if let Some(v) = e.get("text").or_else(|| e.get("formula")) {
            out.push(v);
        }
    }
    out
}
fn expanded(store: &Store, page: &Value) -> Value {
    let layout =
        arp4_cli::documents::read_layout(&store.document("book.xlsx").unwrap().join("layout.yml"))
            .unwrap();
    arp4_cli::document_body::join_json(
        &page["elements"],
        &layout["sheets"]["sheet-1"]["element_metadata"],
    )
    .unwrap()
}
fn replace_value(value: &mut Value, before: &str, after: &str) -> bool {
    if value.as_str() == Some(before) {
        *value = json!(after);
        return true;
    }
    match value {
        Value::Object(m) => m.values_mut().any(|v| replace_value(v, before, after)),
        Value::Array(a) => a.iter_mut().any(|v| replace_value(v, before, after)),
        _ => false,
    }
}
#[test]
fn element_body_has_logical_table_and_formula_without_physical_keys() {
    let (_temp, store) = project(false, true);
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    assert_eq!(page["schema_version"], "10");
    assert!(page.get("blocks").is_none());
    assert!(!serde_json::to_string(&page).unwrap().contains("cell_"));
    // The interpretation reads the first column as names heading their rows
    // and no column headings, so the columns name the keys.
    assert_eq!(
        page["elements"][0]["table"],
        json!({"rows":[{"A":"名前","B":"状態","C":"備考"},{"A":"alpha","B":"beta","C":"=A2&B2"}]})
    );
    let detailed = expanded(&store, &page);
    let table = &detailed[0];
    let cells = table["rows"][1]["cells"].as_array().unwrap();
    assert!(cells[2].get("value").is_none());
    assert_eq!(cells[2]["id"], "cell_r2_C");
    assert_eq!(table["columns"][2]["id"], "column_C");
    assert_eq!(table["rows"][1]["id"], "record_r2");
    let layout =
        arp4_cli::documents::read_layout(&store.document("book.xlsx").unwrap().join("layout.yml"))
            .unwrap();
    assert_eq!(
        arp4_cli::documents::element_binding(
            &layout["sheets"]["sheet-1"],
            cells[2]["id"].as_str().unwrap()
        )
        .unwrap(),
        // A formula's cell writes to its formula.
        ("formulas".into(), "c-1-C2".into(), "formula".into())
    );
}
#[test]
fn direct_element_edit_writes_exact_original_cell_and_rejects_topology_changes() {
    let (_temp, store) = project(false, false);
    let path = body(&store, false);
    let mut page = data::read(&path, None).unwrap();
    let original = page.clone();
    assert!(replace_value(&mut page, "beta", "changed"));
    data::write(&path, &page).unwrap();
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
    // Reimported proposal preserves typed values through the new body contract.
    adopt(&store);
    let fresh = data::read(&path, None).unwrap();
    for mutation in 0..3 {
        let mut invalid = fresh.clone();
        let rows = invalid["elements"][0]["table"]["rows"]
            .as_array_mut()
            .unwrap();
        match mutation {
            0 => {
                rows.pop();
            }
            1 => rows[0] = json!({"id":"other"}),
            _ => {
                rows[0].as_object_mut().unwrap().remove("C");
            }
        }
        data::write(&path, &invalid).unwrap();
        assert!(
            store
                .inspect(&store.document("book.xlsx").unwrap(), false)
                .is_err()
        );
    }
    for version in ["1", "2", "3"] {
        let mut unsupported = original.clone();
        unsupported["schema_version"] = json!(version);
        data::write(&path, &unsupported).unwrap();
        assert!(
            store
                .inspect(&store.document("book.xlsx").unwrap(), false)
                .is_err()
        );
    }
    // Relabelling an ID-bearing body does not make it an array body.
    let mut unsupported = fresh.clone();
    unsupported["elements"] = expanded(&store, &fresh);
    data::write(&path, &unsupported).unwrap();
    assert!(
        store
            .inspect(&store.document("book.xlsx").unwrap(), false)
            .is_err()
    );

    // Keys are stable edit slots. Manual same-shape exchanges change values,
    // never the source identities in layout.yml.
    let mut swapped = fresh;
    let node = &mut swapped["elements"][0]["table"]["rows"][1];
    let name = node["A"].take();
    node["A"] = node["B"].take();
    node["B"] = name;
    data::write(&path, &swapped).unwrap();
    store
        .inspect(&store.document("book.xlsx").unwrap(), false)
        .unwrap();
    assert_eq!(
        expanded(&store, &swapped)[0]["rows"][1]["cells"][0]["value"],
        "changed"
    );
}
#[test]
fn structure_save_rebuilds_body_and_reimport_keeps_text_classification() {
    let (_temp, store) = project(false, false);
    let (mut structure, _) = store
        .structure("book.xlsx", false)
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    for e in structure["elements"].as_array_mut().unwrap() {
        e["kind"] = json!("text");
        for c in e["cells"].as_array_mut().unwrap() {
            c["role"] = json!("unassigned");
            c["headers"] = json!([]);
        }
    }
    store
        .save_structure("book.xlsx", &structure, false)
        .unwrap();
    let before = data::read(&body(&store, false), None).unwrap();
    assert!(
        before["elements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e.get("text").is_some())
    );
    // Reextracted, the body reproduces the adopted one, so no proposal is left.
    let forced = store
        .import_with_force(&store.root.join("docs/book.xlsx"), true)
        .unwrap();
    assert_eq!(forced["state"], "unchanged", "{forced}");
    assert_eq!(data::read(&body(&store, false), None).unwrap(), before);
}
#[test]
fn reading_order_is_numeric_and_merged_rows_are_not_blank() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    // Rewrite only the synthetic fixture's sheet, keeping its package skeleton.
    let raw = book(false, false);
    let mut source = zip::ZipArchive::new(Cursor::new(raw)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut xml = format!("<worksheet xmlns=\"{NS}\"><sheetData>");
    for row in [11, 14, 19, 20, 21, 190] {
        xml.push_str(&format!(
            "<row r=\"{row}\"><c r=\"A{row}\" t=\"inlineStr\"><is><t>text {row}</t></is></c></row>"
        ));
    }
    xml.push_str(
        "</sheetData><mergeCells count=\"1\"><mergeCell ref=\"A11:C13\"/></mergeCells></worksheet>",
    );
    for i in 0..source.len() {
        let mut entry = source.by_index(i).unwrap();
        zip.start_file(entry.name().unwrap(), SimpleFileOptions::default())
            .unwrap();
        if entry.name().unwrap() == "xl/worksheets/sheet1.xml" {
            zip.write_all(xml.as_bytes()).unwrap();
        } else {
            std::io::copy(&mut entry, &mut zip).unwrap();
        }
    }
    fs::write(
        store.root.join("docs/book.xlsx"),
        zip.finish().unwrap().into_inner(),
    )
    .unwrap();
    store.import(&store.root.join("docs/book.xlsx")).unwrap();
    let page = data::read(&body(&store, true), None).unwrap();
    assert_eq!(
        values(&page)
            .into_iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![
            "text 11", "text 14", "text 19", "text 20", "text 21", "text 190"
        ]
    );
    // Rows 12 and 13 lie in the merge of row 11; rows 15-18 and 22-189 are
    // each one blank.
    let kinds: Vec<_> = page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_object().unwrap().keys().next().unwrap().as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "text", "text", "blank", "text", "text", "text", "blank", "text"
        ]
    );
}

#[test]
fn pending_row_insert_remains_inside_logical_table() {
    use arp4_cli::documents::{Axis, EditKind, Position, SheetEdit};
    let (_temp, store) = project(false, false);
    store
        .edit_sheet(
            "book.xlsx",
            false,
            &SheetEdit {
                axis: Axis::Rows,
                kind: EditKind::Insert {
                    position: Position::Before("2".into()),
                    count: Some(1),
                    style_from: None,
                    no_merges: false,
                    values: Some(json!([{"A":"new","B":"entry","C":"note"}])),
                },
                sheet: "Sheet1".into(),
                id: Some("add-row".into()),
                reason: "fixture".into(),
                base: None,
                dry_run: false,
                vba_unchanged: false,
            },
        )
        .unwrap();
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    let detailed = expanded(&store, &page);
    let elements = detailed.as_array().unwrap();
    assert_eq!(elements.len(), 1);
    assert_eq!(elements[0]["type"], "table");
    let original_cell = elements[0]["rows"][2]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["value"] == "beta")
        .unwrap();
    assert_eq!(original_cell["id"], "cell_r2_B");
    assert_eq!(elements[0]["rows"][1]["cells"][0]["value"], "new");
    // The interpretation does not reach the inserted row before it is applied.
    let read = store.elements("book.xlsx", false).unwrap();
    let table = &read["pages"]["sheet-1"]["element_metadata"][0];
    assert_eq!(table["rows"][1]["cells"][0]["role"], "unassigned");
    assert_ne!(table["rows"][2]["cells"][0]["role"], "unassigned");
    assert_eq!(elements[0]["rows"][2]["cells"][0]["value"], "alpha");
}

fn visual_book() -> Vec<u8> {
    let mut parts = std::collections::BTreeMap::new();
    let mut zip = zip::ZipArchive::new(Cursor::new(book(false, false))).unwrap();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
        parts.insert(file.name().unwrap().into_owned(), bytes);
    }
    let sheet=String::from_utf8(parts["xl/worksheets/sheet1.xml"].clone()).unwrap().replace("</sheetData>","<row r=\"20\"><c r=\"A20\" t=\"inlineStr\"><is><t>after visuals</t></is></c></row></sheetData>").replace("</worksheet>","<drawing xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:id=\"drawing\"/></worksheet>");
    parts.insert("xl/worksheets/sheet1.xml".into(), sheet.into_bytes());
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let pkg = "http://schemas.openxmlformats.org/package/2006/relationships";
    let marker = |key: &str, row: u32| {
        format!(
            "<xdr:{key}><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:{key}>"
        )
    };
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{rel}" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">
    <xdr:twoCellAnchor editAs="oneCell">{}{}<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="1" name="Picture"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="img"/></xdr:blipFill><xdr:spPr/></xdr:pic><xdr:clientData/></xdr:twoCellAnchor>
    <xdr:twoCellAnchor editAs="absolute">{}{}<xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="chart"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>
    <xdr:oneCellAnchor>{}<xdr:ext cx="100" cy="100"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="3" name="Label"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Shape label</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor>
    <xdr:absoluteAnchor><xdr:pos x="100" y="200"/><xdr:ext cx="100" cy="100"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="4" name="Unpositioned"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>"#,
        marker("from", 3),
        marker("to", 5),
        marker("from", 7),
        marker("to", 9),
        marker("from", 11)
    );
    for (name,xml) in [
        ("xl/worksheets/_rels/sheet1.xml.rels",format!(r#"<Relationships xmlns="{pkg}"><Relationship Id="drawing" Type="{rel}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#)),
        ("xl/drawings/drawing1.xml",drawing),
        ("xl/drawings/_rels/drawing1.xml.rels",format!(r#"<Relationships xmlns="{pkg}"><Relationship Id="img" Type="{rel}/image" Target="../media/label.png"/><Relationship Id="chart" Type="{rel}/chart" Target="../charts/chart1.xml"/></Relationships>"#)),
        ("xl/charts/chart1.xml",r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:barChart><c:ser><c:val><c:numRef><c:f>Sheet1!$A$1:$A$2</c:f></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#.into()),
    ] {parts.insert(name.to_owned(),xml.into_bytes());}
    parts.insert(
        "xl/media/label.png".into(),
        include_bytes!("support/excel_corpus/assets/label.png").to_vec(),
    );
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(&bytes).unwrap();
    }
    out.finish().unwrap().into_inner()
}
fn visual_project() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(store.root.join("docs/book.xlsx"), visual_book()).unwrap();
    store.import(&store.root.join("docs/book.xlsx")).unwrap();
    adopt(&store);
    (temp, store)
}
#[test]
fn a_picture_is_written_and_searched_as_the_structure_interpretation_reads_it() {
    let (_temp, store) = visual_project();
    let (structure, _) = store.structure("book.xlsx", false).unwrap();
    let mut structure = structure.to_value();
    let visual = structure["visuals"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["kind"] == "image")
        .unwrap();
    let source = visual["sources"][0].clone();
    visual["state"] = json!("read");
    visual["actor"] = json!("reader");
    visual["description"] = json!("受注から出荷までの流れ");
    visual["evidence"] = json!([source]);
    visual["ocr"] = json!({"status":"available","text":"受注登録\n出荷指示\n項目\t値\n納期\t翌営業日",
        "reason":"read from the picture",
        "llm_correction":{"actor":"reader","user_instruction":"read the picture"}});
    visual["graph"] = json!({
        "nodes":[{"id":"a","label":"受注登録","sources":[source]},
            {"id":"b","label":"出荷指示","sources":[source]}],
        "edges":[{"from":"a","to":"b","label":"翌営業日","sources":[source]}],
        "reading":{"method":"vision","actor":"reader","reason":"the arrow of the picture"}});
    store
        .save_structure("book.xlsx", &structure, false)
        .unwrap();
    // The page writes the picture as the interpretation saved reads it: the
    // text and the relations a reader gave in place of the import's.
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    let image = page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| e.get("image"))
        .unwrap();
    assert_eq!(image["state"], "read");
    assert_eq!(image["text"], "受注登録\n出荷指示");
    // The corrected text is parted into its table by its tabs and lines.
    assert_eq!(
        image["tables"],
        json!([[["項目", "値"], ["納期", "翌営業日"]]])
    );
    assert_eq!(image["description"], "受注から出荷までの流れ");
    assert_eq!(
        image["graph"],
        json!({"edges":[{"line":"受注登録 → 出荷指示","text":"翌営業日"}]})
    );
    for machine in ["lines", "contains"] {
        assert!(image.get(machine).is_none(), "{machine}");
    }
    let dir = store.document("book.xlsx").unwrap();
    store.inspect(&dir, false).unwrap();
    // The change is recorded with the document.
    let mappings = data::read(&dir.join("mappings.yml"), None).unwrap();
    assert_eq!(
        mappings["interpretation"]["visuals"][0]["visual"]["ocr"]["text"],
        "受注登録\n出荷指示\n項目\t値\n納期\t翌営業日"
    );
    // Reimported unchanged, the page is the same.
    let forced = store
        .import_with_force(&store.root.join("docs/book.xlsx"), true)
        .unwrap();
    assert_eq!(forced["state"], "unchanged", "{forced}");
    // A search finds the text and what the reader recorded.
    // The kinds of the passages found, sorted.
    let kinds = |text: &str| -> Vec<String> {
        let mut kinds: Vec<String> = store
            .search(text, Default::default())
            .unwrap()
            .items
            .iter()
            .map(|item| item["kind"].as_str().unwrap().to_owned())
            .collect();
        kinds.sort();
        kinds
    };
    assert_eq!(kinds("出荷指示"), ["ocr", "visual"]);
    assert_eq!(kinds("翌営業日"), ["ocr", "visual"]);
    assert_eq!(kinds("流れ"), ["visual"]);
}
#[test]
fn visuals_are_ordered_references_with_one_editable_shape_text() {
    let (_temp, store) = visual_project();
    let path = body(&store, false);
    let mut page = data::read(&path, Some("content")).unwrap();
    let detailed = expanded(&store, &page);
    let elements = detailed.as_array().unwrap();
    let refs: Vec<_> = elements.iter().filter(|e| e.get("ref").is_some()).collect();
    assert_eq!(
        refs.iter()
            .map(|e| e["type"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["image", "chart", "drawing", "drawing"]
    );
    assert!(refs.iter().all(|e| e.as_object().unwrap().len() == 3));
    assert_eq!(
        elements
            .iter()
            .filter(|e| e["text"] == "Shape label")
            .count(),
        1
    );
    let shape = elements
        .iter()
        .find(|e| e["text"] == "Shape label")
        .unwrap();
    assert_eq!(shape["visual"], refs[2]["ref"]);
    assert_eq!(refs[2]["ref"], "visual_xl/drawings/drawing1.xml#3");
    assert_eq!(elements.last().unwrap()["id"], refs[3]["id"]);
    let dir = store.document("book.xlsx").unwrap();
    let read = store.elements("book.xlsx", false).unwrap();
    let visuals = &read["pages"]["sheet-1"]["visuals"];
    let image = &visuals[refs[0]["ref"].as_str().unwrap()];
    assert!(dir.join(image["asset"].as_str().unwrap()).is_file());
    let chart = &visuals[refs[1]["ref"].as_str().unwrap()];
    assert_eq!(chart["chart_part"], "xl/charts/chart1.xml");
    let extraction = arp4_cli::extraction::read(&dir.join("extraction.json")).unwrap();
    assert_eq!(
        extraction
            .pointer(chart["source"].as_str().unwrap())
            .unwrap()["chart_part"],
        chart["chart_part"]
    );
    // The picture is written with what is read of it: its file, how the
    // structure interpretation has it, and its text or why none was read.
    let written = page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| e.get("image"))
        .unwrap();
    assert_eq!(written["asset"], image["asset"]);
    assert_eq!(written["state"], "not_examined");
    assert!(written.get("text").is_some() || written.get("unread").is_some());
    let original = fs::read(store.root.join("docs/book.xlsx")).unwrap();
    // What is read of a picture is not edited in the page.
    let mut reworded = page.clone();
    reworded["elements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| e.get("image").is_some())
        .unwrap()["image"]["description"] = json!("given by hand");
    data::write(&path, &reworded).unwrap();
    let error = store.inspect(&dir, false).err().unwrap().to_string();
    assert!(error.contains("spec structure edit"), "{error}");
    let mut invalid = page.clone();
    invalid["elements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| e.get("image").is_some())
        .unwrap()["image"] = json!("unknown");
    data::write(&path, &invalid).unwrap();
    assert!(store.inspect(&dir, false).is_err());
    assert_eq!(
        fs::read(store.root.join("docs/book.xlsx")).unwrap(),
        original
    );
    assert!(replace_value(&mut page, "Shape label", "Revised label"));
    data::write(&path, &page).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let after = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    let before = Workbook::from_bytes(original).unwrap();
    assert_eq!(
        after.parts["xl/media/label.png"],
        before.parts["xl/media/label.png"]
    );
    assert_eq!(
        after.parts["xl/charts/chart1.xml"],
        before.parts["xl/charts/chart1.xml"]
    );
    assert!(
        after.sheets[0]["drawings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["text"] == "Revised label")
    );
}
#[test]
fn pending_visual_positions_follow_excel_placement_and_match_reimport() {
    use arp4_cli::documents::{Axis, EditKind, Position, SheetEdit};
    let (_temp, store) = visual_project();
    store
        .edit_sheet(
            "book.xlsx",
            false,
            &SheetEdit {
                axis: Axis::Rows,
                kind: EditKind::Insert {
                    position: Position::Before("1".into()),
                    count: Some(1),
                    style_from: None,
                    no_merges: false,
                    values: None,
                },
                sheet: "Sheet1".into(),
                id: Some("shift".into()),
                reason: "fixture".into(),
                base: None,
                dry_run: false,
                vba_unchanged: false,
            },
        )
        .unwrap();
    let read = store.elements("book.xlsx", false).unwrap();
    let visuals = &read["pages"]["sheet-1"]["visuals"];
    let find = |suffix: &str| {
        visuals
            .as_object()
            .unwrap()
            .values()
            .find(|v| v["drawing_id"].as_str().unwrap().ends_with(suffix))
            .unwrap()
    };
    assert_eq!(find("#1")["anchor"]["from"]["row"], 4);
    assert_eq!(find("#1")["anchor"]["to"]["row"], 6);
    assert_eq!(find("#2")["anchor"]["from"]["row"], 7);
    assert_eq!(find("#3")["anchor"]["from"]["row"], 12);
    assert_eq!(find("#4")["order_basis"], "unpositioned");
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let fresh = store.elements("book.xlsx", true).unwrap();
    assert_eq!(fresh["pages"]["sheet-1"]["visuals"], *visuals);
}

#[test]
fn a_second_line_of_a_record_stays_with_it_in_the_tree() {
    // The folder xxx is drawn as one box over two rows; its second row holds
    // only the machine and a mark in 項目１. The folders under xxx stay
    // under it, after its second line.
    let sheet = crate::support::hard_cases::cases()
        .into_iter()
        .find(|c| c.id == "T38")
        .unwrap()
        .sheet;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let path = temp.path().join("docs/book.xlsx");
    fs::write(
        &path,
        crate::support::hard_cases::workbook(vec![("Sheet1".into(), sheet)]),
    )
    .unwrap();
    store.import(&path).unwrap();
    adopt(&store);
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    let node = |name: &str, extra: Value| {
        let mut n = json!({"マシン名":"X","フォルダ構成":name});
        for (k, v) in extra.as_object().unwrap() {
            n[k] = v.clone();
        }
        n
    };
    let plus = json!(["+"]);
    assert_eq!(
        page["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|e| e.get("table"))
            .unwrap()
            .clone(),
        json!({"columns":["マシン名","フォルダ構成","備考","項目１"],"rows":[
            node("/", json!({"項目１":"●","children":[
                node("xxx", json!({"項目１":"●","marks":plus,"children":[
                    {"マシン名":"X","項目１":"×"},
                    node("yyy1", json!({"備考":"yyy","項目１":"●","marks":plus,"children":[
                        node("zzz1", json!({"marks":plus})),
                        node("zzz2", json!({})),
                        node("zzz3", json!({"項目１":"●"}))]})),
                    node("yyy2", json!({"children":[
                        node("zzz4", json!({"marks":plus})),
                        node("zzz5", json!({"備考":"yyy","項目１":"●"})),
                        node("zzz6", json!({}))]}))]}))]}))]}),
        "{}",
        fs::read_to_string(body(&store, false)).unwrap()
    );
}

#[test]
fn folders_beside_each_other_in_one_group_stay_beside_each_other() {
    // A terminal merged down over the folders on it, C:\ D:\ and E:\ side
    // by side under it: the terminal is a node of its own holding the folders,
    // and D:\ is beside C:\, not in it.
    let sheet = crate::support::hard_cases::cases()
        .into_iter()
        .find(|c| c.id == "R13")
        .unwrap()
        .sheet;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let path = temp.path().join("docs/book.xlsx");
    fs::write(
        &path,
        crate::support::hard_cases::workbook(vec![("Sheet1".into(), sheet)]),
    )
    .unwrap();
    store.import(&path).unwrap();
    adopt(&store);
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    let folder = |name: &str, use_: &str| json!({"フォルダ構成":name,"用途":use_});
    let with = |mut node: Value, children: Value| {
        node["children"] = children;
        node
    };
    assert_eq!(
        page["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|e| e.get("table"))
            .unwrap()["rows"],
        json!([
            {"端末":"PC01","children":[
                with(folder("C:\\", "OS"), json!([folder("Tools", "ツール")])),
                with(folder("D:\\", "データ"), json!([folder("work", "作業")])),
                folder("E:\\", "バックアップ"),
            ]},
            {"端末":"PC02","children":[
                folder("C:\\", "OS"),
                with(folder("D:\\", "データ"), json!([folder("share", "共有")])),
            ]},
        ]),
        "{}",
        fs::read_to_string(body(&store, false)).unwrap()
    );
}

/// A project holding hard case `id` as `book.xlsx`, imported and adopted.
fn hard_case(id: &str) -> (tempfile::TempDir, Store) {
    let sheet = crate::support::hard_cases::cases()
        .into_iter()
        .find(|c| c.id == id)
        .unwrap()
        .sheet;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let path = temp.path().join("docs/book.xlsx");
    fs::write(
        &path,
        crate::support::hard_cases::workbook(vec![("Sheet1".into(), sheet)]),
    )
    .unwrap();
    store.import(&path).unwrap();
    adopt(&store);
    (temp, store)
}

/// The tree of the first table of `page`.
fn first_table_rows(page: &Value) -> Value {
    page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| e.get("table"))
        .unwrap()["rows"]
        .clone()
}

#[test]
fn a_category_merged_down_holds_its_records_and_writes_its_value_back() {
    // 区分 merged down over A4:A6 and A7:A8 beside numbered items.
    let (_temp, store) = hard_case("L21");
    let path = body(&store, false);
    let page = data::read(&path, Some("content")).unwrap();
    let item = |no: i64, name: &str, digits: i64, content: Value| json!({"No":no,"項目名":name,"桁":digits,"内容":content});
    assert_eq!(
        first_table_rows(&page),
        json!([
            {"区分":"ヘッダ","children":[
                item(1, "データ区分", 1, json!("1 固定")),
                item(2, "種別コード", 2, json!(11)),
                item(3, "委託者名", 40, json!("半角カナ")),
            ]},
            {"区分":"データ","children":[
                item(1, "データ区分", 1, json!("2 固定")),
                item(2, "振込金額", 10, json!("差引支給額")),
            ]},
        ]),
        "{}",
        fs::read_to_string(&path).unwrap()
    );
    // The category's value is the merged cell's.
    let mut edited = page.clone();
    assert!(replace_value(&mut edited, "ヘッダ", "ヘッダー"));
    data::write(&path, &edited).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let written = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    let value = |address: &str| {
        written.cells[0]
            .iter()
            .find(|c| *c.address == *address)
            .map(|c| c.value.clone())
    };
    assert_eq!(value("A4"), Some(json!("ヘッダー")));
    assert_eq!(value("C5"), Some(json!("種別コード")));
    // Moving a record to the other category is a change of the tree.
    adopt(&store);
    let fresh = data::read(&path, None).unwrap();
    let mut moved = fresh.clone();
    let rows = moved["elements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find_map(|e| e.get_mut("table"))
        .unwrap()["rows"]
        .as_array_mut()
        .unwrap();
    let last = rows[0]["children"].as_array_mut().unwrap().pop().unwrap();
    rows[1]["children"].as_array_mut().unwrap().insert(0, last);
    data::write(&path, &moved).unwrap();
    assert!(
        store
            .inspect(&store.document("book.xlsx").unwrap(), false)
            .is_err()
    );
    data::write(&path, &fresh).unwrap();
}

#[test]
fn values_merged_down_beside_the_names_are_categories_within_those_on_their_left() {
    // 大分類 and 中分類 nested, 担当部署 merged down over records of one 中分類
    // or over all of them, beside the names.
    let (_temp, store) = hard_case("L23");
    let path = body(&store, false);
    let page = data::read(&path, Some("content")).unwrap();
    let function = |name: &str, kind: &str| json!({"機能名":name,"種別":kind});
    assert_eq!(
        first_table_rows(&page),
        json!([
            {"大分類":"販売管理","children":[
                {"中分類":"受注","children":[
                    {"担当部署":"営業部","children":[
                        function("受注登録", "画面"),
                        function("受注照会", "画面"),
                    ]},
                    {"機能名":"受注取消","担当部署":"情報システム部","種別":"画面"},
                ]},
                {"中分類":"出荷","担当部署":"物流部","children":[
                    function("出荷指示", "バッチ"),
                    function("出荷実績", "帳票"),
                ]},
            ]},
            {"大分類":"会計","中分類":"仕訳","担当部署":"経理部","children":[
                function("仕訳入力", "画面"),
                function("月次締め", "バッチ"),
            ]},
        ]),
        "{}",
        fs::read_to_string(&path).unwrap()
    );
    // The category's value is the merged cell's.
    let mut edited = page.clone();
    assert!(replace_value(&mut edited, "営業部", "営業本部"));
    data::write(&path, &edited).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let written = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    let value = |address: &str| {
        written.cells[0]
            .iter()
            .find(|c| *c.address == *address)
            .map(|c| c.value.clone())
    };
    assert_eq!(value("D4"), Some(json!("営業本部")));
    assert_eq!(value("C5"), Some(json!("受注照会")));
}

#[test]
fn rows_inserted_or_deleted_in_a_category_follow_its_merge() {
    use arp4_cli::documents::{Axis, EditKind, Position, SheetEdit};
    let edit = |kind: EditKind, id: &str| SheetEdit {
        axis: Axis::Rows,
        kind,
        sheet: "Sheet1".into(),
        id: Some(id.into()),
        reason: "fixture".into(),
        base: None,
        dry_run: false,
        vba_unchanged: false,
    };
    let insert = |before: &str| EditKind::Insert {
        position: Position::Before(before.into()),
        count: Some(1),
        style_from: None,
        no_merges: false,
        values: Some(json!([{"C":"追加"}])),
    };
    // Deleting the row holding ヘッダ would drop it from the rows under it.
    let (_temp, store) = hard_case("L21");
    let error = store
        .edit_sheet(
            "book.xlsx",
            false,
            &edit(
                EditKind::Delete {
                    from: "4".into(),
                    count: 1,
                },
                "drop",
            ),
        )
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("category_row_deleted"),
        "{error:#}"
    );
    // All of its rows may go, and the category with them.
    store
        .edit_sheet(
            "book.xlsx",
            false,
            &edit(
                EditKind::Delete {
                    from: "4".into(),
                    count: 3,
                },
                "drop-all",
            ),
        )
        .unwrap();
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    let rows = first_table_rows(&page);
    assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");
    assert_eq!(rows[0]["区分"], "データ");

    // A row inserted inside the merge of ヘッダ is in it; one inserted under
    // the merge, before データ, is in neither.
    let (_temp, store) = hard_case("L21");
    store
        .edit_sheet("book.xlsx", false, &edit(insert("6"), "inside"))
        .unwrap();
    store
        .edit_sheet("book.xlsx", false, &edit(insert("r7"), "between"))
        .unwrap();
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    let rows = first_table_rows(&page);
    let names = |node: &Value| -> Vec<Value> {
        node["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["項目名"].clone())
            .collect()
    };
    assert_eq!(
        names(&rows[0]),
        [
            json!("データ区分"),
            json!("種別コード"),
            json!("追加"),
            json!("委託者名")
        ],
        "{rows}"
    );
    assert_eq!(rows[1], json!({"項目名":"追加"}), "{rows}");
    assert_eq!(rows[2]["区分"], "データ", "{rows}");
}

#[test]
fn values_under_headings_stacked_in_one_column_keep_their_own_keys() {
    // 論理名 over 物理名 in column C, each record on two lines: the physical
    // name on the second line is keyed by 物理名, not by the column's 論理名.
    let sheet = crate::support::hard_cases::cases()
        .into_iter()
        .find(|c| c.id == "R01")
        .unwrap()
        .sheet;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let path = temp.path().join("docs/book.xlsx");
    fs::write(
        &path,
        crate::support::hard_cases::workbook(vec![("Sheet1".into(), sheet)]),
    )
    .unwrap();
    store.import(&path).unwrap();
    adopt(&store);
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    let rows = page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| e.get("table"))
        .unwrap()["rows"]
        .clone();
    let text = fs::read_to_string(body(&store, false)).unwrap();
    let values: Vec<(String, String)> = rows
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|node| {
            node.as_object()
                .unwrap()
                .iter()
                .filter(|(k, _)| k.ends_with("名"))
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned()))
                .collect::<Vec<_>>()
        })
        .collect();
    for (key, value) in [
        ("論理名", "受注番号"),
        ("物理名", "ORDER_NO"),
        ("論理名", "得意先コード"),
        ("物理名", "CUSTOMER_CD"),
    ] {
        assert!(
            values.contains(&(key.to_owned(), value.to_owned())),
            "{key}: {value} missing
{text}"
        );
    }
    // A value edited in place reaches its cell under its own key.
    let path = body(&store, false);
    fs::write(
        &path,
        text.replace("物理名: ORDER_NO", "物理名: ORDER_NUMBER"),
    )
    .unwrap();
    let decoded = expanded(&store, &data::read(&path, None).unwrap());
    let cell = decoded
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["type"] == "table")
        .flat_map(|t| t["rows"].as_array().unwrap())
        .flat_map(|r| r["cells"].as_array().unwrap())
        .find(|c| c["value"] == "ORDER_NUMBER")
        .unwrap();
    assert_eq!(cell["id"], "cell_r6_C");
}

#[test]
fn a_tree_of_names_reads_as_nested_records_keyed_by_its_headings() {
    // A machine on every row, folder names stepped across C..F under a
    // heading merged over C..K with a "+" before each first child, and
    // sparse notes in L.
    let sheet = crate::support::hard_cases::cases()
        .into_iter()
        .find(|c| c.id == "T32")
        .unwrap()
        .sheet;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let path = temp.path().join("docs/book.xlsx");
    fs::write(
        &path,
        crate::support::hard_cases::workbook(vec![("Sheet1".into(), sheet)]),
    )
    .unwrap();
    store.import(&path).unwrap();
    adopt(&store);
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    let node = |name: &str, extra: Value| {
        let mut n = json!({"マシン名":"X","フォルダ構成":name});
        for (k, v) in extra.as_object().unwrap() {
            n[k] = v.clone();
        }
        n
    };
    let plus = json!(["+"]);
    assert_eq!(
        page["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|e| e.get("table"))
            .unwrap()
            .clone(),
        json!({"columns":["マシン名","フォルダ構成","備考"],"rows":[
            node("/", json!({"children":[
                node("xxx", json!({"marks":plus,"children":[
                    node("yyy1", json!({"備考":"yyy","marks":plus,"children":[
                        node("zzz1", json!({"marks":plus})),
                        node("zzz2", json!({})),
                        node("zzz3", json!({}))]})),
                    node("yyy2", json!({"children":[
                        node("zzz4", json!({"marks":plus})),
                        node("zzz5", json!({"備考":"yyy"})),
                        node("zzz6", json!({}))]}))]}))]}))]}),
        "{}",
        fs::read_to_string(body(&store, false)).unwrap()
    );
    // The file lists each record's values in the order of the columns.
    let text = fs::read_to_string(body(&store, false)).unwrap();
    assert!(
        text.contains("- マシン名: X\n      フォルダ構成: /\n      children:\n"),
        "{text}"
    );
    // A value edited in the tree reaches its cell; a renamed key is refused.
    let path = body(&store, false);
    fs::write(
        &path,
        text.replace("フォルダ構成: zzz2", "フォルダ構成: zzz2b"),
    )
    .unwrap();
    let decoded = expanded(&store, &data::read(&path, None).unwrap());
    let table = decoded
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "table")
        .unwrap();
    let cell = table["rows"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["cells"].as_array().unwrap())
        .find(|c| c["value"] == "zzz2b")
        .unwrap();
    assert_eq!(cell["id"], "cell_r8_F");
    fs::write(&path, text.replace("フォルダ構成: zzz2", "フォルダ: zzz2")).unwrap();
    assert!(
        store
            .inspect(&store.document("book.xlsx").unwrap(), false)
            .is_err()
    );
}

/// The table elements of `page`.
fn tables(page: &Value) -> Vec<&Value> {
    page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e.get("table"))
        .collect()
}

#[test]
fn a_table_holds_its_title_and_notes_and_writes_them_back() {
    // 部門別予算 above the table, （単位：千円） beside it on the same row.
    let (_temp, store) = hard_case("A07");
    let path = body(&store, false);
    let page = data::read(&path, Some("content")).unwrap();
    let table = tables(&page)[0];
    assert_eq!(table["title"], "部門別予算", "{page}");
    assert_eq!(table["notes"], json!(["（単位：千円）"]), "{page}");
    assert!(
        !values(&page).contains(&&json!("部門別予算")),
        "a title is no text of its own: {page}"
    );
    let text = fs::read_to_string(&path).unwrap();
    let place = |key: &str| text.find(&format!("    {key}:")).unwrap();
    assert!(place("title") < place("notes") && place("notes") < place("columns"));
    let mut edited = page.clone();
    assert!(replace_value(&mut edited, "部門別予算", "部門別予算（改）"));
    assert!(replace_value(&mut edited, "（単位：千円）", "（単位：円）"));
    data::write(&path, &edited).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let written = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    let value = |address: &str| {
        written.cells[0]
            .iter()
            .find(|c| *c.address == *address)
            .map(|c| c.value.clone())
    };
    assert_eq!(value("A3"), Some(json!("部門別予算（改）")));
    assert_eq!(value("D3"), Some(json!("（単位：円）")));
    // Taking a note off the table is a change of its structure.
    adopt(&store);
    let fresh = data::read(&path, None).unwrap();
    let mut changed = fresh.clone();
    changed["elements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find_map(|e| e.get_mut("table"))
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("notes");
    data::write(&path, &changed).unwrap();
    let Err(error) = store.inspect(&store.document("book.xlsx").unwrap(), false) else {
        panic!("a note taken off the table is read");
    };
    assert!(format!("{error:#}").contains("title or notes"), "{error:#}");
    data::write(&path, &fresh).unwrap();
}

#[test]
fn a_title_over_several_tables_stays_a_text_of_its_own() {
    // 製品別の在庫・出荷・費用 merged over the two tables side by side; the
    // notes right of the left table are its own.
    let (_temp, store) = hard_case("A20");
    let page = data::read(&body(&store, false), Some("content")).unwrap();
    assert!(
        values(&page).contains(&&json!("製品別の在庫・出荷・費用")),
        "{page}"
    );
    let tables = tables(&page);
    assert_eq!(tables.len(), 3, "{page}");
    assert_eq!(tables[0]["notes"], json!(["※左表は税抜", "※数量は暫定"]));
    assert!(tables[0].get("title").is_none() && tables[1].get("notes").is_none());
}
