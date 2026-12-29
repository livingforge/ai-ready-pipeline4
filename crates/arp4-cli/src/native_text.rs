//! Read-only native text extraction with original byte and line locations.
use crate::extraction::{CellKind, NewCell, Sheet, SheetBuilder};
use anyhow::{Result, ensure};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BTreeMap, ops::Range};

/// The most lines of a TXT or Markdown original.
const MOST_LINES: usize = 1_048_576;
/// The most columns of a record, and the most fields in all, of a CSV or TSV
/// original.
const MOST_COLUMNS: usize = 16_384;
const MOST_FIELDS: usize = 1_048_576;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TextPosition {
    pub kind: String,
    pub headings: Vec<String>,
    pub line_start: u32,
    pub line_end: u32,
    pub byte_start: usize,
    pub byte_end: usize,
    pub columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
}

struct Text<'a> {
    body: &'a str,
    bom: usize,
    starts: Vec<usize>,
}

impl<'a> Text<'a> {
    fn new(raw: &'a str) -> Self {
        let body = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let mut starts = vec![0];
        let bytes = body.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\r' {
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                starts.push(i + 1);
            } else if bytes[i] == b'\n' {
                starts.push(i + 1);
            }
            i += 1;
        }
        Self {
            body,
            bom: raw.len() - body.len(),
            starts,
        }
    }

    /// The number of the physical line the byte `at` of the body is on.
    fn line(&self, at: usize) -> u32 {
        self.starts.partition_point(|s| *s <= at) as u32
    }

    fn position(
        &self,
        range: Range<usize>,
        kind: &str,
        headings: &[String],
        columns: Vec<String>,
    ) -> TextPosition {
        TextPosition {
            kind: kind.into(),
            headings: headings.to_vec(),
            line_start: self.line(range.start),
            line_end: self
                .starts
                .partition_point(|s| *s <= range.end.saturating_sub(1).max(range.start))
                as u32,
            byte_start: range.start + self.bom,
            byte_end: range.end + self.bom,
            columns,
            record: None,
            column: None,
        }
    }
}

/// The cells of a text document, put into its sheet as they are read: a
/// cell and its place as JSON took about a kilobyte, and a delimited file
/// has one for each field.
struct Cells {
    sheet: SheetBuilder,
    count: usize,
}

impl Cells {
    fn new(name: &str, part: &str) -> Self {
        Self {
            sheet: Sheet::build(json!({"name":name,"part":part,"state":"visible","merges":[]})),
            count: 0,
        }
    }

    /// Adds the text `value` at `position` as the cell `id` at `address`.
    fn push(&mut self, id: &str, address: &str, value: &str, position: TextPosition) -> Result<()> {
        self.count += 1;
        self.sheet.push(
            NewCell {
                id,
                address,
                kind: CellKind::String,
                value: &Value::String(value.to_owned()),
                formula: None,
                number_format: "",
                font: None,
                style: None,
                position: Some(serde_json::to_value(position)?),
            },
            None,
            None,
        )
    }

    /// Adds `value` as the next cell of a document read down one column.
    fn line(&mut self, value: &str, position: TextPosition) -> Result<()> {
        let row = self.count + 1;
        self.push(&format!("text-{row}"), &format!("A{row}"), value, position)
    }

    fn finish(self) -> Sheet {
        self.sheet.finish()
    }
}

pub fn lines(raw: &str) -> Result<Sheet> {
    let text = Text::new(raw);
    ensure!(
        text.starts.len() - usize::from(text.starts.last() == Some(&text.body.len())) <= MOST_LINES,
        "text document exceeds line budget"
    );
    let mut cells = Cells::new("text", "text:lines");
    for (i, &start) in text
        .starts
        .iter()
        .enumerate()
        .take_while(|(_, start)| **start < text.body.len())
    {
        let end = text.starts.get(i + 1).copied().unwrap_or(text.body.len());
        let line = text.body[start..end].trim_end_matches(['\r', '\n']);
        cells.line(
            line,
            text.position(start..start + line.len(), "line", &[], vec![]),
        )?;
    }
    Ok(cells.finish())
}

pub fn markdown(raw: &str) -> Result<Sheet> {
    let text = Text::new(raw);
    ensure!(
        text.starts.len() - usize::from(text.starts.last() == Some(&text.body.len())) <= MOST_LINES,
        "text document exceeds line budget"
    );
    let parser = Parser::new_ext(
        text.body,
        Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS,
    );
    let mut spans = Vec::new();
    let mut depth = 0;
    let mut active = (0..0, "raw", None);
    let mut title = String::new();
    let mut headings: Vec<(usize, String)> = vec![];
    let mut columns = vec![];
    let mut header = false;
    let mut header_cell = None::<String>;
    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    // The parser leaves out the indentation that makes the
                    // first line code; the lines after it keep theirs.
                    let range = match tag {
                        Tag::CodeBlock(CodeBlockKind::Indented) => {
                            text.starts[text.line(range.start) as usize - 1]..range.end
                        }
                        _ => range,
                    };
                    let (kind, level) = match &tag {
                        Tag::Heading { level, .. } => ("heading", Some(*level as usize)),
                        Tag::Paragraph => ("paragraph", None),
                        Tag::List(_) => ("list", None),
                        Tag::Table(_) => ("table", None),
                        Tag::CodeBlock(_) => ("code", None),
                        Tag::BlockQuote(_) => ("quote", None),
                        Tag::HtmlBlock => ("html", None),
                        Tag::FootnoteDefinition(_) => ("footnote", None),
                        // `---` front matter is metadata, not a rule and a setext heading.
                        Tag::MetadataBlock(_) => ("front_matter", None),
                        _ => ("raw", None),
                    };
                    active = (range, kind, level);
                    title.clear();
                    columns.clear();
                }
                if matches!(tag, Tag::TableHead) {
                    header = true;
                }
                if header && matches!(tag, Tag::TableCell) {
                    header_cell = Some(String::new());
                }
                depth += 1;
            }
            Event::End(tag) => {
                if tag == TagEnd::TableCell
                    && let Some(column) = header_cell.take()
                {
                    columns.push(column);
                }
                if tag == TagEnd::TableHead {
                    header = false;
                }
                depth -= 1;
                if depth == 0 {
                    if let Some(level) = active.2 {
                        while headings.last().is_some_and(|(n, _)| *n >= level) {
                            headings.pop();
                        }
                        headings.push((level, title.clone()));
                    }
                    spans.push((
                        active.0.start..active.0.end.max(range.end),
                        active.1,
                        headings.iter().map(|(_, s)| s.clone()).collect::<Vec<_>>(),
                        columns.clone(),
                    ));
                }
            }
            Event::Text(s) | Event::Code(s) => {
                if active.2.is_some() {
                    title.push_str(&s);
                }
                if let Some(column) = &mut header_cell {
                    column.push_str(&s);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if active.2.is_some() {
                    title.push(' ');
                }
                if let Some(column) = &mut header_cell {
                    column.push(' ');
                }
            }
            Event::Rule if depth == 0 => spans.push((
                range,
                "rule",
                headings.iter().map(|(_, s)| s.clone()).collect(),
                vec![],
            )),
            _ => {}
        }
    }
    let mut cells = Cells::new("text", "markdown:blocks");
    let mut cursor = 0;
    let mut preceding = vec![];
    // Keep non-event text (including link definitions) as evidence, too. Blank
    // lines are those CommonMark treats as blank: spaces and tabs only, so a
    // line of full-width spaces is text.
    let blank = |line: &str| line.trim_matches([' ', '\t', '\r', '\n']).is_empty();
    let mut append = |range: Range<usize>,
                      kind: &str,
                      headings: &[String],
                      columns: Vec<String>|
     -> Result<()> {
        // Leading blank lines separate the block from the one before it.
        let mut start = range.start;
        let mut next = text.starts.partition_point(|line| *line <= start);
        loop {
            if start >= range.end {
                return Ok(());
            }
            let end = text
                .starts
                .get(next)
                .copied()
                .unwrap_or(text.body.len())
                .min(range.end);
            if !blank(&text.body[start..end]) {
                break;
            }
            start = end;
            next += 1;
        }
        let value = text.body[start..range.end].trim_end_matches(['\r', '\n']);
        let end = start + value.len();
        cells.line(value, text.position(start..end, kind, headings, columns))
    };
    for (range, kind, heading, columns) in spans {
        ensure!(
            range.start >= cursor && range.end <= text.body.len(),
            "overlapping Markdown blocks"
        );
        append(cursor..range.start, "raw", &preceding, vec![])?;
        append(range.clone(), kind, &heading, columns)?;
        cursor = range.end;
        preceding = heading;
    }
    append(cursor..text.body.len(), "raw", &preceding, vec![])?;
    Ok(cells.finish())
}

// The CSV reader decodes fields; this scanner validates quoting and retains the
// exact original field spans (including quotes). Empty physical lines are skipped.
// A quote in a field that does not begin with one is a character of the field,
// as the CSV reader takes it.
fn field_ranges(body: &str, delimiter: u8) -> Result<Vec<Vec<Range<usize>>>> {
    let bytes = body.as_bytes();
    let (mut i, mut start, mut state) = (0, 0, 0);
    let mut records = vec![];
    let mut fields = vec![];
    let mut count = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if state == 2 {
            if b == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                state = 3;
            }
            i += 1;
            continue;
        }
        if b == delimiter || b == b'\r' || b == b'\n' {
            fields.push(start..i);
            ensure!(
                fields.len() <= MOST_COLUMNS,
                "delimited text exceeds column/cell budget"
            );
            if b != delimiter {
                if fields.len() != 1 || !fields[0].is_empty() {
                    count += fields.len();
                    ensure!(
                        count <= MOST_FIELDS,
                        "delimited text exceeds column/cell budget"
                    );
                    records.push(std::mem::take(&mut fields));
                } else {
                    fields.clear();
                }
                if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            i += 1;
            start = i;
            state = 0;
            continue;
        }
        ensure!(
            state != 3,
            "unexpected character after closing CSV quote at byte {i}"
        );
        state = if b == b'"' && state == 0 { 2 } else { 1 };
        i += 1;
    }
    ensure!(state != 2, "unterminated quoted CSV field");
    if start < bytes.len() || !fields.is_empty() {
        fields.push(start..bytes.len());
        count += fields.len();
        ensure!(
            fields.len() <= MOST_COLUMNS && count <= MOST_FIELDS,
            "delimited text exceeds column/cell budget"
        );
        records.push(fields);
    }
    Ok(records)
}

/// The records of a delimited file whose number of fields is not the one most
/// of its records have.
pub struct UnevenRecords {
    /// The number of fields most records have; of numbers equally frequent,
    /// the one read first.
    pub usual: usize,
    pub records: Vec<UnevenRecord>,
}

pub struct UnevenRecord {
    pub record: usize,
    /// The physical line the record begins on.
    pub line: u32,
    pub fields: usize,
}

fn uneven_records(text: &Text, ranges: &[Vec<Range<usize>>]) -> Option<UnevenRecords> {
    // How many records have each number of fields, and the first that does.
    let mut widths: BTreeMap<usize, (usize, Reverse<usize>)> = BTreeMap::new();
    for (row, fields) in ranges.iter().enumerate() {
        widths.entry(fields.len()).or_insert((0, Reverse(row))).0 += 1;
    }
    if widths.len() < 2 {
        return None;
    }
    let (&usual, _) = widths.iter().max_by_key(|(_, frequency)| **frequency)?;
    let records = ranges
        .iter()
        .enumerate()
        .filter(|(_, fields)| fields.len() != usual)
        .map(|(row, fields)| UnevenRecord {
            record: row + 1,
            line: text.line(fields[0].start),
            fields: fields.len(),
        })
        .collect();
    Some(UnevenRecords { usual, records })
}

/// The fields of a delimited file, each at the column of its number in its
/// record: a record with fewer fields than others leaves the last columns
/// without a cell. The records that differ in this are told beside the sheet.
pub fn delimited(raw: &str, delimiter: u8) -> Result<(Sheet, Option<UnevenRecords>)> {
    let text = Text::new(raw);
    let ranges = field_ranges(text.body, delimiter)?;
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(text.body.as_bytes());
    let mut cells = Cells::new("records", "delimited:records");
    let mut count = 0;
    for (row, record) in reader.records().enumerate() {
        let record = record?;
        ensure!(
            row < ranges.len() && record.len() == ranges[row].len(),
            "CSV field positions do not match parsed record"
        );
        for (column, value) in record.iter().enumerate() {
            let mut position = text.position(ranges[row][column].clone(), "field", &[], vec![]);
            position.record = Some(row as u32 + 1);
            position.column = Some(column as u32 + 1);
            cells.push(
                &format!("record-{}-column-{}", row + 1, column + 1),
                &format!(
                    "{}{}",
                    crate::excel::column_name(column as u32 + 1)?,
                    row + 1
                ),
                value,
                position,
            )?;
        }
        count += 1;
    }
    ensure!(
        count == ranges.len(),
        "CSV record positions do not match parsed input"
    );
    Ok((cells.finish(), uneven_records(&text, &ranges)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extraction::CellValue;

    struct ReadCell {
        id: String,
        address: String,
        value: String,
        position: TextPosition,
    }

    fn read(sheet: &Sheet) -> Vec<ReadCell> {
        sheet
            .cells
            .iter()
            .map(|cell| {
                let CellValue::String(value) = cell.value() else {
                    panic!("{} is not text", cell.address());
                };
                ReadCell {
                    id: cell.id().to_owned(),
                    address: cell.address().to_owned(),
                    value: value.to_owned(),
                    position: serde_json::from_value(cell.position().unwrap().into_owned())
                        .unwrap(),
                }
            })
            .collect()
    }

    /// Each cell's bytes in `raw`, in order and not overlapping.
    fn originals<'a>(raw: &'a str, cells: &[ReadCell]) -> Vec<&'a str> {
        let mut end = 0;
        cells
            .iter()
            .map(|cell| {
                let p = &cell.position;
                assert!(
                    end <= p.byte_start && p.byte_start <= p.byte_end,
                    "{} overlaps",
                    cell.address
                );
                assert!(p.line_start >= 1 && p.line_start <= p.line_end);
                end = p.byte_end;
                &raw[p.byte_start..p.byte_end]
            })
            .collect()
    }

    #[test]
    fn lines_are_read_whatever_ends_them() {
        let raw = "a\r\nbb\rc\n\nd";
        let cells = read(&lines(raw).unwrap());
        let values: Vec<_> = cells.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(values, ["a", "bb", "c", "", "d"]);
        assert_eq!(originals(raw, &cells), values);
        for (index, cell) in cells.iter().enumerate() {
            let line = index as u32 + 1;
            assert_eq!(cell.id, format!("text-{line}"));
            assert_eq!(cell.address, format!("A{line}"));
            assert_eq!(cell.position.kind, "line");
            assert_eq!(
                (cell.position.line_start, cell.position.line_end),
                (line, line),
                "{}",
                cell.value
            );
            assert_eq!((cell.position.record, cell.position.column), (None, None));
        }
        assert_eq!(
            cells
                .iter()
                .map(|c| (c.position.byte_start, c.position.byte_end))
                .collect::<Vec<_>>(),
            [(0, 1), (3, 5), (6, 7), (8, 8), (9, 10)]
        );
    }

    #[test]
    fn an_indented_code_block_keeps_the_indentation_of_its_first_line() {
        let raw = "\u{feff}    aa\n      bb\n\n# h\n\n\t\tcc\n\tdd\n\n1. a\n\n       b\n";
        let cells = read(&markdown(raw).unwrap());
        let values: Vec<_> = cells.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(
            values,
            [
                "    aa\n      bb",
                "# h",
                "\t\tcc\n\tdd",
                "1. a\n\n       b"
            ]
        );
        assert_eq!(originals(raw, &cells), values);
        assert_eq!(cells[0].position.byte_start, 3);
    }

    #[test]
    fn a_final_line_break_starts_no_line_and_an_empty_text_has_none() {
        for (raw, expected) in [
            ("", vec![]),
            ("x", vec!["x"]),
            ("x\n", vec!["x"]),
            ("x\r\n", vec!["x"]),
            ("\n", vec![""]),
            ("x\n\n", vec!["x", ""]),
        ] {
            let cells = read(&lines(raw).unwrap());
            let values: Vec<_> = cells.iter().map(|c| c.value.as_str()).collect();
            assert_eq!(values, expected, "{raw:?}");
        }
    }

    /// A byte order mark is not text, but the bytes are counted from the
    /// start of the file that holds it.
    #[test]
    fn a_byte_order_mark_is_left_out_of_the_text_but_counted_in_its_bytes() {
        let raw = "\u{feff}x\ny";
        let cells = read(&lines(raw).unwrap());
        assert_eq!(cells[0].value, "x");
        assert_eq!(
            (cells[0].position.byte_start, cells[0].position.line_start),
            (3, 1)
        );
        assert_eq!(originals(raw, &cells), ["x", "y"]);
        let raw = "\u{feff}# 題\n本文\n";
        let cells = read(&markdown(raw).unwrap());
        assert_eq!(cells[0].value, "# 題");
        assert_eq!(cells[0].position.headings, ["題"]);
        assert_eq!(originals(raw, &cells), ["# 題", "本文"]);
        let raw = "\u{feff}a,b";
        let cells = read(&delimited(raw, b',').unwrap().0);
        assert_eq!(cells[0].value, "a");
        assert_eq!(originals(raw, &cells), ["a", "b"]);
    }

    #[test]
    fn a_text_of_more_lines_than_a_sheet_holds_is_refused() {
        let raw = "\n".repeat(1_048_577);
        for (reader, result) in [("lines", lines(&raw)), ("markdown", markdown(&raw))] {
            let error = result.err().unwrap_or_else(|| panic!("{reader} read it"));
            assert!(
                error.to_string().contains("line budget"),
                "{reader}: {error}"
            );
        }
    }

    #[test]
    fn markdown_blocks_carry_the_headings_they_lie_under() {
        let raw = "# A\ntext a\n## B\ntext b\n# C\ntext c\n";
        let cells = read(&markdown(raw).unwrap());
        let found: Vec<_> = cells
            .iter()
            .map(|c| {
                (
                    c.value.as_str(),
                    c.position.kind.as_str(),
                    c.position.headings.join(">"),
                    c.position.line_start,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("# A", "heading", "A".into(), 1),
                ("text a", "paragraph", "A".into(), 2),
                ("## B", "heading", "A>B".into(), 3),
                ("text b", "paragraph", "A>B".into(), 4),
                ("# C", "heading", "C".into(), 5),
                ("text c", "paragraph", "C".into(), 6),
            ]
        );
        assert_eq!(originals(raw, &cells).len(), 6);
    }

    #[test]
    fn markdown_keeps_front_matter_tables_rules_and_text_outside_any_block() {
        let raw = "---\ntitle: x\n---\n\n[ref]: https://example.com\n\n| 列1 | 列2 |\n|---|---|\n| a | b |\n\n***\n";
        let cells = read(&markdown(raw).unwrap());
        let found: Vec<_> = cells
            .iter()
            .map(|c| {
                (
                    c.position.kind.as_str(),
                    c.value.as_str(),
                    c.position.line_start,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("front_matter", "---\ntitle: x\n---", 1),
                // A link definition makes no event, but it is still evidence.
                ("raw", "[ref]: https://example.com", 5),
                ("table", "| 列1 | 列2 |\n|---|---|\n| a | b |", 7),
                ("rule", "***", 11),
            ]
        );
        assert_eq!(cells[2].position.columns, ["列1", "列2"]);
        assert_eq!(cells[2].position.line_end, 9);
        assert!(cells.iter().all(|c| c.position.headings.is_empty()));
    }

    /// Whatever the blocks, every line that is not blank lies in exactly one
    /// cell, and each cell is the very text of its bytes.
    #[test]
    fn every_non_blank_line_of_markdown_lies_in_one_cell() {
        for raw in [
            "# 題\r\n\r\n本文\r\n続き\r\n",
            "- a\n  - b\n\n> 引用\n> 続き\n\n```rust\nfn x() {}\n```\n",
            "<div>\nhtml\n</div>\n\n本文[^1]\n\n[^1]: 注\n",
            "本文\n\n\u{3000}\n\n次\n",
            "見出し\n===\n\n   \n\t\n末尾",
        ] {
            let cells = read(&markdown(raw).unwrap());
            let originals = originals(raw, &cells);
            for (cell, original) in cells.iter().zip(&originals) {
                assert_eq!(cell.value, *original, "{raw:?}");
            }
            let mut offset = 0;
            for line in raw.split_inclusive('\n') {
                let start = offset;
                offset += line.len();
                if line.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
                    continue;
                }
                let holding = cells
                    .iter()
                    .filter(|c| c.position.byte_start <= start && start < c.position.byte_end)
                    .count();
                assert_eq!(holding, 1, "{line:?} of {raw:?}");
            }
        }
    }

    #[test]
    fn delimited_fields_are_decoded_but_located_with_their_quotes() {
        let raw = "a,b\r\n\"x,1\",\"he said \"\"hi\"\"\"\n";
        let (sheet, uneven) = delimited(raw, b',').unwrap();
        assert!(uneven.is_none());
        assert_eq!(sheet["part"], "delimited:records");
        let cells = read(&sheet);
        let found: Vec<_> = cells
            .iter()
            .map(|c| {
                (
                    c.id.as_str(),
                    c.address.as_str(),
                    c.value.as_str(),
                    c.position.record,
                    c.position.column,
                    c.position.line_start,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("record-1-column-1", "A1", "a", Some(1), Some(1), 1),
                ("record-1-column-2", "B1", "b", Some(1), Some(2), 1),
                ("record-2-column-1", "A2", "x,1", Some(2), Some(1), 2),
                (
                    "record-2-column-2",
                    "B2",
                    "he said \"hi\"",
                    Some(2),
                    Some(2),
                    2
                ),
            ]
        );
        assert_eq!(
            originals(raw, &cells),
            ["a", "b", "\"x,1\"", "\"he said \"\"hi\"\"\""]
        );
        assert!(cells.iter().all(|c| c.position.kind == "field"));
    }

    #[test]
    fn records_are_numbered_without_the_empty_lines_between_them() {
        for (raw, lines) in [
            ("a\n\nb\n", [1, 3]),
            ("a\r\rb\r", [1, 3]),
            ("a\r\n\r\nb", [1, 3]),
        ] {
            let cells = read(&delimited(raw, b',').unwrap().0);
            let found: Vec<_> = cells
                .iter()
                .map(|c| (c.address.as_str(), c.value.as_str(), c.position.line_start))
                .collect();
            assert_eq!(
                found,
                [("A1", "a", lines[0]), ("A2", "b", lines[1])],
                "{raw:?}"
            );
        }
        // A quoted line break belongs to the field, which then spans two lines.
        let raw = "\"x\r\ny\",z\n";
        let cells = read(&delimited(raw, b',').unwrap().0);
        assert_eq!(cells[0].value, "x\r\ny");
        assert_eq!(
            (cells[0].position.line_start, cells[0].position.line_end),
            (1, 2)
        );
        assert_eq!(
            (cells[1].address.as_str(), cells[1].position.line_start),
            ("B1", 2)
        );
    }

    #[test]
    fn a_record_may_hold_as_many_fields_as_a_sheet_has_columns_and_no_more() {
        let widest = "\t".repeat(16_383);
        let cells = read(&delimited(&widest, b'\t').unwrap().0);
        assert_eq!(cells.len(), 16_384);
        assert_eq!(cells[26].address, "AA1");
        assert_eq!(cells.last().unwrap().address, "XFD1");
        let error = delimited(&"\t".repeat(16_384), b'\t').err().unwrap();
        assert!(error.to_string().contains("column/cell budget"), "{error}");
    }

    #[test]
    fn malformed_quoting_is_refused() {
        for (raw, message) in [
            ("\"abc", "unterminated quoted CSV field"),
            ("a,\"b", "unterminated quoted CSV field"),
            (
                "\"a\"b",
                "unexpected character after closing CSV quote at byte 3",
            ),
        ] {
            let error = delimited(raw, b',')
                .err()
                .unwrap_or_else(|| panic!("{raw:?} was read"));
            assert!(error.to_string().contains(message), "{raw:?}: {error}");
        }
        // A quote that only doubles an escaped one does not end the field.
        let cells = read(&delimited("\"a\"\"\",b", b',').unwrap().0);
        assert_eq!(cells[0].value, "a\"");
    }

    #[test]
    fn a_quote_in_an_unquoted_field_is_a_character_of_it() {
        let raw = "size,5\"disk\nab\"\"c\", \"x\"\n";
        let (sheet, uneven) = delimited(raw, b',').unwrap();
        assert!(uneven.is_none());
        let cells = read(&sheet);
        let values: Vec<_> = cells.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(values, ["size", "5\"disk", "ab\"\"c\"", " \"x\""]);
        assert_eq!(originals(raw, &cells), values);
        // It does not hold a delimiter or a line break in the field.
        let cells = read(&delimited("a\"b,c\"d\ne\"", b',').unwrap().0);
        let found: Vec<_> = cells
            .iter()
            .map(|c| (c.address.as_str(), c.value.as_str()))
            .collect();
        assert_eq!(found, [("A1", "a\"b"), ("B1", "c\"d"), ("A2", "e\"")]);
    }

    #[test]
    fn records_with_another_number_of_fields_are_read_and_told() {
        // The second record is on the fourth line, after a line break in a
        // field and an empty line.
        let raw = "\"a\nb\",c\n\nd\ne,f\ng,h,i\n";
        let (sheet, uneven) = delimited(raw, b',').unwrap();
        let cells = read(&sheet);
        let found: Vec<_> = cells
            .iter()
            .map(|c| (c.address.as_str(), c.value.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("A1", "a\nb"),
                ("B1", "c"),
                ("A2", "d"),
                ("A3", "e"),
                ("B3", "f"),
                ("A4", "g"),
                ("B4", "h"),
                ("C4", "i"),
            ]
        );
        let uneven = uneven.unwrap();
        assert_eq!(uneven.usual, 2);
        let records: Vec<_> = uneven
            .records
            .iter()
            .map(|r| (r.record, r.line, r.fields))
            .collect();
        assert_eq!(records, [(2, 4, 1), (4, 6, 3)]);
    }

    #[test]
    fn the_usual_number_of_fields_is_the_most_frequent_then_the_first_read() {
        for (raw, usual, records) in [
            ("title\na,b\nc,d\n", 2, vec![1]),
            ("a,b\nc\n", 2, vec![2]),
            ("a\nb,c\n", 1, vec![2]),
        ] {
            let uneven = delimited(raw, b',').unwrap().1.unwrap();
            assert_eq!(uneven.usual, usual, "{raw:?}");
            let found: Vec<_> = uneven.records.iter().map(|r| r.record).collect();
            assert_eq!(found, records, "{raw:?}");
        }
    }

    /// The scanner and the CSV reader part every text into the same fields:
    /// a text is refused for its quoting alone, never for a difference of the
    /// two, and what the field is decoded from is at its place.
    #[test]
    fn fields_are_located_where_the_csv_reader_reads_them() {
        let characters = ['a', ',', '"', '\n', '\r'];
        for length in 0..=6u32 {
            for number in 0..characters.len().pow(length) {
                let raw: String = (0..length)
                    .map(|at| characters[number / characters.len().pow(at) % characters.len()])
                    .collect();
                match delimited(&raw, b',') {
                    Err(error) => {
                        let error = error.to_string();
                        assert!(
                            error.contains("unterminated quoted")
                                || error.contains("after closing CSV quote"),
                            "{raw:?}: {error}"
                        );
                    }
                    Ok((sheet, _)) => {
                        let cells = read(&sheet);
                        for (cell, original) in cells.iter().zip(originals(&raw, &cells)) {
                            let decoded = original
                                .strip_prefix('"')
                                .and_then(|o| o.strip_suffix('"'))
                                .map_or(original.to_owned(), |o| o.replace("\"\"", "\""));
                            assert_eq!(cell.value, decoded, "{raw:?}");
                        }
                    }
                }
            }
        }
    }
}
