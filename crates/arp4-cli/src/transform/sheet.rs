//! A new Excel workbook of a document's content: a worksheet for each page,
//! its elements one under another from column A, each table a grid of its
//! records under bold headings with the value of a category merged down the
//! records it heads. Numbers and booleans are written as such, under the
//! number formats of their cells.
use super::package::{self, Package, escape};
use super::{Block, Diagram, Document, Held, Line, Losses, Picture, Table};
use crate::excel::number_format;
use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt::Write as _;

/// The most UTF-16 units Excel takes as the text of a cell.
const LONGEST: usize = 32_767;

/// The formats of the cells, as places among the `cellXfs` of [`STYLES`].
const PLAIN: usize = 0;
const BOLD: usize = 1;
const HEADING: usize = 2;
const CELL: usize = 3;
/// A cell of a record one to three records deep follows [`CELL`].
const DEEPEST: usize = 3;
const NOTE: usize = 7;

/// The parts of `text` a cell takes each, broken where a line ends if a line
/// ends in what fits, and else between two characters.
fn parts(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n");
    let mut parts = vec![];
    let (mut start, mut units, mut line) = (0, 0, None);
    for (at, c) in text.char_indices() {
        if units + c.len_utf16() > LONGEST {
            // The line break itself is what parts the cells.
            let end = line.unwrap_or(at);
            parts.push(text[start..end].to_owned());
            start = line.map_or(end, |end| end + 1);
            units = text[start..at].encode_utf16().count();
            line = None;
        }
        if c == '\n' && at > start {
            line = Some(at);
        }
        units += c.len_utf16();
    }
    parts.push(text[start..].to_owned());
    parts
}

/// A worksheet as it is filled: its rows, the merges and how many texts of
/// it a cell did not take whole.
#[derive(Default)]
struct Sheet {
    rows: Vec<Vec<(usize, Held, usize)>>,
    merges: Vec<String>,
    cut: usize,
}

impl Sheet {
    /// Adds a row of the values `values` from column A, each in its style. A
    /// text longer than a cell takes is cut and counted.
    fn styled(&mut self, values: Vec<(Held, usize)>) {
        let mut row = Vec::with_capacity(values.len());
        for (column, (mut held, style)) in values.into_iter().enumerate() {
            // Only a text of more bytes can have more units.
            if let Value::String(text) = &held.value
                && text.len() > LONGEST
            {
                let mut parts = parts(text);
                self.cut += usize::from(parts.len() > 1);
                held.value = Value::String(parts.swap_remove(0));
            }
            row.push((column, held, style));
        }
        self.rows.push(row);
    }

    /// Adds a row of the texts `values` from column A in the format `style`.
    fn row(&mut self, values: Vec<String>, style: usize) {
        self.styled(
            values
                .into_iter()
                .map(|text| (Held::string(text), style))
                .collect(),
        );
    }

    /// Adds the value `held` in a row of its own: a text longer than a cell
    /// takes goes on in the rows under it.
    fn held(&mut self, held: &Held, style: usize) {
        match &held.value {
            Value::String(text) if text.len() > LONGEST => {
                for part in parts(text) {
                    self.row(vec![part], style);
                }
            }
            _ => self.styled(vec![(held.clone(), style)]),
        }
    }

    fn text(&mut self, text: &str, style: usize) {
        self.held(&Held::string(text), style);
    }

    fn blank(&mut self) {
        if self.rows.last().is_some_and(|row| !row.is_empty()) {
            self.rows.push(vec![]);
        }
    }
}

/// The name of the column at `index`, from 0: A, B, … Z, AA.
fn column_name(index: usize) -> String {
    let mut name = String::new();
    let mut n = index + 1;
    while n > 0 {
        name.insert(0, char::from(b'A' + ((n - 1) % 26) as u8));
        n = (n - 1) / 26;
    }
    name
}

/// The names of the worksheets of pages labelled `labels`: each label as
/// Excel takes a sheet name, at most 31 characters without `[]:*?/\` and
/// no apostrophe at an end, and told from those before it by a number.
fn sheet_names(labels: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for label in labels {
        let cleaned: String = label
            .chars()
            .map(|c| {
                if "[]:*?/\\".contains(c) || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let cleaned = cleaned.trim().trim_matches('\'').to_owned();
        let base = if cleaned.is_empty() {
            "Sheet".to_owned()
        } else {
            cleaned
        };
        let cut = |text: &str, most: usize| text.chars().take(most).collect::<String>();
        let mut name = cut(&base, 31);
        let mut n = 2;
        while names
            .iter()
            .any(|taken| taken.to_lowercase() == name.to_lowercase())
        {
            let suffix = format!(" ({n})");
            name = format!("{}{suffix}", cut(&base, 31 - suffix.chars().count()));
            n += 1;
        }
        names.push(name);
    }
    names
}

/// The Excel workbook of `document`.
pub(super) fn write(document: &Document, losses: &mut Losses) -> Result<Vec<u8>> {
    let labels: Vec<&str> = document
        .pages
        .iter()
        .map(|page| page.label.as_str())
        .collect();
    let names = sheet_names(&labels);
    let mut package = Package::default();
    let mut types = String::from(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#,
    );
    let mut sheets = String::new();
    let mut relationships = vec![];
    let mut styles = Styles::default();
    // A workbook holds a worksheet at least.
    let empty = super::Page {
        label: "Sheet1".into(),
        hidden: false,
        blocks: vec![],
    };
    let pages: Vec<(&super::Page, String)> = if document.pages.is_empty() {
        vec![(&empty, "Sheet1".into())]
    } else {
        document.pages.iter().zip(names).collect()
    };
    // A workbook shows a worksheet at least.
    let all_hidden = pages.iter().all(|(page, _)| page.hidden);
    for (n, (page, name)) in pages.iter().enumerate() {
        let n = n + 1;
        let _ = write!(
            types,
            r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        );
        let state = if page.hidden && !all_hidden {
            r#" state="hidden""#
        } else {
            ""
        };
        let _ = write!(
            sheets,
            r#"<sheet name="{}" sheetId="{n}"{state} r:id="rId{n}"/>"#,
            escape(name)
        );
        relationships.push((
            format!("rId{n}"),
            "worksheet",
            format!("worksheets/sheet{n}.xml"),
        ));
        package.xml(
            &format!("xl/worksheets/sheet{n}.xml"),
            &worksheet(&filled(page, losses), &mut styles, document.date1904),
        );
    }
    types.push_str("</Types>");
    relationships.push((
        format!("rId{}", pages.len() + 1),
        "styles",
        "styles.xml".to_owned(),
    ));
    package.xml("[Content_Types].xml", &types);
    package.relationships(
        "_rels/.rels",
        &[("rId1".into(), "officeDocument", "xl/workbook.xml".into())],
    );
    // A date is written as the number the original counts it by.
    let dates = if document.date1904 {
        r#"<workbookPr date1904="1"/>"#
    } else {
        ""
    };
    package.xml(
        "xl/workbook.xml",
        &format!(
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{}">{dates}<sheets>{sheets}</sheets></workbook>"#,
            package::RELATIONSHIPS
        ),
    );
    package.relationships("xl/_rels/workbook.xml.rels", &relationships);
    package.xml("xl/styles.xml", &styles.xml());
    package.finish()
}

/// The worksheet of `page`: its blocks one under another.
fn filled(page: &super::Page, losses: &mut Losses) -> Sheet {
    let mut sheet = Sheet::default();
    for block in &page.blocks {
        match block {
            Block::Text(held) => {
                if !held.text().trim().is_empty() {
                    sheet.held(held, PLAIN);
                }
            }
            Block::Formula(formula) => sheet.held(formula, PLAIN),
            Block::Table(table) => {
                sheet.blank();
                table_rows(&mut sheet, table);
                sheet.blank();
            }
            Block::Picture(picture) => picture_rows(&mut sheet, picture, losses),
            Block::Diagram(diagram) => diagram_rows(&mut sheet, diagram),
            Block::Checkbox(checkbox) => {
                let mark = match checkbox.checked {
                    Some(true) => "☑",
                    Some(false) => "☐",
                    None => "▣",
                };
                sheet.text(&format!("{mark} {}", checkbox.text), PLAIN);
            }
            Block::Object(_) => {}
            Block::Blank => sheet.blank(),
        }
    }
    while sheet.rows.last().is_some_and(Vec::is_empty) {
        sheet.rows.pop();
    }
    losses.add_many(
        "text_cut",
        "a text in a table is longer than an Excel cell takes (32,767 characters) and is cut there",
        sheet.cut,
    );
    sheet
}

fn table_rows(sheet: &mut Sheet, table: &Table) {
    if let Some(title) = &table.title {
        sheet.held(title, BOLD);
    }
    if !table.columns.is_empty() {
        if let Some(headers) = table.headed() {
            // A heading alone over a column keeps its value, as a year.
            sheet.styled(
                headers
                    .into_iter()
                    .map(|header| {
                        let own = header.own.unwrap_or_else(|| Held::string(header.text));
                        (own, HEADING)
                    })
                    .collect(),
            );
        }
        let first = sheet.rows.len();
        for row in &table.rows {
            let mut under = row.depth;
            let cells = row
                .cells
                .iter()
                .map(|cell| {
                    // A record under another has its first value set in.
                    let mut style = CELL;
                    if under > 0 && !cell.held.value.is_null() && !cell.repeated {
                        style = CELL + under.min(DEEPEST);
                        under = 0;
                    }
                    // The value a category repeats is that of the merged
                    // cell over it.
                    let held = if cell.repeated {
                        Held::default()
                    } else {
                        cell.held.clone()
                    };
                    (held, style)
                })
                .collect();
            sheet.styled(cells);
        }
        // The cells a category's value is repeated over, merged with it.
        for column in 0..table.columns.len() {
            let mut start: Option<usize> = None;
            for n in 0..=table.rows.len() {
                let repeated = table
                    .rows
                    .get(n)
                    .is_some_and(|row| row.cells[column].repeated);
                match (start, repeated) {
                    (None, true) if n > 0 => start = Some(n - 1),
                    (Some(from), false) => {
                        let name = column_name(column);
                        sheet.merges.push(format!(
                            "{name}{}:{name}{}",
                            first + from + 1,
                            first + n
                        ));
                        start = None;
                    }
                    _ => {}
                }
            }
        }
    }
    for note in &table.notes {
        sheet.held(note, NOTE);
    }
}

fn line_rows(sheet: &mut Sheet, lines: &[Line]) {
    for line in lines {
        let mut row = vec![line.line.clone()];
        row.extend(line.text.clone());
        sheet.row(row, PLAIN);
    }
}

fn picture_rows(sheet: &mut Sheet, picture: &Picture, losses: &mut Losses) {
    if picture.asset.is_some() {
        losses.add(
            "picture_left_out",
            "a picture is not placed on a worksheet; what is read of it is written",
        );
    }
    if let Some(description) = &picture.description {
        sheet.text(description, PLAIN);
    }
    // A line of the text a row, its cells parted by tabs.
    for row in super::picture_rows(&picture.text) {
        sheet.row(row.into_iter().map(str::to_owned).collect(), PLAIN);
    }
    for table in &picture.tables {
        sheet.blank();
        for row in table {
            sheet.row(row.clone(), CELL);
        }
        sheet.blank();
    }
    if let Some(chart) = &picture.chart {
        sheet.blank();
        let mut headers = vec!["系列".to_owned()];
        headers.extend(chart.categories.iter().cloned());
        sheet.row(headers, HEADING);
        for (name, values) in &chart.series {
            let mut row = vec![(Held::string(name.clone()), CELL)];
            row.extend(
                (0..chart.categories.len())
                    .map(|i| (values.get(i).map(Held::of).unwrap_or_default(), CELL)),
            );
            sheet.styled(row);
        }
        sheet.blank();
    }
    line_rows(sheet, &picture.lines);
    for node in &picture.nodes {
        sheet.text(node, PLAIN);
    }
    for (around, shapes) in &picture.contains {
        for shape in shapes {
            sheet.row(vec![around.clone(), shape.clone()], PLAIN);
        }
    }
    for (label, list) in [("印", &picture.marks), ("取り消し線", &picture.struck)] {
        for entry in list {
            sheet.row(vec![label.to_owned(), entry.clone()], PLAIN);
        }
    }
}

fn diagram_rows(sheet: &mut Sheet, diagram: &Diagram) {
    sheet.blank();
    sheet.row(
        ["図形", "種類", "囲む図形"].map(str::to_owned).to_vec(),
        HEADING,
    );
    let text_of = |key: &str| {
        diagram
            .shapes
            .iter()
            .find(|shape| shape.key == key)
            .map(|shape| shape.text.trim())
            .filter(|text| !text.is_empty())
            .unwrap_or(key)
            .to_owned()
    };
    for shape in &diagram.shapes {
        let text = shape.text.trim();
        sheet.row(
            vec![
                if text.is_empty() {
                    shape.key.clone()
                } else {
                    text.to_owned()
                },
                shape.kind.clone(),
                shape.inside.as_deref().map(text_of).unwrap_or_default(),
            ],
            CELL,
        );
    }
    if !diagram.lines.is_empty() {
        sheet.blank();
        sheet.text("つながり", BOLD);
        line_rows(sheet, &diagram.lines);
    }
    sheet.blank();
}

/// The XML of the worksheet `sheet`, the formats of its cells among `styles`.
fn worksheet(sheet: &Sheet, styles: &mut Styles, date1904: bool) -> String {
    let columns = sheet
        .rows
        .iter()
        .filter_map(|row| row.last().map(|(column, _, _)| column + 1))
        .max()
        .unwrap_or(0);
    // Each column as wide as the longest line of the cells of a table in
    // it asks, a text outside a table running over the cells beside it.
    let mut widths = vec![0.0f64; columns];
    for row in &sheet.rows {
        for (column, held, style) in row {
            if matches!(*style, PLAIN | BOLD | NOTE) {
                continue;
            }
            let longest = held.text().lines().map(package::ems).fold(0.0, f64::max);
            widths[*column] = widths[*column].max(longest);
        }
    }
    let mut xml = String::from(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
    );
    if widths.iter().any(|width| *width > 0.0) {
        xml.push_str("<cols>");
        for (n, width) in widths.iter().enumerate() {
            if *width > 0.0 {
                // A character of the default font is about half an em.
                let width = (width * 2.0 + 2.0).clamp(8.43, 60.0);
                let _ = write!(
                    xml,
                    r#"<col min="{0}" max="{0}" width="{width:.2}" customWidth="1"/>"#,
                    n + 1
                );
            }
        }
        xml.push_str("</cols>");
    }
    xml.push_str("<sheetData>");
    for (n, row) in sheet.rows.iter().enumerate() {
        if row.is_empty() {
            continue;
        }
        let _ = write!(xml, r#"<row r="{}">"#, n + 1);
        for (column, held, style) in row {
            let at = format!("{}{}", column_name(*column), n + 1);
            let value = &held.value;
            // A formula is a text here, and a format showing nothing of the
            // value would lose it.
            let style = &match &held.format {
                Some(code)
                    if !held.formula
                        && !number_format::display(value, code, date1904)
                            .trim()
                            .is_empty() =>
                {
                    styles.under(*style, code)
                }
                _ => *style,
            };
            let style = if *style == PLAIN {
                String::new()
            } else {
                format!(r#" s="{style}""#)
            };
            match value {
                // An empty cell of a table keeps its lines.
                Value::Null if style.is_empty() => {}
                Value::Null => {
                    let _ = write!(xml, r#"<c r="{at}"{style}/>"#);
                }
                Value::Bool(on) => {
                    let _ = write!(
                        xml,
                        r#"<c r="{at}"{style} t="b"><v>{}</v></c>"#,
                        u8::from(*on)
                    );
                }
                Value::Number(number) if number.as_f64().is_some_and(f64::is_finite) => {
                    let _ = write!(xml, r#"<c r="{at}"{style}><v>{number}</v></c>"#);
                }
                _ => {
                    let _ = write!(
                        xml,
                        r#"<c r="{at}"{style} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                        escape(&super::plain(value).replace("\r\n", "\n"))
                    );
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData>");
    if !sheet.merges.is_empty() {
        let _ = write!(xml, r#"<mergeCells count="{}">"#, sheet.merges.len());
        for merge in &sheet.merges {
            let _ = write!(xml, r#"<mergeCell ref="{merge}"/>"#);
        }
        xml.push_str("</mergeCells>");
    }
    xml.push_str("</worksheet>");
    xml
}

/// The cell formats [`PLAIN`] to [`NOTE`], as the attributes after the
/// number format of each and what it holds.
const FORMATS: [(&str, &str); 8] = [
    (r#"fontId="0" fillId="0" borderId="0" xfId="0""#, r#""#),
    (
        r#"fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1""#,
        r#""#,
    ),
    (
        r#"fontId="1" fillId="2" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1""#,
        r#"<alignment vertical="center" wrapText="1"/>"#,
    ),
    (
        r#"fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1" applyAlignment="1""#,
        r#"<alignment vertical="top" wrapText="1"/>"#,
    ),
    (
        r#"fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1" applyAlignment="1""#,
        r#"<alignment vertical="top" wrapText="1" indent="1"/>"#,
    ),
    (
        r#"fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1" applyAlignment="1""#,
        r#"<alignment vertical="top" wrapText="1" indent="2"/>"#,
    ),
    (
        r#"fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1" applyAlignment="1""#,
        r#"<alignment vertical="top" wrapText="1" indent="3"/>"#,
    ),
    (
        r#"fontId="2" fillId="0" borderId="0" xfId="0" applyFont="1""#,
        r#""#,
    ),
];

/// The cell formats of a workbook: [`FORMATS`], and those of them a cell
/// shows its value in under a number format.
#[derive(Default)]
struct Styles {
    /// The format each is made of, and the ID of its number format.
    made: Vec<(usize, usize)>,
    /// The place of each among the `cellXfs`, by format and code.
    places: HashMap<(usize, String), usize>,
    /// The number formats defined, by code, their IDs from 164 on.
    codes: Vec<String>,
}

impl Styles {
    /// The cell format `format` showing numbers under `code`.
    fn under(&mut self, format: usize, code: &str) -> usize {
        if let Some(place) = self.places.get(&(format, code.to_owned())) {
            return *place;
        }
        let id = built_in(code).unwrap_or_else(|| {
            let defined = self.codes.iter().position(|defined| defined == code);
            164 + defined.unwrap_or_else(|| {
                self.codes.push(code.to_owned());
                self.codes.len() - 1
            })
        });
        self.made.push((format, id));
        let place = FORMATS.len() + self.made.len() - 1;
        self.places.insert((format, code.to_owned()), place);
        place
    }

    fn xml(&self) -> String {
        let mut xml = String::from(
            r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        );
        if !self.codes.is_empty() {
            let _ = write!(xml, r#"<numFmts count="{}">"#, self.codes.len());
            for (n, code) in self.codes.iter().enumerate() {
                let _ = write!(
                    xml,
                    r#"<numFmt numFmtId="{}" formatCode="{}"/>"#,
                    164 + n,
                    escape(code)
                );
            }
            xml.push_str("</numFmts>");
        }
        xml.push_str(
            r#"<fonts count="3"><font><sz val="11"/><name val="游ゴシック"/><family val="3"/><charset val="128"/></font><font><b/><sz val="11"/><name val="游ゴシック"/><family val="3"/><charset val="128"/></font><font><sz val="9"/><name val="游ゴシック"/><family val="3"/><charset val="128"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFD9D9D9"/><bgColor indexed="64"/></patternFill></fill></fills><borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border><border><left style="thin"><color auto="1"/></left><right style="thin"><color auto="1"/></right><top style="thin"><color auto="1"/></top><bottom style="thin"><color auto="1"/></bottom><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>"#,
        );
        let formats = (0..FORMATS.len()).map(|format| (format, 0));
        let _ = write!(
            xml,
            r#"<cellXfs count="{}">"#,
            FORMATS.len() + self.made.len()
        );
        for (format, id) in formats.chain(self.made.iter().copied()) {
            let (attributes, held) = FORMATS[format];
            let applied = if id == 0 {
                ""
            } else {
                r#" applyNumberFormat="1""#
            };
            let _ = write!(
                xml,
                r#"<xf numFmtId="{id}"{applied} {attributes}>{held}</xf>"#
            );
        }
        xml.push_str(
            r#"</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#,
        );
        xml
    }
}

/// The ID of the number format `code` every Excel has: not one of those it
/// shows differently by language, but for the date and the currency each
/// shows its own way, as in the original.
fn built_in(code: &str) -> Option<usize> {
    static IDS: std::sync::LazyLock<HashMap<String, usize>> = std::sync::LazyLock::new(|| {
        let codes: HashMap<usize, String> = serde_json::from_str(include_str!(
            "../../../../contracts/excel-number-formats.json"
        ))
        .expect("the built-in number formats");
        codes
            .into_iter()
            .filter(|(id, _)| matches!(id, 0..=22 | 37..=49))
            .map(|(id, code)| (code, id))
            .collect()
    });
    IDS.get(code).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_parted_where_excel_takes_it() {
        let whole = "あ".repeat(LONGEST);
        assert_eq!(parts(&whole), [whole.as_str()]);
        // A character of two units is not parted.
        let wide = format!("{}😀い", "あ".repeat(LONGEST - 1));
        assert_eq!(parts(&wide), [&"あ".repeat(LONGEST - 1), "😀い"]);
        let lines = format!("1\r\n{}\n{}", "b".repeat(20_000), "c".repeat(20_000));
        assert_eq!(
            parts(&lines),
            [format!("1\n{}", "b".repeat(20_000)), "c".repeat(20_000)]
        );
    }

    #[test]
    fn sheet_names_are_those_excel_takes() {
        let long = "あ".repeat(40);
        assert_eq!(
            sheet_names(&["受注", "a/b:c", "受注", "", &long, &long]),
            [
                "受注".to_owned(),
                "a_b_c".to_owned(),
                "受注 (2)".to_owned(),
                "Sheet".to_owned(),
                "あ".repeat(31),
                format!("{} (2)", "あ".repeat(27)),
            ]
        );
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(701), "ZZ");
    }
}
