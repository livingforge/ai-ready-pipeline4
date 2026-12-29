use super::*;

pub(super) struct RowOutput {
    pub(super) number: u32,
    pub(super) raw: String,
    pub(super) cells: BTreeSet<u32>,
}

#[cfg(test)]
mod cell_rendering {
    use super::*;

    #[test]
    fn a_cell_holding_only_a_format_takes_a_value_and_keeps_its_format() {
        let sheet = format!(
            r#"<worksheet xmlns="{NS}"><sheetData><row r="2"><c r="B2" s="3"/><c r="C2" s="4" /></row></sheetData></worksheet>"#
        );
        let doc = Document::parse(&sheet).unwrap();
        let cells: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "c")))
            .collect();
        let parts = BTreeMap::new();
        let shared = SharedStrings::new(&parts);
        for (cell, address, style) in [(cells[0], "B2", "3"), (cells[1], "C2", "4")] {
            let rendered = render_cell(&sheet, cell, address, &json!(12), &shared).unwrap();
            assert_eq!(
                rendered,
                format!(r#"<c r="{address}" s="{style}" t="n"><v>12</v></c>"#)
            );
        }
    }
}

#[cfg(test)]
mod efficiency_measurement {
    use super::*;
    use std::{hint::black_box, time::Instant};

    #[test]
    #[ignore = "manual inserted format lookup performance measurement"]
    fn inserted_format_lookup() {
        let operation = StructuralOperation {
            sheet: "Sheet1".to_owned(),
            id: "insert".to_owned(),
            kind: OperationKind::InsertRows,
            at: 1,
            count: 4_000,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        let operations = [&operation];
        let start = Instant::now();
        let inserted = InsertedIntervals::new(&operations, true);
        for position in 1..=operation.count {
            black_box(inserted.inherited_from(position));
        }
        eprintln!("inserted_format_lookup_us={}", start.elapsed().as_micros());
    }

    #[test]
    fn inserted_intervals_match_original_coordinates() {
        let mut seed = 17u32;
        for _ in 0..200 {
            let mut operations = Vec::new();
            let mut length = 15u32;
            for index in 0..12 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let insertion = seed & 1 == 0 || length <= 1;
                let count = 1 + (seed >> 8) % 3;
                let at = if insertion {
                    1 + (seed >> 16) % (length + 1)
                } else {
                    1 + (seed >> 16) % (length - count.min(length - 1) + 1)
                };
                let count = if insertion {
                    count
                } else {
                    count.min(length - at + 1)
                };
                operations.push(StructuralOperation {
                    sheet: "Sheet1".to_owned(),
                    id: format!("op-{index}"),
                    kind: if insertion {
                        OperationKind::InsertRows
                    } else {
                        OperationKind::DeleteRows
                    },
                    at,
                    count,
                    style_from: None,
                    style_rows: 1,
                    style_above: false,
                    merges: false,
                    vba_unchanged: false,
                    band: None,
                    unmerged: vec![],
                });
                length = if insertion {
                    length + count
                } else {
                    length - count
                };
            }
            let refs: Vec<_> = operations.iter().collect();
            let intervals = InsertedIntervals::new(&refs, true);
            for position in 1..=length {
                let expected = if original_position(position, &refs, true).is_none() {
                    (1..position)
                        .rev()
                        .find(|candidate| original_position(*candidate, &refs, true).is_some())
                } else {
                    None
                };
                assert_eq!(
                    intervals.inherited_from(position),
                    expected,
                    "position {position}, operations {operations:?}"
                );
            }
        }
    }

    #[test]
    #[ignore]
    fn row_cell_insertion() {
        let mut row = new_row(None, 1, "");
        let start = Instant::now();
        let cells = (1..=1_000)
            .map(|column| {
                (
                    column,
                    format!("<c r=\"{}1\"/>", column_name(column).unwrap()),
                )
            })
            .collect();
        row.insert_cells(cells).unwrap();
        eprintln!("row_cell_insertion_ms={}", start.elapsed().as_millis());
    }

    #[test]
    #[ignore]
    fn range_anchor_shift() {
        let operation = StructuralOperation {
            sheet: "Sheet1".to_owned(),
            id: "delete".to_owned(),
            kind: OperationKind::DeleteRows,
            at: 1,
            count: 500_000,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        let start = Instant::now();
        for _ in 0..10 {
            assert_eq!(
                anchor_shift("A1:A1048576", &[&operation]).unwrap(),
                (500_000, 0)
            );
        }
        eprintln!("range_anchor_shift_ms={}", start.elapsed().as_millis());
    }

    #[test]
    fn inserted_cells_keep_column_order() {
        let mut row = RowOutput {
            number: 1,
            raw: "<row r=\"1\"><c r=\"B1\"/><c r=\"D1\"/></row>".to_owned(),
            cells: [2, 4].into(),
        };
        row.insert_cells(vec![
            (5, "<c r=\"E1\"/>".to_owned()),
            (1, "<c r=\"A1\"/>".to_owned()),
            (3, "<c r=\"C1\"/>".to_owned()),
        ])
        .unwrap();
        assert_eq!(
            row.raw,
            "<row r=\"1\"><c r=\"A1\"/><c r=\"B1\"/><c r=\"C1\"/><c r=\"D1\"/><c r=\"E1\"/></row>"
        );
    }

    #[test]
    fn anchor_shift_matches_individual_mapping() {
        for first_kind in [OperationKind::InsertRows, OperationKind::DeleteRows] {
            for second_kind in [OperationKind::InsertRows, OperationKind::DeleteRows] {
                for first_at in 1..=7 {
                    for second_at in 1..=7 {
                        let first = StructuralOperation {
                            id: "first".into(),
                            sheet: "S".into(),
                            kind: first_kind.clone(),
                            at: first_at,
                            count: 2,
                            style_from: None,
                            style_rows: 1,
                            style_above: false,
                            merges: false,
                            vba_unchanged: false,
                            band: None,
                            unmerged: vec![],
                        };
                        let second = StructuralOperation {
                            id: "second".into(),
                            sheet: "S".into(),
                            kind: second_kind.clone(),
                            at: second_at,
                            count: 2,
                            style_from: None,
                            style_rows: 1,
                            style_above: false,
                            merges: false,
                            vba_unchanged: false,
                            band: None,
                            unmerged: vec![],
                        };
                        let operations = [&first, &second];
                        let expected = (1..=8).find(|&index| {
                            map_span(index, index, &operations, true).unwrap().is_some()
                        });
                        let actual = anchor_shift("A1:A8", &operations).unwrap();
                        assert_eq!(
                            actual.0,
                            expected.map_or(0, |index| i64::from(index) - 1),
                            "{first_kind:?} {first_at} {second_kind:?} {second_at}"
                        );
                    }
                }
            }
        }
    }
}

impl RowOutput {
    /// Merge new cells into the row in column order with a single XML scan.
    pub(super) fn insert_cells(&mut self, mut cells: Vec<(u32, String)>) -> Result<()> {
        if cells.is_empty() {
            return Ok(());
        }
        static CELL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r#"<(?:[A-Za-z_][\w.-]*:)?c\s[^>]*?\br\s*=\s*["']([A-Z]+)[0-9]+["']"#)
                .unwrap()
        });
        if self.raw.ends_with("/>") {
            // Excel writes a formatted row without cells as `<row .../>`.
            let tag = element_tag(&self.raw)?.to_owned();
            self.raw = format!("{}></{tag}>", self.raw.trim_end_matches("/>").trim_end());
        }
        cells.sort_by_key(|(column, _)| *column);
        let closing = self.raw.rfind("</").context("row has no closing tag")?;
        let mut output = String::with_capacity(
            self.raw.len() + cells.iter().map(|(_, cell)| cell.len()).sum::<usize>(),
        );
        let mut cursor = 0;
        let mut pending = cells.into_iter().peekable();
        for captures in CELL.captures_iter(&self.raw) {
            let existing_column = column_number(&captures[1])?;
            let position = captures.get(0).unwrap().start();
            output.push_str(&self.raw[cursor..position]);
            while pending
                .peek()
                .is_some_and(|(column, _)| *column < existing_column)
            {
                let (column, cell) = pending.next().unwrap();
                output.push_str(&cell);
                self.cells.insert(column);
            }
            cursor = position;
        }
        output.push_str(&self.raw[cursor..closing]);
        for (column, cell) in pending {
            output.push_str(&cell);
            self.cells.insert(column);
        }
        output.push_str(&self.raw[closing..]);
        self.raw = output;
        Ok(())
    }

    /// The row's own style (`s` with `customFormat`), which Excel applies to
    /// cells of the row that have no format of their own.
    pub(super) fn custom_style(&self) -> Option<String> {
        let (opening, _) = xml_opening(&self.raw).ok()?;
        let attribute = |name: &str| xml_attribute_value(opening, name).ok().flatten();
        matches!(attribute("customFormat"), Some("1" | "true"))
            .then(|| attribute("s").map(str::to_owned))
            .flatten()
    }

    /// The namespace prefix used by this row's elements (e.g. `x:`).
    pub(super) fn prefix(&self) -> &str {
        let tag = self.raw[1..]
            .split([' ', '\t', '\r', '\n', '/', '>'])
            .next()
            .unwrap_or("row");
        tag.strip_suffix("row").unwrap_or("")
    }
}

/// The most characters Excel keeps in a cell, counted as UTF-16 units.
const CELL_TEXT: usize = 32_767;

/// Refuses a text no cell of a workbook holds.
pub fn ensure_cell_text(text: &str) -> Result<()> {
    let length = text.encode_utf16().count();
    ensure!(
        length <= CELL_TEXT,
        "the text has {length} characters, and an Excel cell holds at most {CELL_TEXT}: shorten it, or write it in several cells"
    );
    ensure_no_control(text)
}

pub(super) fn scalar_body(prefix: &str, value: &Value) -> Result<String> {
    Ok(match value {
        Value::Null => ">".to_owned(),
        Value::String(text) => {
            ensure_cell_text(text)?;
            let text = encode_xstring(text)
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('\r', "&#13;");
            format!(
                " t=\"inlineStr\"><{prefix}is><{prefix}t xml:space=\"preserve\">{text}</{prefix}t></{prefix}is>"
            )
        }
        Value::Bool(value) => format!(
            " t=\"b\"><{prefix}v>{}</{prefix}v>",
            if *value { 1 } else { 0 }
        ),
        Value::Number(number) => format!(" t=\"n\"><{prefix}v>{number}</{prefix}v>"),
        // A formula without its result, which Excel calculates on opening.
        Value::Object(object) if object.len() == 1 && object.contains_key("formula") => {
            let formula = object["formula"]
                .as_str()
                .and_then(|text| text.strip_prefix('='))
                .context("a formula is text starting with =")?;
            format!(
                "><{prefix}f>{}</{prefix}f>",
                formula
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            )
        }
        _ => bail!("scalar required"),
    })
}

pub(super) fn render_cell(
    original: &str,
    cell: Node<'_, '_>,
    address: &str,
    value: &Value,
    shared: &SharedStrings<'_>,
) -> Result<String> {
    let raw = &original[cell.range()];
    let (opening, _) = xml_opening(raw)?;
    let tag = opening[1..]
        .split([' ', '\t', '\r', '\n', '/', '>'])
        .next()
        .context("invalid cell tag")?;
    let prefix = tag.strip_suffix('c').context("invalid cell tag")?;
    let mut opening = remove_xml_attribute(opening, "t")?;
    // A cell holding only a format closes itself: `<c r="B2" s="3"/>`.
    opening = opening
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim_end()
        .to_owned();
    opening = replace_xml_attribute(&format!("{opening}>"), "r", address)?;
    opening = opening.trim_end_matches('>').to_owned();
    let body = if value.is_object() {
        scalar_body(prefix, value)?
    } else {
        super::text_edit::edited_body(cell, original, shared, value, prefix)?
    };
    let retained: String = cell
        .children()
        .filter(Node::is_element)
        .filter(|node| {
            !node.has_tag_name((NS, "v"))
                && !node.has_tag_name((NS, "is"))
                && !node.has_tag_name((NS, "f"))
        })
        .map(|node| &original[node.range()])
        .collect();
    Ok(format!("{opening}{body}{retained}</{tag}>"))
}

/// A cell ARP creates for `value`, with the formats and readings of its
/// characters when it is the text `own` gives.
pub(super) fn render_moved_cell(
    address: &str,
    value: &Value,
    prefix: &str,
    style: Option<&str>,
    own: Option<&OwnText>,
) -> Result<String> {
    match own.filter(|(text, _)| value.as_str() == Some(text)) {
        Some((_, body)) => Ok(cell_element(address, prefix, style, body)),
        None => render_new_cell(address, value, prefix, style),
    }
}

/// The cell at `address` with the format `style` and the content `body`.
pub(super) fn cell_element(address: &str, prefix: &str, style: Option<&str>, body: &str) -> String {
    let style = style
        .map(|s| format!(" s=\"{}\"", xml_attr(s)))
        .unwrap_or_default();
    format!("<{prefix}c r=\"{address}\"{style}{body}</{prefix}c>")
}

/// A cell ARP creates, in the sheet's namespace `prefix`, with `style` (`s`).
pub(super) fn render_new_cell(
    address: &str,
    value: &Value,
    prefix: &str,
    style: Option<&str>,
) -> Result<String> {
    Ok(cell_element(
        address,
        prefix,
        style,
        &scalar_body(prefix, value)?,
    ))
}

pub(super) struct RowTransform<'a, 'b, 's> {
    pub(super) shared: &'a SharedStrings<'s>,
    pub(super) original: &'a str,
    pub(super) original_row: u32,
    pub(super) final_row: u32,
    pub(super) sheet: &'a str,
    pub(super) operations: &'b [StructuralOperation],
    pub(super) moves: &'b Moves<'b>,
    pub(super) changes: &'b BTreeMap<(u32, u32), Value>,
    pub(super) recalc: bool,
}

pub(super) fn transform_row(
    row: Node<'_, '_>,
    raw: &str,
    context: &RowTransform<'_, '_, '_>,
) -> Result<RowOutput> {
    let mut edits: Vec<(std::ops::Range<usize>, String)> = vec![];
    let row_start = row.range().start;
    let row_open_end = raw.find('>').context("invalid row")? + 1;
    let mut row_opening = raw[..row_open_end].to_owned();
    if context.original_row != context.final_row {
        row_opening = replace_xml_attribute(&row_opening, "r", &context.final_row.to_string())?;
        edits.push((0..row_open_end, row_opening));
    }
    let mut cells = BTreeSet::new();
    for cell in row.children().filter(|node| node.has_tag_name((NS, "c"))) {
        let address = cell.attribute("r").context("missing cell address")?;
        let (column, row_number) = coordinate(address)?;
        ensure!(row_number == context.original_row, "cell/row mismatch");
        let cell_range = cell.range();
        let local_range = cell_range.start - row_start..cell_range.end - row_start;
        let Some(final_column) = transform_index(column, context.operations, false) else {
            edits.push((local_range, String::new()));
            continue;
        };
        ensure!(
            final_column <= MAX_COLUMN,
            "inserting columns in {} would push column {} past the last column of the sheet (XFD); delete columns at the right first",
            context.sheet,
            column_name(column)?
        );
        let final_address = format!("{}{}", column_name(final_column)?, context.final_row);
        cells.insert(final_column);
        let rendered = match context.changes.get(&(context.final_row, final_column)) {
            Some(value) => render_cell(
                context.original,
                cell,
                &final_address,
                value,
                context.shared,
            )?,
            None => rewrite_cell(cell, &final_address, context)?,
        };
        if rendered != context.original[cell_range] {
            edits.push((local_range, rendered));
        }
    }
    Ok(RowOutput {
        number: context.final_row,
        raw: splice(raw, edits, "worksheet")?,
        cells,
    })
}

/// The cell `cell` of the original at `address`, where the operations put it:
/// its formula's references follow the cells they name, an array formula or
/// data table keeps its range and inputs, and a stale result is left out.
pub(super) fn rewrite_cell(
    cell: Node<'_, '_>,
    address: &str,
    context: &RowTransform<'_, '_, '_>,
) -> Result<String> {
    let cell_range = cell.range();
    let start = cell_range.start;
    let local = |range: std::ops::Range<usize>| range.start - start..range.end - start;
    let raw = &context.original[cell_range.clone()];
    let mut edits: Vec<(std::ops::Range<usize>, String)> = vec![];
    if cell.attribute("r") != Some(address) {
        let (opening, _) = xml_opening(raw)?;
        edits.push((
            0..opening.len(),
            replace_xml_attribute(opening, "r", address)?,
        ));
    }
    if context.recalc && child(cell, "f").is_some() {
        if let Some(cache) = child(cell, "v") {
            edits.push((local(cache.range()), String::new()));
        }
        if let Some(formula) = child(cell, "f")
            && let Some(text) = formula.text()
            && let Some(text_node) = formula.children().find(Node::is_text)
        {
            edits.push((
                local(text_node.range()),
                xml_attr(
                    &context
                        .moves
                        .rewrite(text, Some(context.sheet))
                        .with_context(|| {
                            format!(
                                "the formula of {}!{}",
                                context.sheet,
                                cell.attribute("r").unwrap_or(address)
                            )
                        })?,
                ),
            ));
        }
        if let Some(formula) = child(cell, "f")
            && formula.attribute("t") == Some("array")
            && let Some(reference) = formula.attribute("ref")
        {
            let area = Area::parse(reference)?;
            let own = sheet_operations(context.sheet, context.moves.operations);
            operations_meeting(
                area,
                &own,
                &format!("the array formula {}!{reference}", context.sheet),
            )?;
            let mapped = map_area(area, &own)?
                .filter(|mapped| same_size(area, *mapped))
                .with_context(|| {
                    format!(
                        "row/column changes cannot cut through array formula {}!{reference}; change it in Excel",
                        context.sheet
                    )
                })?;
            let (opening, _) = xml_opening(&context.original[formula.range()])?;
            let range = local(formula.range());
            edits.push((
                range.start..range.start + opening.len(),
                replace_xml_attribute(opening, "ref", &mapped.render()?)?,
            ));
        }
        // A What-If data table keeps its range and input cells as
        // attributes of the formula in its top-left cell.
        if let Some(formula) = child(cell, "f")
            && formula.attribute("t") == Some("dataTable")
        {
            let (opening, _) = xml_opening(&context.original[formula.range()])?;
            let mut rewritten = opening.to_owned();
            if let Some(reference) = formula.attribute("ref") {
                let area = Area::parse(reference)?;
                let own = sheet_operations(context.sheet, context.moves.operations);
                operations_meeting(
                    area,
                    &own,
                    &format!("the data table {}!{reference}", context.sheet),
                )?;
                let mapped = map_area(area, &own)?
                    .filter(|mapped| same_size(area, *mapped))
                    .with_context(|| {
                        format!(
                            "row/column changes cannot cut through data table {}!{reference}; change it in Excel",
                            context.sheet
                        )
                    })?;
                rewritten = replace_xml_attribute(&rewritten, "ref", &mapped.render()?)?;
            }
            for input in ["r1", "r2"] {
                if let Some(address) = formula.attribute(input) {
                    let mapped = map_coordinate(
                        context.sheet,
                        address,
                        context.moves.operations,
                    )?
                    .with_context(|| {
                        format!(
                            "row/column changes would delete input cell {}!{address} of a data table; change it in Excel",
                            context.sheet
                        )
                    })?;
                    rewritten = replace_xml_attribute(&rewritten, input, &mapped)?;
                }
            }
            if rewritten != opening {
                let range = local(formula.range());
                edits.push((range.start..range.start + opening.len(), rewritten));
            }
        }
    }
    splice(raw, edits, "cell")
}

/// The area the cells of `rows` span, or `None` when the rows hold no cells.
pub(super) fn used_range(rows: &[RowOutput]) -> Option<Area> {
    let mut span: Option<Area> = None;
    for row in rows {
        let (Some(&first), Some(&last)) = (row.cells.first(), row.cells.last()) else {
            continue;
        };
        let (rows, columns) = match span {
            Some(Area {
                rows: Some((top, bottom)),
                columns: Some((left, right)),
            }) => (
                (top.min(row.number), bottom.max(row.number)),
                (left.min(first), right.max(last)),
            ),
            _ => ((row.number, row.number), (first, last)),
        };
        span = Some(Area {
            rows: Some(rows),
            columns: Some(columns),
        });
    }
    span
}

/// Widens the worksheet's `dimension` to cover `used`. Moving rows keeps the
/// recorded range in place, but a row inserted below it holds cells outside it,
/// and readers that trust the dimension would skip them.
pub(super) fn cover_dimension(worksheet: &str, used: Area) -> Result<String> {
    let doc = xml(worksheet.as_bytes())?;
    let Some(dimension) = child(doc.root_element(), "dimension") else {
        return Ok(worksheet.to_owned());
    };
    let Some(reference) = dimension.attribute("ref") else {
        return Ok(worksheet.to_owned());
    };
    let recorded = Area::parse(reference)?;
    let (Some((top, bottom)), Some((left, right)), Some(rows), Some(columns)) =
        (recorded.rows, recorded.columns, used.rows, used.columns)
    else {
        return Ok(worksheet.to_owned());
    };
    // A sheet without cells records A1, which covers nothing.
    let empty = reference == "A1";
    let covered = Area {
        rows: Some(if empty {
            rows
        } else {
            (top.min(rows.0), bottom.max(rows.1))
        }),
        columns: Some(if empty {
            columns
        } else {
            (left.min(columns.0), right.max(columns.1))
        }),
    };
    if covered == recorded {
        return Ok(worksheet.to_owned());
    }
    let range = opening_range(worksheet, dimension)?;
    let opening = replace_xml_attribute(&worksheet[range.clone()], "ref", &covered.render()?)?;
    let mut result = worksheet.to_owned();
    result.replace_range(range, &opening);
    Ok(result)
}

/// An inserted row, formatted like `template` (the `style_from` row) when given.
/// It is shown even when the template row is hidden or collapsed, since a new
/// row that could not be seen would hide the values written to it.
pub(super) fn new_row(template: Option<&str>, number: u32, prefix: &str) -> RowOutput {
    let opening = template
        .and_then(|raw| xml_opening(raw).ok().map(|(opening, _)| opening))
        .and_then(|opening| replace_xml_attribute(opening, "r", &number.to_string()).ok())
        .and_then(|opening| remove_xml_attribute(&opening, "hidden").ok())
        .and_then(|opening| remove_xml_attribute(&opening, "collapsed").ok())
        .map(|opening| {
            // A template row without cells is written `<row .../>`.
            let open = opening
                .trim_end_matches('>')
                .trim_end_matches('/')
                .trim_end();
            format!("{open}>")
        })
        .unwrap_or_else(|| format!("<{prefix}row r=\"{number}\">"));
    let tag = opening[1..]
        .split([' ', '\t', '\r', '\n', '/', '>'])
        .next()
        .unwrap_or("row");
    RowOutput {
        number,
        raw: format!("{opening}</{tag}>"),
        cells: BTreeSet::new(),
    }
}

/// Whether a mapped area only moved, keeping its height and width.
pub(super) fn same_size(before: Area, after: Area) -> bool {
    let length = |span: Option<(u32, u32)>| span.map(|(a, b)| b - a);
    length(before.columns) == length(after.columns) && length(before.rows) == length(after.rows)
}

pub(super) fn element_tag(opening: &str) -> Result<&str> {
    opening[1..]
        .split([' ', '\t', '\r', '\n', '/', '>'])
        .next()
        .context("invalid XML element")
}

/// Expands shared formulas into per-cell formulas where row/column operations
/// would change them. Excel derives each member from the master cell, which is
/// no longer valid once cells between them move. On edited sheets every group
/// is expanded because the cells themselves move.
pub(super) fn unshare_formulas(
    original: &str,
    sheet: &str,
    moves: &Moves<'_>,
    edited: bool,
) -> Result<Option<String>> {
    // The shared formulas are found a part of the rows at a time, each by
    // the place of its element in the sheet.
    let mut masters = BTreeMap::new();
    let mut groups: BTreeMap<String, Vec<(std::ops::Range<usize>, u32, u32)>> = BTreeMap::new();
    super::writeback::pieces(original, |piece| {
        for cell in piece
            .doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "c")))
        {
            let Some(formula) = child(cell, "f") else {
                continue;
            };
            if formula.attribute("t") != Some("shared") {
                continue;
            }
            let group = formula
                .attribute("si")
                .context("shared formula without si")?;
            let (column, row) = coordinate(cell.attribute("r").context("missing cell address")?)?;
            if formula.attribute("ref").is_some()
                && let Some(text) = formula.text()
            {
                masters.insert(group.to_owned(), (column, row, text.to_owned()));
            }
            groups.entry(group.to_owned()).or_default().push((
                piece.at(formula.range())?,
                column,
                row,
            ));
        }
        Ok(())
    })?;
    let mut edits = vec![];
    for (group, members) in &groups {
        let Some((master_column, master_row, text)) = masters.get(group) else {
            continue;
        };
        let texts = members
            .iter()
            .map(|(_, column, row)| {
                shift_relative(
                    text,
                    i64::from(*row) - i64::from(*master_row),
                    i64::from(*column) - i64::from(*master_column),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let mut changes = edited;
        for text in &texts {
            changes = changes || moves.rewrite(text, Some(sheet))? != *text;
        }
        if !changes {
            continue;
        }
        for ((formula, _, _), text) in members.iter().zip(texts) {
            let (opening, _) = xml_opening(&original[formula.clone()])?;
            let tag = element_tag(opening)?;
            let mut opening = opening.to_owned();
            for attribute in ["t", "ref", "si"] {
                opening = remove_xml_attribute(&opening, attribute)?;
            }
            let opening = opening
                .trim_end_matches('>')
                .trim_end_matches('/')
                .trim_end();
            edits.push((
                formula.clone(),
                format!("{opening}>{}</{tag}>", xml_attr(&text)),
            ));
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    splice(original, edits, "shared formula").map(Some)
}

/// What stands for the rows of a worksheet while the sheet around them is
/// rewritten: a comment, which no rewriting reads.
pub(super) const ROWS_HERE: &str = "<!--arp4-rows-->";

/// The worksheet `text` without its rows, for what reads only the sheet
/// around them: its tree is a small one, where the whole sheet's took
/// several times the sheet's text.
pub(super) fn around_rows(text: &str) -> Result<std::borrow::Cow<'_, str>> {
    Ok(match SheetData::of(text)? {
        Some(data) => data.rest(text).into(),
        None => text.into(),
    })
}

/// The worksheet `text` as `rewrite` leaves it, none when it leaves it as it
/// is. `rewrite` changes nothing in the rows, cells, values and texts of the
/// sheet, and is given the sheet without them. A cell with an extension list
/// may hold what it rewrites, and a sheet holding the mark of the rows
/// cannot be told from it: those are rewritten whole.
pub(super) fn rewrite_around_rows(
    text: &str,
    rewrite: impl FnOnce(&str) -> Result<String>,
) -> Result<Option<String>> {
    let rows = SheetData::of(text)?
        .map(|data| data.inner())
        .filter(|rows| !text.contains(ROWS_HERE) && !text[rows.clone()].contains("extLst"));
    let Some(rows) = rows else {
        let rewritten = rewrite(text)?;
        return Ok((rewritten != text).then_some(rewritten));
    };
    let around = format!("{}{ROWS_HERE}{}", &text[..rows.start], &text[rows.end..]);
    let rewritten = rewrite(&around)?;
    if rewritten == around {
        return Ok(None);
    }
    let at = rewritten.find(ROWS_HERE).context("worksheet rows lost")?;
    let mut result = String::with_capacity(rewritten.len() + rows.len());
    result.push_str(&rewritten[..at]);
    result.push_str(&text[rows]);
    result.push_str(&rewritten[at + ROWS_HERE.len()..]);
    Ok(Some(result))
}

/// The sqref a conditional-format or validation formula is relative to.
fn rule_sqref(node: Node<'_, '_>) -> Option<String> {
    let owner = node.ancestors().find(|n| {
        matches!(n.tag_name().namespace(), Some(NS) | Some(X14))
            && matches!(
                n.tag_name().name(),
                "conditionalFormatting" | "dataValidation"
            )
    })?;
    owner.attribute("sqref").map(str::to_owned).or_else(|| {
        owner
            .children()
            .find(|n| n.has_tag_name((XM, "sqref")))
            .and_then(|n| n.text())
            .map(str::to_owned)
    })
}

/// Offset from the old top-left cell of `sqref` to the old cell that becomes
/// the new top-left. Rule formulas are written relative to that cell, so they
/// are re-expressed from it before references move.
pub(super) fn anchor_shift(sqref: &str, operations: &[&StructuralOperation]) -> Result<(i64, i64)> {
    let areas = sqref
        .split_whitespace()
        .map(Area::parse)
        .collect::<Result<Vec<_>>>()?;
    let Some(first) = areas.first() else {
        return Ok((0, 0));
    };
    let survivor = |span: Option<(u32, u32)>,
                    row: bool,
                    operations: &[StructuralOperation]|
     -> Result<Option<u32>> {
        let Some((start, end)) = span else {
            return Ok(Some(1));
        };
        // Original coordinates remain ordered. Track their surviving contiguous
        // intervals and current positions through each structural operation.
        let mut segments = vec![(start, end, u64::from(start))];
        for operation in operations.iter().filter(|op| op.row_operation() == row) {
            let mut next = Vec::with_capacity(segments.len() + 1);
            let at = u64::from(operation.at);
            let count = u64::from(operation.count);
            for (original_start, original_end, current_start) in segments {
                let current_end = current_start + u64::from(original_end - original_start);
                if operation.insertion() {
                    if at <= current_start {
                        next.push((original_start, original_end, current_start + count));
                    } else if at <= current_end {
                        let split = original_start + (at - current_start) as u32;
                        next.push((original_start, split - 1, current_start));
                        next.push((split, original_end, at + count));
                    } else {
                        next.push((original_start, original_end, current_start));
                    }
                } else {
                    let last = at + count - 1;
                    if current_start < at {
                        let left_end =
                            original_start + (at.min(current_end + 1) - current_start) as u32 - 1;
                        next.push((original_start, left_end, current_start));
                    }
                    if current_end > last {
                        let right_start =
                            original_start + (current_start.max(last + 1) - current_start) as u32;
                        next.push((
                            right_start,
                            original_end,
                            current_start.max(last + 1) - count,
                        ));
                    }
                }
            }
            segments = next;
            if segments.is_empty() {
                break;
            }
        }
        let first = segments.first().map(|segment| segment.0);
        if let Some(index) = first {
            let operations: Vec<&StructuralOperation> = operations.iter().collect();
            map_span(index, index, &operations, row)?;
        }
        Ok(first)
    };
    for area in &areas {
        // Cells shifted in a band move the range as whole rows or columns
        // when the band holds it across; a band reaching part of it splits
        // it and leaves its first part where it is.
        let held = operations_holding(*area, operations)?;
        if let (Some(row), Some(column)) = (
            survivor(area.rows, true, &held)?,
            survivor(area.columns, false, &held)?,
        ) {
            return Ok((
                i64::from(row) - i64::from(first.first_row()),
                i64::from(column) - i64::from(first.first_column()),
            ));
        }
    }
    Ok((0, 0))
}

pub(super) fn opening_range(original: &str, node: Node<'_, '_>) -> Result<std::ops::Range<usize>> {
    let start = node.range().start;
    Ok(start..start + opening_length(&original[node.range()])?)
}

/// Attribute changes collected per element, so that several attributes of
/// one opening tag can change together.
#[derive(Default)]
pub(super) struct AttributeEdits(BTreeMap<usize, (std::ops::Range<usize>, String)>);

impl AttributeEdits {
    pub(super) fn set(
        &mut self,
        original: &str,
        node: Node<'_, '_>,
        name: &str,
        value: &str,
    ) -> Result<()> {
        let range = opening_range(original, node)?;
        let (_, opening) = self
            .0
            .entry(range.start)
            .or_insert_with(|| (range.clone(), original[range].to_owned()));
        *opening = replace_xml_attribute(opening, name, &xml_attr(value))?;
        Ok(())
    }

    fn remove(&mut self, original: &str, node: Node<'_, '_>, name: &str) -> Result<()> {
        let range = opening_range(original, node)?;
        let (_, opening) = self
            .0
            .entry(range.start)
            .or_insert_with(|| (range.clone(), original[range].to_owned()));
        *opening = remove_xml_attribute(opening, name)?;
        Ok(())
    }

    pub(super) fn into_edits(self) -> impl Iterator<Item = (std::ops::Range<usize>, String)> {
        self.0.into_values()
    }
}

/// Applies non-overlapping edits after dropping those inside removed ranges.
pub(super) fn apply_edits(
    original: &str,
    mut edits: Vec<(std::ops::Range<usize>, String)>,
    mut removals: Vec<std::ops::Range<usize>>,
) -> Result<String> {
    removals.sort_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
    removals.dedup_by(|inner, outer| outer.start <= inner.start && inner.end <= outer.end);
    // XML ranges nest or are disjoint, so the removals left are disjoint and
    // only the last one starting at or before an edit can contain it.
    edits.retain(|(range, _)| {
        let before = removals.partition_point(|removed| removed.start <= range.start);
        !before
            .checked_sub(1)
            .is_some_and(|last| range.end <= removals[last].end)
    });
    edits.extend(removals.into_iter().map(|range| (range, String::new())));
    splice(original, edits, "reference")
}

/// Containers that become invalid when their last item is removed, with the
/// number of ancestor levels removed along with them.
const CONTAINERS: [(&str, &str, usize); 13] = [
    (NS, "mergeCells", 0),
    (NS, "rowBreaks", 0),
    (NS, "colBreaks", 0),
    (NS, "dataValidations", 0),
    (NS, "hyperlinks", 0),
    (NS, "cols", 0),
    (NS, "protectedRanges", 0),
    (NS, "ignoredErrors", 0),
    (NS, "cellWatches", 0),
    (X14, "conditionalFormattings", 0),
    (X14, "dataValidations", 0),
    (X14, "sparklines", 1),
    (X14, "sparklineGroups", 0),
];

/// The worksheet `text` with the merged `ranges` added: into its mergeCells,
/// or into new mergeCells where the worksheet's schema places them.
pub(super) fn add_merges(text: &str, ranges: &[String]) -> Result<String> {
    /// The worksheet members mergeCells follows, in order.
    const BEFORE: [&str; 9] = [
        "sheetData",
        "sheetCalcPr",
        "sheetProtection",
        "protectedRanges",
        "scenarios",
        "autoFilter",
        "sortState",
        "dataConsolidate",
        "customSheetViews",
    ];
    let doc = xml(text.as_bytes())?;
    let root = doc.root_element();
    let prefix = element_tag(&text[root.range()])?
        .strip_suffix("worksheet")
        .context("invalid worksheet tag")?;
    let cells: String = ranges
        .iter()
        .map(|range| format!(r#"<{prefix}mergeCell ref="{}"/>"#, xml_attr(range)))
        .collect();
    let mut out = text.to_owned();
    match child(root, "mergeCells") {
        Some(merges) if !text[merges.range()].ends_with("/>") => {
            let raw = &text[merges.range()];
            let close = merges.range().start + raw.rfind("</").context("invalid mergeCells")?;
            out.insert_str(close, &cells);
        }
        Some(merges) => {
            out.replace_range(
                merges.range(),
                &format!(r#"<{prefix}mergeCells count="0">{cells}</{prefix}mergeCells>"#),
            );
        }
        None => {
            let after = root
                .children()
                .rfind(|node| BEFORE.iter().any(|name| node.has_tag_name((NS, *name))))
                .context("worksheet without sheetData")?;
            out.insert_str(
                after.range().end,
                &format!(r#"<{prefix}mergeCells count="0">{cells}</{prefix}mergeCells>"#),
            );
        }
    }
    tidy_containers(out)
}

/// Removes emptied containers (then emptied extensions) and refreshes counts.
pub(super) fn tidy_containers(mut text: String) -> Result<String> {
    loop {
        let doc = xml(text.as_bytes())?;
        let empty = doc.descendants().find_map(|node| {
            if node.children().any(|c| c.is_element()) {
                return None;
            }
            if let Some((_, _, level)) = CONTAINERS
                .iter()
                .find(|(ns, name, _)| node.has_tag_name((*ns, *name)))
            {
                return node.ancestors().nth(*level).map(|n| n.range());
            }
            (node.has_tag_name((NS, "ext")) || node.has_tag_name((NS, "extLst")))
                .then(|| node.range())
        });
        let Some(range) = empty else {
            break;
        };
        text.replace_range(range, "");
    }
    let doc = xml(text.as_bytes())?;
    let mut attributes = AttributeEdits::default();
    for node in doc.descendants().filter(|node| {
        node.attribute("count").is_some()
            && (node.has_tag_name((NS, "mergeCells"))
                || node.has_tag_name((NS, "dataValidations"))
                || node.has_tag_name((X14, "dataValidations"))
                || node.has_tag_name((NS, "rowBreaks"))
                || node.has_tag_name((NS, "colBreaks")))
    }) {
        let count = node.children().filter(Node::is_element).count().to_string();
        if node.attribute("count") != Some(count.as_str()) {
            attributes.set(&text, node, "count", &count)?;
        }
        if let Some(manual) = node.attribute("manualBreakCount") {
            let breaks = node
                .children()
                .filter(|brk| brk.is_element() && brk.attribute("man") == Some("1"))
                .count()
                .to_string();
            if manual != breaks {
                attributes.set(&text, node, "manualBreakCount", &breaks)?;
            }
        }
    }
    apply_edits(&text, attributes.into_edits().collect(), vec![])
}

/// Whether each conditional format and data validation of a sheet with the
/// `operations` is written again whole, split as Excel splits it, and so as
/// any number of elements: where cells shift within a band, and where lines
/// are deleted after others were inserted or deleted, as a range may then
/// begin with a line inserted, which no cell of the original reads the
/// formulas from, or with one whose own cells read a line deleted before.
pub(super) fn rules_written_whole(operations: &[&StructuralOperation]) -> bool {
    let mut changed = (false, false);
    operations.iter().any(|operation| {
        let rows = operation.row_operation();
        let before = if rows { &mut changed.0 } else { &mut changed.1 };
        let first = !std::mem::replace(before, true);
        !operation.whole() || !operation.insertion() && !first
    })
}

/// Rewrites references held outside cell values. Every sheet updates formulas
/// that point at edited sheets (cell formulas only when `cells_transformed` is
/// false, because row transformation already rewrote them); edited sheets also
/// move their own ranges: merges, conditional formats, validations, hyperlink
/// cells, filters, sorting, protected ranges, What-If scenarios, watched
/// cells, column widths and extension ranges.
pub(super) fn rewrite_sheet_references(
    original: &str,
    sheet: &str,
    moves: &Moves<'_>,
    cells_transformed: bool,
) -> Result<String> {
    let own = sheet_operations(sheet, moves.operations);
    let edited = !own.is_empty();
    let columns_changed = own.iter().any(|o| !o.row_operation());
    let doc = xml(original.as_bytes())?;
    let mut removals = vec![];
    let mut edits = vec![];
    let mut attributes = AttributeEdits::default();
    let rewrite_text = |node: Node<'_, '_>, shift: (i64, i64), edits: &mut Vec<_>| -> Result<()> {
        let (Some(text), Some(text_node)) = (node.text(), node.children().find(Node::is_text))
        else {
            return Ok(());
        };
        let shifted = if shift == (0, 0) {
            text.to_owned()
        } else {
            shift_relative(text, shift.0, shift.1)?
        };
        let rewritten = moves.rewrite(&shifted, Some(sheet))?;
        if rewritten != text {
            edits.push((text_node.range(), xml_attr(&rewritten)));
        }
        Ok(())
    };
    let rule_shift = |node: Node<'_, '_>| -> Result<(i64, i64)> {
        match rule_sqref(node) {
            Some(sqref) if edited => anchor_shift(&sqref, &own),
            _ => Ok((0, 0)),
        }
    };
    let one_by_one = rules_written_whole(&own);
    let others: Vec<StructuralOperation> = moves
        .operations
        .iter()
        .filter(|operation| operation.sheet.to_lowercase() != sheet.to_lowercase())
        .cloned()
        .collect();
    let mut rules: Vec<std::ops::Range<usize>> = vec![];
    for node in doc.descendants().filter(Node::is_element) {
        if rules
            .iter()
            .any(|rule| rule.start <= node.range().start && node.range().end <= rule.end)
        {
            continue;
        }
        if one_by_one
            && matches!(
                (node.tag_name().namespace(), node.tag_name().name()),
                (
                    Some(NS) | Some(X14),
                    "conditionalFormatting" | "dataValidation"
                )
            )
        {
            let relocated = super::rules::relocate_rule(original, node, sheet, &own, &others)?;
            if relocated.is_empty() {
                removals.push(node.range());
            } else {
                edits.push((node.range(), relocated));
            }
            rules.push(node.range());
            continue;
        }
        let name = node.tag_name().name();
        match (node.tag_name().namespace(), name) {
            (Some(NS), "f") if !cells_transformed => rewrite_text(node, (0, 0), &mut edits)?,
            // A sparkline whose cells are deleted keeps no source, as Excel
            // writes it.
            (Some(XM), "f")
                if node
                    .parent_element()
                    .is_some_and(|parent| parent.has_tag_name((X14, "sparkline")))
                    && node
                        .text()
                        .map(|text| moves.rewrite(text, Some(sheet)))
                        .transpose()?
                        .is_some_and(|text| text.contains("#REF!")) =>
            {
                removals.push(node.range())
            }
            (Some(NS), "formula" | "formula1" | "formula2") | (Some(XM), "f") => {
                rewrite_text(node, rule_shift(node)?, &mut edits)?
            }
            (Some(XM), "sqref") if edited => {
                let text = node.text().unwrap_or("");
                let formatting = node.parent_element().is_some_and(|owner| {
                    matches!(
                        owner.tag_name().name(),
                        "conditionalFormatting" | "dataValidation"
                    )
                });
                match map_sqref(text, &own, formatting)? {
                    Some(mapped) if mapped != text => {
                        let text_node =
                            node.children().find(Node::is_text).context("empty sqref")?;
                        edits.push((text_node.range(), mapped));
                    }
                    Some(_) => {}
                    None => removals.push(
                        node.parent_element()
                            .context("sqref without owner")?
                            .range(),
                    ),
                }
            }
            (Some(NS), _) => {
                // Hyperlink `location` targets stay as written; Excel does not
                // update them when rows or columns move.
                if !edited {
                    continue;
                }
                // One element is of one range, so a link is written again for
                // each other part cells shifted in a band leave it in.
                if name == "hyperlink"
                    && let Some(reference) = node.attribute("ref")
                {
                    let area = Area::parse(reference)?;
                    let parts = map_parts(area, own.iter().copied(), false)?;
                    if parts.is_empty() {
                        removals.push(node.range());
                    } else if parts != [area] {
                        let opening = opening_range(original, node)?;
                        let mut written = String::new();
                        for (index, part) in parts.iter().enumerate() {
                            let text = &original[opening.clone()];
                            // Excel gives each element an identity of its own.
                            let text = if index > 0 && text.contains("xr:uid") {
                                remove_xml_attribute(text, "xr:uid")?
                            } else {
                                text.to_owned()
                            };
                            written.push_str(&replace_xml_attribute(
                                &text,
                                "ref",
                                &xml_attr(&part.render()?),
                            )?);
                            written.push_str(&original[opening.end..node.range().end]);
                        }
                        edits.push((node.range(), written));
                    }
                }
                if matches!(
                    name,
                    "mergeCell" | "dimension" | "autoFilter" | "sortState" | "sortCondition"
                ) && let Some(reference) = node.attribute("ref")
                {
                    let area = Area::parse(reference)?;
                    let mapped = if name == "mergeCell" {
                        map_merge(area, &own)?
                    } else {
                        map_area(area, &own)?
                    };
                    match mapped {
                        Some(mapped) if mapped != area => {
                            attributes.set(original, node, "ref", &mapped.render()?)?
                        }
                        Some(_) => {}
                        None if name == "dimension" => {
                            attributes.set(original, node, "ref", "A1")?
                        }
                        None => removals.push(node.range()),
                    }
                }
                if matches!(
                    name,
                    "conditionalFormatting" | "dataValidation" | "protectedRange" | "ignoredError"
                ) && let Some(sqref) = node.attribute("sqref")
                {
                    let formatting = matches!(name, "conditionalFormatting" | "dataValidation");
                    match map_sqref(sqref, &own, formatting)? {
                        Some(mapped) if mapped != sqref => {
                            attributes.set(original, node, "sqref", &mapped)?
                        }
                        Some(_) => {}
                        None => removals.push(node.range()),
                    }
                }
                if name == "scenarios" {
                    scenarios_edit(original, node, &own, &mut removals, &mut attributes)?;
                }
                if name == "cellWatch" {
                    let cell = node.attribute("r").context("watched cell without r")?;
                    match map_area(Area::parse(cell)?, &own)? {
                        Some(mapped) => attributes.set(original, node, "r", &mapped.render()?)?,
                        None => removals.push(node.range()),
                    }
                }
                if name == "col" {
                    let min: u32 = node.attribute("min").context("col without min")?.parse()?;
                    let max: u32 = node.attribute("max").context("col without max")?.parse()?;
                    // A column inserted after a hidden one is shown, as in Excel;
                    // other widths and formats carry over to it.
                    let hidden = matches!(node.attribute("hidden"), Some("1" | "true"));
                    let mapped = if hidden {
                        map_span(min, max, &own, false)?
                    } else {
                        map_format_span(min, max, &own, false)?
                    };
                    match mapped {
                        Some((a, b)) if (a, b) != (min, max) => {
                            attributes.set(original, node, "min", &a.to_string())?;
                            attributes.set(original, node, "max", &b.to_string())?;
                        }
                        Some(_) => {}
                        None => removals.push(node.range()),
                    }
                }
                // Color scale, data bar and icon set thresholds may be formulas
                // such as `$B$1`; plain numbers stay as written.
                if name == "cfvo"
                    && let Some(value) = node.attribute("val")
                    && value.parse::<f64>().is_err()
                {
                    let shift = rule_shift(node)?;
                    let shifted = if shift == (0, 0) {
                        value.to_owned()
                    } else {
                        shift_relative(value, shift.0, shift.1)?
                    };
                    let rewritten = moves.rewrite(&shifted, Some(sheet))?;
                    if rewritten != value {
                        attributes.set(original, node, "val", &rewritten)?;
                    }
                }
                // A break at `id` ends a page after that row or column, so it
                // follows the row or column that starts the next page.
                if name == "brk"
                    && let Some(axis) = node
                        .parent_element()
                        .map(|breaks| breaks.tag_name().name())
                        .filter(|breaks| matches!(*breaks, "rowBreaks" | "colBreaks"))
                {
                    let id: u32 = node
                        .attribute("id")
                        .context("page break without id")?
                        .parse()?;
                    match map_span(id + 1, id + 1, &own, axis == "rowBreaks")? {
                        Some((next, _)) if next != id + 1 => {
                            attributes.set(original, node, "id", &(next - 1).to_string())?
                        }
                        Some(_) => {}
                        None => removals.push(node.range()),
                    }
                }
                if name == "filterColumn" && columns_changed {
                    filter_column_edit(original, node, &own, &mut removals, &mut attributes)?;
                }
                if name == "pane"
                    && node
                        .parent_element()
                        .is_some_and(|view| view.has_tag_name((NS, "sheetView")))
                {
                    frozen_pane_edit(original, node, &own, &mut attributes)?;
                }
            }
            _ => {}
        }
    }
    edits.extend(attributes.into_edits());
    let result = if edits.is_empty() && removals.is_empty() {
        original.to_owned()
    } else {
        tidy_containers(apply_edits(original, edits, removals)?)?
    };
    inherit_sparklines(result, &own)
}

/// [`rewrite_sheet_references`] of a sheet no operation moves the cells of,
/// its rows read a part at a time: the formulas of its cells are rewritten,
/// then the sheet around its rows. A sheet [`rewrite_around_rows`] rewrites
/// whole is rewritten whole.
pub(super) fn rewrite_unmoved_sheet(
    original: &str,
    sheet: &str,
    moves: &Moves<'_>,
) -> Result<String> {
    let whole = || rewrite_sheet_references(original, sheet, moves, false);
    let Some(data) = SheetData::of(original)? else {
        return whole();
    };
    if original.contains(ROWS_HERE) || original[data.inner()].contains("extLst") {
        return whole();
    }
    let mut edits = vec![];
    super::writeback::pieces(original, |piece| {
        for formula in piece
            .doc
            .descendants()
            .filter(|node| piece.rows() && node.has_tag_name((NS, "f")))
        {
            let (Some(text), Some(text_node)) =
                (formula.text(), formula.children().find(Node::is_text))
            else {
                continue;
            };
            let rewritten = moves.rewrite(text, Some(sheet))?;
            if rewritten != text {
                edits.push((piece.at(text_node.range())?, xml_attr(&rewritten)));
            }
        }
        Ok(())
    })?;
    // A sheet with a formula rewritten is tidied as one with a reference
    // around its rows rewritten is.
    let rewritten_rows = !edits.is_empty();
    let formulas = if rewritten_rows {
        std::borrow::Cow::Owned(splice(original, edits, "reference")?)
    } else {
        std::borrow::Cow::Borrowed(original)
    };
    let around = rewrite_around_rows(&formulas, |text| {
        let rewritten = rewrite_sheet_references(text, sheet, moves, false)?;
        if rewritten_rows && rewritten == text {
            return tidy_containers(rewritten);
        }
        Ok(rewritten)
    })?;
    Ok(around.unwrap_or_else(|| formulas.into_owned()))
}

/// The pre-operation position of a final position, or `None` when it was
/// inserted.
pub(crate) fn original_position(
    mut position: u32,
    operations: &[&StructuralOperation],
    row: bool,
) -> Option<u32> {
    for operation in operations
        .iter()
        .rev()
        .filter(|o| o.row_operation() == row && o.whole())
    {
        let end = operation.at + operation.count;
        if operation.insertion() {
            if (operation.at..end).contains(&position) {
                return None;
            }
            if position >= end {
                position -= operation.count;
            }
        } else if position >= operation.at {
            position += operation.count;
        }
    }
    Some(position)
}

/// The pre-operation position a final position is, or takes its format from:
/// an inserted row or column is formatted like the one before it as it is
/// inserted, also when that one is deleted since. None for one inserted
/// before every other.
pub(super) fn formatted_position(
    mut position: u32,
    operations: &[&StructuralOperation],
    row: bool,
) -> Option<u32> {
    for (done, operation) in operations.iter().enumerate().rev() {
        if operation.insertion()
            && operation.whole()
            && operation.row_operation() == row
            && (operation.at..operation.at + operation.count).contains(&position)
        {
            position = operation.at.checked_sub(1).filter(|&before| before > 0)?;
        } else {
            position = original_position(position, &operations[done..=done], row)?;
        }
    }
    Some(position)
}

/// Surviving inserted positions in final coordinates, as half-open intervals.
/// Adjacent intervals are joined so the position immediately before an interval
/// is always an original row or column.
pub(super) struct InsertedIntervals(Vec<(u32, u32)>);

impl InsertedIntervals {
    pub(super) fn new(operations: &[&StructuralOperation], row: bool) -> Self {
        let mut intervals = Vec::<(u32, u32)>::new();
        // Cells inserted in a band are no inserted row or column.
        for operation in operations
            .iter()
            .filter(|o| o.row_operation() == row && o.whole())
        {
            let end = operation.at + operation.count;
            let mut next = Vec::with_capacity(intervals.len() + 2);
            for (start, stop) in intervals {
                if start < operation.at {
                    next.push((start, stop.min(operation.at)));
                }
                if stop > operation.at {
                    if operation.insertion() {
                        next.push((
                            start.max(operation.at) + operation.count,
                            stop + operation.count,
                        ));
                    } else if stop > end {
                        next.push((start.max(end) - operation.count, stop - operation.count));
                    }
                }
            }
            if operation.insertion() {
                next.push((operation.at, end));
            }
            next.sort_unstable();
            let mut joined: Vec<(u32, u32)> = Vec::with_capacity(next.len());
            for (start, stop) in next {
                if let Some(last) = joined.last_mut()
                    && start <= last.1
                {
                    last.1 = last.1.max(stop);
                } else {
                    joined.push((start, stop));
                }
            }
            intervals = joined;
        }
        Self(intervals)
    }

    /// Excel formats inserted rows like the row above, and columns like the
    /// column to the left. None means the position was original or has no
    /// original predecessor.
    pub(super) fn inherited_from(&self, position: u32) -> Option<u32> {
        let index = self.0.partition_point(|&(_, stop)| stop <= position);
        let &(start, stop) = self.0.get(index)?;
        if start > 1 && start <= position && position < stop {
            Some(start - 1)
        } else {
            None
        }
    }

    /// The final position after the inserted run holding `position`.
    pub(super) fn end_of(&self, position: u32) -> Option<u32> {
        let index = self.0.partition_point(|&(_, stop)| stop <= position);
        let &(start, stop) = self.0.get(index)?;
        (start <= position && position < stop).then_some(stop)
    }

    /// The inserted positions.
    pub(super) fn positions(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().flat_map(|&(start, stop)| start..stop)
    }
}

/// Adds sparklines to rows/columns inserted after a sparkline cell, copying
/// it with its data range moved like a copied formula, as Excel does.
fn inherit_sparklines(text: String, operations: &[&StructuralOperation]) -> Result<String> {
    if !operations.iter().any(|o| o.insertion()) {
        return Ok(text);
    }
    let doc = xml(text.as_bytes())?;
    let mut edits = vec![];
    let inserted_rows = InsertedIntervals::new(operations, true);
    let inserted_columns = InsertedIntervals::new(operations, false);
    for sparkline in doc
        .descendants()
        .filter(|n| n.has_tag_name((X14, "sparkline")))
    {
        let (Some(formula), Some(location)) = (
            child_ns(sparkline, XM, "f"),
            child_ns(sparkline, XM, "sqref"),
        ) else {
            continue;
        };
        let (Some(source), Some(cell)) = (formula.text(), location.text()) else {
            continue;
        };
        let Ok((column, row)) = coordinate(cell.trim()) else {
            continue;
        };
        let (Some(source_text), Some(location_text)) = (
            formula.children().find(Node::is_text),
            location.children().find(Node::is_text),
        ) else {
            continue;
        };
        let start = sparkline.range().start;
        let raw = &text[sparkline.range()];
        let mut added = String::new();
        for (is_row, origin, inserted) in [
            (true, row, &inserted_rows),
            (false, column, &inserted_columns),
        ] {
            let mut position = origin + 1;
            while inserted.inherited_from(position) == Some(origin) {
                let delta = i64::from(position - origin);
                let (new_source, new_cell) = if is_row {
                    (
                        shift_relative(source, delta, 0)?,
                        format!("{}{position}", column_name(column)?),
                    )
                } else {
                    (
                        shift_relative(source, 0, delta)?,
                        format!("{}{row}", column_name(position)?),
                    )
                };
                let local = |range: std::ops::Range<usize>| range.start - start..range.end - start;
                added.push_str(&apply_edits(
                    raw,
                    vec![
                        (local(source_text.range()), xml_attr(&new_source)),
                        (local(location_text.range()), new_cell),
                    ],
                    vec![],
                )?);
                position += 1;
            }
        }
        if !added.is_empty() {
            let end = sparkline.range().end;
            edits.push((end..end, added));
        }
    }
    apply_edits(&text, edits, vec![])
}

/// Keeps the frozen rows and columns of a sheet view as Excel does (checked
/// against Excel): rows or columns inserted or deleted above or left of the
/// split change how many are frozen, at least one staying frozen, and the
/// scrolled pane then starts right after them. Selections stay as they are.
fn frozen_pane_edit(
    original: &str,
    node: Node<'_, '_>,
    operations: &[&StructuralOperation],
    attributes: &mut AttributeEdits,
) -> Result<()> {
    if !matches!(node.attribute("state"), Some("frozen" | "frozenSplit")) {
        return Ok(());
    }
    let mut top_left = node.attribute("topLeftCell").map(coordinate).transpose()?;
    for (split_name, row) in [("ySplit", true), ("xSplit", false)] {
        let Some(Ok(before)) = node.attribute(split_name).map(str::parse::<u32>) else {
            continue;
        };
        let mut split = before;
        // Each change of the split scrolls the pane back to it, even when a
        // later one restores the split.
        let mut scrolled = false;
        for operation in operations
            .iter()
            .filter(|o| o.row_operation() == row && o.whole())
        {
            if matches!(operation.kind, OperationKind::MoveColumns { .. }) || operation.at > split {
                continue;
            }
            let previous = split;
            if operation.insertion() {
                split += operation.count;
            } else {
                let removed = (operation.at + operation.count).min(split + 1) - operation.at;
                split = split.saturating_sub(removed).max(1);
            }
            scrolled |= split != previous;
        }
        if !scrolled {
            continue;
        }
        if split != before {
            attributes.set(original, node, split_name, &split.to_string())?;
        }
        if let Some((column, top_row)) = &mut top_left {
            if row {
                *top_row = split + 1;
            } else {
                *column = split + 1;
            }
        }
    }
    if let Some((column, row)) = top_left
        && node.attribute("topLeftCell").map(coordinate).transpose()? != Some((column, row))
    {
        attributes.set(
            original,
            node,
            "topLeftCell",
            &format!("{}{row}", column_name(column)?),
        )?;
    }
    Ok(())
}

impl Workbook {
    /// The cells of `sheet` its What-If scenarios change or show, its watch
    /// window watches and its protection leaves open to edits, which no
    /// operation records: what names each, and its ranges. Reads the whole
    /// worksheet when it holds any.
    pub(crate) fn other_cell_ranges(&self, sheet: &str) -> Result<Vec<(&'static str, String)>> {
        let fields = self
            .sheets
            .iter()
            .find(|fields| fields["name"] == sheet)
            .context("sheet missing")?;
        let text = std::str::from_utf8(&self.parts[string(&fields["part"])?])?;
        if !["scenarios", "cellWatches", "protectedRanges"]
            .iter()
            .any(|name| text.contains(name))
        {
            return Ok(vec![]);
        }
        let mut ranges = vec![];
        for node in xml(text.as_bytes())?.descendants() {
            let (what, name) = match node.tag_name().name() {
                _ if node.tag_name().namespace() != Some(NS) => continue,
                "inputCells" => ("a What-If scenario", "r"),
                "scenarios" => ("a What-If scenario", "sqref"),
                "cellWatch" => ("the watch window", "r"),
                "protectedRange" => ("a range open to edits on the protected sheet", "sqref"),
                _ => continue,
            };
            if let Some(range) = node.attribute(name) {
                ranges.push((what, range.to_owned()));
            }
        }
        Ok(ranges)
    }

    /// The text Excel keeps with each link of `sheet` that has one, by the
    /// range the link is on. Reads the whole worksheet when it holds any.
    pub(crate) fn link_texts(&self, sheet: &str) -> Result<BTreeMap<String, String>> {
        let fields = self
            .sheets
            .iter()
            .find(|fields| fields["name"] == sheet)
            .context("sheet missing")?;
        let text = std::str::from_utf8(&self.parts[string(&fields["part"])?])?;
        if !text.contains("display=") {
            return Ok(BTreeMap::new());
        }
        Ok(child(xml(text.as_bytes())?.root_element(), "hyperlinks")
            .into_iter()
            .flat_map(|links| links.children())
            .filter_map(|link| {
                let range = link.attribute("ref")?;
                Some((range.to_owned(), link.attribute("display")?.to_owned()))
            })
            .collect())
    }
}

/// Moves the changing cells and the result cells of the What-If scenarios
/// `node` with their rows and columns. A deleted cell leaves its scenario, a
/// scenario without cells left is removed, and the scenario the dialog shows
/// (`current` and `show`, counted from the first) is counted again.
fn scenarios_edit(
    original: &str,
    node: Node<'_, '_>,
    own: &[&StructuralOperation],
    removals: &mut Vec<std::ops::Range<usize>>,
    attributes: &mut AttributeEdits,
) -> Result<()> {
    let mut kept = 0;
    let mut places = vec![];
    for scenario in node
        .children()
        .filter(|child| child.has_tag_name((NS, "scenario")))
    {
        let (mut cells, mut left) = (0, 0);
        for cell in scenario
            .children()
            .filter(|child| child.has_tag_name((NS, "inputCells")))
        {
            cells += 1;
            let address = cell.attribute("r").context("scenario cell without r")?;
            match map_area(Area::parse(address)?, own)? {
                Some(mapped) => {
                    left += 1;
                    attributes.set(original, cell, "r", &mapped.render()?)?;
                }
                None => removals.push(cell.range()),
            }
        }
        if cells > 0 && left == 0 {
            removals.push(scenario.range());
            places.push(None);
            continue;
        }
        if left < cells && scenario.attribute("count").is_some() {
            attributes.set(original, scenario, "count", &left.to_string())?;
        }
        places.push(Some(kept));
        kept += 1;
    }
    if kept == 0 {
        removals.push(node.range());
        return Ok(());
    }
    for name in ["current", "show"] {
        if let Some(shown) = node.attribute(name) {
            let place = places.get(shown.parse::<usize>()?).copied().flatten();
            attributes.set(original, node, name, &place.unwrap_or(0).to_string())?;
        }
    }
    if let Some(results) = node.attribute("sqref") {
        match map_sqref(results, own, false)? {
            Some(mapped) => attributes.set(original, node, "sqref", &mapped)?,
            None => attributes.remove(original, node, "sqref")?,
        }
    }
    Ok(())
}

/// Re-bases an autoFilter column after column operations. `colId` counts from
/// the filter's first column, which may itself move.
pub(super) fn filter_column_edit(
    original: &str,
    node: Node<'_, '_>,
    operations: &[&StructuralOperation],
    removals: &mut Vec<std::ops::Range<usize>>,
    attributes: &mut AttributeEdits,
) -> Result<()> {
    let filter = node
        .parent_element()
        .context("filterColumn without autoFilter")?;
    let area = Area::parse(filter.attribute("ref").context("autoFilter without ref")?)?;
    let Some(mapped) = map_area(area, operations)? else {
        return Ok(());
    };
    let id: u32 = node
        .attribute("colId")
        .context("filterColumn without colId")?
        .parse()?;
    let column = area.first_column() + id;
    match map_span(column, column, operations, false)? {
        None => removals.push(node.range()),
        Some((new_column, _)) => {
            let new_id = new_column - mapped.first_column();
            if new_id != id {
                attributes.set(original, node, "colId", &new_id.to_string())?;
            }
        }
    }
    Ok(())
}
