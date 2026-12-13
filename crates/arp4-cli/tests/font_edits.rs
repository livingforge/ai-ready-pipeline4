//! Fonts of Excel cells and shape text: extracted as shown, edited through
//! `documents values`, and written back with only the edited fonts changing.
use crate::support::document_fixture;
use arp4_cli::{data::hash, documents::Store, excel::Workbook};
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
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";

/// A workbook with theme fonts and colours, a cell font, shared rich text used
/// by two cells, a formula and a shape with text.
fn book() -> Vec<u8> {
    let parts = [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#.to_owned(),
        ),
        (
            "xl/workbook.xml",
            format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="日本語" sheetId="1" r:id="r1"/></sheets></workbook>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="r1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="r2" Type="{REL}/styles" Target="styles.xml"/><Relationship Id="r3" Type="{REL}/theme" Target="theme/theme1.xml"/><Relationship Id="r4" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#),
        ),
        (
            "xl/theme/theme1.xml",
            format!(r#"<a:theme xmlns:a="{DRAWING}" name="t"><a:themeElements><a:clrScheme name="c"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme><a:fontScheme name="f"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:font script="Jpan" typeface="游ゴシック Light"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:font script="Jpan" typeface="游ゴシック"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#),
        ),
        (
            "xl/styles.xml",
            format!(r#"<styleSheet xmlns="{MAIN}"><fonts count="3"><font><sz val="11"/><color theme="1"/><name val="Calibri"/><family val="2"/><scheme val="minor"/></font><font><b/><sz val="14"/><color rgb="FFFF0000"/><name val="游ゴシック"/><family val="3"/><charset val="128"/></font><font><b val="1"/><color rgb="00FFFFFF"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="3"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"><alignment horizontal="center"/></xf><xf numFmtId="0" fontId="2" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs></styleSheet>"#),
        ),
        (
            "xl/sharedStrings.xml",
            format!(r#"<sst xmlns="{MAIN}" count="3" uniqueCount="2"><si><t>見出し</t></si><si><r><rPr><b/><sz val="11"/><color rgb="FFFF0000"/><rFont val="Calibri"/></rPr><t>赤</t></r><r><rPr><sz val="11"/><color theme="4" tint="-0.249977111117893"/><rFont val="Calibri"/></rPr><t>青</t></r></si></sst>"#),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1" s="1" t="s"><v>0</v></c><c r="B1"><v>10</v></c><c r="C1" t="s"><v>1</v></c><c r="D1"><f>B1*2</f><v>20</v></c><c r="E1" t="s"><v>1</v></c><c r="F1" s="2"><v>5</v></c></row></sheetData><drawing r:id="d1"/></worksheet>"#),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="d1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#),
        ),
        (
            "xl/drawings/drawing1.xml",
            format!(r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DRAWING}"><xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Box"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"/></xdr:spPr><xdr:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></xdr:style><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="ja-JP" b="1"/><a:t>受注</a:t></a:r><a:r><a:t>処理</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#),
        ),
    ];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn parts(path: &Path) -> BTreeMap<String, String> {
    let mut zip = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut entry = zip.by_index(i).unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            (entry.name().unwrap().into_owned(), text)
        })
        .collect()
}

fn cell_fonts(book: &Workbook) -> BTreeMap<String, Value> {
    book.sheet_values()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["address"].as_str().unwrap().to_owned(), c["font"].clone()))
        .collect()
}

#[test]
fn excel_fonts_are_extracted_through_formats_rich_text_shapes_and_theme() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("book.xlsx");
    fs::write(&path, book()).unwrap();
    let book = Workbook::open(&path).unwrap();
    let fonts = cell_fonts(&book);
    assert_eq!(
        fonts["A1"],
        json!({"latin":"游ゴシック","east_asian":"游ゴシック","size":14,"color":"FF0000"})
    );
    // A theme font shows the theme's Latin typeface and its Japanese one.
    assert_eq!(
        fonts["B1"],
        json!({"latin":"Calibri","east_asian":"游ゴシック","size":11,"color":"000000","color_theme":"dk1"})
    );
    // A font saved without a name or size shows those of the cell style's font.
    assert_eq!(
        fonts["F1"],
        json!({"latin":"Calibri","east_asian":"游ゴシック","size":11,"color":"FFFFFF"})
    );
    // The runs of the rich text disagree only on their colour, which each
    // shows on its characters in runs.
    assert_eq!(
        fonts["C1"],
        json!({"latin":"Calibri","east_asian":"Calibri","size":11,"color":"mixed",
            "runs":[{"start":0,"end":1,"color":"FF0000"},
                {"start":1,"end":2,"color":"2F5597","color_theme":"accent1"}]})
    );
    assert_eq!(fonts["D1"], fonts["B1"]);
    let shape = &book.sheet_values()[0]["drawings"][0];
    // Shape text without its own size or colour takes the theme font and the
    // colour of the style's font reference, at Excel's 11 points.
    assert_eq!(
        shape["font"],
        json!({"latin":"Calibri","east_asian":"游ゴシック","size":11,"color":"FFFFFF","color_theme":"lt1"})
    );
}

#[test]
fn excel_font_edits_change_only_the_edited_cells_runs_and_shapes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("book.xlsx");
    fs::write(&path, book()).unwrap();
    let book = Workbook::open(&path).unwrap();
    let before = cell_fonts(&book);
    let output = temp.path().join("edited.xlsx");
    let report = book
        .patch_with_fonts(
            &output,
            &[],
            &[json!({"sheet":"日本語","cell":"B1","after":12})],
            &[],
            &[
                json!({"sheet":"日本語","cell":"A1","after":{"size":9,"color":"0000FF"}}),
                json!({"sheet":"日本語","cell":"C1","after":{"latin":"Arial","east_asian":"Arial","size":12.5}}),
                json!({"sheet":"日本語","cell":"D1","after":{"color":"auto"}}),
                json!({"sheet":"日本語","shape":"xl/drawings/drawing1.xml#2","after":{"size":16,"color":"00B050","latin":"Meiryo"}}),
            ],
            &BTreeMap::new(),
        )
        .unwrap();
    assert_eq!(report["font_changes_verified"], true);
    let written = Workbook::open(&output).unwrap();
    let fonts = cell_fonts(&written);
    assert_eq!(
        fonts["A1"],
        json!({"latin":"游ゴシック","east_asian":"游ゴシック","size":9,"color":"0000FF"})
    );
    // The edit left the colours of the runs as they were.
    assert_eq!(
        fonts["C1"],
        json!({"latin":"Arial","east_asian":"Arial","size":12.5,"color":"mixed",
            "runs":[{"start":0,"end":1,"color":"FF0000"},
                {"start":1,"end":2,"color":"2F5597","color_theme":"accent1"}]})
    );
    assert_eq!(fonts["D1"]["color"], "auto");
    // E1 shares C1's rich text, and B1's value changed but not its font.
    assert_eq!(fonts["E1"], before["E1"]);
    assert_eq!(fonts["B1"], before["B1"]);
    assert_eq!(written.sheet_values()[0]["cells"][1]["value"], 12);
    assert_eq!(
        written.sheet_values()[0]["drawings"][0]["font"],
        json!({"latin":"Meiryo","east_asian":"游ゴシック","size":16,"color":"00B050"})
    );
    let parts = parts(&output);
    let styles = &parts["xl/styles.xml"];
    // The edited fonts are added after the original ones, which stay as they were.
    assert!(styles.contains(r#"<fonts count="6"><font><sz val="11"/><color theme="1"/><name val="Calibri"/><family val="2"/><scheme val="minor"/></font><font><b/><sz val="14"/><color rgb="FFFF0000"/><name val="游ゴシック"/><family val="3"/><charset val="128"/></font>"#), "{styles}");
    assert!(styles.contains(r#"<xf numFmtId="0" fontId="3" fillId="0" borderId="0" xfId="0" applyFont="1"><alignment horizontal="center"/></xf>"#), "{styles}");
    let sheet = &parts["xl/worksheets/sheet1.xml"];
    assert!(
        sheet.contains(r#"<c r="A1" s="3" t="s"><v>0</v></c>"#),
        "{sheet}"
    );
    // C1's rich text became its own; E1 still uses the shared one.
    assert!(sheet.contains(r#"<c r="E1" t="s"><v>1</v></c>"#), "{sheet}");
    assert!(sheet.contains(r#"<rFont val="Arial"/>"#), "{sheet}");
    assert_eq!(
        parts["xl/sharedStrings.xml"],
        self::parts(&path)["xl/sharedStrings.xml"]
    );
    let drawing = &parts["xl/drawings/drawing1.xml"];
    assert!(
        drawing.contains(r#"<a:r><a:rPr lang="ja-JP" b="1" sz="1600"><a:solidFill><a:srgbClr val="00B050"/></a:solidFill><a:latin typeface="Meiryo"/></a:rPr><a:t>受注</a:t></a:r><a:r><a:rPr sz="1600"><a:solidFill><a:srgbClr val="00B050"/></a:solidFill><a:latin typeface="Meiryo"/></a:rPr><a:t>処理</a:t></a:r>"#),
        "{drawing}"
    );
}

#[test]
fn excel_font_edits_reject_split_names_and_sizes_excel_cannot_show() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("book.xlsx");
    fs::write(&path, book()).unwrap();
    let book = Workbook::open(&path).unwrap();
    for (after, message) in [
        (json!({"latin":"Arial"}), "one font name"),
        (
            json!({"latin":"Arial","east_asian":"Meiryo"}),
            "one font name",
        ),
        (json!({"size":410}), "1 to 409 points"),
        (json!({"color":"red"}), "RRGGBB"),
    ] {
        let error = book
            .patch_with_fonts(
                &temp
                    .path()
                    .join(format!("{}.xlsx", hash(after.to_string().as_bytes()))),
                &[],
                &[],
                &[],
                &[json!({"sheet":"日本語","cell":"A1","after":after})],
                &BTreeMap::new(),
            )
            .unwrap_err();
        assert!(format!("{error:#}").contains(message), "{after}: {error:#}");
    }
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

fn request(store: &Store, edits: Value) -> Value {
    let inspected = store
        .inspect(&store.document("book.xlsx").unwrap(), false)
        .unwrap();
    let request = json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"], "actor":"fixture",
        "reason":"Font edit test", "edits":edits});
    fs::write(
        store.root.join("edits.json"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    request
}

fn layout_fonts(store: &Store) -> Vec<Value> {
    let layout = document_fixture::read(
        &store.root.join(".arp/documents/book.xlsx/layout.yml"),
        Some("document-layout"),
    )
    .unwrap();
    // Stored as indices into the sheet's fonts; elements-read resolves them.
    let sheet = &layout["sheets"]["sheet-1"];
    for element in sheet["element_metadata"].as_array().unwrap() {
        assert!(element["font"].is_null() || element["font"].is_u64());
    }
    let read = store.elements("book.xlsx", false).unwrap();
    // Stored with the kind and text key a body is checked against; the
    // placement follows from the extraction.
    let visuals = read["pages"]["sheet-1"]["visuals"].as_object().unwrap();
    assert_eq!(sheet["visuals"].as_object().unwrap().len(), visuals.len());
    for (id, visual) in visuals {
        assert_eq!(
            sheet["visuals"][id],
            json!({"kind":visual["kind"],"text_key":visual["text_key"]})
        );
    }
    let mut fonts = vec![];
    for element in read["pages"]["sheet-1"]["element_metadata"]
        .as_array()
        .unwrap()
    {
        if !element["font"].is_null() {
            fonts.push(json!({"id":element["id"],"font":element["font"]}));
        }
        for row in element["rows"].as_array().into_iter().flatten() {
            for cell in row["cells"].as_array().unwrap() {
                fonts.push(json!({"id":cell["id"],"font":cell["font"]}));
            }
        }
    }
    fonts
}

#[test]
fn extraction_read_writes_cells_with_their_fonts_and_styles_written_out() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let source = temp.path().join("docs/book.xlsx");
    fs::write(&source, book()).unwrap();
    store.import(&source).unwrap();
    let stored_path = temp.path().join(".arp/changes/book.xlsx/extraction.json");
    // Stored: cells refer to the sheet's fonts and styles and keep no cache.
    let stored = arp4_cli::data::read(&stored_path, Some("extraction")).unwrap();
    let cells = stored["sheets"][0]["cells"].as_array().unwrap();
    assert!(cells.iter().all(|c| c.get("cached").is_none()));
    assert!(cells.iter().any(|c| c["font"].is_u64()));
    assert!(
        cells
            .iter()
            .all(|c| !c["font"].is_object() && !c["style"].is_object())
    );
    let out = temp.path().join(".arp/cache/extraction/book.json");
    let read = || {
        Command::new(env!("CARGO_BIN_EXE_arp4"))
            .args([
                "documents",
                "extraction-read",
                "book.xlsx",
                "--proposal",
                "--root",
            ])
            .arg(temp.path())
            .arg("--out")
            .arg(&out)
            .output()
            .unwrap()
    };
    let first = read();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stdout)
    );
    let view = arp4_cli::data::read(&out, Some("extraction-view")).unwrap();
    let stored = arp4_cli::extraction::read(&stored_path).unwrap();
    assert_eq!(view, arp4_cli::extraction::reading(&stored).unwrap());
    // Fonts are written out: the sheet's for the cells naming none, and a
    // cell's own where it differs. A cell keeps no cached result.
    let sheet = &view["sheets"][0];
    let cells = sheet["cells"].as_array().unwrap();
    let fonts: Vec<&Value> = cells
        .iter()
        .filter_map(|c| c.get("font"))
        .chain(sheet.get("cell_font"))
        .collect();
    assert!(fonts.iter().all(|f| f.is_object() || f.is_null()));
    assert!(fonts.iter().any(|f| f["size"] == 14));
    assert!(cells.iter().all(|c| c.get("cached").is_none()));
    // Reading it back and storing it again gives the stored bytes.
    let again = arp4_cli::extraction::from_reading(view).unwrap();
    assert_eq!(
        arp4_cli::extraction::stored(&again).unwrap(),
        fs::read(&stored_path).unwrap()
    );
    assert!(!read().status.success());
}

#[test]
fn elements_read_writes_the_fonts_the_layout_refers_to() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let source = temp.path().join("docs/book.xlsx");
    fs::write(&source, book()).unwrap();
    store.import(&source).unwrap();
    let out = temp.path().join(".arp/cache/elements/book.yml");
    let read = || {
        Command::new(env!("CARGO_BIN_EXE_arp4"))
            .args([
                "documents",
                "elements-read",
                "book.xlsx",
                "--proposal",
                "--root",
            ])
            .arg(temp.path())
            .arg("--out")
            .arg(&out)
            .output()
            .unwrap()
    };
    let first = read();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stdout)
    );
    let written = arp4_cli::data::read(&out, Some("document-elements")).unwrap();
    assert_eq!(written, store.elements("book.xlsx", true).unwrap());
    // The layout stores each font once; the read-out gives the font most
    // elements have once for the page, and every other element its own.
    let layout =
        arp4_cli::documents::read_layout(&temp.path().join(".arp/changes/book.xlsx/layout.yml"))
            .unwrap();
    let stored = layout["sheets"]["sheet-1"]["fonts"].as_array().unwrap();
    let page = &written["pages"]["sheet-1"];
    let default = &page["element_font"];
    assert!(stored.contains(default), "{page}");
    let mut fonts = vec![];
    for element in page["element_metadata"].as_array().unwrap() {
        if matches!(element["type"].as_str(), Some("text" | "formula")) {
            fonts.push(element.get("font").unwrap_or(default));
        }
        for row in element["rows"].as_array().into_iter().flatten() {
            let cells = row["cells"].as_array().unwrap();
            fonts.extend(cells.iter().map(|c| c.get("font").unwrap_or(default)));
        }
    }
    assert!(
        fonts
            .iter()
            .all(|&font| font.is_null() || stored.contains(font))
    );
    let written_once = fonts.iter().filter(|&&font| font == default).count();
    assert!(
        fonts
            .iter()
            .all(|&font| { fonts.iter().filter(|&&other| other == font).count() <= written_once }),
        "{fonts:?}"
    );
    // An element written with its own font has another than the page's.
    assert!(!page.to_string().contains(&format!("\"font\":{default}")));
    // An existing output is left as it is.
    assert!(!read().status.success());

    // A JSON file holds the same, each element outside a table and each
    // cell of a table on one line.
    let json = temp.path().join(".arp/cache/elements/book.json");
    let lines = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args([
            "documents",
            "elements-read",
            "book.xlsx",
            "--proposal",
            "--root",
        ])
        .arg(temp.path())
        .arg("--out")
        .arg(&json)
        .output()
        .unwrap();
    assert!(lines.status.success());
    let text = fs::read_to_string(&json).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        written
    );
    let whole = |line: &str| {
        serde_json::from_str::<serde_json::Value>(line.trim().trim_end_matches(',')).ok()
    };
    let on_a_line = |id: &serde_json::Value| {
        text.lines()
            .filter_map(whole)
            .any(|value| value.get("id") == Some(id))
    };
    let mut held = 0;
    for element in page["element_metadata"].as_array().unwrap() {
        match element["rows"].as_array() {
            None => {
                assert!(on_a_line(&element["id"]), "{element}");
                held += 1;
            }
            Some(rows) => {
                for cell in rows.iter().flat_map(|row| row["cells"].as_array().unwrap()) {
                    assert!(on_a_line(&cell["id"]), "{cell}");
                    held += 1;
                }
            }
        }
    }
    assert!(held > 0);
}

#[test]
fn documents_values_edits_fonts_and_export_writes_them_back() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let source = temp.path().join("docs/book.xlsx");
    fs::write(&source, book()).unwrap();
    store.import(&source).unwrap();
    let prompt = temp.path().join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store
        .record("book.xlsx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("book.xlsx").unwrap();
    // Every value element carries the font it shows; values stay in the body.
    let fonts = layout_fonts(&store);
    assert!(fonts.iter().any(|f| f["font"]["size"] == 14), "{fonts:?}");
    let body = fs::read_to_string(
        temp.path()
            .join(".arp/documents/book.xlsx/content/日本語.yml"),
    )
    .unwrap();
    assert!(!body.contains("font"), "{body}");

    // An expected old value that differs is refused, and nothing changes.
    let before = fs::read(temp.path().join(".arp/documents/book.xlsx/layout.yml")).unwrap();
    request(
        &store,
        json!([{"sheet":"日本語","cell":"A1","font":{"before":{"size":11},"after":{"size":9}}}]),
    );
    let refused = cli(
        &store,
        &["values", "book.xlsx", "--input", "edits.json"],
        false,
    );
    assert!(refused.to_string().contains("before_mismatch"), "{refused}");
    request(
        &store,
        json!([{"sheet":"日本語","cell":"A1","font":{"before":{"size":14},"after":{"size":9,"latin":"Arial"}}}]),
    );
    let refused = cli(
        &store,
        &["values", "book.xlsx", "--input", "edits.json"],
        false,
    );
    assert!(refused.to_string().contains("each property"), "{refused}");
    assert_eq!(
        fs::read(temp.path().join(".arp/documents/book.xlsx/layout.yml")).unwrap(),
        before
    );

    request(
        &store,
        json!([
            {"sheet":"日本語","cell":"A1","before":"見出し","after":"大見出し","font":{"before":{"size":14,"color":"FF0000"},"after":{"size":18,"color":"1F3864"}}},
            {"sheet":"日本語","cell":"D1","font":{"before":{"latin":"Calibri","east_asian":"游ゴシック"},"after":{"latin":"Meiryo","east_asian":"Meiryo"}}},
            {"sheet":"日本語","shape":"xl/drawings/drawing1.xml#2","before":"受注処理","after":"受注確認","font":{"before":{"color":"FFFFFF"},"after":{"color":"000000"}}}
        ]),
    );
    let planned = cli(
        &store,
        &["values", "book.xlsx", "--input", "edits.json", "--dry-run"],
        true,
    );
    assert_eq!(planned["state"], "planned");
    assert_eq!(
        fs::read(temp.path().join(".arp/documents/book.xlsx/layout.yml")).unwrap(),
        before
    );
    let written = cli(
        &store,
        &["values", "book.xlsx", "--input", "edits.json"],
        true,
    );
    assert_eq!(written["state"], "written");
    let fonts = layout_fonts(&store);
    assert!(
        fonts.iter().any(|f| f["font"]
            == json!({"latin":"游ゴシック","east_asian":"游ゴシック","size":18,"color":"1F3864"})),
        "{fonts:?}"
    );
    // A font given its current properties is not recorded.
    let unchanged =
        json!({"sheet":"日本語","cell":"A1","font":{"before":{"size":18},"after":{"size":18}}});
    let changed = json!({"sheet":"日本語","cell":"D1","font":{"before":{"latin":"Meiryo","east_asian":"Meiryo"},"after":{"latin":"Meiryo UI","east_asian":"Meiryo UI"}}});
    request(&store, json!([unchanged, changed]));
    let written = cli(
        &store,
        &["values", "book.xlsx", "--input", "edits.json"],
        true,
    );
    assert_eq!(written["state"], "written");

    cli(
        &store,
        &["review", "book.xlsx", "--reviewer", "fixture"],
        true,
    );
    let candidate = temp.path().join(".arp/cache/export/book.xlsx");
    let report = cli(
        &store,
        &[
            "export",
            "book.xlsx",
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
        true,
    );
    assert_eq!(report["summary"]["font_changes"], 3, "{report}");
    let saved: Value =
        serde_json::from_slice(&std::fs::read(report["report"].as_str().unwrap()).unwrap())
            .unwrap();
    let changes = saved["font_changes"].as_array().unwrap();
    assert_eq!(changes.len(), 3, "{saved}");
    let records = saved["value_edits"].as_array().unwrap();
    assert_eq!(records.len(), 2, "{saved}");
    assert_eq!(records[0]["edits"].as_array().unwrap().len(), 3);
    assert_eq!(records[1]["edits"], json!([changed]));
    assert!(
        changes
            .iter()
            .any(|c| c["cell"] == "A1" && c["after"] == json!({"size":18,"color":"1F3864"}))
    );
    assert!(
        changes
            .iter()
            .any(|c| c["shape"] == "xl/drawings/drawing1.xml#2"
                && c["after"] == json!({"color":"000000"}))
    );
    let written = Workbook::open(&candidate).unwrap();
    let fonts = cell_fonts(&written);
    assert_eq!(fonts["A1"]["size"], 18);
    assert_eq!(fonts["D1"]["latin"], "Meiryo UI");
    assert_eq!(written.sheet_values()[0]["cells"][0]["value"], "大見出し");
    assert_eq!(written.sheet_values()[0]["drawings"][0]["text"], "受注確認");
    assert_eq!(
        written.sheet_values()[0]["drawings"][0]["font"]["color"],
        "000000"
    );
    let bytes = fs::read(&candidate).unwrap();
    cli(
        &store,
        &[
            "apply",
            "book.xlsx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        true,
    );
    assert_eq!(fs::read(&source).unwrap(), bytes);
    // The re-import reads the written fonts, so nothing is left to write back.
    let inspected = store
        .inspect(&store.document("book.xlsx").unwrap(), false)
        .unwrap();
    assert!(
        inspected
            .content
            .values()
            .filter_map(|field| field.font.as_ref())
            .any(|f| f["size"] == 18)
    );
    cli(
        &store,
        &["review", "book.xlsx", "--reviewer", "fixture"],
        true,
    );
    let again = cli(&store, &["export", "book.xlsx"], true);
    assert_eq!(again["summary"]["font_changes"], 0, "{again}");
}

#[test]
fn font_edits_of_other_formats_are_refused_before_saving() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let name = "order.pdf";
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures")
            .join(name),
        temp.path().join("docs").join(name),
    )
    .unwrap();
    store.import(&temp.path().join("docs").join(name)).unwrap();
    let prompt = temp.path().join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store.record(name, "fixture", "fixture", &prompt).unwrap();
    store.adopt(name).unwrap();
    let inspected = store
        .inspect(&store.document(name).unwrap(), false)
        .unwrap();
    let request = json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"], "actor":"fixture",
        "reason":"Font edit test", "edits":[{"sheet":"page-1","cell":"A1","font":{"before":{"size":11},"after":{"size":12}}}]});
    fs::write(
        temp.path().join("edits.json"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    let refused = cli(&store, &["values", name, "--input", "edits.json"], false);
    assert!(refused.to_string().contains("font"), "{refused}");
}

/// `documents values` gives a range of the characters of a cell's or a
/// shape's text a font of its own, named by the characters themselves: the
/// layout holds the range until the export parts the runs of the original,
/// a text holding such ranges is not changed until they are cleared, and
/// the cells sharing the string keep theirs.
#[test]
fn documents_values_give_ranges_of_characters_their_fonts() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let source = temp.path().join("docs/book.xlsx");
    fs::write(&source, book()).unwrap();
    store.import(&source).unwrap();
    let prompt = temp.path().join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store
        .record("book.xlsx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("book.xlsx").unwrap();
    let values = |edits: Value, expected: bool| {
        request(&store, edits);
        cli(
            &store,
            &["values", "book.xlsx", "--input", "edits.json"],
            expected,
        )
    };
    // The characters named are found in the text, or the edit is refused.
    let refused = values(
        json!([{"sheet":"日本語","cell":"A1","font":{"range":{"text":"題"},"after":{"bold":false}}}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "range_mismatch", "{refused}");
    assert_eq!(refused["error"]["text"], "見出し", "{refused}");
    let refused = values(
        json!([{"sheet":"日本語","cell":"A1","font":{"range":{"text":"出","start":0},"after":{"bold":false}}}]),
        false,
    );
    assert_eq!(refused["error"]["found_at"], json!([1]), "{refused}");
    // Emphasis is set on a range; a number has one font.
    let refused = values(
        json!([{"sheet":"日本語","cell":"A1","font":{"before":{"size":14},"after":{"size":14,"bold":true}}}]),
        false,
    );
    assert!(refused.to_string().contains("range"), "{refused}");
    let refused = values(
        json!([{"sheet":"日本語","cell":"B1","font":{"range":{"text":"1"},"after":{"bold":true}}}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "font_unsupported", "{refused}");
    // A cell the original leaves empty has no text of its own to give a
    // font; the refusal names the commands that give it a cell's format.
    let refused = values(
        json!([{"sheet":"日本語","cell":"B3","before":null,"after":"注","font":{"before":{"size":11},"after":{"size":8,"color":"FF0000"}}}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "font_unsupported", "{refused}");
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("日本語!B3 holds no text of the original"),
        "{message}"
    );
    assert!(
        message.contains("documents format <document> --sheet 日本語 --range B3 --from"),
        "{message}"
    );
    assert!(message.contains("--to B3 --formats-only"), "{message}");
    // A value written to the empty cell first holds no text of the original
    // either.
    values(
        json!([{"sheet":"日本語","cell":"B3","before":null,"after":"注"}]),
        true,
    );
    let refused = values(
        json!([{"sheet":"日本語","cell":"B3","font":{"before":{"size":11},"after":{"size":8}}}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "font_unsupported", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--range B3 --from"),
        "{refused}"
    );
    let written = values(
        json!([
            {"sheet":"日本語","cell":"A1","font":{"range":{"text":"出"},"after":{"color":"0000FF","bold":false,"underline":true}}},
            {"sheet":"日本語","cell":"C1","font":{"range":{"text":"青","start":1},"after":{"size":16,"italic":true}}},
            {"sheet":"日本語","shape":"xl/drawings/drawing1.xml#2","font":{"range":{"text":"注処"},"after":{"color":"00B050","strike":true}}}
        ]),
        true,
    );
    assert_eq!(written["state"], "written", "{written}");
    let fonts = layout_fonts(&store);
    assert!(
        fonts.iter().any(|f| f["font"]["ranges"]
            == json!([{"start":1,"end":2,"color":"0000FF","bold":false,"underline":true}])),
        "{fonts:?}"
    );
    // The same range again takes what the edit sets over what it held.
    values(
        json!([{"sheet":"日本語","cell":"A1","font":{"range":{"text":"出"},"after":{"color":"7030A0"}}}]),
        true,
    );
    let fonts = layout_fonts(&store);
    assert!(
        fonts.iter().any(|f| f["font"]["ranges"]
            == json!([{"start":1,"end":2,"color":"7030A0","bold":false,"underline":true}])),
        "{fonts:?}"
    );
    // The text stays while ranges of it hold fonts.
    let refused = values(
        json!([{"sheet":"日本語","cell":"A1","before":"見出し","after":"大見出し"}]),
        false,
    );
    assert_eq!(refused["error"]["code"], "partial_format", "{refused}");
    cli(
        &store,
        &["review", "book.xlsx", "--reviewer", "fixture"],
        true,
    );
    let candidate = temp.path().join(".arp/cache/export/ranged.xlsx");
    let report = cli(
        &store,
        &[
            "export",
            "book.xlsx",
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
        true,
    );
    assert_eq!(report["summary"]["font_changes"], 3, "{report}");
    let parts = parts(&candidate);
    let sheet = &parts["xl/worksheets/sheet1.xml"];
    // The cell's own font goes to the run a range takes, less the bold
    // taken away; the runs beside keep the cell's.
    assert!(
        sheet.contains(r#"<c r="A1" s="1" t="inlineStr"><is xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><r><t xml:space="preserve">見</t></r><r><rPr><sz val="14"/><rFont val="游ゴシック"/><family val="3"/><charset val="128"/><color rgb="FF7030A0"/><u/></rPr><t xml:space="preserve">出</t></r><r><t xml:space="preserve">し</t></r></is></c>"#),
        "{sheet}"
    );
    assert!(
        sheet.contains(r#"<c r="C1" t="inlineStr">"#)
            && sheet.contains(
                r#"<rFont val="Calibri"/><sz val="16"/><i/></rPr><t xml:space="preserve">青</t>"#
            )
            && sheet.contains(r#"<c r="E1" t="s"><v>1</v></c>"#),
        "{sheet}"
    );
    let drawing = &parts["xl/drawings/drawing1.xml"];
    assert!(
        drawing.contains(r#"<a:r><a:rPr lang="ja-JP" b="1"/><a:t>受</a:t></a:r><a:r><a:rPr lang="ja-JP" b="1" strike="sngStrike"><a:solidFill><a:srgbClr val="00B050"/></a:solidFill></a:rPr><a:t>注</a:t></a:r><a:r><a:rPr strike="sngStrike"><a:solidFill><a:srgbClr val="00B050"/></a:solidFill></a:rPr><a:t>処</a:t></a:r><a:r><a:t>理</a:t></a:r>"#),
        "{drawing}"
    );
    let written = Workbook::open(&candidate).unwrap();
    let cells = &written.sheet_values()[0]["cells"];
    assert_eq!(cells[0]["value"], "見出し");
    assert_eq!(cells[0]["font"]["color"], "mixed", "{}", cells[0]);
    assert_eq!(cells[2]["value"], "赤青");
    assert_eq!(written.sheet_values()[0]["drawings"][0]["text"], "受注処理");
    // Cleared, the text is changed again.
    let cleared = values(
        json!([{"sheet":"日本語","cell":"A1","before":"見出し","after":"大見出し","font":{"clear_ranges":true}}]),
        true,
    );
    assert_eq!(cleared["state"], "written", "{cleared}");
    assert!(layout_fonts(&store).iter().all(|f| f["font"]["ranges"]
        != json!([{"start":1,"end":2,"color":"7030A0","bold":false,"underline":true}])),);
}
