//! Reusable, deterministic fixture writer. No dependency on ARP's Excel parser.
mod edge_scenarios;
mod mixed;
mod scenarios;
pub use mixed::generate_mixed;

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Write},
    path::Path,
};
use zip::{ZipWriter, write::SimpleFileOptions};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\r', "&#13;")
}

fn col(mut n: usize) -> String {
    let mut result = String::new();
    while n > 0 {
        n -= 1;
        result.insert(0, (b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    result
}

fn addr(row: usize, column: usize) -> String {
    format!("{}{row}", col(column))
}
fn range(r: usize, c: usize, h: usize, w: usize) -> String {
    format!("{}:{}", addr(r, c), addr(r + h - 1, c + w - 1))
}

#[derive(Default)]
struct Sheet {
    name: String,
    cells: BTreeMap<(usize, usize), (String, usize)>,
    merges: Vec<String>,
    breaks: Vec<usize>,
    hidden_rows: Vec<usize>,
    tables: Vec<Value>,
    last_row: usize,
}

impl Sheet {
    fn new(name: &str, title: &str, document: &str) -> Self {
        let mut s = Self {
            name: name.into(),
            ..Self::default()
        };
        s.text(1, 1, 2, 24, title, 1);
        s.text(
            3,
            1,
            1,
            12,
            &format!("受発注・在庫管理システム / {document}"),
            0,
        );
        s.text(3, 13, 1, 12, "版数 1.2　作成日 2026/09/01　【架空資料】", 0);
        s.text(
            4,
            1,
            1,
            24,
            "対象：国内販売業務　　作成：業務設計担当　　確認：品質管理担当",
            0,
        );
        s
    }

    fn text(&mut self, r: usize, c: usize, h: usize, w: usize, value: &str, style: usize) {
        assert!(h > 0 && w > 0 && c + w <= 25);
        for row in r..r + h {
            for column in c..c + w {
                assert!(
                    self.cells
                        .insert((row, column), (String::new(), style))
                        .is_none(),
                    "overlap at {}",
                    addr(row, column)
                );
            }
        }
        self.cells.get_mut(&(r, c)).unwrap().0 = format!(
            " t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is>",
            escape(value)
        );
        if h > 1 || w > 1 {
            self.merges.push(range(r, c, h, w));
        }
        self.last_row = self.last_row.max(r + h - 1);
    }

    fn scalar(&mut self, r: usize, c: usize, body: &str, style: usize) {
        self.cells.insert((r, c), (format!(">{body}"), style));
        self.last_row = self.last_row.max(r);
    }

    // Header and data placement are separate from the scenario's business records.
    fn table(&mut self, spec: Table<'_>) -> usize {
        let Table {
            id,
            title,
            row,
            column,
            widths,
            headers,
            records,
            tall,
            split,
            grouped,
        } = spec;
        assert_eq!(widths.len(), headers.len());
        assert!(records.iter().all(|r| r.len() == headers.len()));
        let total: usize = widths.iter().sum();
        self.text(row, column, 1, total, title, 1);
        let mut cursor = row + 1;
        let mut header_regions = vec![];
        if grouped {
            self.text(cursor, column, 1, widths[0], "識別", 2);
            self.text(
                cursor,
                column + widths[0],
                1,
                total - widths[0],
                "定義・確認事項",
                2,
            );
            header_regions.push(range(cursor, column, 1, total));
            cursor += 1;
        }
        let header_row = cursor;
        self.header(cursor, column, widths, headers);
        header_regions.push(range(cursor, column, 1, total));
        cursor += 1;
        let mut expected = vec![];
        let mut repeated = vec![];
        for (index, record) in records.iter().enumerate() {
            if split && index == records.len() / 2 {
                self.breaks.push(cursor - 1); // OOXML break ID: break after this row.
                self.header(cursor, column, widths, headers);
                repeated.push(range(cursor, column, 1, total));
                cursor += 1;
            }
            let height = if tall && index % 2 == 0 { 2 } else { 1 };
            let mut c = column;
            let mut fields = vec![];
            for (j, value) in record.iter().enumerate() {
                self.text(
                    cursor,
                    c,
                    height,
                    widths[j],
                    value,
                    if index % 2 == 0 { 3 } else { 4 },
                );
                fields.push(json!({"header":headers[j],"value":value,"anchor":addr(cursor,c),"range":range(cursor,c,height,widths[j])}));
                c += widths[j];
            }
            expected.push(json!({"record":index+1,"fields":fields}));
            cursor += height;
            if tall && index == 1 {
                for c in column..column + total {
                    self.text(cursor, c, 1, 1, "", 3);
                }
                cursor += 1; // A ruled, empty row is not a record or a table boundary.
            }
        }
        self.tables.push(json!({"id":id,"title":title,"range":range(row,column,cursor-row,total),
            "header_row":header_row,"header_regions":header_regions,"repeated_headers":repeated,
            "records":expected,"features":{"multirow_records":tall,"manual_page_break":split,"grouped_headers":grouped}}));
        cursor
    }

    fn header(&mut self, row: usize, column: usize, widths: &[usize], headers: &[&str]) {
        let mut c = column;
        for (width, text) in widths.iter().zip(headers) {
            self.text(row, c, 1, *width, text, 2);
            c += width;
        }
    }

    fn xml(&self) -> String {
        let mut x = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><worksheet xmlns=\"{NS}\"><dimension ref=\"A1:X{}\"/><sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"6\" topLeftCell=\"A7\" activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews><sheetFormatPr defaultRowHeight=\"27\"/><cols><col min=\"1\" max=\"24\" width=\"5\" customWidth=\"1\"/></cols><sheetData>",
            self.last_row
        );
        for r in 1..=self.last_row {
            x.push_str(&format!(
                "<row r=\"{r}\" ht=\"27\" customHeight=\"1\"{}>",
                if self.hidden_rows.contains(&r) {
                    " hidden=\"1\""
                } else {
                    ""
                }
            ));
            for ((_, c), (body, style)) in self.cells.range((r, 0)..=(r, usize::MAX)) {
                x.push_str(&format!("<c r=\"{}\" s=\"{style}\"", addr(r, *c)));
                if body.is_empty() {
                    x.push_str("/>");
                } else {
                    x.push_str(body);
                    x.push_str("</c>");
                }
            }
            x.push_str("</row>");
        }
        x.push_str("</sheetData>");
        if !self.merges.is_empty() {
            x.push_str(&format!("<mergeCells count=\"{}\">", self.merges.len()));
            for m in &self.merges {
                x.push_str(&format!("<mergeCell ref=\"{m}\"/>"));
            }
            x.push_str("</mergeCells>");
        }
        x.push_str("<printOptions horizontalCentered=\"1\"/><pageMargins left=\"0.25\" right=\"0.25\" top=\"0.4\" bottom=\"0.4\" header=\"0.2\" footer=\"0.2\"/><pageSetup paperSize=\"9\" scale=\"65\" orientation=\"landscape\"/><headerFooter><oddHeader>&amp;C受発注・在庫管理システム（架空）</oddHeader><oddFooter>&amp;L社内検証用&amp;R&amp;P / &amp;N</oddFooter></headerFooter>");
        if !self.breaks.is_empty() {
            x.push_str(&format!(
                "<rowBreaks count=\"{}\" manualBreakCount=\"{}\">",
                self.breaks.len(),
                self.breaks.len()
            ));
            for id in &self.breaks {
                x.push_str(&format!(
                    "<brk id=\"{id}\" min=\"0\" max=\"16383\" man=\"1\"/>"
                ));
            }
            x.push_str("</rowBreaks>");
        }
        x.push_str("</worksheet>");
        x
    }
}

struct Table<'a> {
    id: &'a str,
    title: &'a str,
    row: usize,
    column: usize,
    widths: &'a [usize],
    headers: &'a [&'a str],
    records: &'a [Vec<&'a str>],
    tall: bool,
    split: bool,
    grouped: bool,
}

fn styles() -> String {
    let mut x = format!(
        "<styleSheet xmlns=\"{NS}\"><numFmts count=\"2\"><numFmt numFmtId=\"164\" formatCode=\"000000\"/><numFmt numFmtId=\"165\" formatCode=\"[$-411]ggge&amp;quot;年&amp;quot;m&amp;quot;月&amp;quot;d&amp;quot;日&amp;quot;\"/></numFmts>"
    );
    x.push_str("<fonts count=\"3\"><font><sz val=\"10\"/><name val=\"Meiryo\"/></font><font><b/><sz val=\"14\"/><name val=\"Meiryo\"/></font><font><b/><color rgb=\"FFFFFFFF\"/><sz val=\"10\"/><name val=\"Meiryo\"/></font></fonts><fills count=\"4\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill><fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF305070\"/><bgColor indexed=\"64\"/></patternFill></fill><fill><patternFill patternType=\"solid\"><fgColor rgb=\"FFF0F4F8\"/><bgColor indexed=\"64\"/></patternFill></fill></fills><borders count=\"2\"><border><left/><right/><top/><bottom/><diagonal/></border><border><left style=\"thin\"><color rgb=\"FF808080\"/></left><right style=\"thin\"><color rgb=\"FF808080\"/></right><top style=\"thin\"><color rgb=\"FF808080\"/></top><bottom style=\"thin\"><color rgb=\"FF808080\"/></bottom><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"8\">");
    for (font, fill, border, num) in [
        (0, 0, 0, 0),
        (1, 0, 0, 0),
        (2, 2, 1, 0),
        (0, 0, 1, 0),
        (0, 3, 1, 0),
        (0, 0, 1, 164),
        (0, 0, 1, 165),
        (0, 0, 1, 3),
    ] {
        x.push_str(&format!("<xf numFmtId=\"{num}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\" xfId=\"0\" applyAlignment=\"1\" applyNumberFormat=\"1\"><alignment vertical=\"center\" wrapText=\"1\"/></xf>"));
    }
    x.push_str("</cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>");
    x.replace("&amp;quot;", "&quot;")
}

fn workbook(sheets: &[Sheet]) -> Result<Vec<u8>> {
    let mut parts = BTreeMap::new();
    let mut content = String::from(
        "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    );
    let rel_ns = "http://schemas.openxmlformats.org/package/2006/relationships";
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let mut rels = format!(
        "<Relationships xmlns=\"{rel_ns}\"><Relationship Id=\"styles\" Type=\"{office}/styles\" Target=\"styles.xml\"/>"
    );
    let mut book = format!(
        "<workbook xmlns=\"{NS}\" xmlns:r=\"{office}\"><bookViews><workbookView/></bookViews><sheets>"
    );
    let mut names = String::new();
    for (i, s) in sheets.iter().enumerate() {
        let n = i + 1;
        book.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"r{n}\"/>",
            escape(&s.name)
        ));
        rels.push_str(&format!("<Relationship Id=\"r{n}\" Type=\"{office}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"));
        content.push_str(&format!("<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"));
        let sheet_name = escape(&s.name.replace('\'', "''"));
        names.push_str(&format!("<definedName name=\"_xlnm.Print_Area\" localSheetId=\"{i}\">'{sheet_name}'!$A$1:$X${}</definedName><definedName name=\"_xlnm.Print_Titles\" localSheetId=\"{i}\">'{sheet_name}'!$1:$4</definedName>",s.last_row));
        parts.insert(format!("xl/worksheets/sheet{n}.xml"), s.xml());
    }
    book.push_str(&format!("</sheets><definedNames>{names}</definedNames><calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/></workbook>"));
    rels.push_str("</Relationships>");
    content.push_str("</Types>");
    parts.insert("[Content_Types].xml".into(), content);
    parts.insert("_rels/.rels".into(),format!("<Relationships xmlns=\"{rel_ns}\"><Relationship Id=\"r1\" Type=\"{office}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"));
    parts.insert("xl/workbook.xml".into(), book);
    parts.insert("xl/_rels/workbook.xml.rels".into(), rels);
    parts.insert("xl/styles.xml".into(), styles());
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        // Validate generated XML before publishing a workbook.
        roxmltree::Document::parse(&data)?;
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        zip.write_all(data.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

pub fn generate(output: &Path) -> Result<Value> {
    write_corpus(output, scenarios::books())
}

pub fn generate_edges(output: &Path) -> Result<Value> {
    let development = write_corpus(&output.join("development"), edge_scenarios::development())?;
    let holdout = write_corpus(&output.join("holdout"), edge_scenarios::holdout())?;
    Ok(json!({"development":development,"holdout":holdout}))
}

fn write_corpus(output: &Path, definitions: Vec<(String, Vec<Sheet>)>) -> Result<Value> {
    fs::create_dir_all(output)?;
    let mut books = vec![];
    for (filename, sheets) in definitions {
        let bytes = workbook(&sheets)?;
        let path = output.join(&filename);
        // Only replace byte-identical prior output, so manual fixture edits aren't lost.
        if path.exists() {
            ensure!(
                fs::read(&path)? == bytes,
                "output differs: {}; choose a new output directory",
                path.display()
            );
        } else {
            fs::write(&path, &bytes)?;
        }
        books.push(json!({"file":filename,"sheets":sheets.iter().map(|s| json!({"name":s.name,"tables":s.tables,"merges":s.merges,"manual_breaks_after_rows":s.breaks,"hidden_rows":s.hidden_rows})).collect::<Vec<_>>()}));
    }
    let tables: usize = books
        .iter()
        .flat_map(|b| b["sheets"].as_array().unwrap())
        .map(|s| s["tables"].as_array().unwrap().len())
        .sum();
    let count = books.len();
    let sheet_count: usize = books
        .iter()
        .map(|b| b["sheets"].as_array().unwrap().len())
        .sum();
    let manifest = json!({"fixture_version":1,"synthetic":true,"system":"受発注・在庫管理システム","books":books});
    let data = serde_json::to_vec_pretty(&manifest)?;
    let oracle = output.join("expected.json");
    if oracle.exists() {
        ensure!(
            fs::read(&oracle)? == data,
            "expected.json differs; choose a new output directory"
        );
    } else {
        fs::write(oracle, data)?;
    }
    Ok(
        json!({"output":output,"workbooks":count,"sheets":sheet_count,"logical_tables":tables,"oracle":"expected.json"}),
    )
}
