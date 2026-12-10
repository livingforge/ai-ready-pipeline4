//! Fonts of Word paragraphs and table cells: resolved through document
//! defaults, table, paragraph and character styles and the theme, and edited
//! run by run.
use arp4_cli::document_source::{Edits, Source};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::Path,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn with_parts(package: &[u8], replaced: &[(&str, String)]) -> Vec<u8> {
    let mut parts = BTreeMap::new();
    let mut archive = ZipArchive::new(Cursor::new(package)).unwrap();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        parts.insert(entry.name().unwrap().into_owned(), bytes);
    }
    for (name, content) in replaced {
        parts.insert((*name).to_owned(), content.as_bytes().to_vec());
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in &parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn document() -> Vec<u8> {
    let original = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.docx"),
    )
    .unwrap();
    let body = format!(
        r#"<w:document xmlns:w="{W}"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>見出し</w:t></w:r></w:p><w:p><w:pPr><w:rPr><w:sz w:val="24"/></w:rPr></w:pPr><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>本文</w:t></w:r><w:r><w:rPr><w:rStyle w:val="Strong"/><w:sz w:val="24"/></w:rPr><w:t>強調</w:t></w:r></w:p><w:tbl><w:tblPr><w:tblStyle w:val="Grid"/><w:tblLook w:val="04A0"/></w:tblPr><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>項目</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>値</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>名前</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="メイリオ"/></w:rPr><w:t>山田</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:pPr><w:jc w:val="center"/><w:sectPr/></w:pPr><w:r><w:t>章末</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia" w:hAnsiTheme="minorHAnsi"/><w:sz w:val="21"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:asciiTheme="majorHAnsi" w:eastAsiaTheme="majorEastAsia" w:hAnsiTheme="majorHAnsi"/><w:color w:val="2F5496" w:themeColor="accent1" w:themeShade="BF"/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="character" w:styleId="Strong"><w:name w:val="Strong"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:b/><w:color w:val="FF0000"/></w:rPr></w:style><w:style w:type="table" w:styleId="Grid"><w:name w:val="Grid"/><w:rPr><w:sz w:val="20"/></w:rPr><w:tblStylePr w:type="firstRow"><w:rPr><w:color w:val="FFFFFF"/></w:rPr></w:tblStylePr><w:tblStylePr w:type="firstCol"><w:rPr><w:b/></w:rPr></w:tblStylePr><w:tblStylePr w:type="lastRow"><w:rPr><w:color w:val="00FF00"/></w:rPr></w:tblStylePr></w:style></w:styles>"#
    );
    // Word needs a complete theme; the original one gets other fonts and accent.
    let mut theme = String::new();
    ZipArchive::new(Cursor::new(&original))
        .unwrap()
        .by_name("word/theme/theme1.xml")
        .unwrap()
        .read_to_string(&mut theme)
        .unwrap();
    let theme = theme
        .replacen(
            r#"<a:latin typeface="Calibri"/>"#,
            r#"<a:latin typeface="Century Gothic"/>"#,
            1,
        )
        .replacen(
            r#"<a:latin typeface="Cambria"/>"#,
            r#"<a:latin typeface="Century"/>"#,
            1,
        )
        .replacen(
            r#"<a:srgbClr val="4F81BD"/>"#,
            r#"<a:srgbClr val="4472C4"/>"#,
            1,
        );
    with_parts(
        &original,
        &[
            ("word/document.xml", body),
            ("word/styles.xml", styles),
            ("word/theme/theme1.xml", theme),
        ],
    )
}

fn fonts(source: &Source) -> BTreeMap<String, Value> {
    source
        .sheets()
        .iter()
        .find(|sheet| sheet["name"] == "document")
        .unwrap()["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["address"].as_str().unwrap().to_owned(), c["font"].clone()))
        .collect()
}

fn part(path: &Path, name: &str) -> String {
    let mut zip = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut text = String::new();
    zip.by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

#[test]
fn word_fonts_follow_defaults_table_paragraph_and_character_styles() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("styled.docx");
    fs::write(&path, document()).unwrap();
    let fonts = fonts(&Source::open(&path).unwrap());
    // The heading style's theme fonts and shaded theme colour.
    assert_eq!(fonts["A1"]["latin"], "Century Gothic");
    assert_eq!(fonts["A1"]["east_asian"], "ＭＳ ゴシック");
    assert_eq!(fonts["A1"]["size"], 16);
    assert_eq!(fonts["A1"]["color_theme"], "accent1");
    // The character style colours one run; the paragraph's sizes agree.
    assert_eq!(
        fonts["A2"],
        json!({"latin":"Century","east_asian":"ＭＳ 明朝","size":12,"color":"mixed",
            "runs":[{"start":0,"end":2,"color":"auto"},{"start":2,"end":4,"color":"FF0000"}]})
    );
    // The table style gives its size, and its header row (on in tblLook) its colour.
    assert_eq!(
        fonts["A3"],
        json!({"latin":"Century","east_asian":"ＭＳ 明朝","size":10,"color":"FFFFFF"})
    );
    assert_eq!(fonts["B3"]["color"], "FFFFFF");
    // The last row's format is off in tblLook.
    assert_eq!(fonts["A4"]["color"], "auto");
    assert_eq!(
        fonts["B4"],
        json!({"latin":"Arial","east_asian":"メイリオ","size":10,"color":"auto"})
    );
}

#[test]
fn word_emphasis_follows_the_styles_and_is_partial_where_some_runs_show_it() {
    let original = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.docx"),
    )
    .unwrap();
    let body = format!(
        r#"<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:rPr><w:rStyle w:val="Emphasis"/></w:rPr><w:t>強調</w:t></w:r></w:p><w:p><w:r><w:rPr><w:u w:val="single"/><w:highlight w:val="yellow"/></w:rPr><w:t>下線</w:t></w:r><w:r><w:rPr><w:u w:val="double"/></w:rPr><w:t>二重</w:t></w:r></w:p><w:p><w:r><w:rPr><w:strike/></w:rPr><w:t>削除</w:t></w:r><w:r><w:rPr><w:dstrike/></w:rPr><w:t>二重線</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Note"/></w:pPr><w:r><w:rPr><w:i w:val="0"/><w:highlight w:val="green"/></w:rPr><w:t>注記</w:t></w:r></w:p><w:p><w:r><w:rPr><w:highlight w:val="none"/><w:u w:val="none"/></w:rPr><w:t>なし</w:t></w:r></w:p><w:tbl><w:tblGrid><w:gridCol/></w:tblGrid><w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/></w:tcPr><w:p><w:r><w:t>塗り</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{W}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Note"><w:name w:val="Note"/><w:basedOn w:val="Normal"/><w:rPr><w:i/></w:rPr></w:style><w:style w:type="character" w:styleId="Emphasis"><w:name w:val="Emphasis"/><w:rPr><w:i/></w:rPr></w:style></w:styles>"#
    );
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("emphasis.docx");
    fs::write(
        &path,
        with_parts(
            &original,
            &[("word/document.xml", body), ("word/styles.xml", styles)],
        ),
    )
    .unwrap();
    let source = Source::open(&path).unwrap();
    let styles: BTreeMap<String, Value> = source
        .sheets()
        .iter()
        .find(|sheet| sheet["name"] == "document")
        .unwrap()["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["address"].as_str().unwrap().to_owned(),
                c["style"].clone(),
            )
        })
        .collect();
    let plain = json!({"bold":false,"fill":0,"border":0});
    let with = |marks: Value| {
        let mut style = plain.clone();
        style
            .as_object_mut()
            .unwrap()
            .extend(marks.as_object().unwrap().clone());
        style
    };
    // The character style makes its run italic.
    assert_eq!(styles["A1"], with(json!({"italic":true})));
    // Both runs are underlined, by different lines; only one is highlighted.
    assert_eq!(
        styles["A2"],
        with(json!({"underline":true,"partial":{"highlight":[[0,2]]}}))
    );
    // A single and a double line both strike text through.
    assert_eq!(styles["A3"], with(json!({"strike":true})));
    // The run turns off the italic of its paragraph style.
    assert_eq!(styles["A4"], with(json!({"highlight":true})));
    assert_eq!(styles["A5"], plain);
    assert_eq!(styles["A6"], json!({"bold":false,"fill":1,"border":1}));
}

#[test]
fn word_font_edits_rewrite_the_runs_and_paragraph_marks_only() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("styled.docx");
    fs::write(&path, document()).unwrap();
    let source = Source::open(&path).unwrap();
    let before = fonts(&source);
    let output = temp.path().join("edited.docx");
    let report = source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[json!({"sheet":"document","cell":"B4","before":"山田","after":"山田花子"})],
                formulas: &[],
                fonts: &[
                    json!({"sheet":"document","cell":"A2","after":{"latin":"Arial","east_asian":"游明朝","size":14,"color":"00B050"}}),
                    json!({"sheet":"document","cell":"B4","after":{"size":10.5}}),
                    json!({"sheet":"document","cell":"A1","after":{"color":"C00000"}}),
                    json!({"sheet":"document","cell":"A5","after":{"size":9}}),
                ],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    assert_eq!(report["font_changes_verified"], true);
    let written = Source::open(&output).unwrap();
    let after = fonts(&written);
    assert_eq!(
        after["A2"],
        json!({"latin":"Arial","east_asian":"游明朝","size":14,"color":"00B050"})
    );
    assert_eq!(
        after["B4"],
        json!({"latin":"Arial","east_asian":"メイリオ","size":10.5,"color":"auto"})
    );
    assert_eq!(after["A1"]["color"], "C00000");
    assert_eq!(after["A5"]["size"], 9);
    for unchanged in ["A3", "B3", "A4"] {
        assert_eq!(after[unchanged], before[unchanged], "{unchanged}");
    }
    let xml = part(&output, "word/document.xml");
    // The character style stays first and the run's other properties follow
    // in schema order; the paragraph mark takes the new font too.
    assert!(
        xml.contains(r#"<w:r><w:rPr><w:rStyle w:val="Strong"/><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="游明朝"/><w:color w:val="00B050"/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr><w:t>強調</w:t></w:r>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w:pPr><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="游明朝"/><w:color w:val="00B050"/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:pPr>"#),
        "{xml}"
    );
    assert!(xml.contains("山田花子"), "{xml}");
    // A paragraph mark without properties gets them, after the paragraph's
    // other properties and before its section, as the schema orders them.
    assert!(
        xml.contains(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/><w:rPr><w:color w:val="C00000"/></w:rPr></w:pPr>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w:p><w:pPr><w:rPr><w:sz w:val="21"/><w:szCs w:val="21"/></w:rPr></w:pPr><w:r><w:rPr><w:rFonts w:ascii="Arial""#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w:pPr><w:jc w:val="center"/><w:rPr><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr><w:sectPr/></w:pPr>"#),
        "{xml}"
    );
    // A size Word cannot store is refused before anything is written.
    let refused = temp.path().join("refused.docx");
    let error = source
        .patch(
            &refused,
            &Edits {
                operations: &[],
                changes: &[],
                formulas: &[],
                fonts: &[json!({"sheet":"document","cell":"A2","after":{"size":10.25}})],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("steps of 0.5"), "{error:#}");
    assert!(!refused.exists());
}

/// A font given to a range of the characters of a paragraph parts the runs
/// the range ends inside and gives a run it takes whole the properties; a
/// mark taken away is written off over the style's.
#[test]
fn word_font_ranges_part_the_runs_they_end_inside() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("styled.docx");
    fs::write(&path, document()).unwrap();
    let source = Source::open(&path).unwrap();
    let before = fonts(&source);
    let output = temp.path().join("ranged.docx");
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[],
                formulas: &[],
                fonts: &[
                    json!({"sheet":"document","cell":"A2","range":[1,3],"after":{"underline":true,"color":"00B050"}}),
                    json!({"sheet":"document","cell":"A2","range":[2,4],"after":{"bold":false,"size":10.5}}),
                ],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let written = Source::open(&output).unwrap();
    let after = fonts(&written);
    assert_eq!(after["A2"]["size"], "mixed", "{}", after["A2"]);
    for unchanged in ["A1", "A3", "B3", "A4", "B4", "A5"] {
        assert_eq!(after[unchanged], before[unchanged], "{unchanged}");
    }
    let xml = part(&output, "word/document.xml");
    assert!(
        xml.contains(concat!(
            r#"<w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t xml:space="preserve">本</w:t></w:r>"#,
            r#"<w:r><w:rPr><w:color w:val="00B050"/><w:sz w:val="24"/><w:u w:val="single"/></w:rPr><w:t xml:space="preserve">文</w:t></w:r>"#
        )),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w:t xml:space="preserve">強</w:t>"#)
            && xml.contains(r#"<w:t xml:space="preserve">調</w:t>"#)
            && xml.contains(r#"<w:b w:val="0"/><w:bCs w:val="0"/>"#)
            && xml.contains(r#"<w:sz w:val="21"/><w:szCs w:val="21"/>"#),
        "{xml}"
    );
}
