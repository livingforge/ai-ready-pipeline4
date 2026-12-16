//! Row and column insertion and deletion on an Excel document. The operation in
//! mappings.yml and the content it adds or removes change together, are
//! validated like `check` before anything is written, and replace the
//! document's directory in one rename.
use super::*;
use crate::excel::{Merges, StructuralOperation};

/// Whether an edit inserts or deletes rows or columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Rows,
    Columns,
}

/// Where inserted rows or columns go, relative to a row or column given as a
/// number or letters of the original sheet, a key `<operation ID>-<n>` of one
/// inserted earlier, or `last`.
#[derive(Clone, Debug)]
pub enum Position {
    After(String),
    Before(String),
}

#[derive(Clone, Debug)]
pub enum EditKind {
    Insert {
        position: Position,
        count: Option<u32>,
        /// Rows only: the original row whose formatting the new rows take, or
        /// rows (`9:10`) they take in turn.
        style_from: Option<String>,
        /// Rows only: leave out the merges within the style rows, which each
        /// group of new rows otherwise gets again.
        no_merges: bool,
        /// One object per inserted row (keyed by column) or column (keyed by row).
        values: Option<Value>,
    },
    Delete {
        from: String,
        count: u32,
    },
    Move {
        from: String,
        count: u32,
        position: Position,
    },
}

pub struct SheetEdit {
    pub axis: Axis,
    pub kind: EditKind,
    pub sheet: String,
    pub id: Option<String>,
    pub reason: String,
    /// The content fingerprint the edit was planned against.
    pub base: Option<String>,
    pub dry_run: bool,
    /// The person editing accepted that the workbook's VBA code keeps the
    /// cell addresses it holds.
    pub vba_unchanged: bool,
}

pub(super) fn rejection(code: &str, message: impl Into<String>) -> anyhow::Error {
    Rejection(json!({"code":code,"message":message.into()})).into()
}

/// The refusal of an edit planned on another content than the document's,
/// with the content and original it has now: an agent whose own edit came
/// between read the hashes again with one more command, or sent the old
/// ones a second time.
pub(super) fn base_changed(inspected: &super::Inspection) -> anyhow::Error {
    Rejection(json!({"code":"base_changed",
        "message":"base or source_sha256 is not the document's content or original as they are now, which current gives. Where an edit of your own changed the document since you read it, run the command again with these; otherwise read the content again and plan the edit on it",
        "current":{"base":inspected.fingerprint,"source_sha256":inspected.meta["source"]["sha256"]}}))
    .into()
}

/// A row or column named by the caller, before it is placed on the sheet.
enum Anchor {
    Original(u32),
    Inserted { id: String, offset: u32 },
    Last,
}

/// The sheet an edit applies to, with the operations recorded before it.
struct Sheet<'a> {
    name: &'a str,
    page: String,
    operations: &'a [StructuralOperation],
    /// The original cells by column, then row.
    cells: BTreeMap<u32, BTreeMap<u32, Cell<'a>>>,
    /// The last original row and column the sheet uses past its values.
    extent: (u32, u32),
    /// The merges of the original sheet.
    merges: Vec<Merge>,
}

/// A merge of the original sheet: its first and last rows and columns.
#[derive(Clone, Copy)]
struct Merge {
    rows: (u32, u32),
    columns: (u32, u32),
}

/// The merges of the extraction `sheet`.
fn merges(sheet: &Value) -> Result<Vec<Merge>> {
    sheet["merges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|range| {
            let (first, last) = range.split_once(':').unwrap_or((range, range));
            let (first, last) = (excel::coordinate(first)?, excel::coordinate(last)?);
            Ok(Merge {
                rows: (first.1, last.1),
                columns: (first.0, last.0),
            })
        })
        .collect()
}

/// The last row and column of the extraction `sheet` that its merges,
/// bordered blanks, comments, drawings and set row heights and column widths
/// reach: places beside empty cells Excel takes rows and columns at, as
/// widening a merged remarks column or making room beside a drawing does.
fn used_extent(sheet: &Value) -> Result<(u32, u32)> {
    let (mut rows, mut columns) = (0, 0);
    let mut reach = |address: &str| -> Result<()> {
        let (column, row) = excel::coordinate(address)?;
        rows = rows.max(row);
        columns = columns.max(column);
        Ok(())
    };
    let ranges = sheet["merges"]
        .as_array()
        .into_iter()
        .chain(sheet["bordered_blanks"].as_array())
        .flatten()
        .filter_map(Value::as_str);
    for range in ranges {
        reach(range.rsplit(':').next().unwrap_or(range))?;
    }
    for comment in sheet["comments"].as_array().into_iter().flatten() {
        if let Some(cell) = comment["address"].as_str() {
            reach(cell)?;
        }
    }
    for drawing in sheet["drawings"].as_array().into_iter().flatten() {
        for corner in ["from", "to"] {
            let marker = &drawing["anchor"][corner];
            // A corner at a cell's top or left edge does not reach into it.
            for (name, last) in [("row", &mut rows), ("col", &mut columns)] {
                if let Some(index) = marker[name].as_u64() {
                    let inside =
                        marker[format!("{name}Off")].as_i64().unwrap_or(0) > 0 || corner == "from";
                    *last = (*last).max(u32::try_from(index)? + u32::from(inside));
                }
            }
        }
    }
    for (key, last) in [("rows", &mut rows), ("columns", &mut columns)] {
        for span in sheet["grid"][key].as_array().into_iter().flatten() {
            if let Some(end) = span[1].as_u64() {
                *last = (*last).max(u32::try_from(end)?.min(if key == "rows" {
                    1_048_576
                } else {
                    16_384
                }));
            }
        }
    }
    Ok((rows, columns))
}

impl<'a> Sheet<'a> {
    fn axis_name(rows: bool) -> &'static str {
        if rows { "row" } else { "column" }
    }

    fn label(position: u32, rows: bool) -> Result<String> {
        Ok(if rows {
            position.to_string()
        } else {
            excel::column_name(position)?
        })
    }

    /// Where an original row or column is after the recorded operations, if kept.
    fn placed(&self, position: u32, rows: bool) -> Result<Option<u32>> {
        let address = if rows {
            format!("A{position}")
        } else {
            format!("{}1", excel::column_name(position)?)
        };
        Ok(
            match excel::map_coordinate(self.name, &address, self.operations)? {
                Some(mapped) => {
                    let (column, row) = excel::coordinate(&mapped)?;
                    Some(if rows { row } else { column })
                }
                None => None,
            },
        )
    }

    /// Where the `offset`-th row or column an operation inserted is now.
    fn inserted(&self, id: &str, offset: u32, rows: bool) -> Result<u32> {
        let (column, row) = if rows {
            (Some("A"), None)
        } else {
            (None, Some(1))
        };
        let address =
            excel::resolve_insertion(self.name, id, offset, column, row, self.operations)?;
        let (column, row) = excel::coordinate(&address)?;
        Ok(if rows { row } else { column })
    }

    /// The last original row or column holding a value.
    fn last_original(&self, rows: bool) -> u32 {
        if rows {
            self.cells
                .values()
                .filter_map(|column| column.keys().next_back())
                .max()
                .copied()
                .unwrap_or(0)
        } else {
            self.cells.keys().next_back().copied().unwrap_or(0)
        }
    }

    /// The last row or column holding a value or added by an operation, after
    /// the recorded operations; 0 on an empty sheet.
    fn last(&self, rows: bool) -> Result<u32> {
        let mut last = 0;
        if rows {
            let occupied: BTreeSet<u32> = self
                .cells
                .values()
                .flat_map(|cells| cells.keys().copied())
                .collect();
            for row in occupied {
                if let Some(placed) = self.placed(row, true)? {
                    last = last.max(placed);
                }
            }
        } else {
            for &column in self.cells.keys() {
                if let Some(placed) = self.placed(column, false)? {
                    last = last.max(placed);
                }
            }
        }
        for operation in self.own(rows) {
            if operation.insertion() {
                for offset in 0..operation.count {
                    if let Ok(position) = self.inserted(&operation.id, offset, rows) {
                        last = last.max(position);
                    }
                }
            }
        }
        Ok(last)
    }

    /// The recorded operations on this sheet's rows or columns.
    fn own(&self, rows: bool) -> impl Iterator<Item = &StructuralOperation> {
        self.operations
            .iter()
            .filter(move |o| o.sheet == self.name && o.row_operation() == rows)
    }

    /// The key of the row or column the sheet shows at `position` now:
    /// `r<n>` or the letters of the original's, or `<operation ID>-<n>` of
    /// one an operation inserted.
    fn key_at(&self, position: u32, rows: bool) -> Result<String> {
        let own: Vec<StructuralOperation> = self
            .operations
            .iter()
            .filter(|operation| operation.sheet == self.name)
            .cloned()
            .collect();
        excel::axis_key(position, &own, rows)
    }

    fn parse(&self, spec: &str, rows: bool) -> Result<Anchor> {
        let axis = Self::axis_name(rows);
        if spec == "last" {
            return Ok(Anchor::Last);
        }
        // A row number or column letters name the row or column the sheet
        // shows there now, after the operations recorded: a row or column of
        // the original, or one an operation inserted. r<n> is the key of the
        // original's row n, wherever it is shown.
        let shown = if rows {
            spec.parse::<u32>()
                .ok()
                .filter(|n| (1..=1_048_576).contains(n))
        } else {
            Some(spec.to_ascii_uppercase())
                .filter(|letters| letters.bytes().all(|b| b.is_ascii_uppercase()))
                .and_then(|letters| excel::column_number(&letters).ok())
        };
        let key = match shown {
            Some(position) => Some(self.key_at(position, rows)?),
            None => None,
        };
        let spec = key.as_deref().unwrap_or(spec);
        let original = if rows {
            spec.strip_prefix('r')
                .and_then(|number| number.parse::<u32>().ok())
                .filter(|n| (1..=1_048_576).contains(n))
        } else {
            Some(spec)
                .filter(|letters| letters.bytes().all(|b| b.is_ascii_uppercase()))
                .and_then(|letters| excel::column_number(letters).ok())
        };
        if let Some(position) = original {
            return Ok(Anchor::Original(position));
        }
        if let Some((id, number)) = spec.rsplit_once('-')
            && let Ok(number) = number.parse::<u32>()
            && let Some(operation) = self.own(rows).find(|o| o.id == id && o.insertion())
            && (1..=operation.count).contains(&number)
        {
            return Ok(Anchor::Inserted {
                id: id.to_owned(),
                offset: number - 1,
            });
        }
        let form = if rows {
            "a row number of the sheet as it is shown now (15), the key of a row of the original (r15)"
        } else {
            "column letters of the sheet as it is shown now (C)"
        };
        Err(rejection(
            "invalid_position",
            format!(
                "{spec} is not {form}, the key <operation ID>-<n> of a {axis} inserted on {} by a recorded operation, or last",
                self.name
            ),
        ))
    }

    /// The position of `anchor` after the recorded operations. An original row
    /// or column must lie within the sheet's values or its extent, and still exist.
    fn place(&self, anchor: &Anchor, rows: bool) -> Result<u32> {
        let axis = Self::axis_name(rows);
        match anchor {
            Anchor::Last => self.last(rows),
            Anchor::Inserted { id, offset } => self.inserted(id, *offset, rows),
            Anchor::Original(position) => {
                let last =
                    self.last_original(rows)
                        .max(if rows { self.extent.0 } else { self.extent.1 });
                if *position > last {
                    return Err(rejection(
                        "invalid_position",
                        format!(
                            "{axis} {} of {} is past the last {axis} the sheet uses with a value, merge, border, drawing or set size ({}); use last to add after the last value",
                            Self::label(*position, rows)?,
                            self.name,
                            if last == 0 {
                                "the sheet has none".to_owned()
                            } else {
                                Self::label(last, rows)?
                            }
                        ),
                    ));
                }
                self.placed(*position, rows)?.ok_or_else(|| {
                    rejection(
                        "invalid_position",
                        format!(
                            "{axis} {} of {} is deleted by a recorded operation",
                            Self::label(*position, rows).unwrap_or_default(),
                            self.name
                        ),
                    )
                })
            }
        }
    }

    /// The records `values`, the items of rows inserted, make when laid
    /// out like the record of rows `top:bottom`: a row writing none of the
    /// columns that record merges down continues the record above it, as
    /// its own rows below its first do, and so does one writing there only
    /// what the record's first row writes (one record written again on
    /// each of its rows, `repeated`); any other starts a record. Gives the
    /// size of each record, the letters of the merged columns, the size of
    /// them all when they are of one, and the rows of a record of that
    /// size to lay them out like.
    fn records(
        &self,
        (top, bottom): (u32, u32),
        values: &[Value],
        headings: Option<&BTreeMap<String, (u32, bool)>>,
    ) -> Result<Records> {
        let rows = bottom - top + 1;
        let merged: BTreeSet<u32> = self
            .merges
            .iter()
            .filter(|m| m.rows.0 < m.rows.1 && top <= m.rows.0 && m.rows.1 <= bottom)
            .map(|m| m.columns.0)
            .collect();
        // What each row of the values writes in the columns the
        // record merges down.
        let mut written: Vec<BTreeMap<u32, String>> = vec![];
        for item in values.iter().filter_map(Value::as_object) {
            let mut fields = BTreeMap::new();
            for (name, value) in item {
                if value.is_null() {
                    continue;
                }
                let number = match &headings {
                    Some(headings) => headings.get(name).map(|column| column.0),
                    None => excel::column_number(&name.to_ascii_uppercase()).ok(),
                };
                if let Some(number) = number.filter(|n| merged.contains(n)) {
                    fields.insert(number, value.to_string());
                }
            }
            written.push(fields);
        }
        // The records the values make, by their rows: a row writing
        // a merged column starts one, the first row too, unless what
        // it writes there the record's first row writes too: one
        // record written again on each of its rows, its other fields
        // (the person, say) left to the first.
        let mut sizes: Vec<u32> = vec![];
        let mut repeated = false;
        let mut head: Option<&BTreeMap<u32, String>> = None;
        let again = |fields: &BTreeMap<u32, String>, head: Option<&BTreeMap<u32, String>>| {
            head.is_some_and(|head| {
                fields
                    .iter()
                    .all(|(column, value)| head.get(column) == Some(value))
            })
        };
        for fields in &written {
            match sizes.last_mut() {
                Some(size) if fields.is_empty() => *size += 1,
                Some(size) if again(fields, head) => {
                    *size += 1;
                    repeated = true;
                }
                _ => {
                    sizes.push(1);
                    head = Some(fields);
                }
            }
        }
        let letters = merged
            .iter()
            .filter_map(|&c| excel::column_name(c).ok())
            .collect::<Vec<_>>()
            .join(", ");
        let size = sizes
            .first()
            .copied()
            .filter(|size| sizes.iter().all(|s| s == size));
        let like = match size {
            Some(1) => self.one_row_record(top, bottom).map(|row| (row, row)),
            Some(size) if size == rows => Some((top, bottom)),
            Some(size) => self.record_rows(top, bottom, size),
            None => None,
        };
        Ok(Records {
            sizes,
            repeated,
            letters,
            size,
            like,
        })
    }

    /// The original row whose formatting a row inserted next to `anchor` takes
    /// by default (like Excel, the row above), and whether the new row gets
    /// its merges by default: a row inserted next to one inserted earlier
    /// gets them as that one did.
    /// The nearest row of the table holding the record laid out over rows
    /// `top`..=`bottom` whose merges lie in that row alone and span the same
    /// columns as the record's merges, its fields formatted as the record's
    /// first row: the same fields in one row, as a revision history writes a
    /// version of one change. The format leaves out the table's heading row.
    /// The table ends at an empty row.
    fn one_row_record(&self, top: u32, bottom: u32) -> Option<u32> {
        let spans = |row: u32| -> BTreeSet<(u32, u32)> {
            self.merges
                .iter()
                .filter(|merge| merge.rows == (row, row))
                .map(|merge| merge.columns)
                .collect()
        };
        let mut record: BTreeSet<(u32, u32)> = self
            .merges
            .iter()
            .filter(|merge| {
                merge.rows.0 < merge.rows.1 && top <= merge.rows.0 && merge.rows.1 <= bottom
            })
            .map(|merge| merge.columns)
            .collect();
        for row in top..=bottom {
            record.extend(spans(row));
        }
        let inside_merge = |row: u32| {
            self.merges.iter().any(|merge| {
                merge.rows.0 < merge.rows.1 && merge.rows.0 <= row && row <= merge.rows.1
            })
        };
        let empty = |row: u32| {
            spans(row).is_empty()
                && !self
                    .merges
                    .iter()
                    .any(|merge| merge.rows.0 <= row && row <= merge.rows.1)
                && self.cells.values().all(|column| !column.contains_key(&row))
        };
        let last = self
            .cells
            .values()
            .filter_map(|column| column.keys().next_back())
            .max()
            .copied()
            .unwrap_or(bottom);
        let above = (1..top).rev().take_while(|&row| !empty(row));
        let below = (bottom + 1..=last).take_while(|&row| !empty(row));
        let candidates: Vec<u32> = above.chain(below).collect();
        let cell =
            |column: u32, row: u32| self.cells.get(&column).and_then(|cells| cells.get(&row));
        let formatted_alike = |row: u32| {
            record.iter().all(
                |&(column, _)| match (cell(column, row), cell(column, top)) {
                    (Some(field), Some(model)) => {
                        field.style() == model.style() && field.font() == model.font()
                    }
                    _ => true,
                },
            )
        };
        candidates
            .into_iter()
            .filter(|&row| !inside_merge(row) && spans(row) == record && formatted_alike(row))
            .min_by_key(|&row| if row < top { top - row } else { row - bottom })
    }

    /// The rows of the nearest record of `size` rows laid out as the record
    /// on rows `top`..=`bottom` is: the same columns merged down all its
    /// rows.
    fn record_rows(&self, top: u32, bottom: u32, size: u32) -> Option<(u32, u32)> {
        let down = |from: u32, to: u32| -> BTreeSet<u32> {
            self.merges
                .iter()
                .filter(|m| m.rows == (from, to))
                .map(|m| m.columns.0)
                .collect()
        };
        let record = down(top, bottom);
        self.merges
            .iter()
            .map(|m| m.rows)
            .filter(|&(from, to)| to + 1 - from == size && size > 1)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|&(from, to)| down(from, to) == record)
            .min_by_key(|&(from, _)| from.abs_diff(top))
    }

    fn default_style(&self, anchor: &Anchor, after: bool) -> Result<(Option<u32>, bool)> {
        Ok(match anchor {
            Anchor::Original(row) if after => (Some(*row), true),
            Anchor::Original(row) => {
                let above = row - 1;
                let adjacent = above > 0
                    && match (self.placed(above, true)?, self.placed(*row, true)?) {
                        (Some(above), Some(row)) => above + 1 == row,
                        _ => false,
                    };
                (adjacent.then_some(above), true)
            }
            Anchor::Inserted { id, .. } => self
                .operations
                .iter()
                .find(|o| &o.id == id)
                .map_or((None, true), |o| (o.style_from, o.merges)),
            Anchor::Last => {
                let last = self.last(true)?;
                let operations: Vec<_> = self.own(true).collect();
                let mut style = excel::original_position(last, &operations, true)
                    .filter(|row| *row > 0 && *row <= self.last_original(true));
                let mut merges = true;
                if style.is_none() {
                    for operation in self.own(true).filter(|o| o.insertion()) {
                        if (0..operation.count).any(|offset| {
                            self.inserted(&operation.id, offset, true).ok() == Some(last)
                        }) {
                            style = operation.style_from;
                            merges = operation.merges;
                        }
                    }
                }
                (style, merges)
            }
        })
    }

    /// The columns of `names` by the nearest original row at or above `from`
    /// whose text cells hold every one of them: the heading row of the table
    /// new rows go in, so a new row can be written by its headings. A name
    /// spelled as a column letter (`letters`) the row does not hold names
    /// that column, when the sheet uses it: a column with no heading, such as
    /// the change marks beside a table, is keyed by its letter among the
    /// headings. Each column comes with whether the row holds its name.
    fn heading_columns(
        &self,
        names: &BTreeSet<String>,
        from: u32,
        letters: impl Fn(&str) -> bool,
    ) -> Result<BTreeMap<String, (u32, bool)>> {
        let mut rows: BTreeMap<u32, Vec<(&str, u32)>> = BTreeMap::new();
        for (column, cells) in &self.cells {
            for (row, cell) in cells.range(..=from) {
                if let CellValue::String(text) = cell.value() {
                    let text = text.trim();
                    if !text.is_empty() {
                        rows.entry(*row).or_default().push((text, *column));
                    }
                }
            }
        }
        let headings: BTreeSet<&String> = names.iter().filter(|name| !letters(name)).collect();
        let used = self.cells.keys().next_back().copied().unwrap_or(0);
        for (row, texts) in rows.iter().rev() {
            if !headings
                .iter()
                .all(|name| texts.iter().any(|(text, _)| *text == name.trim()))
            {
                continue;
            }
            let mut columns = BTreeMap::new();
            for name in names {
                let found: Vec<u32> = texts
                    .iter()
                    .filter(|(text, _)| *text == name.trim())
                    .map(|(_, column)| *column)
                    .collect();
                if found.is_empty() {
                    let column = excel::column_number(&name.to_ascii_uppercase())?;
                    if column > used {
                        return Err(rejection(
                            "invalid_values",
                            format!(
                                "row {row} holds no heading {name}, and the sheet uses no column {}; key the new row by the headings of row {row} exactly as the sheet writes them, or by column letters (A, B, ...)",
                                name.to_ascii_uppercase()
                            ),
                        ));
                    }
                    columns.insert(name.clone(), (column, false));
                    continue;
                }
                if found.len() > 1 {
                    return Err(rejection(
                        "invalid_values",
                        format!(
                            "row {row} holds the heading {name} in more than one column; key the new row by column letters (A, B, ...)"
                        ),
                    ));
                }
                columns.insert(name.clone(), (found[0], true));
            }
            return Ok(columns);
        }
        Err(rejection(
            "invalid_values",
            format!(
                "no row at or above row {from} holds every heading of --values ({}); key the new row by those headings exactly as the sheet writes them, or by column letters (A, B, ...)",
                headings
                    .iter()
                    .map(|name| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ))
    }

    /// The headings of the table whose record the original row `from` is, by
    /// column. The table is the rows around `from` up to an empty row; its
    /// heading row is the first of them that holds text in every column of
    /// `written` and no number, and the rows under it holding nothing in
    /// those columns add their texts (the second row of a heading over two
    /// rows). None when no row is such a heading.
    fn headings_over(&self, from: u32, written: &BTreeSet<u32>) -> Option<BTreeMap<u32, String>> {
        let mut rows: BTreeMap<u32, BTreeMap<u32, Cell<'a>>> = BTreeMap::new();
        for (column, cells) in &self.cells {
            for (row, cell) in cells.range(..from) {
                rows.entry(*row).or_default().insert(*column, *cell);
            }
        }
        let text = |cell: &Cell<'a>| match cell.value() {
            CellValue::String(text) if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        };
        let mut first = from;
        while first > 1 && rows.contains_key(&(first - 1)) {
            first -= 1;
        }
        let (top, _) = rows.range(first..from).find(|(_, cells)| {
            written
                .iter()
                .all(|column| cells.get(column).and_then(text).is_some())
                && !cells
                    .values()
                    .any(|cell| matches!(cell.value(), CellValue::Number(_)))
        })?;
        let mut headings: BTreeMap<u32, String> = BTreeMap::new();
        for (row, cells) in rows.range(top..&from) {
            if row != top && written.iter().any(|column| cells.contains_key(column)) {
                break;
            }
            for (column, cell) in cells {
                if let Some(text) = text(cell) {
                    headings
                        .entry(*column)
                        .and_modify(|heading| {
                            heading.push_str(" / ");
                            heading.push_str(text);
                        })
                        .or_insert_with(|| text.to_owned());
                }
            }
        }
        Some(headings)
    }

    /// The nearest original cell in `column` at or above `row`, with its row.
    fn reference(&self, column: u32, row: u32) -> Option<(Cell<'a>, u32)> {
        self.cells
            .get(&column)?
            .range(..=row)
            .next_back()
            .map(|(row, cell)| (*cell, *row))
    }
}

/// Excel's serial day number for a date written `YYYY/M/D` or `YYYY-M-D`.
pub(super) fn date_serial(text: &str, date1904: bool) -> Option<i64> {
    let parts: Vec<&str> = text.trim().split(['/', '-']).collect();
    let [year, month, day] = parts.as_slice() else {
        return None;
    };
    let (year, month, day): (i64, i64, i64) =
        (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    if !(1..=12).contains(&month) || !(1900..=9999).contains(&year) {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=days_in_month[(month - 1) as usize]).contains(&day) {
        return None;
    }
    // Days from 1970-01-01 (Howard Hinnant's days_from_civil).
    let days = |y: i64, m: i64, d: i64| {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    };
    let serial = if date1904 {
        days(year, month, day) - days(1904, 1, 1)
    } else {
        // Serial 1 is 1900-01-01 and Excel counts a 29 February 1900 that never
        // was, so from March 1900 the serial is the day count from 1899-12-30.
        if (year, month) < (1900, 3) {
            return None;
        }
        days(year, month, day) - days(1899, 12, 30)
    };
    (serial >= 0).then_some(serial)
}

/// Whether an Excel number format shows a date: a day or year code outside
/// quoted text, escapes and bracketed sections.
pub(super) fn date_format(format: &str) -> bool {
    let mut plain = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for c in chars.by_ref() {
                    if c == '"' {
                        break;
                    }
                }
            }
            '[' => {
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                }
            }
            '\\' => {
                chars.next();
            }
            c => plain.push(c.to_ascii_lowercase()),
        }
    }
    plain.contains('y') || plain.contains('d')
}

/// The value converted to the type of the reference cell of its column, so a
/// number typed into a text column stays text and a date lands as a date.
fn converted(
    value: &Value,
    reference: Option<(Cell<'_>, u32)>,
    date1904: bool,
    place: &str,
    warnings: &mut Vec<String>,
) -> Result<Value> {
    ensure!(
        !value.is_object() && !value.is_array(),
        rejection(
            "invalid_values",
            format!("{place}: a value must be text, a number, true/false or null")
        )
    );
    let Some((cell, row)) = reference else {
        return Ok(value.clone());
    };
    let mismatch = |expected: &str| {
        rejection(
            "value_type_mismatch",
            format!(
                "{place}: {value} does not fit the {expected} values of row {row} in the same column"
            ),
        )
    };
    Ok(match (cell.kind().as_str(), value) {
        ("string", Value::String(_)) | ("number", Value::Number(_)) => value.clone(),
        ("boolean", Value::Bool(_)) => value.clone(),
        ("string", Value::Number(number)) => json!(number.to_string()),
        ("string", Value::Bool(_)) => return Err(mismatch("text")),
        ("number", Value::String(text)) => {
            let date = date_format(cell.number_format());
            if date && let Some(serial) = date_serial(text, date1904) {
                json!(serial)
            } else if let Ok(integer) = text.trim().parse::<i64>() {
                json!(integer)
            } else if let Some(number) = text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .and_then(serde_json::Number::from_f64)
            {
                Value::Number(number)
            } else if date {
                return Err(mismatch("date (write YYYY/MM/DD)"));
            } else {
                return Err(mismatch("number"));
            }
        }
        ("number", Value::Bool(_)) => return Err(mismatch("number")),
        ("boolean", Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" => json!(true),
            "false" => json!(false),
            _ => return Err(mismatch("true/false")),
        },
        ("boolean", Value::Number(_)) => return Err(mismatch("true/false")),
        ("formula", _) => {
            warnings.push(format!(
                "{place}: row {row} of this column holds a formula; the new cell gets the value, not a formula"
            ));
            value.clone()
        }
        _ => value.clone(),
    })
}

/// A content value to add: the row key, the column key and the value.
type Addition<T = Value> = (String, String, T);

struct Plan {
    operation: Value,
    additions: Vec<Addition>,
    /// The formulas given to cells of the rows or columns inserted, by row
    /// and column key, as `{formula: =...}` values give them.
    formulas: Vec<Addition<String>>,
    conversions: Vec<Value>,
    warnings: Vec<String>,
    /// The columns each new row given values leaves empty under the headings
    /// of its table, by row key: column letter to heading.
    left_empty: serde_json::Map<String, Value>,
    /// Why the new rows take other style rows than the row next to them,
    /// when no --style-from was given.
    style_chosen: Option<String>,
    /// First and last position of the edited rows or columns on the final sheet.
    span: (u32, u32),
}

impl Store {
    /// Inserts or deletes rows or columns of an adopted document, or of the
    /// proposal of `id`, recording the operation and its content together.
    pub fn edit_sheet(&self, id: &str, proposal: bool, edit: &SheetEdit) -> Result<Value> {
        // Rows are moved as the operations that make Excel's move.
        if let (
            Axis::Rows,
            EditKind::Move {
                from,
                count,
                position,
            },
        ) = (edit.axis, &edit.kind)
        {
            let from = from
                .parse::<u32>()
                .ok()
                .filter(|row| (1..=1_048_576).contains(row))
                .ok_or_else(|| {
                    rejection(
                        "invalid_position",
                        format!(
                            "--from {from} is no row number of the sheet as it is shown now (15)"
                        ),
                    )
                })?;
            return self.move_rows(
                id,
                proposal,
                &super::MoveRequest {
                    sheet: edit.sheet.clone(),
                    from,
                    count: *count,
                    position: position.clone(),
                    id: edit.id.clone(),
                    reason: edit.reason.clone(),
                    base: edit.base.clone(),
                    dry_run: edit.dry_run,
                    vba_unchanged: edit.vba_unchanged,
                },
            );
        }
        let dir = if proposal {
            self.proposal(id)?
        } else {
            self.document(id)?
        };
        // The layout the inspection loads is kept: the edit reads it and
        // changes a copy of it. So is the page of the sheet, which it edits.
        let keep = inspection::Keep {
            layout: true,
            pages: &[edit.sheet.as_str()],
        };
        let (mut inspected, mut kept) = self
            .inspect_layout(&dir, false, &Planned::new(), &keep)
            .map_err(|error| {
                rejection(
                    "invalid_document",
                    format!("the document fails check before the edit; fix that first: {error:#}"),
                )
            })?;
        let current_layout = kept.layout.take().context("inspection keeps the layout")?;
        if let Some(base) = &edit.base
            && *base != inspected.fingerprint
        {
            return Err(base_changed(&inspected));
        }
        let extraction = &inspected.extraction;
        let parser = extraction["parser"].as_str().unwrap_or("");
        // Word, PowerPoint and HTML lay paragraphs and table rows out as rows.
        let laid_out = parser.contains(";word-blocks/")
            || parser.contains(";slide-blocks/")
            || parser.contains(";html-blocks/");
        if !parser.contains(";cells/") && !laid_out {
            return Err(rejection(
                "unsupported_format",
                "row edits apply to Excel, Word, PowerPoint and HTML documents, column edits to Excel only",
            ));
        }
        if laid_out && edit.axis == Axis::Columns {
            return Err(rejection(
                "unsupported_format",
                "Word, PowerPoint and HTML lay out table columns themselves; insert or delete them in the original and re-import",
            ));
        }
        // Slides a slide operation inserts take row edits like the others.
        let operated = operated_extraction(extraction, &inspected.mappings["operations"])?;
        let sheets = &operated.sheets;
        let Some(index) = sheets.iter().position(|s| s["name"] == edit.sheet) else {
            let names: Vec<_> = sheets.iter().map(|s| s["name"].clone()).collect();
            return Err(Rejection(json!({"code":"sheet_not_found","message":format!("{} has no sheet {}", id, edit.sheet),"sheets":names})).into());
        };
        if !inspected.source_current {
            return Err(rejection(
                "source_changed",
                "the original changed or is missing; re-import it before editing rows or columns",
            ));
        }
        let mappings_path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&mappings_path)?;
        let recorded = array(&mappings["operations"])?.clone();
        let repeated = match &edit.id {
            Some(op) => {
                identifier(op).map_err(|_| {
                    rejection(
                        "invalid_operation_id",
                        format!("--id {op} must match ^[a-zA-Z0-9][a-zA-Z0-9_-]*$"),
                    )
                })?;
                recorded.iter().position(|o| o["id"] == op.as_str())
            }
            None => None,
        };
        let prior_values = &recorded[..repeated.unwrap_or(recorded.len())];
        let prior = excel::parse_operations(prior_values, sheets)?;
        let mut reserved = recorded.clone();
        {
            let layout = &current_layout;
            let history = array(&layout["history"])?;
            if let Some(id) = &edit.id {
                ensure!(
                    repeated.is_some() || !history.iter().any(|o| o["id"] == *id),
                    "operation ID was already applied; choose a fresh --id"
                );
            }
            reserved.extend(history.iter().cloned());
        }
        let op_id = match &edit.id {
            Some(op) => op.clone(),
            None => generated_id(&reserved, edit),
        };
        let mut cells: BTreeMap<u32, BTreeMap<u32, Cell<'_>>> = BTreeMap::new();
        for cell in &sheets[index].cells {
            let (column, row) = excel::coordinate(cell.address())?;
            cells.entry(column).or_default().insert(row, cell);
        }
        let sheet = Sheet {
            name: &edit.sheet,
            page: sheets[index]["page"]
                .as_str()
                .map_or_else(|| format!("sheet-{}", index + 1), str::to_owned),
            operations: &prior,
            cells,
            merges: merges(&sheets[index].fields)?,
            extent: if laid_out {
                (0, 0)
            } else {
                used_extent(&sheets[index].fields)?
            },
        };
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        // The original is opened only once the content the inspection read is
        // let go (below); whether it has VBA is read from its parts' names.
        if edit.vba_unchanged && !Source::has_vba_project(&source)? {
            return Err(rejection(
                "invalid_arguments",
                "--vba-unchanged accepts that a workbook's VBA code keeps its cell addresses; this document has no VBA project",
            ));
        }
        // As the extraction records it of the original, which is current.
        let date1904 = extraction["date1904"] == true;
        let plan = plan(&sheet, edit, &op_id, date1904, laid_out)?;
        if laid_out && plan.operation.get("style_rows").is_some() {
            return Err(rejection(
                "unsupported_format",
                "style rows taken in turn apply to Excel worksheets; a Word or PowerPoint row takes the format of one row",
            ));
        }

        // Inspection already resolved page IDs to files. Only read pages this
        // operation may change or needs for its preview.
        let mut pages = BTreeMap::new();
        let page_name = inspected
            .page_files
            .get(&sheet.page)
            .cloned()
            .context("the sheet has no content page")?;
        let page = match kept.pages.remove(&sheet.page) {
            Some(page) => page,
            None => self.read_content_grid_with(&dir, &page_name, extraction, &current_layout)?,
        };
        pages.insert(page_name.clone(), page);
        let mut new_values = prior_values.to_vec();
        new_values.push(plan.operation.clone());
        let operations = excel::parse_operations(&new_values, sheets)?;
        if let Some(index) = repeated {
            let present = plan.additions.iter().all(|(row, column, value)| {
                pages[&page_name]
                    .get("table-1", row, column)
                    .map_or(&Value::Null, |v| &v.value)
                    == value
            });
            if recorded[index] == plan.operation
                && present
                && deleted_content(&inspected, &sheet, &operations)?.is_empty()
            {
                return Ok(
                    json!({"state":"unchanged","operation":plan.operation,"span":span(&plan, edit.axis)?,"content":inspected.fingerprint}),
                );
            }
            return Err(Rejection(json!({"code":"operation_id_conflict","message":format!("operation {op_id} is already recorded with other settings or values; choose another --id, or omit --id to have one generated"),"recorded":recorded[index]})).into());
        }

        let deleted = deleted_content(&inspected, &sheet, &operations)?;
        // The values, fonts and mapping entries the inspection read, each held
        // for every cell of a large sheet, are not read past here: the files
        // written are inspected below on top of what is kept.
        inspected.content = ContentFields::default();
        inspected.entries = Entries::default();
        inspected.operated = None;
        // A Word document is read only for the parts of its pages: opening it
        // would lay out all of its text, on top of the extraction held here.
        let book = if crate::document_source::is_word_document(&source) {
            None
        } else {
            Some(Source::open(&source)?)
        };
        let vba = book.as_ref().and_then(Source::vba_report);
        if edit.axis == Axis::Rows {
            let cells: BTreeSet<String> = deleted
                .iter()
                .filter(|(page, block, _, _)| *page == sheet.page && block == "table-1")
                .map(|(_, _, row, column)| elements::cell_id(row, column))
                .collect();
            let metadata = &current_layout.sheet(&sheet.page)?.metadata;
            if let Some(key) = elements::orphaned_category(metadata, &cells)? {
                return Err(rejection(
                    "category_row_deleted",
                    format!(
                        "the deletion removes the row holding category {key} while records under it remain, and Excel would drop the category's value with that row; write the category on another of its rows in Excel and re-import, or delete all of its rows"
                    ),
                ));
            }
        }
        let mut changed = BTreeSet::new();
        // The deleted values of each page, taken out of it together.
        let mut gone: BTreeMap<String, foldhash::HashSet<(&str, &str, &str)>> = BTreeMap::new();
        for (page, block, row, column) in &deleted {
            let name = inspected
                .page_files
                .get(page)
                .cloned()
                .context("content page missing")?;
            if !pages.contains_key(&name) {
                pages.insert(
                    name.clone(),
                    self.read_content_grid_with(&dir, &name, extraction, &current_layout)?,
                );
            }
            ensure!(
                pages[&name].titles.contains_key(block),
                "content rows missing"
            );
            gone.entry(name)
                .or_default()
                .insert((block.as_str(), row.as_str(), column.as_str()));
        }
        for (name, places) in gone {
            pages.get_mut(&name).unwrap().remove_all(&places);
            changed.insert(name);
        }
        if !plan.additions.is_empty() {
            let page = pages.get_mut(&page_name).unwrap();
            if !page.titles.contains_key("table-1") {
                return Err(rejection(
                    "invalid_values",
                    format!(
                        "{} has no table content to add values to; insert without values",
                        edit.sheet
                    ),
                ));
            }
            page.set_all("table-1", plan.additions.iter().cloned());
            changed.insert(page_name.clone());
        }
        // Values a merge grown by the insertion would hide.
        let merges = excel::merges_after(&sheets[index].fields, &operations)?;
        let merges = Merges::new(&merges)?;
        for (row, column, _) in &plan.additions {
            let (axis_key, offset_key, row_axis) = match edit.axis {
                Axis::Rows => (row, column, true),
                Axis::Columns => (column, row, false),
            };
            let offset = axis_key
                .rsplit_once('-')
                .and_then(|(_, n)| n.parse::<u32>().ok())
                .context("inserted key")?
                - 1;
            let address = if row_axis {
                excel::resolve_insertion(
                    &edit.sheet,
                    &op_id,
                    offset,
                    Some(offset_key),
                    None,
                    &operations,
                )?
            } else {
                let original_row = offset_key.trim_start_matches('r').parse::<u32>()?;
                excel::resolve_insertion(
                    &edit.sheet,
                    &op_id,
                    offset,
                    None,
                    Some(original_row),
                    &operations,
                )?
            };
            if let Err(error) = merges.ensure_not_hidden(&edit.sheet, &address) {
                return Err(rejection(
                    "merged_non_anchor",
                    format!("{row}/{column}: {error:#}"),
                ));
            }
        }
        match &book {
            Some(book) => book.ensure_row_edits_supported(&operations, &new_values),
            None => Source::ensure_word_row_edits_supported(&source, &operations),
        }
        .map_err(|error| {
            if error.downcast_ref::<excel::VbaNotUpdated>().is_some() {
                Rejection(
                    json!({"code":"vba_not_updated","message":format!("{error:#}"),"vba":vba}),
                )
                .into()
            } else {
                rejection("structural_edit_unsupported", format!("{error:#}"))
            }
        })?;
        // The original is not read past here either.
        drop(book);
        let neighbors = match edit.axis {
            Axis::Rows => Some(neighbors(
                &pages[&page_name],
                &sheet,
                &operations,
                &op_id,
                plan.span,
                matches!(edit.kind, EditKind::Insert { .. }),
            )?),
            Axis::Columns => None,
        };
        let page_id = sheet.page.clone();
        drop(sheet);
        mappings["operations"] = Value::Array(new_values);

        let mut planned = BTreeMap::new();
        let mut layout = current_layout;
        {
            let layout = &mut layout;
            identity::arrange(
                layout,
                operated_extraction(extraction, &mappings["operations"])?.as_ref(),
                &operations,
            )?;
        }
        // The formulas given to the new cells are formulas of the page.
        if !plan.formulas.is_empty() {
            let rows = identity::key_identities(layout.sheet(&page_id)?, "rows");
            let columns = identity::key_identities(layout.sheet(&page_id)?, "columns");
            let page = pages.get_mut(&page_name).context("content page missing")?;
            for (row, column, _) in &plan.formulas {
                let (Some(row_id), Some(column_id)) = (rows.get(row), columns.get(column)) else {
                    bail!("{row}/{column} has no row or column identity for its formula");
                };
                identity::add_formula(&mut layout, &page_id, row_id, column_id)?;
                // A formula given with the rows or columns inserted names
                // the cells where they are once those are in.
                identity::frame_formula(
                    &mut layout,
                    &page_id,
                    &identity::formula_name(&page_id, row, column),
                    Some(&op_id),
                )?;
            }
            page.set_all(
                "formulas",
                plan.formulas.iter().map(|(row, column, formula)| {
                    (
                        identity::formula_name(&page_id, row, column),
                        "formula".to_owned(),
                        json!(formula),
                    )
                }),
            );
            if !page.titles.contains_key("formulas") {
                page.titles.insert("formulas".into(), json!("数式原文"));
            }
        }
        planned.insert(
            "mappings.yml".to_owned(),
            Some(stored_mappings(&mappings_path, &mappings)?),
        );
        changed.insert(page_name.clone());
        for name in &changed {
            let page = pages.remove(name).context("content page missing")?;
            let body = elements::encode_runtime(page, &mut layout, None)?;
            planned.insert(name.clone(), Some(elements::content_bytes(&body, &layout)?));
        }
        planned.insert(
            "layout.yml".into(),
            Some(identity::stored(layout, extraction)?),
        );
        let result = self
            .inspect_with(&dir, false, &planned)
            .map_err(|error| rejection("validation_failed", format!("{error:#}")))?;

        let mut report = json!({
            "operation":plan.operation,
            "span":span(&plan, edit.axis)?,
            "page":page_name,
            "keys":plan.additions.iter().map(|(row, column, _)| match edit.axis {
                Axis::Rows => row.clone(),
                Axis::Columns => column.clone(),
            }).collect::<BTreeSet<_>>(),
            "values":plan.additions.len() + plan.formulas.len(),
        });
        // The values written, by the row or column they went into: agents
        // read the sheet again to see them.
        let mut written: BTreeMap<String, serde_json::Map<String, Value>> = BTreeMap::new();
        let added = plan
            .additions
            .iter()
            .map(|(row, column, value)| (row, column, value.clone()));
        let formulas = plan
            .formulas
            .iter()
            .map(|(row, column, formula)| (row, column, json!({"formula": formula})));
        for (row, column, value) in added.chain(formulas) {
            let (line, cell) = match edit.axis {
                Axis::Rows => (row, column),
                Axis::Columns => (column, row),
            };
            written
                .entry(line.clone())
                .or_default()
                .insert(cell.clone(), value);
        }
        if !written.is_empty() {
            report["written"] = json!(written);
        }
        if !plan.conversions.is_empty() {
            report["converted"] = json!(plan.conversions);
        }
        if !plan.warnings.is_empty() {
            // The command taking this operation back, written out to be run.
            let remove = format!("(documents operations remove {} {op_id})", command_word(id));
            let warnings: Vec<String> = plan
                .warnings
                .iter()
                .map(|w| w.replace("(documents operations remove)", &remove))
                .collect();
            report["warnings"] = json!(warnings);
        }
        if let Some(chosen) = &plan.style_chosen {
            report["style_chosen"] = json!(chosen);
        }
        if !plan.left_empty.is_empty() {
            report["left_empty"] = Value::Object(plan.left_empty.clone());
        }
        if edit.vba_unchanged {
            report["vba"] = json!(vba);
        }
        if let Some(neighbors) = neighbors {
            report["neighbors"] = neighbors;
        }
        if parser.contains(";cells/")
            && let Some(changes) = super::visual_elements::drawing_changes(
                sheets,
                &edit.sheet,
                prior_values,
                array(&mappings["operations"])?,
            )?
        {
            if let Some(warning) =
                super::visual_elements::deleted_drawings_warning(&changes, id, &edit.sheet, &op_id)
            {
                push_warning(&mut report, warning);
            }
            report["drawings"] = changes;
        }
        if edit.dry_run {
            report["state"] = json!("planned");
            report["content"] = json!(result.fingerprint);
            return Ok(report);
        }
        self.commit(&dir, &planned, &inspected.fingerprint)?;
        report["state"] = json!("written");
        report["content"] = json!(result.fingerprint);
        // The written content was inspected above; its status is made from
        // that inspection rather than by inspecting the document again.
        let row = self.state_of(id, &dir, Ok(result));
        self.remember_state(id, &dir, &row);
        Ok(report)
    }

    /// Replaces the document's directory with a copy holding the planned files.
    pub(super) fn commit(&self, dir: &Path, planned: &Planned, base: &str) -> Result<()> {
        let stage = Stage::new_in(&under(&self.arp, "work")?, &self.arp)?;
        let ready = stage.path().join("ready");
        fs::create_dir(&ready)?;
        for (name, path) in self.planned_files(dir, planned)? {
            let target = under(&ready, &name)?;
            match planned.get(&name) {
                Some(Some(bytes)) => replace(&target, bytes)?,
                _ => {
                    fs::create_dir_all(target.parent().context("missing parent")?)?;
                    fs::copy(&path, &target)?;
                }
            }
        }
        ensure!(
            self.fingerprint(dir)?.as_deref() == Some(base),
            "document changed during the edit"
        );
        let backup = stage.path().join("previous");
        move_path(dir, &backup, "set the document aside")?;
        if let Err(error) = move_path(&ready, dir, "put the edited document in place") {
            if let Err(restore) = move_path(&backup, dir, "put the document back") {
                let recovery = stage.keep();
                bail!(
                    "edit failed: {error:#}; rollback failed: {restore:#}; recovery data: {}",
                    recovery.display()
                );
            }
            return Err(error);
        }
        Ok(())
    }
}

/// `add-rows-1`, `del-cols-2`, ...: the first number no recorded operation uses.
fn generated_id(recorded: &[Value], edit: &SheetEdit) -> String {
    let prefix = match (&edit.kind, edit.axis) {
        (EditKind::Insert { .. }, Axis::Rows) => "add-rows",
        (EditKind::Delete { .. }, Axis::Rows) => "del-rows",
        (EditKind::Insert { .. }, Axis::Columns) => "add-cols",
        (EditKind::Delete { .. }, Axis::Columns) => "del-cols",
        (EditKind::Move { .. }, _) => "move-cols",
    };
    next_operation_id(recorded, prefix)
}

fn span(plan: &Plan, axis: Axis) -> Result<Value> {
    let rows = axis == Axis::Rows;
    Ok(json!({
        "first":Sheet::label(plan.span.0, rows)?,
        "last":Sheet::label(plan.span.1, rows)?,
    }))
}

fn plan(
    sheet: &Sheet<'_>,
    edit: &SheetEdit,
    id: &str,
    date1904: bool,
    laid_out: bool,
) -> Result<Plan> {
    let rows = edit.axis == Axis::Rows;
    let axis = Sheet::axis_name(rows);
    let kind = match (&edit.kind, rows) {
        (EditKind::Insert { .. }, true) => "insert_rows",
        (EditKind::Delete { .. }, true) => "delete_rows",
        (EditKind::Insert { .. }, false) => "insert_columns",
        (EditKind::Delete { .. }, false) => "delete_columns",
        (EditKind::Move { .. }, false) => "move_columns",
        (EditKind::Move { .. }, true) => bail!("row moves are unsupported"),
    };
    let mut operation = json!({"id":id,"kind":kind,"sheet":sheet.name,"reason":edit.reason});
    if edit.vba_unchanged {
        operation["vba_unchanged"] = json!(true);
    }
    let mut additions = vec![];
    let mut formulas = vec![];
    let mut conversions = vec![];
    let mut warnings = vec![];
    let mut left_empty = serde_json::Map::new();
    let mut style_chosen = None;
    ensure!(
        !edit.reason.trim().is_empty(),
        rejection("invalid_reason", "--reason must not be empty")
    );
    let span = match &edit.kind {
        EditKind::Move {
            from,
            count,
            position,
        } => {
            ensure!(!rows && *count > 0, "column move count must be positive");
            let at = sheet.place(&sheet.parse(from, false)?, false)?;
            let (anchor, after) = match position {
                Position::After(s) => (s, true),
                Position::Before(s) => (s, false),
            };
            let destination = sheet.place(&sheet.parse(anchor, false)?, false)? + u32::from(after);
            let last = sheet.last(false)?;
            let source_end = at
                .checked_add(*count)
                .filter(|end| *end <= last + 1)
                .context("column move must stay within the occupied column span")?;
            ensure!(
                destination < at || destination > source_end,
                "move destination overlaps source"
            );
            let to = if destination > at {
                destination - count
            } else {
                destination
            };
            ensure!(
                at.checked_add(count - 1).is_some_and(|end| end <= last)
                    && to.checked_add(count - 1).is_some_and(|end| end <= last),
                "column move must stay within the occupied column span"
            );
            operation["at"] = json!(at);
            operation["count"] = json!(count);
            operation["to"] = json!(to);
            (to, to + count - 1)
        }
        EditKind::Insert {
            position,
            count,
            style_from,
            no_merges,
            values,
        } => {
            let (spec, after) = match position {
                Position::After(spec) => (spec, true),
                Position::Before(spec) => (spec, false),
            };
            let anchor = sheet.parse(spec, rows)?;
            let placed = sheet.place(&anchor, rows)?;
            let at = if after { placed + 1 } else { placed.max(1) };
            let values = match values {
                None => vec![],
                Some(Value::Array(items)) => items.clone(),
                Some(item @ Value::Object(_)) => vec![item.clone()],
                Some(_) => {
                    return Err(rejection(
                        "invalid_values",
                        format!("--values must hold a list with one object per inserted {axis}"),
                    ));
                }
            };
            // The style rows a group of new rows takes in turn.
            let (style_spec, style_rows) = match style_from.as_deref().map(|s| s.split_once(':')) {
                Some(Some((first, last))) if rows => {
                    let row = |spec: &str| match sheet.parse(spec, true) {
                        Ok(Anchor::Original(row)) => Ok(row),
                        _ => Err(rejection(
                            "invalid_position",
                            format!(
                                "--style-from {spec}: name rows of the original by their numbers as the sheet shows them now (9:10)"
                            ),
                        )),
                    };
                    let (first, last) = (row(first)?, row(last)?);
                    ensure!(
                        last >= first,
                        rejection(
                            "invalid_position",
                            "--style-from names its first row first (9:10)"
                        )
                    );
                    (Some(first.to_string()), last - first + 1)
                }
                _ => (style_from.clone(), 1),
            };
            let count = match (count, values.len()) {
                (Some(count), 0) => *count,
                (None, 0) => style_rows,
                (None, n) => u32::try_from(n)?,
                (Some(count), n) if *count as usize == n => *count,
                (Some(count), n) => {
                    return Err(rejection(
                        "count_mismatch",
                        format!("--count {count} does not match the {n} {axis}(s) in --values"),
                    ));
                }
            };
            ensure!(
                count >= 1,
                rejection("invalid_count", "--count must be at least 1")
            );
            operation["at"] = json!(at);
            operation["count"] = json!(count);
            let mut style_rows = style_rows;
            let (mut style, merges) = if rows {
                match &style_spec {
                    Some(spec) => match sheet.parse(spec, true)? {
                        Anchor::Original(row) => (Some(row), true),
                        _ => {
                            return Err(rejection(
                                "invalid_position",
                                "--style-from names a row of the original sheet (15 or r15)",
                            ));
                        }
                    },
                    None => sheet.default_style(&anchor, after)?,
                }
            } else {
                ensure!(
                    style_from.is_none() && !no_merges,
                    rejection(
                        "invalid_arguments",
                        "--style-from and --no-merges apply to rows; inserted columns take the format of the column to their left, as in Excel"
                    )
                );
                (None, false)
            };
            if let Some(row) = style {
                operation["style_from"] = json!(row);
            }
            if style_rows > 1 {
                operation["style_rows"] = json!(style_rows);
            }
            // Merges are made again in worksheets only, when the style rows
            // hold one: a Word or PowerPoint row takes the format of one row.
            let holds_merge = style.is_some_and(|first| {
                let last = first + style_rows - 1;
                sheet
                    .merges
                    .iter()
                    .any(|merge| first <= merge.rows.0 && merge.rows.1 <= last)
            });
            if merges && !no_merges && !laid_out && holds_merge {
                operation["merges"] = json!(true);
            }
            // Style rows that cut the merges down a record laid out over
            // several rows give the new rows none of them, nor the formats of
            // the record's other rows: the rows of the whole record are the
            // style rows a new record takes. Such a record merges several of
            // its fields down the same rows; one merge alone down several
            // rows is a category over the records beside it.
            let mut cut = None;
            if let Some(first) = style.filter(|_| !laid_out) {
                let last = first + style_rows - 1;
                let mut spans: BTreeMap<(u32, u32), usize> = BTreeMap::new();
                for merge in &sheet.merges {
                    let (from, to) = merge.rows;
                    if from < to && from <= last && first <= to && !(first <= from && to <= last) {
                        *spans.entry((from, to)).or_default() += 1;
                    }
                }
                let (mut top, mut bottom) = (first, last);
                for (&(from, to), _) in spans.iter().filter(|(_, count)| **count >= 2) {
                    top = top.min(from);
                    bottom = bottom.max(to);
                }
                if (top, bottom) != (first, last) {
                    cut = Some((first, last, top, bottom));
                }
            }
            // A new row is keyed by column letters, or else by the headings
            // of the table it goes in: the nearest row above holding them all,
            // with the letters of columns that have no heading among them.
            let letters = |name: &str| {
                let column = name.to_ascii_uppercase();
                column.bytes().all(|b| b.is_ascii_uppercase())
                    && excel::column_number(&column).is_ok()
            };
            let mut keys = BTreeSet::new();
            for item in &values {
                if let Some(item) = item.as_object() {
                    keys.extend(item.keys().cloned());
                }
            }
            let headings = if rows && !keys.iter().all(|name| letters(name)) {
                let from = style.unwrap_or_else(|| match &anchor {
                    Anchor::Original(row) => *row,
                    _ => sheet.last_original(true),
                });
                Some(sheet.heading_columns(&keys, from, letters)?)
            } else {
                None
            };
            // Without --style-from, the row next to the new rows, which
            // Excel would take, can cut a record laid out over several rows.
            // When the values make records of one size that the sheet lays out
            // in other rows (a version of one change in a revision history
            // whose last version has two), the new rows take those rows. Values
            // writing a record again on each of its rows are left to the
            // warning below, which asks for them to be written once.
            if style_from.is_none()
                && !values.is_empty()
                && let Some((first, _, top, bottom)) = cut
            {
                let records = sheet.records((top, bottom), &values, headings.as_ref())?;
                if let (false, Some(size), Some((from, to))) =
                    (records.repeated, records.size, records.like)
                {
                    let like = if from == to {
                        format!("{from}")
                    } else {
                        format!("{from}:{to}")
                    };
                    style = Some(from);
                    style_rows = to - from + 1;
                    cut = None;
                    operation["style_from"] = json!(from);
                    match operation.as_object_mut() {
                        Some(fields) if style_rows == 1 => {
                            fields.remove("style_rows");
                        }
                        _ => operation["style_rows"] = json!(style_rows),
                    }
                    let holds = sheet
                        .merges
                        .iter()
                        .any(|merge| from <= merge.rows.0 && merge.rows.1 <= to);
                    match operation.as_object_mut() {
                        Some(fields) if *no_merges || !holds => {
                            fields.remove("merges");
                        }
                        _ => operation["merges"] = json!(true),
                    }
                    style_chosen = Some(format!(
                        "row {first} next to the new rows cuts the record laid out over rows {top}:{bottom}; the values make {} record(s) of {size} row(s), so the new rows take the formats and merges of rows {like}, a record of {size} row(s). Give --style-from to take other rows",
                        records.sizes.len()
                    ));
                }
            }
            // A new row's values take the types of their columns, as the style
            // row it takes holds them. A new column is new data, so its values
            // stay as given.
            let reference_row = |index: usize| {
                style
                    .filter(|_| rows)
                    .map(|row| row + u32::try_from(index).unwrap_or(0) % style_rows)
            };
            if count % style_rows != 0 {
                let mut message = format!(
                    "the new rows take the {style_rows} style rows in turn, so insert a multiple of {style_rows} rows"
                );
                // Values that make records of another size are laid out like
                // a record of that size, not padded with empty rows.
                if let Some(first) = style.filter(|_| rows && !laid_out && !values.is_empty()) {
                    let last = first + style_rows - 1;
                    let records = sheet.records((first, last), &values, headings.as_ref())?;
                    if !records.letters.is_empty() {
                        match (records.size, records.like) {
                            (Some(size), Some((from, to))) => {
                                let style = if from == to { format!("{from}") } else { format!("{from}:{to}") };
                                message.push_str(&format!(
                                    ": the values make {} record(s) of {size} row(s) (a row writing none of the columns the record merges down, {}, continues the record above it), laid out like rows {from}:{to}; give --style-from {style} rather than adding empty rows",
                                    records.sizes.len(),
                                    records.letters,
                                ));
                            }
                            _ => message.push_str(&format!(
                                ": an item for each row of a record, the record's fields ({}) in its first",
                                records.letters
                            )),
                        }
                    }
                }
                return Err(rejection("invalid_count", message));
            }
            // The style rows cut a record laid out over several rows. The
            // values tell the record the new rows make: a row leaving empty
            // every column the record merges down continues the record
            // above it, as the record's own rows below its first do; a row
            // writing one of them starts a record.
            if let Some((first, last, top, bottom)) = cut {
                let rows = bottom - top + 1;
                let Records {
                    sizes,
                    repeated,
                    letters,
                    size,
                    like,
                } = sheet.records((top, bottom), &values, headings.as_ref())?;
                let mut warning = format!(
                    "the style rows {first}:{last} cut merges down rows {top}:{bottom}, a record laid out over {rows} rows; the new rows get neither those merges nor the formats of the record's other rows. Take this operation back (documents operations remove) and insert again"
                );
                if repeated {
                    warning.push_str(&format!(
                        ": rows of --values write the same values in the columns the record merges down ({letters}), one record on several rows; write them once, in the record's first item, and leave them out of its other items. So written"
                    ));
                }
                match (size, like) {
                    (Some(size), Some((from, to))) => {
                        let style = if from == to { format!("{from}") } else { format!("{from}:{to}") };
                        warning.push_str(&format!(
                            "{}the values make {} record(s) of {size} row(s) (a row writing none of the columns the record merges down, {letters}, continues the record above it), laid out like rows {from}:{to}; give --style-from {style}",
                            if repeated { ", " } else { ": " },
                            sizes.len(),
                        ));
                    }
                    _ => warning.push_str(&format!(
                        " with --style-from of the rows of a record laid out as the new one is, as --style-from {top}:{bottom} for a record of {rows} rows: an item each row, the record's fields ({letters}) in its first"
                    )),
                }
                warnings.push(warning);
            }
            for (index, item) in values.iter().enumerate() {
                let key = format!("{id}-{}", index + 1);
                let Some(item) = item.as_object() else {
                    return Err(rejection(
                        "invalid_values",
                        format!("--values item {}: expected an object", index + 1),
                    ));
                };
                for (name, value) in item {
                    if value.is_null() {
                        continue;
                    }
                    let (row_key, column_key, reference) = if rows {
                        let number = match &headings {
                            Some(headings) => headings[name].0,
                            None => excel::column_number(&name.to_ascii_uppercase())?,
                        };
                        let column = excel::column_name(number)?;
                        if sheet.placed(number, false)?.is_none() {
                            return Err(rejection(
                                "invalid_values",
                                format!(
                                    "{key}/{column}: column {column} is deleted by a recorded operation"
                                ),
                            ));
                        }
                        let reference =
                            reference_row(index).and_then(|row| sheet.reference(number, row));
                        (key.clone(), column, reference)
                    } else {
                        let row = match sheet.parse(name, true) {
                            Ok(Anchor::Original(row)) => row,
                            _ => {
                                return Err(rejection(
                                    "invalid_values",
                                    format!(
                                        "{key}/{name}: an inserted column takes values by the numbers of rows of the original as the sheet shows them now (8), or their keys (r8)"
                                    ),
                                ));
                            }
                        };
                        if sheet.placed(row, true)?.is_none() {
                            return Err(rejection(
                                "invalid_values",
                                format!(
                                    "{key}/r{row}: row {row} is deleted by a recorded operation"
                                ),
                            ));
                        }
                        (format!("r{row}"), key.clone(), None)
                    };
                    let place = format!("{row_key}/{column_key}");
                    // A formula given as {formula: =...} goes in as one.
                    if let Some(formula) = value.as_object().and_then(|object| {
                        (object.len() == 1).then(|| object.get("formula")).flatten()
                    }) {
                        let text = formula
                            .as_str()
                            .filter(|text| text.starts_with('='))
                            .ok_or_else(|| {
                                rejection(
                                    "invalid_values",
                                    format!("{place}: a formula is text starting with =, such as {{formula: \"=ROW()-4\"}}"),
                                )
                            })?;
                        excel::check_formula(&text[1..]).map_err(|error| {
                            rejection("invalid_values", format!("{place}: {error:#}"))
                        })?;
                        if laid_out {
                            return Err(rejection(
                                "invalid_values",
                                format!("{place}: formulas go into Excel cells only"),
                            ));
                        }
                        formulas.push((row_key, column_key, text.to_owned()));
                        continue;
                    }
                    let stored = converted(value, reference, date1904, &place, &mut warnings)?;
                    if stored != *value {
                        conversions.push(json!({"key":place,"from":value,"to":stored}));
                    }
                    additions.push((row_key, column_key, stored));
                }
            }
            // The columns a new row leaves empty, named by the headings of
            // its table: a value asked for under a heading the row was not
            // given is seen missing there.
            if let Some(first) = style.filter(|_| rows && !values.is_empty()) {
                for index in 0..values.len() {
                    let key = format!("{id}-{}", index + 1);
                    let written: BTreeSet<u32> = additions
                        .iter()
                        .map(|(row, column, _)| (row, column))
                        .chain(formulas.iter().map(|(row, column, _)| (row, column)))
                        .filter(|(row, _)| **row == key)
                        .filter_map(|(_, column)| excel::column_number(column).ok())
                        .collect();
                    if written.is_empty() {
                        continue;
                    }
                    // Keyed by headings, the columns keyed by letters may
                    // have none.
                    let headed: BTreeSet<u32> = match &headings {
                        Some(keyed) => keyed
                            .values()
                            .filter(|(column, held)| *held && written.contains(column))
                            .map(|(column, _)| *column)
                            .collect(),
                        None => written.clone(),
                    };
                    if headed.is_empty() {
                        continue;
                    }
                    let Some(headings) = sheet.headings_over(first, &headed) else {
                        continue;
                    };
                    let mut empty = serde_json::Map::new();
                    for (column, heading) in headings {
                        if !written.contains(&column) {
                            empty.insert(excel::column_name(column)?, json!(heading));
                        }
                    }
                    if !empty.is_empty() {
                        left_empty.insert(key, Value::Object(empty));
                    }
                }
            }
            // An item writing nothing under a style row that holds values
            // pads the record the style rows lay out with an empty row, as a
            // version of one change laid out like a version of two: the
            // items that write make a record of fewer rows.
            if let Some(first) = style.filter(|_| rows && !laid_out && style_rows > 1) {
                let last = first + style_rows - 1;
                let blank = |item: &Value| {
                    item.as_object()
                        .is_some_and(|item| item.values().all(Value::is_null))
                };
                let holds = |row: u32| {
                    sheet.cells.values().any(|cells| {
                        cells.get(&row).is_some_and(|cell| match cell.value() {
                            CellValue::Null => false,
                            CellValue::String(text) => !text.trim().is_empty(),
                            _ => true,
                        })
                    })
                };
                let padded: Vec<String> = values
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| blank(item))
                    .filter_map(|(index, _)| {
                        let row = first + u32::try_from(index).unwrap_or(0) % style_rows;
                        holds(row).then(|| format!("item {} (style row {row})", index + 1))
                    })
                    .collect();
                let written: Vec<Value> =
                    values.iter().filter(|item| !blank(item)).cloned().collect();
                if !padded.is_empty() && !written.is_empty() {
                    let mut warning = format!(
                        "{} of --values write nothing, though the style rows they take hold values: the new rows pad a record laid out like rows {first}:{last} with empty rows. Unless the record is to show them empty, take this operation back (documents operations remove) and insert only the items that write",
                        padded.join(", ")
                    );
                    let records = sheet.records((first, last), &written, headings.as_ref())?;
                    if let (Some(size), Some((from, to))) = (records.size, records.like)
                        && (from, to) != (first, last)
                    {
                        let style = if from == to {
                            format!("{from}")
                        } else {
                            format!("{from}:{to}")
                        };
                        warning.push_str(&format!(
                            ": they make {} record(s) of {size} row(s), laid out like rows {style}; give --style-from {style}",
                            records.sizes.len()
                        ));
                    }
                    warnings.push(warning);
                }
            }
            (at, at + count - 1)
        }
        EditKind::Delete { from, count } => {
            ensure!(
                *count >= 1,
                rejection("invalid_count", "--count must be at least 1")
            );
            let Anchor::Original(first) = sheet.parse(from, rows)? else {
                return Err(rejection(
                    "invalid_position",
                    format!(
                        "--from names a {axis} an operation inserted; to take back inserted {axis}s, remove their operation (documents operations remove)"
                    ),
                ));
            };
            let at = sheet.place(&Anchor::Original(first), rows)?;
            for offset in 0..*count {
                let position = first
                    .checked_add(offset)
                    .filter(|p| *p <= if rows { 1_048_576 } else { 16_384 })
                    .context("deletion runs past the sheet")?;
                if sheet.placed(position, rows)? != Some(at + offset) {
                    return Err(rejection(
                        "invalid_position",
                        format!(
                            "{axis}s {}..{} of {} are not adjacent on the sheet: a recorded operation inserted or deleted {axis}s between them; delete them in separate steps",
                            Sheet::label(first, rows)?,
                            Sheet::label(position, rows)?,
                            sheet.name
                        ),
                    ));
                }
            }
            operation["at"] = json!(at);
            operation["count"] = json!(count);
            (at, at + count - 1)
        }
    };
    Ok(Plan {
        operation,
        additions,
        formulas,
        conversions,
        warnings,
        left_empty,
        style_chosen,
        span,
    })
}

/// The content values (page, block, row, column) of cells the new operation
/// deletes. They leave the content with the cells, so none is silently dropped.
fn deleted_content(
    inspected: &Inspection,
    sheet: &Sheet<'_>,
    operations: &[StructuralOperation],
) -> Result<Vec<(String, String, String, String)>> {
    // The cells are placed with and without the new operation, each row and
    // column once.
    let with = excel::CoordinateMap::new(operations);
    let without = excel::CoordinateMap::new(sheet.operations);
    // The drawings deleted with the cells holding them, with and without it.
    let placements = excel::parse_place_operations(
        array(&inspected.mappings["operations"]).map_or(&[][..], Vec::as_slice),
        &inspected.extraction.sheets,
    )?;
    let pictures = excel::parse_picture_operations(
        array(&inspected.mappings["operations"]).map_or(&[][..], Vec::as_slice),
        &inspected.extraction.sheets,
    )?;
    let source = inspected
        .extraction
        .sheets
        .iter()
        .find(|source| source["name"] == sheet.name);
    let drawings = |operations: &[StructuralOperation]| -> Result<BTreeSet<String>> {
        Ok(match source {
            Some(source) => super::visual_elements::deleted_drawings(
                source,
                operations,
                &placements,
                &pictures,
            )?
            .into_iter()
            .map(str::to_owned)
            .collect(),
            None => BTreeSet::new(),
        })
    };
    let (drawings_with, drawings_without) = (drawings(operations)?, drawings(sheet.operations)?);
    let gone = |target: &MappingTarget<'_>,
                coordinates: &excel::CoordinateMap<'_>,
                operations: &[StructuralOperation],
                drawings: &BTreeSet<String>|
     -> Result<bool> {
        Ok(match target {
            MappingTarget::Cell { sheet: name, cell } => coordinates.map(name, cell)?.is_none(),
            MappingTarget::InsertionRow {
                sheet: name,
                insertion,
                offset,
                column,
            } => excel::resolve_insertion(name, insertion, *offset, Some(column), None, operations)
                .is_err(),
            MappingTarget::InsertionColumn {
                sheet: name,
                insertion,
                offset,
                row,
            } => excel::resolve_insertion(name, insertion, *offset, None, Some(*row), operations)
                .is_err(),
            // A shape's anchor moves with the cells; its text stays unless
            // the shape goes with the cells holding it.
            MappingTarget::Shape { shape, .. } => drawings.contains(*shape),
        })
    };
    let mut deleted = vec![];
    // Read through the accessors: most entries are the defaults of cells,
    // which are not kept as JSON.
    for entry in inspected.entries() {
        let Some(position) = entry.position()? else {
            continue;
        };
        let Some(target) = entry.target()? else {
            continue;
        };
        let name = match &target {
            MappingTarget::Cell { sheet, .. }
            | MappingTarget::InsertionRow { sheet, .. }
            | MappingTarget::InsertionColumn { sheet, .. }
            | MappingTarget::Shape { sheet, .. } => *sheet,
        };
        if name != sheet.name {
            continue;
        }
        if gone(&target, &with, operations, &drawings_with)?
            && !gone(&target, &without, sheet.operations, &drawings_without)?
        {
            deleted.push((
                entry.page()?.to_owned(),
                entry.block()?.to_owned(),
                position.row.to_owned(),
                position.column.to_owned(),
            ));
        }
    }
    Ok(deleted)
}

/// The records the values of inserted rows make ([`Sheet::records`]).
struct Records {
    sizes: Vec<u32>,
    repeated: bool,
    letters: String,
    size: Option<u32>,
    like: Option<(u32, u32)>,
}

/// Adds `warning` to the `warnings` of `report`.
pub(super) fn push_warning(report: &mut Value, warning: String) {
    match report["warnings"].as_array_mut() {
        Some(warnings) => warnings.push(json!(warning)),
        None => report["warnings"] = json!([warning]),
    }
}

/// The content rows next to the edited rows, so the caller can confirm the place.
fn neighbors(
    page: &elements::GridPage,
    sheet: &Sheet<'_>,
    operations: &[StructuralOperation],
    id: &str,
    span: (u32, u32),
    inserted: bool,
) -> Result<Value> {
    if !page.titles.contains_key("table-1") {
        return Ok(json!({}));
    }
    // The body's values of each row, the rows in the order of their keys.
    let mut rows: Vec<(&str, &[elements::GridValue])> = vec![];
    let body = page.block("table-1");
    let mut start = 0;
    while start < body.len() {
        let key: &str = &body[start].row;
        let end = start + body[start..].partition_point(|v| &*v.row == key);
        rows.push((key, &body[start..end]));
        start = end;
    }
    // Rows as they stand around the edit: after an insertion, or before a deletion.
    let operations = if inserted {
        operations
    } else {
        sheet.operations
    };
    let mut placed = BTreeMap::new();
    for &(key, values) in &rows {
        let row = if let Some(number) = key.strip_prefix('r').and_then(|n| n.parse::<u32>().ok()) {
            excel::map_coordinate(sheet.name, &format!("A{number}"), operations)?
                .map(|address| excel::coordinate(&address).map(|(_, row)| row))
                .transpose()?
        } else if let Some((op, number)) = key.rsplit_once('-')
            && op != id
            && let Ok(number) = number.parse::<u32>()
        {
            excel::resolve_insertion(sheet.name, op, number - 1, Some("A"), None, operations)
                .ok()
                .map(|address| excel::coordinate(&address).map(|(_, row)| row))
                .transpose()?
        } else {
            None
        };
        if let Some(row) = row {
            placed.insert(row, (key, values));
        }
    }
    let describe = |(row, (key, values)): (&u32, &(&str, &[elements::GridValue]))| {
        // The first values from the left, which name the row, rather than the
        // first of the columns' identities in text order (A, AC, AF, ...).
        let mut values: Vec<_> = values.iter().collect();
        values.sort_by_cached_key(|value| {
            (
                excel::column_number(&value.column).unwrap_or(u32::MAX),
                value.column.to_string(),
            )
        });
        let values: serde_json::Map<String, Value> = values
            .into_iter()
            .take(4)
            .map(|elements::GridValue { column, value, .. }| {
                let value = match value.as_str() {
                    Some(text) if text.chars().count() > 40 => {
                        json!(format!("{}…", text.chars().take(40).collect::<String>()))
                    }
                    _ => value.clone(),
                };
                (column.to_string(), value)
            })
            .collect();
        json!({"row":row,"key":key,"values":values})
    };
    let mut result = json!({});
    if let Some(above) = placed.range(..span.0).next_back() {
        result["above"] = describe(above);
    }
    if let Some(below) = placed.range(span.1 + 1..).next() {
        result["below"] = describe(below);
    }
    Ok(result)
}

/// An extraction holding one number cell.
#[cfg(test)]
fn number_cell() -> crate::extraction::Extraction {
    crate::extraction::sample(json!({"sheets":[{"name":"S","cells":[{"address":"A1","value":1}]}]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "manual sparse last row style performance measurement"]
    fn measure_sparse_last_row_style() {
        use std::{hint::black_box, time::Instant};

        let extraction = number_cell();
        let value = extraction.sheets[0].cells.get(0).unwrap();
        let cells = BTreeMap::from([(1, BTreeMap::from([(900_000, value)]))]);
        let operations = [StructuralOperation {
            sheet: "S".to_owned(),
            id: "add".to_owned(),
            kind: crate::excel::OperationKind::InsertRows,
            at: 900_001,
            count: 1,
            style_from: None,
            style_rows: 1,
            merges: false,
            vba_unchanged: false,
            band: None,
        }];
        let sheet = Sheet {
            name: "S",
            page: "sheet-1".to_owned(),
            operations: &operations,
            cells,
            extent: (0, 0),
            merges: vec![],
        };
        let start = Instant::now();
        assert_eq!(
            black_box(sheet.default_style(&Anchor::Last, true).unwrap()).0,
            None
        );
        eprintln!("sparse_last_row_style_us={}", start.elapsed().as_micros());
    }

    #[test]
    #[ignore = "manual content page lookup performance measurement"]
    fn measure_content_page_lookup() {
        use std::{hint::black_box, time::Instant};

        let pages: BTreeMap<_, _> = (0..200)
            .map(|index| {
                (
                    format!("content/{index:03}.yml"),
                    json!({"page_id":format!("sheet-{index}")}),
                )
            })
            .collect();
        let page_names: BTreeMap<_, _> = pages
            .iter()
            .map(|(name, value)| (value["page_id"].as_str().unwrap().to_owned(), name.clone()))
            .collect();
        let requests: Vec<_> = (0..2_000).map(|_| "sheet-199").collect();
        let start = Instant::now();
        for page in &requests {
            black_box(
                pages
                    .iter()
                    .find(|(_, value)| value["page_id"] == *page)
                    .unwrap()
                    .0,
            );
        }
        let scan = start.elapsed();
        let start = Instant::now();
        for page in &requests {
            black_box(page_names.get(*page).unwrap());
        }
        eprintln!(
            "content_page_scan_ms={} indexed_ms={}",
            scan.as_millis(),
            start.elapsed().as_millis()
        );
    }

    #[test]
    #[ignore = "manual sheet position performance measurement"]
    fn measure_last_occupied_row() {
        use std::{hint::black_box, time::Instant};

        let extraction = number_cell();
        let value = extraction.sheets[0].cells.get(0).unwrap();
        let cells: BTreeMap<_, _> = (1..=20)
            .map(|column| (column, (1..=2000).map(|row| (row, value)).collect()))
            .collect();
        let sheet = Sheet {
            name: "S",
            page: "sheet-1".to_owned(),
            operations: &[],
            cells,
            extent: (0, 0),
            merges: vec![],
        };
        let mut original = Vec::new();
        let mut optimized = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            let mut last = 0;
            for cells in sheet.cells.values() {
                for row in cells.keys() {
                    if let Some(placed) = sheet.placed(*row, true).unwrap() {
                        last = last.max(placed);
                    }
                }
            }
            original.push(start.elapsed().as_secs_f64() * 1000.0);
            let start = Instant::now();
            assert_eq!(black_box(sheet.last(true).unwrap()), last);
            optimized.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        original.sort_by(f64::total_cmp);
        optimized.sort_by(f64::total_cmp);
        eprintln!(
            "sheet_last_original_ms={:.3} optimized_ms={:.3}",
            original[2], optimized[2]
        );
    }

    #[test]
    fn dates_become_excel_serials() {
        assert_eq!(date_serial("2025/11/21", false), Some(45982));
        assert_eq!(date_serial("1900-03-01", false), Some(61));
        assert_eq!(date_serial("1904/1/2", true), Some(1));
        assert_eq!(date_serial("2025/02/29", false), None);
        assert_eq!(date_serial("1900/02/28", false), None);
        assert_eq!(date_serial("21/11/2025", false), None);
        assert!(date_format("yyyy/m/d"));
        assert!(date_format("[$-ja-JP]ggge\"年\"m\"月\"d\"日\""));
        assert!(!date_format("#,##0"));
        assert!(!date_format("\"day\"0"));
        assert!(!date_format("h:mm"));
        assert!(!date_format("General"));
    }

    #[test]
    fn a_date_is_the_serial_number_excel_gives_it() {
        for (text, expected) in [
            ("1900/3/1", Some(61)),
            ("2000-02-29", Some(36_585)),
            ("2024/1/1", Some(45_292)),
            (" 2024/12/31 ", Some(45_657)),
            ("9999/12/31", Some(2_958_465)),
            // Excel counts a 29 February 1900 that never was.
            ("1900/2/28", None),
            ("2023/2/29", None),
            ("1900/2/29", None),
            ("2024/13/1", None),
            ("2024/4/31", None),
            ("2024/1/0", None),
            ("24/1/1", None),
            ("2024/1", None),
            ("2024/1/1/1", None),
            ("2024年1月1日", None),
        ] {
            assert_eq!(date_serial(text, false), expected, "{text}");
        }
        assert_eq!(date_serial("1904/1/1", true), Some(0));
        assert_eq!(date_serial("2024/1/1", true), Some(45_292 - 1_462));
        assert_eq!(date_serial("1903/12/31", true), None);
    }

    #[test]
    fn a_number_format_is_a_date_by_its_own_codes() {
        for format in [
            "yyyy/m/d",
            "YYYY-MM-DD",
            "m/d",
            r#"yyyy"年"m"月""#,
            "[$-411]ggge\\.m\\.d",
        ] {
            assert!(date_format(format), "{format}");
        }
        for format in [
            "General",
            "#,##0",
            "h:mm:ss",
            "[Red]0",
            r#"0"day""#,
            "0\\d",
            r#"0"open"#,
            "",
        ] {
            assert!(!date_format(format), "{format}");
        }
    }

    /// `value` converted to the type of a cell `held` of its column.
    fn fitted(value: Value, held: Value) -> (Result<Value>, Vec<String>) {
        let mut cell = held;
        cell["address"] = json!("B3");
        let extraction = crate::extraction::sample(json!({"sheets":[{"name":"S","cells":[cell]}]}));
        let reference = extraction.sheets[0].cells.get(0).map(|cell| (cell, 3));
        let mut warnings = vec![];
        let result = converted(&value, reference, false, "行1", &mut warnings);
        (result, warnings)
    }

    #[test]
    fn a_value_takes_the_type_of_its_column() {
        let text = json!({"value":"x"});
        let number = json!({"value":1});
        let date = json!({"value":45292,"number_format":"yyyy/m/d"});
        let flag = json!({"value":true});
        for (value, held, expected) in [
            (json!(5), &text, json!("5")),
            (json!("5"), &text, json!("5")),
            (json!(" 5 "), &number, json!(5)),
            (json!("1.5"), &number, json!(1.5)),
            (json!("2024/1/2"), &date, json!(45293)),
            (json!("45293"), &date, json!(45293)),
            (json!("TRUE"), &flag, json!(true)),
            (json!("false"), &flag, json!(false)),
            (Value::Null, &number, Value::Null),
        ] {
            let (result, warnings) = fitted(value.clone(), held.clone());
            assert_eq!(result.unwrap(), expected, "{value}");
            assert!(warnings.is_empty());
        }
        for (value, held, expected) in [
            (json!(true), &text, "the text values"),
            (json!("五"), &number, "the number values of row 3"),
            (json!("nan"), &number, "the number values"),
            (json!(true), &number, "the number values"),
            (json!("明日"), &date, "write YYYY/MM/DD"),
            (json!("2023/2/29"), &date, "write YYYY/MM/DD"),
            (json!("yes"), &flag, "true/false"),
            (json!(1), &flag, "true/false"),
        ] {
            let refusal = fitted(value.clone(), held.clone()).0.unwrap_err();
            let refusal = crate::data::rejection(&refusal).unwrap();
            assert_eq!(refusal["code"], "value_type_mismatch", "{value}");
            let message = refusal["message"].as_str().unwrap();
            assert!(
                message.starts_with("行1") && message.contains(expected),
                "{message}"
            );
        }
        let (formula, warnings) = fitted(json!(5), json!({"formula":"A1","value":2}));
        assert_eq!(formula.unwrap(), 5);
        assert!(warnings[0].contains("holds a formula"), "{warnings:?}");
        let listed = fitted(json!([1]), text).0.unwrap_err();
        assert_eq!(
            crate::data::rejection(&listed).unwrap()["code"],
            "invalid_values"
        );
        // Without a cell to follow, the value is as given.
        let mut warnings = vec![];
        let free = converted(&json!("5"), None, false, "行1", &mut warnings).unwrap();
        assert_eq!(free, "5");
    }

    #[test]
    fn a_sheet_reaches_past_its_values_to_what_stands_on_it() {
        let extent = |sheet: Value| used_extent(&sheet).unwrap();
        assert_eq!(extent(json!({})), (0, 0));
        assert_eq!(extent(json!({"merges":["B2:D4"]})), (4, 4));
        assert_eq!(extent(json!({"bordered_blanks":["A7:B9","F1"]})), (9, 6));
        assert_eq!(extent(json!({"comments":[{"address":"C5"}]})), (5, 3));
        let drawing = |offset: i64| json!({"drawings":[{"anchor":{"from":{"row":1,"col":1},"to":{"row":4,"col":3,"rowOff":offset,"colOff":0}}}]});
        // The last corner at the top of a row does not reach into it.
        assert_eq!(extent(drawing(0)), (4, 3));
        assert_eq!(extent(drawing(100)), (5, 3));
        // A width set for every column reaches no further than the sheet.
        assert_eq!(
            extent(json!({"grid":{"rows":[[1,12,20]],"columns":[[3,99999,8]]}})),
            (12, 16_384)
        );
        let merged = merges(&json!({"merges":["B2:D4","F6"]})).unwrap();
        assert_eq!((merged[0].rows, merged[0].columns), ((2, 4), (2, 4)));
        assert_eq!((merged[1].rows, merged[1].columns), ((6, 6), (6, 6)));
        assert!(merges(&json!({"merges":["1B"]})).is_err());
    }
}
