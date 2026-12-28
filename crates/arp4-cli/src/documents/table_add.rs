//! A table laid on an Excel worksheet: a row of headings and rows of values
//! from a top left cell, with lines around its cells. It goes into the free
//! cells there or, when the place holds something and room is asked for,
//! into rows inserted there.
//! The rows, the values and the formats are recorded as the operations and
//! value edits the other commands record, together or not at all.
use super::format_edit::FormatRequest;
use super::move_edit::{restore, snapshot};
use super::setting_batch::Unwritten;
use super::sheet_edit::{
    Axis, EditKind, PartOf, Position, SheetEdit, base_changed, ensure_vba, rejection,
};
use super::table_again::{self, HeldCells, RecordsAgain, TableAgain};
use super::value_edit::Beside;
use super::*;
use std::sync::LazyLock;

/// The cells in the way of a table a refusal lists.
const LISTED_CELLS: usize = 10;
/// What the headings of a table are painted with.
const HEADING_FILL: &str = "D9D9D9";

pub struct TableRequest {
    pub sheet: String,
    /// The top left cell, as the operations recorded before leave it.
    pub at: String,
    /// The headings, from the left.
    pub columns: Vec<String>,
    /// The rows under them, each a value for each heading: text, a number,
    /// true or false, or null for an empty cell.
    pub rows: Vec<Vec<Value>>,
    /// A table of the sheet whose formats the new one takes: its first row
    /// for the headings and its second for every row of values.
    pub like: Option<String>,
    /// Insert rows for the table where its place holds something.
    pub make_room: bool,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
    /// The person editing accepted that the workbook's VBA code keeps the
    /// cell addresses it holds where rows are inserted.
    pub vba_unchanged: bool,
}

/// Records added under the last record of a table, their values named by
/// its headings.
pub struct RecordsRequest {
    pub sheet: String,
    /// The heading row of the table, as the operations recorded before
    /// leave it, such as B7:E7.
    pub header: String,
    /// The records, each a value for some of the headings.
    pub records: Vec<serde_json::Map<String, Value>>,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
    /// The person editing accepted that the workbook's VBA code keeps the
    /// cell addresses it holds.
    pub vba_unchanged: bool,
}

/// The most rows of values a table is laid with at once.
const MOST_ROWS: usize = 500;

/// Where the table's rows come from.
#[derive(Clone, Copy, PartialEq)]
enum Room {
    /// Free cells of the sheet.
    Free,
    /// Rows inserted at the table's top row.
    Inserted,
}

fn address(column: u32, row: u32) -> Result<String> {
    Ok(format!("{}{row}", excel::column_name(column)?))
}

pub(super) fn range_of((columns, rows): Span) -> Result<String> {
    Ok(format!(
        "{}:{}",
        address(columns.0, rows.0)?,
        address(columns.1, rows.1)?
    ))
}

/// The first and last columns, and the first and last rows, of a range.
pub(super) type Span = ((u32, u32), (u32, u32));

/// The worksheet the original names `sheet` in the workbook `now` every
/// pending change of `inspected` makes, where sheets are added among the
/// others and renamed.
fn written_sheet(now: &excel::Workbook, inspected: &Inspection, sheet: &str) -> Result<Value> {
    named_sheet(&now.sheet_values(), inspected, sheet).cloned()
}

/// The worksheet of `written`, the sheets of that workbook, the original
/// names `sheet`.
fn named_sheet<'a>(written: &'a [Value], inspected: &Inspection, sheet: &str) -> Result<&'a Value> {
    let renamed = super::object_edit::renamed_sheets(inspected);
    let name = renamed.get(sheet).copied().unwrap_or(sheet);
    written
        .iter()
        .find(|written| written["name"] == name)
        .with_context(|| format!("no worksheet {name} in the written workbook"))
}

/// The range `text`, if it is one.
pub(super) fn span_of(text: &str) -> Option<Span> {
    super::copy_edit::bounds(text).ok()
}

/// The merges of the worksheet `shown`.
fn merges_of(shown: &Value) -> Vec<Span> {
    let merges = shown["merges"].as_array().into_iter().flatten();
    merges.filter_map(|m| span_of(m.as_str()?)).collect()
}

/// The columns `first..=last` with those of every merge of `merges` they cut.
fn whole_merges<'m>(
    (mut first, mut last): (u32, u32),
    merges: impl Iterator<Item = &'m Span> + Clone,
) -> (u32, u32) {
    loop {
        let before = (first, last);
        for (columns, _) in merges.clone() {
            if columns.0 <= last && first <= columns.1 {
                (first, last) = (first.min(columns.0), last.max(columns.1));
            }
        }
        if before == (first, last) {
            return before;
        }
    }
}

/// The kinds of the operations that take the links and notes away the rows
/// `rows` of the worksheet `shown` hold in the columns `columns`: a copy of
/// formats brings them along.
fn carried_objects(shown: &Value, (columns, rows): Span) -> Vec<&'static str> {
    [
        ("links", "range", "clear_links"),
        ("comments", "address", "clear_notes"),
    ]
    .into_iter()
    .filter(|(list, place, _)| {
        shown[*list].as_array().into_iter().flatten().any(|held| {
            held[*place]
                .as_str()
                .and_then(span_of)
                .is_some_and(|(over, down)| {
                    over.0 <= columns.1
                        && columns.0 <= over.1
                        && down.0 <= rows.1
                        && rows.0 <= down.1
                })
        })
    })
    .map(|(_, _, clear)| clear)
    .collect()
}

/// The operations taking away the rules rows inserted at `top` of the
/// worksheet `shown` get, each with the first and last column the rules
/// span: one on the row above and ending there or below grows over them, as
/// Excel formats new rows like those above.
fn grown_rules(shown: &Value, top: u32) -> Vec<(&'static str, (u32, u32))> {
    [
        ("validations", "clear_validations"),
        ("conditional_formats", "clear_conditional_formats"),
    ]
    .into_iter()
    .filter_map(|(list, clear)| {
        shown[list]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|rule| rule["range"].as_str())
            .flat_map(str::split_whitespace)
            .filter_map(span_of)
            .filter(|(_, rows)| rows.0 < top && top <= rows.1 + 1)
            .map(|(columns, _)| columns)
            .reduce(|one, other| (one.0.min(other.0), one.1.max(other.1)))
            .map(|columns| (clear, columns))
    })
    .collect()
}

/// The last row the worksheet `shown` holds something in: a value, a merge,
/// lines around empty cells, a table or a drawing.
fn last_row(shown: &Value, last_value: u32, merges: &[Span]) -> u32 {
    let listed = |key: &str| shown[key].as_array().into_iter().flatten();
    let ranges = listed("bordered_blanks").filter_map(Value::as_str);
    let tables = listed("tables").filter_map(|table| table["range"].as_str());
    let ends = ranges
        .chain(tables)
        .filter_map(|range| excel::coordinate(range.rsplit(':').next()?).ok())
        .map(|(_, row)| row);
    let drawings = listed("drawings")
        .filter_map(|drawing| super::drawing_add::reach(&drawing["anchor"]))
        .filter_map(|reach| u32::try_from(reach[3] + 1).ok());
    let merged = merges.iter().map(|(_, rows)| rows.1);
    last_value.max(ends.chain(drawings).chain(merged).max().unwrap_or(0))
}

/// The table whose formats a new one takes.
#[derive(Debug)]
pub(super) struct Model {
    /// Its heading row and its first row of values.
    pub(super) rows: [u32; 2],
    /// The first column and the width of each of its headings: one of a
    /// form laid out on a grid is merged over several columns.
    pub(super) fields: Vec<(u32, u32)>,
}

impl Model {
    /// The table of `--like` `text` on a worksheet with the merges `merges`.
    pub(super) fn read(text: &str, merges: &[Span]) -> Result<Self> {
        let invalid = |message: String| rejection("invalid_range", message);
        let (start, end) = text.split_once(':').unwrap_or((text, text));
        let (Ok(a), Ok(b)) = (excel::coordinate(start), excel::coordinate(end)) else {
            return Err(invalid(format!(
                "--like {text} is no range of cells, such as B3:E5"
            )));
        };
        let row = a.1.min(b.1);
        if a.1 == b.1 {
            return Err(invalid(format!(
                "--like {text} gives the formats of a table by two rows: its heading row and its first row of values, such as B3:E4"
            )));
        }
        let rows = [row, row + 1];
        let own: Vec<&Span> = merges
            .iter()
            .filter(|(_, merged)| merged.0 <= rows[1] && rows[0] <= merged.1)
            .collect();
        // A range cutting a merge takes the whole merge, as Excel selects it.
        let (first, last) = whole_merges((a.0.min(b.0), a.0.max(b.0)), own.iter().copied());
        let within = |columns: &(u32, u32)| first <= columns.0 && columns.1 <= last;
        if let Some(merge) = own
            .iter()
            .find(|(columns, merged)| within(columns) && merged.0 != merged.1)
        {
            return Err(invalid(format!(
                "--like {text} takes part of {}, merged down several rows: a new table takes the formats of one heading row and one row of values; name a table merged across its columns only, or leave --like out",
                range_of(**merge)?
            )));
        }
        let merged_at = |row: u32| -> BTreeMap<u32, u32> {
            own.iter()
                .filter(|(columns, merged)| within(columns) && merged.0 == row)
                .map(|(columns, _)| *columns)
                .collect()
        };
        let headings = merged_at(rows[0]);
        let mut fields = vec![];
        let mut column = first;
        while column <= last {
            let end = headings.get(&column).copied().unwrap_or(column);
            fields.push((column, end - column + 1));
            column = end + 1;
        }
        // A value goes under the first cell of its heading.
        for (from, to) in merged_at(rows[1]) {
            if let Some((hidden, _)) = fields
                .iter()
                .find(|(column, _)| from < *column && *column <= to)
            {
                return Err(invalid(format!(
                    "--like {text}: {} is merged under more than one heading and would hide the values of the new table under {}; name a table whose values are merged as its headings are, or leave --like out",
                    range_of(((from, to), (rows[1], rows[1])))?,
                    address(*hidden, rows[0])?
                )));
            }
        }
        Ok(Self { rows, fields })
    }

    /// The first column and the width of the field the column `index` of a
    /// new table takes the format of: its last past them all.
    pub(super) fn field(&self, index: usize) -> (u32, u32) {
        self.fields[index.min(self.fields.len() - 1)]
    }
}

/// Where a table goes.
struct Place {
    room: Room,
    /// The columns its headings and values go in, from the left.
    columns: Vec<u32>,
    /// Its last column.
    right: u32,
    top: u32,
    like: Option<Model>,
    /// The operations taking the links and notes away copied from there.
    cleared: Vec<&'static str>,
    /// The operations taking the rules of the rows around away from the rows
    /// inserted for the table, each with its columns.
    rules: Vec<(&'static str, (u32, u32))>,
}

impl Store {
    /// Lays a table on a sheet of an adopted workbook, or of the proposal of
    /// `id`. A place holding values, merges or drawings is refused with what
    /// it holds and a free place, unless room is made for the table.
    pub fn add_table(&self, id: &str, proposal: bool, edit: &TableRequest) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false).map_err(|error| {
            rejection(
                "invalid_document",
                format!("the document fails check before the edit; fix that first: {error:#}"),
            )
        })?;
        if let Some(base) = &edit.base
            && *base != inspected.fingerprint
        {
            return Err(base_changed(&inspected));
        }
        let extraction = &inspected.extraction;
        if !identity::is_excel(extraction) {
            return Err(rejection(
                "unsupported_format",
                "tables are laid on Excel worksheets only",
            ));
        }
        if !extraction
            .sheets
            .iter()
            .any(|sheet| sheet["name"] == edit.sheet.as_str())
        {
            let names: Vec<_> = extraction
                .sheets
                .iter()
                .map(|s| s["name"].clone())
                .collect();
            return Err(Rejection(json!({"code":"sheet_not_found","message":format!("no worksheet {} in this workbook",edit.sheet),"sheets":names})).into());
        }
        if edit.reason.trim().is_empty() {
            return Err(rejection("invalid_reason", "--reason must not be empty"));
        }
        let invalid = |message: String| rejection("invalid_values", message);
        let width = edit.columns.len();
        if width == 0 || edit.columns.iter().any(|name| name.trim().is_empty()) {
            return Err(invalid(
                "columns gives the headings of the table, each a nonempty text".into(),
            ));
        }
        if edit.rows.len() > MOST_ROWS {
            return Err(invalid(format!(
                "a table is laid with at most {MOST_ROWS} rows of values at once; add the rest with documents rows insert"
            )));
        }
        for (number, row) in edit.rows.iter().enumerate() {
            if row.len() != width {
                return Err(invalid(format!(
                    "row {} gives {} values for the {width} columns",
                    number + 1,
                    row.len()
                )));
            }
            if let Some(value) = row
                .iter()
                .find(|value| value.is_array() || value.is_object())
            {
                return Err(invalid(format!(
                    "row {} holds {value}; a cell takes text, a number, true, false or null",
                    number + 1
                )));
            }
        }
        let (left, top) = excel::coordinate(&edit.at).map_err(|_| {
            rejection(
                "invalid_range",
                format!("--at {} is no cell, such as B12", edit.at),
            )
        })?;
        let mappings = read_mappings(&dir.join("mappings.yml"))?;
        let recorded = array(&mappings["operations"])?.clone();
        let id_base = id_base(&dir, &recorded, edit.id.as_deref(), "table")?;
        let again = table_again::Laid::under(&recorded, &extraction.sheets, &id_base)?;
        if edit.vba_unchanged {
            ensure_vba(&self.root, &inspected)?;
        }
        // What the sheet holds where every pending change leaves it.
        let now = self
            .written_workbook(&dir, &inspected)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        let shown = &written_sheet(&now, &inspected, &edit.sheet)?;
        let merges = merges_of(shown);
        if let Some(again) = again {
            let given = TableAgain {
                sheet: &edit.sheet,
                reason: &edit.reason,
                at: (left, top),
                columns: &edit.columns,
                rows: &edit.rows,
                like: edit.like.as_deref(),
                make_room: edit.make_room,
            };
            let held = held_cells(shown)?;
            let date1904 = extraction["date1904"] == true;
            if !again.is_table(&id_base, &given, (&held, &merges), date1904)? {
                return Err(again.conflict(&id_base));
            }
            return Ok(
                json!({"state":"unchanged","operations":again.ids(),"content":inspected.fingerprint}),
            );
        }
        let like = edit
            .like
            .as_deref()
            .map(|text| Model::read(text, &merges))
            .transpose()?;
        // A column of the table is as wide as the heading it is like.
        let mut columns = vec![];
        let mut next = left;
        for index in 0..width {
            columns.push(next);
            next += like.as_ref().map_or(1, |model| model.field(index).1);
        }
        let right = next - 1;
        let height = u32::try_from(edit.rows.len() + 1)?;
        let fits = |top: u32| top + height - 1 <= 1_048_576;
        if right > 16_384 || !fits(top) {
            return Err(rejection(
                "invalid_range",
                "the table reaches past the sheet's last column or row",
            ));
        }
        let bottom = top + height - 1;
        let mut last_value = 0;
        let mut cells = vec![];
        for cell in array(&shown["cells"])? {
            if cell["value"].is_null() && cell["formula"].is_null() {
                continue;
            }
            let (column, row) = excel::coordinate(string(&cell["address"])?)?;
            last_value = last_value.max(row);
            if (left..=right).contains(&column) && (top..=bottom).contains(&row) {
                cells.push(cell["address"].clone());
            }
        }
        // What is in the way, and what of it rows inserted at the table's
        // top would not move from there: what begins above it.
        let mut stays = vec![];
        let mut in_way = vec![];
        for merge in &merges {
            let (over, rows) = merge;
            if over.0 <= right && left <= over.1 && rows.0 <= bottom && top <= rows.1 {
                let range = json!(range_of(*merge)?);
                if rows.0 < top {
                    stays.push(range.clone());
                }
                in_way.push(range);
            }
        }
        // Rows inserted in an Excel table make it longer.
        let mut tables = vec![];
        for table in shown["tables"].as_array().into_iter().flatten() {
            let range = &table["range"];
            if let Some((over, rows)) = range.as_str().and_then(span_of)
                && over.0 <= right
                && left <= over.1
                && rows.0 <= bottom
                && top <= rows.1
            {
                if rows.0 < top {
                    stays.push(range.clone());
                }
                tables.push(range.clone());
            }
        }
        // Rows inserted right under an Excel table become rows of it.
        let joined = shown["tables"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|table| table["range"].as_str())
            .find(|range| {
                span_of(range).is_some_and(|(over, rows)| {
                    over.0 <= right && left <= over.1 && rows.1 + 1 == top
                })
            });
        let mut drawings = vec![];
        for drawing in shown["drawings"].as_array().into_iter().flatten() {
            let anchor = &drawing["anchor"];
            let meets = drawing["group"].is_null()
                && super::drawing_add::reach(anchor).is_some_and(|reach| {
                    reach[0] < u64::from(right)
                        && u64::from(left) <= reach[2] + 1
                        && reach[1] < u64::from(bottom)
                        && u64::from(top) <= reach[3] + 1
                });
            if meets {
                // One placed on the sheet, not on a cell, moves with none.
                let moves = anchor["edit_as"] != "absolute"
                    && anchor["from"]["row"]
                        .as_u64()
                        .is_some_and(|row| row + 1 >= u64::from(top));
                if !moves {
                    stays.push(drawing["id"].clone());
                }
                drawings.push(drawing["id"].clone());
            }
        }
        let below = last_row(shown, last_value, &merges) + 2;
        let free = fits(below).then(|| address(left, below)).transpose()?;
        let room = if [&cells, &in_way, &tables, &drawings]
            .iter()
            .all(|held| held.is_empty())
        {
            Room::Free
        } else if edit.make_room && stays.is_empty() && joined.is_none() {
            Room::Inserted
        } else {
            let mut ways = vec![];
            if let Some(free) = &free {
                ways.push(format!(
                    "lay the table at a free place such as {free} (--at {free})"
                ));
            }
            if let Some(table) = joined.filter(|_| stays.is_empty()) {
                ways.push(format!("lay it a row lower: rows inserted at row {top} (--make-room) would become rows of the Excel table {table} right above"));
                stays.push(json!(table));
            } else if stays.is_empty() {
                ways.push(format!("give --make-room to insert {} rows at row {top} for it, which moves what is at and below that row down", height + 1));
            } else {
                ways.push(format!("lay it elsewhere: rows inserted at row {top} (--make-room) would not move {} away, which begins above that row or keeps its place", stays.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")));
            }
            cells.truncate(LISTED_CELLS);
            let mut refusal = json!({"code":"range_occupied","message":format!("{} holds values, merges, tables or drawings; {}", range_of(((left, right), (top, bottom)))?, ways.join(", or ")),"cells":cells,"merges":in_way,"tables":tables,"drawings":drawings});
            if let Some(free) = free {
                refusal["free_at"] = json!(free);
            }
            if !stays.is_empty() {
                refusal["not_moved"] = json!(stays);
            }
            return Err(Rejection(refusal).into());
        };
        let cleared = like.as_ref().map_or_else(Vec::new, |model| {
            let ((first, _), (last, width)) = (model.field(0), model.field(width - 1));
            carried_objects(
                shown,
                ((first, last + width - 1), (model.rows[0], model.rows[1])),
            )
        });
        let rules = match room {
            Room::Inserted => grown_rules(shown, top),
            Room::Free => vec![],
        };
        let place = Place {
            room,
            cleared,
            rules,
            columns,
            right,
            top,
            like,
        };
        let before = snapshot(&dir)?;
        let result = self.lay_table(id, proposal, edit, &dir, &id_base, &place);
        match result {
            Ok(mut report) if edit.dry_run => {
                restore(&dir, &before)?;
                report["state"] = json!("planned");
                report["content"] = json!(inspected.fingerprint);
                Ok(report)
            }
            Ok(report) => Ok(report),
            Err(error) => {
                restore(&dir, &before)?;
                Err(error)
            }
        }
    }

    /// Records the rows, values and formats of the table of `edit` at
    /// `place`.
    #[allow(clippy::too_many_arguments)]
    fn lay_table(
        &self,
        id: &str,
        proposal: bool,
        edit: &TableRequest,
        dir: &Path,
        id_base: &str,
        place: &Place,
    ) -> Result<Value> {
        let (room, left, right, top) = (place.room, place.columns[0], place.right, place.top);
        let height = u32::try_from(edit.rows.len() + 1)?;
        let mut operations = vec![];
        // What the rows inserted for the table do to the sheet's drawings.
        let mut drawings = Value::Null;
        // The rows inserted for the table.
        let added = if room == Room::Free {
            None
        } else {
            let inspected = self.inspect(dir, false)?;
            let recorded = read_mappings(&dir.join("mappings.yml"))?;
            let structural: Vec<excel::StructuralOperation> = excel::parse_operations(
                array(&recorded["operations"])?,
                &inspected.extraction.sheets,
            )?
            .into_iter()
            .filter(|operation| operation.sheet == edit.sheet)
            .collect();
            let (row, _, _) = super::copy_edit::keys_at(&edit.sheet, (left, top), &structural)?;
            let rows_id = format!("{id_base}-rows");
            // A blank row parts the table from what moves down. The rows
            // take the format of none beside them.
            let report = self.edit_sheet_as(
                id,
                proposal,
                &SheetEdit {
                    axis: Axis::Rows,
                    kind: EditKind::Insert {
                        position: Position::Before(row),
                        count: Some(height + 1),
                        style_from: None,
                        no_merges: true,
                        values: None,
                    },
                    sheet: edit.sheet.clone(),
                    id: Some(rows_id.clone()),
                    reason: edit.reason.clone(),
                    base: None,
                    dry_run: false,
                    vba_unchanged: edit.vba_unchanged,
                },
                PartOf {
                    plain: true,
                    tried_after: true,
                    ..PartOf::default()
                },
            )?;
            operations.push(json!(rows_id));
            drawings = report["drawings"].clone();
            let first: u32 = report["span"]["first"]
                .as_str()
                .map(|label| label.trim_start_matches('r'))
                .and_then(|label| label.parse().ok())
                .context("the rows inserted for the table")?;
            ensure!(
                first == top,
                "the rows inserted for the table are at row {first}, not at {top}"
            );
            Some((first, first + height))
        };
        let bottom = top + height - 1;
        // The values, each named as the content names its cell.
        let inspected = self.inspect(dir, false)?;
        let extraction = &inspected.extraction;
        let index = extraction
            .sheets
            .iter()
            .position(|sheet| sheet["name"] == edit.sheet.as_str())
            .context("no such worksheet")?;
        let page = identity::page_id(&extraction.sheets[index].fields, index);
        let recorded = read_mappings(&dir.join("mappings.yml"))?;
        let structural: Vec<excel::StructuralOperation> =
            excel::parse_operations(array(&recorded["operations"])?, &extraction.sheets)?
                .into_iter()
                .filter(|operation| operation.sheet == edit.sheet)
                .collect();
        let layout = identity::load(dir, extraction, &Planned::new())?;
        let lines = identity::KeyLines::new(layout.sheet(&page)?);
        let mut edits = vec![];
        let headings = edit.columns.iter().map(|name| json!(name)).collect();
        for (down, row) in std::iter::once(&headings).chain(&edit.rows).enumerate() {
            for (across, value) in row.iter().enumerate() {
                if value.is_null() {
                    continue;
                }
                let cell = (place.columns[across], top + u32::try_from(down)?);
                let (row_key, column_key, original) =
                    super::copy_edit::keys_at(&edit.sheet, cell, &structural)?;
                let mut edit_of = json!({"sheet":edit.sheet,"before":null,"after":value});
                match original {
                    Some(cell) => edit_of["cell"] = json!(cell),
                    None => {
                        edit_of["element"] =
                            json!(lines.cell(layout.sheet(&page)?, &row_key, &column_key));
                    }
                }
                edits.push(edit_of);
            }
        }
        let request = json!({"base":inspected.fingerprint,
            "source_sha256":inspected.meta["source"]["sha256"],"actor":"documents tables add",
            "reason":edit.reason,"edits":edits});
        // The formats, laid over those the free cells have.
        let format = |range: String, suffix: &str| FormatRequest {
            id: Some(format!("{id_base}-{suffix}")),
            ..plain_format(&edit.sheet, range, &edit.reason)
        };
        let mut settings = vec![];
        // The rows inserted take no rule of the rows beside them either.
        if let Some(rows) = added {
            for (kind, columns) in &place.rules {
                let range = range_of((*columns, rows))?;
                settings.push(cleared(&edit.sheet, kind, &range, id_base, &edit.reason));
            }
        }
        let whole = range_of(((left, right), (top, bottom)))?;
        let header = range_of(((left, right), (top, top)))?;
        match &place.like {
            Some(model) => {
                // The rows named moved down with those inserted above them.
                let moved = |row: u32| match added {
                    Some((from, to)) if row >= from => row + (to - from + 1),
                    _ => row,
                };
                // A narrower table takes the first columns of the one named,
                // and a wider one its last column for the columns past it.
                let shared = edit.columns.len().min(model.fields.len());
                let (first, _) = model.field(0);
                let (last, width) = model.field(shared - 1);
                for down in 0..height {
                    let source = moved(model.rows[usize::from(down > 0)]);
                    let target = top + down;
                    let mut copies = vec![(
                        range_of(((first, last + width - 1), (source, source)))?,
                        address(left, target)?,
                        format!("{id_base}-like-{}", down + 1),
                    )];
                    for past in shared..edit.columns.len() {
                        let range = if width == 1 {
                            address(last, source)?
                        } else {
                            range_of(((last, last + width - 1), (source, source)))?
                        };
                        copies.push((
                            range,
                            address(place.columns[past], target)?,
                            format!("{id_base}-like-{}-{}", down + 1, past + 1),
                        ));
                    }
                    for (range, to, copy_id) in copies {
                        settings.push(CellSetting::Copy(Box::new(CopyRequest {
                            sheet: edit.sheet.clone(),
                            range,
                            to,
                            formats: true,
                            values: false,
                            id: Some(copy_id),
                            reason: edit.reason.clone(),
                            base: None,
                            dry_run: false,
                        })));
                    }
                }
            }
            None => {
                settings.push(CellSetting::Format(Box::new(FormatRequest {
                    borders: vec!["all:thin".into()],
                    ..format(whole.clone(), "borders")
                })));
                settings.push(CellSetting::Format(Box::new(FormatRequest {
                    bold: Some(true),
                    fill: Some(HEADING_FILL.into()),
                    horizontal: Some("center".into()),
                    ..format(header.clone(), "header")
                })));
            }
        }
        for kind in &place.cleared {
            settings.push(cleared(&edit.sheet, kind, &whole, id_base, &edit.reason));
        }
        // The values and the formats are recorded together, after one trial
        // write of them all.
        let mut batch = SettingBatch::of(id, proposal, &inspected)?;
        drop(inspected);
        for setting in &settings {
            batch.add(self, setting, &Unwritten::new())?;
        }
        let formats = batch.operations();
        operations.extend(formats.iter().map(|operation| operation["id"].clone()));
        let beside = Beside {
            operations: &formats,
            ..Beside::default()
        };
        let mut written = self.edit_values_with(id, proposal, &request, false, &beside)?;
        let checked = self.inspect(dir, false)?;
        let inserted = added.map(|(first, last)| json!({"first":first,"last":last}));
        let mut report = json!({
            "inserted_rows":inserted,
            "state":"written",
            "table":{"range":whole,"header":header,"rows":edit.rows.len(),"columns":edit.columns},
            "room":match room {
                Room::Free => "free_cells",
                Room::Inserted => "rows_inserted",
            },
            "operations":operations,
            "values":edits_len(&request),
            "content":checked.fingerprint,
        });
        if !drawings.is_null() {
            report["drawings"] = drawings;
        }
        if written["converted"].is_array() {
            report["converted"] = written["converted"].take();
        }
        Ok(report)
    }
}

impl Store {
    /// Adds records to a table of a sheet of an adopted workbook, or of the
    /// proposal of `id`, under its last record: rows inserted there with the
    /// record's format, each value in the column of its heading, and the
    /// formulas of the last record carried into the columns no value is
    /// given for.
    pub fn add_records(&self, id: &str, proposal: bool, edit: &RecordsRequest) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false).map_err(|error| {
            rejection(
                "invalid_document",
                format!("the document fails check before the edit; fix that first: {error:#}"),
            )
        })?;
        if let Some(base) = &edit.base
            && *base != inspected.fingerprint
        {
            return Err(base_changed(&inspected));
        }
        let extraction = &inspected.extraction;
        if !identity::is_excel(extraction) {
            return Err(rejection(
                "unsupported_format",
                "records are added to the tables of Excel worksheets only",
            ));
        }
        if !extraction
            .sheets
            .iter()
            .any(|sheet| sheet["name"] == edit.sheet.as_str())
        {
            let names: Vec<_> = extraction
                .sheets
                .iter()
                .map(|s| s["name"].clone())
                .collect();
            return Err(Rejection(json!({"code":"sheet_not_found","message":format!("no worksheet {} in this workbook",edit.sheet),"sheets":names})).into());
        }
        if edit.reason.trim().is_empty() {
            return Err(rejection("invalid_reason", "--reason must not be empty"));
        }
        if edit.records.is_empty() || edit.records.len() > MOST_ROWS {
            return Err(rejection(
                "invalid_values",
                format!(
                    "--values gives 1 to {MOST_ROWS} records, each a mapping of headings to values"
                ),
            ));
        }
        let (start, end) = edit
            .header
            .split_once(':')
            .unwrap_or((&edit.header, &edit.header));
        let (Ok(a), Ok(b)) = (excel::coordinate(start), excel::coordinate(end)) else {
            return Err(rejection(
                "invalid_range",
                format!("--header {} is no row of cells, such as B7:E7", edit.header),
            ));
        };
        if a.1 != b.1 {
            return Err(rejection(
                "invalid_range",
                format!(
                    "--header {} is the one row holding the table's headings",
                    edit.header
                ),
            ));
        }
        let (left, right, top) = (a.0.min(b.0), a.0.max(b.0), a.1);
        let recorded = read_mappings(&dir.join("mappings.yml"))?;
        let recorded_operations = array(&recorded["operations"])?.clone();
        let given = edit.id.as_deref();
        let id_base = id_base(&dir, &recorded_operations, given, "records")?;
        let again = table_again::Laid::under(&recorded_operations, &extraction.sheets, &id_base)?;
        if edit.vba_unchanged {
            ensure_vba(&self.root, &inspected)?;
        }
        // The table as every pending change leaves it: its headings, its
        // last record and the formulas that record holds.
        let now = self
            .written_workbook(&dir, &inspected)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        let sheets = now.sheet_values();
        let shown = named_sheet(&sheets, &inspected, &edit.sheet)?;
        // Cells left of the headings too: a heading merged from there holds
        // its text in its first cell.
        let held = held_cells(shown)?;
        // The merges of the sheet, as first and last column and row: a
        // heading of a form laid out on a grid spans several cells, its text
        // in the first, and may reach down over two rows.
        let merges = merges_of(shown);
        let merge_at = |column: u32, row: u32| {
            merges.iter().find(|((c0, c1), (r0, r1))| {
                (*c0..=*c1).contains(&column) && (*r0..=*r1).contains(&row)
            })
        };
        let mut columns: BTreeMap<String, u32> = BTreeMap::new();
        let mut headings = vec![];
        // The last row of the headings: the merges of the headings reach it.
        let mut header_bottom = top;
        // The columns whose heading was read.
        let mut passed: BTreeSet<u32> = BTreeSet::new();
        for column in left..=right {
            // A cell inside a merged heading belongs to the heading of its
            // first column, which a record's value goes in.
            let (column, row) = match merge_at(column, top) {
                Some(((first, _), _)) if *first < column && passed.contains(first) => continue,
                Some(((first, _), (first_row, last_row))) => {
                    header_bottom = header_bottom.max(*last_row);
                    (*first, *first_row)
                }
                None => (column, top),
            };
            passed.insert(column);
            // A number heads a column by its digits (2024).
            let heading = held
                .get(&(row, column))
                .and_then(|cell| match &cell["value"] {
                    Value::String(text) => Some(text.trim().to_owned()),
                    Value::Number(number) => Some(number.to_string()),
                    _ => None,
                })
                .filter(|heading| !heading.is_empty());
            let Some(heading) = heading else {
                return Err(rejection(
                    "invalid_range",
                    format!(
                        "{} is in --header and holds no heading; give the row of the table's headings",
                        address(column, top)?
                    ),
                ));
            };
            if columns.insert(heading.clone(), column).is_some() {
                return Err(rejection(
                    "invalid_range",
                    format!(
                        "the heading {heading} is given to two columns; name the records of this table by rows insert with column letters"
                    ),
                ));
            }
            headings.push(heading);
        }
        for (number, record) in edit.records.iter().enumerate() {
            if let Some(unknown) = record.keys().find(|key| !columns.contains_key(key.trim())) {
                return Err(Rejection(json!({"code":"unknown_heading","message":format!("record {} names {unknown}, which is no heading of the table", number + 1),"headings":headings})).into());
            }
            let mut named = BTreeSet::new();
            if let Some(again) = record.keys().find(|key| !named.insert(key.trim())) {
                return Err(rejection(
                    "invalid_values",
                    format!(
                        "record {} gives the heading {} twice; give it one value",
                        number + 1,
                        again.trim()
                    ),
                ));
            }
            if let Some((key, value)) = record
                .iter()
                .find(|(_, value)| value.is_array() || value.is_object())
            {
                return Err(rejection(
                    "invalid_values",
                    format!(
                        "record {} gives {key} the value {value}; a cell takes text, a number, true, false or null",
                        number + 1
                    ),
                ));
            }
        }
        // The headings of an Excel table: its records are the rows of its
        // range, its totals row aside.
        let excel_table = shown["tables"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|table| {
                let (over, rows) = table["range"].as_str().and_then(span_of)?;
                let totals = u32::try_from(table["totals_rows"].as_u64().unwrap_or(0)).ok()?;
                (rows.0 == top && over.0 <= right && left <= over.1 && table["header_rows"] != 0)
                    .then(|| rows.1 - totals)
            });
        // The records follow the headings until a row holding nothing; one
        // merged down several rows has those too.
        let mut merged_down: BTreeMap<u32, u32> = BTreeMap::new();
        let mut ends: BTreeMap<(u32, u32), usize> = BTreeMap::new();
        for ((c0, c1), rows) in &merges {
            if *c0 <= right && left <= *c1 && header_bottom < rows.0 && rows.0 < rows.1 {
                let end = merged_down.entry(rows.0).or_default();
                *end = rows.1.max(*end);
                *ends.entry(*rows).or_default() += 1;
            }
        }
        let mut last = header_bottom;
        let mut end = header_bottom;
        if let Some(end) = excel_table {
            last = held
                .range((header_bottom + 1, 0)..=(end.max(header_bottom + 1), u32::MAX))
                .rev()
                .map(|((row, column), _)| (*row, *column))
                .find(|(row, column)| *row <= end && (left..=right).contains(column))
                .map_or(header_bottom, |(row, _)| row);
        } else {
            while last < end || (left..=right).any(|column| held.contains_key(&(last + 1, column)))
            {
                last += 1;
                end = end.max(merged_down.get(&last).copied().unwrap_or(0));
            }
        }
        let table = Records {
            sheet: &edit.sheet,
            columns: (left, right),
            rows: (header_bottom + 1, last),
            held: &held,
        };
        if let Some(again) = again {
            let given = RecordsAgain {
                sheet: &edit.sheet,
                reason: &edit.reason,
                records: &edit.records,
                columns: &columns,
                rows: (header_bottom + 1, last),
            };
            let date1904 = extraction["date1904"] == true;
            if !again.are_records(&id_base, &given, &held, date1904)? {
                return Err(again.conflict(&id_base));
            }
            return Ok(
                json!({"state":"unchanged","operations":again.ids(),"content":inspected.fingerprint}),
            );
        }
        let mut warnings = vec![];
        if excel_table.is_none() {
            table.ensure_no_total(id)?;
            warnings.extend(table.total_label()?);
        }
        if last > header_bottom {
            let names = super::object_edit::renamed_sheets(&inspected);
            let name = names.get(edit.sheet.as_str()).copied();
            warnings.extend(table.read_to_the_end(&sheets, name.unwrap_or(&edit.sheet))?);
        }
        let structural = excel::parse_operations(&recorded_operations, &extraction.sheets)?;
        let index = extraction
            .sheets
            .iter()
            .position(|sheet| sheet["name"] == edit.sheet.as_str())
            .context("no such worksheet")?;
        let filled = excel::FilledRanges::new(&extraction.sheets[index].fields, &structural)?;
        let structural: Vec<excel::StructuralOperation> = structural
            .into_iter()
            .filter(|operation| operation.sheet == edit.sheet)
            .collect();
        let (after, _, _) = super::copy_edit::keys_at(&edit.sheet, (left, last), &structural)?;
        // Records of a table without one take the format of the empty row
        // prepared under the headings, and otherwise the lines and the merges
        // of the headings alone: their look is no record's.
        let first_records = last == header_bottom;
        let prepared = first_records
            && (excel_table.is_some_and(|end| end > last)
                || shown["bordered_blanks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|range| span_of(range.as_str()?))
                    .any(|(over, rows)| {
                        rows.0 <= last + 1 && last < rows.1 && over.0 <= right && left <= over.1
                    }));
        // A last record laid out over several rows, several of its fields
        // merged down them, is one new records are laid out like. One field
        // merged alone is a category over the records beside it.
        let laid_out = ends
            .iter()
            .find(|((_, to), fields)| *to == last && **fields >= 2)
            .map(|((from, _), _)| *from);
        let style_rows = match laid_out {
            Some(first) => style_rows(&edit.sheet, (first, last), &structural)?,
            None if prepared => style_rows(&edit.sheet, (last + 1, last + 1), &structural)?,
            None => None,
        };
        let laid = PartOf {
            lettered: true,
            plain: first_records && style_rows.is_none(),
            headings: Some(header_bottom),
            ..PartOf::default()
        };
        // Formats the rows inserted do not take from the record are copied.
        let rows = (laid_out.unwrap_or(last), last);
        let copied = last > header_bottom
            && formatted_since(&edit.sheet, rows, &recorded_operations, &structural)?;
        let first = laid_out
            .filter(|_| style_rows.is_some() || copied)
            .unwrap_or(last)
            .max(header_bottom + 1);
        let size = (last + 1).saturating_sub(first).max(1);
        let copied = if copied {
            // The fields of the record, whole; a category merged down it and
            // others is none of its own.
            let touching = merges
                .iter()
                .filter(|(_, rows)| rows.0 <= last && first <= rows.1);
            let (from, to) = whole_merges((left, right), touching.clone());
            let shared: Vec<(u32, u32)> = touching
                .filter(|(_, rows)| rows.0 < first || last < rows.1)
                .map(|(columns, _)| *columns)
                .collect();
            let own = |column: &u32| {
                !shared
                    .iter()
                    .any(|over| over.0 <= *column && *column <= over.1)
            };
            let mut runs: Vec<(u32, u32)> = vec![];
            for column in (from..=to).filter(own) {
                match runs.last_mut() {
                    Some(run) if run.1 + 1 == column => run.1 = column,
                    _ => runs.push((column, column)),
                }
            }
            runs
        } else {
            vec![]
        };
        let cleared_kinds = carried_objects(shown, ((left, right), (first, last)));
        // The cells of the last record in the columns no record gives.
        let given: BTreeSet<&str> = edit
            .records
            .iter()
            .flat_map(|record| record.keys().map(|key| key.trim()))
            .collect();
        let left_out: Vec<(String, u32, u32)> = headings
            .iter()
            .filter(|heading| !given.contains(heading.as_str()))
            .flat_map(|heading| {
                let column = columns[heading];
                (first..=last).map(move |row| (heading.clone(), column, row))
            })
            .collect();
        for (heading, column, row) in &left_out {
            if let Some((kind, range)) = filled.at((*column, *row)) {
                return Err(rejection(
                    "not_editable",
                    format!(
                        "the last record has {kind} under {heading} ({range}), which does not go down into new records; give {heading} in the records, a value or null to leave it empty, and enter the formula in Excel"
                    ),
                ));
            }
        }
        let formulas: Vec<(String, u32, u32)> = left_out
            .into_iter()
            .filter(|(_, column, row)| {
                held.get(&(*row, *column))
                    .is_some_and(|cell| !cell["formula"].is_null())
            })
            .collect();
        let mut values = vec![];
        for record in &edit.records {
            let mut row = serde_json::Map::new();
            for (key, value) in record {
                if !value.is_null() {
                    row.insert(excel::column_name(columns[key.trim()])?, value.clone());
                }
            }
            values.push(Value::Object(row));
            // The other rows of its layout.
            values.extend((1..size).map(|_| json!({})));
        }
        let records = u32::try_from(edit.records.len())?;
        let count = records * size;
        // The fields of records laid under the headings alone: each takes
        // the columns and the lines at the sides of its heading.
        let fields = if laid.plain {
            heading_fields(&merges, (left, right), top)
        } else {
            vec![]
        };
        let lines = if laid.plain {
            let looks = excel::sheet_looks(&now)?;
            let name = string(&shown["name"])?;
            let look = looks.get(name).context("the look of the sheet")?;
            heading_lines(look, &fields, (top, header_bottom))
        } else {
            vec![]
        };
        let before = snapshot(&dir)?;
        let result = (|| -> Result<Value> {
            let rows_id = format!("{id_base}-rows");
            let mut report = self.edit_sheet_as(
                id,
                proposal,
                &SheetEdit {
                    axis: Axis::Rows,
                    kind: EditKind::Insert {
                        position: Position::After(after.clone()),
                        count: Some(count),
                        // The record above, whose merges the new rows get as
                        // rows insert gives them; none under the headings.
                        no_merges: laid.plain,
                        style_from: style_rows.clone(),
                        values: Some(Value::Array(values.clone())),
                    },
                    sheet: edit.sheet.clone(),
                    id: Some(rows_id.clone()),
                    reason: edit.reason.clone(),
                    base: None,
                    dry_run: false,
                    vba_unchanged: edit.vba_unchanged,
                },
                laid,
            )?;
            let mut operations = vec![json!(rows_id)];
            // The formulas of the last record go down into the new ones,
            // recorded together as this command's.
            if !formulas.is_empty() {
                let pairs: Vec<super::copy_edit::Pasted> = (1..=records)
                    .flat_map(|down| {
                        formulas.iter().map(move |(_, column, row)| {
                            ((*column, *row), (*column, row + down * size))
                        })
                    })
                    .collect();
                let now = self.inspect(&dir, false)?;
                let edits = super::copy_edit::CopiedCells::new(&dir, &now, &edit.sheet)?
                    .paste(&pairs)?
                    .edits;
                if !edits.is_empty() {
                    let request = json!({"base":now.fingerprint,
                        "source_sha256":now.meta["source"]["sha256"],
                        "actor":"documents tables append","reason":edit.reason,"edits":edits});
                    self.edit_values_with(id, proposal, &request, false, &Beside::default())?;
                }
            }
            if !copied.is_empty() {
                let now = self.inspect(&dir, false)?;
                let mut batch = SettingBatch::of(id, proposal, &now)?;
                drop(now);
                let mut add = |setting: CellSetting| batch.add(self, &setting, &Unwritten::new());
                for record in 1..=records {
                    for (part, (from, to)) in copied.iter().enumerate() {
                        let suffix = if part == 0 {
                            String::new()
                        } else {
                            format!("-{}", part + 1)
                        };
                        add(CellSetting::Copy(Box::new(CopyRequest {
                            sheet: edit.sheet.clone(),
                            range: range_of(((*from, *to), (first, last)))?,
                            to: address(*from, first + record * size)?,
                            formats: true,
                            values: false,
                            id: Some(format!("{id_base}-like-{record}{suffix}")),
                            reason: edit.reason.clone(),
                            base: None,
                            dry_run: false,
                        })))?;
                    }
                }
                let whole = range_of(((left, right), (last + 1, last + count)))?;
                for kind in &cleared_kinds {
                    add(cleared(&edit.sheet, kind, &whole, &id_base, &edit.reason))?;
                }
                let formats = batch.operations();
                operations.extend(formats.iter().map(|operation| operation["id"].clone()));
                self.record_batch(&batch).map_err(|refusal| refusal.error)?;
            }
            if laid.plain {
                let now = self.inspect(&dir, false)?;
                let mut batch = SettingBatch::of(id, proposal, &now)?;
                drop(now);
                let mut add = |setting: CellSetting| batch.add(self, &setting, &Unwritten::new());
                let format = |range: String, suffix: String| FormatRequest {
                    id: Some(format!("{id_base}-{suffix}")),
                    ..plain_format(&edit.sheet, range, &edit.reason)
                };
                for (part, (over, borders)) in lines.into_iter().enumerate() {
                    let suffix = match part {
                        0 => "borders".to_owned(),
                        _ => format!("borders-{}", part + 1),
                    };
                    let range = range_of((over, (last + 1, last + count)))?;
                    add(CellSetting::Format(Box::new(FormatRequest {
                        borders,
                        ..format(range, suffix)
                    })))?;
                }
                let merged = fields.iter().filter(|(from, to)| from < to);
                for (record, row) in (last + 1..=last + count).enumerate() {
                    for (part, field) in merged.clone().enumerate() {
                        add(CellSetting::Format(Box::new(FormatRequest {
                            merge: Some(true),
                            ..format(
                                range_of((*field, (row, row)))?,
                                format!("like-{}-{}", record + 1, part + 1),
                            )
                        })))?;
                    }
                }
                let formats = batch.operations();
                if !formats.is_empty() {
                    operations.extend(formats.iter().map(|operation| operation["id"].clone()));
                    self.record_batch(&batch).map_err(|refusal| refusal.error)?;
                }
            }
            let checked = self.inspect(&dir, false)?;
            let drawings = report["drawings"].take();
            let mut carried: Vec<&String> = formulas.iter().map(|(heading, ..)| heading).collect();
            carried.dedup();
            let mut report = json!({
                "state":"written",
                "records":records,
                "rows":{"first":last + 1,"last":last + count},
                "range":format!("{}:{}", address(left, last + 1)?, address(right, last + count)?),
                "headings":headings,
                "formulas_carried":carried,
                "converted":report["converted"].take(),
                "operations":operations,
                "content":checked.fingerprint,
            });
            if !drawings.is_null() {
                report["drawings"] = drawings;
            }
            if !warnings.is_empty() {
                report["warnings"] = json!(warnings);
            }
            Ok(report)
        })();
        match result {
            Ok(mut report) if edit.dry_run => {
                restore(&dir, &before)?;
                report["state"] = json!("planned");
                report["content"] = json!(inspected.fingerprint);
                Ok(report)
            }
            Ok(report) => Ok(report),
            Err(error) => {
                restore(&dir, &before)?;
                Err(error)
            }
        }
    }
}

/// A setting of the format of `range` of `sheet` that changes nothing yet.
fn plain_format(sheet: &str, range: String, reason: &str) -> FormatRequest {
    FormatRequest {
        sheet: sheet.into(),
        range,
        from: None,
        wrap: None,
        shrink: None,
        horizontal: None,
        vertical: None,
        bold: None,
        italic: None,
        strike: None,
        underline: None,
        fill: None,
        number_format: None,
        borders: vec![],
        row_height: None,
        column_width: None,
        merge: None,
        id: None,
        reason: reason.into(),
        base: None,
        dry_run: false,
    }
}

/// The columns each heading of the row `top` takes, from `left` to `right`:
/// those of its merge.
fn heading_fields(merges: &[Span], (left, right): (u32, u32), top: u32) -> Vec<(u32, u32)> {
    let across: BTreeMap<u32, u32> = merges
        .iter()
        .filter(|(over, rows)| rows.0 <= top && top <= rows.1 && over.1 >= left)
        .map(|(over, _)| *over)
        .collect();
    let mut fields = vec![];
    let mut column = left;
    while column <= right {
        let (from, to) = across
            .range(..=column)
            .next_back()
            .map(|(from, to)| (*from, *to))
            .filter(|(_, to)| column <= *to)
            .unwrap_or((column, column));
        fields.push((from, to));
        column = to + 1;
    }
    fields
}

/// The lines the records under headings over `fields` on the rows `rows`
/// take from them, as --border gives them: those at the sides of each
/// heading, and one under each record where the heading is boxed.
fn heading_lines(
    look: &excel::SheetLook,
    fields: &[(u32, u32)],
    (top, bottom): (u32, u32),
) -> Vec<((u32, u32), Vec<String>)> {
    let side = |column: u32, row: u32, side: usize| {
        let line = look.cell(column, row)?.borders[side].as_ref()?;
        Some(match &line.color {
            Some(color) => format!("{}:{color}", line.style),
            None => line.style.clone(),
        })
    };
    let mut lines: Vec<((u32, u32), Vec<String>)> = vec![];
    for &(from, to) in fields {
        let (left, right) = (side(from, top, 0), side(to, top, 1));
        let below = side(from, bottom, 3).filter(|_| side(from, top, 2).is_some());
        let borders: Vec<String> = if left.is_some() && left == right && left == below {
            left.map(|line| format!("all:{line}")).into_iter().collect()
        } else {
            [
                ("left", &left),
                ("right", &right),
                ("horizontal", &below),
                ("bottom", &below),
            ]
            .into_iter()
            .filter_map(|(edge, line)| Some(format!("{edge}:{}", line.as_ref()?)))
            .collect()
        };
        if borders.is_empty() {
            continue;
        }
        match lines.last_mut() {
            Some(((_, end), held))
                if *end + 1 == from && *held == borders && borders[0].starts_with("all:") =>
            {
                *end = to;
            }
            _ => lines.push(((from, to), borders)),
        }
    }
    lines
}

/// The records of a table of the workbook as it is written now.
struct Records<'a> {
    sheet: &'a str,
    /// The first and last column of its headings.
    columns: (u32, u32),
    /// Its first and last record.
    rows: (u32, u32),
    held: &'a HeldCells<'a>,
}

/// What the formulas of a row of a table read of the rows above it.
#[derive(Default)]
struct Above {
    /// Its formulas that total those rows, each with its cell.
    totals: Vec<(String, String)>,
    /// The first and last row of each range its formulas read there.
    read: Vec<(u32, u32)>,
}

impl Above {
    fn is_total(&self) -> bool {
        !self.totals.is_empty()
    }
}

impl Records<'_> {
    /// What the formulas of the row `row` read of the rows above it.
    fn above(&self, row: u32) -> Result<Above> {
        static WHOLE: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r"(?i)^(SUM|SUBTOTAL|AGGREGATE|AVERAGE|COUNT|COUNTA|MAX|MIN|MEDIAN|PRODUCT)\([^()]*\)$",
            )
            .unwrap()
        });
        let formula = |row: u32, column: u32| {
            let cell = self.held.get(&(row, column))?;
            cell["formula"].as_str()
        };
        let mut found = Above::default();
        for column in self.columns.0..=self.columns.1 {
            let Some(text) = formula(row, column) else {
                continue;
            };
            // The formula of the record above, carried down, is a record's.
            let carried = formula(row - 1, column)
                .filter(|_| row > self.rows.0)
                .and_then(|above| excel::shift_relative(above, 1, 0).ok())
                .is_some_and(|carried| carried == text);
            if carried {
                continue;
            }
            // Cells of the records above it, and how many it reads of its own
            // column.
            let above = (self.rows.0, row - 1);
            let mut total = false;
            let (mut own, mut other) = (0, false);
            for reference in excel::referenced(text).unwrap_or_default() {
                let here = reference
                    .sheet
                    .as_deref()
                    .is_none_or(|sheet| sheet.eq_ignore_ascii_case(self.sheet));
                let Some((from, to)) = reference.rows.filter(|_| here) else {
                    other = true;
                    continue;
                };
                if from < above.0 || above.1 < to {
                    other = true;
                    continue;
                }
                found.read.push((from, to));
                total |= from < to;
                if reference.columns == Some((column, column)) {
                    own += to - from + 1;
                } else {
                    other = true;
                }
            }
            total |= !other && (own > 1 || own == 1 && WHOLE.is_match(text.trim()));
            if total {
                found
                    .totals
                    .push((address(column, row)?, format!("={text}")));
            }
        }
        Ok(found)
    }

    /// The first of the rows of totals the table ends with. A tax or a
    /// discount between a total and the total of both is none of the records:
    /// it follows the total the last one reads.
    fn first_total(&self) -> Result<Option<(u32, Above)>> {
        let mut first = None;
        let mut row = self.rows.1;
        while row > self.rows.0 {
            let above = self.above(row)?;
            let mut read = None;
            for (from, _) in &above.read {
                if read.is_none_or(|read| from < read) && self.above(*from)?.is_total() {
                    read = Some(from);
                }
            }
            if let Some(&read) = read {
                let mut follows = !above.is_total();
                for (from, to) in &above.read {
                    for row in *from.max(&(read + 1))..=*to {
                        follows = follows || !self.above(row)?.is_total();
                    }
                }
                if follows {
                    row = read;
                    continue;
                }
            }
            if !above.is_total() {
                break;
            }
            first = Some((row, above));
            row -= 1;
        }
        Ok(first)
    }

    /// Refuses records under a row that totals those above it: they would
    /// take its formulas, and it would leave them out.
    fn ensure_no_total(&self, id: &str) -> Result<()> {
        let Some((row, Above { totals, .. })) = self.first_total()? else {
            return Ok(());
        };
        let listed: Vec<Value> = totals
            .iter()
            .map(|(cell, formula)| json!({"cell":cell,"formula":formula}))
            .collect();
        Err(Rejection(json!({"code":"total_row","message":format!(
            "row {row} totals the records above it ({} {}), so records under it would stay out of the total and take its formula; insert them above it (documents rows insert {} --sheet {} --before {row} --values <file> --reason <why>) and then write their rows into the total's formula (documents values)",
            totals[0].0, totals[0].1, command_word(id), command_word(self.sheet)
        ),"row":row,"totals":listed,"last_record":row - 1})).into())
    }

    /// A warning when the last record is named as a total is, though no
    /// formula of it totals the records, or is a note under a total.
    fn total_label(&self) -> Result<Option<String>> {
        let row = self.rows.1;
        if row <= self.rows.0 {
            return Ok(None);
        }
        let held: Vec<&Value> = (self.columns.0..=self.columns.1)
            .filter_map(|column| self.held.get(&(row, column)).copied())
            .collect();
        if held.len() == 1 && self.columns.0 < self.columns.1 && self.above(row - 1)?.is_total() {
            let total = row - 1;
            return Ok(Some(format!(
                "the records went under row {row}, right under row {total}, which totals the records above it; if they belong to that total, take them back (documents operations remove) and insert them above it (documents rows insert --before {total})"
            )));
        }
        let Some(first) = held.iter().find_map(|cell| cell["value"].as_str()) else {
            return Ok(None);
        };
        let label: String = first.split_whitespace().collect();
        let total = [
            "合計",
            "総計",
            "小計",
            "計",
            "total",
            "grandtotal",
            "subtotal",
        ]
        .contains(&label.to_lowercase().as_str());
        Ok(total.then(|| {
            format!(
                "the records went under row {row}, which begins with {label}; if that row totals the records, take them back (documents operations remove) and insert them above it (documents rows insert --before {row})"
            )
        }))
    }

    /// A warning when formulas of the workbook read the records down to the
    /// last and no further: rows inserted under it are none of theirs, as in
    /// Excel. `sheets` are its worksheets, this one named `name` in them.
    fn read_to_the_end(&self, sheets: &[Value], name: &str) -> Result<Option<String>> {
        let last = self.rows.1;
        let digits = last.to_string();
        let mut cells = vec![];
        for sheet in sheets {
            let own = sheet["name"] == name;
            for cell in array(&sheet["cells"])? {
                // Read where the row is named at all.
                let Some(formula) = cell["formula"].as_str().filter(|f| f.contains(&digits)) else {
                    continue;
                };
                let (column, row) = excel::coordinate(string(&cell["address"])?)?;
                let inside = |(from, to): (u32, u32), at: u32| from <= at && at <= to;
                if own && inside(self.rows, row) && inside(self.columns, column) {
                    continue;
                }
                let ends = excel::referenced(formula)
                    .unwrap_or_default()
                    .iter()
                    .any(|reference| {
                        reference
                            .sheet
                            .as_deref()
                            .map_or(own, |sheet| sheet.eq_ignore_ascii_case(name))
                            && reference.rows.is_some_and(|(from, to)| {
                                to == last && (from < to || self.rows.0 == last)
                            })
                            && reference.columns.is_some_and(|(from, to)| {
                                from <= self.columns.1 && self.columns.0 <= to
                            })
                    });
                if ends {
                    let sheet = sheet["name"].as_str().unwrap_or_default();
                    cells.push(format!(
                        "{sheet}!{} (={formula})",
                        string(&cell["address"])?
                    ));
                }
            }
        }
        if cells.is_empty() {
            return Ok(None);
        }
        let more = cells.len().saturating_sub(LISTED_CELLS);
        cells.truncate(LISTED_CELLS);
        if more > 0 {
            cells.push(format!("and {more} more"));
        }
        Ok(Some(format!(
            "formulas read the records down to row {last} and leave the new ones out, as in Excel: {}; write the new last row into those that should take them in (documents values)",
            cells.join(", ")
        )))
    }
}

/// The cells of the worksheet `shown` holding a value or a formula.
fn held_cells(shown: &Value) -> Result<HeldCells<'_>> {
    let mut held = HeldCells::new();
    for cell in array(&shown["cells"])? {
        if cell["value"].is_null() && cell["formula"].is_null() {
            continue;
        }
        let (column, row) = excel::coordinate(string(&cell["address"])?)?;
        held.insert((row, column), cell);
    }
    Ok(held)
}

/// What the IDs of the operations of a table start with: `given`, or
/// `<prefix>-<n>` by the first number none recorded or applied before starts
/// with.
fn id_base(dir: &Path, recorded: &[Value], given: Option<&str>, prefix: &str) -> Result<String> {
    if let Some(given) = given {
        identifier(given).map_err(|_| {
            rejection(
                "invalid_operation_id",
                format!("--id {given} must match ^[a-zA-Z0-9][a-zA-Z0-9_-]*$"),
            )
        })?;
        return Ok(given.to_owned());
    }
    next_unapplied_id(dir, recorded, prefix)
}

/// The operation `kind` taking links, notes or rules away from the cells `range` of
/// `sheet`, for the table whose operation IDs start with `id_base`.
fn cleared(sheet: &str, kind: &str, range: &str, id_base: &str, reason: &str) -> CellSetting {
    CellSetting::Object(Box::new(ObjectRequest {
        sheet: sheet.into(),
        range: range.into(),
        kind: kind.into(),
        settings: json!({}),
        id: Some(format!("{id_base}-{}", kind.replace('_', "-"))),
        reason: reason.into(),
        base: None,
        dry_run: false,
    }))
}

/// Whether the rows `first..=last` of `sheet` have a look rows inserted like
/// them do not take: rows an insertion left without a format, or cells one of
/// the operations `recorded` copied formats to, merged or took apart.
fn formatted_since(
    sheet: &str,
    (first, last): (u32, u32),
    recorded: &[Value],
    structural: &[excel::StructuralOperation],
) -> Result<bool> {
    let moves: HashMap<&str, &excel::StructuralOperation> =
        structural.iter().map(|o| (o.id.as_str(), o)).collect();
    // The rows as each operation found them, from the last recorded on.
    let mut rows: Vec<u32> = (first..=last).collect();
    for operation in recorded.iter().rev().filter(|o| o["sheet"] == sheet) {
        let inside = |(from, to): (u32, u32)| rows.iter().any(|row| (from..=to).contains(row));
        if let Some(moved) = operation["id"].as_str().and_then(|id| moves.get(id)) {
            if moved.whole() && moved.row_operation() {
                let inserted = (moved.at, moved.at + moved.count - 1);
                if moved.insertion() && moved.style_from.is_none() && inside(inserted) {
                    return Ok(true);
                }
                rows.retain_mut(|row| {
                    let found = excel::original_position(*row, &[*moved], true);
                    *row = found.unwrap_or(*row);
                    found.is_some()
                });
            }
            continue;
        }
        let place = |key: &str| operation[key].as_str().and_then(span_of);
        let over = match operation["kind"].as_str() {
            Some("copy_cells") => place("range")
                .zip(place("to"))
                .map(|((_, from), (_, to))| (to.0, to.0 + from.1 - from.0)),
            Some("format_cells") if !operation["merge"].is_null() => {
                place("range").map(|(_, rows)| rows)
            }
            _ => None,
        };
        if over.is_some_and(inside) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The rows of the original the rows `first..=last` of `sheet` have their
/// formats of, as `--style-from` names them; none where they are not beside
/// one another in the original.
fn style_rows(
    sheet: &str,
    (first, last): (u32, u32),
    operations: &[excel::StructuralOperation],
) -> Result<Option<String>> {
    let mut rows = vec![];
    for row in first..=last {
        let (key, _, _) = super::copy_edit::keys_at(sheet, (1, row), operations)?;
        let original = excel::original_line(&key, true);
        let inserted = || {
            let (id, number) = key.rsplit_once('-')?;
            let operation = operations.iter().find(|operation| operation.id == id)?;
            let offset = number.parse::<u32>().ok()?.checked_sub(1)?;
            Some(operation.style_from? + offset % operation.style_rows.max(1))
        };
        let Some(row) = original.or_else(inserted) else {
            return Ok(None);
        };
        rows.push(row);
    }
    let beside = rows.windows(2).all(|pair| pair[0] + 1 == pair[1]);
    Ok(match (rows.first(), rows.last()) {
        (Some(first), Some(last)) if beside => Some(format!("r{first}:r{last}")),
        _ => None,
    })
}

/// How many edits the value request `request` holds.
fn edits_len(request: &Value) -> usize {
    request["edits"].as_array().map_or(0, Vec::len)
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn table(at: &str) -> TableRequest {
        TableRequest {
            sheet: "S".into(),
            at: at.into(),
            columns: vec!["名称".into(), "値".into()],
            rows: vec![vec![json!("甲"), json!(1)], vec![json!("乙"), Value::Null]],
            like: None,
            make_room: false,
            id: Some("t".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        }
    }

    fn records(values: Value) -> RecordsRequest {
        RecordsRequest {
            sheet: "S".into(),
            header: "A1:C1".into(),
            records: array(&values)
                .unwrap()
                .iter()
                .map(|record| record.as_object().unwrap().clone())
                .collect(),
            id: Some("r".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        }
    }

    #[test]
    fn a_record_giving_a_heading_twice_is_refused() {
        let project = Project::orders();
        let given = records(json!([{"品名":"a"}, {"品名":"b"," 品名":"c"}]));
        let refusal = refused(project.store.add_records(BOOK, false, &given));
        assert_eq!(refusal["code"], "invalid_values", "{refusal}");
        let message = refusal["message"].as_str().unwrap();
        assert!(message.contains("record 2 gives the heading 品名 twice"));
    }

    #[test]
    fn a_table_below_the_last_value_is_laid_in_the_free_cells_there() {
        let project = Project::orders();
        let report = project.store.add_table(BOOK, false, &table("A7")).unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(report["room"], "free_cells");
        assert_eq!(
            report["table"],
            json!({"range":"A7:B9","header":"A7:B7","rows":2,"columns":["名称","値"]})
        );
        assert_eq!(report["inserted_rows"], Value::Null);
        assert_eq!(report["values"], 5, "a null leaves its cell empty");
        let operations = ["t-borders", "t-header"];
        assert_eq!(report["operations"], json!(operations));
        assert_eq!(project.operation_ids(), operations);
        assert_eq!(
            project.shown("S")[9..],
            ["A5=備考", "A7=名称", "B7=値", "A8=甲", "B8=1", "A9=乙"]
        );
        assert_eq!(report["content"], project.content());
    }

    #[test]
    fn a_table_in_free_cells_adds_no_rows() {
        let project = Project::workbook(&book(&cells(&[("A1", "左"), ("D9", "右下")])));
        let report = project.store.add_table(BOOK, false, &table("A3")).unwrap();
        assert_eq!(report["room"], "free_cells");
        assert_eq!(report["inserted_rows"], Value::Null);
        assert_eq!(report["operations"], json!(["t-borders", "t-header"]));
        assert_eq!(
            project.shown("S"),
            [
                "A1=左",
                "A3=名称",
                "B3=値",
                "A4=甲",
                "B4=1",
                "A5=乙",
                "D9=右下"
            ]
        );
    }

    #[test]
    fn a_place_holding_values_is_refused_with_a_free_one() {
        let project = Project::orders();
        let before = project.files();
        let refusal = refused(project.store.add_table(BOOK, false, &table("A2")));
        assert_eq!(refusal["code"], "range_occupied");
        assert_eq!(refusal["cells"], json!(["A2", "B2", "A3", "B3"]));
        assert_eq!(refusal["free_at"], "A7");
        assert!(project.files() == before);
        // The place it names is free.
        let free = refusal["free_at"].as_str().unwrap();
        project.store.add_table(BOOK, false, &table(free)).unwrap();
    }

    #[test]
    fn a_merge_across_the_place_holds_it() {
        let content = format!(
            r#"{}<mergeCells count="1"><mergeCell ref="B3:B8"/></mergeCells>"#,
            cells(&[("A1", "a"), ("A9", "z")])
        );
        let project = Project::workbook(&book(&content));
        let refusal = refused(project.store.add_table(BOOK, false, &table("A4")));
        assert_eq!(refusal["code"], "range_occupied");
        assert_eq!(refusal["merges"], json!(["B3:B8"]));
        assert_eq!(refusal["cells"], json!([]));
        // Rows inserted in the merge would make it higher, over the table.
        assert_eq!(refusal["not_moved"], json!(["B3:B8"]));
        let mut edit = table("A4");
        edit.make_room = true;
        let refusal = refused(project.store.add_table(BOOK, false, &edit));
        assert_eq!(refusal["not_moved"], json!(["B3:B8"]));
        assert_eq!(refusal["free_at"], "A11");
        // They move one beginning at the table's row, below the last value
        // too, where a place under it is free.
        let content = format!(
            r#"{}<mergeCells count="1"><mergeCell ref="A5:C6"/></mergeCells>"#,
            cells(&[("A1", "a"), ("C3", "z")])
        );
        let project = Project::workbook(&book(&content));
        let mut edit = table("A5");
        let refusal = refused(project.store.add_table(BOOK, false, &edit));
        assert_eq!(refusal["free_at"], "A8");
        assert_eq!(refusal["not_moved"], Value::Null);
        project.store.add_table(BOOK, false, &table("A8")).unwrap();
        edit.make_room = true;
        edit.id = Some("room".into());
        let report = project.store.add_table(BOOK, false, &edit).unwrap();
        assert_eq!(report["table"]["range"], "A5:B7");
    }

    #[test]
    fn a_sheet_holding_nothing_takes_a_table_anywhere() {
        // The sheet added stands before the others in the workbook written.
        let project = Project::workbook(
            &book(&cells(&[("A1", "a"), ("B9", "z")])).and_sheet("空", worksheet("<sheetData/>")),
        );
        project
            .store
            .add_worksheet(
                BOOK,
                false,
                &WorksheetEdit {
                    name: "新".into(),
                    from: None,
                    next_to: Some(("S".into(), false)),
                    id: None,
                    reason: "test".into(),
                    base: None,
                    dry_run: false,
                },
            )
            .unwrap();
        for (sheet, at) in [("空", "A1"), ("新", "C4")] {
            let mut edit = table(at);
            edit.sheet = sheet.into();
            edit.id = None;
            let report = project.store.add_table(BOOK, false, &edit).unwrap();
            assert_eq!(report["room"], "free_cells", "{sheet}");
            let refusal = refused(project.store.add_table(BOOK, false, &edit));
            assert_eq!(refusal["code"], "range_occupied", "{sheet}");
        }
        assert_eq!(project.shown("空")[..2], ["A1=名称", "B1=値"]);
        assert_eq!(project.shown("新")[..2], ["C4=名称", "D4=値"]);
        // Records go under the table of the sheet named, not of another.
        let mut edit = records(json!([{"値":5}]));
        (edit.sheet, edit.header) = ("新".into(), "C4:D4".into());
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["range"], "C7:D7");
    }

    #[test]
    fn a_table_lies_where_it_is_asked_for_past_rows_inserted_and_values_given() {
        let project = Project::orders();
        project
            .insert_rows("blank", Position::After("last".into()), 3)
            .unwrap();
        project
            .values(json!([{"sheet":"S","cell":"C8","before":null,"after":"注記"}]))
            .unwrap();
        for (at, range) in [("A7", "A7:B9"), ("A20", "A20:B22"), ("F10", "F10:G12")] {
            let mut edit = table(at);
            edit.id = None;
            let report = project.store.add_table(BOOK, false, &edit).unwrap();
            assert_eq!(report["table"]["range"], range);
        }
        let shown = project.shown("S");
        for cell in ["A5=備考", "A7=名称", "C8=注記", "A20=名称", "F10=名称"] {
            assert!(shown.contains(&cell.to_owned()), "{cell}: {shown:?}");
        }
    }

    #[test]
    fn room_made_for_a_table_moves_what_is_below_and_the_formulas_reading_it() {
        let project = Project::orders();
        let mut edit = table("A2");
        edit.make_room = true;
        let report = project.store.add_table(BOOK, false, &edit).unwrap();
        assert_eq!(report["room"], "rows_inserted");
        // Three rows of the table and the blank one under it.
        assert_eq!(report["inserted_rows"], json!({"first":2,"last":5}));
        assert_eq!(
            project.shown("S")[3..],
            [
                "A2=名称",
                "B2=値",
                "A3=甲",
                "B3=1",
                "A4=乙",
                "A6=りんご",
                "B6=2",
                "C6==B6*10",
                "A7=みかん",
                "B7=3",
                "C7==B7*10",
                "A9=備考"
            ]
        );
        assert_eq!(project.shown("T"), ["A1==S!C7"]);
    }

    #[test]
    fn formats_like_another_table_are_copied_row_by_row() {
        let project = Project::orders();
        let mut edit = table("A7");
        edit.columns.push("単位".into());
        for row in &mut edit.rows {
            row.push(json!("個"));
        }
        // Two columns named for three: the last is taken for the third too.
        edit.like = Some("A1:B2".into());
        project.store.add_table(BOOK, false, &edit).unwrap();
        let operations = project.store.operations(BOOK, false).unwrap();
        let copies: Vec<(&str, &str)> = operations
            .iter()
            .filter(|operation| operation["kind"] == "copy_cells")
            .map(|operation| {
                (
                    operation["range"].as_str().unwrap(),
                    operation["to"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            copies,
            [
                ("A1:B1", "A7"),
                ("B1", "C7"),
                ("A2:B2", "A8"),
                ("B2", "C8"),
                ("A2:B2", "A9"),
                ("B2", "C9"),
            ]
        );
    }

    /// On a form laid out on a grid each heading takes the columns of one
    /// heading of the table named, and no merge copied hides a value.
    #[test]
    fn a_table_like_one_of_merged_columns_is_merged_as_it_is() {
        let form = |merges: &[&str]| {
            let merged: String = merges
                .iter()
                .map(|range| format!(r#"<mergeCell ref="{range}"/>"#))
                .collect();
            let held = [("A3", "項目"), ("D3", "型"), ("A4", "a"), ("D4", "b")];
            Project::workbook(&book(&format!(
                r#"{}<mergeCells>{merged}</mergeCells>"#,
                cells(&held)
            )))
        };
        let project = form(&["A3:C3", "D3:E3", "A4:C4", "D4:E4"]);
        let mut edit = table("B8");
        edit.columns.push("注".into());
        for row in &mut edit.rows {
            row.push(json!("n"));
        }
        edit.like = Some("A3:D4".into());
        let report = project.store.add_table(BOOK, false, &edit).unwrap();
        assert_eq!(report["table"]["range"], "B8:H10");
        assert_eq!(
            project.shown("S")[4..],
            [
                "B8=名称",
                "E8=値",
                "G8=注",
                "B9=甲",
                "E9=1",
                "G9=n",
                "B10=乙",
                "G10=n"
            ]
        );
        let dir = project.store.document(BOOK).unwrap();
        let inspected = project.store.inspect(&dir, false).unwrap();
        let now = project.store.written_workbook(&dir, &inspected).unwrap();
        let shown = written_sheet(&now, &inspected, "S").unwrap();
        let merged: BTreeSet<String> = merges_of(&shown)
            .into_iter()
            .map(|span| range_of(span).unwrap())
            .collect();
        for row in 8..=10 {
            for columns in [("B", "D"), ("E", "F"), ("G", "H")] {
                let range = format!("{}{row}:{}{row}", columns.0, columns.1);
                assert!(merged.contains(&range), "{range}: {merged:?}");
            }
        }
        // Merged down, or the values not as the headings: no model.
        for merges in [&["A3:C4"][..], &["A3:C3", "A4:E4"]] {
            let project = form(merges);
            let before = project.files();
            let refusal = refused(project.store.add_table(BOOK, false, &edit));
            assert_eq!(refusal["code"], "invalid_range", "{merges:?}");
            assert!(project.files() == before);
        }
    }

    /// The merges of `S` as every pending change leaves them.
    fn merged(project: &Project) -> BTreeSet<String> {
        let sheets = project.store.shown_sheets(BOOK, false).unwrap();
        let merges = merges_of(&sheets[0]);
        merges.into_iter().map(|m| range_of(m).unwrap()).collect()
    }

    #[test]
    fn records_look_like_the_last_one_however_it_got_its_look() {
        // Copied from a form of merged columns.
        let content = format!(
            r#"{}<mergeCells><mergeCell ref="A1:B1"/><mergeCell ref="A2:B2"/></mergeCells>"#,
            cells(&[("A1", "項目"), ("A2", "a")])
        );
        let project = Project::workbook(&book(&content));
        let mut edit = table("A5");
        edit.like = Some("A1:B2".into());
        project.store.add_table(BOOK, false, &edit).unwrap();
        let mut more = records(json!([{"名称":"丙"},{"名称":"丁","値":4}]));
        more.header = "A5:D5".into();
        let report = project.store.add_records(BOOK, false, &more).unwrap();
        let operations = json!(["r-rows", "r-like-1", "r-like-2"]);
        assert_eq!(report["operations"], operations);
        assert_eq!(report["range"], "A8:D9");
        let ranges = merged(&project);
        for range in ["A8:B8", "C8:D8", "A9:B9", "C9:D9"] {
            assert!(ranges.contains(range), "{range}: {ranges:?}");
        }
        assert_eq!(project.shown("S")[7..], ["A8=丙", "A9=丁", "C9=4"]);

        // Laid in rows inserted, which have no format of their own.
        let project = Project::orders();
        let mut edit = table("A2");
        edit.make_room = true;
        project.store.add_table(BOOK, false, &edit).unwrap();
        more.header = "A2:B2".into();
        (more.id, more.dry_run) = (Some("one".into()), true);
        let report = project.store.add_records(BOOK, false, &more).unwrap();
        assert_eq!(report["operations"][1], "one-like-1");
        assert_eq!(report["range"], "A5:B6");
        assert_eq!(project.operation_ids().len(), 3);

        // The original's own look goes with the rows inserted.
        let project = Project::orders();
        let edit = records(json!([{"品名":"なし"}]));
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["operations"], json!(["r-rows"]));
    }

    #[test]
    fn a_table_takes_no_link_or_note_of_the_one_it_is_like() {
        let project = Project::orders();
        for (kind, range, settings) in [
            ("set_link", "B2", json!({"location":"T!A1"})),
            ("set_note", "A2", json!({"text":"確認中"})),
        ] {
            let edit = ObjectRequest {
                sheet: "S".into(),
                range: range.into(),
                kind: kind.into(),
                settings,
                id: None,
                reason: "test".into(),
                base: None,
                dry_run: false,
            };
            project.store.edit_cell_objects(BOOK, false, &edit).unwrap();
        }
        let mut edit = table("A7");
        edit.like = Some("A1:B2".into());
        project.store.add_table(BOOK, false, &edit).unwrap();
        let sheets = project.store.shown_sheets(BOOK, false).unwrap();
        for (list, place) in [("links", "range"), ("comments", "address")] {
            let held = array(&sheets[0][list]).unwrap();
            assert_eq!(held.len(), 1, "{held:?}");
            assert!(held[0][place].as_str().unwrap().ends_with('2'), "{held:?}");
        }
    }

    #[test]
    fn the_cells_of_an_excel_table_are_not_free() {
        let project = Project::workbook(&book(&cells(&[("A1", "k"), ("B1", "n"), ("A2", "a")])));
        let edit = ObjectRequest {
            sheet: "S".into(),
            range: "A1:B6".into(),
            kind: "make_table".into(),
            settings: json!({}),
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
        };
        project.store.edit_cell_objects(BOOK, false, &edit).unwrap();
        let refusal = refused(project.store.add_table(BOOK, false, &table("A4")));
        assert_eq!(refusal["code"], "range_occupied");
        assert_eq!(refusal["tables"], json!(["A1:B6"]));
        assert_eq!(refusal["not_moved"], json!(["A1:B6"]));
        assert_eq!(refusal["free_at"], "A8");
        project.store.add_table(BOOK, false, &table("A8")).unwrap();
    }

    #[test]
    fn the_rows_a_table_is_like_are_found_past_those_inserted_between_them() {
        let project = Project::orders();
        let mut edit = table("A2");
        edit.make_room = true;
        edit.like = Some("A1:B2".into());
        project.store.add_table(BOOK, false, &edit).unwrap();
        let operations = project.store.operations(BOOK, false).unwrap();
        let from: Vec<&str> = operations
            .iter()
            .filter(|operation| operation["kind"] == "copy_cells")
            .map(|operation| operation["range"].as_str().unwrap())
            .collect();
        // The heading row stays and the first record is four rows down.
        assert_eq!(from, ["A1:B1", "A6:B6", "A6:B6"]);
    }

    #[test]
    fn a_dry_run_reports_the_table_and_writes_nothing() {
        let project = Project::orders();
        let before = project.files();
        let mut edit = table("A7");
        edit.dry_run = true;
        let report = project.store.add_table(BOOK, false, &edit).unwrap();
        assert_eq!(report["state"], "planned");
        assert_eq!(report["table"]["range"], "A7:B9");
        assert_eq!(report["content"], project.content());
        assert!(project.files() == before);
    }

    #[test]
    fn a_table_given_again_under_its_id_changes_nothing() {
        let project = Project::orders();
        project.store.add_table(BOOK, false, &table("A7")).unwrap();
        let before = project.files();
        let report = project.store.add_table(BOOK, false, &table("A7")).unwrap();
        assert_eq!(
            report,
            json!({
                "state": "unchanged",
                "content": project.content(),
                "operations": ["t-borders", "t-header"],
            })
        );
        assert!(project.files() == before);
        // Without an ID it is another table, under a fresh one.
        let mut other = table("A12");
        other.id = None;
        let report = project.store.add_table(BOOK, false, &other).unwrap();
        assert_eq!(report["operations"][0], "table-1-borders");
    }

    #[test]
    fn requests_that_make_no_table_are_refused_before_anything_is_written() {
        let project = Project::orders();
        let before = project.files();
        type Change = fn(&mut TableRequest);
        let cases: [(&str, Change); 14] = [
            ("sheet_not_found", |t| t.sheet = "無い".into()),
            ("invalid_reason", |t| t.reason = " ".into()),
            ("base_changed", |t| t.base = Some("0".repeat(64))),
            ("invalid_values", |t| t.columns = vec![]),
            ("invalid_values", |t| t.columns[1] = " ".into()),
            ("invalid_values", |t| t.rows[1] = vec![json!("乙")]),
            ("invalid_values", |t| t.rows[0][1] = json!([1])),
            ("invalid_values", |t| {
                t.rows = vec![vec![json!("x"), json!(1)]; MOST_ROWS + 1];
            }),
            ("invalid_range", |t| t.at = "七".into()),
            ("invalid_range", |t| t.at = "XFD7".into()),
            ("invalid_range", |t| t.at = "A1048575".into()),
            ("invalid_range", |t| t.like = Some("A1:C1".into())),
            ("invalid_range", |t| t.like = Some("A1:?".into())),
            ("invalid_operation_id", |t| t.id = Some("a b".into())),
        ];
        for (number, (expected, change)) in cases.into_iter().enumerate() {
            let mut edit = table("A7");
            change(&mut edit);
            let got = code(project.store.add_table(BOOK, false, &edit));
            assert_eq!(got, expected, "case {number}");
        }
        assert!(project.files() == before);
    }

    #[test]
    fn records_go_under_the_last_one_with_its_formulas() {
        let project = Project::orders();
        let edit = records(json!([{"品名":"なし","数量":4},{" 品名 ":"もも","数量":null}]));
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(report["rows"], json!({"first":4,"last":5}));
        assert_eq!(report["range"], "A4:C5");
        assert_eq!(report["headings"], json!(["品名", "数量", "金額"]));
        assert_eq!(report["formulas_carried"], json!(["金額"]));
        assert_eq!(
            project.shown("S")[6..],
            [
                "A3=みかん",
                "B3=3",
                "C3==B3*10",
                "A4=なし",
                "B4=4",
                "C4==B4*10",
                "A5=もも",
                "C5==B5*10",
                "A7=備考"
            ]
        );
        assert_eq!(project.shown("T"), ["A1==S!C3"]);
    }

    /// Records laid out over two rows are followed to the end of the last,
    /// and new ones are laid out like it; a category merged down the records
    /// beside it is none.
    #[test]
    fn records_go_under_one_merged_down_several_rows() {
        let sheet = |held: &[(&str, &str)], merges: &[&str]| {
            let merged: String = merges
                .iter()
                .map(|range| format!(r#"<mergeCell ref="{range}"/>"#))
                .collect();
            Project::workbook(&book(&format!(
                r#"{}<mergeCells>{merged}</mergeCells>"#,
                cells(held)
            )))
        };
        let project = sheet(
            &[
                ("A1", "名"),
                ("B1", "数"),
                ("C1", "計"),
                ("A2", "a"),
                ("B2", "1"),
                ("C2", "=B2*2"),
                ("A4", "b"),
                ("B4", "2"),
                ("C4", "=B4*2"),
                ("A8", "注"),
            ],
            &["A2:A3", "B2:B3", "A4:A5", "B4:B5"],
        );
        let edit = records(json!([{"名":"c","数":3},{"名":"d"}]));
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["records"], 2);
        assert_eq!(report["range"], "A6:C9");
        // Once more, under the rows inserted.
        let mut again = records(json!([{"名":"e"}]));
        again.id = None;
        let report = project.store.add_records(BOOK, false, &again).unwrap();
        assert_eq!(report["range"], "A10:C11");
        assert_eq!(
            project.shown("S")[9..],
            [
                "A6=c",
                "B6=3",
                "C6==B6*2",
                "A8=d",
                "C8==B8*2",
                "A10=e",
                "C10==B10*2",
                "A14=注"
            ]
        );
        let operations = project.store.operations(BOOK, false).unwrap();
        for operation in &operations {
            assert_eq!(operation["style_from"], 4, "{operation}");
            assert_eq!(operation["style_rows"], 2, "{operation}");
            assert_eq!(operation["merges"], true, "{operation}");
        }
        let project = sheet(
            &[("A1", "分類"), ("B1", "名"), ("A2", "k"), ("B2", "a")],
            &["A2:A4"],
        );
        let mut edit = records(json!([{"分類":"m","名":"b"}]));
        edit.header = "A1:B1".into();
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["range"], "A5:B5");
    }

    #[test]
    fn a_column_the_records_give_takes_no_formula() {
        let project = Project::orders();
        let edit = records(json!([{"品名":"なし","金額":99}]));
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["formulas_carried"], json!([]));
        assert!(project.shown("S").contains(&"C4=99".to_owned()));
    }

    #[test]
    fn a_table_of_headings_alone_takes_its_first_record() {
        let project = Project::workbook(&book(&cells(&[("A1", "品名"), ("B1", "数量")])));
        let mut edit = records(json!([{"品名":"なし","数量":4}]));
        edit.header = "B1:A1".into();
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["range"], "A2:B2");
        assert_eq!(
            project.shown("S"),
            ["A1=品名", "B1=数量", "A2=なし", "B2=4"]
        );
    }

    #[test]
    fn a_dry_run_of_records_writes_nothing_and_a_repeat_changes_nothing() {
        let project = Project::orders();
        let before = project.files();
        let mut edit = records(json!([{"品名":"なし"}]));
        edit.dry_run = true;
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["state"], "planned");
        assert!(project.files() == before);
        edit.dry_run = false;
        project.store.add_records(BOOK, false, &edit).unwrap();
        let written = project.files();
        let again = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(again["state"], "unchanged");
        assert!(project.files() == written);
    }

    #[test]
    fn records_that_fit_no_table_are_refused() {
        let project = Project::orders();
        let before = project.files();
        let edit = records(json!([{"品名":"なし"},{"単価":1}]));
        let unknown = refused(project.store.add_records(BOOK, false, &edit));
        assert_eq!(unknown["code"], "unknown_heading");
        assert_eq!(unknown["headings"], json!(["品名", "数量", "金額"]));
        let message = unknown["message"].as_str().unwrap();
        assert!(message.starts_with("record 2 names 単価"), "{message}");
        type Change = fn(&mut RecordsRequest);
        let cases: [(&str, Change); 9] = [
            ("sheet_not_found", |r| r.sheet = "無い".into()),
            ("invalid_reason", |r| r.reason = String::new()),
            ("base_changed", |r| r.base = Some("0".repeat(64))),
            ("invalid_values", |r| r.records = vec![]),
            ("invalid_values", |r| {
                r.records[0].insert("数量".into(), json!({"a":1}));
            }),
            ("invalid_range", |r| r.header = "見出し".into()),
            ("invalid_range", |r| r.header = "A1:C2".into()),
            // D1 holds no heading.
            ("invalid_range", |r| r.header = "A1:D1".into()),
            ("invalid_operation_id", |r| r.id = Some("-".into())),
        ];
        for (number, (expected, change)) in cases.into_iter().enumerate() {
            let mut edit = records(json!([{"品名":"なし"}]));
            change(&mut edit);
            let got = code(project.store.add_records(BOOK, false, &edit));
            assert_eq!(got, expected, "case {number}");
        }
        assert!(project.files() == before);
    }

    #[test]
    fn a_heading_given_to_two_columns_names_neither() {
        let project = Project::workbook(&book(&cells(&[("A1", "値"), ("B1", "値")])));
        let mut edit = records(json!([{"値":1}]));
        edit.header = "A1:B1".into();
        let refusal = refused(project.store.add_records(BOOK, false, &edit));
        assert_eq!(refusal["code"], "invalid_range");
        let message = refusal["message"].as_str().unwrap();
        assert!(message.contains("the heading 値 is given to two columns"));
    }

    /// What is recorded under an ID is given again only as it was: another
    /// table, a part of the ID or records changed since are no repeat.
    #[test]
    fn an_id_recorded_answers_only_to_what_it_was_given_for() {
        let project = Project::orders();
        let mut first = table("A7");
        first.id = Some("t-2".into());
        project.store.add_table(BOOK, false, &first).unwrap();
        // The ID another begins with is free.
        let report = project.store.add_table(BOOK, false, &table("A12")).unwrap();
        assert_eq!(report["state"], "written");
        let before = project.files();
        type Change = fn(&mut TableRequest);
        let cases: [Change; 5] = [
            |t| t.at = "A20".into(),
            |t| t.rows[0][1] = json!(5),
            |t| t.columns[1] = "数".into(),
            |t| t.reason = "other".into(),
            |t| t.like = Some("A1:C2".into()),
        ];
        for (number, change) in cases.into_iter().enumerate() {
            let mut other = table("A12");
            change(&mut other);
            let refusal = refused(project.store.add_table(BOOK, false, &other));
            assert_eq!(refusal["code"], "operation_id_conflict", "case {number}");
            assert_eq!(refusal["recorded"][0]["id"], "t-borders");
        }
        let mut row = records(json!([{"品名":"なし","数量":4}]));
        row.id = Some("t".into());
        let refusal = project.store.add_records(BOOK, false, &row);
        assert_eq!(code(refusal), "operation_id_conflict");
        assert!(project.files() == before);

        // Rows inserted after between the two move the table and change
        // nothing of it; a value written over does.
        row.id = Some("r".into());
        project.store.add_records(BOOK, false, &row).unwrap();
        project
            .insert_rows("above", Position::After("r5".into()), 2)
            .unwrap();
        for state in [
            project.store.add_records(BOOK, false, &row),
            project.store.add_table(BOOK, false, &table("A12")),
        ] {
            assert_eq!(state.unwrap()["state"], "unchanged");
        }
        row.records[0].insert("数量".into(), json!(5));
        let refusal = project.store.add_records(BOOK, false, &row);
        assert_eq!(code(refusal), "operation_id_conflict");
    }

    /// Records stay out from under a row that totals those above it; one
    /// that only reads so, and a formula that ends at the old last record,
    /// are told of.
    #[test]
    fn records_do_not_go_under_a_total() {
        let table = |extra: &[(&str, &str)]| {
            let mut held = vec![
                ("A1", "品名"),
                ("B1", "数量"),
                ("C1", "金額"),
                ("A2", "a"),
                ("B2", "2"),
                ("C2", "=B2*10"),
                ("A3", "b"),
                ("B3", "3"),
                ("C3", "=B3*10"),
            ];
            held.extend(extra);
            Project::workbook(&book(&cells(&held)))
        };
        let edit = records(json!([{"品名":"c","数量":4}]));
        for total in ["=SUM(C2:C3)", "=C2+C3"] {
            let project = table(&[("A4", "合計"), ("C4", total)]);
            let before = project.files();
            let refusal = refused(project.store.add_records(BOOK, false, &edit));
            assert_eq!(refusal["code"], "total_row", "{total}");
            assert_eq!(refusal["row"], 4);
            assert_eq!(refusal["last_record"], 3);
            assert_eq!(refusal["totals"][0]["cell"], "C4");
            assert!(project.files() == before);
        }
        // The tax and the discount between two totals are no records.
        for (last, rows) in [
            ("5", &[("A5", "消費税"), ("C5", "=ROUND(C4*0.1,0)")][..]),
            (
                "6",
                &[("A5", "消費税"), ("C5", "=C4*0.1"), ("C6", "=C4+C5")],
            ),
            ("6", &[("A5", "値引"), ("C5", "-5"), ("C6", "=C4+C5")]),
            ("6", &[("A5", "値引"), ("C5", "-5"), ("C6", "=SUM(C4:C5)")]),
        ] {
            let mut held = vec![("A4", "小計"), ("C4", "=SUM(C2:C3)")];
            held.extend(rows);
            let refusal = refused(table(&held).store.add_records(BOOK, false, &edit));
            assert_eq!(refusal["row"], 4, "to row {last}: {refusal}");
        }
        // The records of a group stand between two totals.
        let project = table(&[
            ("A4", "小計"),
            ("C4", "=SUM(C2:C3)"),
            ("A5", "d"),
            ("C5", "=B5*10"),
            ("A6", "小計"),
            ("C6", "=SUM(C5:C5)"),
            ("A7", "総計"),
            ("C7", "=C4+C6"),
        ]);
        let refusal = refused(project.store.add_records(BOOK, false, &edit));
        assert_eq!(refusal["row"], 6, "{refusal}");
        // A running balance reads the record above it and is none.
        let project = table(&[("A4", "c"), ("C4", "=C3+B4")]);
        project.store.add_records(BOOK, false, &edit).unwrap();

        let warned = |project: &Project, told: &str| {
            let report = project.store.add_records(BOOK, false, &edit).unwrap();
            let warnings = report["warnings"].to_string();
            assert!(warnings.contains(told), "{told}: {report}");
        };
        warned(&table(&[("A4", "合計"), ("B4", "5")]), "begins with 合計");
        let noted = [("A4", "合計"), ("C4", "=SUM(C2:C3)"), ("A5", "※税抜")];
        warned(&table(&noted), "rows insert --before 4");
        warned(&table(&[("E1", "=SUM(C2:C3)")]), "S!E1 (=SUM(C2:C3))");
        let report = Project::orders()
            .store
            .add_records(BOOK, false, &edit)
            .unwrap();
        assert!(report.get("warnings").is_none(), "{report}");
    }

    /// A table of the original over `range`, with `attributes`, on the cells
    /// `held`.
    fn excel_table(held: &[(&str, &str)], range: &str, attributes: &str) -> Project {
        const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        Project::workbook(
            &book(&format!(
                r#"{}<tableParts count="1"><tablePart r:id="t1"/></tableParts>"#,
                cells(held)
            ))
            .part(
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="t1" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#),
            )
            .part(
                "xl/tables/table1.xml",
                format!(r#"<table xmlns="{MAIN}" id="1" name="T" displayName="T" ref="{range}"{attributes}><autoFilter ref="A1:B3"/><tableColumns count="2"><tableColumn id="1" name="k"/><tableColumn id="2" name="n"/></tableColumns></table>"#),
            ),
        )
    }

    /// An Excel table takes the records in, above its totals row, whatever
    /// lies right under it.
    #[test]
    fn records_of_an_excel_table_are_inside_it() {
        let held = [
            ("A1", "k"),
            ("B1", "n"),
            ("A2", "a"),
            ("B2", "1"),
            ("A3", "b"),
            ("B3", "2"),
        ];
        let mut edit = records(json!([{"k":"c","n":3}]));
        edit.header = "A1:B1".into();
        let project = excel_table(&held, "A1:B3", "");
        project.store.add_records(BOOK, false, &edit).unwrap();
        edit.id = None;
        project.store.add_records(BOOK, false, &edit).unwrap();
        let table = project.part("xl/tables/table1.xml");
        assert!(table.contains(r#"displayName="T" ref="A1:B5""#), "{table}");
        assert!(table.contains(r#"<autoFilter ref="A1:B5"/>"#), "{table}");

        let mut held = held.to_vec();
        held.extend([("A4", "計"), ("B4", "=SUBTOTAL(109,T[n])"), ("A5", "注")]);
        let project = excel_table(&held, "A1:B4", r#" totalsRowCount="1""#);
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["range"], "A4:B4");
        let table = project.part("xl/tables/table1.xml");
        assert!(table.contains(r#" ref="A1:B5""#), "{table}");
        assert!(table.contains(r#"<autoFilter ref="A1:B4"/>"#), "{table}");
        assert_eq!(
            project.shown("S")[6..],
            ["A4=c", "B4=3", "A5=計", "B5==SUBTOTAL(109,T[n])", "A6=注"]
        );
    }

    /// Rows inserted right under an Excel table become its rows once they
    /// hold something, so no other table is laid in them.
    #[test]
    fn rows_right_under_an_excel_table_are_its_own() {
        let held = [("A1", "k"), ("B1", "n"), ("A3", "b"), ("A5", "注")];
        let project = excel_table(&held, "A1:B3", "");
        let mut edit = table("A4");
        edit.make_room = true;
        let refusal = refused(project.store.add_table(BOOK, false, &edit));
        assert_eq!(refusal["code"], "range_occupied");
        assert_eq!(refusal["not_moved"], json!(["A1:B3"]));
        let range = |project: &Project| {
            let table = project.part("xl/tables/table1.xml");
            let (_, rest) = table.split_once(r#"displayName="T" ref=""#).unwrap();
            rest.split('"').next().unwrap().to_owned()
        };
        project
            .insert_rows("one", Position::After("r3".into()), 1)
            .unwrap();
        assert_eq!(range(&project), "A1:B3");
        project
            .values(json!([{"sheet":"S","cell":"A4","before":null,"after":"c"}]))
            .unwrap();
        assert_eq!(range(&project), "A1:B4");
    }

    /// Under headings alone nothing tells what the values are or look like:
    /// they stay as given, and take only the lines of the headings.
    #[test]
    fn records_under_headings_alone_are_no_headings() {
        let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border><border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="1" xfId="0"/></cellXfs></styleSheet>"#;
        let content = cells(&[("A1", "名"), ("B1", "数"), ("C1", "日"), ("A3", "注")])
            .replace(r#"1" t="#, r#"1" s="1" t="#);
        let project = Project::workbook(&book(&content).styles(styles));
        let edit = records(json!([{"名":"a","数":4,"日":"2026/01/02"},{"名":5}]));
        let report = project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(report["converted"], Value::Null);
        assert_eq!(report["operations"], json!(["r-rows", "r-borders"]));
        let sheets = project.store.shown_sheets(BOOK, false).unwrap();
        let cell = |address: &str| {
            let cells = array(&sheets[0]["cells"]).unwrap();
            cells.iter().find(|c| c["address"] == address).unwrap()["value"].clone()
        };
        assert_eq!(cell("B2"), json!(4));
        assert_eq!(cell("C2"), json!("2026/01/02"));
        assert_eq!(cell("A3"), json!(5));
        let written = project.part("xl/worksheets/sheet1.xml");
        assert!(!written.contains(r#"r="A2" s="1""#), "{written}");

        // Rows inserted by the headings read no type from them either.
        let project = Project::workbook(&book(&content).styles(styles));
        project
            .rows(
                "i",
                EditKind::Insert {
                    position: Position::After("1".into()),
                    count: None,
                    style_from: None,
                    no_merges: false,
                    values: Some(json!([{"名":"a","数":4}])),
                },
            )
            .unwrap();
        let sheets = project.store.shown_sheets(BOOK, false).unwrap();
        let cells = array(&sheets[0]["cells"]).unwrap();
        let four = cells.iter().find(|c| c["address"] == "B2").unwrap();
        assert_eq!(four["value"], json!(4));
    }

    /// A heading that begins left of the range named, in a merge, is its
    /// first column's, as the merge shows it there.
    #[test]
    fn a_heading_merged_from_left_of_the_range_names_its_column() {
        let project = Project::workbook(&book(&format!(
            r#"{}<mergeCells><mergeCell ref="A1:B1"/><mergeCell ref="A2:B2"/></mergeCells>"#,
            cells(&[("A1", "k"), ("C1", "n"), ("A2", "a"), ("C2", "1")])
        )));
        let mut edit = records(json!([{"k":"b","n":2}]));
        edit.header = "B1:C1".into();
        project.store.add_records(BOOK, false, &edit).unwrap();
        assert_eq!(project.shown("S")[4..], ["A3=b", "C3=2"]);
    }

    /// Where a VBA project keeps the addresses in its code, the rows go in
    /// once that is accepted, as with rows insert.
    #[test]
    fn rows_of_tables_go_into_a_workbook_with_macros_once_accepted() {
        let project = Project::workbook(&orders().part("xl/vbaProject.bin", "opaque"));
        let mut edit = records(json!([{"品名":"なし"}]));
        let refusal = refused(project.store.add_records(BOOK, false, &edit));
        assert_eq!(refusal["code"], "vba_not_updated");
        edit.vba_unchanged = true;
        project.store.add_records(BOOK, false, &edit).unwrap();
        let mut laid = table("A2");
        laid.make_room = true;
        assert_eq!(
            code(project.store.add_table(BOOK, false, &laid)),
            "vba_not_updated"
        );
        laid.vba_unchanged = true;
        project.store.add_table(BOOK, false, &laid).unwrap();
        for operation in &project.store.operations(BOOK, false).unwrap() {
            if operation["kind"] == "insert_rows" {
                assert_eq!(operation["vba_unchanged"], true, "{operation}");
            }
        }
    }
}
