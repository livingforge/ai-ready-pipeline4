//! Fonts of PowerPoint paragraphs and table cells: resolved through the
//! master's text styles, placeholders, table styles and the theme, edited run
//! by run, and carried to slide copies.
use arp4_cli::{
    document_source::{Edits, Source},
    documents::Store,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    process::Command,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn fixture() -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.pptx"),
    )
    .unwrap()
}

/// The fixture with a text box of two lines and a defined table style on slide 1.
fn deck() -> Vec<u8> {
    let original = fixture();
    let mut parts = BTreeMap::new();
    let mut archive = ZipArchive::new(Cursor::new(&original)).unwrap();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        parts.insert(entry.name().unwrap().into_owned(), bytes);
    }
    let slide = String::from_utf8(parts["ppt/slides/slide1.xml"].clone()).unwrap();
    let text_box = r#"<p:sp><p:nvSpPr><p:cNvPr id="9" name="Note"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="ja-JP" sz="1200"/><a:t>注記</a:t></a:r><a:br><a:rPr lang="ja-JP"/></a:br><a:r><a:rPr lang="ja-JP" sz="1200"><a:solidFill><a:srgbClr val="C00000"/></a:solidFill></a:rPr><a:t>二行目</a:t></a:r></a:p></p:txBody></p:sp>"#;
    let slide = slide.replacen("</p:spTree>", &format!("{text_box}</p:spTree>"), 1);
    parts.insert("ppt/slides/slide1.xml".into(), slide.into_bytes());
    parts.insert(
        "ppt/tableStyles.xml".into(),
        r#"<a:tblStyleLst xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" def="{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}"><a:tblStyle styleId="{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}" styleName="Medium Style 2 - Accent 1"><a:wholeTbl><a:tcTxStyle><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="dk1"/></a:tcTxStyle></a:wholeTbl><a:firstRow><a:tcTxStyle b="on"><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="lt1"/></a:tcTxStyle></a:firstRow></a:tblStyle></a:tblStyleLst>"#.as_bytes().to_vec(),
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in &parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn fonts(source: &Source, page: &str) -> BTreeMap<String, Value> {
    source
        .sheets()
        .iter()
        .find(|sheet| sheet["name"] == page)
        .unwrap()["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["address"].as_str().unwrap().to_owned(), c["font"].clone()))
        .collect()
}

#[test]
fn slide_fonts_follow_master_styles_tables_and_the_theme() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("deck.pptx");
    fs::write(&path, deck()).unwrap();
    let fonts = fonts(&Source::open(&path).unwrap(), "slide-1");
    // The title placeholder takes the master's title style and heading fonts.
    assert_eq!(
        fonts["A1"],
        json!({"latin":"Calibri","east_asian":"ＭＳ Ｐゴシック","size":44,"color":"000000","color_theme":"dk1"})
    );
    // The header row takes the table style's header colour.
    assert_eq!(fonts["A2"]["color"], "FFFFFF");
    assert_eq!(fonts["A2"]["size"], 18);
    assert_eq!(fonts["A3"]["color"], "000000");
    // The text box runs differ in colour only; the line break between them
    // is in neither.
    assert_eq!(
        fonts["A4"],
        json!({"latin":"Calibri","east_asian":"ＭＳ Ｐゴシック","size":12,"color":"mixed",
            "runs":[{"start":0,"end":2,"color":"000000","color_theme":"dk1"},
                {"start":3,"end":6,"color":"C00000"}]})
    );
    // A built-in table style the file does not define leaves the colour unknown.
    let path = temp.path().join("order.pptx");
    fs::write(&path, fixture()).unwrap();
    let order = self::fonts(&Source::open(&path).unwrap(), "slide-1");
    assert_eq!(order["A2"]["color"], Value::Null);
    assert_eq!(order["A2"]["size"], 18);
}

#[test]
fn slide_emphasis_follows_the_list_style_and_is_partial_where_some_runs_show_it() {
    let original = fixture();
    let mut parts = BTreeMap::new();
    let mut archive = ZipArchive::new(Cursor::new(&original)).unwrap();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        parts.insert(entry.name().unwrap().into_owned(), bytes);
    }
    let slide = String::from_utf8(parts["ppt/slides/slide1.xml"].clone()).unwrap();
    // The list style underlines both paragraphs; one run of the second turns
    // its underline off, and only one run of the first is highlighted.
    let text_box = r#"<p:sp><p:nvSpPr><p:cNvPr id="9" name="Note"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle><a:lvl1pPr><a:defRPr u="sng"/></a:lvl1pPr></a:lstStyle><a:p><a:r><a:rPr lang="ja-JP" i="1" strike="dblStrike"><a:highlight><a:srgbClr val="FFFF00"/></a:highlight></a:rPr><a:t>削除</a:t></a:r><a:r><a:rPr lang="ja-JP" i="1" strike="sngStrike"/><a:t>済み</a:t></a:r></a:p><a:p><a:r><a:rPr lang="ja-JP"/><a:t>下線</a:t></a:r><a:r><a:rPr lang="ja-JP" u="none"/><a:t>なし</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id="10" name="Old"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="ja-JP" strike="sngStrike"/><a:t>旧仕様</a:t></a:r></a:p></p:txBody></p:sp>"#;
    let slide = slide.replacen("</p:spTree>", &format!("{text_box}</p:spTree>"), 1);
    parts.insert("ppt/slides/slide1.xml".into(), slide.into_bytes());
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in &parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("deck.pptx");
    fs::write(&path, zip.finish().unwrap().into_inner()).unwrap();
    let source = Source::open(&path).unwrap();
    let sheet = source
        .sheets()
        .iter()
        .find(|sheet| sheet["name"] == "slide-1")
        .unwrap()
        .clone();
    let style = |text: &str| {
        sheet["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["value"] == text)
            .unwrap_or_else(|| panic!("{text}"))["style"]
            .clone()
    };
    assert_eq!(
        style("削除済み"),
        json!({"bold":false,"fill":0,"border":0,"italic":true,"underline":true,"strike":true,
            "partial":{"highlight":[[0,2]]}})
    );
    assert_eq!(
        style("下線なし"),
        json!({"bold":false,"fill":0,"border":0,"partial":{"underline":[[0,2]]}})
    );
    // A shape's text as a whole shows what all of its runs show, and as
    // partial where some do, its paragraphs a line each.
    let shape = |name: &str| {
        sheet["drawings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(
        shape("Note")["style"],
        json!({"partial":{"italic":[[0,4]],"underline":[[0,4],[5,7]],"strike":[[0,4]],
            "highlight":[[0,2]]}})
    );
    assert_eq!(shape("Old")["style"], json!({"strike":true}));
    assert_eq!(style("旧仕様")["strike"], true);
}

#[test]
fn slide_font_edits_rewrite_runs_line_breaks_and_paragraph_ends() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("deck.pptx");
    fs::write(&path, deck()).unwrap();
    let source = Source::open(&path).unwrap();
    let before = fonts(&source, "slide-1");
    let output = temp.path().join("edited.pptx");
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[],
                formulas: &[],
                fonts: &[
                    json!({"sheet":"slide-1","cell":"A4","after":{"latin":"Meiryo","east_asian":"メイリオ","size":14.5,"color":"1F3864"}}),
                    json!({"sheet":"slide-1","cell":"B3","after":{"size":20}}),
                ],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let after = fonts(&Source::open(&output).unwrap(), "slide-1");
    assert_eq!(
        after["A4"],
        json!({"latin":"Meiryo","east_asian":"メイリオ","size":14.5,"color":"1F3864"})
    );
    assert_eq!(after["B3"]["size"], 20);
    for unchanged in ["A1", "A2", "A3", "C3"] {
        assert_eq!(after[unchanged], before[unchanged], "{unchanged}");
    }
    let mut xml = String::new();
    ZipArchive::new(fs::File::open(&output).unwrap())
        .unwrap()
        .by_name("ppt/slides/slide1.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(
        xml.contains(r#"<a:br><a:rPr lang="ja-JP" sz="1450"><a:solidFill><a:srgbClr val="1F3864"/></a:solidFill><a:latin typeface="Meiryo"/><a:ea typeface="メイリオ"/></a:rPr></a:br>"#),
        "{xml}"
    );
    // Slide text has no automatic colour.
    let error = source
        .patch(
            &temp.path().join("refused.pptx"),
            &Edits {
                operations: &[],
                changes: &[],
                formulas: &[],
                fonts: &[json!({"sheet":"slide-1","cell":"A1","after":{"color":"auto"}})],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("RRGGBB"), "{error:#}");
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

#[test]
fn a_slide_copied_after_a_font_edit_takes_the_edited_font() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let source = temp.path().join("docs/deck.pptx");
    fs::write(&source, deck()).unwrap();
    store.import(&source).unwrap();
    let prompt = temp.path().join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store
        .record("deck.pptx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("deck.pptx").unwrap();
    let inspected = store
        .inspect(&store.document("deck.pptx").unwrap(), false)
        .unwrap();
    let request = json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"], "actor":"fixture", "reason":"Slide font test",
        "edits":[{"sheet":"slide-1","cell":"A1","font":{"before":{"size":44,"color":"000000"},"after":{"size":40,"color":"2F5496"}}}]});
    fs::write(
        temp.path().join("edits.json"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    cli(
        &store,
        &["values", "deck.pptx", "--input", "edits.json"],
        true,
    );
    cli(
        &store,
        &[
            "slides",
            "insert",
            "deck.pptx",
            "--from",
            "slide-1",
            "--after",
            "slide-2",
            "--id",
            "copy",
            "--reason",
            "copy",
        ],
        true,
    );
    cli(
        &store,
        &["review", "deck.pptx", "--reviewer", "fixture"],
        true,
    );
    let candidate = temp.path().join(".arp/cache/export/deck.pptx");
    let report = cli(
        &store,
        &[
            "export",
            "deck.pptx",
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
        true,
    );
    assert_eq!(report["summary"]["font_changes"], 1, "{report}");
    let written = Source::open(&candidate).unwrap();
    for page in ["slide-1", "slide-3"] {
        let fonts = fonts(&written, page);
        assert_eq!(fonts["A1"]["size"], 40, "{page}");
        assert_eq!(fonts["A1"]["color"], "2F5496", "{page}");
    }
    assert_eq!(fonts(&written, "slide-2")["A1"]["size"], 44);
    let bytes = fs::read(&candidate).unwrap();
    cli(
        &store,
        &[
            "apply",
            "deck.pptx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        true,
    );
    // The original is the candidate looked at.
    assert_eq!(
        fs::read(store.root.join("docs").join("deck.pptx")).unwrap(),
        bytes
    );
}

/// A font given to a range of the characters of a slide's text parts the
/// runs the range ends inside, across a line break, and leaves the text and
/// the other runs as they were.
#[test]
fn slide_font_ranges_part_the_runs_they_end_inside() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("deck.pptx");
    fs::write(&path, deck()).unwrap();
    let source = Source::open(&path).unwrap();
    let before = fonts(&source, "slide-1");
    let output = temp.path().join("ranged.pptx");
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[],
                formulas: &[],
                fonts: &[
                    json!({"sheet":"slide-1","cell":"A4","range":[1,5],"after":{"bold":true,"color":"00B050"}}),
                    json!({"sheet":"slide-1","cell":"A4","range":[3,6],"after":{"underline":true}}),
                ],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let written = Source::open(&output).unwrap();
    let after = fonts(&written, "slide-1");
    assert_eq!(after["A4"]["color"], "mixed", "{}", after["A4"]);
    for unchanged in ["A1", "A2", "A3", "B3", "C3"] {
        assert_eq!(after[unchanged], before[unchanged], "{unchanged}");
    }
    let mut xml = String::new();
    ZipArchive::new(fs::File::open(&output).unwrap())
        .unwrap()
        .by_name("ppt/slides/slide1.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(
        xml.contains(concat!(
            r#"<a:r><a:rPr lang="ja-JP" sz="1200"/><a:t>注</a:t></a:r>"#,
            r#"<a:r><a:rPr lang="ja-JP" sz="1200" b="1"><a:solidFill><a:srgbClr val="00B050"/></a:solidFill></a:rPr><a:t>記</a:t></a:r>"#,
            r#"<a:br><a:rPr lang="ja-JP"/></a:br>"#,
            r#"<a:r><a:rPr lang="ja-JP" sz="1200" b="1" u="sng"><a:solidFill><a:srgbClr val="00B050"/></a:solidFill></a:rPr><a:t>二行</a:t></a:r>"#,
            r#"<a:r><a:rPr lang="ja-JP" sz="1200" u="sng"><a:solidFill><a:srgbClr val="C00000"/></a:solidFill></a:rPr><a:t>目</a:t></a:r>"#
        )),
        "{xml}"
    );
    // A range past the text is refused.
    let error = source
        .patch(
            &temp.path().join("refused.pptx"),
            &Edits {
                operations: &[],
                changes: &[],
                formulas: &[],
                fonts: &[
                    json!({"sheet":"slide-1","cell":"A4","range":[4,9],"after":{"bold":true}}),
                ],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("past the text"), "{error:#}");
}
