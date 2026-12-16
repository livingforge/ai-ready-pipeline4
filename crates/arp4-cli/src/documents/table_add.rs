//! A table laid on an Excel worksheet: a row of headings and rows of values
//! from a top left cell, with lines around its cells. It goes into free
//! cells, below the sheet's last value in rows added for it, or, when the
//! place holds something and room is asked for, into rows inserted there.
//! The rows, the values and the formats are recorded as the operations and
//! value edits the other commands record, together or not at all.
use super::format_edit::FormatRequest;
use super::move_edit::{restore, snapshot};
use super::sheet_edit::{Axis, EditKind, Position, SheetEdit, base_changed, rejection};
use super::*;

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
}

/// The most rows of values a table is laid with at once.
const MOST_ROWS: usize = 500;

/// Where the table's rows come from.
#[derive(Clone, Copy, PartialEq)]
enum Room {
    /// Free cells of the sheet.
    Free,
    /// Rows added below the sheet's last value, after `gap` empty ones.
    Below { gap: u32 },
    /// Rows inserted at the table's top row.
    Inserted,
}

fn address(column: u32, row: u32) -> Result<String> {
    Ok(format!("{}{row}", excel::column_name(column)?))
}

impl Store {
    /// Lays a table on a sheet of an adopted workbook, or of the proposal of
    /// `id`. A place holding values, merges or drawings is refused with what
    /// it holds and a free place, unless room is made for the table.
    pub fn add_table(&self, id: &str, proposal: bool, edit: &TableRequest) -> Result<Value> {
        let dir = if proposal {
            self.proposal(id)?
        } else {
            self.document(id)?
        };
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
        let Some(index) = extraction
            .sheets
            .iter()
            .position(|sheet| sheet["name"] == edit.sheet.as_str())
        else {
            let names: Vec<_> = extraction
                .sheets
                .iter()
                .map(|s| s["name"].clone())
                .collect();
            return Err(Rejection(json!({"code":"sheet_not_found","message":format!("no worksheet {} in this workbook",edit.sheet),"sheets":names})).into());
        };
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
        let height = u32::try_from(edit.rows.len() + 1)?;
        let right = left + u32::try_from(width)? - 1;
        if right > 16_384 || top + height - 1 > 1_048_576 {
            return Err(rejection(
                "invalid_range",
                "the table reaches past the sheet's last column or row",
            ));
        }
        // The formats of another table: its first two rows, as wide as this.
        let like = edit
            .like
            .as_deref()
            .map(|text| -> Result<(u32, u32, u32)> {
                let (start, end) = text.split_once(':').unwrap_or((text, text));
                let (Ok(a), Ok(b)) = (excel::coordinate(start), excel::coordinate(end)) else {
                    return Err(rejection(
                        "invalid_range",
                        format!("--like {text} is no range of cells, such as B3:E5"),
                    ));
                };
                let (first, last) = (a.0.min(b.0), a.0.max(b.0));
                let rows = (a.1.min(b.1), a.1.max(b.1));
                if rows.1 == rows.0 {
                    return Err(rejection(
                        "invalid_range",
                        format!(
                            "--like {text} gives the formats of a table by two rows: its heading row and its first row of values, such as B3:E4"
                        ),
                    ));
                }
                Ok((first, rows.0, last - first + 1))
            })
            .transpose()?;
        let mappings = read_mappings(&dir.join("mappings.yml"))?;
        let recorded = array(&mappings["operations"])?.clone();
        let id_base = match &edit.id {
            Some(given) => {
                identifier(given).map_err(|_| {
                    rejection(
                        "invalid_operation_id",
                        format!("--id {given} must match ^[a-zA-Z0-9][a-zA-Z0-9_-]*$"),
                    )
                })?;
                // The operations of a table laid before under this ID.
                if recorded.iter().any(|operation| {
                    operation["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with(&format!("{given}-")))
                }) {
                    return Ok(json!({"state":"unchanged","content":inspected.fingerprint}));
                }
                given.clone()
            }
            // The first base no operation recorded starts with.
            None => (1..)
                .map(|number| format!("table-{number}"))
                .find(|base| {
                    !recorded.iter().any(|operation| {
                        operation["id"]
                            .as_str()
                            .is_some_and(|id| id == base || id.starts_with(&format!("{base}-")))
                    })
                })
                .context("table operation ID")?,
        };
        // What the sheet holds where every pending change leaves it.
        let now = self
            .written_workbook(&dir, &inspected)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        let shown = &now.sheet_values()[index];
        let within = |column: u32, row: u32| {
            (left..=right).contains(&column) && (top..top + height).contains(&row)
        };
        let (mut last_row, mut last_column) = (0, 0);
        let mut cells = vec![];
        for cell in array(&shown["cells"])? {
            if cell["value"].is_null() && cell["formula"].is_null() {
                continue;
            }
            let (column, row) = excel::coordinate(string(&cell["address"])?)?;
            last_row = last_row.max(row);
            last_column = last_column.max(column);
            if within(column, row) {
                cells.push(cell["address"].clone());
            }
        }
        let merges: Vec<&Value> = shown["merges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|merge| {
                merge
                    .as_str()
                    .and_then(|range| range.split_once(':'))
                    .and_then(|(a, b)| {
                        Some((excel::coordinate(a).ok()?, excel::coordinate(b).ok()?))
                    })
                    .is_some_and(|(a, b)| {
                        a.0 <= right && left <= b.0 && a.1 < top + height && top <= b.1
                    })
            })
            .collect();
        let drawings: Vec<&Value> = shown["drawings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|drawing| drawing["group"].is_null())
            .filter(|drawing| {
                super::drawing_add::reach(&drawing["anchor"]).is_some_and(|reach| {
                    reach[0] < u64::from(right)
                        && u64::from(left) <= reach[2] + 1
                        && reach[1] < u64::from(top + height - 1)
                        && u64::from(top) <= reach[3] + 1
                })
            })
            .map(|drawing| &drawing["id"])
            .collect();
        let occupied = !cells.is_empty() || !merges.is_empty() || !drawings.is_empty();
        let room = if top > last_row && merges.is_empty() && drawings.is_empty() {
            Room::Below {
                gap: top - last_row - 1,
            }
        } else if !occupied {
            Room::Free
        } else if edit.make_room {
            Room::Inserted
        } else {
            let free = address(left, last_row + 2)?;
            cells.truncate(10);
            return Err(Rejection(json!({"code":"range_occupied","message":format!("{}:{} holds values, merges or drawings; lay the table at a free place such as {free} (--at {free}), or give --make-room to insert {} rows at row {top} for it, which moves what is at and below that row down", edit.at, address(right, top + height - 1)?, height + 1),"cells":cells,"merges":merges,"drawings":drawings,"free_at":free})).into());
        };
        let before = snapshot(&dir)?;
        let result = self.lay_table(
            id,
            proposal,
            edit,
            &dir,
            &id_base,
            (left, top, last_column),
            room,
            like,
        );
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

    /// Records the rows, values and formats of the table of `edit` at the
    /// column `left` and row `top`, in the room `room`.
    #[allow(clippy::too_many_arguments)]
    fn lay_table(
        &self,
        id: &str,
        proposal: bool,
        edit: &TableRequest,
        dir: &Path,
        id_base: &str,
        (left, top, last_column): (u32, u32, u32),
        room: Room,
        like: Option<(u32, u32, u32)>,
    ) -> Result<Value> {
        let width = u32::try_from(edit.columns.len())?;
        let height = u32::try_from(edit.rows.len() + 1)?;
        let right = left + width - 1;
        let mut operations = vec![];
        // What the rows inserted for the table do to the sheet's drawings.
        let mut drawings = Value::Null;
        // The rows the table is laid in, where it has none of the sheet's.
        let (top, added) = match room {
            Room::Free => (top, None),
            Room::Below { .. } | Room::Inserted => {
                let (position, count, offset) = match room {
                    Room::Below { gap } => (Position::After("last".into()), gap + height, gap),
                    _ => {
                        let inspected = self.inspect(dir, false)?;
                        let recorded = read_mappings(&dir.join("mappings.yml"))?;
                        let structural: Vec<excel::StructuralOperation> = excel::parse_operations(
                            array(&recorded["operations"])?,
                            &inspected.extraction.sheets,
                        )?
                        .into_iter()
                        .filter(|operation| operation.sheet == edit.sheet)
                        .collect();
                        let (row, _, _) =
                            super::copy_edit::keys_at(&edit.sheet, (left, top), &structural)?;
                        // A blank row parts the table from what moves down.
                        (Position::Before(row), height + 1, 0)
                    }
                };
                let rows_id = format!("{id_base}-rows");
                let report = self.edit_sheet(
                    id,
                    proposal,
                    &SheetEdit {
                        axis: Axis::Rows,
                        kind: EditKind::Insert {
                            position,
                            count: Some(count),
                            style_from: None,
                            no_merges: true,
                            values: None,
                        },
                        sheet: edit.sheet.clone(),
                        id: Some(rows_id.clone()),
                        reason: edit.reason.clone(),
                        base: None,
                        dry_run: false,
                        vba_unchanged: false,
                    },
                )?;
                operations.push(rows_id);
                drawings = report["drawings"].clone();
                let first: u32 = report["span"]["first"]
                    .as_str()
                    .map(|label| label.trim_start_matches('r'))
                    .and_then(|label| label.parse().ok())
                    .context("the rows inserted for the table")?;
                (first + offset, Some((first, first + count - 1)))
            }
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
        let rows_by_key = identity::key_identities(layout.sheet(&page)?, "rows");
        let columns_by_key = identity::key_identities(layout.sheet(&page)?, "columns");
        let mut edits = vec![];
        let headings = edit.columns.iter().map(|name| json!(name)).collect();
        for (down, row) in std::iter::once(&headings).chain(&edit.rows).enumerate() {
            for (across, value) in row.iter().enumerate() {
                if value.is_null() {
                    continue;
                }
                let place = (left + u32::try_from(across)?, top + u32::try_from(down)?);
                let (row_key, column_key, original) =
                    super::copy_edit::keys_at(&edit.sheet, place, &structural)?;
                let mut edit_of = json!({"sheet":edit.sheet,"before":null,"after":value});
                match original {
                    Some(cell) => edit_of["cell"] = json!(cell),
                    None => match (rows_by_key.get(&row_key), columns_by_key.get(&column_key)) {
                        (Some(row), Some(column)) => {
                            edit_of["element"] = json!(elements::cell_id(row, column));
                        }
                        _ => {
                            return Err(rejection(
                                "invalid_range",
                                format!(
                                    "{} is outside the columns and rows the sheet uses; insert columns up to {} first (documents columns insert --after last), or lay the table further left",
                                    address(place.0, place.1)?,
                                    excel::column_name(right)?
                                ),
                            ));
                        }
                    },
                }
                edits.push(edit_of);
            }
        }
        let request = json!({"base":inspected.fingerprint,
            "source_sha256":inspected.meta["source"]["sha256"],"actor":"documents tables add",
            "reason":edit.reason,"edits":edits});
        self.edit_values_with(id, proposal, &request, false, &[])?;
        // The formats: rows added take those of the row above them, which
        // are cleared before the table's own.
        let format = |range: String, suffix: &str| FormatRequest {
            sheet: edit.sheet.clone(),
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
            id: Some(format!("{id_base}-{suffix}")),
            reason: edit.reason.clone(),
            base: None,
            dry_run: false,
        };
        let mut record = |request: FormatRequest| -> Result<()> {
            let recorded = request.id.clone().unwrap_or_default();
            self.format_cells(id, proposal, &request)?;
            operations.push(recorded);
            Ok(())
        };
        if let Some((first, last)) = added {
            record(FormatRequest {
                bold: Some(false),
                italic: Some(false),
                strike: Some(false),
                underline: Some("none".into()),
                fill: Some("none".into()),
                number_format: Some("General".into()),
                borders: vec!["all:none".into()],
                ..format(
                    format!(
                        "{}:{}",
                        address(1, first)?,
                        address(right.max(last_column), last)?
                    ),
                    "clear",
                )
            })?;
        }
        let whole = format!("{}:{}", address(left, top)?, address(right, bottom)?);
        let header = format!("{}:{}", address(left, top)?, address(right, top)?);
        // The table named moved down with the rows inserted at or above it.
        let like = like.map(|(first, row, columns)| match (room, added) {
            (Room::Inserted, Some((from, to))) if row >= from => {
                (first, row + (to - from + 1), columns)
            }
            _ => (first, row, columns),
        });
        match like {
            Some((first, row, columns)) => {
                // A narrower table takes the first columns of the one named,
                // and a wider one its last column for the columns past it.
                let shared = width.min(columns);
                for (down, source) in std::iter::once(row)
                    .chain(std::iter::repeat_n(row + 1, edit.rows.len()))
                    .enumerate()
                {
                    let target = top + u32::try_from(down)?;
                    let mut copies = vec![(
                        format!(
                            "{}:{}",
                            address(first, source)?,
                            address(first + shared - 1, source)?
                        ),
                        address(left, target)?,
                        format!("{id_base}-like-{}", down + 1),
                    )];
                    for past in shared..width {
                        copies.push((
                            address(first + columns - 1, source)?,
                            address(left + past, target)?,
                            format!("{id_base}-like-{}-{}", down + 1, past + 1),
                        ));
                    }
                    for (range, to, copy_id) in copies {
                        self.copy_cells(
                            id,
                            proposal,
                            &super::CopyRequest {
                                sheet: edit.sheet.clone(),
                                range,
                                to,
                                formats: true,
                                values: false,
                                id: Some(copy_id.clone()),
                                reason: edit.reason.clone(),
                                base: None,
                                dry_run: false,
                            },
                        )?;
                        operations.push(copy_id);
                    }
                }
            }
            None => {
                record(FormatRequest {
                    borders: vec!["all:thin".into()],
                    ..format(whole.clone(), "borders")
                })?;
                record(FormatRequest {
                    bold: Some(true),
                    fill: Some("D9D9D9".into()),
                    horizontal: Some("center".into()),
                    ..format(header.clone(), "header")
                })?;
            }
        }
        let checked = self.inspect(dir, false)?;
        let inserted = added.map(|(first, last)| json!({"first":first,"last":last}));
        let mut report = json!({
            "inserted_rows":inserted,
            "state":"written",
            "table":{"range":whole,"header":header,"rows":edit.rows.len(),"columns":edit.columns},
            "room":match room {
                Room::Free => "free_cells",
                Room::Below { .. } => "rows_added_below",
                Room::Inserted => "rows_inserted",
            },
            "operations":operations,
            "values":edits_len(&request),
            "content":checked.fingerprint,
        });
        if !drawings.is_null() {
            report["drawings"] = drawings;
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
        let dir = if proposal {
            self.proposal(id)?
        } else {
            self.document(id)?
        };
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
        let Some(index) = extraction
            .sheets
            .iter()
            .position(|sheet| sheet["name"] == edit.sheet.as_str())
        else {
            let names: Vec<_> = extraction
                .sheets
                .iter()
                .map(|s| s["name"].clone())
                .collect();
            return Err(Rejection(json!({"code":"sheet_not_found","message":format!("no worksheet {} in this workbook",edit.sheet),"sheets":names})).into());
        };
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
        let id_base = match &edit.id {
            Some(given) => {
                identifier(given).map_err(|_| {
                    rejection(
                        "invalid_operation_id",
                        format!("--id {given} must match ^[a-zA-Z0-9][a-zA-Z0-9_-]*$"),
                    )
                })?;
                if recorded_operations.iter().any(|operation| {
                    operation["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with(&format!("{given}-")))
                }) {
                    return Ok(json!({"state":"unchanged","content":inspected.fingerprint}));
                }
                given.clone()
            }
            None => (1..)
                .map(|number| format!("records-{number}"))
                .find(|base| {
                    !recorded_operations.iter().any(|operation| {
                        operation["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with(&format!("{base}-")))
                    })
                })
                .context("records operation ID")?,
        };
        // The table as every pending change leaves it: its headings, its
        // last record and the formulas that record holds.
        let now = self
            .written_workbook(&dir, &inspected)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        let shown = &now.sheet_values()[index];
        let mut held: BTreeMap<(u32, u32), &Value> = BTreeMap::new();
        for cell in array(&shown["cells"])? {
            if cell["value"].is_null() && cell["formula"].is_null() {
                continue;
            }
            // Cells left of the headings too: a heading merged from there
            // holds its text in its first cell.
            let (column, row) = excel::coordinate(string(&cell["address"])?)?;
            held.insert((row, column), cell);
        }
        // The merges of the sheet, as first and last column and row: a
        // heading of a form laid out on a grid spans several cells, its text
        // in the first, and may reach down over two rows.
        let merges: Vec<((u32, u32), (u32, u32))> = shown["merges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|merge| {
                let (a, b) = merge.as_str()?.split_once(':')?;
                Some((excel::coordinate(a).ok()?, excel::coordinate(b).ok()?))
            })
            .collect();
        let merge_at = |column: u32, row: u32| {
            merges.iter().find(|((c0, r0), (c1, r1))| {
                (*c0..=*c1).contains(&column) && (*r0..=*r1).contains(&row)
            })
        };
        let mut columns: BTreeMap<String, u32> = BTreeMap::new();
        let mut headings = vec![];
        // The last row of the headings: the merges of the headings reach it.
        let mut header_bottom = top;
        for column in left..=right {
            // A cell inside a merged heading belongs to the heading of its
            // first column, which a record's value goes in.
            let (column, row) = match merge_at(column, top) {
                Some(((first, _), _)) if *first < column && *first >= left => continue,
                Some(((first, first_row), (_, last_row))) => {
                    header_bottom = header_bottom.max(*last_row);
                    (*first, *first_row)
                }
                None => (column, top),
            };
            let heading = held
                .get(&(row, column))
                .and_then(|cell| cell["value"].as_str())
                .map(str::trim)
                .filter(|heading| !heading.is_empty());
            let Some(heading) = heading else {
                return Err(rejection(
                    "invalid_range",
                    format!(
                        "{} is in --header and holds no heading text; give the row of the table's headings",
                        address(column, top)?
                    ),
                ));
            };
            if columns.insert(heading.to_owned(), column).is_some() {
                return Err(rejection(
                    "invalid_range",
                    format!(
                        "the heading {heading} is given to two columns; name the records of this table by rows insert with column letters"
                    ),
                ));
            }
            headings.push(heading.to_owned());
        }
        for (number, record) in edit.records.iter().enumerate() {
            if let Some(unknown) = record.keys().find(|key| !columns.contains_key(key.trim())) {
                return Err(Rejection(json!({"code":"unknown_heading","message":format!("record {} names {unknown}, which is no heading of the table", number + 1),"headings":headings})).into());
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
        // The records follow the headings until a row holding nothing.
        let mut last = header_bottom;
        while (left..=right).any(|column| held.contains_key(&(last + 1, column))) {
            last += 1;
        }
        let formulas: Vec<(String, u32)> = headings
            .iter()
            .filter_map(|heading| {
                let column = columns[heading];
                (last > header_bottom
                    && held
                        .get(&(last, column))
                        .is_some_and(|cell| !cell["formula"].is_null())
                    && edit
                        .records
                        .iter()
                        .all(|record| !record.keys().any(|key| key.trim() == heading)))
                .then(|| (heading.clone(), column))
            })
            .collect();
        let structural: Vec<excel::StructuralOperation> =
            excel::parse_operations(&recorded_operations, &extraction.sheets)?
                .into_iter()
                .filter(|operation| operation.sheet == edit.sheet)
                .collect();
        let (after, _, _) = super::copy_edit::keys_at(&edit.sheet, (left, last), &structural)?;
        let mut values = vec![];
        for record in &edit.records {
            let mut row = serde_json::Map::new();
            for (key, value) in record {
                if !value.is_null() {
                    row.insert(excel::column_name(columns[key.trim()])?, value.clone());
                }
            }
            values.push(Value::Object(row));
        }
        let count = u32::try_from(edit.records.len())?;
        let before = snapshot(&dir)?;
        let result = (|| -> Result<Value> {
            let rows_id = format!("{id_base}-rows");
            let mut report = self.edit_sheet(
                id,
                proposal,
                &SheetEdit {
                    axis: Axis::Rows,
                    kind: EditKind::Insert {
                        position: Position::After(after.clone()),
                        count: Some(count),
                        // The record above, whose merges the new rows get as
                        // rows insert gives them; none under the headings.
                        no_merges: last == header_bottom,
                        style_from: None,
                        values: Some(Value::Array(values.clone())),
                    },
                    sheet: edit.sheet.clone(),
                    id: Some(rows_id.clone()),
                    reason: edit.reason.clone(),
                    base: None,
                    dry_run: false,
                    vba_unchanged: false,
                },
            )?;
            let operations = vec![rows_id];
            // The formulas of the last record go down into the new ones,
            // recorded together as this command's.
            if !formulas.is_empty() {
                let pairs: Vec<super::copy_edit::Pasted> = (1..=count)
                    .flat_map(|down| {
                        formulas
                            .iter()
                            .map(move |(_, column)| ((*column, last), (*column, last + down)))
                    })
                    .collect();
                let now = self.inspect(&dir, false)?;
                let edits = self.copied_values(&dir, &now, &edit.sheet, &pairs)?;
                if !edits.is_empty() {
                    let request = json!({"base":now.fingerprint,
                        "source_sha256":now.meta["source"]["sha256"],
                        "actor":"documents tables append","reason":edit.reason,"edits":edits});
                    self.edit_values_with(id, proposal, &request, false, &[])?;
                }
            }
            let checked = self.inspect(&dir, false)?;
            let drawings = report["drawings"].take();
            let mut report = json!({
                "state":"written",
                "records":count,
                "rows":{"first":last + 1,"last":last + count},
                "range":format!("{}:{}", address(left, last + 1)?, address(right, last + count)?),
                "headings":headings,
                "formulas_carried":formulas.iter().map(|(heading, _)| heading).collect::<Vec<_>>(),
                "converted":report["converted"].take(),
                "operations":operations,
                "content":checked.fingerprint,
            });
            if !drawings.is_null() {
                report["drawings"] = drawings;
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
        }
    }

    #[test]
    fn a_table_below_the_last_value_is_laid_in_rows_added_for_it() {
        let project = Project::orders();
        let report = project.store.add_table(BOOK, false, &table("A7")).unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(report["room"], "rows_added_below");
        assert_eq!(
            report["table"],
            json!({"range":"A7:B9","header":"A7:B7","rows":2,"columns":["名称","値"]})
        );
        // The row between the note and the table is added too.
        assert_eq!(report["inserted_rows"], json!({"first":6,"last":9}));
        assert_eq!(report["values"], 5, "a null leaves its cell empty");
        let operations = ["t-rows", "t-clear", "t-borders", "t-header"];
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
            json!({"state":"unchanged","content":project.content()})
        );
        assert!(project.files() == before);
        // Without an ID it is another table, under a fresh one.
        let mut other = table("A12");
        other.id = None;
        let report = project.store.add_table(BOOK, false, &other).unwrap();
        assert_eq!(report["operations"][0], "table-1-rows");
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
}
