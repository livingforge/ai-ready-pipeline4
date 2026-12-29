//! Row and column insertion and deletion on an Excel document. The operation in
//! mappings.yml and the content it adds or removes change together, are
//! validated like `check` before anything is written, and replace the
//! document's directory in one rename.
use super::*;
use crate::document_source::InsertedText;
use crate::excel::{Merges, StructuralOperation};
use foldhash::HashSet;
use std::borrow::Cow;

/// Whether an edit inserts or deletes rows or columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Rows,
    Columns,
}

/// The values a reply gives of each row it describes, from the left.
const ROW_VALUES: usize = 4;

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

/// Refuses --vba-unchanged for a document without VBA code to accept that of.
pub(super) fn ensure_vba(root: &Path, inspected: &super::Inspection) -> Result<()> {
    let source = under(root, string(&inspected.meta["source"]["path"])?)?;
    ensure!(
        Source::has_vba_project(&source)?,
        rejection(
            "invalid_arguments",
            "--vba-unchanged accepts that a workbook's VBA code keeps its cell addresses; this document has no VBA project",
        )
    );
    Ok(())
}

/// The columns the keys of new rows name, each with whether it is by a
/// heading, and the last row those headings take, a heading merged down
/// reaching the rows of its merge; none for keys that are all letters.
type KeyedColumns = (BTreeMap<String, (u32, bool)>, Option<u32>);

pub(super) fn rejection(code: &str, message: impl Into<String>) -> anyhow::Error {
    Rejection(json!({"code":code,"message":message.into()})).into()
}

/// The refusal of the ID of an operation the original already holds.
pub(super) fn applied_id(id: &str) -> anyhow::Error {
    rejection(
        "operation_id_conflict",
        format!(
            "operation {id} was already applied to the original; choose another --id, or omit --id to have one generated"
        ),
    )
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
#[derive(Debug)]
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
    /// The last row and column the sheet shows a value or formula in now.
    last_value: (u32, u32),
    /// Of a command run again, the place its operation is recorded at when
    /// `last` can have named it.
    again: Option<u32>,
    /// The last row and column the sheet uses past its values, where the
    /// recorded operations leave them.
    extent: (u32, u32),
    /// The last column in use as `extent` gives it, but by the widths set,
    /// which a sheet may set for every column it can have.
    reach: u32,
    /// The merges of the original sheet.
    merges: Vec<Merge>,
    /// The merges by the rows of the original they are on now, which rows
    /// inserted like these take: others than those of `merges` where cells
    /// were shifted up or down within a band, or operations merge cells.
    row_merges: Vec<Merge>,
    /// Of a document whose paragraphs and tables are laid out as rows one
    /// after the other, the first and last rows of its tables; none of a
    /// workbook, whose tables stand apart.
    tables: Option<Vec<(u32, u32)>>,
    /// What the operations recorded before give cells their number formats
    /// by; none of a document without.
    number_formats: Option<excel::NumberFormats<'a>>,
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

/// The first and last rows of the tables of the extraction `sheet`.
fn table_rows(sheet: &crate::extraction::Sheet) -> Vec<(u32, u32)> {
    sheet
        .items("tables")
        .filter_map(|table| {
            let range = table["range"].as_str()?;
            let (first, last) = range.split_once(':').unwrap_or((range, range));
            Some((
                excel::coordinate(first).ok()?.1,
                excel::coordinate(last).ok()?.1,
            ))
        })
        .collect()
}

/// The last row and column of the extraction `sheet` that its `cells`, by
/// column, then row, empty texts among them, its merges, bordered blanks,
/// comments and drawings reach: places beside empty cells Excel takes rows
/// and columns at, as widening a merged remarks column or making room beside
/// a drawing does.
fn held_extent(
    sheet: &Value,
    cells: &BTreeMap<u32, BTreeMap<u32, Cell<'_>>>,
) -> Result<(u32, u32)> {
    let mut columns = cells.keys().next_back().copied().unwrap_or(0);
    let mut rows = cells
        .values()
        .filter_map(|column| column.keys().next_back().copied())
        .max()
        .unwrap_or(0);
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
    Ok((rows, columns))
}

/// [`held_extent`] with the rows and columns whose height or width is set.
fn used_extent(sheet: &Value, (mut rows, mut columns): (u32, u32)) -> Result<(u32, u32)> {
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

/// The last row (`rows`) or column of `sheet` in use after `operations`,
/// `last` being the last in use before them: what they insert past it is in
/// use too.
fn extent_after(sheet: &str, last: u32, operations: &[StructuralOperation], rows: bool) -> u32 {
    let mut last = last;
    for operation in operations
        .iter()
        .filter(|o| o.sheet == sheet && o.row_operation() == rows && o.whole())
    {
        let end = operation.at + operation.count - 1;
        if operation.insertion() {
            last = if operation.at <= last {
                last + operation.count
            } else {
                end
            };
        } else if matches!(
            operation.kind,
            excel::OperationKind::DeleteRows | excel::OperationKind::DeleteColumns
        ) && operation.at <= last
        {
            last -= end.min(last) - operation.at + 1;
        }
    }
    last
}

/// The last row and column that the recorded operations `values` of `sheet`
/// reach now by what they format, paste, place or set on cells, and the last
/// row and column of those they give a height or a width. Once they are in the
/// original, rules reach no cell there, nor does what is taken off cells.
fn recorded_extent(
    values: &[Value],
    sheets: &[crate::extraction::Sheet],
    sheet: &str,
) -> Result<((u32, u32), (u32, u32))> {
    // Whether each operation makes cells, sets heights and sets widths.
    let reach = |operation: &Value| {
        let gives = |aspect: &str| {
            !["id", "kind", "sheet", "range", "reason"].contains(&aspect)
                && !["row_height", "column_width"].contains(&aspect)
        };
        match operation["kind"].as_str().unwrap_or_default() {
            "format_cells" => (
                (operation.as_object()).is_some_and(|given| given.keys().any(|key| gives(key))),
                operation["row_height"].is_number(),
                operation["column_width"].is_number(),
            ),
            "set_validation" | "add_conditional_format" => (false, false, false),
            kind => (!kind.starts_with("clear_"), false, false),
        }
    };
    let by_id: HashMap<&str, (bool, bool, bool)> = values
        .iter()
        .filter_map(|operation| Some((operation["id"].as_str()?, reach(operation))))
        .collect();
    let (mut held, mut sized) = ((0, 0), (0, 0));
    for (id, cells) in excel::recorded_on_rows(values, sheets, sheet, (1, u32::MAX))? {
        let (makes, heights, widths) = by_id.get(&*id).copied().unwrap_or_default();
        for part in cells.split_whitespace() {
            // Whole rows and columns, named without the others, reach no cell.
            if let Ok((column, row)) = excel::coordinate(part.rsplit(':').next().unwrap_or(part)) {
                if makes {
                    held = (held.0.max(row), held.1.max(column));
                }
                if heights {
                    sized.0 = sized.0.max(row);
                }
                if widths {
                    sized.1 = sized.1.max(column);
                }
            }
        }
    }
    Ok((held, sized))
}

/// The cells of the sheet that hold a value or a formula now, where the
/// recorded operations show them: those of the original as the edits leave
/// them, and those written to empty cells and to inserted rows and columns.
struct Shown<'p> {
    page: &'p elements::GridPage,
    /// The row and the column of each, and its index in the page, in order.
    cells: Vec<(u32, u32, usize)>,
    /// The last row and column holding one, 0 on an empty sheet.
    last: (u32, u32),
    /// The row and the column of each cell the structure reads as a column
    /// heading.
    headings: HashSet<(u32, u32)>,
}

/// The value nearest above the cells of new rows, which tells their type.
#[derive(Clone, Copy)]
enum Reference<'a> {
    /// A cell of the original as it is, with its row there.
    Original(Cell<'a>, u32),
    /// A value recorded in the row now shown at the number, of the type
    /// [`value_kind`] names, or a "formula".
    Recorded(&'static str, u32),
}

impl<'p> Shown<'p> {
    /// Those of `page`, whose rows and columns are placed by `layout`, or by
    /// `before`, the sheet's name and the operations recorded before the one
    /// a command run again names.
    fn new(
        page: &'p elements::GridPage,
        layout: &Layout,
        page_id: &str,
        before: Option<(&str, &[StructuralOperation])>,
    ) -> Result<Self> {
        let sheet = layout.sheet(page_id)?;
        let mut identified = [HashMap::default(), HashMap::default()];
        let mut positions = |axis: &str| -> HashMap<&str, u32> {
            let identified = &mut identified[usize::from(axis == "columns")];
            sheet
                .axis(axis)
                .iter()
                .filter_map(|(identity, line)| {
                    let position = match before {
                        Some((name, operations)) => {
                            excel::key_position(name, &line.key, operations, axis == "rows")?
                        }
                        None => u32::try_from(line.position?).ok()?,
                    };
                    identified.insert(identity.to_string(), position);
                    Some((line.key.as_str(), position))
                })
                .collect()
        };
        let (rows, columns) = (positions("rows"), positions("columns"));
        let mut headings = HashSet::default();
        for table in sheet.metadata.iter().filter(|e| e["type"] == "table") {
            let count = table["headings"].as_u64().unwrap_or(0);
            for row in table.rows()?.iter().take(usize::try_from(count)?) {
                for cell in &row.cells {
                    headings.extend(elements::cell_axes(cell.id()?).and_then(|(row, column)| {
                        Some((*identified[0].get(&row)?, *identified[1].get(&column)?))
                    }));
                }
            }
        }
        let formulas = identity::formula_places(layout)?
            .remove(page_id)
            .unwrap_or_default();
        let mut cells = vec![];
        for (index, value) in page.values.iter().enumerate() {
            if value.value.is_null() || value.value == "" {
                continue;
            }
            let (row, column) = match &*value.block {
                "table-1" => (&*value.row, &*value.column),
                "formulas" => match formulas.get(&*value.row) {
                    Some((row, column, _)) => (row.as_str(), column.as_str()),
                    None => continue,
                },
                _ => continue,
            };
            if let (Some(&row), Some(&column)) = (rows.get(row), columns.get(column)) {
                cells.push((row, column, index));
            }
        }
        cells.sort_unstable();
        let last = (
            cells.last().map_or(0, |cell| cell.0),
            cells.iter().map(|cell| cell.1).max().unwrap_or(0),
        );
        Ok(Self {
            page,
            cells,
            last,
            headings,
        })
    }

    /// The last row (`rows`) or column holding one that the original `cells`,
    /// by column, then row, hold too.
    fn last_kept(&self, cells: &BTreeMap<u32, BTreeMap<u32, Cell<'_>>>, rows: bool) -> u32 {
        self.cells
            .iter()
            .filter(|(_, _, index)| {
                let value = &self.page.values[*index];
                excel::original_line(&value.row, true)
                    .zip(excel::original_line(&value.column, false))
                    .and_then(|(row, column)| cells.get(&column)?.get(&row))
                    .is_some()
            })
            .map(|cell| if rows { cell.0 } else { cell.1 })
            .max()
            .unwrap_or(0)
    }

    /// By column, the rows that hold a value other than a heading, in order,
    /// each with what the value tells of the type of the column: the cell of
    /// the original (`cells`, by column, then row) where it holds a value of
    /// that type, the recorded value anywhere else.
    fn references<'a>(
        &self,
        cells: &BTreeMap<u32, BTreeMap<u32, Cell<'a>>>,
    ) -> HashMap<u32, Vec<(u32, Reference<'a>)>> {
        let mut found: HashMap<u32, Vec<_>> = HashMap::default();
        for &(row, column, index) in &self.cells {
            let value = &self.page.values[index];
            if value.value.is_string() && self.headings.contains(&(row, column)) {
                continue;
            }
            let kind = if &*value.block == "formulas" {
                "formula"
            } else {
                value_kind(&value.value)
            };
            let reference = excel::original_line(&value.row, true)
                .zip(excel::original_line(&value.column, false))
                .and_then(|(row, column)| Some((*cells.get(&column)?.get(&row)?, row)))
                .filter(|(cell, _)| cell.kind().as_str() == kind)
                .map_or(Reference::Recorded(kind, row), |(cell, row)| {
                    Reference::Original(cell, row)
                });
            found.entry(column).or_default().push((row, reference));
        }
        found
    }

    /// The columns and values of the row `row`, from the left; a formula
    /// without the result it shows is none of a text or number.
    fn row(&self, row: u32) -> impl Iterator<Item = (u32, &'p Value)> {
        let start = self.cells.partition_point(|cell| cell.0 < row);
        let page = self.page;
        self.cells[start..]
            .iter()
            .take_while(move |cell| cell.0 == row)
            .map(move |&(_, column, index)| {
                let value = &page.values[index];
                let shown = if &*value.block == "formulas" {
                    &Value::Null
                } else {
                    &value.value
                };
                (column, shown)
            })
    }

    /// The rows from `row` up that hold something, the nearest first.
    fn rows_up(&self, row: u32) -> impl Iterator<Item = u32> {
        let end = self.cells.partition_point(|cell| cell.0 <= row);
        let mut last = None;
        self.cells[..end]
            .iter()
            .rev()
            .map(|cell| cell.0)
            .filter(move |&row| last.replace(row) != Some(row))
    }

    /// The columns and texts of the row `row`.
    fn texts(&self, row: u32) -> Vec<(u32, &'p str)> {
        self.row(row)
            .filter_map(|(column, value)| Some((column, value.as_str()?.trim())))
            .filter(|(_, text)| !text.is_empty())
            .collect()
    }

    /// The columns of the row `row` with what heads them in a heading row:
    /// their texts, and whole numbers as text (2024), told apart.
    fn heads(&self, row: u32) -> Vec<(u32, Cow<'p, str>, Head)> {
        self.row(row)
            .filter_map(|(column, value)| {
                if let Some(text) = value.as_str() {
                    let text = text.trim();
                    return (!text.is_empty()).then_some((column, text.into(), Head::Text));
                }
                let number = value.as_f64().filter(|number| number.fract() == 0.0)?;
                let head = if YEARS.contains(&number) {
                    Head::Year
                } else {
                    Head::Number
                };
                Some((column, format!("{number:.0}").into(), head))
            })
            .collect()
    }
}

/// The numbers that head columns as years do.
const YEARS: std::ops::RangeInclusive<f64> = 1900.0..=2100.0;

/// What a cell of a heading row holds.
#[derive(Clone, Copy, PartialEq)]
enum Head {
    Text,
    Year,
    Number,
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
    fn placed(&self, position: u32, rows: bool) -> Option<u32> {
        excel::line_position(self.name, position, self.operations, rows)
    }

    /// The number by which `--style-from` names the original row `row` now.
    fn row_now(&self, row: u32) -> u32 {
        self.placed(row, true).unwrap_or(row)
    }

    /// The column of the original whose format the column at `column` has:
    /// its own, and for one an operation inserted that of the nearest to its
    /// left, as Excel gives it.
    fn format_column(&self, column: u32) -> Result<Option<u32>> {
        for column in (1..=column).rev() {
            if let Some(original) = excel::original_line(&self.key_at(column, false)?, false) {
                return Ok(Some(original));
            }
        }
        Ok(None)
    }

    /// The cell of the original, by column and row, left of the one at the
    /// column `at` in the row keyed `row`: a new column takes its format.
    fn column_before(&self, at: u32, row: &str) -> Result<Option<(u32, u32)>> {
        let Some(row) = excel::key_position(self.name, row, self.operations, true) else {
            return Ok(None);
        };
        for column in (1..at).rev() {
            match excel::origin_of(self.name, (column, row), self.operations)? {
                excel::Origin::Original(address) => return excel::coordinate(&address).map(Some),
                // A column inserted has the format of the one to its left.
                excel::Origin::Inserted { operation, .. }
                    if self
                        .operations
                        .iter()
                        .any(|o| o.id == operation && !o.row_operation() && o.whole()) => {}
                excel::Origin::Inserted { .. } => break,
            }
        }
        Ok(None)
    }

    /// What gives the cell now at `column` and `row` its number format.
    fn format_source(&self, at: (u32, u32)) -> Result<excel::FormatSource<'_>> {
        match &self.number_formats {
            Some(formats) => formats.of(self.name, at),
            None => Ok(excel::FormatSource::Cell(at.0, at.1)),
        }
    }

    /// The number format the operations gave the cell now at `column` and
    /// `row`, which holds a value of the original; none where it has its own.
    fn format_given(&self, at: (u32, u32)) -> Result<Option<&str>> {
        Ok(match self.format_source(at)? {
            excel::FormatSource::Given(code) => Some(code),
            excel::FormatSource::Cell(column, row) => self
                .cells
                .get(&column)
                .and_then(|cells| cells.get(&row))
                .map(|cell| cell.number_format()),
        })
    }

    /// The rows `first` to `last` of the original as `--style-from` names
    /// them now: `9:10`, or `9`.
    fn rows_now(&self, first: u32, last: u32) -> String {
        let (first, last) = (self.row_now(first), self.row_now(last));
        if first == last {
            first.to_string()
        } else {
            format!("{first}:{last}")
        }
    }

    /// The rows or columns the recorded operations inserted, where they are
    /// now, each with its operation.
    fn inserted(&self, rows: bool) -> BTreeMap<u32, &StructuralOperation> {
        self.operations
            .iter()
            .filter(|o| {
                o.sheet == self.name && o.row_operation() == rows && o.insertion() && o.whole()
            })
            .flat_map(|operation| {
                (0..operation.count).filter_map(move |offset| {
                    let position = excel::inserted_line(
                        self.name,
                        &operation.id,
                        offset,
                        self.operations,
                        rows,
                    )?;
                    Some((position, operation))
                })
            })
            .collect()
    }

    /// The last row or column holding a value or added by an operation, as
    /// the sheet shows it now; 0 on an empty sheet.
    fn last(&self, rows: bool) -> u32 {
        let value = if rows {
            self.last_value.0
        } else {
            self.last_value.1
        };
        let inserted = self.inserted(rows).keys().next_back().copied();
        value.max(inserted.unwrap_or(0))
    }

    /// The key of the row or column the sheet shows at `position` now:
    /// `r<n>` or the letters of the original's, or `<operation ID>-<n>` of
    /// one an operation inserted.
    fn key_at(&self, position: u32, rows: bool) -> Result<String> {
        excel::line_key(self.name, position, self.operations, rows)
    }

    /// The letters of the column with `key` as the sheet shows it now.
    fn letters(&self, key: &str) -> Result<String> {
        match excel::key_position(self.name, key, self.operations, false) {
            Some(column) => excel::column_name(column),
            None => Ok(key.to_owned()),
        }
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
            && let Some(operation) = self.operations.iter().find(|o| {
                o.id == id
                    && o.sheet == self.name
                    && o.row_operation() == rows
                    && o.insertion()
                    && o.whole()
            })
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

    /// The position of `anchor` after the recorded operations. It must be of
    /// a row or column that still exists.
    fn place(&self, anchor: &Anchor, rows: bool) -> Result<u32> {
        let (placed, name) = match anchor {
            Anchor::Last => return Ok(self.last(rows)),
            Anchor::Inserted { id, offset } => (
                excel::inserted_line(self.name, id, *offset, self.operations, rows),
                format!("{id}-{}", offset + 1),
            ),
            Anchor::Original(position) => (
                self.placed(*position, rows),
                format!(
                    "{}{}",
                    if rows { "r" } else { "" },
                    Self::label(*position, rows)?
                ),
            ),
        };
        placed.ok_or_else(|| {
            rejection(
                "invalid_position",
                format!(
                    "{} {name} of {} is deleted by a recorded operation",
                    Self::axis_name(rows),
                    self.name
                ),
            )
        })
    }

    /// Refuses a row or column at `position` past the last the sheet uses:
    /// a number mistaken. `advice` is what to give instead.
    fn within(&self, position: u32, rows: bool, advice: &str) -> Result<()> {
        let axis = Self::axis_name(rows);
        let used = if rows { self.extent.0 } else { self.extent.1 };
        let used = used.max(self.last(rows));
        // The first is there on an empty sheet too.
        if position <= used.max(1) {
            return Ok(());
        }
        let last = match used {
            0 => "the sheet uses none".to_owned(),
            used => format!("the last is {}", Self::label(used, rows)?),
        };
        Err(rejection(
            "invalid_position",
            format!(
                "{axis} {} of {}, as it is shown now, is past the last {axis} the sheet uses with a value, merge, border, format, drawing or set size ({last}){advice}",
                Self::label(position, rows)?,
                self.name,
            ),
        ))
    }

    /// Where the row or column `spec` names for an insertion or a move is.
    fn target(&self, spec: &str, rows: bool) -> Result<u32> {
        let anchor = self.parse(spec, rows)?;
        let placed = self.place(&anchor, rows)?;
        if !matches!(anchor, Anchor::Last) {
            self.within(placed, rows, "; use last to add after the last value")?;
        }
        Ok(placed)
    }

    /// Where an insertion `after` or before the row or column `spec` goes.
    /// `last` of a command run again is what it was then: values recorded
    /// since may have made another row or column the last.
    fn insertion(&self, spec: &str, after: bool, rows: bool) -> Result<u32> {
        if spec == "last"
            && let Some(at) = self.again
        {
            return Ok(at);
        }
        let placed = self.target(spec, rows)?;
        Ok(if after { placed + 1 } else { placed.max(1) })
    }

    /// The rows a merge of the original down several rows puts together, by
    /// its first column, where the sheet shows them now.
    fn merged_down(&self) -> BTreeMap<u32, Vec<(u32, u32)>> {
        let mut down: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
        for merge in self.merges.iter().filter(|m| m.rows.0 < m.rows.1) {
            if let (Some(first), Some(last), Some(column)) = (
                self.placed(merge.rows.0, true),
                self.placed(merge.rows.1, true),
                self.placed(merge.columns.0, false),
            ) {
                down.entry(column).or_default().push((first, last));
            }
        }
        down
    }

    /// The records `values`, the items of rows inserted, make when laid
    /// out like the record of rows `top:bottom`: a row writing none of the
    /// columns that record merges down continues the record above it, as
    /// its own rows below its first do, and so does one writing there only
    /// what the record's first row writes (one record written again on
    /// each of its rows, `repeated`); any other starts a record. The columns
    /// are those the sheet shows now, the rows those of the original. Gives the
    /// size of each record, the letters of the merged columns, the size of
    /// them all when they are of one, and the rows of a record of that
    /// size to lay them out like.
    fn records(
        &self,
        (top, bottom): (u32, u32),
        values: &[Value],
        columns: &BTreeMap<String, (u32, bool)>,
    ) -> Result<Records> {
        let rows = bottom - top + 1;
        let merged: BTreeSet<u32> = self
            .merges
            .iter()
            .filter(|m| m.rows.0 < m.rows.1 && top <= m.rows.0 && m.rows.1 <= bottom)
            .filter_map(|m| self.placed(m.columns.0, false))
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
                if let Some((number, _)) = columns.get(name)
                    && merged.contains(number)
                {
                    fields.insert(*number, value.to_string());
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

    /// The original row whose formatting rows inserted at `at` take by default
    /// (like Excel, the row above), whether they get its merges by default:
    /// rows under one inserted earlier get them as that one did, and whether
    /// the row above is such a one, whose format may be another by now. A
    /// text document (`laid_out`) has its first row copied by those put above
    /// it, as a paragraph needs one to be like; a page without rows has none,
    /// and what it held is found where the row is written.
    fn default_style(&self, at: u32, laid_out: bool) -> Result<(Option<u32>, bool, bool)> {
        if at <= 1 && (!laid_out || self.extent.0 == 0) {
            return Ok((None, true, false));
        }
        Ok(
            match self.parse(&self.key_at(at.max(2) - 1, true)?, true)? {
                Anchor::Original(row) => (Some(row), true, false),
                Anchor::Inserted { id, offset } => self
                    .operations
                    .iter()
                    .find(|o| o.id == id)
                    .map_or((None, true, false), |o| {
                        let row = o.style_from.map(|row| row + offset % o.style_rows.max(1));
                        (row, o.merges, at > 1)
                    }),
                Anchor::Last => (None, true, false),
            },
        )
    }

    /// The row of the original shown at `row` now, or the last above it, as an
    /// operation may have inserted that one; 0 when none is.
    fn original_above(&self, row: u32) -> u32 {
        (1..=row)
            .rev()
            .find_map(|row| excel::original_line(&self.key_at(row, true).ok()?, true))
            .unwrap_or(0)
    }

    /// The first row the headings of rows inserted at `at` can stand in: the
    /// top of their table where the tables follow each other ([`Sheet::tables`]),
    /// and `at` itself for paragraphs, which have none.
    fn table_top(&self, at: u32) -> u32 {
        let Some(tables) = &self.tables else {
            return 1;
        };
        // The nearest row above that the original has tells the table.
        let above = self.original_above(at.saturating_sub(1));
        tables
            .iter()
            .filter(|(first, last)| (*first..=*last).contains(&above))
            .max_by_key(|(first, _)| *first)
            .and_then(|(first, last)| (*first..=*last).find_map(|row| self.placed(row, true)))
            .unwrap_or(at)
    }

    /// The columns the keys `names` of rows inserted at `at` give, as `shown`
    /// shows them, each with whether it is a heading. A key is a heading of
    /// the table the rows go in, or the letters of a column the sheet uses:
    /// among headings, those of one with none, such as the change marks beside
    /// a table. The headings are those of the nearest row above holding every
    /// key that is no letters of a column in use (`No` and `ID` are letters of
    /// columns too, far from any table). Keys that are all letters of columns
    /// in use are headings when all of them stand over other columns of the
    /// table, and none may be where only some do. The last row the headings
    /// take comes with them, where some key is one.
    fn key_columns(
        &self,
        shown: &Shown<'_>,
        names: &BTreeSet<String>,
        at: u32,
    ) -> Result<KeyedColumns> {
        let refuse = |message: String| rejection("invalid_values", message);
        let used = self.last_value.1;
        let letters: BTreeMap<&String, u32> = names
            .iter()
            .filter_map(|name| {
                let column = name.trim().to_ascii_uppercase();
                column
                    .bytes()
                    .all(|b| b.is_ascii_uppercase())
                    .then(|| excel::column_number(&column).ok())
                    .flatten()
                    .map(|column| (name, column))
            })
            .collect();
        let worded: Vec<&String> = names.iter().filter(|n| !letters.contains_key(n)).collect();
        let beyond: Vec<&String> = names
            .iter()
            .filter(|name| letters.get(name).is_none_or(|column| *column > used))
            .collect();
        let top = self.table_top(at);
        let row_of = |wanted: &[&String]| -> Option<u32> {
            if wanted.is_empty() {
                return None;
            }
            let mut above = shown
                .rows_up(at.saturating_sub(1))
                .take_while(|row| *row >= top);
            above.find(|&row| {
                let heads = shown.heads(row);
                let held: Option<Vec<Head>> = wanted
                    .iter()
                    .map(|name| {
                        let found = heads.iter().find(|(_, text, _)| *text == name.trim());
                        found.map(|(_, _, head)| *head)
                    })
                    .collect();
                // Numbers alone may be the values of a record.
                held.is_some_and(|held| {
                    held.contains(&Head::Text) || held.iter().all(|head| *head == Head::Year)
                })
            })
        };
        let row = row_of(&beyond).or_else(|| row_of(&worded));
        if row.is_none() && !worded.is_empty() {
            // The row holding the most of them, the nearest of those, is the
            // one most likely meant: the keys it lacks are told.
            // Letters past the columns in use are read as headings too (No).
            let mut nearest: Option<(u32, Vec<&str>)> = None;
            for row in shown
                .rows_up(at.saturating_sub(1))
                .take_while(|row| *row >= top)
            {
                let heads = shown.heads(row);
                let lacking: Vec<&str> = beyond
                    .iter()
                    .map(|name| name.as_str())
                    .filter(|name| !heads.iter().any(|(_, text, _)| *text == name.trim()))
                    .collect();
                let least = nearest
                    .as_ref()
                    .map_or(beyond.len(), |(_, held)| held.len());
                if lacking.len() < least {
                    nearest = Some((row, lacking));
                }
            }
            let lacks = nearest.map_or_else(String::new, |(row, lacking)| {
                format!(": row {row} lacks {}", lacking.join(", "))
            });
            let uses = match used.max(self.reach) {
                0 | 1 => "column A only".to_owned(),
                last => format!("columns A to {}", excel::column_name(last)?),
            };
            return Err(refuse(format!(
                "no row above the new rows, which start at row {at}, holds every heading of --values ({}){lacks}; the sheet uses {uses}. Key the new row by those headings exactly as the sheet writes them, or by the letters of the columns the sheet uses",
                beyond
                    .iter()
                    .map(|name| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        // Keys that read as letters throughout: the headings of the table
        // tell whether they are meant as such.
        let by_letters = row.is_none();
        let row = row.or_else(|| {
            let named: BTreeSet<u32> = letters.values().copied().filter(|c| *c <= used).collect();
            Self::heading_row(shown, (top, at), &named)
        });
        let heads = row.map(|row| shown.heads(row)).unwrap_or_default();
        let mut columns = BTreeMap::new();
        let mut elsewhere = vec![];
        let mut repeated = false;
        for name in names {
            let mut found = heads
                .iter()
                .filter(|(_, text, _)| *text == name.trim())
                .map(|(column, _, _)| *column);
            let letter = letters.get(name).copied();
            let heading = found.next();
            let again = found.next().is_some();
            if again && !by_letters {
                return Err(refuse(format!(
                    "row {} holds the heading {name} in more than one column; key the new row by column letters (A, B, ...)",
                    row.unwrap_or(0)
                )));
            }
            if by_letters && let (Some(heading), Some(letter)) = (heading, letter) {
                if heading != letter {
                    elsewhere.push((name, letter, heading));
                    repeated |= again;
                }
                columns.insert(name.clone(), (letter, false));
                continue;
            }
            if let Some(column) = heading {
                columns.insert(name.clone(), (column, true));
                continue;
            }
            // A sheet holding nothing takes a table anywhere.
            let Some(column) = letter.filter(|column| used == 0 || *column <= used.max(self.reach))
            else {
                let column = letter.map_or(Ok(name.clone()), excel::column_name)?;
                return Err(refuse(format!(
                    "{} no heading {name}, and the sheet uses no column {column} (the last is {}); key the new row by the headings exactly as the sheet writes them, or by the letters of columns the sheet uses{}",
                    match row {
                        Some(row) => format!("row {row} holds"),
                        None => "the rows above the new ones hold".to_owned(),
                    },
                    excel::column_name(used.max(self.reach).max(1))?,
                    // A page of text has no cells past those of its tables.
                    if self.tables.is_some() {
                        ""
                    } else {
                        ". A value past them is written once the rows are in, with documents values at the address the sheet shows then"
                    },
                )));
            };
            columns.insert(name.clone(), (column, false));
        }
        // A heading merged down reaches the rows of its merge.
        let with_rows = |columns: BTreeMap<String, (u32, bool)>| -> KeyedColumns {
            let named: BTreeSet<u32> = columns
                .values()
                .filter(|(_, heading)| *heading)
                .map(|(column, _)| *column)
                .collect();
            let bottom = row
                .filter(|_| !named.is_empty())
                .map(|row| Self::merged_to(&self.merged_down(), row, &named));
            (columns, bottom)
        };
        if elsewhere.is_empty() {
            return Ok(with_rows(columns));
        }
        if repeated || elsewhere.len() < names.len() {
            let (name, letter, heading) = elsewhere[0];
            return Err(refuse(format!(
                "{name} is the letters of column {} and the heading in row {} of column {}; key every column by its heading, and write one that has none with documents values once the rows are in",
                excel::column_name(letter)?,
                row.unwrap_or(0),
                excel::column_name(heading)?,
            )));
        }
        Ok(with_rows(
            elsewhere
                .into_iter()
                .map(|(name, _, heading)| (name.clone(), (heading, true)))
                .collect(),
        ))
    }

    /// The last row the cells of the row `row` in `columns` are merged down
    /// to by the merges `merged` ([`Self::merged_down`]): `row` where none is.
    fn merged_to(
        merged: &BTreeMap<u32, Vec<(u32, u32)>>,
        row: u32,
        columns: &BTreeSet<u32>,
    ) -> u32 {
        columns
            .iter()
            .filter_map(|column| merged.get(column))
            .flatten()
            .filter(|(first, _)| *first == row)
            .map(|(_, last)| *last)
            .max()
            .unwrap_or(row)
    }

    /// The heading row of the table rows inserted at `at` go in, as `shown`
    /// shows it: of the rows above `at` up to an empty row, the first that
    /// holds something in every column of `written` and no number but years.
    /// A row of one cell on a sheet of several columns is the title of the
    /// table, and one with years over a longer row of texts a line of it.
    /// None stands above the row `top` ([`Self::table_top`]).
    fn heading_row(
        shown: &Shown<'_>,
        (top, at): (u32, u32),
        written: &BTreeSet<u32>,
    ) -> Option<u32> {
        let mut first = at;
        for row in shown.rows_up(at.saturating_sub(1)) {
            if row + 1 != first || row < top {
                break;
            }
            first = row;
        }
        let several = shown.last.1 > 1;
        // Whether a row may be the heading: with how many cells, and how
        // many of them years.
        let heading = |row: u32| -> Option<(usize, usize)> {
            let mut held = BTreeSet::new();
            let mut years = 0;
            for (column, value) in shown.row(row) {
                match (value.as_f64(), value.as_str()) {
                    (Some(number), _) if YEARS.contains(&number) => years += 1,
                    (Some(_), _) => return None,
                    (None, None | Some("")) => continue,
                    (None, Some(_)) => {}
                }
                held.insert(column);
            }
            let titled = several && held.len() < 2;
            (!titled && written.is_subset(&held)).then_some((held.len(), years))
        };
        for row in first..at {
            match heading(row) {
                None => {}
                Some((cells, years))
                    if years > 0
                        && row + 1 < at
                        && heading(row + 1)
                            .is_some_and(|(below, years)| years == 0 && below > cells) =>
                {
                    return Some(row + 1);
                }
                Some(_) => return Some(row),
            }
        }
        None
    }

    /// The headings of the table rows inserted at `at` go in, by column as
    /// `shown` shows them: those of its [`Self::heading_row`], and the rows
    /// under it holding nothing in the columns of `written` add their texts
    /// when they are of the heading: one of those columns is merged down to
    /// them (`merged`), or they name a column it leaves out (the second row
    /// of a heading over two rows). None when no row is such a heading.
    fn headings_over(
        shown: &Shown<'_>,
        merged: &BTreeMap<u32, Vec<(u32, u32)>>,
        (top, at): (u32, u32),
        written: &BTreeSet<u32>,
    ) -> Option<BTreeMap<u32, String>> {
        let top = Self::heading_row(shown, (top, at), written)?;
        let bottom = Self::merged_to(merged, top, written);
        let mut headings: BTreeMap<u32, String> = BTreeMap::new();
        for row in top..at {
            // A further row of the heading divides a heading spread over
            // columns: it names a column that has none. A record does not.
            if row != top
                && (shown.row(row).any(|(column, _)| written.contains(&column))
                    || row > bottom
                        && shown
                            .texts(row)
                            .iter()
                            .all(|(column, _)| headings.contains_key(column)))
            {
                break;
            }
            for (column, text, head) in shown.heads(row) {
                if row != top && head != Head::Text {
                    continue;
                }
                headings
                    .entry(column)
                    .and_modify(|heading| {
                        heading.push_str(" / ");
                        heading.push_str(&text);
                    })
                    .or_insert_with(|| text.into_owned());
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
pub(crate) fn date_serial(text: &str, date1904: bool) -> Option<i64> {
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

/// Whether `text` is written as a date or a time, which a cell showing those
/// takes as one.
pub fn typed_date(text: &str) -> bool {
    Moment::of(text).is_some()
}

/// The seconds of a day.
const DAY: u32 = 86_400;

/// A date, a time or a date with a time written as text, as Excel takes one
/// typed into a cell: `2026/1/2`, `2026-01-02`, `2026年1月2日`, `9:30`,
/// `9:30:15`, `2026/1/2 9:30`, or hours past a day, `25:30`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Moment {
    /// The date written `YYYY/M/D`.
    date: Option<String>,
    /// The seconds of the day, or of the hours written without a date.
    seconds: Option<u32>,
}

impl Moment {
    pub(super) fn of(text: &str) -> Option<Self> {
        let text = text.trim();
        let (date, time) = match text.split_once(char::is_whitespace) {
            Some((date, time)) => (Some(date), Some(time.trim_start())),
            None if text.contains(':') => (None, Some(text)),
            None => (Some(text), None),
        };
        let date = match date {
            Some(date) => {
                let written = date
                    .strip_suffix('日')
                    .map(|date| date.replacen(['年', '月'], "/", 2));
                let date = written.unwrap_or_else(|| date.replace('-', "/"));
                date_serial(&date, false)?;
                Some(date)
            }
            None => None,
        };
        let seconds = match time {
            Some(time) => {
                let parts: Vec<&str> = time.split(':').collect();
                // Excel takes at most 9999 hours.
                if !(2..=3).contains(&parts.len())
                    || !(1..=4).contains(&parts[0].len())
                    || parts[1..].iter().any(|part| part.len() != 2)
                    || !parts.concat().bytes().all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                let number = |at: usize| parts.get(at).map_or(Some(0), |p| p.parse::<u32>().ok());
                let (hours, minutes, seconds) = (number(0)?, number(1)?, number(2)?);
                if hours > 23 && date.is_some() || minutes > 59 || seconds > 59 {
                    return None;
                }
                Some(hours * 3600 + minutes * 60 + seconds)
            }
            None => None,
        };
        Some(Self { date, seconds })
    }

    /// Excel's serial number for it: whole days, and the time as the part of
    /// a day.
    pub(super) fn serial(&self, date1904: bool) -> Option<Value> {
        let days = match &self.date {
            Some(date) => date_serial(date, date1904)?,
            None => 0,
        };
        Some(match self.seconds {
            Some(seconds) if seconds > 0 => {
                json!(days as f64 + f64::from(seconds) / f64::from(DAY))
            }
            _ => json!(days),
        })
    }

    /// Whether a cell of the number format `format` shows it as one.
    pub(super) fn fits(&self, format: &str) -> bool {
        if self.date.is_some() {
            date_format(format)
        } else if self.within_day() {
            time_format(format)
        } else {
            // h:mm shows 25:30 as 1:30, [h]:mm as it is.
            elapsed_format(format)
        }
    }

    /// Whether its time is one of a day.
    pub(super) fn within_day(&self) -> bool {
        self.seconds.is_none_or(|seconds| seconds < DAY)
    }

    pub(super) fn has_date(&self) -> bool {
        self.date.is_some()
    }

    /// The formula giving it, in whichever system the workbook counts days.
    pub(super) fn formula(&self) -> String {
        let mut formula = self
            .date
            .as_ref()
            .map(|date| {
                let parts: Vec<String> = date
                    .split('/')
                    .map(|part| part.trim_start_matches('0').to_owned())
                    .collect();
                format!("DATE({})", parts.join(","))
            })
            .unwrap_or_default();
        if let Some(seconds) = self.seconds {
            if seconds >= DAY {
                formula = (seconds / DAY).to_string();
            }
            if !formula.is_empty() {
                formula.push('+');
            }
            formula.push_str(&format!(
                "TIME({},{},{})",
                seconds % DAY / 3600,
                seconds / 60 % 60,
                seconds % 60
            ));
        }
        formula
    }
}

/// The codes of an Excel number format outside quoted text and escapes, in
/// lower case, and those of its bracketed sections.
fn format_codes(format: &str) -> (String, String) {
    let (mut plain, mut bracketed) = (String::new(), String::new());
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
                bracketed.push('[');
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                    bracketed.push(c.to_ascii_lowercase());
                }
            }
            '\\' => {
                chars.next();
            }
            c => plain.push(c.to_ascii_lowercase()),
        }
    }
    (plain, bracketed)
}

/// Whether an Excel number format shows a date: a day or year code outside
/// quoted text, escapes and bracketed sections.
pub(super) fn date_format(format: &str) -> bool {
    let (plain, _) = format_codes(format);
    plain.contains('y') || plain.contains('d')
}

/// The type of `value`, named as that of an original cell is.
fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        _ => "null",
    }
}

/// Whether an Excel number format shows a time: an hour or second code
/// outside quoted text and escapes, or elapsed hours, minutes or seconds.
fn time_format(format: &str) -> bool {
    let (plain, _) = format_codes(format);
    elapsed_format(format) || plain != "general" && (plain.contains('h') || plain.contains('s'))
}

/// Whether an Excel number format shows elapsed hours, minutes or seconds,
/// `[h]:mm`.
fn elapsed_format(format: &str) -> bool {
    let (_, bracketed) = format_codes(format);
    bracketed.split('[').any(|section| {
        ["h", "m", "s"]
            .iter()
            .any(|code| section.starts_with(code) && section.trim_start_matches(*code).is_empty())
    })
}

/// The value converted to the type of the reference cell of its column, so a
/// number typed into a text column stays text and a date lands as a date. A
/// reference cell of the original shows its value by the number format `given`
/// to it since, if any.
fn converted(
    value: &Value,
    reference: Option<Reference<'_>>,
    given: Option<&str>,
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
    let (kind, format, row) = match reference {
        None => return Ok(value.clone()),
        Some(Reference::Original(cell, row)) => (
            cell.kind().as_str(),
            given.unwrap_or(cell.number_format()),
            format!("r{row}"),
        ),
        // The number format of the new cell tells whether it takes a date.
        Some(Reference::Recorded("number", _)) if value.as_str().and_then(Moment::of).is_some() => {
            return Ok(value.clone());
        }
        Some(Reference::Recorded(kind, row)) => (kind, "General", row.to_string()),
    };
    let mismatch = |expected: &str| type_mismatch(place, value, expected, &row);
    Ok(match (kind, value) {
        ("string", Value::String(_)) | ("number", Value::Number(_)) => value.clone(),
        ("boolean", Value::Bool(_)) => value.clone(),
        ("string", Value::Number(number)) => json!(number.to_string()),
        ("string", Value::Bool(_)) => return Err(mismatch("text")),
        ("number", Value::String(text)) => {
            if let Some(serial) = Moment::of(text)
                .filter(|moment| moment.fits(format))
                .and_then(|moment| moment.serial(date1904))
            {
                serial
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
            } else if date_format(format) {
                return Err(mismatch("date (write YYYY/MM/DD)"));
            } else if time_format(format) {
                return Err(mismatch("time (write HH:MM)"));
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

/// Refuses `value` for `place`, whose column holds `expected` values in `row`.
fn type_mismatch(place: &str, value: &Value, expected: &str, row: &str) -> anyhow::Error {
    rejection(
        "value_type_mismatch",
        format!(
            "{place}: {value} does not fit the {expected} values of row {row} in the same column"
        ),
    )
}

/// Whether the rows the insertion `operation` of a text document adds copy
/// characters given fonts of their own in the content `page`: those of the row
/// it takes its format from, or, where it takes that of the row beside it
/// (`by_default`) and an operation of `recorded` inserted that one, of the row
/// that one was like when it was.
fn copies_character_fonts(
    operation: &Value,
    recorded: &[Value],
    sheet: &Sheet<'_>,
    page: &elements::GridPage,
    by_default: bool,
) -> Result<bool> {
    if operation["kind"] != "insert_rows" {
        return Ok(false);
    }
    let at = u32::try_from(
        operation["at"]
            .as_u64()
            .context("insertion without a row")?,
    )?;
    if by_default
        && let Anchor::Inserted { id, .. } =
            sheet.parse(&sheet.key_at(at.max(2) - 1, true)?, true)?
    {
        return Ok(recorded
            .iter()
            .any(|earlier| earlier["id"] == id && earlier["character_fonts"] == true));
    }
    let Some(row) = operation["style_from"].as_u64() else {
        return Ok(false);
    };
    let row = format!("r{row}");
    Ok(page.values.iter().any(|value| {
        *value.row == *row
            && value.font.is_some_and(|font| {
                page.font_table[font as usize]["ranges"]
                    .as_array()
                    .is_some_and(|ranges| !ranges.is_empty())
            })
    }))
}

/// Whether `error` refuses a row, a column or the key of a value.
fn names_no_place(error: &anyhow::Error) -> bool {
    let refusal = error.downcast_ref::<Rejection>();
    refusal.is_some_and(|Rejection(refusal)| {
        ["invalid_position", "invalid_values"].contains(&refusal["code"].as_str().unwrap_or(""))
    })
}

/// A content value to add: the row key, the column key and the value.
type Addition<T = Value> = (String, String, T);

/// A text that reads as a date or a time, which the number format of its cell
/// tells the type of.
struct Undated {
    /// Its place in the additions of the plan.
    index: usize,
    /// The cell of the original, by column and row, the new one takes its
    /// format of, or the number format an operation gave the cell it is like.
    like: Result<(u32, u32), String>,
    /// The name of its own cell.
    place: String,
    /// The row of the number recorded nearest above, which a text that is no
    /// date there does not fit.
    number: Option<u32>,
}

struct Plan {
    operation: Value,
    additions: Vec<Addition>,
    /// The additions whose text reads as a date or a time where no value of
    /// the column tells their type.
    undated: Vec<Undated>,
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

/// How an edit of rows or columns is made as part of another command.
#[derive(Clone, Copy, Default)]
pub(super) struct PartOf {
    /// The command found the columns and the style rows itself: the keys of
    /// the values of new rows are the letters of columns and no headings, and
    /// a style row may be one deleted since.
    pub(super) lettered: bool,
    /// The command writes its edits together to a scratch copy after this
    /// one, which then writes none itself.
    pub(super) tried_after: bool,
    /// The rows inserted take the format of no row, as the empty rows of the
    /// sheet have none.
    pub(super) plain: bool,
    /// The last row the headings of the table the rows go in are on, as the
    /// sheet shows it: what they and the rows above hold tells no type of the
    /// table's values.
    pub(super) headings: Option<u32>,
}

/// What the formulas given may name.
struct FormulasOf {
    /// Whether one may reach outside the workbook.
    outside: bool,
    /// The sheets of the workbook.
    sheets: excel::SheetNames,
}

impl Plan {
    /// Makes the dates and times of the additions no value tells the type of
    /// (`undated`) numbers, where the cell of the original they take their
    /// format of, on `sheet` of the workbook at `source`, shows such.
    fn date_by_format(&mut self, source: &Path, sheet: &str, date1904: bool) -> Result<()> {
        let undated: Vec<(Undated, Moment)> = std::mem::take(&mut self.undated)
            .into_iter()
            .filter_map(|undated| {
                let moment = Moment::of(self.additions[undated.index].2.as_str()?)?;
                Some((undated, moment))
            })
            .collect();
        if undated.is_empty() {
            return Ok(());
        }
        let places: Vec<(&str, (u32, u32))> = undated
            .iter()
            .filter_map(|(u, _)| Some((sheet, *u.like.as_ref().ok()?)))
            .collect();
        let mut formats = if places.is_empty() {
            vec![]
        } else {
            let parts = excel::Workbook::parts_of(&crate::data::read_original(source)?)?;
            excel::number_formats_at(&parts, &places)?
        }
        .into_iter();
        for (undated, moment) in &undated {
            let Undated { index, place, .. } = undated;
            let format = match &undated.like {
                Ok(_) => formats.next().flatten(),
                Err(given) => Some(given.clone()),
            };
            let value = &mut self.additions[*index].2;
            let Some(serial) = format
                .filter(|format| moment.fits(format))
                .and_then(|_| moment.serial(date1904))
            else {
                if let Some(row) = undated.number {
                    return Err(type_mismatch(place, value, "number", &row.to_string()));
                }
                continue;
            };
            self.conversions
                .push(json!({"key":place,"from":value,"to":serial}));
            *value = serial;
        }
        Ok(())
    }
}

impl Store {
    /// Inserts or deletes rows or columns of an adopted document, or of the
    /// proposal of `id`, recording the operation and its content together.
    pub fn edit_sheet(&self, id: &str, proposal: bool, edit: &SheetEdit) -> Result<Value> {
        self.edit_sheet_as(id, proposal, edit, PartOf::default())
    }

    /// [`Store::edit_sheet`] as `part` of another command.
    pub(super) fn edit_sheet_as(
        &self,
        id: &str,
        proposal: bool,
        edit: &SheetEdit,
        part: PartOf,
    ) -> Result<Value> {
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
        let dir = self.structure_dir(id, proposal)?;
        // The layout the inspection loads is kept: the edit reads it and
        // changes a copy of it. So is the page of the sheet, which it edits.
        let keep = inspection::Keep {
            layout: true,
            pages: &[edit.sheet.as_str()],
            ..Default::default()
        };
        let (mut inspected, mut kept) = self
            .inspect_layout(&dir, false, &Planned::new(), &keep)
            .map_err(fails_check)?;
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
            let recorded = &inspected.mappings["operations"];
            return Err(sheet_not_found(&edit.sheet, sheets, recorded));
        };
        self.ensure_editable(&inspected)?;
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
            if let Some(id) = &edit.id
                && repeated.is_none()
                && history.iter().any(|o| o["id"] == *id)
            {
                return Err(applied_id(id));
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
        let page_id = identity::page_id(&sheets[index].fields, index);
        let page_name = inspected
            .page_files
            .get(&page_id)
            .cloned()
            .context("the sheet has no content page")?;
        let page = match kept.pages.remove(&page_id) {
            Some(page) => page,
            None => self.read_content_grid_with(&dir, &page_name, extraction, &current_layout)?,
        };
        let shown = Shown::new(
            &page,
            &current_layout,
            &page_id,
            repeated.map(|_| (edit.sheet.as_str(), prior.as_slice())),
        )?;
        let rows = edit.axis == Axis::Rows;
        let again = repeated
            .and_then(|index| u32::try_from(recorded[index]["at"].as_u64()?).ok())
            .filter(|&at| {
                let after = matches!(
                    &edit.kind,
                    EditKind::Insert {
                        position: Position::After(_),
                        ..
                    }
                );
                at >= shown.last_kept(&cells, rows) + u32::from(after)
            });
        let (held, used, (recorded_there, sized)) = if laid_out {
            let held = held_extent(&Value::Null, &cells)?;
            (held, held, ((0, 0), (0, 0)))
        } else {
            let fields = &sheets[index].fields;
            let held = held_extent(fields, &cells)?;
            (
                held,
                used_extent(fields, held)?,
                recorded_extent(prior_values, sheets, &edit.sheet)?,
            )
        };
        let extent = (
            extent_after(&edit.sheet, used.0, &prior, true).max(recorded_there.0.max(sized.0)),
            extent_after(&edit.sheet, used.1, &prior, false).max(recorded_there.1.max(sized.1)),
        );
        let own_merges = merges(&sheets[index].fields)?;
        // The merges recorded formats and copies make count as the original's,
        // on the rows of the original they are on.
        let formats =
            excel::parse_merge_operations(array(&inspected.mappings["operations"])?, sheets)?;
        let row_merges = if formats.iter().any(|format| format.sheet == edit.sheet) {
            let now = excel::WrittenMerges::new(&sheets[index].fields, &prior, &formats, true)?;
            let mut held = vec![];
            for merge in merges(&json!({"merges":now.into_value()}))? {
                let row = |row| -> Result<Option<u32>> {
                    let key = excel::line_key(&edit.sheet, row, &prior, true)?;
                    Ok(excel::original_line(&key, true))
                };
                if let (Some(first), Some(last)) = (row(merge.rows.0)?, row(merge.rows.1)?) {
                    held.push(Merge {
                        rows: (first, last),
                        ..merge
                    });
                }
            }
            held
        } else {
            match excel::merges_on_rows(&sheets[index].fields, &prior)? {
                Some(ranges) => merges(&json!({"merges":ranges}))?,
                None => own_merges.clone(),
            }
        };
        let given = excel::parse_format_operations(prior_values, sheets)?;
        let mut sheet = Sheet {
            name: &edit.sheet,
            page: page_id,
            operations: &prior,
            cells,
            row_merges,
            merges: own_merges,
            last_value: shown.last,
            again,
            extent,
            reach: extent_after(&edit.sheet, held.1, &prior, false).max(recorded_there.1),
            tables: laid_out.then(|| table_rows(&sheets[index])),
            number_formats: (!laid_out && !given.is_empty())
                .then(|| excel::NumberFormats::new(&prior, &given))
                .transpose()?,
        };
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        // The original is opened only once the content the inspection read is
        // let go (below); whether it has VBA is read from its parts' names.
        if edit.vba_unchanged {
            ensure_vba(&self.root, &inspected)?;
        }
        // As the extraction records it of the original, which is current.
        let date1904 = extraction["date1904"] == true;
        let formulas_of = FormulasOf {
            outside: self.external_references()? == crate::project::ExternalReferences::Allow,
            sheets: super::object_edit::sheet_names(&inspected),
        };
        let planned = |sheet: &Sheet<'_>| {
            let as_part = (op_id.as_str(), part);
            plan(
                sheet,
                &shown,
                edit,
                as_part,
                &formulas_of,
                date1904,
                laid_out,
            )
        };
        let mut plan = match planned(&sheet) {
            // The extraction tells nothing of cells that have a format alone,
            // and of sizes only beside drawings: the original is read for them
            // before a place is told unused.
            Err(error) if !laid_out && names_no_place(&error) => {
                let (formatted, sized) =
                    excel::formatted_extent(&crate::data::read_original(&source)?, &edit.sheet)?;
                let columns = extent_after(&edit.sheet, formatted.1, &prior, false);
                let extent = (
                    extent_after(&edit.sheet, formatted.0.max(sized.0), &prior, true),
                    extent_after(&edit.sheet, formatted.1.max(sized.1), &prior, false),
                );
                let extent = (sheet.extent.0.max(extent.0), sheet.extent.1.max(extent.1));
                if extent == sheet.extent && columns <= sheet.reach {
                    return Err(error);
                }
                sheet.extent = extent;
                sheet.reach = sheet.reach.max(columns);
                planned(&sheet)?
            }
            plan => plan?,
        };
        plan.date_by_format(&source, &edit.sheet, date1904)?;
        if laid_out && plan.operation.get("style_rows").is_some() {
            return Err(rejection(
                "unsupported_format",
                "style rows taken in turn apply to Excel worksheets; a Word or PowerPoint row takes the format of one row",
            ));
        }

        // Fonts are written before rows are copied: the operation tells
        // whether characters of the row had theirs when it was recorded.
        let fonted = match repeated {
            Some(index) => recorded[index]["character_fonts"] == true,
            None => {
                let by_default = !matches!(
                    &edit.kind,
                    EditKind::Insert {
                        style_from: Some(_),
                        ..
                    }
                );
                laid_out
                    && copies_character_fonts(
                        &plan.operation,
                        &recorded,
                        &sheet,
                        &page,
                        by_default,
                    )?
            }
        };
        if fonted {
            plan.operation["character_fonts"] = json!(true);
        }

        // Inspection already resolved page IDs to files. Only read pages this
        // operation may change or needs for its preview.
        let mut pages = BTreeMap::new();
        pages.insert(page_name.clone(), page);
        let mut new_values = prior_values.to_vec();
        new_values.push(plan.operation.clone());
        let operations = excel::parse_operations(&new_values, sheets)?;
        excel::ensure_pending_ranges_kept(&new_values, &operations)
            .map_err(|error| rejection("structural_edit_unsupported", format!("{error:#}")))?;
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
                .filter(|gone| gone.block == "table-1")
                .map(|gone| elements::cell_id(&gone.row, &gone.column))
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
        // The deleted values, taken out of the page together; those the
        // original does not hold are kept with the operation.
        let mut kept = vec![];
        if !deleted.is_empty() {
            let page = pages.get_mut(&page_name).context("content page missing")?;
            ensure!(
                deleted
                    .iter()
                    .all(|gone| page.titles.contains_key(&gone.block)),
                "content rows missing"
            );
            let held = (sheet.page.as_str(), current_layout.sheet(&sheet.page)?);
            kept = super::deleted_values::beyond_original(
                &page.font_table,
                held,
                &sheets[index],
                (&recorded, &prior),
                deleted.iter().filter_map(|gone| {
                    let value = page.get(&gone.block, &gone.row, &gone.column)?;
                    Some((value, gone.cell.as_deref()))
                }),
            )?;
            page.remove_all(
                &deleted
                    .iter()
                    .map(|gone| (&*gone.block, &*gone.row, &*gone.column))
                    .collect(),
            );
            changed.insert(page_name.clone());
        }
        if !plan.additions.is_empty() {
            let page = pages.get_mut(&page_name).unwrap();
            if !page.titles.contains_key("table-1")
                && (!laid_out || parser.contains(";word-blocks/"))
            {
                // The first values of an empty worksheet or Word page.
                page.titles.insert("table-1".into(), json!("本文"));
            }
            if !page.titles.contains_key("table-1") {
                return Err(rejection(
                    "invalid_values",
                    format!(
                        "{} holds no text a new row could be like; add its first text in the original and import it again",
                        edit.sheet
                    ),
                ));
            }
            page.set_all("table-1", plan.additions.iter().cloned());
            changed.insert(page_name.clone());
        }
        let parted = |error: anyhow::Error| match edit.kind {
            EditKind::Move { .. } => rejection(
                "structural_edit_unsupported",
                format!(
                    "the move would part merged cells or drawings of the sheet, which a move of columns does not carry; move the columns in Excel and import the original again ({error:#})"
                ),
            ),
            _ => error,
        };
        // Values a merge grown by the insertion would hide.
        let merging = excel::parse_merge_operations(&new_values, sheets)?;
        let merges = excel::WrittenMerges::new(&sheets[index].fields, &operations, &merging, false)
            .map_err(parted)?
            .into_value();
        let merges = Merges::new(&merges)?;
        // A cell the merges copied or grown hide is none to write into.
        for (row, empty) in &mut plan.left_empty {
            let Some(row) = excel::key_position(&edit.sheet, row, &operations, true) else {
                continue;
            };
            if let Some(empty) = empty.as_object_mut() {
                empty.retain(|column, _| {
                    merges
                        .ensure_not_hidden(&edit.sheet, &format!("{column}{row}"))
                        .is_ok()
                });
            }
        }
        plan.left_empty
            .retain(|_, empty| empty.as_object().is_none_or(|e| !e.is_empty()));
        for (row, column, _) in &plan.additions {
            let (axis_key, offset_key) = match edit.axis {
                Axis::Rows => (row, column),
                Axis::Columns => (column, row),
            };
            let offset = axis_key
                .rsplit_once('-')
                .and_then(|(_, n)| n.parse::<u32>().ok())
                .context("inserted key")?
                - 1;
            let address =
                excel::resolve_insertion(&edit.sheet, &op_id, offset, offset_key, &operations)?;
            if let Err(error) = merges.ensure_not_hidden(&edit.sheet, &address) {
                return Err(rejection(
                    "merged_non_anchor",
                    format!("{row}/{column}: {error:#}"),
                ));
            }
        }
        // What the new rows of a document of text hold.
        let mut texts = InsertedText::new();
        if edit.axis == Axis::Rows && !identity::is_excel(extraction) {
            for (row, column, value) in &plan.additions {
                let offset = row
                    .rsplit_once('-')
                    .and_then(|(_, n)| n.parse::<u32>().ok())
                    .context("inserted key")?
                    - 1;
                let text = match value {
                    Value::String(text) => text.clone(),
                    value => value.to_string(),
                };
                texts.insert((op_id.clone(), offset, column.clone()), text);
            }
        }
        match &book {
            Some(book) => book.ensure_row_edits_supported(&operations, &new_values, &texts),
            None => Source::ensure_word_row_edits_supported(&source, &operations, &texts),
        }
        .map_err(|error| {
            if let Some(no_cell) = error.downcast_ref::<crate::document_source::NoCell>() {
                return rejection("invalid_values", no_cell.to_string());
            }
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
                (&pages[&page_name], current_layout.sheet(&sheet.page)?),
                &sheets[index].fields,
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
        super::deleted_values::keep(&mut mappings, &op_id, &edit.sheet, kept);

        let mut planned = BTreeMap::new();
        let mut layout = current_layout;
        operated_extraction(extraction, &mappings["operations"])
            .and_then(|operated| identity::arrange(&mut layout, &operated, &operations))
            .map_err(parted)?;
        // A value past the rows and columns the sheet's cells reach gives its
        // row or column the identity it lacks.
        {
            let sheet = layout.sheet_mut(&page_id)?;
            let mut lines = identity::KeyLines::new(sheet);
            let added = plan.additions.iter().map(|(row, column, _)| (row, column));
            let formulas = plan.formulas.iter().map(|(row, column, _)| (row, column));
            for (row, column) in added.chain(formulas) {
                for (axis, key, rows) in [("rows", row, true), ("columns", column, false)] {
                    if lines.get(axis, key).is_none()
                        && let Some(position) =
                            excel::key_position(&edit.sheet, key, &operations, rows)
                    {
                        lines.line(sheet, axis, key, position);
                    }
                }
            }
        }
        // The formulas given to the new cells are formulas of the page.
        if !plan.formulas.is_empty() {
            let rows = identity::key_identities(layout.sheet(&page_id)?, "rows");
            let columns = identity::key_identities(layout.sheet(&page_id)?, "columns");
            let page = pages.get_mut(&page_name).context("content page missing")?;
            let mut cells = vec![];
            for (row, column, _) in &plan.formulas {
                let (Some(row_id), Some(column_id)) = (rows.get(row), columns.get(column)) else {
                    bail!("{row}/{column} has no row or column identity for its formula");
                };
                cells.push((row_id.as_str(), column_id.as_str()));
            }
            identity::add_formulas(&mut layout, &page_id, cells)?;
            // A formula given with the rows or columns inserted names the
            // cells where they are once those are in.
            let keys: Vec<String> = plan
                .formulas
                .iter()
                .map(|(row, column, _)| identity::formula_name(&page_id, row, column))
                .collect();
            identity::frame_formulas(
                &mut layout,
                &page_id,
                keys.iter().map(|key| (key.as_str(), Some(op_id.as_str()))),
            )?;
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
        // A table made of cells is written over the cells the edit leaves.
        let made: Vec<&Value> = prior_values
            .iter()
            .filter(|o| o["kind"] == "make_table" && o["sheet"] == edit.sheet.as_str())
            .collect();
        if !made.is_empty() {
            let texts: BTreeSet<(&str, &str)> = plan
                .additions
                .iter()
                .filter(|(_, _, value)| value.is_string())
                .map(|(row, column, _)| (row.as_str(), column.as_str()))
                .collect();
            let given =
                |row: &str, at: u32| texts.contains(&(row, format!("{op_id}-{at}").as_str()));
            ensure_made_tables_kept(id, array(&mappings["operations"])?, sheets, &given)?;
        }
        let result = if laid_out || part.tried_after {
            self.inspect_with(&dir, false, &planned)
                .map_err(|error| rejection("validation_failed", format!("{error:#}")))?
        } else {
            self.try_operations(&dir, &planned).map_err(|error| {
                match error.downcast_ref::<Rejection>() {
                    // As the formulas of the original are refused.
                    Some(Rejection(refusal))
                        if matches!(edit.kind, EditKind::Move { .. })
                            && refusal["code"] == "writeback_refused" =>
                    {
                        let message = refusal["message"].as_str().unwrap_or_default();
                        rejection("structural_edit_unsupported", message)
                    }
                    _ => beside_made_tables(error, &made),
                }
            })?
        };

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
        // Columns are named by their letters as the sheet shows them.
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
                Axis::Rows => (
                    row,
                    match excel::key_position(&edit.sheet, column, &operations, false) {
                        Some(column) => excel::column_name(column)?,
                        None => column.clone(),
                    },
                ),
                Axis::Columns => (column, row.clone()),
            };
            written.entry(line.clone()).or_default().insert(cell, value);
        }
        if !written.is_empty() {
            report["written"] = json!(written);
        }
        if !plan.conversions.is_empty() {
            report["converted"] = json!(plan.conversions);
        }
        if !plan.warnings.is_empty() {
            // The command taking this operation back, written out to be run.
            let remove = format!(
                "({})",
                suggest("documents operations remove", &[id, &op_id], "")
            );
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
        self.written(id, &dir, result);
        Ok(report)
    }

    /// Replaces the document's directory with a copy holding the planned files.
    pub(super) fn commit(&self, dir: &Path, planned: &Planned, base: &str) -> Result<()> {
        Transaction::run(&self.arp, |changes| {
            let ready = changes.folder()?;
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
            let previous = changes.place();
            changes.last_moves(&[
                (dir.to_owned(), previous, "set the document aside"),
                (ready, dir.to_owned(), "put the edited document in place"),
            ])
        })
    }
}

/// Refuses the last of the operations `values` of the `document` where it
/// takes the headings off a table an operation before it makes of cells, or
/// gives the table a column without a heading: the table could not be
/// written. `given` tells whether the edit gives the row (as the page keys it) a text in the n-th
/// column it inserts.
pub(super) fn ensure_made_tables_kept(
    document: &str,
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
    given: &dyn Fn(&str, u32) -> bool,
) -> Result<()> {
    let operations = excel::parse_operations(values, sheets)?;
    let Some(new) = operations.last() else {
        return Ok(());
    };
    let refused = |message: String| Err(rejection("structural_edit_unsupported", message));
    let mut recorded = 0;
    for value in values {
        if excel::is_structural(value) {
            recorded += 1;
        }
        if value["kind"] != "make_table" || value["sheet"] != new.sheet.as_str() {
            continue;
        }
        let (id, range) = (string(&value["id"])?, string(&value["range"])?);
        let take_back = || suggest("documents operations remove", &[document, id], "");
        let ((left, right), (top, _)) = super::copy_edit::bounds(range)?;
        let before = excel::CoordinateMap::new(&operations[recorded..operations.len() - 1]);
        let mut headings = vec![];
        for column in left..=right {
            let cell = format!("{}{top}", excel::column_name(column)?);
            headings.extend(before.map_point(&new.sheet, &cell)?);
        }
        let last = std::slice::from_ref(new);
        let after = excel::CoordinateMap::new(last);
        let mut kept = false;
        for (column, row) in &headings {
            let cell = format!("{}{row}", excel::column_name(*column)?);
            kept |= after.map_point(&new.sheet, &cell)?.is_some();
        }
        let Some(&(_, row)) = headings.first() else {
            continue;
        };
        if !kept {
            return refused(format!(
                "row {row} holds the headings of the table {id} makes of {range}, and a table has headings; keep that row, or take the table back first ({})",
                take_back()
            ));
        }
        let columns = headings.iter().map(|(column, _)| *column);
        let (first, last) = (columns.clone().min(), columns.max());
        let across = new.band.is_none_or(|(from, to)| from <= row && row <= to);
        if new.insertion()
            && !new.row_operation()
            && across
            && first.is_some_and(|first| first < new.at)
            && last.is_some_and(|last| new.at <= last)
        {
            let own: Vec<excel::StructuralOperation> = operations[..operations.len() - 1]
                .iter()
                .filter(|operation| operation.sheet == new.sheet)
                .cloned()
                .collect();
            let key = excel::axis_key(row, &own, true)?;
            if (1..=new.count).all(|at| given(&key, at)) {
                continue;
            }
            return refused(if new.band.is_none() {
                format!(
                    "the columns go into the table {id} makes of {range}, whose columns each have a heading in row {row}; give each its heading with --values, such as [{{\"{row}\": \"<heading>\"}}]"
                )
            } else {
                format!(
                    "the cells go into the table {id} makes of {range}, whose columns each have a heading in row {row}, and get none; take the table back first ({}), insert them, give them headings and make the table again (documents tables convert)",
                    take_back()
                )
            });
        }
    }
    Ok(())
}

/// The refusal `error` of the trial write of an edit of rows, columns or
/// cells on a sheet with the tables `made`, naming those.
pub(super) fn beside_made_tables(error: anyhow::Error, made: &[&Value]) -> anyhow::Error {
    if made.is_empty() {
        return error;
    }
    let Some(Rejection(payload)) = error.downcast_ref::<Rejection>() else {
        return error;
    };
    if payload["code"] != "writeback_refused" {
        return error;
    }
    let tables: Vec<String> = made
        .iter()
        .map(|table| {
            format!(
                "{} makes a table of {}",
                table["id"].as_str().unwrap_or_default(),
                table["range"].as_str().unwrap_or_default()
            )
        })
        .collect();
    rejection(
        "structural_edit_unsupported",
        format!(
            "{}. On this sheet {}: where the edit takes part of a table away, take the table back first (documents operations remove)",
            payload["message"].as_str().unwrap_or_default(),
            tables.join(", ")
        ),
    )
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
    shown: &Shown<'_>,
    edit: &SheetEdit,
    (id, part): (&str, PartOf),
    formulas_of: &FormulasOf,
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
    let mut undated = vec![];
    let mut formulas = vec![];
    let mut conversions = vec![];
    let mut warnings = vec![];
    let mut left_empty = serde_json::Map::new();
    let mut style_chosen = None;
    ensure!(
        !crate::data::blank(&edit.reason),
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
            sheet.within(at, false, "")?;
            let (anchor, after) = match position {
                Position::After(s) => (s, true),
                Position::Before(s) => (s, false),
            };
            let destination = sheet.target(anchor, false)? + u32::from(after);
            let last = sheet.last(false);
            let outside = || {
                let last = excel::column_name(last).unwrap_or_default();
                rejection(
                    "invalid_position",
                    format!(
                        "columns are moved among those the sheet uses, A to {last}; name columns up to {last}"
                    ),
                )
            };
            let source_end = at
                .checked_add(*count)
                .filter(|end| *end <= last + 1)
                .ok_or_else(outside)?;
            ensure!(
                destination < at || destination > source_end,
                rejection(
                    "invalid_position",
                    "the columns go to a place among themselves or where they are; name a column outside them"
                )
            );
            let to = if destination > at {
                destination - count
            } else {
                destination
            };
            ensure!(
                at.checked_add(count - 1).is_some_and(|end| end <= last)
                    && to.checked_add(count - 1).is_some_and(|end| end <= last),
                outside()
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
            let at = sheet.insertion(spec, after, rows)?;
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
                        Ok(Anchor::Original(row)) if part.lettered => Ok(row),
                        Ok(anchor @ Anchor::Original(row)) => {
                            sheet.within(sheet.place(&anchor, true)?, true, "")?;
                            Ok(row)
                        }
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
                    (Some(format!("r{first}")), last - first + 1)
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
                        Anchor::Original(row) if part.lettered => (Some(row), true),
                        anchor @ Anchor::Original(row) => {
                            sheet.within(sheet.place(&anchor, true)?, true, "")?;
                            (Some(row), true)
                        }
                        _ => {
                            return Err(rejection(
                                "invalid_position",
                                "--style-from names a row of the original sheet (15 or r15)",
                            ));
                        }
                    },
                    None if part.plain => (None, false),
                    None => {
                        let (style, merges, above) = sheet.default_style(at, laid_out)?;
                        if above {
                            operation["style_above"] = json!(true);
                        }
                        (style, merges)
                    }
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
                    .row_merges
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
                for merge in &sheet.row_merges {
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
            // The columns the keys of new rows name.
            let keys: BTreeSet<String> = values
                .iter()
                .filter_map(Value::as_object)
                .flat_map(|item| item.keys().cloned())
                .collect();
            let (columns, headings) = if !rows {
                Default::default()
            } else if part.lettered {
                let columns = keys
                    .into_iter()
                    .map(|key| Ok((key.clone(), (excel::column_number(&key)?, false))))
                    .collect::<Result<_>>()?;
                (columns, None)
            } else {
                sheet.key_columns(shown, &keys, at)?
            };
            // The headings tell no type of the values under them.
            let headings = headings.max(part.headings);
            let original_headings = headings.map_or(0, |last| sheet.original_above(last));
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
                let records = sheet.records((top, bottom), &values, &columns)?;
                if let (false, Some(size), Some((from, to))) =
                    (records.repeated, records.size, records.like)
                {
                    let like = sheet.rows_now(from, to);
                    style = Some(from);
                    style_rows = to - from + 1;
                    cut = None;
                    operation["style_from"] = json!(from);
                    if let Some(fields) = operation.as_object_mut() {
                        fields.remove("style_above");
                    }
                    match operation.as_object_mut() {
                        Some(fields) if style_rows == 1 => {
                            fields.remove("style_rows");
                        }
                        _ => operation["style_rows"] = json!(style_rows),
                    }
                    let holds = sheet
                        .row_merges
                        .iter()
                        .any(|merge| from <= merge.rows.0 && merge.rows.1 <= to);
                    match operation.as_object_mut() {
                        Some(fields) if *no_merges || !holds => {
                            fields.remove("merges");
                        }
                        _ => operation["merges"] = json!(true),
                    }
                    style_chosen = Some(format!(
                        "row {} next to the new rows cuts the record laid out over rows {}; the values make {} record(s) of {size} row(s), so the new rows take the formats and merges of rows {like}, a record of {size} row(s). Give --style-from to take other rows",
                        sheet.row_now(first),
                        sheet.rows_now(top, bottom),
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
                    let records = sheet.records((first, last), &values, &columns)?;
                    if !records.letters.is_empty() {
                        match (records.size, records.like) {
                            (Some(size), Some((from, to))) => {
                                let style = sheet.rows_now(from, to);
                                message.push_str(&format!(
                                    ": the values make {} record(s) of {size} row(s) (a row writing none of the columns the record merges down, {}, continues the record above it), laid out like rows {style}; give --style-from {style} rather than adding empty rows",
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
                } = sheet.records((top, bottom), &values, &columns)?;
                let mut warning = format!(
                    "the style rows {} cut merges down rows {}, a record laid out over {rows} rows; the new rows get neither those merges nor the formats of the record's other rows. Take this operation back (documents operations remove) and insert again",
                    sheet.rows_now(first, last),
                    sheet.rows_now(top, bottom),
                );
                if repeated {
                    warning.push_str(&format!(
                        ": rows of --values write the same values in the columns the record merges down ({letters}), one record on several rows; write them once, in the record's first item, and leave them out of its other items. So written"
                    ));
                }
                match (size, like) {
                    (Some(size), Some((from, to))) => {
                        let style = sheet.rows_now(from, to);
                        warning.push_str(&format!(
                            "{}the values make {} record(s) of {size} row(s) (a row writing none of the columns the record merges down, {letters}, continues the record above it), laid out like rows {style}; give --style-from {style}",
                            if repeated { ", " } else { ": " },
                            sizes.len(),
                        ));
                    }
                    _ => warning.push_str(&format!(
                        " with --style-from of the rows of a record laid out as the new one is, as --style-from {} for a record of {rows} rows: an item each row, the record's fields ({letters}) in its first",
                        sheet.rows_now(top, bottom)
                    )),
                }
                warnings.push(warning);
            }
            // The value nearest above as the sheet shows it now tells the type,
            // as it does once the changes are in the original.
            let references = if rows && !values.is_empty() {
                shown.references(&sheet.cells)
            } else {
                HashMap::default()
            };
            // Rows under one inserted earlier are like that one.
            let under = operation["style_above"] == true;
            for (index, item) in values.iter().enumerate() {
                let key = format!("{id}-{}", index + 1);
                let Some(item) = item.as_object() else {
                    return Err(rejection(
                        "invalid_values",
                        format!("--values item {}: expected an object", index + 1),
                    ));
                };
                let style_at = if under {
                    Some(at - 1)
                } else {
                    reference_row(index)
                        .and_then(|row| sheet.place(&Anchor::Original(row), true).ok())
                };
                // The key that gave each column or row its value.
                let mut named: BTreeMap<String, &String> = BTreeMap::new();
                for (name, value) in item {
                    if value.is_null() {
                        continue;
                    }
                    // The row of the value that tells the type.
                    let mut told_at = None;
                    let (row_key, column_key, reference) = if rows {
                        let number = columns[name].0;
                        let column = sheet.key_at(number, false)?;
                        let reference = match style_at {
                            Some(row) => {
                                let nearest = references.get(&number).and_then(|held| {
                                    let end = held.partition_point(|(found, _)| *found <= row);
                                    held[..end].last().copied()
                                });
                                nearest
                                    .filter(|(found, _)| headings.is_none_or(|last| *found > last))
                                    .map(|(found, reference)| {
                                        told_at = Some(found);
                                        reference
                                    })
                            }
                            // The style row was deleted since: the original
                            // tells what it held.
                            None => excel::original_line(&column, false)
                                .zip(reference_row(index))
                                .and_then(|(column, row)| sheet.reference(column, row))
                                .filter(|(_, held)| *held > original_headings)
                                .map(|(cell, row)| Reference::Original(cell, row)),
                        };
                        (key.clone(), column, reference)
                    } else {
                        let row = match sheet.parse(name, true) {
                            Ok(anchor @ (Anchor::Original(_) | Anchor::Inserted { .. })) => {
                                let row = sheet.place(&anchor, true).map_err(|error| {
                                    rejection("invalid_values", format!("{key}/{name}: {error:#}"))
                                })?;
                                sheet.key_at(row, true)?
                            }
                            _ => {
                                return Err(rejection(
                                    "invalid_values",
                                    format!(
                                        "{key}/{name}: an inserted column takes values by the numbers of rows as the sheet shows them now (8), or their keys (r8)"
                                    ),
                                ));
                            }
                        };
                        (row, key.clone(), None)
                    };
                    let place = if rows {
                        format!("{row_key}/{}", sheet.letters(&column_key)?)
                    } else {
                        format!("{row_key}/{column_key}")
                    };
                    let line = if rows { &column_key } else { &row_key };
                    if let Some(other) = named.insert(line.clone(), name) {
                        return Err(rejection(
                            "invalid_values",
                            format!(
                                "{place}: the keys {other} and {name} name the same cell; give it one value"
                            ),
                        ));
                    }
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
                        inspection::check_formula(&text[1..], formulas_of.outside)
                            .and_then(|()| formulas_of.sheets.check(&text[1..]))
                            .map_err(|error| {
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
                    // A text that reads as a date or a time, where the style
                    // row holds no value to tell its type by.
                    if value.as_str().and_then(Moment::of).is_some() && !laid_out {
                        let like = if rows {
                            // A text there keeps it one.
                            let text = match reference {
                                Some(Reference::Original(cell, held)) => {
                                    cell.kind().as_str() == "string"
                                        && (told_at.is_some() && told_at == style_at
                                            || Some(held) == reference_row(index))
                                }
                                Some(Reference::Recorded(kind, _)) => {
                                    kind == "string" && told_at == style_at
                                }
                                None => false,
                            };
                            let number = columns[name].0;
                            reference_row(index)
                                .filter(|_| !text)
                                .zip(sheet.format_column(number)?)
                                .map(|(row, column)| ((column, row), style_at.zip(Some(number))))
                        } else {
                            let row =
                                excel::key_position(sheet.name, &row_key, sheet.operations, true);
                            sheet
                                .column_before(at, &row_key)?
                                .map(|like| (like, row.zip(at.checked_sub(1))))
                        };
                        // The cell it is like may have been given a format.
                        let like = like
                            .map(|(like, now)| {
                                let source =
                                    now.map(|(row, column)| sheet.format_source((column, row)));
                                Ok::<_, anyhow::Error>(match source.transpose()? {
                                    Some(excel::FormatSource::Given(code)) => Err(code.to_owned()),
                                    Some(excel::FormatSource::Cell(column, row))
                                        if column > 0 && row > 0 =>
                                    {
                                        Ok((column, row))
                                    }
                                    _ => Ok(like),
                                })
                            })
                            .transpose()?;
                        let number = match reference {
                            Some(Reference::Recorded("number", row)) => Some(row),
                            _ => None,
                        };
                        if let Some(like) = like {
                            undated.push(Undated {
                                index: additions.len(),
                                like,
                                place: place.clone(),
                                number,
                            });
                        } else if let Some(row) = number {
                            return Err(type_mismatch(&place, value, "number", &row.to_string()));
                        }
                    }
                    let stored = match value {
                        // Such documents hold texts alone.
                        Value::Number(number) if laid_out => json!(number.to_string()),
                        _ => {
                            let dated = value.as_str().and_then(Moment::of).is_some();
                            let given = told_at
                                .filter(|_| dated && rows)
                                .map(|row| sheet.format_given((columns[name].0, row)))
                                .transpose()?
                                .flatten();
                            converted(value, reference, given, date1904, &place, &mut warnings)?
                        }
                    };
                    if let Some(text) = stored.as_str() {
                        let checked = match laid_out {
                            true => crate::data::ensure_no_control(text),
                            false => excel::ensure_cell_text(text),
                        };
                        checked.map_err(|error| {
                            rejection("invalid_values", format!("{place}: {error:#}"))
                        })?;
                    }
                    if stored != *value {
                        conversions.push(json!({"key":place,"from":value,"to":stored}));
                    }
                    additions.push((row_key, column_key, stored));
                }
            }
            // The columns a new row leaves empty, named by the headings of
            // its table: a value asked for under a heading the row was not
            // given is seen missing there.
            if rows && !values.is_empty() {
                let mut written: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
                let added = additions.iter().map(|(row, column, _)| (row, column));
                for (row, column) in
                    added.chain(formulas.iter().map(|(row, column, _)| (row, column)))
                {
                    if let Some(column) =
                        excel::key_position(sheet.name, column, sheet.operations, false)
                    {
                        written.entry(row).or_default().insert(column);
                    }
                }
                let merged = sheet.merged_down();
                let top = sheet.table_top(at);
                // The headings over each set of columns written, found once.
                let mut over: BTreeMap<BTreeSet<u32>, Option<BTreeMap<u32, String>>> =
                    BTreeMap::new();
                for (key, written) in written {
                    // Keyed by headings, the columns keyed by letters may
                    // have none.
                    let by_heading = columns.values().any(|(_, heading)| *heading);
                    let headed: BTreeSet<u32> = columns
                        .values()
                        .filter(|(column, heading)| {
                            (*heading || !by_heading) && written.contains(column)
                        })
                        .map(|(column, _)| *column)
                        .collect();
                    if headed.is_empty() {
                        continue;
                    }
                    let Some(headings) = over.entry(headed).or_insert_with_key(|headed| {
                        Sheet::headings_over(shown, &merged, (top, at), headed)
                    }) else {
                        continue;
                    };
                    let mut empty = serde_json::Map::new();
                    for (column, heading) in headings {
                        if !written.contains(column) {
                            empty.insert(excel::column_name(*column)?, json!(heading));
                        }
                    }
                    if !empty.is_empty() {
                        left_empty.insert(key.to_owned(), Value::Object(empty));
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
                        holds(row).then(|| {
                            format!("item {} (style row {})", index + 1, sheet.row_now(row))
                        })
                    })
                    .collect();
                let written: Vec<Value> =
                    values.iter().filter(|item| !blank(item)).cloned().collect();
                if !padded.is_empty() && !written.is_empty() {
                    let mut warning = format!(
                        "{} of --values write nothing, though the style rows they take hold values: the new rows pad a record laid out like rows {} with empty rows. Unless the record is to show them empty, take this operation back (documents operations remove) and insert only the items that write",
                        padded.join(", "),
                        sheet.rows_now(first, last)
                    );
                    let records = sheet.records((first, last), &written, &columns)?;
                    if let (Some(size), Some((from, to))) = (records.size, records.like)
                        && (from, to) != (first, last)
                    {
                        let style = sheet.rows_now(from, to);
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
            let at = sheet.place(&sheet.parse(from, rows)?, rows)?;
            sheet.within(at, rows, "")?;
            let end = at
                .checked_add(count - 1)
                .filter(|end| *end <= if rows { 1_048_576 } else { 16_384 })
                .context("deletion runs past the sheet")?;
            if let Some((position, operation)) = sheet.inserted(rows).range(at..=end).next() {
                return Err(rejection(
                    "invalid_position",
                    format!(
                        "{axis} {} of {}, as it is shown now, is one the operation {} inserted; to take back inserted {axis}s, remove their operation (documents operations remove), and delete the {axis}s around them in separate steps",
                        Sheet::label(*position, rows)?,
                        sheet.name,
                        operation.id,
                    ),
                ));
            }
            operation["at"] = json!(at);
            operation["count"] = json!(count);
            (at, at + count - 1)
        }
    };
    Ok(Plan {
        operation,
        additions,
        undated,
        formulas,
        conversions,
        warnings,
        left_empty,
        style_chosen,
        span,
    })
}

/// Where a page holds a value of a cell an operation deletes, and the address
/// of the cell in the original, none for one an operation inserts.
struct Gone {
    block: String,
    row: String,
    column: String,
    cell: Option<String>,
}

/// The content values of cells the new operation deletes. They leave the
/// content with the cells, so none is silently dropped.
fn deleted_content(
    inspected: &Inspection,
    sheet: &Sheet<'_>,
    operations: &[StructuralOperation],
) -> Result<Vec<Gone>> {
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
            MappingTarget::InsertionRow { .. } | MappingTarget::InsertionColumn { .. } => {
                target.shown_at(operations).is_err()
            }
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
            deleted.push(Gone {
                block: entry.block()?.to_owned(),
                row: position.row.to_owned(),
                column: position.column.to_owned(),
                cell: match target {
                    MappingTarget::Cell { cell, .. } => Some(cell.to_owned()),
                    _ => None,
                },
            });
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

/// The content rows next to the edited rows, so the caller can confirm the
/// place, of the page `page` and its layout. A formula is told as it is
/// written, not by its result, which the pending edits may have changed, and
/// the other cells an array formula fills (`fields` tells them) are left out.
fn neighbors(
    (page, layout): (&elements::GridPage, &LayoutSheet),
    fields: &Value,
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
        // Of the rows of the insertion itself, none is a neighbor.
        if key.rsplit_once('-').is_some_and(|(op, _)| op == id) {
            continue;
        }
        let row = excel::key_position(sheet.name, key, operations, true);
        if let Some(row) = row {
            placed.insert(row, (key, values));
        }
    }
    let formulas = identity::sheet_formula_places(&sheet.page, layout)?;
    let filled = excel::FilledRanges::new(fields, operations)?;
    let describe =
        |(row, (key, values)): (&u32, &(&str, &[elements::GridValue]))| -> Result<Value> {
            // The first values from the left, which name the row, by the letters
            // the sheet shows their columns by now.
            let mut values: BTreeMap<u32, Cow<'_, Value>> = values
                .iter()
                .filter_map(|value| {
                    let column = excel::key_position(sheet.name, &value.column, operations, false)?;
                    Some((column, Cow::Borrowed(&value.value)))
                })
                .collect();
            values.retain(|column, _| filled.at((*column, *row)).is_none());
            for (name, (_, column, frame)) in formulas.iter().filter(|(_, at)| at.0 == *key) {
                let held = page.get("formulas", name, "formula");
                let (Some(text), Some(column)) = (
                    held.and_then(|held| held.value.as_str()),
                    excel::key_position(sheet.name, column, operations, false),
                ) else {
                    continue;
                };
                // Written as the cells stand after the operation it names.
                let after = frame.as_deref().and_then(|frame| {
                    let at = operations.iter().position(|o| o.id == frame)?;
                    Some(at + 1)
                });
                let now = excel::rewrite_formula(
                    text.strip_prefix('=').unwrap_or(text),
                    sheet.name,
                    &operations[after.unwrap_or_default()..],
                )?;
                values.insert(column, Cow::Owned(json!(format!("={now}"))));
            }
            let values: serde_json::Map<String, Value> = values
                .into_iter()
                .take(ROW_VALUES)
                .map(|(column, value)| {
                    let value = match value.as_str() {
                        Some(text) if text.chars().count() > 40 => {
                            json!(format!("{}…", text.chars().take(40).collect::<String>()))
                        }
                        _ => value.into_owned(),
                    };
                    Ok((excel::column_name(column)?, value))
                })
                .collect::<Result<_>>()?;
            Ok(json!({"row":row,"key":key,"values":values}))
        };
    let mut result = json!({});
    if let Some(above) = placed.range(..span.0).next_back() {
        result["above"] = describe(above)?;
    }
    if let Some(below) = placed.range(span.1 + 1..).next() {
        result["below"] = describe(below)?;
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
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        }];
        let sheet = Sheet {
            name: "S",
            page: "sheet-1".to_owned(),
            operations: &operations,
            cells,
            last_value: (900_000, 1),
            again: None,
            extent: (0, 0),
            reach: 0,
            merges: vec![],
            row_merges: vec![],
            tables: None,
            number_formats: None,
        };
        let start = Instant::now();
        assert_eq!(
            black_box(sheet.default_style(900_002, false).unwrap()).0,
            None
        );
        eprintln!("sparse_last_row_style_us={}", start.elapsed().as_micros());
    }

    /// The row above is the one shown there, inserted or beside one deleted.
    #[test]
    fn rows_take_the_format_of_the_row_shown_above() {
        use super::super::test_project::Project;
        let styled = |position: Position, before: &dyn Fn(&Project)| {
            let project = Project::orders();
            before(&project);
            let report = project.insert_rows("new", position, 1).unwrap();
            report["operation"]["style_from"].clone()
        };
        let before = |row: &str| Position::Before(row.into());
        assert_eq!(styled(before("3"), &|_| ()), 2);
        assert_eq!(styled(before("1"), &|_| ()), Value::Null);
        assert_eq!(
            styled(before("4"), &|project| {
                let after = Position::After("2".into());
                project.insert_rows("first", after, 1).unwrap();
            }),
            2
        );
        assert_eq!(
            styled(before("2"), &|project| {
                project.delete_rows("gone", "2", 1).unwrap();
            }),
            1
        );
    }

    /// A column move the sheet has no place for, or that parts merged cells,
    /// is refused by a code that tells what to do.
    #[test]
    fn a_column_move_that_cannot_be_is_refused_by_its_code() {
        use super::super::test_project::{BOOK, Project, book, cells, refused, sheet_edit};
        let grid = cells(&[("A1", "a"), ("B1", "b"), ("C1", "c"), ("D1", "d")]);
        let moved = |text: &str, from: &str, count, after: &str| {
            let project = Project::workbook(&book(text));
            let kind = EditKind::Move {
                from: from.into(),
                count,
                position: Position::After(after.into()),
            };
            let edit = sheet_edit("moved", Axis::Columns, kind);
            let refusal = refused(project.store.edit_sheet(BOOK, false, &edit));
            refusal["code"].as_str().unwrap().to_owned()
        };
        assert_eq!(moved(&grid, "B", 1, "B"), "invalid_position");
        assert_eq!(moved(&grid, "B", 1, "A"), "invalid_position");
        assert_eq!(moved(&grid, "D", 2, "A"), "invalid_position");
        let merged =
            format!(r#"{grid}<mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells>"#);
        assert_eq!(moved(&merged, "B", 1, "D"), "structural_edit_unsupported");
    }

    /// Office drops the signature when it saves a change, and ARP would leave
    /// a broken one, which export refuses: no change is recorded.
    #[test]
    fn a_signed_original_takes_no_change() {
        use super::super::test_project::{BOOK, Project, book, cells, refused};
        let signed =
            book(&cells(&[("A1", "a"), ("A2", "b")])).part("_xmlsignatures/origin.sigs", "");
        let project = Project::workbook(&signed);
        let files = project.files();
        let edits = json!([{"sheet":"S","cell":"A1","before":"a","after":"c"}]);
        for refusal in [
            refused(project.insert_rows("new", Position::Before("2".into()), 1)),
            refused(project.values(edits)),
        ] {
            assert_eq!(refusal["code"], "writeback_refused", "{refusal}");
            let message = refusal["message"].as_str().unwrap();
            assert!(message.contains("digitally signed"), "{message}");
        }
        // A script reads it all the same.
        let sheets = project.store.shown_sheets(BOOK, false).unwrap();
        assert_eq!(sheets[0]["cells"][1]["value"], "b");
        assert_eq!(project.files(), files);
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

    /// A cell holding an empty text shows no value, and rows go after it.
    #[test]
    fn a_cell_holding_an_empty_text_is_in_use() {
        let extraction = crate::extraction::sample(
            json!({"sheets":[{"name":"S","cells":[{"address":"C12","value":""}]}]}),
        );
        let value = extraction.sheets[0].cells.get(0).unwrap();
        let cells = BTreeMap::from([(3, BTreeMap::from([(12, value)]))]);
        assert_eq!(held_extent(&Value::Null, &cells).unwrap(), (12, 3));
        assert_eq!(
            held_extent(&json!({"merges":["A2:E4"]}), &cells).unwrap(),
            (12, 5)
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
    fn a_date_or_time_typed_is_read_with_its_format() {
        for (text, serial, format, formula) in [
            ("2026/1/2", json!(46024), "yyyy/mm/dd", "DATE(2026,1,2)"),
            ("2026-01-02", json!(46024), "m/d", "DATE(2026,1,2)"),
            (
                "2026年1月2日",
                json!(46024),
                "[$-411]ggge\\.m\\.d",
                "DATE(2026,1,2)",
            ),
            ("9:30", json!(34_200.0 / 86_400.0), "h:mm", "TIME(9,30,0)"),
            (
                "09:30:15",
                json!(34_215.0 / 86_400.0),
                "[h]:mm:ss",
                "TIME(9,30,15)",
            ),
            ("0:00", json!(0), "[mm]:ss", "TIME(0,0,0)"),
            ("25:30", json!(1.0625), "[h]:mm", "1+TIME(1,30,0)"),
            (
                "2026/1/2 12:00",
                json!(46024.5),
                "yyyy/m/d h:mm",
                "DATE(2026,1,2)+TIME(12,0,0)",
            ),
        ] {
            let moment = Moment::of(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(moment.serial(false), Some(serial), "{text}");
            assert!(moment.fits(format), "{text} {format}");
            assert!(!moment.fits("General") && !moment.fits("#,##0") && !moment.fits("@"));
            assert_eq!(moment.formula(), formula);
        }
        assert!(!Moment::of("9:30").unwrap().fits("yyyy/m/d"));
        assert!(!Moment::of("2026/1/2").unwrap().fits("h:mm"));
        assert!(!Moment::of("25:30").unwrap().fits("h:mm"));
        for text in [
            "",
            "12",
            "1/2",
            "2026/13/1",
            "10000:00",
            "2026/1/2 24:00",
            "9:3",
            "9:75",
            "2026年1月",
            "x 9:30",
            "2026/1/2 x",
        ] {
            assert_eq!(Moment::of(text), None, "{text}");
        }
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
        let reference = extraction.sheets[0]
            .cells
            .get(0)
            .map(|cell| Reference::Original(cell, 3));
        let mut warnings = vec![];
        let result = converted(&value, reference, None, false, "行1", &mut warnings);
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
            (json!("五"), &number, "the number values of row r3"),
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
        // A value recorded nearer tells the type as one of the original does.
        let beside = |value: Value, kind| {
            converted(
                &value,
                Some(Reference::Recorded(kind, 7)),
                None,
                false,
                "行1",
                &mut vec![],
            )
        };
        assert_eq!(beside(json!(5), "string").unwrap(), "5");
        assert_eq!(beside(json!("5"), "number").unwrap(), 5);
        // The number format of the new cell tells of a date.
        assert_eq!(beside(json!("2024/1/2"), "number").unwrap(), "2024/1/2");
        for (value, kind) in [(json!("五"), "number"), (json!(1), "boolean")] {
            let refusal = beside(value, kind).unwrap_err();
            let refusal = crate::data::rejection(&refusal).unwrap();
            let message = refusal["message"].as_str().unwrap();
            assert!(message.contains("values of row 7"), "{message}");
        }
        // Without a cell to follow, the value is as given.
        let mut warnings = vec![];
        let free = converted(&json!("5"), None, None, false, "行1", &mut warnings).unwrap();
        assert_eq!(free, "5");
    }

    #[test]
    fn a_sheet_reaches_past_its_values_to_what_stands_on_it() {
        let extent = |sheet: Value| {
            used_extent(&sheet, held_extent(&sheet, &BTreeMap::new()).unwrap()).unwrap()
        };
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
