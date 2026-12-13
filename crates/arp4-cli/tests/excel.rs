use crate::support::document_fixture;
use arp4_cli::{document_source::Source, excel::Workbook};
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[test]
fn rich_text_edits_preserve_runs_shared_users_and_layout() {
    let shared = r#"<s:sst xmlns:s="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><s:si><s:r><s:rPr><s:b/><s:color rgb="FFFF0000"/></s:rPr><s:t>赤い見出し</s:t></s:r><s:r><s:rPr><s:i/></s:rPr><s:t>本文</s:t></s:r></s:si></s:sst>"#;
    let worksheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols><col min="1" max="2" width="24" customWidth="1"/></cols><sheetData><row r="1" ht="42" customHeight="1"><c r="A1" t="s"><v>0</v><extLst/></c><c r="B1" t="s"><v>0</v></c></row></sheetData><mergeCells><mergeCell ref="A2:B2"/></mergeCells><pageMargins left="1" right="1" top="1" bottom="1" header="0.5" footer="0.5"/></worksheet>"#;
    let raw = with_part(
        with_part(fixture(None, false), "xl/sharedStrings.xml", shared),
        "xl/worksheets/sheet1.xml",
        worksheet,
    );
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("source.xlsx");
    std::fs::write(&path, &raw).unwrap();
    let book = Workbook::open(&path).unwrap();
    let destination = temp.path().join("result.xlsx");
    let report = book
        .patch(
            &destination,
            &[json!({"sheet":"日本語","cell":"A1","after":"青い見出し本文"})],
        )
        .unwrap();
    assert_eq!(report["non_edit_preservation_verified"], true);
    let after = Workbook::open(&destination).unwrap();
    assert_eq!(after.parts["xl/sharedStrings.xml"], shared.as_bytes());
    assert_eq!(after.cells[0][0].value, "青い見出し本文");
    assert_eq!(after.cells[0][1].value, "赤い見出し本文");
    let output = std::str::from_utf8(&after.parts["xl/worksheets/sheet1.xml"]).unwrap();
    assert!(output.contains("<s:rPr><s:b/><s:color rgb=\"FFFF0000\"/></s:rPr>"));
    assert!(output.contains("<s:r><s:rPr><s:i/></s:rPr><s:t>本文</s:t></s:r>"));
    assert!(output.contains("<extLst/>"));
    for retained in [
        "<cols><col min=\"1\" max=\"2\" width=\"24\" customWidth=\"1\"/></cols>",
        "ht=\"42\" customHeight=\"1\"",
        "<c r=\"B1\" t=\"s\"><v>0</v></c>",
        "<mergeCells><mergeCell ref=\"A2:B2\"/></mergeCells>",
        "<pageMargins",
    ] {
        assert!(output.contains(retained), "{output}");
    }
    assert_eq!(std::fs::read(&path).unwrap(), raw);
    let moved = temp.path().join("moved.xlsx");
    book.patch_with_operations(&moved,
        &[json!({"id":"insert","sheet":"日本語","kind":"insert_rows","at":1,"count":1,"reason":"fixture"})],
        &[json!({"sheet":"日本語","cell":"A2","after":"青い見出し本文"})]).unwrap();
    let moved = Workbook::open(&moved).unwrap();
    let moved_xml = std::str::from_utf8(&moved.parts["xl/worksheets/sheet1.xml"]).unwrap();
    assert!(moved_xml.contains("<s:rPr><s:b/><s:color rgb=\"FFFF0000\"/></s:rPr>"));
    assert_eq!(
        moved.cells[0]
            .iter()
            .find(|cell| &*cell.address == "A2")
            .unwrap()
            .value,
        "青い見出し本文"
    );
    for replacement in ["全体を書換", "赤い見出し追加本文", "赤い見出し本本文"]
    {
        let refused = temp.path().join("refused.xlsx");
        assert!(
            book.patch(
                &refused,
                &[json!({"sheet":"日本語","cell":"A1","after":replacement})]
            )
            .is_err()
        );
        assert!(!refused.exists());
    }
}

#[test]
fn inline_rich_text_preserves_escaped_text() {
    let worksheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><r><rPr><b/></rPr><t>甲乙丙</t></r><r><t>末尾</t></r></is></c></row></sheetData></worksheet>"#;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("source.xlsx");
    std::fs::write(
        &path,
        with_part(fixture(None, false), "xl/worksheets/sheet1.xml", worksheet),
    )
    .unwrap();
    let book = Workbook::open(&path).unwrap();
    let output = temp.path().join("result.xlsx");
    book.patch(
        &output,
        &[json!({"sheet":"日本語","cell":"A1","after":"甲<&
丙末尾"})],
    )
    .unwrap();
    assert_eq!(
        Workbook::open(&output).unwrap().cells[0][0].value,
        "甲<&
丙末尾"
    );
}

/// Text with readings (furigana, rPh) is edited keeping the readings of the
/// text left as it was, moved with it, and dropping those of the text the
/// edit changes; positions count UTF-16 units as Excel does (checked against
/// Excel), and the reading settings (phoneticPr) stay.
#[test]
fn edits_keep_the_readings_of_the_text_they_leave() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let shared = format!(
        r#"<sst xmlns="{MAIN}"><si><t>受注番号</t><rPh sb="0" eb="2"><t>ジュチュウ</t></rPh><rPh sb="2" eb="4"><t>バンゴウ</t></rPh><phoneticPr fontId="1"/></si><si><t>𠮷田と山田</t><rPh sb="0" eb="3"><t>ヨシダ</t></rPh><rPh sb="4" eb="6"><t>ヤマダ</t></rPh><phoneticPr fontId="1"/></si><si><r><t>東</t></r><r><rPr><b/></rPr><t>京</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si><si><t>かな</t><phoneticPr fontId="1" type="noConversion"/></si></sst>"#
    );
    let sheet = format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c><c r="D1" t="s"><v>3</v></c><c r="E1" t="inlineStr"><is><t>漢字</t><rPh sb="0" eb="2"><t>カンジ</t></rPh></is></c></row></sheetData></worksheet>"#
    );
    let (written, book) = patched_sheet(
        with_part(
            with_part(fixture(None, false), "xl/sharedStrings.xml", &shared),
            "xl/worksheets/sheet1.xml",
            &sheet,
        ),
        &[],
        &[
            json!({"sheet":"日本語","cell":"A1","after":"受注登録番号"}),
            json!({"sheet":"日本語","cell":"B1","after":"𠮷田および山田"}),
            json!({"sheet":"日本語","cell":"C1","after":"東京都"}),
            json!({"sheet":"日本語","cell":"D1","after":"カナ"}),
            json!({"sheet":"日本語","cell":"E1","after":"文字"}),
        ],
    );
    for expected in [
        r#"<is xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><t xml:space="preserve">受注登録番号</t><rPh sb="0" eb="2"><t>ジュチュウ</t></rPh><rPh sb="4" eb="6"><t>バンゴウ</t></rPh><phoneticPr fontId="1"/></is>"#,
        r#"<t xml:space="preserve">𠮷田および山田</t><rPh sb="0" eb="3"><t>ヨシダ</t></rPh><rPh sb="6" eb="8"><t>ヤマダ</t></rPh><phoneticPr fontId="1"/></is>"#,
        r#"<r><t>東</t></r><r><rPr><b/></rPr><t xml:space="preserve">京都</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></is>"#,
        r#"<t xml:space="preserve">カナ</t><phoneticPr fontId="1" type="noConversion"/></is>"#,
        r#"<c r="E1" t="inlineStr"><is xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><t xml:space="preserve">文字</t></is></c>"#,
    ] {
        assert!(
            written.contains(expected),
            "{expected}
{written}"
        );
    }
    for (address, text) in [
        ("A1", "受注登録番号"),
        ("B1", "𠮷田および山田"),
        ("C1", "東京都"),
        ("D1", "カナ"),
        ("E1", "文字"),
    ] {
        assert_eq!(value_of(&book, address), json!(text));
    }
}

fn fixture(extra: Option<(&str, &str)>, external: bool) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.set_comment("preserve archive comment").unwrap();
    let rel = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml" {}/></Relationships>"#,
        if external {
            "TargetMode=\"External\""
        } else {
            ""
        }
    );
    let mut parts = vec![
        (
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="日本語" sheetId="1" r:id="r1"/></sheets></workbook>"#,
        ),
        ("xl/_rels/workbook.xml.rels", rel.as_str()),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>text</t></is></c><c r="B1"><v>10</v></c><c r="C1" t="b"><v>1</v></c><c r="D1"><f>B1*2</f><v>20</v></c><c r="E1"><v>1</v></c><c r="F1"><v>2</v></c></row></sheetData><mergeCells><mergeCell ref="E1:F1"/></mergeCells></worksheet>"#,
        ),
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#,
        ),
        ("custom/opaque.bin", "opaque payload"),
    ];
    if let Some(part) = extra {
        parts.push(part);
    }
    for (name, content) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Returns the package with one part added or replaced.
fn with_part(package: Vec<u8>, name: &str, content: &str) -> Vec<u8> {
    let mut parts = BTreeMap::new();
    let mut archive = ZipArchive::new(Cursor::new(package)).unwrap();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        parts.insert(entry.name().unwrap().into_owned(), bytes);
    }
    parts.insert(name.to_owned(), content.as_bytes().to_vec());
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in &parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn print_chart_and_opaque_parts_are_recorded_for_review() {
    let raw = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>text</t></is></c></row></sheetData><pageSetup paperSize="9"/></worksheet>"#,
    );
    let raw = with_part(
        raw,
        "xl/charts/chart1.xml",
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:barChart><c:ser><c:val><c:numRef><c:f>Data!$B$2:$B$5</c:f></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#,
    );
    let raw = with_part(raw, "xl/activeX/activeX1.bin", "opaque control");
    let raw = with_part(
        raw,
        "xl/printerSettings/printerSettings1.bin",
        "printer data",
    );
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("review.xlsx");
    std::fs::write(&path, raw).unwrap();
    let source = Source::open(&path).unwrap();
    assert_eq!(
        source.print_settings().unwrap()[0]["component"],
        "pageSetup"
    );
    assert_eq!(
        source.chart_parts().unwrap()[0]["formulas"],
        json!(["Data!$B$2:$B$5"])
    );
    assert_eq!(source.opaque_parts()[0]["kind"], "activex");
    let original = Workbook::open(&path).unwrap();
    let edited_path = temp.path().join("edited.xlsx");
    original
        .patch(
            &edited_path,
            &[json!({"sheet":"日本語","cell":"A1","after":"changed"})],
        )
        .unwrap();
    let edited = Workbook::open(&edited_path).unwrap();
    for part in [
        "xl/charts/chart1.xml",
        "xl/activeX/activeX1.bin",
        "xl/printerSettings/printerSettings1.bin",
    ] {
        assert_eq!(edited.parts[part], original.parts[part], "{part}");
    }
    assert!(
        std::str::from_utf8(&edited.parts["xl/worksheets/sheet1.xml"])
            .unwrap()
            .contains("<pageSetup paperSize=\"9\"/>")
    );
}

#[test]
#[ignore]
fn measure_writeback_paths() {
    fn workbook(sheets: usize, rows: usize) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let mut listing = String::new();
        let mut relationships = String::new();
        for index in 1..=sheets {
            listing.push_str(&format!(
                r#"<sheet name="S{index}" sheetId="{index}" r:id="r{index}"/>"#
            ));
            relationships.push_str(&format!(r#"<Relationship Id="r{index}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{index}.xml"/>"#));
            let mut data = String::new();
            for row in 1..=rows {
                data.push_str(&format!(
                    r#"<row r="{row}"><c r="A{row}" s="0"><v>1</v></c></row>"#
                ));
            }
            zip.start_file(
                format!("xl/worksheets/sheet{index}.xml"),
                SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{data}</sheetData></worksheet>"#).as_bytes()).unwrap();
        }
        zip.start_file("xl/workbook.xml", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(format!(r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{listing}</sheets></workbook>"#).as_bytes()).unwrap();
        zip.start_file("xl/_rels/workbook.xml.rels", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relationships}</Relationships>"#).as_bytes()).unwrap();
        zip.start_file("[Content_Types].xml", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#).unwrap();
        zip.finish().unwrap().into_inner()
    }
    let temp = tempfile::tempdir().unwrap();
    let scalar = Workbook::from_bytes(workbook(12, 700)).unwrap();
    let start = std::time::Instant::now();
    scalar
        .patch(
            &temp.path().join("scalar.xlsx"),
            &[json!({"sheet":"S1","cell":"A1","after":2})],
        )
        .unwrap();
    eprintln!(
        "scalar_patch_ms={:.3}",
        start.elapsed().as_secs_f64() * 1000.0
    );
    let structural = Workbook::from_bytes(workbook(1, 2500)).unwrap();
    let start = std::time::Instant::now();
    structural.patch_with_operations(&temp.path().join("structural.xlsx"), &[json!({"id":"add","sheet":"S1","reason":"measure","kind":"insert_rows","at":2001,"count":100,"style_from":2000})], &[]).unwrap();
    eprintln!(
        "styled_insert_ms={:.3}",
        start.elapsed().as_secs_f64() * 1000.0
    );
    let many = Workbook::from_bytes(workbook(20, 100)).unwrap();
    let changes: Vec<_> = (1..=20)
        .flat_map(|sheet| {
            (1..=100).map(
                move |row| json!({"sheet":format!("S{sheet}"),"cell":format!("A{row}"),"after":2}),
            )
        })
        .collect();
    let operations = [
        json!({"id":"add","sheet":"S1","reason":"measure","kind":"insert_rows","at":101,"count":1}),
    ];
    let mut times = Vec::new();
    for repeat in 0..5 {
        let start = std::time::Instant::now();
        many.patch_with_operations(
            &temp.path().join(format!("many-{repeat}.xlsx")),
            &operations,
            &changes,
        )
        .unwrap();
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    eprintln!("many_sheet_structural_patch_median_ms={:.3}", times[2]);
}

#[test]
fn cli_omits_verification_hashes_but_preserves_evidence_and_document_values() {
    use arp4_cli::documents::Store;
    use serde_json::Value;
    use std::{fs, path::Path, process::Command};

    fn run(root: &Path, args: &[&str]) -> (bool, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
            .args(["documents", "--root"])
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        let value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            panic!(
                "invalid JSON: {:?}; stderr: {}",
                output.stdout,
                String::from_utf8_lossy(&output.stderr)
            )
        });
        assert!(output.stderr.is_empty());
        assert_eq!(output.stdout.iter().filter(|b| **b == b'\n').count(), 1);
        if !args.contains(&"--full") {
            assert!(output.stdout.len() <= 16 * 1024);
        }
        (output.status.success(), value)
    }
    fn success(root: &Path, args: &[&str]) -> Value {
        let (ok, value) = run(root, args);
        assert!(ok, "{args:?}: {value}");
        assert_eq!(value["ok"], true);
        value
    }
    fn omitted(mut full: Value, keys: &[&str]) -> Value {
        for key in keys {
            assert_eq!(full[*key].as_str().unwrap().len(), 64);
            full.as_object_mut().unwrap().remove(*key);
        }
        full
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    // The writeback fixture deliberately has a value in a covered merged cell.
    // Remove it so every imported cell stays writable in this workflow.
    let mut archive = ZipArchive::new(Cursor::new(fixture(None, false))).unwrap();
    let mut workbook = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut part = archive.by_index(i).unwrap();
        let mut body = String::new();
        part.read_to_string(&mut body).unwrap();
        if part.name().unwrap() == "xl/worksheets/sheet1.xml" {
            body = body.replace(r#"<c r="F1"><v>2</v></c>"#, "");
        }
        workbook
            .start_file(part.name().unwrap(), SimpleFileOptions::default())
            .unwrap();
        workbook.write_all(body.as_bytes()).unwrap();
    }
    fs::write(
        root.join("docs/book.xlsx"),
        workbook.finish().unwrap().into_inner(),
    )
    .unwrap();
    let imported = success(root, &["import", "book.xlsx"]);
    assert_eq!(imported["document_id"], "book.xlsx");
    assert_eq!(imported["proposal"], ".arp/changes/book.xlsx");
    let id = imported["document_id"].as_str().unwrap();
    let proposal = root.join(imported["proposal"].as_str().unwrap());
    let proposal = proposal.as_path();
    assert_eq!(
        success(root, &["status", id, "--proposal"])["items"][0]["state"],
        "needs_record"
    );
    let (ok, required) = run(root, &["check", id, "--proposal", "--require-reviewed"]);
    assert!(!ok);
    assert_eq!(required["error"]["code"], "validation_failed");
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "Synthetic CLI test; no LLM formation performed.").unwrap();
    let record = [
        "record",
        id,
        "--model",
        "test",
        "--actor",
        "test",
        "--prompt",
        prompt.to_str().unwrap(),
    ];
    let compact = success(root, &record);
    let mut full_args = record.to_vec();
    full_args.push("--include-hashes");
    let full = success(root, &full_args);
    let evidence =
        document_fixture::read(&proposal.join("formation.json"), Some("formation")).unwrap();
    for key in ["content", "prompt_sha256"] {
        assert_eq!(evidence[key], full[key]);
    }
    assert_eq!(compact, omitted(full, &["content", "prompt_sha256"]));
    assert_eq!(
        success(root, &["status", id, "--proposal"])["items"][0]["state"],
        "ready_to_adopt"
    );
    let diff = success(root, &["diff", id, "--proposal", "--format", "json"]);
    assert_eq!(
        diff,
        success(
            root,
            &[
                "--include-hashes",
                "diff",
                id,
                "--proposal",
                "--format",
                "json"
            ]
        )
    );
    // A single comparison kind is named once in summary, not on every item.
    assert_eq!(diff["summary"].as_object().unwrap().len(), 1);
    assert!(diff["summary"]["current_to_proposal"].is_number());
    assert!(!diff["items"].as_array().unwrap().is_empty());
    assert!(diff["items"][0].get("comparison").is_none(), "{diff}");
    success(root, &["adopt", id]);

    // A hash-looking cell value is real content and must never be suppressed.
    let content = root.join(".arp/documents/book.xlsx/content/日本語.yml");
    let mut page = document_fixture::read(&content, None).unwrap();
    let cell = page.pointer_mut("/blocks/table-1/rows/r1/A").unwrap();
    *cell = json!("a".repeat(64));
    document_fixture::write(&content, &page).unwrap();
    assert_eq!(
        success(root, &["status", "book.xlsx"])["items"][0]["state"],
        "needs_review"
    );
    let review = success(root, &["review", "book.xlsx", "--reviewer", "test"]);
    let full = success(
        root,
        &[
            "review",
            "book.xlsx",
            "--reviewer",
            "test",
            "--include-hashes",
        ],
    );
    let evidence = document_fixture::read(
        &root.join(".arp/documents/book.xlsx/review.json"),
        Some("review"),
    )
    .unwrap();
    for key in ["content", "reading", "formation"] {
        assert_eq!(evidence[key], full[key]);
    }
    assert_eq!(review, omitted(full, &["content", "reading", "formation"]));
    for command in ["check", "status"] {
        let compact = success(root, &[command, "book.xlsx"]);
        let full = success(root, &[command, "book.xlsx", "--include-hashes"]);
        assert_eq!(compact["items"][0]["state"], "reviewed");
        assert_eq!(
            compact["items"][0],
            omitted(full["items"][0].clone(), &["content", "source_sha256"])
        );
    }
    let preview = success(root, &["export", "book.xlsx"]);
    let full = success(root, &["export", "book.xlsx", "--include-hashes"]);
    assert_eq!(preview, omitted(full, &["content", "source_sha256"]));
    assert_eq!(preview["items"][0]["value"]["after"], "a".repeat(64));
    let output = root.join(".arp/cache/export/result.xlsx");
    let exported = success(
        root,
        &[
            "export",
            "book.xlsx",
            "--out",
            output.to_str().unwrap(),
            "--no-render",
        ],
    );
    let report = document_fixture::read(&output.with_extension("xlsx.report.json"), None).unwrap();
    assert_eq!(exported["state"], "written");
    assert_eq!(
        exported["summary"]["changes"],
        report["changes"].as_array().unwrap().len()
    );
    assert!(
        exported.get("items").is_none(),
        "mutation returns counts and the saved report, not a page to replay"
    );
    assert_eq!(
        exported["report"],
        json!(output.with_extension("xlsx.report.json"))
    );
    for key in ["content", "source_sha256", "output_sha256"] {
        assert_eq!(report[key].as_str().unwrap().len(), 64);
        assert!(exported.get(key).is_none());
    }

    for args in [
        vec!["init"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Reviewed document",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(root)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    // Oversized cell values are explicitly omitted on stdout, intact in full/file output.
    page["blocks"]["table-1"]["rows"]["r1"]["A"] = json!("日本語\n".repeat(10_000));
    document_fixture::write(&content, &page).unwrap();
    let diff = success(root, &["diff", "book.xlsx"]);
    assert!(
        diff["items"][0]["omitted_fields"]
            .as_array()
            .unwrap()
            .contains(&json!("after"))
    );
    assert!(diff["items"][0].get("after").is_none());
    let full_diff = success(root, &["diff", "book.xlsx", "--full"]);
    assert_eq!(
        full_diff["comparisons"][0]["changes"][0]["after"],
        page["blocks"]["table-1"]["rows"]["r1"]["A"]
    );
    let diff_file = root.join("diff.json");
    let saved = success(
        root,
        &["diff", "book.xlsx", "--out", diff_file.to_str().unwrap()],
    );
    assert_eq!(saved["state"], "saved");
    assert_eq!(
        document_fixture::read(&diff_file, None).unwrap()["comparisons"],
        full_diff["comparisons"]
    );

    // Suppressing display metadata must not weaken source integrity checks.
    fs::write(
        root.join(".arp/documents/book.xlsx/extraction.json"),
        b"tampered",
    )
    .unwrap();
    for command in ["check", "status"] {
        let (ok, value) = run(root, &[command, "book.xlsx"]);
        assert!(!ok);
        assert_eq!(value["items"][0]["state"], "invalid");
        assert!(value["items"][0]["error"].is_string());
        let (ok, hidden) = run(root, &[command, "--limit", "1", "--offset", "999"]);
        assert!(!ok, "invalid items outside the page must fail validation");
        assert_eq!(hidden["ok"], false);
        assert!(hidden["summary"]["invalid"].as_u64().unwrap() > 0);
        assert!(hidden["items"].as_array().unwrap().is_empty());
    }
}

#[test]
fn mappings_store_only_entries_that_differ_from_the_extraction() {
    use arp4_cli::documents::Store;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    fs::write(root.join("docs/book.xlsx"), fixture(None, false)).unwrap();
    let store = Store::open(root).unwrap();
    let imported = store.import(&root.join("docs/book.xlsx")).unwrap();
    let proposal = std::path::PathBuf::from(imported["proposal"].as_str().unwrap());
    let path = proposal.join("mappings.yml");
    let mut stored = document_fixture::read(&path, Some("mappings")).unwrap();
    // No entry differs, and an empty list is not stored.
    assert!(stored.get("entries").is_none());
    let derived = store.inspect(&proposal, false).unwrap();
    let entries = derived.entries_json();
    assert!(entries.iter().any(|e| e["target"]["cell"] == "E1"));

    // Storing every derived entry, as earlier imports did, reads back the same.
    stored["entries"] = json!(entries);
    document_fixture::write(&path, &stored).unwrap();
    let again = store.inspect(&proposal, false).unwrap();
    assert_eq!(again.entries_json(), entries);
    assert_eq!(again.mappings, derived.mappings);

    // A stored entry replaces the derived one with its page, block and field in place.
    let index = entries
        .iter()
        .position(|e| e["block"] == "table-1" && e["target"]["cell"] == "E1")
        .unwrap();
    let mut pending = entries[index].clone();
    pending["writeback"] = json!("pending");
    stored["entries"] = json!([pending]);
    document_fixture::write(&path, &stored).unwrap();
    let replaced = store.inspect(&proposal, false).unwrap().entries_json();
    assert_eq!(replaced.len(), entries.len());
    assert_eq!(replaced[index]["writeback"], "pending");

    // An entry stored twice maps its block twice.
    let block = entries
        .iter()
        .find(|e| e["block"] == "table-1" && e["field"].is_null())
        .unwrap();
    stored["entries"] = json!([block, block]);
    document_fixture::write(&path, &stored).unwrap();
    let error = store.inspect(&proposal, false).err().unwrap();
    assert!(
        format!("{error:#}").contains("duplicate mapping"),
        "{error:#}"
    );
}

#[test]
fn import_excludes_values_hidden_by_a_merge_from_writeback() {
    use arp4_cli::documents::Store;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    // F1 holds a value although E1:F1 is merged, as generated workbooks often do.
    fs::write(root.join("docs/book.xlsx"), fixture(None, false)).unwrap();
    let store = Store::open(root).unwrap();
    let imported = store.import(&root.join("docs/book.xlsx")).unwrap();
    let proposal = std::path::PathBuf::from(imported["proposal"].as_str().unwrap());
    // mappings.yml stores only exceptions; inspection derives the per-cell entries.
    let entries = store.inspect(&proposal, false).unwrap().entries_json();
    let writeback = |cell: &str| {
        entries
            .iter()
            .find(|e| e["block"] == "table-1" && e["target"]["cell"] == cell)
            .unwrap()["writeback"]
            .clone()
    };
    assert_eq!(writeback("E1"), "cell");
    assert_eq!(writeback("F1"), "excluded");
    let content =
        document_fixture::read(&proposal.join("content/日本語.yml"), Some("content")).unwrap();
    assert_eq!(content["blocks"]["table-1"]["rows"]["r1"]["F"], 2);
}

#[test]
fn documents_accept_sheet_names_and_paths_with_surrounding_spaces() {
    use arp4_cli::documents::Store;
    use std::{fs, process::Command};

    for (name, file) in [
        (" 日本語", "docs/book.xlsx"),
        ("日本語 ", "docs/book.xlsx"),
        ("日本語", "docs/ book.xlsx"),
        ("日本語", "docs/ folder/book.xlsx"),
        ("日本語", "docs/sub/ book.xlsx"),
        ("日本語", "docs/sub/ folder/book.xlsx"),
    ] {
        let mut archive = ZipArchive::new(Cursor::new(fixture(None, false))).unwrap();
        let mut workbook = ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..archive.len() {
            let mut part = archive.by_index(i).unwrap();
            let mut body = String::new();
            part.read_to_string(&mut body).unwrap();
            if part.name().unwrap() == "xl/workbook.xml" {
                body = body.replace(r#"name="日本語""#, &format!(r#"name="{name}""#));
            }
            if part.name().unwrap() == "xl/worksheets/sheet1.xml" {
                body = body.replace(r#"<c r="F1"><v>2</v></c>"#, "");
            }
            workbook
                .start_file(part.name().unwrap(), SimpleFileOptions::default())
                .unwrap();
            workbook.write_all(body.as_bytes()).unwrap();
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        Store::init(root, "docs").unwrap();
        fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        fs::write(root.join(file), workbook.finish().unwrap().into_inner()).unwrap();
        fs::write(root.join("prompt.txt"), "fixture").unwrap();
        let run = |args: &[&str]| {
            let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
                .args(["documents", "--root"])
                .arg(root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{name:?} {file:?} {args:?}: {}",
                String::from_utf8_lossy(&output.stdout)
            );
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
        };
        let imported = run(&["import", file]);
        let id = imported["document_id"].as_str().unwrap();
        // Surrounding spaces of file and folder names are part of the ID.
        assert_eq!(id, file.strip_prefix("docs/").unwrap());
        let prompt = root.join("prompt.txt");
        let structure = root.join(format!(".arp/work/structure/{id}.yml"));
        let (prompt, structure_arg) = (prompt.to_str().unwrap(), structure.to_str().unwrap());
        run(&[
            "record", id, "--model", "fixture", "--actor", "fixture", "--prompt", prompt,
        ]);
        run(&["adopt", id]);
        assert!(
            root.join(".arp/documents")
                .join(id)
                .join("document.yml")
                .is_file()
        );
        run(&["structure-read", id, "--out", structure_arg]);
        run(&["structure-save", id, "--input", structure_arg]);
        // The managed view is removed once its corrections are saved.
        assert!(!structure.exists());
    }
}

#[test]
fn scalar_writeback_preserves_parts_and_invalidates_formula_cache() {
    for (cell, value) in [
        ("A1", json!("=literal & <text>\r\n日本語")),
        ("B1", json!(1.25)),
        ("B1", json!(null)),
        ("C1", json!(false)),
    ] {
        let book = Workbook::from_bytes(fixture(None, false)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("result.xlsx");
        book.patch(
            &out,
            &[json!({"sheet":"日本語", "cell":cell, "after":value})],
        )
        .unwrap();
        let mut zip = ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        assert_eq!(zip.comment(), b"preserve archive comment");
        let mut opaque = String::new();
        zip.by_name("custom/opaque.bin")
            .unwrap()
            .read_to_string(&mut opaque)
            .unwrap();
        assert_eq!(opaque, "opaque payload");
        let mut sheet = String::new();
        zip.by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut sheet)
            .unwrap();
        let xml = roxmltree::Document::parse(&sheet).unwrap();
        let formula = xml
            .descendants()
            .find(|n| n.attribute("r") == Some("D1"))
            .unwrap();
        assert_eq!(
            formula
                .children()
                .find(|n| n.tag_name().name() == "f")
                .unwrap()
                .text(),
            Some("B1*2")
        );
        assert!(!formula.children().any(|n| n.tag_name().name() == "v"));
        let reread = Workbook::open(&out).unwrap();
        let sheets = reread.sheet_values();
        let actual = sheets[0]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["address"] == cell);
        assert_eq!(
            actual
                .map(|c| &c["value"])
                .unwrap_or(&serde_json::Value::Null),
            &value
        );
        assert!(
            book.patch(&out, &[]).is_err(),
            "existing output must survive"
        );
    }
}

/// Japanese Excel saves its date formats as built-in IDs without a format code,
/// and a 1904 date system shifts every date serial; both reach the reader.
#[test]
fn japanese_builtin_date_formats_and_the_1904_date_system_are_reported() {
    let book = with_part(
        with_part(
            fixture(None, false),
            "xl/styles.xml",
            r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="31"/><xf numFmtId="58"/></cellXfs></styleSheet>"#,
        ),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" s="1"><v>45000</v></c><c r="B1" s="2"><v>45000</v></c></row></sheetData></worksheet>"#,
    );
    let formats: Vec<_> = Workbook::from_bytes(book.clone()).unwrap().sheet_values()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["number_format"].clone())
        .collect();
    assert_eq!(
        formats,
        [
            json!(r#"yyyy"年"m"月"d"日""#),
            json!(r#"[$-411]ggge"年"m"月"d"日""#)
        ]
    );
    let dated = with_part(
        book,
        "xl/workbook.xml",
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><workbookPr date1904="1"/><sheets><sheet name="日本語" sheetId="1" r:id="r1"/></sheets></workbook>"#,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dated.xlsx");
    std::fs::write(&path, dated).unwrap();
    let source = arp4_cli::document_source::Source::open(&path).unwrap();
    assert!(source.note().contains("1904年日付系"), "{}", source.note());
}

/// Cells Excel fills from an array formula, a spill or a data table look like
/// constants in the file, but Excel overwrites any value written there.
#[test]
fn cells_filled_by_array_formulas_and_data_tables_are_not_written_back() {
    let book = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><f t="array" ref="A1:A2">SEQUENCE(2)</f><v>1</v></c><c r="B1"><v>5</v></c><c r="C1"><f t="dataTable" ref="C1:C2" dt2D="0" dtr="0" r1="B1"/><v>7</v></c></row><row r="2"><c r="A2"><v>2</v></c><c r="C2"><v>8</v></c></row><row r="4"><c r="E4" t="inlineStr"><is><t>合計</t></is></c><c r="F4"><v>15</v></c></row></sheetData></worksheet>"#,
    );
    let book = with_part(
        book,
        "xl/worksheets/_rels/sheet1.xml.rels",
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="p1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#,
    );
    let book = with_part(
        book,
        "xl/pivotTables/pivotTable1.xml",
        r#"<pivotTableDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="P" cacheId="1"><location ref="E4:F4" firstHeaderRow="1" firstDataRow="1" firstDataCol="1"/></pivotTableDefinition>"#,
    );
    let workbook = Workbook::from_bytes(book.clone()).unwrap();
    assert_eq!(
        workbook.sheets[0]["computed"],
        json!([{"range":"A1:A2","kind":"array"},{"range":"C1:C2","kind":"data_table"},{"range":"E4:F4","kind":"pivot"}])
    );
    let dir = tempfile::tempdir().unwrap();
    for cell in ["A2", "C2", "F4"] {
        let error = workbook
            .patch(
                &dir.path().join("out.xlsx"),
                &[json!({"sheet":"日本語","cell":cell,"after":9})],
            )
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!("日本語!{cell} is filled by")),
            "{error}"
        );
    }
    let error = export_book_edit(book, |blocks, _| {
        blocks["table-1"]["rows"]["r2"]["A"] = json!(9);
    })
    .unwrap_err();
    assert!(
        error.contains("日本語!A2 is not written back (配列数式"),
        "{error}"
    );
}

/// Recalculation is requested without dropping the workbook's own settings,
/// such as iteration for an intended circular reference or manual mode.
#[test]
fn recalculation_request_keeps_workbook_calculation_settings() {
    let book = with_part(
        fixture(None, false),
        "xl/workbook.xml",
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="日本語" sheetId="1" r:id="r1"/></sheets><calcPr calcId="191029" calcMode="manual" iterate="1" iterateCount="50" fullPrecision="0"/></workbook>"#,
    );
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("result.xlsx");
    Workbook::from_bytes(book)
        .unwrap()
        .patch(&out, &[json!({"sheet":"日本語", "cell":"B1", "after":5})])
        .unwrap();
    let mut workbook = String::new();
    ZipArchive::new(std::fs::File::open(&out).unwrap())
        .unwrap()
        .by_name("xl/workbook.xml")
        .unwrap()
        .read_to_string(&mut workbook)
        .unwrap();
    assert!(
        workbook.contains(r#"<calcPr calcId="191029" calcMode="manual" iterate="1" iterateCount="50" fullPrecision="0" fullCalcOnLoad="1"/>"#),
        "{workbook}"
    );
}

/// Excel writes the carriage return of a pasted line break as `_x000D_` and a
/// literal `_x0041_` as `_x005F_x0041_`; both read as the text Excel shows.
#[test]
fn excel_string_escapes_are_decoded_on_import_and_written_for_literal_text() {
    let book = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>行1_x000D_
行2</t></is></c><c r="B1" t="inlineStr"><is><t>ID_x005F_x0041_</t></is></c></row></sheetData></worksheet>"#,
    );
    let book = Workbook::from_bytes(book).unwrap();
    let values: Vec<_> = book.sheet_values()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].clone())
        .collect();
    assert_eq!(values, [json!("行1\r\n行2"), json!("ID_x0041_")]);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("result.xlsx");
    book.patch(
        &out,
        &[json!({"sheet":"日本語", "cell":"A1", "after":"a_x0042_b"})],
    )
    .unwrap();
    let mut sheet = String::new();
    ZipArchive::new(std::fs::File::open(&out).unwrap())
        .unwrap()
        .by_name("xl/worksheets/sheet1.xml")
        .unwrap()
        .read_to_string(&mut sheet)
        .unwrap();
    assert!(sheet.contains("a_x005F_x0042_b"), "{sheet}");
    let reread = Workbook::open(&out).unwrap();
    assert_eq!(
        reread.sheet_values()[0]["cells"][0]["value"],
        json!("a_x0042_b")
    );
}

#[test]
fn macro_chart_and_dialog_sheets_are_skipped_and_form_controls_extracted_once() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const MS_REL: &str = "http://schemas.microsoft.com/office/2006/relationships";
    let workbook = format!(
        r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Macro1" sheetId="1" r:id="m"/><sheet name="データ" sheetId="2" r:id="w"/><sheet name="Chart1" sheetId="3" r:id="c"/><sheet name="Dialog1" sheetId="4" r:id="d"/></sheets></workbook>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="m" Type="{MS_REL}/xlMacrosheet" Target="macrosheets/sheet1.xml"/><Relationship Id="w" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="c" Type="{REL}/chartsheet" Target="chartsheets/sheet1.xml"/><Relationship Id="d" Type="{REL}/dialogsheet" Target="dialogsheets/sheet1.xml"/></Relationships>"#
    );
    let worksheet = format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1"><v>25</v></c></row></sheetData><drawing r:id="dr"/></worksheet>"#
    );
    let sheet_rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="dr" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
    );
    // Excel stores form control buttons as mc:AlternateContent with an empty Fallback.
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main" Requires="a14"><xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="1025" name="Button 1"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/><xdr:txBody><a:p><a:r><a:t>Run</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></mc:Choice><mc:Fallback/></mc:AlternateContent></xdr:wsDr>"#;
    let macro_sheet = r#"<xm:macrosheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><sheetData><row r="1"><c r="A1"><f>RETURN()</f></c></row></sheetData></xm:macrosheet>"#;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in [
        ("xl/workbook.xml", workbook.as_str()),
        ("xl/_rels/workbook.xml.rels", rels.as_str()),
        ("xl/worksheets/sheet1.xml", worksheet.as_str()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_str()),
        ("xl/drawings/drawing1.xml", drawing),
        ("xl/macrosheets/sheet1.xml", macro_sheet),
        (
            "xl/chartsheets/sheet1.xml",
            r#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
        ),
        (
            "xl/dialogsheets/sheet1.xml",
            r#"<dialogsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
        ),
        ("xl/vbaProject.bin", "opaque VBA project"),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    let book = Workbook::from_bytes(zip.finish().unwrap().into_inner()).unwrap();
    assert_eq!(book.sheets.len(), 1);
    assert_eq!(book.sheets[0]["name"], "データ");
    assert_eq!(
        json!(book.skipped_sheets),
        json!([{"name":"Macro1","kind":"macrosheet"},{"name":"Chart1","kind":"chartsheet"},{"name":"Dialog1","kind":"dialogsheet"}])
    );
    let drawings = book.sheets[0]["drawings"].as_array().unwrap();
    assert_eq!(drawings.len(), 1);
    assert_eq!(drawings[0]["name"], "Button 1");
    assert_eq!(drawings[0]["text"], "Run");
    assert_eq!(drawings[0]["anchor"]["kind"], "twoCellAnchor");
    assert_eq!(drawings[0]["anchor"]["from"]["row"], 2);

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("result.xlsm");
    book.patch(&out, &[json!({"sheet":"データ", "cell":"A1", "after":30})])
        .unwrap();
    let mut written = ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
    for name in [
        "xl/macrosheets/sheet1.xml",
        "xl/chartsheets/sheet1.xml",
        "xl/dialogsheets/sheet1.xml",
        "xl/drawings/drawing1.xml",
        "xl/vbaProject.bin",
    ] {
        let mut bytes = Vec::new();
        written
            .by_name(name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, book.parts[name], "{name} must be preserved");
    }
    let reread = Workbook::open(&out).unwrap();
    assert_eq!(reread.sheet_values()[0]["cells"][0]["value"], json!(30));
    assert_eq!(reread.skipped_sheets, book.skipped_sheets);
}

/// Mirrors how Excel saves form controls, a macro-assigned shape, notes and a
/// threaded comment with its placeholder note.
#[test]
fn control_settings_macros_and_comments_are_extracted() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
    const THREADED: &str =
        "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
    let control = |shape: u32, id: &str, name: &str, assigned: &str| {
        format!(
            r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice Requires="x14"><control shapeId="{shape}" r:id="{id}" name="{name}"><controlPr defaultSize="0"{assigned}/></control></mc:Choice><mc:Fallback><control shapeId="{shape}" r:id="{id}" name="{name}"/></mc:Fallback></mc:AlternateContent>"#
        )
    };
    let worksheet = format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><drawing r:id="d"/><controls>{}{}{}</controls></worksheet>"#,
        control(1025, "p1", "Button 1", r#" macro="RunTotals""#),
        control(1026, "p2", "Drop Down 2", ""),
        control(1027, "ax", "CommandButton1", "")
    );
    let shape = |id: u32, name: &str, assigned: &str| {
        format!(
            r#"<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:row>1</xdr:row></xdr:from><xdr:to><xdr:col>2</xdr:col><xdr:row>2</xdr:row></xdr:to><xdr:sp macro="{assigned}" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="{name}"/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>"#
        )
    };
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{}{}{}{}</xdr:wsDr>"#,
        shape(1025, "Button 1", ""),
        shape(1026, "Drop Down 2", ""),
        shape(1027, "CommandButton1", ""),
        shape(5, "Rectangle 5", "[0]!ShowForm")
    );
    let sheet_rels = format!(
        r#"<Relationships xmlns="{PKG}"><Relationship Id="d" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/><Relationship Id="p1" Type="{REL}/ctrlProp" Target="../ctrlProps/ctrlProp1.xml"/><Relationship Id="p2" Type="{REL}/ctrlProp" Target="../ctrlProps/ctrlProp2.xml"/><Relationship Id="ax" Type="{REL}/control" Target="../activeX/activeX1.xml"/><Relationship Id="n" Type="{REL}/comments" Target="../comments1.xml"/><Relationship Id="t" Type="http://schemas.microsoft.com/office/2017/10/relationships/threadedComment" Target="../threadedComments/threadedComment1.xml"/></Relationships>"#
    );
    let notes = format!(
        r#"<comments xmlns="{MAIN}"><authors><author>担当者</author><author>tc={{T1}}</author></authors><commentList><comment ref="B5" authorId="0"><text><r><rPr><b/></rPr><t>担当者:</t></r><r><t xml:space="preserve">
入力は半角</t></r></text></comment><comment ref="C2" authorId="1"><text><t>[Threaded comment] placeholder</t></text></comment></commentList></comments>"#
    );
    let threads = format!(
        r#"<ThreadedComments xmlns="{THREADED}"><threadedComment ref="C2" personId="{{P1}}" id="{{T1}}"><text>確認してください</text></threadedComment><threadedComment ref="C2" personId="{{P2}}" id="{{T2}}" parentId="{{T1}}"><text>確認済み</text></threadedComment></ThreadedComments>"#
    );
    let workbook_rels = format!(
        r#"<Relationships xmlns="{PKG}"><Relationship Id="r1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="p" Type="http://schemas.microsoft.com/office/2017/10/relationships/person" Target="persons/person.xml"/></Relationships>"#
    );
    let persons = format!(
        r#"<personList xmlns="{THREADED}"><person displayName="山田" id="{{P1}}"/></personList>"#
    );
    let mut package = fixture(None, false);
    for (name, content) in [
        ("xl/_rels/workbook.xml.rels", workbook_rels),
        ("xl/worksheets/sheet1.xml", worksheet),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
        ("xl/drawings/drawing1.xml", drawing),
        (
            "xl/ctrlProps/ctrlProp1.xml",
            format!(r#"<formControlPr xmlns="{X14}" objectType="Button" lockText="1"/>"#),
        ),
        (
            "xl/ctrlProps/ctrlProp2.xml",
            format!(
                r#"<formControlPr xmlns="{X14}" objectType="Drop" fmlaLink="$C$2" fmlaRange="$A$2:$A$3" sel="0"/>"#
            ),
        ),
        (
            "xl/activeX/activeX1.xml",
            r#"<ax:ocx xmlns:ax="http://schemas.microsoft.com/office/2006/activeX" ax:classid="{D7053240-CE69-11CD-A777-00DD01143C57}"/>"#.to_owned(),
        ),
        ("xl/comments1.xml", notes),
        ("xl/threadedComments/threadedComment1.xml", threads),
        ("xl/persons/person.xml", persons),
    ] {
        package = with_part(package, name, &content);
    }
    let book = Workbook::from_bytes(package).unwrap();
    let sheet = &book.sheets[0];
    let drawings: Vec<_> = sheet["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["name"].clone(), d["macro"].clone(), d["control"].clone()))
        .collect();
    assert_eq!(
        drawings,
        [
            (
                json!("Button 1"),
                json!("RunTotals"),
                json!({"kind":"Button","linked_cell":null,"list_range":null,"checked":null})
            ),
            (
                json!("Drop Down 2"),
                json!(null),
                json!({"kind":"Drop","linked_cell":"$C$2","list_range":"$A$2:$A$3","checked":null})
            ),
            (
                json!("CommandButton1"),
                json!(null),
                json!({"kind":"ActiveX","linked_cell":null,"list_range":null,"checked":null})
            ),
            (json!("Rectangle 5"), json!("[0]!ShowForm"), json!(null)),
        ]
    );
    assert_eq!(
        sheet["comments"],
        json!([
            {"address":"B5","kind":"note","author":"担当者","text":"担当者:\n入力は半角"},
            {"address":"C2","kind":"thread","author":"山田","text":"確認してください"},
            {"address":"C2","kind":"reply","author":null,"text":"確認済み"}
        ])
    );
}

#[test]
fn unknown_sheet_relationship_type_is_rejected() {
    let rel = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://example.invalid/unknownSheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let error = Workbook::from_bytes(with_part(
        fixture(None, false),
        "xl/_rels/workbook.xml.rels",
        rel,
    ))
    .err()
    .unwrap();
    assert!(
        error
            .to_string()
            .contains("unsupported sheet relationship type"),
        "{error}"
    );
}

#[test]
fn phonetic_guides_are_not_part_of_cell_text() {
    let shared = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>漢字</t><rPh sb="0" eb="2"><t>カンジ</t></rPh><phoneticPr fontId="1"/></si><si><r><t>東</t></r><r><t>京</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si></sst>"#;
    let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="inlineStr"><is><t>大阪</t><rPh sb="0" eb="2"><t>オオサカ</t></rPh></is></c></row></sheetData></worksheet>"#;
    let package = with_part(
        with_part(fixture(None, false), "xl/sharedStrings.xml", shared),
        "xl/worksheets/sheet1.xml",
        sheet,
    );
    let book = Workbook::from_bytes(package).unwrap();
    let values: Vec<_> = book.sheet_values()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].clone())
        .collect();
    assert_eq!(values, [json!("漢字"), json!("東京"), json!("大阪")]);
}

#[test]
fn shared_formula_members_show_the_formula_excel_derives() {
    let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1"><c r="A1"><v>1</v></c><c r="B1"><f t="shared" ref="B1:C3" si="0">A1*$A$1+SUM(A$1:A1)</f><v>2</v></c><c r="C1"><f t="shared" si="0"/><v>0</v></c></row>
        <row r="3"><c r="B3"><f t="shared" si="0"/><v>0</v></c><c r="D3"><f t="array" ref="D3">A1</f><v>1</v></c></row>
        </sheetData></worksheet>"#;
    let book = Workbook::from_bytes(with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        sheet,
    ))
    .unwrap();
    let formulas: BTreeMap<_, _> = book.sheet_values()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["type"] == "formula")
        .map(|c| {
            (
                c["address"].as_str().unwrap().to_owned(),
                c["formula"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(formulas["B1"], "A1*$A$1+SUM(A$1:A1)");
    assert_eq!(formulas["C1"], "B1*$A$1+SUM(B$1:B1)");
    assert_eq!(formulas["B3"], "A3*$A$1+SUM(A$1:A3)");
    assert_eq!(formulas["D3"], "A1");

    let missing = sheet.replace(
        r#" ref="B1:C3" si="0">A1*$A$1+SUM(A$1:A1)</f>"#,
        r#" si="9"/>"#,
    );
    let error = Workbook::from_bytes(with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        &missing,
    ))
    .err()
    .unwrap();
    assert!(
        error.to_string().contains("shared formula master missing"),
        "{error}"
    );
}

#[test]
fn strict_workbook_is_rejected_with_resave_guidance() {
    let workbook = r#"<workbook xmlns="http://purl.oclc.org/ooxml/spreadsheetml/main"/>"#;
    let error = Workbook::from_bytes(with_part(fixture(None, false), "xl/workbook.xml", workbook))
        .err()
        .unwrap();
    assert!(error.to_string().contains("Strict Open XML"), "{error}");
}

#[test]
fn excel_templates_open_as_workbooks() {
    let dir = tempfile::tempdir().unwrap();
    for extension in ["xltx", "xltm"] {
        let path = dir.path().join(format!("template.{extension}"));
        std::fs::write(&path, fixture(None, false)).unwrap();
        let source = arp4_cli::document_source::Source::open(&path).unwrap();
        assert_eq!(source.sheets()[0]["name"], "日本語", "{extension}");
        assert_eq!(source.parser(), "cells/1");
    }
}

#[test]
fn structural_edits_are_rejected_when_other_parts_hold_cell_positions() {
    let insert_row = [
        json!({"id":"rows","sheet":"日本語","reason":"add row","kind":"insert_rows","at":2,"count":1}),
    ];
    let value_edit = [json!({"sheet":"日本語","cell":"B1","after":30})];
    let sheet_with = |element: &str| {
        format!(
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetData><row r="1"><c r="B1"><v>10</v></c></row></sheetData>{element}</worksheet>"#
        )
    };
    let blocked = [
        (
            fixture(Some(("xl/vbaProject.bin", "opaque VBA project")), false),
            "VBA project",
        ),
        (
            with_part(
                fixture(None, false),
                "xl/activeX/activeX1.xml",
                &sheet_with(""),
            ),
            "ActiveX controls",
        ),
    ];
    for (package, reason) in blocked {
        let book = Workbook::from_bytes(package).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("result.xlsx");
        let error = book
            .patch_with_operations(&out, &insert_row, &[])
            .unwrap_err()
            .to_string();
        assert!(error.contains(reason), "{error}");
        assert!(!out.exists());
        // Value edits keep every cell position and stay available.
        book.patch(&out, &value_edit).unwrap();
    }

    // Accepting that the VBA code keeps its addresses lets the rows move, and
    // leaves the refusals for other parts in place.
    let accepted = [
        json!({"id":"rows","sheet":"日本語","reason":"add row","kind":"insert_rows","at":2,"count":1,"vba_unchanged":true}),
    ];
    let with_vba = fixture(Some(("xl/vbaProject.bin", "opaque VBA project")), false);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("result.xlsm");
    Workbook::from_bytes(with_vba.clone())
        .unwrap()
        .patch_with_operations(&out, &accepted, &[])
        .unwrap();
    assert_eq!(
        package_part(&std::fs::read(&out).unwrap(), "xl/vbaProject.bin"),
        "opaque VBA project"
    );
    let error = Workbook::from_bytes(with_part(
        with_vba,
        "xl/activeX/activeX1.xml",
        &sheet_with(""),
    ))
    .unwrap()
    .patch_with_operations(&dir.path().join("other.xlsm"), &accepted, &[])
    .unwrap_err()
    .to_string();
    assert!(error.contains("ActiveX controls"), "{error}");
}

/// A workbook whose other parts hold cell positions of sheet `Data`:
/// shared formulas, another sheet's formulas, defined names, a table with a
/// calculated column, conditional formatting, validation, hyperlinks, a
/// filter, merges, column widths, a chart, a pivot source and a calcChain.
fn dependent_parts_fixture() -> Vec<u8> {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let data = format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><dimension ref="A1:H8"/><cols><col min="2" max="2" width="20" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>h</t></is></c><c r="D1"><f>SUM(B2:B5)</f><v>14</v></c><c r="G1" t="inlineStr"><is><t>G</t></is></c><c r="H1" t="inlineStr"><is><t>H</t></is></c></row><row r="2"><c r="B2"><v>2</v></c><c r="C2"><f t="shared" ref="C2:C5" si="0">B2*2</f><v>4</v></c><c r="G2"><v>1</v></c><c r="H2"><f>Tbl[[#This Row],[G]]*2</f><v>2</v></c></row><row r="3"><c r="B3"><v>3</v></c><c r="C3"><f t="shared" si="0"/><v>6</v></c><c r="G3"><v>2</v></c><c r="H3"><f>Tbl[[#This Row],[G]]*2</f><v>4</v></c></row><row r="4"><c r="B4"><v>4</v></c><c r="C4"><f t="shared" si="0"/><v>8</v></c><c r="G4"><v>3</v></c><c r="H4"><f>Tbl[[#This Row],[G]]*2</f><v>6</v></c></row><row r="5"><c r="B5"><v>5</v></c><c r="C5"><f t="shared" si="0"/><v>10</v></c><c r="G5"><v>4</v></c><c r="H5"><f>Tbl[[#This Row],[G]]*2</f><v>8</v></c></row><row r="7"><c r="B7"><v>7</v></c></row></sheetData><autoFilter ref="A1:B5"><filterColumn colId="1"><filters><filter val="3"/></filters></filterColumn></autoFilter><mergeCells count="1"><mergeCell ref="B7:C8"/></mergeCells><conditionalFormatting sqref="B2:B5"><cfRule type="expression" priority="1"><formula>$B2&gt;1</formula></cfRule></conditionalFormatting><dataValidations count="1"><dataValidation type="whole" sqref="E2:E5"><formula1>$B2</formula1></dataValidation></dataValidations><hyperlinks><hyperlink ref="F3" location="Data!A1"/></hyperlinks><tableParts count="1"><tablePart r:id="t1"/></tableParts></worksheet>"#
    );
    let other = format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><f>SUM(Data!B2:B5)</f></c><c r="B1"><f t="shared" ref="B1:B3" si="0">Data!B2+1</f></c></row><row r="2"><c r="A2"><f>Data!B4&amp;"Data!B4"</f></c><c r="B2"><f t="shared" si="0"/></c></row><row r="3"><c r="B3"><f t="shared" si="0"/></c></row></sheetData></worksheet>"#
    );
    let parts = [
        ("[Content_Types].xml".to_owned(), r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/></Types>"#.to_owned()),
        ("xl/workbook.xml".to_owned(), format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Data" sheetId="1" r:id="s1"/><sheet name="Other" sheetId="2" r:id="s2"/></sheets><definedNames><definedName name="_xlnm.Print_Titles" localSheetId="0">Data!$1:$1</definedName><definedName name="Qty">Data!$B$2:$B$5</definedName></definedNames></workbook>"#)),
        ("xl/_rels/workbook.xml.rels".to_owned(), format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="s1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="s2" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="c" Type="{REL}/calcChain" Target="calcChain.xml"/></Relationships>"#)),
        ("xl/calcChain.xml".to_owned(), format!(r#"<calcChain xmlns="{MAIN}"><c r="D1" i="1"/></calcChain>"#)),
        ("xl/worksheets/sheet1.xml".to_owned(), data),
        ("xl/worksheets/_rels/sheet1.xml.rels".to_owned(), format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="t1" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#)),
        ("xl/worksheets/sheet2.xml".to_owned(), other),
        ("xl/tables/table1.xml".to_owned(), format!(r#"<table xmlns="{MAIN}" id="1" name="Tbl" displayName="Tbl" ref="G1:H5"><autoFilter ref="G1:H5"/><tableColumns count="2"><tableColumn id="1" name="G"/><tableColumn id="2" name="H"><calculatedColumnFormula>Tbl[[#This Row],[G]]*2</calculatedColumnFormula></tableColumn></tableColumns></table>"#)),
        ("xl/charts/chart1.xml".to_owned(), r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:barChart><c:ser><c:val><c:numRef><c:f>Data!$B$2:$B$5</c:f></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#.to_owned()),
        ("xl/pivotCache/pivotCacheDefinition1.xml".to_owned(), format!(r#"<pivotCacheDefinition xmlns="{MAIN}"><cacheSource type="worksheet"><worksheetSource ref="A1:B5" sheet="Data"/></cacheSource></pivotCacheDefinition>"#)),
    ];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn package_part(package: &[u8], name: &str) -> String {
    let mut text = String::new();
    ZipArchive::new(Cursor::new(package))
        .unwrap()
        .by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// Page breaks, data bar thresholds, data tables, another sheet's table
/// formulas and shape text links hold cell positions of `Data` too.
#[test]
fn row_insertion_moves_breaks_thresholds_data_tables_and_links_on_other_sheets() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let book = dependent_parts_fixture();
    let data = package_part(&book, "xl/worksheets/sheet1.xml")
        .replace(
            r#"<row r="7"><c r="B7"><v>7</v></c></row>"#,
            r#"<row r="7"><c r="B7"><v>7</v></c><c r="E7"><f t="dataTable" ref="E7:E8" dt2D="0" dtr="0" r1="B3"/><v>1</v></c></row><row r="8"><c r="E8"><v>2</v></c></row>"#,
        )
        .replace(
            "</conditionalFormatting>",
            r#"</conditionalFormatting><conditionalFormatting sqref="C2:C5"><cfRule type="dataBar" priority="2"><dataBar><cfvo type="num" val="$B$3"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar></cfRule></conditionalFormatting>"#,
        )
        .replace(
            "</hyperlinks>",
            r#"</hyperlinks><rowBreaks count="2" manualBreakCount="2"><brk id="4" max="16383" man="1"/><brk id="2" max="16383" man="1"/></rowBreaks>"#,
        );
    let other = package_part(&book, "xl/worksheets/sheet2.xml")
        .replace(
            &format!(r#"<worksheet xmlns="{MAIN}">"#),
            &format!(r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}">"#),
        )
        .replace(
            "</sheetData>",
            r#"</sheetData><drawing r:id="d1"/><tableParts count="1"><tablePart r:id="t2"/></tableParts>"#,
        );
    let source = data.clone();
    let mut book = with_part(book, "xl/worksheets/sheet1.xml", &data);
    for (name, content) in [
        ("xl/worksheets/sheet2.xml".to_owned(), other),
        ("xl/worksheets/_rels/sheet2.xml.rels".to_owned(), format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="d1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/><Relationship Id="t2" Type="{REL}/table" Target="../tables/table2.xml"/></Relationships>"#)),
        ("xl/drawings/drawing1.xml".to_owned(), r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:twoCellAnchor><xdr:from><xdr:col>5</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>7</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>7</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp macro="" textlink="Data!$B$4"><xdr:nvSpPr><xdr:cNvPr id="2" name="Link"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#.to_owned()),
        ("xl/tables/table2.xml".to_owned(), format!(r#"<table xmlns="{MAIN}" id="2" name="Side" displayName="Side" ref="D5:E7"><tableColumns count="2"><tableColumn id="1" name="K"/><tableColumn id="2" name="V"><calculatedColumnFormula>Data!$B$3*2</calculatedColumnFormula></tableColumn></tableColumns></table>"#)),
    ] {
        book = with_part(book, &name, &content);
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("result.xlsx");
    Workbook::from_bytes(book)
        .unwrap()
        .patch_with_operations(
            &out,
            &[json!({"id":"r","sheet":"Data","reason":"row","kind":"insert_rows","at":3,"count":1})],
            &[],
        )
        .unwrap();
    let parts = read_parts(&out);
    let data = &parts["xl/worksheets/sheet1.xml"];
    assert!(
        data.contains(r#"<rowBreaks count="2" manualBreakCount="2"><brk id="5" max="16383" man="1"/><brk id="3" max="16383" man="1"/></rowBreaks>"#),
        "{data}"
    );
    assert!(data.contains(r#"<cfvo type="num" val="$B$4"/>"#), "{data}");
    assert!(
        data.contains(r#"<f t="dataTable" ref="E8:E9" dt2D="0" dtr="0" r1="B4"/>"#),
        "{data}"
    );
    assert!(
        parts["xl/tables/table2.xml"]
            .contains("<calculatedColumnFormula>Data!$B$4*2</calculatedColumnFormula>")
    );
    assert!(parts["xl/drawings/drawing1.xml"].contains(r#"textlink="Data!$B$5""#));

    // Deleting the row that starts a page removes its break; deleting a data
    // table's input cell is refused.
    let delete =
        [json!({"id":"r","sheet":"Data","reason":"row","kind":"delete_rows","at":3,"count":1})];
    let error = Workbook::from_bytes(with_part(
        dependent_parts_fixture(),
        "xl/worksheets/sheet1.xml",
        &source,
    ))
    .unwrap()
    .patch_with_operations(&dir.path().join("refused.xlsx"), &delete, &[])
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("would delete input cell Data!B3 of a data table"),
        "{error}"
    );
    let without_table = source.replace(
        r#"<f t="dataTable" ref="E7:E8" dt2D="0" dtr="0" r1="B3"/>"#,
        "",
    );
    let out = dir.path().join("deleted.xlsx");
    Workbook::from_bytes(with_part(
        dependent_parts_fixture(),
        "xl/worksheets/sheet1.xml",
        &without_table,
    ))
    .unwrap()
    .patch_with_operations(&out, &delete, &[])
    .unwrap();
    let data = &read_parts(&out)["xl/worksheets/sheet1.xml"];
    assert!(
        data.contains(r#"<rowBreaks count="1" manualBreakCount="1"><brk id="3" max="16383" man="1"/></rowBreaks>"#),
        "{data}"
    );
}

/// A form control on another sheet keeps its linked cell in parts ARP does not
/// rewrite, so row/column changes to the linked sheet are refused.
#[test]
fn form_control_links_on_other_sheets_follow_moved_cells() {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    for (link, moved) in [
        ("Data!$B$4", "Data!$B$5"),
        ("'Data'!$B$4:$B$6", "'Data'!$B$5:$B$7"),
        ("Other!$A$4", "Other!$A$4"),
        ("MyData!$A$4", "MyData!$A$4"),
    ] {
        let book = with_part(
            with_part(
                dependent_parts_fixture(),
                "xl/worksheets/_rels/sheet2.xml.rels",
                &format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="c1" Type="{REL}/ctrlProp" Target="../ctrlProps/ctrlProp1.xml"/></Relationships>"#
                ),
            ),
            "xl/ctrlProps/ctrlProp1.xml",
            &format!(
                r#"<formControlPr xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" objectType="List" fmlaLink="{link}" fmlaRange="{link}"/>"#
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.xlsx");
        Workbook::from_bytes(book)
            .unwrap()
            .patch_with_operations(
                &out,
                &[json!({"id":"r","sheet":"Data","reason":"row","kind":"insert_rows","at":3,"count":1})],
                &[],
            )
            .unwrap();
        let control = &read_parts(&out)["xl/ctrlProps/ctrlProp1.xml"];
        let expected = moved.replace('\'', "&apos;");
        assert!(
            control.contains(&format!(r#"fmlaLink="{expected}" fmlaRange="{expected}""#)),
            "{link}: {control}"
        );
    }
}

fn read_parts(path: &std::path::Path) -> BTreeMap<String, String> {
    let mut archive = ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut entry = archive.by_index(i).unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            (entry.name().unwrap().into_owned(), text)
        })
        .collect()
}

/// Formula text of each cell with a formula, by address.
fn formulas(sheet: &str) -> BTreeMap<String, String> {
    let doc = roxmltree::Document::parse(sheet).unwrap();
    doc.descendants()
        .filter(|n| n.tag_name().name() == "c")
        .filter_map(|c| {
            let f = c.children().find(|n| n.tag_name().name() == "f")?;
            Some((
                c.attribute("r")?.to_owned(),
                f.text().unwrap_or("").to_owned(),
            ))
        })
        .collect()
}

fn apply(operation: serde_json::Value) -> BTreeMap<String, String> {
    apply_and_reread(operation).0
}

fn apply_and_reread(operation: serde_json::Value) -> (BTreeMap<String, String>, Workbook) {
    let book = Workbook::from_bytes(dependent_parts_fixture()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("result.xlsx");
    book.patch_with_operations(&out, &[operation], &[]).unwrap();
    (read_parts(&out), Workbook::open(&out).unwrap())
}

// Expected values follow Excel's own Insert/Delete, verified against Excel
// with generated workbooks (tables, pivots, charts, validation, sparklines).
#[test]
fn row_insertion_moves_every_dependent_reference_like_excel() {
    let parts = apply(
        json!({"id":"r","sheet":"Data","reason":"row","kind":"insert_rows","at":3,"count":1}),
    );
    let data = &parts["xl/worksheets/sheet1.xml"];
    let cells = formulas(data);
    // Shared formulas are expanded because rows moved between their cells.
    assert_eq!(cells["C2"], "B2*2");
    assert_eq!(cells["C4"], "B4*2");
    assert_eq!(cells["C6"], "B6*2");
    assert!(!data.contains("t=\"shared\""));
    assert_eq!(cells["D1"], "SUM(B2:B6)");
    // The inserted table row receives the calculated-column formula.
    assert_eq!(cells["H3"], "Tbl[[#This Row],[G]]*2");
    assert!(!cells.contains_key("C3"));
    for expected in [
        r#"<autoFilter ref="A1:B6">"#,
        r#"<mergeCell ref="B8:C9"/>"#,
        r#"<conditionalFormatting sqref="B2:B6">"#,
        r#"<dataValidation type="whole" sqref="E2:E6">"#,
        r#"<hyperlink ref="F4" location="Data!A1"/>"#,
        r#"<dimension ref="A1:H9"/>"#,
        r#"<col min="2" max="2" width="20" customWidth="1"/>"#,
    ] {
        assert!(data.contains(expected), "missing {expected} in {data}");
    }
    // Formulas on other sheets, including shared ones, follow the cells;
    // string literals stay as written.
    let other = formulas(&parts["xl/worksheets/sheet2.xml"]);
    assert_eq!(other["A1"], "SUM(Data!B2:B6)");
    assert_eq!(other["A2"], r#"Data!B5&"Data!B4""#);
    assert_eq!(other["B1"], "Data!B2+1");
    assert_eq!(other["B2"], "Data!B4+1");
    assert_eq!(other["B3"], "Data!B5+1");
    let workbook = &parts["xl/workbook.xml"];
    assert!(workbook.contains(">Data!$B$2:$B$6</definedName>"));
    assert!(workbook.contains(">Data!$1:$1</definedName>"));
    assert!(parts["xl/tables/table1.xml"].contains(r#"ref="G1:H6""#));
    assert!(parts["xl/charts/chart1.xml"].contains("<c:f>Data!$B$2:$B$6</c:f>"));
    assert!(parts["xl/pivotCache/pivotCacheDefinition1.xml"].contains(r#"ref="A1:B6""#));
    // The stale calculation chain is dropped with its relationship and type.
    assert!(!parts.contains_key("xl/calcChain.xml"));
    assert!(!parts["xl/_rels/workbook.xml.rels"].contains("calcChain"));
    assert!(!parts["[Content_Types].xml"].contains("calcChain"));
}

#[test]
fn column_deletion_shrinks_ranges_and_turns_lost_references_into_ref_errors() {
    let parts = apply(
        json!({"id":"c","sheet":"Data","reason":"column","kind":"delete_columns","at":2,"count":1}),
    );
    let data = &parts["xl/worksheets/sheet1.xml"];
    let cells = formulas(data);
    assert_eq!(cells["B2"], "#REF!*2");
    assert_eq!(cells["C1"], "SUM(#REF!)");
    // Fully deleted ranges disappear; partly deleted ones shrink.
    assert!(!data.contains("conditionalFormatting"));
    assert!(!data.contains("<cols>"));
    assert!(data.contains(r#"<mergeCell ref="B7:B8"/>"#), "{data}");
    assert!(data.contains(r#"<autoFilter ref="A1:A5">"#), "{data}");
    assert!(!data.contains("filterColumn"), "{data}");
    assert!(
        data.contains(r#"<dataValidation type="whole" sqref="D2:D5"><formula1>#REF!</formula1>"#),
        "{data}"
    );
    assert!(parts["xl/tables/table1.xml"].contains(r#"ref="F1:G5""#));
    assert_eq!(
        formulas(&parts["xl/worksheets/sheet2.xml"])["A1"],
        "SUM(Data!#REF!)"
    );
}

/// A table header is also the column name in `tableN.xml` and in structured
/// references, so writing the cell alone would leave Excel to repair the table.
/// The header of a column ARP inserts is still written as its new name.
#[test]
fn table_header_edits_rename_columns_and_their_structured_references() {
    let book = Workbook::from_bytes(dependent_parts_fixture()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let insert_row =
        json!({"id":"r","sheet":"Data","reason":"row","kind":"insert_rows","at":7,"count":1});
    let insert_column =
        json!({"id":"c","sheet":"Data","reason":"column","kind":"insert_columns","at":1,"count":1});
    // The header of column G sits at G1, or at H1 once a column is inserted before it.
    for (name, operations, cell, formula_column) in [
        ("plain", vec![], "G1", "H"),
        ("rows", vec![insert_row], "G1", "H"),
        ("columns", vec![insert_column], "H1", "I"),
    ] {
        let out = dir.path().join(format!("{name}.xlsx"));
        book.patch_with_operations(
            &out,
            &operations,
            &[json!({"sheet":"Data","cell":cell,"after":"数量 [個]"})],
        )
        .unwrap_or_else(|e| panic!("{name}: {e:#}"));
        let parts = read_parts(&out);
        let table = &parts["xl/tables/table1.xml"];
        assert!(
            table.contains(r#"<tableColumn id="1" name="数量 [個]"/>"#),
            "{name}: {table}"
        );
        assert!(
            table.contains("Tbl[[#This Row],[数量 &apos;[個&apos;]]]*2"),
            "{name}: {table}"
        );
        let cells = formulas(&parts["xl/worksheets/sheet1.xml"]);
        assert_eq!(
            cells[&format!("{formula_column}2")],
            "Tbl[[#This Row],[数量 '[個']]]*2",
            "{name}"
        );
    }
    for (value, message) in [
        (json!("h"), "two columns named H"),
        (json!(5), "must be text"),
        (json!(" "), "cannot be empty"),
        (json!("a\nb"), "control characters"),
    ] {
        let error = book
            .patch_with_operations(
                &dir.path().join("rejected.xlsx"),
                &[],
                &[json!({"sheet":"Data","cell":"G1","after":value})],
            )
            .unwrap_err();
        assert!(format!("{error:#}").contains(message), "{value}: {error:#}");
    }
    let out = dir.path().join("new.xlsx");
    book.patch_with_operations(
        &out,
        &[json!({"id":"c","sheet":"Data","reason":"column","kind":"insert_columns","at":8,"count":1})],
        &[json!({"sheet":"Data","cell":"H1","after":"新列"})],
    )
    .unwrap();
    assert!(read_parts(&out)["xl/tables/table1.xml"].contains(r#"name="新列""#));
}

#[test]
fn table_column_changes_update_table_columns_and_structured_references() {
    let (inserted, reread) = apply_and_reread(
        json!({"id":"c","sheet":"Data","reason":"column","kind":"insert_columns","at":8,"count":1}),
    );
    let table = &inserted["xl/tables/table1.xml"];
    assert!(table.contains(r#"ref="G1:I5""#), "{table}");
    assert!(table.contains(r#"<tableColumns count="3"><tableColumn id="1" name="G"/><tableColumn id="3" name="Column1"/><tableColumn id="2" name="H">"#), "{table}");
    let sheets = reread.sheet_values();
    let header = sheets[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cell| cell["address"] == "H1")
        .unwrap();
    assert_eq!(header["value"], "Column1");

    let deleted = apply(
        json!({"id":"c","sheet":"Data","reason":"column","kind":"delete_columns","at":7,"count":1}),
    );
    let table = &deleted["xl/tables/table1.xml"];
    assert!(table.contains(r#"ref="G1:G5""#), "{table}");
    assert!(table.contains(r#"<tableColumns count="1"><tableColumn id="2" name="H"><calculatedColumnFormula>#REF!*2</calculatedColumnFormula>"#), "{table}");
    assert_eq!(
        formulas(&deleted["xl/worksheets/sheet1.xml"])["G2"],
        "#REF!*2"
    );
}

#[test]
fn changes_excel_refuses_are_rejected_before_output() {
    let book = Workbook::from_bytes(dependent_parts_fixture()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (operation, message) in [
        (
            json!({"id":"r","sheet":"Data","reason":"row","kind":"delete_rows","at":1,"count":1}),
            "cannot delete the header row of table Tbl",
        ),
        (
            json!({"id":"r","sheet":"Data","reason":"row","kind":"delete_rows","at":2,"count":4}),
            "would leave table Tbl without data rows",
        ),
    ] {
        let out = dir.path().join("result.xlsx");
        let error = book
            .patch_with_operations(&out, std::slice::from_ref(&operation), &[])
            .unwrap_err()
            .to_string();
        assert!(error.contains(message), "{error}");
        assert!(!out.exists());
        let operations = arp4_cli::excel::parse_operations(&[operation], &book.sheets).unwrap();
        assert!(book.ensure_structural_edits_supported(&operations).is_err());
    }
}

#[test]
fn structural_writeback_inserts_and_deletes_rows_and_columns() {
    let book = Workbook::from_bytes(fixture(None, false)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let inserted = dir.path().join("inserted.xlsx");
    let operations = vec![
        json!({
            "id":"rows",
            "sheet":"日本語",
            "reason":"add row",
            "kind":"insert_rows",
            "at":2,
            "count":1
        }),
        json!({
            "id":"columns",
            "sheet":"日本語",
            "reason":"add column",
            "kind":"insert_columns",
            "at":2,
            "count":1
        }),
    ];
    book.patch_with_operations(
        &inserted,
        &operations,
        &[
            json!({"sheet":"日本語","cell":"A1","after":"updated"}),
            json!({"sheet":"日本語","cell":"A2","after":"new row"}),
            json!({"sheet":"日本語","cell":"B1","after":"new column"}),
        ],
    )
    .unwrap();
    let workbook = Workbook::open(&inserted).unwrap();
    let sheets = workbook.sheet_values();
    let cells = sheets[0]["cells"].as_array().unwrap();
    assert_eq!(
        cells.iter().find(|cell| cell["address"] == "A1").unwrap()["value"],
        "updated"
    );
    assert_eq!(
        cells.iter().find(|cell| cell["address"] == "A2").unwrap()["value"],
        "new row"
    );
    assert_eq!(
        cells.iter().find(|cell| cell["address"] == "B1").unwrap()["value"],
        "new column"
    );
    assert_eq!(
        cells.iter().find(|cell| cell["address"] == "C1").unwrap()["value"],
        10
    );
    assert_eq!(
        cells.iter().find(|cell| cell["address"] == "E1").unwrap()["formula"],
        "C1*2"
    );

    let deleted = dir.path().join("deleted.xlsx");
    let operations = vec![
        json!({
            "id":"row",
            "sheet":"日本語",
            "reason":"remove row",
            "kind":"delete_rows",
            "at":1,
            "count":1
        }),
        json!({
            "id":"column",
            "sheet":"日本語",
            "reason":"remove column",
            "kind":"delete_columns",
            "at":2,
            "count":1
        }),
    ];
    book.patch_with_operations(&deleted, &operations, &[])
        .unwrap();
    let workbook = Workbook::open(&deleted).unwrap();
    let sheets = workbook.sheet_values();
    let cells = sheets[0]["cells"].as_array().unwrap();
    assert!(cells.is_empty());

    let formula_deleted = dir.path().join("formula-deleted.xlsx");
    let sheet = book.sheets[0]["name"].clone();
    book.patch_with_operations(
        &formula_deleted,
        &[json!({
            "id":"column",
            "sheet":sheet,
            "reason":"remove referenced column",
            "kind":"delete_columns",
            "at":2,
            "count":1
        })],
        &[],
    )
    .unwrap();
    let workbook = Workbook::open(&formula_deleted).unwrap();
    let sheets = workbook.sheet_values();
    let formula = sheets[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cell| cell["address"] == "C1")
        .unwrap();
    assert_eq!(formula["formula"], "#REF!*2");
}

/// Each operation's `at` already counts the operations listed before it, so
/// those do not move its inserted rows again; the other axis still moves.
#[test]
fn inserted_rows_follow_earlier_operations_without_colliding() {
    use arp4_cli::excel::{parse_operations, resolve_insertion};

    let rows: String = (1..=5)
        .map(|r| {
            format!(r#"<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>r{r}</t></is></c></row>"#)
        })
        .collect();
    let book = Workbook::from_bytes(with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        &format!(
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#
        ),
    ))
    .unwrap();
    let operation = |id: &str, kind: &str, at: u32| json!({"id":id,"sheet":"日本語","reason":"test","kind":kind,"at":at,"count":1});
    let dir = tempfile::tempdir().unwrap();
    for (operations, expected) in [
        (
            vec![
                operation("i1", "insert_rows", 3),
                operation("i2", "insert_rows", 6),
            ],
            vec![
                ("A1", "r1"),
                ("A2", "r2"),
                ("A3", "i1"),
                ("A4", "r3"),
                ("A5", "r4"),
                ("A6", "i2"),
                ("A7", "r5"),
            ],
        ),
        (
            vec![
                operation("d1", "delete_rows", 2),
                operation("i1", "insert_rows", 3),
            ],
            vec![
                ("A1", "r1"),
                ("A2", "r3"),
                ("A3", "i1"),
                ("A4", "r4"),
                ("A5", "r5"),
            ],
        ),
        (
            vec![
                operation("c1", "insert_columns", 1),
                operation("i1", "insert_rows", 2),
            ],
            vec![
                ("B1", "r1"),
                ("B2", "i1"),
                ("B3", "r2"),
                ("B4", "r3"),
                ("B5", "r4"),
                ("B6", "r5"),
            ],
        ),
    ] {
        let parsed = parse_operations(&operations, &book.sheets).unwrap();
        let changes: Vec<_> = parsed
            .iter()
            .filter(|o| o.id.starts_with('i'))
            .map(|o| {
                let cell = resolve_insertion("日本語", &o.id, 0, Some("A"), None, &parsed).unwrap();
                json!({"sheet":"日本語","cell":cell,"after":o.id})
            })
            .collect();
        let output = dir
            .path()
            .join(format!("{}.xlsx", operations[0]["id"].as_str().unwrap()));
        book.patch_with_operations(&output, &operations, &changes)
            .unwrap();
        let written = Workbook::open(&output).unwrap();
        let sheets = written.sheet_values();
        let cells: Vec<_> = sheets[0]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["address"].as_str().unwrap(), c["value"].as_str().unwrap()))
            .collect();
        assert_eq!(cells, expected, "{operations:?}");
    }
}

#[test]
fn image_writeback_adds_picture_at_cell_anchor() {
    let book = Workbook::from_bytes(fixture(None, false)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("image.xlsx");
    let sheet = book.sheets[0]["name"].clone();
    let operations = vec![json!({
        "id":"image-001",
        "sheet":sheet,
        "reason":"place image",
        "kind":"add_image",
        "asset":"assets/image001.png",
        "anchor":{
            "from":{"cell":"B3"},
            "to":{"cell":"F15"}
        }
    })];
    let image = b"\x89PNG\r\n\x1a\nsynthetic image";
    let assets = BTreeMap::from([("assets/image001.png".to_owned(), image.to_vec())]);
    book.patch_with_operations_and_assets(&output, &operations, &[], &[], &assets)
        .unwrap();

    let mut archive = ZipArchive::new(Cursor::new(std::fs::read(&output).unwrap())).unwrap();
    let mut media = vec![];
    archive
        .by_name("xl/media/image001.png")
        .unwrap()
        .read_to_end(&mut media)
        .unwrap();
    assert_eq!(media, image);
    let mut worksheet = String::new();
    archive
        .by_name("xl/worksheets/sheet1.xml")
        .unwrap()
        .read_to_string(&mut worksheet)
        .unwrap();
    assert!(
        worksheet.contains(r#"<drawing xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="rId1"/>"#),
        "{worksheet}"
    );
    let mut relationships = String::new();
    archive
        .by_name("xl/worksheets/_rels/sheet1.xml.rels")
        .unwrap()
        .read_to_string(&mut relationships)
        .unwrap();
    assert!(relationships.contains("../drawings/drawing1.xml"));
    let mut drawing = String::new();
    archive
        .by_name("xl/drawings/drawing1.xml")
        .unwrap()
        .read_to_string(&mut drawing)
        .unwrap();
    assert!(drawing.contains("<xdr:col>1</xdr:col>"));
    assert!(drawing.contains("<xdr:row>2</xdr:row>"));
    assert!(drawing.contains("<xdr:col>5</xdr:col>"));
    assert!(drawing.contains("<xdr:row>14</xdr:row>"));
    assert!(drawing.contains("r:embed=\"rId1\""));
    let mut content_types = String::new();
    archive
        .by_name("[Content_Types].xml")
        .unwrap()
        .read_to_string(&mut content_types)
        .unwrap();
    assert!(content_types.contains("Extension=\"png\""));
    assert!(content_types.contains("/xl/drawings/drawing1.xml"));
}

#[test]
fn structural_writeback_moves_existing_drawing_anchors() {
    let mut source = ZipArchive::new(Cursor::new(fixture(None, false))).unwrap();
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let mut entry = source.by_index(index).unwrap();
        let mut body = String::new();
        entry.read_to_string(&mut body).unwrap();
        if entry.name().unwrap() == "xl/worksheets/sheet1.xml" {
            body = body.replace(
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
            );
            body = body.replace("</worksheet>", r#"<drawing r:id="rId1"/></worksheet>"#);
        }
        output
            .start_file(entry.name().unwrap(), SimpleFileOptions::default())
            .unwrap();
        output.write_all(body.as_bytes()).unwrap();
    }
    output
        .start_file(
            "xl/worksheets/_rels/sheet1.xml.rels",
            SimpleFileOptions::default(),
        )
        .unwrap();
    output
        .write_all(
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#,
        )
        .unwrap();
    output
        .start_file("xl/drawings/drawing1.xml", SimpleFileOptions::default())
        .unwrap();
    output
        .write_all(
            br#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"><xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="1" name="Existing"/></xdr:nvPicPr></xdr:pic><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#,
        )
        .unwrap();
    output
        .start_file(
            "xl/drawings/_rels/drawing1.xml.rels",
            SimpleFileOptions::default(),
        )
        .unwrap();
    output
        .write_all(
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"></Relationships>"#,
        )
        .unwrap();
    let raw = output.finish().unwrap().into_inner();

    let book = Workbook::from_bytes(raw).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("moved.xlsx");
    let sheet = book.sheets[0]["name"].clone();
    book.patch_with_operations(
        &destination,
        &[
            json!({"id":"rows","sheet":sheet.clone(),"reason":"insert","kind":"insert_rows","at":2,"count":1}),
            json!({"id":"columns","sheet":sheet,"reason":"insert","kind":"insert_columns","at":2,"count":1}),
        ],
        &[],
    )
    .unwrap();
    let mut archive = ZipArchive::new(Cursor::new(std::fs::read(destination).unwrap())).unwrap();
    let mut drawing = String::new();
    archive
        .by_name("xl/drawings/drawing1.xml")
        .unwrap()
        .read_to_string(&mut drawing)
        .unwrap();
    assert!(drawing.contains("<xdr:from><xdr:col>2</xdr:col>"));
    assert!(drawing.contains("<xdr:row>2</xdr:row>"));
    assert!(drawing.contains("<xdr:to><xdr:col>4</xdr:col>"));
    assert!(drawing.contains("<xdr:row>5</xdr:row>"));
}

#[test]
fn document_mapping_can_write_back_an_inserted_row() {
    use arp4_cli::documents::Store;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    fs::write(root.join("docs/book.xlsx"), fixture(None, false)).unwrap();

    let store = Store::open(root).unwrap();
    let imported = store.import(&root.join("docs/book.xlsx")).unwrap();
    let proposal_id = imported["document_id"].as_str().unwrap();
    let proposal = std::path::PathBuf::from(imported["proposal"].as_str().unwrap());
    let content = proposal.join("content/日本語.yml");
    let mut page = document_fixture::read(&content, Some("content")).unwrap();
    page["blocks"]["table-1"]["rows"]["insert-row-1"] = json!({"A":"added"});
    page["blocks"]["table-1"]["rows"]["r1"]["insert-column-1"] = json!("new column");
    document_fixture::write(&content, &page).unwrap();

    let mappings_path = proposal.join("mappings.yml");
    let mut mappings = document_fixture::read(&mappings_path, Some("mappings")).unwrap();
    let sheet_name = json!("日本語");
    fs::create_dir_all(proposal.join("assets")).unwrap();
    fs::write(
        proposal.join("assets/image001.png"),
        b"\x89PNG\r\n\x1a\nsynthetic image",
    )
    .unwrap();
    mappings["operations"] = json!([
        {
            "id":"insert-row",
            "sheet":sheet_name.clone(),
            "reason":"add a new record",
            "kind":"insert_rows",
            "at":2,
            "count":1
        },
        {
            "id":"insert-column",
            "sheet":sheet_name.clone(),
            "reason":"add a new field",
            "kind":"insert_columns",
            "at":7,
            "count":1
        },
        {
            "id":"add-image",
            "sheet":sheet_name,
            "reason":"place an image",
            "kind":"add_image",
            "asset":"assets/image001.png",
            "anchor":{
                "from":{"cell":"B3"},
                "to":{"cell":"F15"}
            }
        }
    ]);
    document_fixture::write(&mappings_path, &mappings).unwrap();

    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "structural mapping test").unwrap();
    store.record(proposal_id, "test", "test", &prompt).unwrap();
    store.adopt(proposal_id).unwrap();
    store.review("book.xlsx", "reviewer").unwrap();
    let output = root.join(".arp/cache/export/structural.xlsx");
    store.export("book.xlsx", Some(&output), false).unwrap();
    let workbook = Workbook::open(&output).unwrap();
    let sheets = workbook.sheet_values();
    let cells = sheets[0]["cells"].as_array().unwrap();
    assert_eq!(
        cells.iter().find(|cell| cell["address"] == "A2").unwrap()["value"],
        "added"
    );
    assert_eq!(
        cells.iter().find(|cell| cell["address"] == "G1").unwrap()["value"],
        "new column"
    );
    let mut archive = ZipArchive::new(Cursor::new(fs::read(&output).unwrap())).unwrap();
    assert!(archive.by_name("xl/media/image001.png").is_ok());
    let mut drawing = String::new();
    archive
        .by_name("xl/drawings/drawing1.xml")
        .unwrap()
        .read_to_string(&mut drawing)
        .unwrap();
    assert!(drawing.contains("r:embed=\"rId1\""));

    let document_content = fs::read_dir(root.join(".arp/documents/book.xlsx/content"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|extension| extension == "yml"))
        .unwrap();
    let mut document_page = document_fixture::read(&document_content, Some("content")).unwrap();
    document_page["blocks"]["table-1"]["rows"] = json!({});
    document_page["blocks"]["formulas"]["rows"] = json!({});
    document_fixture::write(&document_content, &document_page).unwrap();
    let document_mappings = root.join(".arp/documents/book.xlsx/mappings.yml");
    let mut document_mapping =
        document_fixture::read(&document_mappings, Some("mappings")).unwrap();
    let sheet_name = json!("日本語");
    document_mapping["operations"] = json!([{
        "id":"delete-row",
        "sheet":sheet_name,
        "reason":"remove the record",
        "kind":"delete_rows",
        "at":1,
        "count":1
    }]);
    document_fixture::write(&document_mappings, &document_mapping).unwrap();
    store.review("book.xlsx", "reviewer").unwrap();
    let deleted = root.join(".arp/cache/export/structural-deleted.xlsx");
    store.export("book.xlsx", Some(&deleted), false).unwrap();
    let workbook = Workbook::open(&deleted).unwrap();
    assert!(
        workbook.sheet_values()[0]["cells"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// Group labels merged down A2:A4 and a total label merged across A5:B5.
fn grouped_book() -> Vec<u8> {
    with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        &grouped_book_sheet(),
    )
}

/// The worksheet of [`grouped_book`].
fn grouped_book_sheet() -> String {
    r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>区分</t></is></c><c r="B1" t="inlineStr"><is><t>項目</t></is></c><c r="C1" t="inlineStr"><is><t>数量</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>グループ1</t></is></c><c r="B2" t="inlineStr"><is><t>a</t></is></c><c r="C2"><v>1</v></c></row><row r="3"><c r="B3" t="inlineStr"><is><t>b</t></is></c><c r="C3"><v>2</v></c></row><row r="4"><c r="B4" t="inlineStr"><is><t>c</t></is></c><c r="C4"><v>3</v></c></row><row r="5"><c r="A5" t="inlineStr"><is><t>合計</t></is></c></row></sheetData><mergeCells count="2"><mergeCell ref="A2:A4"/><mergeCell ref="A5:B5"/></mergeCells></worksheet>"#.to_owned()
}

type Exported = Result<(Vec<(String, serde_json::Value)>, serde_json::Value), String>;

/// Like [`export_book_edit`] on [`grouped_book`], with `edit` given the table rows.
fn export_yaml_edit(edit: impl FnOnce(&mut serde_json::Value, &mut serde_json::Value)) -> Exported {
    export_book_edit(grouped_book(), |blocks, operations| {
        edit(&mut blocks["table-1"]["rows"], operations)
    })
}

/// Adopts `book` unchanged, lets `edit` change the adopted blocks and
/// operations, then reviews and exports. Returns the written cells and merges,
/// or the rejection.
fn export_book_edit(
    book: Vec<u8>,
    edit: impl FnOnce(&mut serde_json::Value, &mut serde_json::Value),
) -> Exported {
    let (_temp, output) = export_book(book, edit)?;
    let book = Workbook::open(&output).unwrap();
    let cells = book.sheet_values()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["address"].as_str().unwrap().to_owned(),
                c["value"].clone(),
            )
        })
        .collect();
    Ok((cells, book.sheets[0]["merges"].clone()))
}

/// Like [`export_book_edit`], returning the parts of the written workbook.
fn export_book_parts(
    book: Vec<u8>,
    edit: impl FnOnce(&mut serde_json::Value, &mut serde_json::Value),
) -> Result<BTreeMap<String, String>, String> {
    let (_temp, output) = export_book(book, edit)?;
    Ok(read_parts(&output))
}

/// Adopts `book`, applies `edit` and exports; returns the project folder with
/// the written workbook, or the rejection.
fn export_book(
    book: Vec<u8>,
    edit: impl FnOnce(&mut serde_json::Value, &mut serde_json::Value),
) -> Result<(tempfile::TempDir, std::path::PathBuf), String> {
    use arp4_cli::documents::Store;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    fs::write(root.join("docs/book.xlsx"), book).unwrap();
    let store = Store::open(root).unwrap();
    let imported = store.import(&root.join("docs/book.xlsx")).unwrap();
    let proposal_id = imported["document_id"].as_str().unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "YAML structural edit test").unwrap();
    store.record(proposal_id, "test", "test", &prompt).unwrap();
    store.adopt(proposal_id).unwrap();
    let content = root.join(".arp/documents/book.xlsx/content/日本語.yml");
    let mappings_path = root.join(".arp/documents/book.xlsx/mappings.yml");
    let mut page = document_fixture::read(&content, Some("content")).unwrap();
    let mut mappings = document_fixture::read(&mappings_path, Some("mappings")).unwrap();
    // An empty list is not stored.
    if mappings.get("operations").is_none() {
        mappings["operations"] = json!([]);
    }
    edit(&mut page["blocks"], &mut mappings["operations"]);
    document_fixture::write(&content, &page).unwrap();
    document_fixture::write(&mappings_path, &mappings).unwrap();
    let output = root.join(".arp/cache/export/edited.xlsx");
    store
        .review("book.xlsx", "reviewer")
        .and_then(|_| store.export("book.xlsx", Some(&output), false))
        .map_err(|error| format!("{error:#}"))?;
    Ok((temp, output))
}

fn sheet_operation(id: &str, kind: &str, at: u32) -> serde_json::Value {
    json!({"id":id,"sheet":"日本語","reason":"test","kind":kind,"at":at,"count":1})
}

fn cells(expected: &[(&str, serde_json::Value)]) -> Vec<(String, serde_json::Value)> {
    expected
        .iter()
        .map(|(address, value)| ((*address).to_owned(), value.clone()))
        .collect()
}

/// Rows and columns an operation adds are keyed `<operation ID>-<n>`, so their
/// values never land on, or are read as, the original row with the same number.
#[test]
fn yaml_rows_added_by_operations_keep_original_rows_intact() {
    // Inserted between b and c, the new row fills the columns row 3 also uses.
    let (written, merges) = export_yaml_edit(|rows, operations| {
        *operations = json!([sheet_operation("add", "insert_rows", 4)]);
        rows["add-1"] = json!({"B":"new","C":9});
    })
    .unwrap();
    assert_eq!(
        written,
        cells(&[
            ("A1", json!("区分")),
            ("B1", json!("項目")),
            ("C1", json!("数量")),
            ("A2", json!("グループ1")),
            ("B2", json!("a")),
            ("C2", json!(1)),
            ("B3", json!("b")),
            ("C3", json!(2)),
            ("B4", json!("new")),
            ("C4", json!(9)),
            ("B5", json!("c")),
            ("C5", json!(3)),
            ("A6", json!("合計")),
        ])
    );
    assert_eq!(merges, json!(["A2:A5", "A6:B6"]));

    // The key names the operation, not a row number counted before or after
    // the deletion listed ahead of it.
    let (written, merges) = export_yaml_edit(|rows, operations| {
        *operations = json!([
            sheet_operation("drop", "delete_rows", 3),
            sheet_operation("add", "insert_rows", 3),
        ]);
        rows.as_object_mut().unwrap().remove("r3");
        rows["add-1"] = json!({"B":"new"});
    })
    .unwrap();
    assert_eq!(
        written,
        cells(&[
            ("A1", json!("区分")),
            ("B1", json!("項目")),
            ("C1", json!("数量")),
            ("A2", json!("グループ1")),
            ("B2", json!("a")),
            ("C2", json!(1)),
            ("B3", json!("new")),
            ("B4", json!("c")),
            ("C4", json!(3)),
            ("A5", json!("合計")),
        ])
    );
    assert_eq!(merges, json!(["A2:A4", "A5:B5"]));

    // A value in an original row's empty cell is not read as the inserted row.
    let error = export_yaml_edit(|rows, operations| {
        *operations = json!([sheet_operation("add", "insert_rows", 3)]);
        rows["r3"]["D"] = json!("new");
    })
    .unwrap_err();
    assert!(error.contains("unknown column identity"), "{error}");
    let error = export_yaml_edit(|rows, operations| {
        *operations = json!([sheet_operation("add", "insert_rows", 3)]);
        rows["add-2"] = json!({"B":"new"});
    })
    .unwrap_err();
    assert!(error.contains("unknown row identity"), "{error}");
    let error = export_yaml_edit(|rows, operations| {
        *operations = json!([sheet_operation("add", "insert_columns", 4)]);
        rows["add-1"] = json!({"B":"new"});
    })
    .unwrap_err();
    assert!(error.contains("unknown row identity"), "{error}");
}

/// A row a delete operation removes must leave the content too: one left
/// behind, edited or not, would be dropped without a word.
#[test]
fn yaml_rows_kept_while_an_operation_deletes_them_are_rejected() {
    for edit in [None, Some("changed")] {
        let error = export_yaml_edit(|rows, operations| {
            *operations = json!([{"id":"drop","sheet":"日本語","reason":"test","kind":"delete_rows","at":3,"count":2}]);
            rows.as_object_mut().unwrap().remove("r3");
            if let Some(value) = edit {
                rows["r4"]["B"] = json!(value);
            }
        })
        .unwrap_err();
        assert!(
            error.contains("unknown row identity: deleted by operations or unmapped"),
            "{error}"
        );
    }
}

/// A value written where an operation grows a merge over it would be kept but
/// never shown, so it is rejected; the merge's top-left cell stays writable.
#[test]
fn yaml_values_hidden_by_a_grown_merge_are_rejected() {
    let error = export_yaml_edit(|rows, operations| {
        *operations = json!([sheet_operation("add", "insert_rows", 3)]);
        rows["add-1"] = json!({"A":"グループ1b","B":"new"});
    })
    .unwrap_err();
    assert!(
        error.contains("日本語!A3 is hidden by merged range A2:A5"),
        "{error}"
    );
    let error = export_yaml_edit(|rows, operations| {
        *operations = json!([sheet_operation("add", "insert_columns", 2)]);
        rows["r5"]["add-1"] = json!("new");
    })
    .unwrap_err();
    assert!(
        error.contains("日本語!B5 is hidden by merged range A5:C5"),
        "{error}"
    );

    // A row inserted at the merge's first row moves the merge down instead.
    let (written, merges) = export_yaml_edit(|rows, operations| {
        *operations = json!([sheet_operation("add", "insert_rows", 2)]);
        rows["add-1"] = json!({"A":"グループ0"});
    })
    .unwrap();
    assert!(written.contains(&("A2".to_owned(), json!("グループ0"))));
    assert_eq!(merges, json!(["A3:A5", "A6:B6"]));
}

/// Writeback itself refuses cells a grown merge hides, whatever produced the change.
#[test]
fn writeback_refuses_cells_hidden_by_a_grown_merge() {
    let book = Workbook::from_bytes(grouped_book()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("hidden.xlsx");
    let error = book
        .patch_with_operations(
            &output,
            &[sheet_operation("add", "insert_rows", 3)],
            &[json!({"sheet":"日本語","cell":"A3","after":"hidden"})],
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("hidden by merged range A2:A5"), "{error}");
    assert!(!output.exists());
}

/// Values never written back (one a merge hides, a formula's cached result and
/// its source text) cannot be edited, since the edit would be lost.
#[test]
fn edits_to_values_excluded_from_writeback_are_rejected() {
    export_book_edit(fixture(None, false), |_, _| {}).unwrap();
    for ((block, row, column, value), expected) in [
        (
            ("table-1", "r1", "F", json!(3)),
            "日本語!F1 is not written back (結合セルの左上以外のため書き戻し対象外)",
        ),
        // A formula's cached result: the formula's cell has one element, its
        // formula, so the body cannot hold a value for it as well.
        (
            ("table-1", "r1", "D", json!(30)),
            "duplicate element cell ID",
        ),
    ] {
        let error = export_book_edit(fixture(None, false), |blocks, _| {
            blocks[block]["rows"][row][column] = value;
        })
        .unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn invalid_writeback_fails_before_creating_output() {
    let book = Workbook::from_bytes(fixture(None, false)).unwrap();
    for (cell, value) in [
        ("D1", json!(3)),
        ("B1", json!("wrong type")),
        ("F1", json!(3)),
        ("A2", json!(3)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("result.xlsx");
        assert!(
            book.patch(
                &out,
                &[json!({"sheet":"日本語", "cell":cell, "after":value})]
            )
            .is_err()
        );
        assert!(!out.exists());
    }
}

#[test]
fn external_relationships_and_signed_writeback_are_rejected() {
    assert!(Workbook::from_bytes(fixture(None, true)).is_err());
    let book = Workbook::from_bytes(fixture(
        Some(("_xmlsignatures/sig1.xml", "signature")),
        false,
    ))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("result.xlsx");
    assert!(
        book.patch(&out, &[json!({"sheet":"日本語", "cell":"B1", "after":12})])
            .is_err()
    );
    assert!(!out.exists());
}

/// Runs the Excel oracle script (see `support/excel_oracle.ps1`).
fn excel_oracle(mode: &str, path: &std::path::Path) {
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/excel_oracle.ps1"
        ))
        .arg(mode)
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "excel_oracle {mode} {}: {}{}",
        path.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// What Excel sees, for each case, in the workbook Excel makes of `source`
/// with the operation (`excel` gives its kind and place) and in the one ARP
/// writes with `arp`. The steps share one Excel, which takes longer to start
/// than they take to run.
fn excel_and_arp_views(
    dir: &std::path::Path,
    source: &std::path::Path,
    cases: &[(serde_json::Value, serde_json::Value)],
) -> Vec<(serde_json::Value, serde_json::Value)> {
    let original = std::fs::read(source).unwrap();
    let mut steps = vec![];
    let mut dumps = vec![];
    for (index, (excel, arp)) in cases.iter().enumerate() {
        let expected = dir.join(format!("excel-{index}.xlsx"));
        let actual = dir.join(format!("arp-{index}.xlsx"));
        Workbook::from_bytes(original.clone())
            .unwrap()
            .patch_with_operations(&actual, std::slice::from_ref(arp), &[])
            .unwrap();
        let mut operate = json!({"mode":"operate","path":source,"out":expected});
        operate
            .as_object_mut()
            .unwrap()
            .extend(excel.as_object().unwrap().clone());
        steps.push(operate);
        let pair = (
            expected.with_extension("json"),
            actual.with_extension("json"),
        );
        steps.push(json!({"mode":"dump","path":expected,"out":pair.0}));
        steps.push(json!({"mode":"dump","path":actual,"out":pair.1}));
        dumps.push(pair);
    }
    let batch = dir.join("steps.json");
    std::fs::write(&batch, serde_json::to_vec(&steps).unwrap()).unwrap();
    excel_oracle("batch", &batch);
    dumps
        .iter()
        .map(|(excel, arp)| (excel_view(excel), excel_view(arp)))
        .collect()
}

fn excel_view(dump: &std::path::Path) -> serde_json::Value {
    let mut view: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dump).unwrap()).unwrap();
    let object = view.as_object_mut().unwrap();
    object.remove("name");
    // Default names of new table columns follow Excel's UI language.
    let text = serde_json::to_string(&view).unwrap();
    let text = regex::Regex::new(r"(列|Column)\d+")
        .unwrap()
        .replace_all(&text, "ColumnN");
    serde_json::from_str(&text).unwrap()
}

#[test]
#[ignore = "requires Windows desktop Excel; compares row/column writeback with Excel itself"]
fn native_structural_edits_match_excel() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.xlsx");
    excel_oracle("make", &source);
    let cases = [
        ("insert_rows", 5, 2),
        ("delete_rows", 4, 2),
        ("insert_rows", 1, 1),
        ("insert_rows", 12, 1),
        ("delete_rows", 2, 1),
        ("insert_columns", 3, 1),
        ("delete_columns", 2, 1),
        ("insert_columns", 9, 1),
        ("delete_columns", 6, 3),
    ];
    let views = excel_and_arp_views(
        dir.path(),
        &source,
        &cases
            .map(|(kind, at, count)| {
                (
                    json!({"kind":kind,"at":at,"count":count}),
                    json!({"id":"op","sheet":"Data","reason":"oracle","kind":kind,"at":at,"count":count}),
                )
            }),
    );
    for ((kind, at, count), (excel, arp)) in cases.into_iter().zip(views) {
        assert!(
            excel == arp,
            "{kind} at {at} x{count} differs from Excel\nexcel: {excel:#}\narp: {arp:#}"
        );
    }
}

#[test]
#[ignore = "requires Windows desktop Excel; compares cells shifted in a band with Excel itself"]
fn native_cell_shifts_match_excel() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.xlsx");
    excel_oracle("make", &source);
    let original = std::fs::read(&source).unwrap();
    let cases = [
        // Bands beside the table: formulas, validations, links and controls.
        ("insert_cells", "F5:G5", "down"),
        ("delete_cells", "F4:G5", "up"),
        ("insert_cells", "H5:H6", "right"),
        ("delete_cells", "H5:I6", "left"),
        // A band holding the table across moves it like whole rows.
        ("insert_cells", "A5:D6", "down"),
        ("delete_cells", "A4:D4", "up"),
        // Validations whose relative formulas name cells the band leaves.
        ("delete_cells", "I6:I7", "up"),
        ("insert_cells", "I6:I7", "down"),
        // Below the table, in its columns; and a band holding a merge.
        ("insert_cells", "B13:D13", "down"),
        ("insert_cells", "L3:M3", "down"),
    ];
    let views = excel_and_arp_views(
        dir.path(),
        &source,
        &cases.map(|(kind, range, shift)| {
            (
                json!({"kind":format!("{kind}_{shift}"),"range":range}),
                json!({"id":"op","sheet":"Data","reason":"oracle","kind":kind,"range":range,"shift":shift}),
            )
        }),
    );
    let differing: Vec<String> = cases
        .into_iter()
        .zip(views)
        .filter(|(_, (excel, arp))| excel != arp)
        .map(|((kind, range, shift), (excel, arp))| {
            format!("{kind} {range} {shift} differs from Excel\nexcel: {excel:#}\narp: {arp:#}")
        })
        .collect();
    assert!(differing.is_empty(), "{}", differing.join("\n\n"));
    // Excel does not move part of a table, nor does ARP.
    let refused = Workbook::from_bytes(original)
        .unwrap()
        .patch_with_operations(
            &dir.path().join("refused.xlsx"),
            &[json!({"id":"op","sheet":"Data","reason":"oracle","kind":"insert_cells","range":"C5:D5","shift":"down"})],
            &[],
        )
        .unwrap_err()
        .to_string();
    assert!(refused.contains("table"), "{refused}");
    // Excel would take apart a merge a band reaches part of; ARP refuses.
    let refused = Workbook::from_bytes(std::fs::read(&source).unwrap())
        .unwrap()
        .patch_with_operations(
            &dir.path().join("merge.xlsx"),
            &[json!({"id":"op","sheet":"Data","reason":"oracle","kind":"insert_cells","range":"M2","shift":"down"})],
            &[],
        )
        .unwrap_err()
        .to_string();
    assert!(refused.contains("merged range L2:M3"), "{refused}");
}

fn patched_sheet(
    book: Vec<u8>,
    operations: &[serde_json::Value],
    changes: &[serde_json::Value],
) -> (String, Workbook) {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.xlsx");
    Workbook::from_bytes(book)
        .unwrap()
        .patch_with_operations(&out, operations, changes)
        .unwrap();
    let sheet = read_parts(&out)["xl/worksheets/sheet1.xml"].clone();
    roxmltree::Document::parse(&sheet).unwrap();
    (sheet, Workbook::open(&out).unwrap())
}

fn value_of(book: &Workbook, address: &str) -> serde_json::Value {
    book.sheet_values()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == address)
        .map(|c| c["value"].clone())
        .unwrap_or_default()
}

fn insert_rows(at: u32, style_from: Option<u32>) -> serde_json::Value {
    let mut operation =
        json!({"id":"add","sheet":"日本語","reason":"test","kind":"insert_rows","at":at,"count":1});
    if let Some(row) = style_from {
        operation["style_from"] = json!(row);
    }
    operation
}

/// Excel saves every part with an XML declaration and declares `r:` on each
/// picture rather than on the drawing root; an added image must fit both.
#[test]
fn images_are_added_to_sheets_and_drawings_as_excel_writes_them() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let declared = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#
        ),
    );
    let drawn = with_part(
        with_part(
            with_part(
                declared.clone(),
                "xl/worksheets/sheet1.xml",
                &format!(
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><drawing r:id="d1"/></worksheet>"#
                ),
            ),
            "xl/worksheets/_rels/sheet1.xml.rels",
            &format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="d1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
            ),
        ),
        "xl/drawings/drawing1.xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="Box"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#,
    );
    for book in [declared, drawn] {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("image.xlsx");
        let operations = [
            json!({"id":"img","sheet":"日本語","reason":"test","kind":"add_image","asset":"assets/a.png","anchor":{"from":{"cell":"B2"},"to":{"cell":"D5"}}}),
        ];
        let assets = BTreeMap::from([(
            "assets/a.png".to_owned(),
            b"\x89PNG\r\n\x1a\nimage".to_vec(),
        )]);
        Workbook::from_bytes(book)
            .unwrap()
            .patch_with_operations_and_assets(&out, &operations, &[], &[], &assets)
            .unwrap();
        let package = std::fs::read(&out).unwrap();
        let worksheet = package_part(&package, "xl/worksheets/sheet1.xml");
        assert!(
            worksheet.starts_with(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#)
        );
        for part in ["xl/worksheets/sheet1.xml", "xl/drawings/drawing1.xml"] {
            roxmltree::Document::parse(&package_part(&package, part)).unwrap();
        }
        let reread = Workbook::open(&out).unwrap();
        assert!(
            reread.sheets[0]["drawings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["kind"] == "picture")
        );
    }
}

/// A picture is placed in the cells the operations recorded before it leave,
/// and moves with its top left cell, keeping its size, when rows and columns
/// change after it, as a picture Excel inserts does.
#[test]
fn pictures_move_with_the_rows_and_columns_changed_after_them() {
    let operation = |id: &str, kind: &str| json!({"id":id,"sheet":"日本語","reason":"t","kind":kind,"at":1,"count":2});
    let operations = [
        operation("before", "insert_rows"),
        json!({"id":"img","sheet":"日本語","reason":"t","kind":"add_image","asset":"assets/a.png","anchor":{"from":{"cell":"B2"},"to":{"cell":"D5"}}}),
        operation("rows", "insert_rows"),
        operation("columns", "insert_columns"),
    ];
    let assets = BTreeMap::from([(
        "assets/a.png".to_owned(),
        b"\x89PNG\r\n\x1a\nimage".to_vec(),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("image.xlsx");
    Workbook::from_bytes(fixture(None, false))
        .unwrap()
        .patch_with_operations_and_assets(&out, &operations, &[], &[], &assets)
        .unwrap();
    let drawing = package_part(&std::fs::read(&out).unwrap(), "xl/drawings/drawing1.xml");
    let corners: Vec<(u32, u32)> = regex::Regex::new(
        r"<xdr:col>(\d+)</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>(\d+)</xdr:row>",
    )
    .unwrap()
    .captures_iter(&drawing)
    .map(|c| (c[1].parse().unwrap(), c[2].parse().unwrap()))
    .collect();
    // B2:D5 is 0-based (1, 1) to (3, 4), two rows and two columns later.
    assert_eq!(corners, [(3, 3), (5, 6)], "{drawing}");
}

/// Pictures added to a drawing go in after its objects and before its
/// extensions, in order, each named apart from those before it and related
/// by the first ID the drawing's relationships do not use.
#[test]
fn pictures_added_together_are_named_and_related_one_after_the_other() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let book = with_part(
        with_part(
            with_part(
                with_part(
                    fixture(None, false),
                    "xl/worksheets/sheet1.xml",
                    &format!(
                        r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><drawing r:id="d1"/></worksheet>"#
                    ),
                ),
                "xl/worksheets/_rels/sheet1.xml.rels",
                &format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="d1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
                ),
            ),
            "xl/drawings/_rels/drawing1.xml.rels",
            &format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/image" Target="../media/old.png"/><Relationship Id="rId3" Type="{REL}/image" Target="../media/old.png"/></Relationships>"#
            ),
        ),
        "xl/drawings/drawing1.xml",
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="4" name="a.png"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:twoCellAnchor><xdr:extLst/></xdr:wsDr>"#,
    );
    let image = |id: &str, asset: &str, name: Option<&str>, cell: &str| {
        let mut operation = json!({"id":id,"sheet":"日本語","reason":"test","kind":"add_image","asset":asset,"anchor":{"from":{"cell":cell},"to":{"cell":"F9"}}});
        if let Some(name) = name {
            operation["name"] = json!(name);
        }
        operation
    };
    let operations = [
        image("one", "assets/a.png", None, "B2"),
        image("two", "assets/b.png", Some("ロゴ & A"), "C3"),
        image("three", "assets/a.png", None, "D4"),
    ];
    let assets = BTreeMap::from([
        ("assets/a.png".to_owned(), b"\x89PNG\r\n\x1a\na".to_vec()),
        ("assets/b.png".to_owned(), b"\x89PNG\r\n\x1a\nb".to_vec()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("pictures.xlsx");
    Workbook::from_bytes(book.clone())
        .unwrap()
        .patch_with_operations_and_assets(&out, &operations, &[], &[], &assets)
        .unwrap();
    let package = std::fs::read(&out).unwrap();
    let anchor = |from: (u32, u32), id: u32, name: &str, rel: &str| {
        format!(
            r#"<xdr:twoCellAnchor xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}" editAs="oneCell"><xdr:from><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>5</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>8</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="{name}"/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="{rel}"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic><xdr:clientData/></xdr:twoCellAnchor>"#,
            from.0, from.1
        )
    };
    let drawing = package_part(&package, "xl/drawings/drawing1.xml");
    let added = [
        anchor((1, 1), 5, "a.png (1)", "rId2"),
        anchor((2, 2), 6, "ロゴ &amp; A", "rId4"),
        anchor((3, 3), 7, "a.png (2)", "rId5"),
    ]
    .concat();
    assert!(
        drawing.contains(&format!("{added}<xdr:extLst/>")),
        "{drawing}"
    );
    let rels = package_part(&package, "xl/drawings/_rels/drawing1.xml.rels");
    let related = |id: &str, media: &str| {
        format!(r#"<Relationship Id="{id}" Type="{REL}/image" Target="../media/{media}"/>"#)
    };
    assert!(
        rels.ends_with(&format!(
            "{}{}{}</Relationships>",
            related("rId2", "a.png"),
            related("rId4", "b.png"),
            related("rId5", "a.png")
        )),
        "{rels}"
    );
    // A name is compared as the drawing reads it back, its tab a space.
    let error = Workbook::from_bytes(book)
        .unwrap()
        .patch_with_operations_and_assets(
            &dir.path().join("tabbed.xlsx"),
            &[
                image("tab", "assets/b.png", Some("ロゴ\tA"), "C3"),
                image("space", "assets/b.png", Some("ロゴ A"), "D4"),
            ],
            &[],
            &[],
            &assets,
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("duplicate drawing name"),
        "{error:#}"
    );
}

/// An empty sheet, rows Excel writes self-closing and a sheet written with a
/// namespace prefix all take inserted rows and new cells.
#[test]
fn rows_and_cells_are_added_to_empty_self_closing_and_prefixed_sheets() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let empty = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        &format!(
            r#"<worksheet xmlns="{MAIN}"><sheetViews><sheetView workbookViewId="0"/></sheetViews><sheetData/></worksheet>"#
        ),
    );
    let (_, book) = patched_sheet(
        empty,
        &[insert_rows(1, None)],
        &[json!({"sheet":"日本語","cell":"A1","after":"new"})],
    );
    assert_eq!(value_of(&book, "A1"), json!("new"));

    let self_closing = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        &format!(
            r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="2" ht="30" customHeight="1" hidden="1"/><row r="3"><c r="A3"><v>3</v></c></row></sheetData></worksheet>"#
        ),
    );
    let (sheet, book) = patched_sheet(
        self_closing,
        &[insert_rows(3, Some(2))],
        &[
            json!({"sheet":"日本語","cell":"B2","after":"filled"}),
            json!({"sheet":"日本語","cell":"B3","after":"added"}),
        ],
    );
    assert_eq!(value_of(&book, "B2"), json!("filled"));
    assert_eq!(value_of(&book, "B3"), json!("added"));
    assert!(
        sheet.contains(r#"<row r="3" ht="30" customHeight="1">"#),
        "{sheet}"
    );

    let prefixed = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        &format!(
            r#"<x:worksheet xmlns:x="{MAIN}"><x:sheetData><x:row r="1"><x:c r="A1"><x:v>1</x:v></x:c></x:row></x:sheetData></x:worksheet>"#
        ),
    );
    let (sheet, book) = patched_sheet(
        prefixed,
        &[insert_rows(1, None)],
        &[json!({"sheet":"日本語","cell":"B1","after":"new"})],
    );
    assert!(
        sheet.contains(r#"<x:row r="1"><x:c r="B1" t="inlineStr">"#),
        "{sheet}"
    );
    assert_eq!(value_of(&book, "B1"), json!("new"));
    assert_eq!(value_of(&book, "A2"), json!(1));
}

/// A value written to an inserted row keeps the format of the cell above, as
/// Excel formats inserted rows; a new cell elsewhere takes the column format.
#[test]
fn new_cells_take_the_format_excel_would_give_them() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let book = with_part(
        with_part(
            fixture(None, false),
            "xl/styles.xml",
            &format!(
                r#"<styleSheet xmlns="{MAIN}"><cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="4"/></cellXfs></styleSheet>"#
            ),
        ),
        "xl/worksheets/sheet1.xml",
        &format!(
            r#"<worksheet xmlns="{MAIN}"><cols><col min="3" max="3" style="2" width="12" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" s="1"><v>45000</v></c></row><row r="2"><c r="A2" s="1"><v>45001</v></c></row></sheetData></worksheet>"#
        ),
    );
    let (_, reread) = patched_sheet(
        book,
        &[insert_rows(2, None)],
        &[
            json!({"sheet":"日本語","cell":"A2","after":45100}),
            json!({"sheet":"日本語","cell":"C3","after":1234.5}),
        ],
    );
    let format = |address: &str| {
        reread.sheet_values()[0]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["address"] == address)
            .unwrap()["number_format"]
            .clone()
    };
    assert_eq!(format("A2"), json!("mm-dd-yy"));
    assert_eq!(format("C3"), json!("#,##0.00"));
}

/// An inserted column's cells take the format of the cell to their left, so
/// a bordered table stays closed (checked against Excel); a column inserted
/// at A takes none.
#[test]
fn inserted_columns_take_the_format_of_the_cells_to_their_left() {
    let book = with_part(
        with_part(
            fixture(None, false),
            "xl/styles.xml",
            r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="4"><xf numFmtId="0"/><xf numFmtId="0" borderId="1"/><xf numFmtId="0" fillId="2"/><xf numFmtId="4"/></cellXfs></styleSheet>"#,
        ),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" s="3"/><c r="B1" s="1"><v>1</v></c><c r="C1" s="2"/></row><row r="2"><c r="B2"><v>2</v></c><c r="C2" s="2"/></row></sheetData></worksheet>"#,
    );
    let insert = |at: u32| json!({"id":"c","sheet":"日本語","reason":"t","kind":"insert_columns","at":at,"count":2});
    let (sheet, _) = patched_sheet(book.clone(), &[insert(3)], &[]);
    assert!(
        sheet.contains(r#"<row r="1"><c r="A1" s="3"/><c r="B1" s="1"><v>1</v></c><c r="C1" s="1"/><c r="D1" s="1"/><c r="E1" s="2"/></row><row r="2"><c r="B2"><v>2</v></c><c r="E2" s="2"/></row>"#),
        "{sheet}"
    );
    let (sheet, _) = patched_sheet(book, &[insert(1)], &[]);
    assert!(
        sheet.contains(
            r#"<row r="1"><c r="C1" s="3"/><c r="D1" s="1"><v>1</v></c><c r="E1" s="2"/></row>"#
        ),
        "{sheet}"
    );
}

/// Frozen rows and columns follow Excel (checked against Excel): changes
/// above or left of the split change how many are frozen and scroll the pane
/// back to the split, those at or past it leave the view as it was, and
/// selections stay.
#[test]
fn frozen_panes_keep_the_rows_and_columns_excel_keeps_frozen() {
    let book = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"><pane xSplit="2" ySplit="3" topLeftCell="C20" activePane="bottomRight" state="frozen"/><selection pane="bottomRight" activeCell="E10" sqref="E10"/></sheetView></sheetViews><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#,
    );
    let pane = |operations: &[(&str, u32, u32)]| {
        let operations: Vec<_> = operations
            .iter()
            .enumerate()
            .map(|(index, (kind, at, count))| json!({"id":format!("o{index}"),"sheet":"日本語","reason":"t","kind":kind,"at":at,"count":count}))
            .collect();
        let (sheet, _) = patched_sheet(book.clone(), &operations, &[]);
        let start = sheet.find("<pane ").unwrap();
        let end = start + sheet[start..].find("/>").unwrap() + 2;
        assert!(
            sheet.contains(r#"<selection pane="bottomRight" activeCell="E10" sqref="E10"/>"#),
            "{sheet}"
        );
        sheet[start..end].to_owned()
    };
    let frozen = |x: u32, y: u32, top_left: &str| {
        format!(
            r#"<pane xSplit="{x}" ySplit="{y}" topLeftCell="{top_left}" activePane="bottomRight" state="frozen"/>"#
        )
    };
    assert_eq!(pane(&[("insert_rows", 3, 1)]), frozen(2, 4, "C5"));
    assert_eq!(pane(&[("insert_rows", 4, 2)]), frozen(2, 3, "C20"));
    assert_eq!(pane(&[("delete_rows", 10, 3)]), frozen(2, 3, "C20"));
    assert_eq!(pane(&[("delete_rows", 3, 2)]), frozen(2, 2, "C3"));
    assert_eq!(pane(&[("delete_rows", 1, 5)]), frozen(2, 1, "C2"));
    assert_eq!(pane(&[("insert_columns", 1, 1)]), frozen(3, 3, "D20"));
    assert_eq!(pane(&[("insert_columns", 3, 1)]), frozen(2, 3, "C20"));
    assert_eq!(
        pane(&[("insert_rows", 2, 1), ("delete_rows", 1, 1)]),
        frozen(2, 3, "C4")
    );
}

/// A row inserted in a table gets its calculated column's formula in the
/// format of the row above, like the row's other cells.
#[test]
fn calculated_cells_of_an_inserted_table_row_keep_the_columns_format() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let book = with_part(
        with_part(
            with_part(
                with_part(
                    fixture(None, false),
                    "xl/styles.xml",
                    &format!(
                        r#"<styleSheet xmlns="{MAIN}"><cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="0" borderId="1"/><xf numFmtId="4" borderId="1"/></cellXfs></styleSheet>"#
                    ),
                ),
                "xl/worksheets/sheet1.xml",
                &format!(
                    r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1" s="1" t="inlineStr"><is><t>A</t></is></c><c r="B1" s="1" t="inlineStr"><is><t>B</t></is></c></row><row r="2"><c r="A2" s="1"><v>1</v></c><c r="B2" s="2"><f>Tbl[[#This Row],[A]]*2</f><v>2</v></c></row><row r="3"><c r="A3" s="1"><v>2</v></c><c r="B3" s="2"><f>Tbl[[#This Row],[A]]*2</f><v>4</v></c></row></sheetData><tableParts count="1"><tablePart r:id="t1"/></tableParts></worksheet>"#
                ),
            ),
            "xl/worksheets/_rels/sheet1.xml.rels",
            &format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="t1" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#
            ),
        ),
        "xl/tables/table1.xml",
        &format!(
            r#"<table xmlns="{MAIN}" id="1" name="Tbl" displayName="Tbl" ref="A1:B3"><autoFilter ref="A1:B3"/><tableColumns count="2"><tableColumn id="1" name="A"/><tableColumn id="2" name="B"><calculatedColumnFormula>Tbl[[#This Row],[A]]*2</calculatedColumnFormula></tableColumn></tableColumns></table>"#
        ),
    );
    let (sheet, _) = patched_sheet(
        book,
        &[
            json!({"id":"r","sheet":"日本語","reason":"t","kind":"insert_rows","at":3,"count":1,"style_from":2}),
        ],
        &[],
    );
    assert!(
        sheet.contains(r#"<c r="B3" s="2"><f>Tbl[[#This Row],[A]]*2</f></c>"#),
        "{sheet}"
    );
    assert!(sheet.contains(r#"<c r="A3" s="1"/>"#), "{sheet}");
}

/// Objects move and size by their placement, as Excel moves the ones it saved
/// (checked against Excel): `absolute` stays, `oneCell` keeps its size, and a
/// corner on a row's top edge stays above rows inserted at that edge.
#[test]
fn drawing_anchors_follow_each_objects_placement_like_excel() {
    let anchor = |edit_as: &str, column: u32, to_row: u32| {
        format!(
            r#"<xdr:twoCellAnchor{edit_as}><xdr:from><xdr:col>{column}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{to_row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{}" name="s{column}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>"#,
            column + 2,
            column + 2
        )
    };
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{}{}{}{}</xdr:wsDr>"#,
        anchor("", 1, 6),
        anchor(r#" editAs="oneCell""#, 4, 6),
        anchor(r#" editAs="absolute""#, 7, 6),
        anchor("", 10, 4)
    );
    let book = with_part(
        with_part(
            with_part(
                fixture(None, false),
                "xl/worksheets/sheet1.xml",
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><drawing r:id="d1"/></worksheet>"#,
            ),
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="d1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#,
        ),
        "xl/drawings/drawing1.xml",
        &drawing,
    );
    let rows = |at: u32, count: u32, kind: &str| -> Vec<u32> {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.xlsx");
        Workbook::from_bytes(book.clone())
            .unwrap()
            .patch_with_operations(
                &out,
                &[json!({"id":"o","sheet":"日本語","reason":"t","kind":kind,"at":at,"count":count})],
                &[],
            )
            .unwrap();
        let drawing = package_part(&std::fs::read(&out).unwrap(), "xl/drawings/drawing1.xml");
        regex::Regex::new(r"<xdr:row>(\d+)</xdr:row>")
            .unwrap()
            .captures_iter(&drawing)
            .map(|c| c[1].parse().unwrap())
            .collect()
    };
    // [from, to] rows (0-based) of: move and size, move only, fixed, edge end.
    assert_eq!(rows(7, 2, "insert_rows"), [1, 6, 1, 6, 1, 6, 1, 4]);
    assert_eq!(rows(5, 2, "insert_rows"), [1, 8, 1, 6, 1, 6, 1, 4]);
    assert_eq!(rows(2, 1, "insert_rows"), [2, 7, 2, 7, 1, 6, 2, 5]);
    assert_eq!(rows(5, 3, "delete_rows"), [1, 4, 1, 6, 1, 6, 1, 4]);
}

/// A column inserted right after a hidden one is shown, as Excel does; the
/// hidden column stays hidden. `style_from` is for rows only.
#[test]
fn columns_inserted_after_a_hidden_column_are_shown() {
    let book = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols><col min="1" max="1" width="20" customWidth="1"/><col min="3" max="3" width="0" hidden="1" customWidth="1"/></cols><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="C1"><v>3</v></c><c r="D1"><v>4</v></c></row></sheetData></worksheet>"#,
    );
    let insert = |at: u32| json!({"id":"c","sheet":"日本語","reason":"t","kind":"insert_columns","at":at,"count":1});
    let (sheet, _) = patched_sheet(book.clone(), &[insert(4)], &[]);
    assert!(
        sheet.contains(r#"<cols><col min="1" max="1" width="20" customWidth="1"/><col min="3" max="3" width="0" hidden="1" customWidth="1"/></cols>"#),
        "{sheet}"
    );
    // A visible column's width still carries over to a column inserted after it.
    let (sheet, _) = patched_sheet(book.clone(), &[insert(2)], &[]);
    assert!(
        sheet.contains(r#"<col min="1" max="2" width="20" customWidth="1"/>"#),
        "{sheet}"
    );
    let mut styled = insert(2);
    styled["style_from"] = json!(1);
    let error = Workbook::from_bytes(book)
        .unwrap()
        .patch_with_operations(
            &tempfile::tempdir().unwrap().path().join("o.xlsx"),
            &[styled],
            &[],
        )
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("style_from applies to insert_rows only"),
        "{error}"
    );
}

/// Like Excel, an insertion that would push cells off the sheet is refused.
#[test]
fn insertions_that_push_cells_off_the_sheet_are_refused() {
    let book = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="XFD1"><v>1</v></c></row><row r="1048576"><c r="A1048576"><v>2</v></c></row></sheetData></worksheet>"#,
    );
    for (kind, expected) in [
        ("insert_rows", "would push row 1048576 past the last row"),
        (
            "insert_columns",
            "would push column XFD past the last column",
        ),
    ] {
        let error = Workbook::from_bytes(book.clone())
            .unwrap()
            .patch_with_operations(
                &tempfile::tempdir().unwrap().path().join("o.xlsx"),
                &[json!({"id":"o","sheet":"日本語","reason":"t","kind":kind,"at":1,"count":1})],
                &[],
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
}

/// ISO dates (`t="d"`) read as the serial Excel shows them by, `<b val="false"/>`
/// is not bold, and a picture placed in a cell (rich data) is reported instead
/// of passing for the `#VALUE!` its cell stores.
#[test]
fn iso_dates_bold_switches_and_in_cell_pictures_read_as_excel_shows_them() {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let book = with_part(
        with_part(
            fixture(None, false),
            "xl/styles.xml",
            &format!(
                r#"<styleSheet xmlns="{MAIN}"><fonts count="2"><font/><font><b val="false"/></font></fonts><cellXfs count="2"><xf numFmtId="0" fontId="0"/><xf numFmtId="14" fontId="1"/></cellXfs></styleSheet>"#
            ),
        ),
        "xl/worksheets/sheet1.xml",
        &format!(
            r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1" t="d" s="1"><v>2024-01-15</v></c><c r="B1" t="d"><v>2024-01-15T12:00:00Z</v></c><c r="C1" t="d"><v>1900-01-01</v></c><c r="D1" t="e" vm="1"><v>#VALUE!</v></c></row></sheetData></worksheet>"#
        ),
    );
    let workbook = Workbook::from_bytes(book.clone()).unwrap();
    let sheets = workbook.sheet_values();
    let cells = sheets[0]["cells"].as_array().unwrap();
    assert_eq!(cells[0]["value"], json!(45306));
    assert_eq!(cells[0]["type"], "number");
    assert_eq!(cells[0]["style"]["bold"], false);
    assert_eq!(cells[1]["value"], json!(45306.5));
    assert_eq!(cells[2]["value"], json!(1));
    assert_eq!(workbook.rich_values, ["日本語!D1"]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rich.xlsx");
    std::fs::write(&path, book).unwrap();
    let note = arp4_cli::document_source::Source::open(&path)
        .unwrap()
        .note();
    assert!(
        note.contains("セル内の画像") && note.contains("日本語!D1"),
        "{note}"
    );
}

/// A workbook whose B1:B3 share the formula of B1, over the values in A1:A3.
fn shared_formula_book() -> Vec<u8> {
    with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><f t="shared" ref="B1:B3" si="0">A1*2</f><v>2</v></c></row><row r="2"><c r="A2"><v>2</v></c><c r="B2"><f t="shared" si="0"/><v>4</v></c></row><row r="3"><c r="A3"><v>3</v></c><c r="B3"><f t="shared" si="0"/><v>6</v></c></row></sheetData></worksheet>"#,
    )
}

/// Sets the formula of `cell` in the adopted YAML.
fn set_formula(blocks: &mut serde_json::Value, cell: &str, formula: &str) {
    blocks["formulas"]["rows"][format!("c-1-{cell}")]["formula"] = json!(formula);
}

#[test]
fn formula_edits_replace_the_formula_and_request_recalculation() {
    let parts = export_book_parts(fixture(None, false), |blocks, _| {
        set_formula(blocks, "D1", "=B1*3+1");
    })
    .unwrap();
    let sheet = &parts["xl/worksheets/sheet1.xml"];
    // The cached result of the old formula is gone; Excel computes the new one.
    assert!(sheet.contains(r#"<c r="D1"><f>B1*3+1</f></c>"#), "{sheet}");
    assert!(
        parts["xl/workbook.xml"].contains(r#"fullCalcOnLoad="1""#),
        "{}",
        parts["xl/workbook.xml"]
    );
}

/// Formulas are edited as the YAML shows them, on the original rows; the rows
/// an operation inserts then move their references like every other formula.
#[test]
fn formula_edits_expand_shared_formulas_and_move_with_rows() {
    let parts = export_book_parts(shared_formula_book(), |blocks, operations| {
        set_formula(blocks, "B1", "=A1*10");
        set_formula(blocks, "B3", "=SUM(A1:A3)");
        *operations = json!([sheet_operation("r", "insert_rows", 2)]);
    })
    .unwrap();
    let cells = formulas(&parts["xl/worksheets/sheet1.xml"]);
    assert_eq!(cells["B1"], "A1*10");
    assert_eq!(cells["B3"], "A3*2");
    assert_eq!(cells["B4"], "SUM(A1:A4)");
}

#[test]
fn formula_edits_excel_would_misread_are_rejected() {
    for (formula, message) in [
        ("B1*3", "must be text starting with ="),
        ("=XLOOKUP(B1,A:A,C:C)", "_xlfn.XLOOKUP"),
        (
            "=_xlfn._xlws.FILTER(A:A,B:B)",
            "enter this formula in Excel",
        ),
        ("=SUM(B1", "( is not closed"),
    ] {
        let error = export_book_parts(fixture(None, false), |blocks, _| {
            set_formula(blocks, "D1", formula);
        })
        .unwrap_err();
        assert!(error.contains(message), "{formula}: {error}");
    }
    let error = export_book_parts(fixture(None, false), |blocks, operations| {
        *operations = json!([sheet_operation("drop", "delete_rows", 1)]);
        blocks["table-1"]["rows"]
            .as_object_mut()
            .unwrap()
            .remove("r1");
        set_formula(blocks, "D1", "=B1*3");
    })
    .unwrap_err();
    assert!(
        error.contains("unknown row identity: deleted by operations or unmapped (日本語 r1)"),
        "{error}"
    );
}

/// A workbook whose table 注文 (A1:B4) has a header row and a totals row with a
/// label under 品目 and a sum under 数量, used by 合計 in D1.
fn totals_table_book() -> Vec<u8> {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let book = with_part(
        fixture(None, false),
        "xl/worksheets/sheet1.xml",
        &format!(
            r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>品目</t></is></c><c r="B1" t="inlineStr"><is><t>数量</t></is></c><c r="D1"><f>SUM(注文[数量])</f><v>5</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>a</t></is></c><c r="B2"><v>2</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>b</t></is></c><c r="B3"><v>3</v></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>合計</t></is></c><c r="B4"><f>SUBTOTAL(109,注文[数量])</f><v>5</v></c></row></sheetData><tableParts count="1"><tablePart r:id="t1"/></tableParts></worksheet>"#
        ),
    );
    let book = with_part(
        book,
        "xl/worksheets/_rels/sheet1.xml.rels",
        &format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="t1" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#
        ),
    );
    with_part(
        book,
        "xl/tables/table1.xml",
        &format!(
            r#"<table xmlns="{MAIN}" id="1" name="注文" displayName="注文" ref="A1:B4" totalsRowCount="1"><autoFilter ref="A1:B3"/><tableColumns count="2"><tableColumn id="1" name="品目" totalsRowLabel="合計"/><tableColumn id="2" name="数量" totalsRowFunction="sum"/></tableColumns></table>"#
        ),
    )
}

#[test]
fn yaml_table_headers_and_totals_labels_are_written_with_the_table() {
    let parts = export_book_parts(totals_table_book(), |blocks, _| {
        blocks["table-1"]["rows"]["r1"]["B"] = json!("個数");
        blocks["table-1"]["rows"]["r4"]["A"] = json!("総計");
    })
    .unwrap();
    let table = &parts["xl/tables/table1.xml"];
    assert!(
        table.contains(r#"<tableColumn id="1" name="品目" totalsRowLabel="総計"/>"#)
            && table.contains(r#"<tableColumn id="2" name="個数" totalsRowFunction="sum"/>"#),
        "{table}"
    );
    let cells = formulas(&parts["xl/worksheets/sheet1.xml"]);
    assert_eq!(cells["D1"], "SUM(注文[個数])");
    assert_eq!(cells["B4"], "SUBTOTAL(109,注文[個数])");

    for (row, column, value, message) in [
        ("r1", "B", json!("品目"), "two columns named"),
        // The total's formula is the only element of its cell.
        ("r4", "B", json!(10), "duplicate element cell ID"),
    ] {
        let error = export_book_parts(totals_table_book(), |blocks, _| {
            blocks["table-1"]["rows"][row][column] = value;
        })
        .unwrap_err();
        assert!(error.contains(message), "{row}{column}: {error}");
    }
}

/// A workbook with notes on B5 and C6, a threaded comment on C6 and a check
/// box (VML, control anchor and properties) over E3:F4 linked to N3.
fn sheet_objects_book() -> Vec<u8> {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let note = |row: u32, column: u32, anchor: &str| {
        format!(
            r##"<v:shape id="_x0000_s{}" type="#_x0000_t202" style='position:absolute;visibility:hidden'><v:textbox><div style='text-align:left'></div></v:textbox><x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>
    {anchor}</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{row}</x:Row><x:Column>{column}</x:Column></x:ClientData></v:shape>"##,
            1025 + row
        )
    };
    let vml = format!(
        r##"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel">{}{}<v:shape id="_x0000_s1027" type="#_x0000_t201"><v:textbox><div style='text-align:left'><font face="Meiryo UI">チェック<br>3</font></div></v:textbox><x:ClientData ObjectType="Checkbox"><x:SizeWithCells/><x:Anchor>
    4, 0, 2, 0, 5, 12, 3, 1</x:Anchor><x:FmlaLink>$N$3</x:FmlaLink></x:ClientData></v:shape></xml>"##,
        note(4, 1, "2, 12, 3, 16, 4, 5, 6, 19"),
        note(5, 2, "3, 12, 4, 16, 5, 5, 7, 19")
    );
    let parts = [
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}" xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"><sheetData><row r="1"><c r="B1"><v>10</v></c></row><row r="5"><c r="B5"><v>5</v></c><c r="C5"><v>1</v></c></row><row r="6"><c r="C6"><v>6</v></c></row></sheetData><legacyDrawing r:id="v1"/><controls><control shapeId="1027" r:id="c1" name="Check Box 3"><controlPr><anchor moveWithCells="1"><from><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></from><to><xdr:col>5</xdr:col><xdr:colOff>91440</xdr:colOff><xdr:row>3</xdr:row><xdr:rowOff>7620</xdr:rowOff></to></anchor></controlPr></control></controls></worksheet>"#
            ),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="v1" Type="{REL}/vmlDrawing" Target="../drawings/vmlDrawing1.vml"/><Relationship Id="m1" Type="{REL}/comments" Target="../comments1.xml"/><Relationship Id="t1" Type="http://schemas.microsoft.com/office/2017/10/relationships/threadedComment" Target="../threadedComments/threadedComment1.xml"/><Relationship Id="c1" Type="{REL}/ctrlProp" Target="../ctrlProps/ctrlProp1.xml"/></Relationships>"#
            ),
        ),
        ("xl/drawings/vmlDrawing1.vml", vml),
        (
            "xl/comments1.xml",
            format!(
                r#"<comments xmlns="{MAIN}"><authors><author>a</author></authors><commentList><comment ref="B5" authorId="0"><text><t>note on B5</t></text></comment><comment ref="C6" authorId="0"><text><t>thread on C6</t></text></comment></commentList></comments>"#
            ),
        ),
        (
            "xl/threadedComments/threadedComment1.xml",
            r#"<ThreadedComments xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments"><threadedComment ref="C6" id="{1}"><text>thread on C6</text></threadedComment></ThreadedComments>"#.to_owned(),
        ),
        (
            "xl/ctrlProps/ctrlProp1.xml",
            r#"<formControlPr xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" objectType="CheckBox" fmlaLink="$N$3"/>"#.to_owned(),
        ),
    ];
    parts
        .into_iter()
        .fold(fixture(None, false), |book, (name, content)| {
            with_part(book, name, &content)
        })
}

#[test]
fn notes_comments_and_form_controls_move_with_rows() {
    let book = Workbook::from_bytes(sheet_objects_book()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("inserted.xlsx");
    book.patch_with_operations(&out, &[insert_rows(3, None)], &[])
        .unwrap();
    let parts = read_parts(&out);
    let comments = &parts["xl/comments1.xml"];
    assert!(
        comments.contains(r#"ref="B6""#) && comments.contains(r#"ref="C7""#),
        "{comments}"
    );
    assert!(parts["xl/threadedComments/threadedComment1.xml"].contains(r#"ref="C7""#));
    let vml = &parts["xl/drawings/vmlDrawing1.vml"];
    // Notes keep their boxes where they are (MoveWithCells) but follow their cell.
    assert!(
        vml.contains("<x:Row>5</x:Row><x:Column>1</x:Column>"),
        "{vml}"
    );
    assert!(vml.contains("2, 12, 3, 16, 4, 5, 6, 19"), "{vml}");
    // The check box moves without sizing (SizeWithCells), and its link follows N3.
    assert!(
        vml.contains("\n    4, 0, 3, 0, 5, 12, 4, 1</x:Anchor>"),
        "{vml}"
    );
    assert!(vml.contains("<x:FmlaLink>$N$4</x:FmlaLink>"), "{vml}");
    assert!(vml.contains("チェック<br>3"), "{vml}");
    assert!(parts["xl/ctrlProps/ctrlProp1.xml"].contains(r#"fmlaLink="$N$4""#));
    let sheet = &parts["xl/worksheets/sheet1.xml"];
    assert!(
        sheet.contains("<from><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>3</xdr:row>")
            && sheet.contains(
                "<to><xdr:col>5</xdr:col><xdr:colOff>91440</xdr:colOff><xdr:row>4</xdr:row>"
            ),
        "{sheet}"
    );

    // Deleting row 5 deletes the note on B5 with its shape.
    let out = dir.path().join("deleted.xlsx");
    book.patch_with_operations(
        &out,
        &[json!({"id":"drop","sheet":"日本語","reason":"test","kind":"delete_rows","at":5,"count":1})],
        &[],
    )
    .unwrap();
    let parts = read_parts(&out);
    let comments = &parts["xl/comments1.xml"];
    assert!(
        !comments.contains("note on B5") && comments.contains(r#"ref="C5""#),
        "{comments}"
    );
    let vml = &parts["xl/drawings/vmlDrawing1.vml"];
    assert_eq!(vml.matches("ObjectType=\"Note\"").count(), 1, "{vml}");
    assert!(
        vml.contains("<x:Row>4</x:Row><x:Column>2</x:Column>"),
        "{vml}"
    );
    assert!(parts["xl/threadedComments/threadedComment1.xml"].contains(r#"ref="C5""#));
}

/// A workbook whose sheet draws one shape (id 2) with the lines 受注処理
/// (bold 受注 + 処理) and 担当: 営業.
fn shape_book() -> Vec<u8> {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let parts = [
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><drawing r:id="d1"/></worksheet>"#
            ),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="d1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/drawings/drawing1.xml",
            r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Box"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"/></xdr:spPr><xdr:txBody><a:bodyPr/><a:p><a:r><a:rPr b="1"/><a:t>受注</a:t></a:r><a:r><a:t>処理</a:t></a:r></a:p><a:p><a:r><a:t>担当: 営業</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#.to_owned(),
        ),
    ];
    parts
        .into_iter()
        .fold(fixture(None, false), |book, (name, content)| {
            with_part(book, name, &content)
        })
}

#[test]
fn yaml_shape_text_is_written_run_by_run_on_each_line() {
    let parts = export_book_parts(shape_book(), |blocks, _| {
        assert_eq!(
            blocks["shapes"]["rows"]["shape-2"]["text"],
            "受注処理\n担当: 営業"
        );
        blocks["shapes"]["rows"]["shape-2"]["text"] = json!("受注確認\n担当: 営業部");
    })
    .unwrap();
    let drawing = &parts["xl/drawings/drawing1.xml"];
    // The bold run keeps its text; only the runs that change are rewritten.
    assert!(
        drawing.contains(r#"<a:r><a:rPr b="1"/><a:t>受注</a:t></a:r><a:r><a:t>確認</a:t></a:r></a:p><a:p><a:r><a:t>担当: 営業部</a:t></a:r>"#),
        "{drawing}"
    );
    for (text, message) in [
        ("受注確認担当: 営業", "must keep its 1 line break"),
        ("受注確認\n担当\n営業", "must keep its 1 line break"),
    ] {
        let error = export_book_parts(shape_book(), |blocks, _| {
            blocks["shapes"]["rows"]["shape-2"]["text"] = json!(text);
        })
        .unwrap_err();
        assert!(error.contains(message), "{text}: {error}");
    }
}

/// Excel writes mergeCells in its own order on save. The extraction keeps the
/// ranges sorted, so a save that only reorders them, with one value edited,
/// still reimports as that one edit.
#[test]
fn merge_ranges_reordered_by_excel_reimport_as_the_same_structure() {
    use arp4_cli::documents::Store;
    use std::fs;

    let book = |merges: &str, quantity: u32| {
        with_part(
            fixture(None, false),
            "xl/worksheets/sheet1.xml",
            &format!(
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>区分</t></is></c><c r="B1" t="inlineStr"><is><t>項目</t></is></c><c r="C1" t="inlineStr"><is><t>数量</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>グループ1</t></is></c><c r="B2" t="inlineStr"><is><t>a</t></is></c><c r="C2"><v>{quantity}</v></c></row><row r="3"><c r="B3" t="inlineStr"><is><t>b</t></is></c><c r="C3"><v>2</v></c></row><row r="4"><c r="B4" t="inlineStr"><is><t>c</t></is></c><c r="C4"><v>3</v></c></row><row r="5"><c r="A5" t="inlineStr"><is><t>合計</t></is></c></row></sheetData><mergeCells count="2">{merges}</mergeCells></worksheet>"#
            ),
        )
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = root.join("docs/book.xlsx");
    Store::init(root, "docs").unwrap();
    fs::write(
        &path,
        book(r#"<mergeCell ref="A5:B5"/><mergeCell ref="A2:A4"/>"#, 1),
    )
    .unwrap();
    assert_eq!(
        Workbook::open(&path).unwrap().sheets[0]["merges"],
        json!(["A2:A4", "A5:B5"])
    );
    let store = Store::open(root).unwrap();
    store.import(&path).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "merge order test").unwrap();
    store.record("book.xlsx", "test", "test", &prompt).unwrap();
    store.adopt("book.xlsx").unwrap();

    fs::write(
        &path,
        book(r#"<mergeCell ref="A2:A4"/><mergeCell ref="A5:B5"/>"#, 5),
    )
    .unwrap();
    let imported = store.import(&path).unwrap();
    assert_eq!(imported["document_id"], "book.xlsx", "{imported}");
    let proposal = root.join(".arp/changes/book.xlsx/content/日本語.yml");
    assert!(
        fs::read_to_string(&proposal).unwrap().contains(": 5\n"),
        "the edited value is read: {}",
        fs::read_to_string(&proposal).unwrap()
    );
}

/// A structure journal recording nothing is not stored: inspection makes it
/// for a reimported version instead of keeping the hashes of the version it
/// was made for.
#[test]
fn an_empty_structure_journal_names_the_reimported_version() {
    use arp4_cli::documents::Store;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = root.join("docs/book.xlsx");
    Store::init(root, "docs").unwrap();
    fs::write(&path, grouped_book()).unwrap();
    let store = Store::open(root).unwrap();
    store.import(&path).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "empty journal test").unwrap();
    store.record("book.xlsx", "test", "test", &prompt).unwrap();
    store.adopt("book.xlsx").unwrap();

    let edited = grouped_book_sheet().replace("<c r=\"C2\"><v>1</v>", "<c r=\"C2\"><v>7</v>");
    fs::write(
        &path,
        with_part(fixture(None, false), "xl/worksheets/sheet1.xml", &edited),
    )
    .unwrap();
    store.import(&path).unwrap();
    let proposal = root.join(".arp/changes/book.xlsx");
    let document =
        document_fixture::read(&proposal.join("document.yml"), Some("document")).unwrap();
    let stored = document_fixture::read(&proposal.join("mappings.yml"), Some("mappings")).unwrap();
    assert!(stored.get("interpretation").is_none(), "{stored}");
    let inspected = store.inspect(&proposal, false).unwrap();
    let journal = &inspected.mappings["interpretation"];
    assert_eq!(journal["source_sha256"], document["source"]["sha256"]);
    assert_eq!(journal["baseline_extraction_hash"], document["extraction"]);
}

/// The extraction record keeps each cell on one line. A record in another
/// encoding, as the format before this one wrote, is refused with the way to
/// make it again rather than read with a key its encoding no longer gives.
#[test]
fn an_extraction_record_not_stored_one_cell_per_line_is_refused() {
    use arp4_cli::documents::Store;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = root.join("docs/book.xlsx");
    Store::init(root, "docs").unwrap();
    fs::write(&path, grouped_book()).unwrap();
    let store = Store::open(root).unwrap();
    store.import(&path).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "record encoding test").unwrap();
    store.record("book.xlsx", "test", "test", &prompt).unwrap();
    store.adopt("book.xlsx").unwrap();
    let current = store.document("book.xlsx").unwrap();
    let record = current.join("extraction.json");
    let stored = fs::read_to_string(&record).unwrap();
    assert!(
        stored.contains("\n        {\"address\": \"A1\", "),
        "one cell per line: {stored}"
    );
    store.inspect(&current, false).unwrap();

    let extraction: serde_json::Value = serde_json::from_str(&stored).unwrap();
    let pretty = arp4_cli::data::encoded(&extraction);
    fs::write(&record, &pretty).unwrap();
    let meta = current.join("document.yml");
    let mut document = document_fixture::read(&meta, Some("document")).unwrap();
    document["extraction"] = json!(arp4_cli::data::hash(&pretty));
    document_fixture::write(&meta, &document).unwrap();
    let error = format!("{:#}", store.inspect(&current, false).err().unwrap());
    assert!(error.contains("not stored one cell per line"), "{error}");
    assert!(error.contains("documents import --force"), "{error}");
}

#[test]
fn ranges_spanning_the_sheet_are_not_written_out_cell_by_cell() {
    // A merged range over the whole sheet, and the columns hidden again and
    // again: a small file that names billions of cells.
    let sheet = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols>{}</cols><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c></row><row r="3"><c r="C3"><v>3</v></c></row></sheetData><mergeCells><mergeCell ref="A1:XFD1048576"/></mergeCells></worksheet>"#,
        r#"<col min="1" max="16384" width="9" hidden="1"/><col min="3" max="5" width="9" hidden="1"/>"#
            .repeat(2000)
    );
    let book = with_part(fixture(None, false), "xl/worksheets/sheet1.xml", &sheet);
    let sheets = Workbook::from_bytes(book).unwrap().sheet_values();
    let hidden = sheets[0]["hidden_columns"].as_array().unwrap();
    assert_eq!(hidden.len(), 16_384);
    assert_eq!((&hidden[0], &hidden[16_383]), (&json!("A"), &json!("XFD")));
    assert_eq!(sheets[0]["merges"], json!(["A1:XFD1048576"]));
}
