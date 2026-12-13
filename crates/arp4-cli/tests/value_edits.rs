use crate::support::document_fixture;
use arp4_cli::{data::hash, documents::Store};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
    process::Command,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn project() -> (tempfile::TempDir, Store) {
    named_project("order.xlsx")
}

fn named_project(name: &str) -> (tempfile::TempDir, Store) {
    let bytes = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures")
            .join(name),
    )
    .unwrap();
    project_bytes(name, &bytes)
}

fn project_bytes(name: &str, bytes: &[u8]) -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(temp.path().join("docs").join(name), bytes).unwrap();
    store.import(&temp.path().join("docs").join(name)).unwrap();
    let prompt = temp.path().join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store.record(name, "fixture", "fixture", &prompt).unwrap();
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

fn edits(store: &Store, id: &str, changes: Value) -> Value {
    let inspected = store.inspect(&store.document(id).unwrap(), false).unwrap();
    json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"], "actor":"fixture",
        "reason":"Frequent document edits through CLI", "edits":changes})
}

fn edit_cli(store: &Store, id: &str, edit: &Value, dry_run: bool, expected: bool) -> Value {
    fs::write(
        store.root.join("edits.json"),
        serde_json::to_vec(edit).unwrap(),
    )
    .unwrap();
    let mut args = vec!["values", id, "--input", "edits.json"];
    if dry_run {
        args.push("--dry-run");
    }
    cli(store, &args, expected)
}

fn snapshot(store: &Store, id: &str) -> BTreeMap<String, Vec<u8>> {
    arp4_cli::data::files(&store.document(id).unwrap())
        .unwrap()
        .into_iter()
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect()
}

fn apply_cli(store: &Store, id: &str) -> Vec<u8> {
    let original = fs::read(store.root.join("docs").join(id)).unwrap();
    cli(
        store,
        &[
            "apply",
            id,
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        false,
    );
    cli(store, &["review", id, "--reviewer", "fixture"], true);
    cli(
        store,
        &[
            "apply",
            id,
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        false,
    );
    let candidate = store.root.join(".arp/cache/export").join(id);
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
    let bytes = fs::read(&candidate).unwrap();
    assert_eq!(
        fs::read(store.root.join("docs").join(id)).unwrap(),
        original
    );
    let applied = cli(
        store,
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
    // The extraction apply made is formed by apply, and adopted with it.
    assert_eq!(applied["state"], "adopted", "{applied}");
    assert_eq!(fs::read(store.root.join("docs").join(id)).unwrap(), bytes);
    bytes
}

fn package(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut zip = ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut file = zip.by_index(i).unwrap();
            let mut body = vec![];
            file.read_to_end(&mut body).unwrap();
            (file.name().unwrap().into_owned(), body)
        })
        .collect()
}

#[test]
fn public_cli_edits_word_powerpoint_and_pdf_text_atomically_and_applies() {
    for (id, page, old, new) in [
        (
            "order.docx",
            "document",
            "Original product",
            "更新品 & <確認>\n二行目",
        ),
        (
            "order.pptx",
            "slide-1",
            "Original product",
            "更新品 & <確認>\n二行目",
        ),
        (
            "order.pdf",
            "page-1",
            "Original product        2             1200.5",
            "Updated product        7             1500.25",
        ),
    ] {
        let (_temp, store) = named_project(id);
        let original = fs::read(store.root.join("docs").join(id)).unwrap();
        let inspected = store.inspect(&store.document(id).unwrap(), false).unwrap();
        let sheet = inspected
            .extraction
            .sheets
            .iter()
            .find(|s| s["name"] == page)
            .unwrap();
        let address = json!(
            sheet
                .cells
                .iter()
                .find(|c| c.value() == old)
                .unwrap()
                .address()
        );
        let (other_page, other_before, other_after, other_part) = if id.ends_with("docx") {
            (
                "header-1",
                "Header original",
                "Reviewed header",
                "word/header1.xml",
            )
        } else if id.ends_with("pptx") {
            (
                "slide-2",
                "Second slide unchanged",
                "Reviewed appendix",
                "ppt/slides/slide2.xml",
            )
        } else {
            ("page-2", "Second page unchanged", "Reviewed appendix", "")
        };
        let edit = edits(
            &store,
            id,
            json!([
                {"sheet":page,"cell":"A1","before":"Synthetic order","after":"Reviewed order"},
                {"sheet":page,"cell":address,"before":old,"after":new},
                {"sheet":other_page,"cell":"A1","before":other_before,"after":other_after}
            ]),
        );
        let before = snapshot(&store, id);
        edit_cli(&store, id, &edit, true, true);
        assert_eq!(snapshot(&store, id), before);
        assert!(
            !store.arp.join("cache/export").exists(),
            "preview stage was not cleaned"
        );
        for invalid in [json!(["listed"]), json!("bad\u{0000}text")] {
            let mut rejected = edit.clone();
            rejected["edits"][1]["after"] = invalid;
            edit_cli(&store, id, &rejected, false, false);
            assert_eq!(
                snapshot(&store, id),
                before,
                "partial edit persisted for {id}"
            );
        }
        if id.ends_with("pdf") {
            for invalid in ["日本語", "line\nbreak"] {
                let mut rejected = edit.clone();
                rejected["edits"][1]["after"] = json!(invalid);
                edit_cli(&store, id, &rejected, false, false);
                assert_eq!(snapshot(&store, id), before);
            }
        }
        let written = edit_cli(&store, id, &edit, false, true);
        assert_eq!(written["edits"], 3);
        // The reply lists what each edit wrote, which is not read again.
        let listed = written["written"]["edits"].as_array().unwrap();
        assert!(!listed.is_empty(), "{written}");
        assert!(
            listed.iter().all(|item| item["target"].is_object()),
            "{written}"
        );
        // The review goes with the export writing the edits back.
        assert!(
            written["next_actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|action| action
                    == &json!(format!(
                        "arp4 documents export {id} --reviewer <your-own-name> --out"
                    ))),
            "{written}"
        );
        assert!(
            written["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("export as reviewer yourself")
                    && detail.contains("The original file is unchanged")),
            "{written}"
        );
        let saved = snapshot(&store, id);
        // The written request sent again is the last the document records:
        // it is reported unchanged and writes nothing.
        let again = edit_cli(&store, id, &edit, false, true);
        assert_eq!(again["state"], "unchanged", "{again}");
        assert_eq!(again["already_recorded"], true);
        assert_eq!(snapshot(&store, id), saved);
        let output = apply_cli(&store, id);
        if id.ends_with("pdf") {
            let text = lopdf::Document::load_mem(&output)
                .unwrap()
                .extract_text(&[1, 2])
                .unwrap();
            assert!(text.contains("Reviewed order"), "{text}");
            assert!(text.contains(new), "{text}");
            assert!(text.contains(other_after), "{text}");
        } else {
            let before = package(&original);
            let after = package(&output);
            assert_eq!(
                before.keys().collect::<Vec<_>>(),
                after.keys().collect::<Vec<_>>()
            );
            let changed = if id.ends_with("docx") {
                "word/document.xml"
            } else {
                "ppt/slides/slide1.xml"
            };
            for (part, bytes) in &before {
                if part != changed && part != other_part {
                    assert_eq!(bytes, &after[part], "{id}: {part}");
                }
            }
            let xml = std::str::from_utf8(&after[changed]).unwrap();
            let doc = roxmltree::Document::parse(xml).unwrap();
            let text: Vec<_> = doc
                .descendants()
                .filter(|n| n.has_tag_name("t"))
                .filter_map(|n| n.text())
                .collect();
            assert!(text.contains(&"Reviewed order"), "{text:?}");
            assert!(text.contains(&"更新品 & <確認>"), "{text:?}");
            assert!(text.contains(&"二行目"), "{text:?}");
            let xml = std::str::from_utf8(&after[other_part]).unwrap();
            let doc = roxmltree::Document::parse(xml).unwrap();
            assert!(
                doc.descendants()
                    .any(|n| n.has_tag_name("t") && n.text() == Some(other_after))
            );
        }
        let fresh = store.inspect(&store.document(id).unwrap(), false).unwrap();
        let sheet = fresh
            .extraction
            .sheets
            .iter()
            .find(|s| s["name"] == page)
            .unwrap();
        assert!(sheet.cells.iter().any(|c| c.value() == new));
        assert_eq!(fresh.meta["source"]["sha256"], hash(&output));
        assert!(
            fresh
                .extraction
                .sheets
                .iter()
                .find(|s| s["name"] == other_page)
                .unwrap()
                .cells
                .iter()
                .any(|c| c.value() == other_after)
        );
    }
}

#[test]
fn public_cli_replaces_existing_formulas_and_preserves_formula_like_strings() {
    let (_temp, store) = project();
    let edit = edits(
        &store,
        "order.xlsx",
        json!([
            {"sheet":"受注","cell":"E2","before":"=B2*C2","after":"=SUM(B2,C2)"},
            {"sheet":"受注","cell":"F2","before":"変更前","after":"=SUM(1,2)"}
        ]),
    );
    let before = snapshot(&store, "order.xlsx");
    for invalid in [
        json!("SUM(B2,C2)"),
        json!("=LET(x,1,x)"),
        json!(0),
        Value::Null,
    ] {
        let mut rejected = edit.clone();
        rejected["edits"][0]["after"] = invalid;
        edit_cli(&store, "order.xlsx", &rejected, false, false);
        assert_eq!(snapshot(&store, "order.xlsx"), before);
    }
    edit_cli(&store, "order.xlsx", &edit, true, true);
    assert_eq!(snapshot(&store, "order.xlsx"), before);
    edit_cli(&store, "order.xlsx", &edit, false, true);
    let output = apply_cli(&store, "order.xlsx");
    let parts = package(&output);
    let xml = std::str::from_utf8(&parts["xl/worksheets/sheet1.xml"]).unwrap();
    let doc = roxmltree::Document::parse(xml).unwrap();
    let cell = |address| {
        doc.descendants()
            .find(|n| n.has_tag_name("c") && n.attribute("r") == Some(address))
            .unwrap()
    };
    assert_eq!(
        cell("E2")
            .descendants()
            .find(|n| n.has_tag_name("f"))
            .unwrap()
            .text(),
        Some("SUM(B2,C2)")
    );
    assert!(!cell("F2").descendants().any(|n| n.has_tag_name("f")));
    assert_eq!(
        cell("F2")
            .descendants()
            .find(|n| n.has_tag_name("t"))
            .unwrap()
            .text(),
        Some("=SUM(1,2)")
    );
    assert_eq!(
        cell("E3")
            .descendants()
            .find(|n| n.has_tag_name("f"))
            .unwrap()
            .text(),
        Some("B3*C3")
    );
}

#[test]
fn public_cli_writes_an_empty_cell_and_confirms_its_export() {
    let (_temp, store) = project();
    let edit = edits(
        &store,
        "order.xlsx",
        json!([
            {"sheet":"受注","cell":"F5","before":null,"after":"新しい備考"},
            {"sheet":"受注","cell":"A4","before":null,"after":"追加の商品"},
            {"sheet":"受注","cell":"F3","before":"保持する備考","after":"変更した備考"}
        ]),
    );
    edit_cli(&store, "order.xlsx", &edit, false, true);
    let original = package(&fs::read(store.root.join("docs/order.xlsx")).unwrap());
    // Confirming the export requires its proof that nothing else changed.
    let output = apply_cli(&store, "order.xlsx");
    let parts = package(&output);
    for (part, bytes) in &original {
        if part != "xl/worksheets/sheet1.xml" && part != "xl/workbook.xml" {
            assert_eq!(&parts[part], bytes, "{part}");
        }
    }
    let xml = std::str::from_utf8(&parts["xl/worksheets/sheet1.xml"]).unwrap();
    let doc = roxmltree::Document::parse(xml).unwrap();
    for (address, text) in [
        ("F5", "新しい備考"),
        ("A4", "追加の商品"),
        ("F3", "変更した備考"),
    ] {
        let cell = doc
            .descendants()
            .find(|n| n.has_tag_name("c") && n.attribute("r") == Some(address))
            .unwrap();
        assert_eq!(
            cell.descendants()
                .find(|n| n.has_tag_name("t"))
                .unwrap()
                .text(),
            Some(text),
            "{address}"
        );
    }
}

#[test]
fn public_cli_renames_table_headers_and_totals_with_all_pending_edits() {
    let original = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.xlsx"),
    )
    .unwrap();
    let mut parts = package(&original);
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    parts.insert("xl/worksheets/sheet1.xml".into(), format!(r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>商品</t></is></c><c r="B1" t="inlineStr"><is><t>数量</t></is></c><c r="D1"><f>SUM(注文[数量])</f><v>5</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>原本の商品</t></is></c><c r="B2"><v>2</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>保持する商品</t></is></c><c r="B3"><v>3</v></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>合計</t></is></c><c r="B4"><f>SUBTOTAL(109,注文[数量])</f><v>5</v></c></row></sheetData><tableParts count="1"><tablePart r:id="t1"/></tableParts></worksheet>"#).into_bytes());
    parts.insert("xl/worksheets/_rels/sheet1.xml.rels".into(), format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="t1" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#).into_bytes());
    parts.insert("xl/tables/table1.xml".into(), format!(r#"<table xmlns="{MAIN}" id="1" name="注文" displayName="注文" ref="A1:B4" totalsRowCount="1"><autoFilter ref="A1:B3"/><tableColumns count="2"><tableColumn id="1" name="商品" totalsRowLabel="合計"/><tableColumn id="2" name="数量" totalsRowFunction="sum"/></tableColumns></table>"#).into_bytes());
    let types = String::from_utf8(parts["[Content_Types].xml"].clone()).unwrap().replace("</Types>", "<Override PartName=\"/xl/tables/table1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml\"/></Types>");
    parts.insert("[Content_Types].xml".into(), types.into_bytes());
    let mut zip = ZipWriter::new(std::io::Cursor::new(vec![]));
    for (name, body) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(&body).unwrap();
    }
    let (_temp, store) = project_bytes("order.xlsx", &zip.finish().unwrap().into_inner());
    let edit = edits(
        &store,
        "order.xlsx",
        json!([
            {"sheet":"受注","cell":"B1","before":"数量","after":"個数"},
            {"sheet":"受注","cell":"A4","before":"合計","after":"集計"}
        ]),
    );
    let before = snapshot(&store, "order.xlsx");
    for invalid in ["商品", " ", "two\nlines"] {
        let mut rejected = edit.clone();
        rejected["edits"][0]["after"] = json!(invalid);
        edit_cli(&store, "order.xlsx", &rejected, false, false);
        assert_eq!(snapshot(&store, "order.xlsx"), before);
    }
    edit_cli(&store, "order.xlsx", &edit, false, true);
    // The source still calls column B 数量. This rename is valid only when
    // the writer also sees the earlier pending B1 -> 個数 edit.
    let followup = edits(
        &store,
        "order.xlsx",
        json!([
            {"sheet":"受注","cell":"A1","before":"商品","after":"数量"}
        ]),
    );
    assert_eq!(
        edit_cli(&store, "order.xlsx", &followup, false, true)["edits"],
        1
    );
    let output = apply_cli(&store, "order.xlsx");
    let parts = package(&output);
    let table = std::str::from_utf8(&parts["xl/tables/table1.xml"]).unwrap();
    let doc = roxmltree::Document::parse(table).unwrap();
    let columns: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("tableColumn"))
        .map(|n| (n.attribute("name").unwrap(), n.attribute("totalsRowLabel")))
        .collect();
    assert_eq!(columns, [("数量", Some("集計")), ("個数", None)]);
    let sheet = std::str::from_utf8(&parts["xl/worksheets/sheet1.xml"]).unwrap();
    let doc = roxmltree::Document::parse(sheet).unwrap();
    let formulas: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("f"))
        .map(|n| n.text().unwrap())
        .collect();
    assert_eq!(formulas, ["SUM(注文[個数])", "SUBTOTAL(109,注文[個数])"]);
}

fn request(store: &Store) -> Value {
    let inspected = store
        .inspect(&store.document("order.xlsx").unwrap(), false)
        .unwrap();
    json!({"base":inspected.fingerprint,"source_sha256":inspected.meta["source"]["sha256"],"actor":"fixture","reason":"Value edit protocol test","edits":[{"sheet":"受注","cell":"A2","before":"原本の商品","after":"更新商品"}]})
}

#[test]
fn text_written_like_a_formula_is_told_and_made_one_from_what_it_holds() {
    let (_temp, store) = project();
    // Text starting with = given to an empty cell stays text, and is told so.
    let mut edit = request(&store);
    edit["edits"] = json!([{"sheet":"受注","cell":"E4","before":null,"after":"=B4*C4"}]);
    let written = store
        .edit_values("order.xlsx", false, &edit, false)
        .unwrap();
    assert_eq!(
        written["formula_texts"]["edits"],
        json!([{"edit":0,"target":{"sheet":"受注","cell":"E4"}}]),
        "{written}"
    );
    // formula: true makes it a formula, its before the text the cell holds.
    let mut edit = request(&store);
    edit["edits"] =
        json!([{"sheet":"受注","cell":"E4","before":"=B4*C4","after":"=B4*C4","formula":true}]);
    let formula = store
        .edit_values("order.xlsx", false, &edit, false)
        .unwrap();
    assert_eq!(formula["state"], "written", "{formula}");
    assert!(formula.get("formula_texts").is_none(), "{formula}");
    // Another before is refused.
    let mut edit = request(&store);
    edit["edits"] =
        json!([{"sheet":"受注","cell":"E4","before":"x","after":"=B4*C4+1","formula":true}]);
    let refused = store
        .edit_values("order.xlsx", false, &edit, true)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("before is not the current value"),
        "{refused}"
    );
}

#[test]
fn a_number_given_for_a_text_document_is_written_as_the_text_it_reads() {
    let (_temp, store) = named_project("order.docx");
    let edit = edits(
        &store,
        "order.docx",
        json!([{"sheet":"document","cell":"A1","before":"Synthetic order","after":42}]),
    );
    store
        .edit_values("order.docx", false, &edit, false)
        .unwrap();
    // The text written so is read back by the number, and by the text, too:
    // a before that is not the current value is refused.
    // A document of one page takes an edit naming no sheet on that page.
    let edit = edits(
        &store,
        "order.docx",
        json!([{"cell":"A1","before":42,"after":1.5}]),
    );
    store
        .edit_values("order.docx", false, &edit, false)
        .unwrap();
    for (before, written) in [(json!(42), false), (json!("1.5"), true)] {
        let edit = edits(
            &store,
            "order.docx",
            json!([{"sheet":"document","cell":"A1","before":before,"after":"done"}]),
        );
        assert_eq!(
            store.edit_values("order.docx", false, &edit, false).is_ok(),
            written,
            "{before}"
        );
    }
}

#[test]
fn an_element_named_alone_is_found_on_the_page_holding_it() {
    let (_temp, store) = named_project("order.pptx");
    let plan = |changes: Value| {
        let edit = edits(&store, "order.pptx", changes);
        store.edit_values("order.pptx", false, &edit, true)
    };
    // The element is found by its ID and the value before it holds.
    let planned =
        plan(json!([{"element":"cell_r1_A","before":"Synthetic order","after":"受注の概要"}]))
            .unwrap();
    assert_eq!(planned["state"], "planned", "{planned}");
    let planned =
        plan(json!([{"element":"cell_r1_A","before":"Second slide unchanged","after":"付録"}]))
            .unwrap();
    assert_eq!(planned["state"], "planned", "{planned}");
    // On several pages, a before none of them holds names none of them.
    let refused = plan(json!([{"element":"cell_r1_A","before":"absent","after":"x"}]))
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("element cell_r1_A is on pages slide-1, slide-2: add sheet"),
        "{refused}"
    );
    let refused = plan(json!([{"element":"cell_r99_A","before":"absent","after":"x"}]))
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("no page holds text at element cell_r99_A"),
        "{refused}"
    );
    // A cell named alone is on the one page whose cell there holds before,
    // and needs its sheet when no page, or several, do.
    let planned = plan(json!([{"cell":"A1","before":"Synthetic order","after":"x"}])).unwrap();
    assert_eq!(planned["state"], "planned", "{planned}");
    let refused = plan(json!([{"cell":"A1","before":"absent","after":"x"}]))
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("edit 0 names no sheet: add sheet")
            && refused.contains("as elements-read gives it: slide-1, slide-2)"),
        "{refused}"
    );
}

#[test]
fn elements_read_gives_the_value_each_element_holds_now() {
    let (_temp, store) = named_project("order.pptx");
    let value_of = |page: &str, id: &str| {
        let elements = store.elements("order.pptx", false).unwrap();
        let page = elements["pages"]
            .as_object()
            .unwrap()
            .values()
            .find(|sheet| sheet["name"] == page)
            .unwrap()
            .clone();
        let metadata = page["element_metadata"].as_array().unwrap().clone();
        metadata
            .iter()
            .flat_map(|element| {
                let mut found = vec![element.clone()];
                for row in element["rows"].as_array().into_iter().flatten() {
                    found.extend(row["cells"].as_array().unwrap().iter().cloned());
                }
                found
            })
            .find(|item| item["id"] == id)
            .map(|item| item["value"].clone())
            .unwrap()
    };
    assert_eq!(value_of("slide-1", "cell_r1_A"), "Synthetic order");
    assert_eq!(value_of("slide-2", "cell_r1_A"), "Second slide unchanged");
    assert_eq!(value_of("slide-1", "cell_r3_A"), "Original product");
    // An edit is read as it leaves the element.
    let edit = edits(
        &store,
        "order.pptx",
        json!([{"element":"cell_r1_A","before":"Synthetic order","after":"受注の概要"}]),
    );
    store
        .edit_values("order.pptx", false, &edit, false)
        .unwrap();
    assert_eq!(value_of("slide-1", "cell_r1_A"), "受注の概要");
    assert_eq!(value_of("slide-2", "cell_r1_A"), "Second slide unchanged");
}

#[test]
fn an_address_named_alone_is_on_the_one_sheet_holding_before_there() {
    let (_temp, store) = project();
    let mut edit = request(&store);
    edit["edits"] = json!([{"cell":"C2","before":1200.5,"after":1500}]);
    let planned = store.edit_values("order.xlsx", false, &edit, true).unwrap();
    assert_eq!(planned["state"], "planned", "{planned}");
    // An empty cell is on every sheet: its sheet is given.
    let mut edit = request(&store);
    edit["edits"] = json!([{"cell":"H9","before":null,"after":"x"}]);
    let refused = store
        .edit_values("order.xlsx", false, &edit, true)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("edit 0 names no sheet"), "{refused}");
    // A request with no source_sha256 is told to copy the one a reading gives.
    let mut edit = request(&store);
    edit.as_object_mut().unwrap().remove("source_sha256");
    let refused = store
        .edit_values("order.xlsx", false, &edit, true)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("the request gives no source_sha256: copy value_edit from the reply of documents extraction-read order.xlsx"),
        "{refused}"
    );
    // The value_edit of a reading given under its own name is told to come out.
    let wrapped = json!({"value_edit": request(&store)});
    let refused = store
        .edit_values("order.xlsx", false, &wrapped, true)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("write what value_edit holds")
            && refused.contains("without value_edit around it"),
        "{refused}"
    );
}

#[test]
fn a_before_written_as_another_type_of_the_current_value_reads_as_it() {
    let (_temp, store) = project();
    // The number 1200.5 read as the text "1200.5" is what was read.
    let mut edit = request(&store);
    edit["edits"] = json!([{"sheet":"受注","cell":"C2","before":"1200.5","after":1500}]);
    let result = store.edit_values("order.xlsx", false, &edit, true).unwrap();
    assert_eq!(result["edits"], 1, "{result}");
    // after is still held to the type of the value.
    edit["edits"] = json!([{"sheet":"受注","cell":"C2","before":"1200.5","after":"1500"}]);
    let refused = store
        .edit_values("order.xlsx", false, &edit, true)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("after must be a number"), "{refused}");
    // Another value is not.
    edit["edits"] = json!([{"sheet":"受注","cell":"C2","before":"1200","after":1500}]);
    let refused = store
        .edit_values("order.xlsx", false, &edit, true)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("before is not the current value"),
        "{refused}"
    );
}

#[test]
fn an_empty_text_before_names_an_empty_cell() {
    let (_temp, store) = project();
    let mut edit = request(&store);
    edit["edits"] = json!([{"sheet":"受注","cell":"F5","before":"","after":"新しい備考"}]);
    let result = store.edit_values("order.xlsx", false, &edit, true).unwrap();
    assert_eq!(result["edits"], 1, "{result}");
    // A cell holding text is not empty.
    edit["edits"] = json!([{"sheet":"受注","cell":"F3","before":"","after":"x"}]);
    let refused = store
        .edit_values("order.xlsx", false, &edit, true)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("before is not the current value"),
        "{refused}"
    );
}

#[test]
fn typed_values_check_base_type_old_value_and_leave_original_untouched() {
    let (temp, store) = project();
    let original = fs::read(temp.path().join("docs/order.xlsx")).unwrap();
    let page = store
        .document("order.xlsx")
        .unwrap()
        .join("content/受注.yml");
    let before = fs::read(&page).unwrap();
    let edit = request(&store);
    store.edit_values("order.xlsx", false, &edit, true).unwrap();
    assert_eq!(fs::read(&page).unwrap(), before);
    for invalid in [
        json!({"before":"違う値"}),
        json!({"after":42}),
        json!({"cell":"A1"}),
        json!({"cell":"E2"}),
    ] {
        let mut edit = edit.clone();
        for (key, value) in invalid.as_object().unwrap() {
            edit["edits"][0][key] = value.clone();
        }
        assert!(
            store
                .edit_values("order.xlsx", false, &edit, false)
                .is_err()
        );
        assert_eq!(fs::read(&page).unwrap(), before);
    }
    store
        .edit_values("order.xlsx", false, &edit, false)
        .unwrap();
    assert_eq!(
        document_fixture::read(&page, None).unwrap()["blocks"]["table-1"]["rows"]["r2"]["A"],
        "更新商品"
    );
    // The same request again is the last one recorded and writes nothing;
    // another request on the earlier base is refused.
    let written = fs::read(&page).unwrap();
    let again = store
        .edit_values("order.xlsx", false, &edit, false)
        .unwrap();
    assert_eq!(again["state"], "unchanged");
    assert_eq!(again["already_recorded"], true);
    assert_eq!(fs::read(&page).unwrap(), written);
    let mut other = edit.clone();
    other["reason"] = json!("another request planned on the earlier content");
    assert!(
        store
            .edit_values("order.xlsx", false, &other, false)
            .unwrap_err()
            .to_string()
            .contains("base_changed")
    );
    assert_eq!(fs::read(&page).unwrap(), written);
    assert_eq!(
        fs::read(temp.path().join("docs/order.xlsx")).unwrap(),
        original
    );
}

/// Writing an edit back takes two commands: export, which records the review
/// it is given and renders the file it writes, and apply, which records the
/// layout confirmed on it, writes it to the original and adopts what it
/// extracts again.
#[test]
fn export_with_a_reviewer_and_apply_write_an_edit_back_in_two_commands() {
    let (temp, store) = project();
    store
        .edit_values("order.xlsx", false, &request(&store), false)
        .unwrap();
    let candidate = ".arp/cache/export/order.xlsx";
    let refused = cli(
        &store,
        &["export", "order.xlsx", "--out", candidate, "--no-render"],
        false,
    );
    assert_eq!(refused["error"]["code"], "not_reviewed", "{refused}");
    assert_eq!(
        refused["error"]["next_actions"][0],
        "arp4 documents export order.xlsx --out .arp/cache/export/order.xlsx --no-render --reviewer <your-own-name>",
        "{refused}"
    );
    let apply = [
        "apply",
        "order.xlsx",
        "--reviewer",
        "agent",
        "--reason",
        "A2 reads 更新商品 on the image; the table is laid out as before",
        "--layout-reviewed",
    ];
    let refused = cli(&store, &apply, false);
    assert_eq!(
        refused["error"]["next_actions"][0],
        "arp4 documents export order.xlsx --reviewer <your-own-name> --out",
        "{refused}"
    );
    // A plan given a reviewer records the review too; apply wants a file.
    let planned = cli(
        &store,
        &["export", "order.xlsx", "--reviewer", "agent"],
        true,
    );
    assert_eq!(planned["state"], "planned", "{planned}");
    let refused = cli(&store, &apply, false);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("documents export order.xlsx --reviewer <your-own-name> --out`"),
        "{refused}"
    );
    let exported = cli(
        &store,
        &[
            "export",
            "order.xlsx",
            "--reviewer",
            "agent",
            "--out",
            candidate,
            "--no-render",
        ],
        true,
    );
    assert_eq!(exported["state"], "written", "{exported}");
    assert!(exported.get("render").is_none(), "{exported}");
    assert_eq!(
        exported["next_actions"][0],
        "arp4 documents apply order.xlsx --reason \"<what the images show>\" --layout-reviewed"
    );
    let bytes = fs::read(store.root.join(candidate)).unwrap();
    let applied = cli(&store, &apply, true);
    assert_eq!(applied["state"], "adopted", "{applied}");
    assert!(applied.get("proposal").is_none(), "{applied}");
    assert_eq!(
        fs::read(temp.path().join("docs/order.xlsx")).unwrap(),
        bytes
    );
    let checked = cli(&store, &["check", "order.xlsx"], true);
    // What apply extracted is adopted as extracted: it holds the original as
    // written, and no review waits on it.
    assert_eq!(
        checked["items"][0]["state"], "adopted_as_extracted",
        "{checked}"
    );
    assert!(checked["items"][0].get("blockers").is_none(), "{checked}");
    assert!(!temp.path().join(".arp/changes").exists());
}

#[test]
fn apply_writes_the_latest_export_as_it_was_written() {
    let (temp, store) = project();
    store
        .edit_values("order.xlsx", false, &request(&store), false)
        .unwrap();
    store.review("order.xlsx", "fixture").unwrap();
    let source = temp.path().join("docs/order.xlsx");
    let original = fs::read(&source).unwrap();
    let reason = "Synthetic fixture; not a visual review";
    let apply =
        |layout_reviewed| store.apply("order.xlsx", "fixture", reason, layout_reviewed, false);
    assert!(
        apply(true)
            .unwrap_err()
            .to_string()
            .contains("no export of order.xlsx")
    );
    let candidate = store.root.join(".arp/cache/export/reviewed.xlsx");
    let report = store.export("order.xlsx", Some(&candidate), false).unwrap();
    let digest = report["output_sha256"].as_str().unwrap();
    assert!(
        apply(false)
            .unwrap_err()
            .to_string()
            .contains("unconfirmed")
    );
    assert!(
        store
            .apply("order.xlsx", "fixture", " ", true, false)
            .is_err()
    );
    let reviewed = fs::read(&candidate).unwrap();
    fs::write(&candidate, b"tampered").unwrap();
    assert!(
        apply(true)
            .unwrap_err()
            .to_string()
            .contains("changed after export")
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::write(&candidate, &reviewed).unwrap();
    // A report that no longer describes the document is no export of it.
    let report_path = candidate.with_extension("xlsx.report.json");
    let report_bytes = fs::read(&report_path).unwrap();
    fs::write(&report_path, b"{}").unwrap();
    assert!(apply(true).unwrap_err().to_string().contains("no export"));
    fs::write(&report_path, &report_bytes).unwrap();
    let applied = apply(true).unwrap();
    assert_eq!(applied["state"], "ready_to_adopt", "{applied}");
    assert_eq!(fs::read(&source).unwrap(), reviewed);
    assert_eq!(hash(&fs::read(&source).unwrap()), digest);
    let confirmation: serde_json::Value = serde_json::from_slice(
        &fs::read(
            store
                .root
                .join(".arp/cache/confirmations/order.xlsx/layout.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(confirmation["candidate"], ".arp/cache/export/reviewed.xlsx");
    assert_eq!(confirmation["reason"], reason);
    // Once the extraction apply made is adopted, the export of the document
    // before it is not one of it.
    store.adopt("order.xlsx").unwrap();
    store.review("order.xlsx", "fixture").unwrap();
    assert!(apply(true).unwrap_err().to_string().contains("no export"));
}

/// An inspection reading the content reads files an earlier one found valid
/// as it read them then, without validating them again; a file changed since
/// is validated again.
#[test]
fn a_full_inspection_reads_files_found_valid_as_it_read_them() {
    let (temp, store) = project();
    let edit = edits(
        &store,
        "order.xlsx",
        json!([{"sheet":"受注","cell":"F3","before":"保持する備考","after":"変更した備考"}]),
    );
    store
        .edit_values("order.xlsx", false, &edit, false)
        .unwrap();
    let dir = store.document("order.xlsx").unwrap();
    let known = temp.path().join(".arp/cache/inspection");
    fs::remove_dir_all(&known).unwrap();
    let validated = store.inspect(&dir, false).unwrap();
    assert_eq!(fs::read_dir(&known).unwrap().count(), 1);
    let read = store.inspect(&dir, false).unwrap();
    assert_eq!(fs::read_dir(&known).unwrap().count(), 1);
    assert!(validated.content_edited && read.content_edited);
    assert_eq!(read.fingerprint, validated.fingerprint);
    assert_eq!(read.pending, validated.pending);
    assert_eq!(read.mappings, validated.mappings);
    assert_eq!(read.entries_json(), validated.entries_json());
    assert_eq!(read.page_files, validated.page_files);
    assert_eq!(read.structure_sha256, validated.structure_sha256);
    let values = |inspected: &arp4_cli::documents::Inspection| {
        (0..inspected.entries_json().len())
            .map(|index| {
                inspected
                    .content
                    .get(index)
                    .map(|field| field.value.clone())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(values(&read), values(&validated));
    // A slide operation recorded by hand on a workbook is refused, though
    // the files before it were found valid: the files changed.
    let mappings = dir.join("mappings.yml");
    let mut recorded: Value =
        arp4_cli::data::parse(&fs::read_to_string(&mappings).unwrap(), false).unwrap();
    recorded["operations"] = json!([{"id":"hide-1","kind":"set_slide_visibility",
        "slide":"slide-1","hidden":true,"reason":"by hand"}]);
    fs::write(&mappings, serde_saphyr::to_string(&recorded).unwrap()).unwrap();
    let Err(error) = store.inspect(&dir, false) else {
        panic!("a hand-recorded slide operation was accepted")
    };
    assert!(
        format!("{error:#}").contains("slide-1 is not a slide here"),
        "{error:#}"
    );
}
