//! A new Excel workbook of a document's content: a worksheet for each page,
//! its elements one under another from column A, each table a grid of its
//! records under bold headings with the value of a category merged down the
//! records it heads. Numbers and booleans are written as such.
use super::package::{self, Package, escape};
use super::{Block, Diagram, Document, Line, Losses, Picture, Table, plain};
use anyhow::Result;
use serde_json::Value;
use std::fmt::Write as _;

/// The formats of the cells, as places among the `cellXfs` of [`STYLES`].
const PLAIN: usize = 0;
const BOLD: usize = 1;
const HEADING: usize = 2;
const CELL: usize = 3;
/// A cell of a record one to three records deep follows [`CELL`].
const DEEPEST: usize = 3;
const NOTE: usize = 7;

/// A worksheet as it is filled: its rows, the merges and the widest text
/// of each column.
#[derive(Default)]
struct Sheet {
    rows: Vec<Vec<(usize, Value, usize)>>,
    merges: Vec<String>,
}

impl Sheet {
    /// Adds a row of the values `values` from column A in the format `style`.
    fn row(&mut self, values: Vec<Value>, style: usize) {
        self.rows.push(
            values
                .into_iter()
                .enumerate()
                .map(|(column, value)| (column, value, style))
                .collect(),
        );
    }

    fn text(&mut self, text: &str, style: usize) {
        self.row(vec![Value::String(text.to_owned())], style);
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
            &worksheet(&filled(page, losses)),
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
    package.xml(
        "xl/workbook.xml",
        &format!(
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{}"><sheets>{sheets}</sheets></workbook>"#,
            package::RELATIONSHIPS
        ),
    );
    package.relationships("xl/_rels/workbook.xml.rels", &relationships);
    package.xml("xl/styles.xml", STYLES);
    package.finish()
}

/// The worksheet of `page`: its blocks one under another.
fn filled(page: &super::Page, losses: &mut Losses) -> Sheet {
    let mut sheet = Sheet::default();
    for block in &page.blocks {
        match block {
            Block::Text(text) => {
                if !text.trim().is_empty() {
                    sheet.text(text, PLAIN);
                }
            }
            Block::Formula(formula) => {
                losses.add(
                    "formula_as_text",
                    "a formula is written as its text: the cells it names are not where the original has them",
                );
                sheet.text(formula, PLAIN);
            }
            Block::Table(table) => {
                sheet.blank();
                table_rows(&mut sheet, table, losses);
                sheet.blank();
            }
            Block::Picture(picture) => picture_rows(&mut sheet, picture, losses),
            Block::Diagram(diagram) => diagram_rows(&mut sheet, diagram, losses),
            Block::Checkbox(checkbox) => {
                let mark = match checkbox.checked {
                    Some(true) => "☑",
                    Some(false) => "☐",
                    None => "▣",
                };
                sheet.text(&format!("{mark} {}", checkbox.text), PLAIN);
            }
            Block::Object("drawing") => {
                losses.add("drawing_left_out", "a drawing holding no text is left out")
            }
            Block::Object(_) => losses.add(
                "object_left_out",
                "a chart or a picture the content reads nothing of is left out",
            ),
            Block::Blank => sheet.blank(),
        }
    }
    while sheet.rows.last().is_some_and(Vec::is_empty) {
        sheet.rows.pop();
    }
    sheet
}

fn table_rows(sheet: &mut Sheet, table: &Table, losses: &mut Losses) {
    if let Some(title) = &table.title {
        sheet.text(title, BOLD);
    }
    if !table.columns.is_empty() {
        if let Some(headers) = table.headed() {
            sheet.row(headers.into_iter().map(Value::String).collect(), HEADING);
        }
        let first = sheet.rows.len();
        for row in &table.rows {
            let mut under = row.depth;
            let cells = row
                .cells
                .iter()
                .enumerate()
                .map(|(column, cell)| {
                    if cell.formula() {
                        losses.add(
                            "formula_as_text",
                            "a formula is written as its text: the cells it names are not where the original has them",
                        );
                    }
                    // A record under another has its first value set in.
                    let mut style = CELL;
                    if under > 0 && !cell.value.is_null() && !cell.repeated {
                        style = CELL + under.min(DEEPEST);
                        under = 0;
                    }
                    // The value a category repeats is that of the merged
                    // cell over it.
                    let value = if cell.repeated {
                        Value::Null
                    } else {
                        cell.value.clone()
                    };
                    (column, value, style)
                })
                .collect();
            sheet.rows.push(cells);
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
        sheet.text(note, NOTE);
    }
}

fn line_rows(sheet: &mut Sheet, lines: &[Line]) {
    for line in lines {
        let mut row = vec![Value::String(line.line.clone())];
        if let Some(on) = &line.text {
            row.push(Value::String(on.clone()));
        }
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
        sheet.row(
            row.into_iter()
                .map(|cell| Value::String(cell.to_owned()))
                .collect(),
            PLAIN,
        );
    }
    for table in &picture.tables {
        sheet.blank();
        for row in table {
            sheet.row(row.iter().cloned().map(Value::String).collect(), CELL);
        }
        sheet.blank();
    }
    if let Some(chart) = &picture.chart {
        sheet.blank();
        let mut headers = vec![Value::String("系列".into())];
        headers.extend(chart.categories.iter().cloned().map(Value::String));
        sheet.row(headers, HEADING);
        for (name, values) in &chart.series {
            let mut row = vec![Value::String(name.clone())];
            row.extend(
                (0..chart.categories.len()).map(|i| values.get(i).cloned().unwrap_or(Value::Null)),
            );
            sheet.row(row, CELL);
        }
        sheet.blank();
    }
    line_rows(sheet, &picture.lines);
    for node in &picture.nodes {
        sheet.text(node, PLAIN);
    }
    for (around, shapes) in &picture.contains {
        for shape in shapes {
            sheet.row(
                vec![Value::String(around.clone()), Value::String(shape.clone())],
                PLAIN,
            );
        }
    }
    for (label, list) in [("印", &picture.marks), ("取り消し線", &picture.struck)] {
        for entry in list {
            sheet.row(
                vec![
                    Value::String(label.to_owned()),
                    Value::String(entry.clone()),
                ],
                PLAIN,
            );
        }
    }
}

fn diagram_rows(sheet: &mut Sheet, diagram: &Diagram, losses: &mut Losses) {
    losses.add(
        "diagram_as_text",
        "the shapes of a diagram are written as a list of their texts and the lines joining them, not drawn",
    );
    sheet.blank();
    sheet.row(
        ["図形", "種類", "囲む図形"]
            .into_iter()
            .map(|heading| Value::String(heading.to_owned()))
            .collect(),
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
                Value::String(if text.is_empty() {
                    shape.key.clone()
                } else {
                    text.to_owned()
                }),
                Value::String(shape.kind.clone()),
                shape
                    .inside
                    .as_deref()
                    .map_or(Value::Null, |key| Value::String(text_of(key))),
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

/// The XML of the worksheet `sheet`.
fn worksheet(sheet: &Sheet) -> String {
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
        for (column, value, style) in row {
            if matches!(*style, PLAIN | BOLD | NOTE) {
                continue;
            }
            let longest = plain(value).lines().map(package::ems).fold(0.0, f64::max);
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
        for (column, value, style) in row {
            let at = format!("{}{}", column_name(*column), n + 1);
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
                other => {
                    let _ = write!(
                        xml,
                        r#"<c r="{at}"{style} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                        escape(&plain(other).replace("\r\n", "\n"))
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

const STYLES: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="3"><font><sz val="11"/><name val="游ゴシック"/><family val="3"/><charset val="128"/></font><font><b/><sz val="11"/><name val="游ゴシック"/><family val="3"/><charset val="128"/></font><font><sz val="9"/><name val="游ゴシック"/><family val="3"/><charset val="128"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFD9D9D9"/><bgColor indexed="64"/></patternFill></fill></fills><borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border><border><left style="thin"><color auto="1"/></left><right style="thin"><color auto="1"/></right><top style="thin"><color auto="1"/></top><bottom style="thin"><color auto="1"/></bottom><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="8"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/><xf numFmtId="0" fontId="1" fillId="2" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment vertical="center" wrapText="1"/></xf><xf numFmtId="0" fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1" applyAlignment="1"><alignment vertical="top" wrapText="1"/></xf><xf numFmtId="0" fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1" applyAlignment="1"><alignment vertical="top" wrapText="1" indent="1"/></xf><xf numFmtId="0" fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1" applyAlignment="1"><alignment vertical="top" wrapText="1" indent="2"/></xf><xf numFmtId="0" fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1" applyAlignment="1"><alignment vertical="top" wrapText="1" indent="3"/></xf><xf numFmtId="0" fontId="2" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#;

#[cfg(test)]
mod tests {
    use super::*;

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
