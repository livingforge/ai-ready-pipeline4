//! Rows of an Excel worksheet moved, as Excel moves cut rows it inserts
//! elsewhere: recorded as the operations that leave the workbook as that
//! move does — rows inserted at the place, taking the formats, heights and
//! merges of the rows moved; their values and formulas copied there, and
//! their links, notes and validations set there; and the rows deleted —
//! with the formulas reading the rows, in them or elsewhere, given the text
//! Excel gives them, written as the cells stand after the move. A move
//! whose names, rules or drawings Excel would keep with the moved cells
//! otherwise than those operations do is refused. What the move meets is
//! read from the workbook every pending change writes, in its rows.
use super::copy_edit::{Bounds, bounds};
use super::sheet_edit::{PartOf, base_changed, beside_made_tables, rejection};
use super::*;

pub struct MoveRequest {
    pub sheet: String,
    /// The first row moved: as the sheet shows it now when given to
    /// [`Store::move_rows`], which reads it as the original's row.
    pub from: u32,
    pub count: u32,
    /// Where the rows go: after or before a row of the original sheet, the key
    /// of one an operation inserted, or last.
    pub position: Position,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
    pub vba_unchanged: bool,
}

/// The insertion and the deletion of a move whose rows and place are named by
/// their keys; written only when they are not a dry run, as the move is.
impl MoveRequest {
    fn part(&self, kind: EditKind, id: String) -> SheetEdit {
        SheetEdit {
            axis: Axis::Rows,
            kind,
            sheet: self.sheet.clone(),
            id: Some(id),
            reason: self.reason.clone(),
            base: None,
            // The caller brings the folder back after a dry run.
            dry_run: false,
            vba_unchanged: self.vba_unchanged,
        }
    }

    fn insertion(&self, id_base: &str) -> SheetEdit {
        let (first, last) = (self.from, self.from + self.count - 1);
        let kind = EditKind::Insert {
            position: self.position.clone(),
            count: Some(self.count),
            style_from: Some(if first == last {
                format!("r{first}")
            } else {
                format!("r{first}:r{last}")
            }),
            no_merges: false,
            values: None,
        };
        self.part(kind, format!("{id_base}-insert"))
    }

    fn deletion(&self, id_base: &str) -> SheetEdit {
        let kind = EditKind::Delete {
            from: format!("r{}", self.from),
            count: self.count,
        };
        self.part(kind, format!("{id_base}-delete"))
    }
}

/// A link, note or validation of the rows moved, set again where they go.
struct Carried {
    kind: &'static str,
    /// Its cells, as the pending changes leave them.
    range: String,
    settings: Value,
}

/// A drawing on the rows moved, placed again where they go: its ID and
/// its corners, each a column, a row and the offsets in the cell, the rows
/// as the pending changes leave them.
struct Placed {
    drawing: String,
    corners: [(u32, u32, u64, u64); 2],
}

/// The first and last row of a range of a list of ranges, when it names rows.
fn rows_of(range: &str) -> Option<(u32, u32)> {
    let mut ends = range.split(':').map(|end| excel::coordinate(end).ok());
    let (_, a) = ends.next()??;
    let (_, b) = ends.next().unwrap_or(Some((0, a)))?;
    Some((a.min(b), a.max(b)))
}

/// `range`, of the rows from `first`, moved to the rows from `to`.
fn moved_range(range: &str, first: u32, to: u32) -> Result<String> {
    range
        .split(':')
        .map(|end| -> Result<String> {
            let (column, row) = excel::coordinate(end)?;
            Ok(format!(
                "{}{}",
                excel::column_name(column)?,
                to + row - first
            ))
        })
        .collect::<Result<Vec<_>>>()
        .map(|ends| ends.join(":"))
}

/// The first cell (column, row) of the range `range`.
fn first_cell(range: &str) -> Result<(u32, u32)> {
    excel::coordinate(range.split([':', ' ']).next().unwrap_or(range))
}

/// The files of the document folder `dir`, by name, to bring back.
pub(super) fn snapshot(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    crate::data::files(dir)?
        .into_iter()
        .map(|(name, path)| Ok((name, fs::read(path)?)))
        .collect()
}

/// Brings the document folder `dir` back to `files`.
pub(super) fn restore(dir: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    for (name, path) in crate::data::files(dir)? {
        if !files.contains_key(&name) {
            fs::remove_file(path)?;
        }
    }
    for (name, bytes) in files {
        let path = under(dir, name)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        replace(&path, bytes)?;
    }
    Ok(())
}

/// Whether an edit gives a cell a formula that reaches outside the workbook.
fn reaches_outside(edit: &Value) -> bool {
    edit["formula"] == true
        && edit["after"]
            .as_str()
            .and_then(|text| text.strip_prefix('='))
            .is_some_and(|formula| excel::external_reference(formula).is_some())
}

/// A formula by its sheet, its column and row, and its text.
type SheetFormula<'a> = (&'a str, (u32, u32), String);

/// Formulas as [`SheetFormula`] gives them, to look one up.
type PlacedFormulas = HashSet<(String, (u32, u32), String)>;

/// The formulas `placed` as `operations` leave them.
fn passed<'a>(
    placed: Vec<SheetFormula<'a>>,
    operations: &[excel::StructuralOperation],
) -> Result<Vec<SheetFormula<'a>>> {
    let map = excel::CoordinateMap::new(operations);
    let mut kept = Vec::with_capacity(placed.len());
    for (sheet, (column, row), text) in placed {
        let address = format!("{}{row}", excel::column_name(column)?);
        if let Some(place) = map.map_point(sheet, &address)? {
            kept.push((
                sheet,
                place,
                excel::rewrite_formula(&text, sheet, operations)?,
            ));
        }
    }
    Ok(kept)
}

/// Rows moved: the insertion and the deletion [`Store::move_rows`] records, by
/// their places among the operations, the rows deleted where they were before
/// the insertion, and where they went.
struct Moved<'a> {
    insertion: usize,
    deletion: usize,
    sheet: &'a str,
    rows: (u32, u32),
    at: u32,
}

/// The moves of rows among `operations`.
fn moves(operations: &[excel::StructuralOperation]) -> Vec<Moved<'_>> {
    let mut moves: Vec<Moved<'_>> = vec![];
    // The operation before each on its sheet.
    let mut last: HashMap<&str, usize> = HashMap::default();
    for (index, deletion) in operations.iter().enumerate() {
        let before = last.insert(&deletion.sheet, index);
        let Some(insertion) = before.map(|at| (at, &operations[at])) else {
            continue;
        };
        let (at, insertion) = insertion;
        let paired = insertion.kind == excel::OperationKind::InsertRows
            && deletion.kind == excel::OperationKind::DeleteRows
            && insertion.count == deletion.count
            && insertion.id.strip_suffix("-insert").is_some()
            && insertion.id.strip_suffix("-insert") == deletion.id.strip_suffix("-delete");
        // The rows deleted, where they were before the insertion.
        let first = if deletion.at >= insertion.at + insertion.count {
            deletion.at - insertion.count
        } else {
            deletion.at
        };
        if paired {
            moves.push(Moved {
                insertion: at,
                deletion: index,
                sheet: &deletion.sheet,
                rows: (first, first + deletion.count - 1),
                at: insertion.at,
            });
        }
    }
    moves
}

/// Whether `operations` move rows, which may take along formulas reaching
/// outside the workbook ([`external_formulas`]).
pub(super) fn moves_rows(operations: &[excel::StructuralOperation]) -> bool {
    !moves(operations).is_empty()
}

/// The formulas of the original `extraction` that reach outside the
/// workbook, where the moves of rows among `operations` leave them: each by
/// its sheet, its column and row, and its text, all as every operation leaves
/// them. An edit may write these: they read the cells they read before,
/// which went with their rows. A move is the insertion and the deletion
/// [`Store::move_rows`] records, one after the other on their sheet. While
/// the last move is recorded, the formulas elsewhere still stand as they were
/// before it, so those are given too.
/// Reads every cell of the workbook.
pub(super) fn external_formulas(
    extraction: &Extraction,
    operations: &[excel::StructuralOperation],
) -> Result<PlacedFormulas> {
    let moves = moves(operations);
    let mut formulas: Vec<SheetFormula<'_>> = vec![];
    for sheet in &extraction.sheets {
        let name = string(&sheet["name"])?;
        for cell in &sheet.cells {
            if let Some(formula) = cell.formula()
                && excel::external_reference(formula).is_some()
            {
                let place = excel::coordinate(cell.address())?;
                formulas.push((name, place, formula.to_owned()));
            }
        }
    }
    let mut left = HashSet::default();
    if formulas.is_empty() || moves.is_empty() {
        return Ok(left);
    }
    for followed in [moves.len(), moves.len() - 1] {
        let mut formulas = formulas.clone();
        let mut from = 0;
        for moved in &moves[..followed] {
            formulas = passed(formulas, &operations[from..moved.insertion])?;
            for (sheet, (_, row), text) in &mut formulas {
                *text = excel::moved_rows_formula(text, sheet, moved.sheet, moved.rows, moved.at)?;
                if *sheet == moved.sheet {
                    *row = excel::moved_row(*row, moved.rows, moved.at);
                }
            }
            from = moved.deletion + 1;
        }
        formulas = passed(formulas, &operations[from..])?;
        left.extend(
            formulas
                .into_iter()
                .map(|(sheet, place, text)| (sheet.to_owned(), place, text)),
        );
    }
    Ok(left)
}

fn refuse<T>(message: String) -> Result<T> {
    Err(rejection("structural_edit_unsupported", message))
}

/// Refuses a move of the rows `first` to `last` of the worksheet `fields`,
/// to the row `at` when it is known, that would part what Excel keeps in one
/// piece: a merge, or a range one formula or a pivot table fills, whose cells
/// the move would copy as plain values.
fn ensure_whole(fields: &Value, (first, last): (u32, u32), at: Option<u32>) -> Result<()> {
    let merges = excel::WrittenMerges::new(fields, &[], &[], true)?;
    let (_, whole) = merges.widened((1, 16_384), (first, last));
    if whole != (first, last) {
        let holds_place = at.is_some_and(|at| (whole.0..=whole.1 + 1).contains(&at));
        let way = if holds_place {
            String::new()
        } else {
            format!(
                "move the rows of the merge together (--from {} --count {}), or ",
                whole.0,
                whole.1 - whole.0 + 1
            )
        };
        return refuse(format!(
            "a merged range reaches out of the rows moved ({first} to {last}), to the rows {} to {}; {way}take the merge apart (documents format --unmerge) and write that to the original (documents export, then documents apply) before the move",
            whole.0, whole.1
        ));
    }
    if let Some(at) = at {
        for merge in array(&fields["merges"])? {
            let merge = string(merge)?;
            let Some((a, b)) = rows_of(merge) else {
                continue;
            };
            if a < at && at <= b && !(first <= a && b <= last) {
                return refuse(format!(
                    "the place the rows go to is inside the merged range {merge}, which Excel does not take apart; move them before row {a} (--before {a}) or after row {b} (--after {b})"
                ));
            }
        }
    }
    for computed in fields["computed"].as_array().into_iter().flatten() {
        let range = string(&computed["range"])?;
        if rows_of(range).is_some_and(|(a, b)| a <= last && first <= b) {
            let what = match string(&computed["kind"])? {
                "array" => "an array formula or its spill",
                "data_table" => "a What-If data table",
                _ => "a pivot table",
            };
            return refuse(format!(
                "{range} on the rows moved is filled by {what}, which the move would leave as plain values; move the rows in Excel"
            ));
        }
    }
    Ok(())
}

/// What the workbook `now` gives of its worksheet `sheet`.
fn sheet_fields<'a>(now: &'a excel::Workbook, sheet: &str) -> Result<&'a Value> {
    now.sheets
        .iter()
        .find(|fields| fields["name"] == sheet)
        .context("moved sheet missing")
}

/// Cells pending changes linked (true) or took a link off, in the order
/// recorded: the last of a cell decides how it looks.
type LinkLooks = Vec<(bool, Bounds)>;

/// What the rows `first` to `last` of `sheet` of the workbook `now` meet when
/// they go to the row `at`, all as the pending changes leave them: the links,
/// notes and validations they carry, to set again where they go, with the
/// looks pending links gave and took (`looks`). A move that formulas, names,
/// rules or drawings would follow differently in Excel is refused.
fn carried_with(
    now: &excel::Workbook,
    sheet: &str,
    (first, last): (u32, u32),
    at: u32,
    looks: &[(bool, Bounds)],
) -> Result<(Vec<Carried>, Vec<Placed>)> {
    if (first..=last + 1).contains(&at) {
        return Err(rejection(
            "invalid_position",
            "the rows go to a place among themselves or where they are; name a row outside them",
        ));
    }
    let moved = |row: u32| (first..=last).contains(&row);
    // The rows the moved rows go between.
    let (above, below) = (at - 1, at);
    let goes_inside = |(a, b): (u32, u32)| a <= above && below <= b;
    let holds = |(a, b): (u32, u32)| a < first && last < b && goes_inside((a, b));
    // A reference to a range keeps its ends, as Excel keeps them, when its
    // first and last rows stay, or when the rows and their new place are
    // both inside it; otherwise Excel moves an end with its cells.
    let keeps_ends = |(a, b): (u32, u32)| {
        a < b && (!(moved(a) || moved(b)) || (a <= first && last <= b && goes_inside((a, b))))
    };
    let meets = |rows: Option<(u32, u32)>| rows.is_some_and(|(a, b)| a <= last && first <= b);
    // Defined names; a print area or title over whole rows moves as Excel
    // moves them.
    if let Some(bytes) = now.parts.get("xl/workbook.xml") {
        let workbook = roxmltree::Document::parse(std::str::from_utf8(bytes)?)?;
        for name in workbook
            .descendants()
            .filter(|n| n.tag_name().name() == "definedName")
        {
            let label = name.attribute("name").unwrap_or_default();
            if label.starts_with("_xlnm.") {
                continue;
            }
            let text = name.text().unwrap_or_default();
            for reference in excel::referenced(text).unwrap_or_default() {
                if reference.sheet.as_deref() == Some(sheet)
                    && meets(reference.rows)
                    && !reference.rows.is_some_and(keeps_ends)
                {
                    return refuse(format!(
                        "the name {label} refers to the rows moved ({text}); move them in Excel"
                    ));
                }
            }
        }
    }
    let fields = sheet_fields(now, sheet)?;
    ensure_whole(fields, (first, last), Some(at))?;
    // Links, notes and rules stay on their cells in Excel: one on the rows
    // moved goes with them, and one the rows go into does not take them.
    // Rows inserted and deleted inside a range leave it as that.
    let crosses = |range: &str| {
        range.split_whitespace().any(|part| {
            rows_of(part).is_some_and(|(a, b)| {
                let entered = goes_inside((a, b));
                (meets(Some((a, b))) || entered) && !(a <= first && last <= b && entered)
            })
        })
    };
    let within = |range: &str| {
        range
            .split_whitespace()
            .all(|part| rows_of(part).is_some_and(|(a, b)| first <= a && b <= last))
    };
    let mut carried = vec![];
    // A rule ending right above the place grows over rows inserted there, as
    // Excel formats new rows like those above; the rows moved keep their own
    // rules, or none, so it is cleared from them before those are set.
    for (rules, kind) in [
        ("validations", "clear_validations"),
        ("conditional_formats", "clear_conditional_formats"),
    ] {
        let mut cleared: BTreeSet<(u32, u32)> = BTreeSet::new();
        for rule in fields[rules].as_array().into_iter().flatten() {
            for part in string(&rule["range"])?.split_whitespace() {
                if let Ok((columns, (_, end))) = bounds(part)
                    && end == above
                {
                    cleared.insert(columns);
                }
            }
        }
        for (from, to) in cleared {
            carried.push(Carried {
                kind,
                range: format!(
                    "{}{first}:{}{last}",
                    excel::column_name(from)?,
                    excel::column_name(to)?
                ),
                settings: json!({}),
            });
        }
    }
    // The rows inserted have the formats of the original: a look a pending
    // change took off its cells is taken off them too.
    for ((c0, c1), (r0, r1)) in looks.iter().filter(|look| !look.0).map(|look| look.1) {
        let (r0, r1) = (r0.max(first), r1.min(last));
        if r0 <= r1 {
            carried.push(Carried {
                kind: "clear_links",
                range: format!(
                    "{}{r0}:{}{r1}",
                    excel::column_name(c0)?,
                    excel::column_name(c1)?
                ),
                settings: json!({}),
            });
        }
    }
    let links = || fields["links"].as_array().into_iter().flatten();
    // Whether the first cell of each link looks as a pending one gives it.
    let mut linked: BTreeMap<(u32, u32), bool> = BTreeMap::new();
    if !looks.is_empty() {
        for link in links() {
            let (column, row) = first_cell(string(&link["range"])?)?;
            linked.insert((row, column), false);
        }
    }
    for (look, (columns, rows)) in looks {
        for ((_, column), held) in linked.range_mut((rows.0, 0)..=(rows.1, u32::MAX)) {
            if (columns.0..=columns.1).contains(column) {
                *held = *look;
            }
        }
    }
    for link in links() {
        let range = string(&link["range"])?;
        if !crosses(range) {
            continue;
        }
        if !within(range) {
            return refuse(format!(
                "the link on {range} reaches out of the rows moved; move them in Excel"
            ));
        }
        // The rows inserted have the cells' formats already, but for the look
        // of a link not yet in the original.
        let mut settings = json!({});
        let (column, row) = first_cell(range)?;
        if linked.get(&(row, column)) != Some(&true) {
            settings["keep_format"] = json!(true);
        }
        for key in ["location", "url", "tooltip"] {
            if link.get(key).is_some() {
                settings[key] = link[key].clone();
            }
        }
        carried.push(Carried {
            kind: "set_link",
            range: range.to_owned(),
            settings,
        });
    }
    for note in fields["comments"].as_array().into_iter().flatten() {
        let address = string(&note["address"])?;
        if !crosses(address) {
            continue;
        }
        if note["kind"] != "note" {
            return refuse(format!(
                "{address} holds a threaded comment, which ARP does not write; move the rows in Excel"
            ));
        }
        let mut settings = json!({"text":note["text"]});
        if let Some(author) = note["author"].as_str().filter(|author| !author.is_empty()) {
            settings["author"] = json!(author);
        }
        carried.push(Carried {
            kind: "set_note",
            range: address.to_owned(),
            settings,
        });
    }
    for validation in fields["validations"].as_array().into_iter().flatten() {
        let range = string(&validation["range"])?;
        if !crosses(range) {
            continue;
        }
        // Formulas reading cells would read others where it is set again.
        let reads_cells = ["formula1", "formula2"].iter().any(|key| {
            validation[*key].as_str().is_some_and(|formula| {
                excel::referenced(formula).map_or(true, |references| !references.is_empty())
            })
        });
        if !within(range) || reads_cells {
            return refuse(format!(
                "the data validation on {range} {}; move them in Excel",
                if reads_cells {
                    "reads cells and covers rows moved"
                } else {
                    "holds the rows moved or the place they go to, but not both"
                }
            ));
        }
        let mut rule = validation.clone();
        if let Some(rule) = rule.as_object_mut() {
            rule.remove("range");
        }
        carried.push(Carried {
            kind: "set_validation",
            range: range.to_owned(),
            settings: json!({"rule":rule}),
        });
    }
    for format in fields["conditional_formats"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let range = string(&format["range"])?;
        if crosses(range) {
            return refuse(format!(
                "the conditional format on {range} holds the rows moved or the place they go to, but not both; move them in Excel"
            ));
        }
    }
    // Drawings that move with their cells and lie on the rows moved go with
    // them, as Excel moves them; those that keep their place stay.
    let mut placed = vec![];
    for drawing in fields["drawings"].as_array().into_iter().flatten() {
        let anchor = &drawing["anchor"];
        if !drawing["group"].is_null()
            || anchor["kind"] == "absoluteAnchor"
            || anchor["edit_as"] == "absolute"
        {
            continue;
        }
        let corner = |key: &str| -> Option<(u32, u32, u64, u64)> {
            let marker = &anchor[key];
            Some((
                u32::try_from(marker["col"].as_u64()? + 1).ok()?,
                u32::try_from(marker["row"].as_u64()? + 1).ok()?,
                marker["colOff"].as_u64().unwrap_or(0),
                marker["rowOff"].as_u64().unwrap_or(0),
            ))
        };
        let Some(from) = corner("from") else {
            continue;
        };
        let to = corner("to");
        // The last row it covers: a corner at the top of a row ends above it.
        let bottom = match to {
            Some((_, row, _, 0)) if row > from.1 => row - 1,
            Some((_, row, _, _)) => row,
            None => from.1,
        };
        let rows = (from.1, bottom);
        if !meets(Some(rows)) || holds(rows) {
            continue;
        }
        let name = drawing["name"].as_str().unwrap_or("unnamed");
        match to {
            Some(to) if first <= rows.0 && rows.1 <= last && anchor["kind"] == "twoCellAnchor" => {
                placed.push(Placed {
                    drawing: string(&drawing["id"])?.to_owned(),
                    corners: [from, to],
                });
            }
            _ => {
                return refuse(format!(
                    "a drawing ({name}) lies on rows moved and others; move them in Excel"
                ));
            }
        }
    }
    Ok((carried, placed))
}

impl Store {
    /// The files of the adopted document `id`, or of its proposal, as they
    /// stand: what [`Store::restore_files`] brings back.
    pub fn snapshot_files(&self, id: &str, proposal: bool) -> Result<BTreeMap<String, Vec<u8>>> {
        let dir = self.structure_dir(id, proposal)?;
        snapshot(&dir)
    }

    /// Brings the files of the document back to `files`, taken before
    /// edits that are written together or not at all.
    pub fn restore_files(
        &self,
        id: &str,
        proposal: bool,
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Result<()> {
        let dir = self.structure_dir(id, proposal)?;
        restore(&dir, files)
    }

    /// The content fingerprint and the hash of the original a value edit of
    /// the document is based on now.
    pub fn edit_bases(&self, id: &str, proposal: bool) -> Result<(String, Value)> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false)?;
        Ok((
            inspected.fingerprint.clone(),
            inspected.meta["source"]["sha256"].clone(),
        ))
    }

    /// Moves rows of a sheet of an adopted workbook, or of the proposal of
    /// `id`, recording the insertion, copy and deletion that make the move.
    pub fn move_rows(&self, id: &str, proposal: bool, edit: &MoveRequest) -> Result<Value> {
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
                "rows are moved in Excel workbooks only; insert and delete the paragraphs or table rows of Word, PowerPoint and HTML",
            ));
        }
        if edit.count == 0 {
            return Err(rejection("invalid_count", "--count must be at least 1"));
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
        let operations = array(&inspected.mappings["operations"]).map_or(&[][..], Vec::as_slice);
        if let Some(again) = self.move_again(id, proposal, edit, &inspected, operations)? {
            return Ok(again);
        }
        let structural = excel::parse_operations(operations, &extraction.sheets)?;
        // The rows are named as the sheet shows them now: rows of the
        // original next to each other there, moved by their own numbers.
        let own: Vec<excel::StructuralOperation> = structural
            .iter()
            .filter(|operation| operation.sheet == edit.sheet)
            .cloned()
            .collect();
        let key_of = |row: u32| excel::axis_key(row, &own, true);
        let original = |row: u32| -> Result<Option<u32>> {
            Ok(key_of(row)?
                .strip_prefix('r')
                .and_then(|number| number.parse::<u32>().ok()))
        };
        let Some(from) = original(edit.from)? else {
            return refuse(
                "a recorded operation inserted the rows moved; remove that operation and insert them where they go".to_owned(),
            );
        };
        for offset in 1..edit.count {
            if original(edit.from + offset)? != Some(from + offset) {
                return refuse(
                    "a recorded operation inserted or deleted rows among the rows moved; move them in parts".to_owned(),
                );
            }
        }
        let keyed = |spec: &str| -> Result<String> {
            match spec.parse::<u32>() {
                Ok(row) if row >= 1 => key_of(row),
                _ => Ok(spec.to_owned()),
            }
        };
        let moved = MoveRequest {
            sheet: edit.sheet.clone(),
            from,
            count: edit.count,
            position: match &edit.position {
                Position::After(spec) => Position::After(keyed(spec)?),
                Position::Before(spec) => Position::Before(keyed(spec)?),
            },
            id: edit.id.clone(),
            reason: edit.reason.clone(),
            base: edit.base.clone(),
            dry_run: edit.dry_run,
            vba_unchanged: edit.vba_unchanged,
        };
        let edit = &moved;
        // Where the rows are now.
        let (first, last) = (edit.from, edit.from + edit.count - 1);
        let now_row = |row: u32| excel::line_position(&edit.sheet, row, &structural, true);
        let (Some(top), Some(bottom)) = (now_row(first), now_row(last)) else {
            return refuse(
                "a recorded operation deletes rows moved; undo it or move other rows".to_owned(),
            );
        };
        if bottom - top != last - first {
            return refuse(
                "a recorded operation inserts or deletes rows among the rows moved; move them in parts".to_owned(),
            );
        }
        // What is recorded on the rows: links, notes, rules and placements
        // show in the workbook the move reads, and go with the rows from
        // there; formats are recorded again where the rows go. Copies and
        // pictures are recorded again after the move.
        let mut formats = vec![];
        let mut looks: LinkLooks = vec![];
        for (recorded, cells) in
            excel::recorded_on_rows(operations, &extraction.sheets, &edit.sheet, (top, bottom))?
        {
            let value = operations
                .iter()
                .find(|o| o["id"] == recorded.as_str())
                .context("recorded operation missing")?;
            match value["kind"].as_str().unwrap_or_default() {
                "format_cells" if value.get("from").is_none() && value.get("merge").is_none() => {
                    formats.push((value.clone(), cells));
                }
                "set_link" if value["keep_format"] == true => {}
                kind @ ("set_link" | "clear_links") => {
                    for part in cells.split_whitespace() {
                        looks.push((kind == "set_link", bounds(part)?));
                    }
                }
                "set_note"
                | "clear_notes"
                | "set_validation"
                | "clear_validations"
                | "add_conditional_format"
                | "clear_conditional_formats"
                | "place_drawing" => {}
                _ => {
                    return refuse(format!(
                        "the operation {recorded} copies cells, takes a format from a cell, merges cells, makes a table or adds a picture on rows moved, which would go with the rows; undo it, move the rows, and record it again"
                    ));
                }
            }
        }
        // The workbook every pending change writes, which the move meets.
        let now = self
            .written_workbook(&dir, &inspected)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        let place = |spec: &str| excel::key_position(&edit.sheet, spec, &own, true);
        let at = match &edit.position {
            Position::After(spec) => place(spec).map(|row| row + 1),
            Position::Before(spec) => place(spec),
        };
        ensure_whole(sheet_fields(&now, &edit.sheet)?, (top, bottom), at)?;
        let before = snapshot(&dir)?;
        let id_base = match &edit.id {
            Some(id) => id.clone(),
            None => next_unapplied_id(&dir, operations, "move-rows")?,
        };
        let result = self
            .record_move(
                id,
                proposal,
                edit,
                &dir,
                &id_base,
                &now,
                (top, bottom),
                &looks,
            )
            .and_then(|mut report| {
                let again = self.format_moved(
                    id,
                    proposal,
                    edit,
                    &id_base,
                    &formats,
                    (top, bottom),
                    &report,
                )?;
                if !again.is_empty() {
                    report["operations"]
                        .as_array_mut()
                        .context("move operations")?
                        .extend(again.into_iter().map(Value::from));
                }
                let moved = read_mappings(&dir.join("mappings.yml"))?;
                if let Some(changes) = super::visual_elements::drawing_changes(
                    &extraction.sheets,
                    &edit.sheet,
                    operations,
                    array(&moved["operations"])?,
                )? {
                    report["drawings"] = changes;
                }
                self.ensure_moved(&dir, &now, &edit.sheet, (top, bottom), &report)?;
                Ok(report)
            });
        match result {
            Ok(mut report) if edit.dry_run => {
                restore(&dir, &before)?;
                report["state"] = json!("planned");
                Ok(report)
            }
            Ok(report) => Ok(report),
            Err(error) => {
                restore(&dir, &before)?;
                Err(error)
            }
        }
    }

    /// Writes every pending change with the move reported by `report` to a
    /// scratch copy, as export will, and refuses the move when the text of a
    /// cell of the rows `rows` of `sheet` looks otherwise there than in the
    /// workbook `now` before it: formats of single characters are kept where
    /// the original has them, and a pending change of such a text is not.
    fn ensure_moved(
        &self,
        dir: &Path,
        now: &excel::Workbook,
        sheet: &str,
        rows: (u32, u32),
        report: &Value,
    ) -> Result<()> {
        let at = report["at"]
            .as_u64()
            .and_then(|at| u32::try_from(at).ok())
            .context("the place of the rows moved")?;
        let inspected = self.inspect(dir, false)?;
        let made: Vec<&Value> = array(&inspected.mappings["operations"])?
            .iter()
            .filter(|o| o["kind"] == "make_table" && o["sheet"] == sheet)
            .collect();
        let after = self
            .written_workbook(dir, &inspected)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))
            .map_err(|error| beside_made_tables(error, &made))?;
        let to = (
            excel::moved_row(rows.0, rows, at),
            excel::moved_row(rows.1, rows, at),
        );
        let looks = after.text_looks(sheet, to)?;
        for ((column, row), look) in now.text_looks(sheet, rows)? {
            if looks.get(&(column, to.0 + row - rows.0)) != Some(&look) {
                return refuse(format!(
                    "{}{row} has formats of single characters or of its font which a pending change gave it, and the move would not keep; write the pending changes to the original first (documents export, then documents apply), then move the rows",
                    excel::column_name(column)?
                ));
            }
        }
        Ok(())
    }

    /// The reply to a move recorded before under the same ID: unchanged when
    /// `edit` is that move, its row numbers read as the sheet showed them
    /// before it, and refused when it is another. None when `edit` names no
    /// ID or no move is recorded under it.
    fn move_again(
        &self,
        id: &str,
        proposal: bool,
        edit: &MoveRequest,
        inspected: &Inspection,
        operations: &[Value],
    ) -> Result<Option<Value>> {
        let Some(id_base) = &edit.id else {
            return Ok(None);
        };
        let recorded = |part: &str| {
            let name = format!("{id_base}-{part}");
            operations.iter().position(|o| o["id"] == name.as_str())
        };
        let (Some(first), Some(_)) = (recorded("insert"), recorded("delete")) else {
            return Ok(None);
        };
        let before: Vec<_> =
            excel::parse_operations(&operations[..first], &inspected.extraction.sheets)?
                .into_iter()
                .filter(|operation| operation.sheet == edit.sheet)
                .collect();
        let key_of = |row: u32| excel::axis_key(row, &before, true);
        let from = key_of(edit.from)?;
        let keyed = |spec: &str| match spec.parse::<u32>() {
            Ok(row) if row >= 1 => key_of(row),
            _ => Ok(spec.to_owned()),
        };
        let mut same = false;
        if let Some(from) = from.strip_prefix('r').and_then(|row| row.parse().ok()) {
            let request = MoveRequest {
                sheet: edit.sheet.clone(),
                from,
                count: edit.count,
                position: match &edit.position {
                    Position::After(spec) => Position::After(keyed(spec)?),
                    Position::Before(spec) => Position::Before(keyed(spec)?),
                },
                id: edit.id.clone(),
                reason: edit.reason.clone(),
                base: None,
                dry_run: true,
                vba_unchanged: edit.vba_unchanged,
            };
            same = true;
            for part in [request.insertion(id_base), request.deletion(id_base)] {
                match self.edit_sheet(id, proposal, &part) {
                    Ok(report) => same &= report["state"] == "unchanged",
                    Err(error) if crate::data::rejection(&error).is_some() => same = false,
                    Err(error) => return Err(error),
                }
            }
        }
        if !same {
            return Err(rejection(
                "operation_id_conflict",
                format!(
                    "a move is already recorded under {id_base} with other settings; choose another --id, or omit --id to have one generated"
                ),
            ));
        }
        let prefix = format!("{id_base}-");
        let ids: Vec<&Value> = operations[first..]
            .iter()
            .map(|operation| &operation["id"])
            .filter(|id| id.as_str().is_some_and(|id| id.starts_with(&prefix)))
            .collect();
        Ok(Some(
            json!({"state":"unchanged","operations":ids,"content":inspected.fingerprint}),
        ))
    }

    /// The workbook export writes from the document folder `dir` now.
    pub(super) fn written_workbook(
        &self,
        dir: &Path,
        inspected: &Inspection,
    ) -> Result<excel::Workbook> {
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        let book = Source::open(&source)?;
        let writeback = self.writeback(dir, inspected, &book)?;
        let stage = Stage::new_in(&under(&self.arp, "cache/export")?, &self.arp)?;
        let preview = stage
            .path()
            .join(source.file_name().context("missing filename")?);
        book.patch(&preview, &writeback.edits(inspected)?)?;
        match Source::open(&preview)? {
            Source::Excel(written) => Ok(written),
            Source::Text(_) => bail!("the written workbook is no workbook"),
        }
    }

    /// Records again where the rows `rows` went the formats `formats`
    /// recorded on them, each with its cells as the operations before the
    /// move leave them: the part of them on the rows. Returns their IDs.
    #[allow(clippy::too_many_arguments)]
    fn format_moved(
        &self,
        id: &str,
        proposal: bool,
        edit: &MoveRequest,
        id_base: &str,
        formats: &[(Value, String)],
        rows: (u32, u32),
        report: &Value,
    ) -> Result<Vec<String>> {
        let at = report["at"].as_u64().and_then(|at| u32::try_from(at).ok());
        let Some(at) = at else {
            return Ok(vec![]);
        };
        let mut recorded = vec![];
        for (value, cells) in formats {
            let source = string(&value["id"])?;
            for (index, part) in cells.split_whitespace().enumerate() {
                let (start, end) = part.split_once(':').unwrap_or((part, part));
                let (Ok((c0, r0)), Ok((c1, r1))) =
                    (excel::coordinate(start), excel::coordinate(end))
                else {
                    continue;
                };
                let (a, b) = (r0.max(rows.0), r1.min(rows.1));
                if a > b {
                    continue;
                }
                let range = format!(
                    "{}{}:{}{}",
                    excel::column_name(c0)?,
                    excel::moved_row(a, rows, at),
                    excel::column_name(c1)?,
                    excel::moved_row(b, rows, at)
                );
                let again = format!("{id_base}-{source}-{}", index + 1);
                let header = super::format_edit::SheetOperation {
                    sheet: &edit.sheet,
                    kind: "format_cells",
                    prefix: "format",
                    id: Some(&again),
                    reason: &edit.reason,
                    base: None,
                    dry_run: false,
                };
                self.record_sheet_operation(
                    id,
                    proposal,
                    &header,
                    |_, operation| {
                        for (key, field) in value.as_object().into_iter().flatten() {
                            if !matches!(key.as_str(), "id" | "kind" | "sheet" | "reason") {
                                operation[key] = field.clone();
                            }
                        }
                        operation["range"] = json!(range);
                        Ok(())
                    },
                    |values, inspected| {
                        excel::parse_format_operations(values, &inspected.extraction.sheets)
                            .map(|_| ())
                    },
                    super::format_edit::unchanged_content,
                )?;
                recorded.push(again);
            }
        }
        Ok(recorded)
    }

    /// Gives the formulas of the workbook `now` reading the rows moved
    /// (`rows`, before `at`) of the sheet `edit` moves them on, and those in them, the text Excel
    /// gives them where the operations recorded for the move give another,
    /// written as the cells stand after the operation `delete` ending it.
    /// Returns how many.
    #[allow(clippy::too_many_arguments)]
    fn follow_moved_rows(
        &self,
        id: &str,
        proposal: bool,
        edit: &MoveRequest,
        dir: &Path,
        now: &excel::Workbook,
        (rows, at): ((u32, u32), u32),
        delete: &str,
    ) -> Result<usize> {
        let sheet = edit.sheet.as_str();
        let inspected = self.inspect(dir, false)?;
        let extraction = &inspected.extraction;
        let operations = excel::parse_operations(
            array(&inspected.mappings["operations"])?,
            &extraction.sheets,
        )?;
        let layout = identity::load(dir, extraction, &Planned::new())?;
        let places = identity::formula_places(&layout)?;
        // The content's formulas by page and key, and whether each is one of
        // the original.
        let mut formulas: HashMap<(String, String), (Value, bool)> = HashMap::default();
        for (index, entry) in inspected.entries().enumerate() {
            if entry.block()? != "formulas" {
                continue;
            }
            if let (Some(position), Some(field)) = (entry.position()?, inspected.content.get(index))
            {
                formulas.insert(
                    (entry.page()?.to_owned(), position.row.to_owned()),
                    (field.value.clone(), entry.writeback()? == "formula"),
                );
            }
        }
        let reads_rows = |formula: &str| -> Result<bool> {
            Ok(excel::referenced(formula)?.iter().any(|reference| {
                reference
                    .rows
                    .is_some_and(|(a, b)| a <= rows.1 && rows.0 <= b)
            }))
        };
        let mut edits = vec![];
        for (source, cells) in now.sheets.iter().zip(&now.cells) {
            let name = string(&source["name"])?;
            let Some((index, extracted)) = extraction
                .sheets
                .iter()
                .enumerate()
                .find(|(_, s)| s["name"] == name)
            else {
                continue;
            };
            let page = identity::page_id(&extracted.fields, index);
            let own: Vec<excel::StructuralOperation> = operations
                .iter()
                .filter(|operation| operation.sheet == name)
                .cloned()
                .collect();
            for cell in cells {
                let Some(formula) = cell.formula.as_deref() else {
                    continue;
                };
                let (column, row) = excel::coordinate(&cell.address)?;
                let inside = name == sheet && (rows.0..=rows.1).contains(&row);
                if !inside && !reads_rows(formula)? {
                    continue;
                }
                let wanted = excel::moved_rows_formula(formula, name, sheet, rows, at)?;
                // The cell where it is after the move, and what it holds.
                let row = if name == sheet {
                    excel::moved_row(row, rows, at)
                } else {
                    row
                };
                let (row_key, column_key, original) =
                    super::copy_edit::keys_at(name, (column, row), &own)?;
                let key = identity::formula_name(&page, &row_key, &column_key);
                let Some((present, of_original)) = formulas.get(&(page.clone(), key.clone()))
                else {
                    // One of the rows moved that reaches outside the workbook
                    // is written here alone, with the move it goes with.
                    if inside && excel::external_reference(formula).is_some() {
                        let (row, column) =
                            identity::identities_at(&layout, &page, &row_key, &column_key)?
                                .context("moved formula without its cell")?;
                        edits.push(
                            json!({"sheet":name,"element":elements::cell_id(&row, &column),
                            "before":null,"after":format!("={wanted}"),"formula":true,
                            "written_after":delete}),
                        );
                    }
                    continue;
                };
                let text = present.as_str().unwrap_or_default().trim_start_matches('=');
                // What the operations make of it: from the operation it is
                // written after, else from the original's places.
                let frame = places
                    .get(&page)
                    .and_then(|places| places.get(&key))
                    .and_then(|(_, _, frame)| frame.clone());
                let from = frame
                    .as_deref()
                    .and_then(|frame| operations.iter().position(|o| o.id == frame))
                    .map_or(0, |at| at + 1);
                if excel::rewrite_formula(text, name, &operations[from..])? == wanted {
                    continue;
                }
                let mut change = json!({"sheet":name,"before":present,"after":format!("={wanted}"),
                    "written_after":delete});
                match &original {
                    Some(address) if *of_original => change["cell"] = json!(address),
                    Some(address) => {
                        change["cell"] = json!(address);
                        change["formula"] = json!(true);
                    }
                    None => {
                        let (row, column) =
                            identity::identities_at(&layout, &page, &row_key, &column_key)?
                                .context("moved formula without its cell")?;
                        change["element"] = json!(elements::cell_id(&row, &column));
                        change["formula"] = json!(true);
                    }
                }
                edits.push(change);
            }
        }
        if edits.is_empty() {
            return Ok(0);
        }
        let count = edits.len();
        let request = json!({"base":inspected.fingerprint,
            "source_sha256":inspected.meta["source"]["sha256"],"actor":"documents rows move",
            "reason":edit.reason,"edits":edits});
        self.edit_values_with(
            id,
            proposal,
            &request,
            false,
            &super::value_edit::Beside::default(),
        )?;
        Ok(count)
    }

    /// Records the operations of a move of the rows `top` to `bottom` of the
    /// workbook `now`; the folder is brought back by the caller when one is
    /// refused.
    #[allow(clippy::too_many_arguments)]
    fn record_move(
        &self,
        id: &str,
        proposal: bool,
        edit: &MoveRequest,
        dir: &Path,
        id_base: &str,
        now: &excel::Workbook,
        (top, bottom): (u32, u32),
        looks: &[(bool, Bounds)],
    ) -> Result<Value> {
        let first = edit.from;
        let insertion = edit.insertion(id_base);
        let insert = insertion.id.clone().context("insertion without an ID")?;
        let deletion = edit.deletion(id_base);
        let delete = deletion.id.clone().context("deletion without an ID")?;
        // Each part is written to a scratch copy with the whole move.
        let part = PartOf {
            tried_after: true,
            ..PartOf::default()
        };
        let inserted = self.edit_sheet_as(id, proposal, &insertion, part)?;
        // Where the rows moved and the rows inserted are now.
        let mappings = read_mappings(&dir.join("mappings.yml"))?;
        let inspected = self.inspect(dir, false)?;
        let operations = excel::parse_operations(
            array(&mappings["operations"])?,
            &inspected.extraction.sheets,
        )?;
        let source_row = excel::line_position(&edit.sheet, first, &operations, true)
            .context("rows moved are deleted by a recorded operation")?;
        let target_row = excel::inserted_line(&edit.sheet, &insert, 0, &operations, true)
            .context("the rows inserted for the move")?;
        // Before the insertion, the rows go before the row it took.
        let (carried, placed) = carried_with(now, &edit.sheet, (top, bottom), target_row, looks)?;
        // The cells of the rows across the columns the sheet uses.
        let index = now
            .sheets
            .iter()
            .position(|s| s["name"] == edit.sheet.as_str())
            .context("moved sheet missing")?;
        let mut last_column = now.cells[index]
            .iter()
            .filter_map(|cell| excel::coordinate(&cell.address).ok().map(|(c, _)| c))
            .max()
            .unwrap_or(1);
        for range in now.sheets[index]["merges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if let Ok((column, _)) = excel::coordinate(range.rsplit(':').next().unwrap_or(range)) {
                last_column = last_column.max(column);
            }
        }
        let last_column = excel::column_name(last_column.min(16_384))?;
        // A formula reaching outside the workbook stands once: it is written
        // where it goes when its row is deleted, with the other formulas.
        let copied = self.copy_cells_but(
            id,
            proposal,
            &CopyRequest {
                sheet: edit.sheet.clone(),
                range: format!("A{source_row}:{last_column}{}", source_row + bottom - top),
                to: format!("A{target_row}"),
                // The rows inserted have the formats and merges already, and
                // the cells copied from are deleted after.
                formats: false,
                values: true,
                id: Some(format!("{id_base}-copy")),
                reason: edit.reason.clone(),
                base: None,
                dry_run: false,
            },
            reaches_outside,
        )?;
        ensure!(
            copied["range_widened"].is_null(),
            "the rows moved take part of a merge"
        );
        // The values alone are copied, which records edits and no operation.
        let mut recorded = vec![insert.clone()];
        let mut objects = vec![];
        for (index, object) in carried.iter().enumerate() {
            let object_id = format!("{id_base}-{}-{}", object.kind.replace('_', "-"), index + 1);
            let range = object
                .range
                .split_whitespace()
                .map(|part| moved_range(part, top, target_row))
                .collect::<Result<Vec<_>>>()?
                .join(" ");
            objects.push(CellSetting::Object(Box::new(ObjectRequest {
                sheet: edit.sheet.clone(),
                range,
                kind: object.kind.to_owned(),
                settings: object.settings.clone(),
                id: Some(object_id.clone()),
                reason: edit.reason.clone(),
                base: None,
                dry_run: false,
            })));
            recorded.push(object_id);
        }
        // What the rows carry is recorded together, after one trial write.
        if let Some(first) = objects.first() {
            let mut batch = self.setting_batch(id, proposal, first)?;
            for object in &objects {
                batch.add(self, object, &Unwritten::new())?;
            }
            self.record_batch(&batch).map_err(|refusal| refusal.error)?;
        }
        // The drawings on the rows go where they go, before the rows are
        // deleted: a deletion then takes them where they are.
        for (index, drawing) in placed.iter().enumerate() {
            let place_id = format!("{id_base}-place-{}", index + 1);
            let cell = |(column, row, _, _): (u32, u32, u64, u64)| -> Result<String> {
                Ok(format!(
                    "{}{}",
                    excel::column_name(column)?,
                    target_row + row - top
                ))
            };
            let [a, b] = drawing.corners;
            self.place_drawing(
                id,
                proposal,
                &super::DrawingRequest {
                    sheet: edit.sheet.clone(),
                    drawing: drawing.drawing.clone(),
                    from: Some(cell(a)?),
                    to: Some(cell(b)?),
                    offsets: Some([(a.2, a.3), (b.2, b.3)]),
                    placement: None,
                    size: None,
                    id: Some(place_id.clone()),
                    reason: edit.reason.clone(),
                    base: None,
                    dry_run: false,
                },
            )?;
            recorded.push(place_id);
        }
        let deleted = self.edit_sheet_as(id, proposal, &deletion, part)?;
        // The formulas reading the rows moved read them where Excel would.
        let followed = self.follow_moved_rows(
            id,
            proposal,
            edit,
            dir,
            now,
            ((top, bottom), target_row),
            &delete,
        )?;
        recorded.push(delete);
        Ok(json!({
            "state":"written",
            "operations":recorded,
            "at":target_row,
            "formulas":followed,
            "span":inserted["span"],
            "keys":inserted["keys"],
            "values":copied["values"],
            "deleted":deleted["span"],
            "content":deleted["content"],
            "check":deleted["check"],
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;
    use crate::excel::test_workbook::Package;

    fn request(from: u32, count: u32, position: Position) -> MoveRequest {
        MoveRequest {
            sheet: "S".into(),
            from,
            count,
            position,
            id: Some("m".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        }
    }

    fn after(row: &str) -> Position {
        Position::After(row.into())
    }

    /// What the rows 3 and 4 of `package` carry to row `at`.
    fn carried(package: &Package, at: u32) -> Result<(Vec<Carried>, Vec<Placed>)> {
        carried_with(&package.workbook(), "S", (3, 4), at, &[])
    }

    fn refusal(package: &Package, at: u32) -> String {
        let error = carried(package, at)
            .err()
            .expect("the move was not refused");
        let value = crate::data::rejection(&error).unwrap();
        assert_eq!(value["code"], "structural_edit_unsupported");
        value["message"].as_str().unwrap().to_owned()
    }

    /// An operation gives a note no empty author: it goes without one.
    #[test]
    fn a_note_without_an_author_is_carried() {
        for (author, settings) in [
            ("", json!({"text":"確認"})),
            ("佐藤", json!({"text":"確認","author":"佐藤"})),
        ] {
            let package = Package::content(r#"<sheetData><row r="3"><c r="A3"><v>1</v></c></row></sheetData><legacyDrawing r:id="v"/>"#)
                .part(
                    "xl/worksheets/_rels/sheet1.xml.rels",
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="c" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/></Relationships>"#,
                )
                .part(
                    "xl/comments1.xml",
                    format!(r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>{author}</author></authors><commentList><comment ref="A3" authorId="0"><text><t>確認</t></text></comment></commentList></comments>"#),
                );
            let (carried, _) = carried(&package, 9).unwrap();
            assert_eq!(carried.len(), 1);
            assert_eq!(
                (carried[0].kind, &carried[0].settings),
                ("set_note", &settings)
            );
        }
    }

    #[test]
    fn ranges_name_their_rows_in_order() {
        assert_eq!(rows_of("B3"), Some((3, 3)));
        assert_eq!(rows_of("B3:C9"), Some((3, 9)));
        assert_eq!(rows_of("C9:B3"), Some((3, 9)));
        assert_eq!(rows_of("A:B"), None);
        assert_eq!(rows_of(""), None);
    }

    #[test]
    fn a_range_moves_with_its_rows_up_and_down() {
        assert_eq!(moved_range("B5:C6", 5, 10).unwrap(), "B10:C11");
        assert_eq!(moved_range("B6", 5, 2).unwrap(), "B3");
        assert!(moved_range("B", 5, 2).is_err());
    }

    #[test]
    fn restoring_a_folder_removes_what_was_added_and_brings_back_the_rest() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        fs::create_dir(dir.join("content")).unwrap();
        fs::write(dir.join("a.yml"), "a").unwrap();
        fs::write(dir.join("content/p.yml"), "p").unwrap();
        let files = snapshot(dir).unwrap();
        fs::write(dir.join("a.yml"), "changed").unwrap();
        fs::write(dir.join("content/new.yml"), "new").unwrap();
        fs::remove_file(dir.join("content/p.yml")).unwrap();
        restore(dir, &files).unwrap();
        assert!(snapshot(dir).unwrap() == files);
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn rows_go_nowhere_among_themselves() {
        let package = book("<sheetData/>");
        for at in [3, 4, 5] {
            let error = carried(&package, at).err().unwrap();
            let value = crate::data::rejection(&error).unwrap();
            assert_eq!(value["code"], "invalid_position", "row {at}");
        }
        for at in [2, 6] {
            let (objects, drawings) = carried(&package, at).unwrap();
            assert!(objects.is_empty() && drawings.is_empty());
        }
    }

    /// A name whose range keeps its ends stays right; Excel would move the
    /// ends of the others with their cells.
    #[test]
    fn names_reading_the_rows_moved_are_refused_unless_their_ends_stay() {
        let named = |name: &str, text: &str| {
            book("<sheetData/>").workbook_content(&format!(
                r#"<definedNames><definedName name="{name}" localSheetId="0">{text}</definedName></definedNames>"#
            ))
        };
        assert!(
            refusal(&named("範囲", "S!$A$3"), 8).contains("the name 範囲 refers to the rows moved")
        );
        assert!(refusal(&named("範囲", "S!$A$2:$A$4"), 8).contains("範囲"));
        // The rows and their place both lie inside, or its ends stay.
        carried(&named("範囲", "S!$A$1:$A$9"), 8).unwrap();
        carried(&named("範囲", "S!$A$2:$A$6"), 9).unwrap();
        carried(&named("範囲", "S!$A$6:$A$9"), 12).unwrap();
        carried(&named("範囲", "T!$A$3"), 8).unwrap();
        carried(&named("_xlnm.Print_Area", "S!$A$3:$B$4"), 8).unwrap();
    }

    #[test]
    fn validations_go_with_their_rows_unless_they_read_cells_or_reach_out() {
        let validated = |range: &str, formula: &str| {
            book(&format!(
                r#"<sheetData/><dataValidations count="1"><dataValidation type="list" allowBlank="1" sqref="{range}"><formula1>{formula}</formula1></dataValidation></dataValidations>"#
            ))
        };
        let list = "\"可,否\"";
        let (objects, _) = carried(&validated("B3:B4", list), 8).unwrap();
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].kind, "set_validation");
        assert_eq!(objects[0].range, "B3:B4");
        assert_eq!(objects[0].settings["rule"]["formula1"], list);
        assert_eq!(objects[0].settings["rule"].get("range"), None);
        assert!(refusal(&validated("B3:B4", "$F$1:$F$3"), 8).contains("reads cells"));
        assert!(refusal(&validated("B2:B3", list), 8).contains("but not both"));
        // The place is inside the validated rows, the rows moved are not.
        assert!(refusal(&validated("B7:B9", list), 8).contains("but not both"));
        // Both inside: the insertion and deletion leave it as it is.
        let (objects, _) = carried(&validated("B1:B9", list), 8).unwrap();
        assert!(objects.is_empty());
    }

    #[test]
    fn a_conditional_format_split_by_the_move_is_refused() {
        let formatted = |range: &str| {
            book(&format!(
                r#"<sheetData/><conditionalFormatting sqref="{range}"><cfRule type="expression" priority="1"><formula>A1=1</formula></cfRule></conditionalFormatting>"#
            ))
        };
        assert!(refusal(&formatted("A3:A4"), 8).contains("the conditional format on A3:A4"));
        carried(&formatted("A1:A9"), 8).unwrap();
        carried(&formatted("A6"), 8).unwrap();
    }

    #[test]
    fn links_inside_the_document_go_with_their_rows() {
        let linked = |range: &str| {
            book(&format!(
                r#"<sheetData/><hyperlinks><hyperlink ref="{range}" location="T!A1" tooltip="表へ"/></hyperlinks>"#
            ))
        };
        let (objects, _) = carried(&linked("A3"), 8).unwrap();
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].kind, "set_link");
        assert_eq!(
            objects[0].settings,
            json!({"keep_format":true,"location":"T!A1","tooltip":"表へ"})
        );
        assert!(refusal(&linked("A4:A5"), 8).contains("reaches out of the rows moved"));
        assert!(carried(&linked("A6"), 9).unwrap().0.is_empty());
    }

    #[test]
    fn a_row_moved_down_takes_its_values_and_the_formulas_reading_it() {
        let project = Project::orders();
        let report = project
            .store
            .move_rows(BOOK, false, &request(3, 1, after("5")))
            .unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(
            project.shown("S")[3..],
            [
                "A2=りんご",
                "B2=2",
                "C2==B2*10",
                "A4=備考",
                "A5=みかん",
                "B5=3",
                "C5==B5*10"
            ]
        );
        assert_eq!(project.shown("T"), ["A1==S!C5"]);
    }

    #[test]
    fn a_row_moved_up_goes_before_the_row_named() {
        let project = Project::orders();
        project
            .store
            .move_rows(BOOK, false, &request(3, 1, Position::Before("2".into())))
            .unwrap();
        assert_eq!(
            project.shown("S")[3..],
            [
                "A2=みかん",
                "B2=3",
                "C2==B2*10",
                "A3=りんご",
                "B3=2",
                "C3==B3*10",
                "A5=備考"
            ]
        );
        assert_eq!(project.shown("T"), ["A1==S!C2"]);
    }

    /// The numbers of a move sent again are those before it, though other
    /// rows stand there now, and after later operations too.
    #[test]
    fn a_move_sent_again_is_unchanged_and_another_under_its_id_refused() {
        let project = Project::orders();
        project.insert_rows("new", after("1"), 1).unwrap();
        let send = |edit: &MoveRequest| project.store.move_rows(BOOK, false, edit);
        let edit = request(4, 1, after("6"));
        let written = send(&edit).unwrap();
        assert_eq!(written["state"], "written");
        project.insert_rows("later", after("1"), 2).unwrap();
        let files = project.files();
        let again = send(&edit).unwrap();
        assert_eq!(again["state"], "unchanged");
        assert_eq!(again["operations"], written["operations"]);
        assert_eq!(again["content"], project.content());
        let others = [
            request(3, 1, after("6")),
            request(4, 1, after("7")),
            request(4, 2, after("6")),
            request(2, 1, after("6")),
        ];
        for other in &others {
            assert_eq!(code(send(other)), "operation_id_conflict");
        }
        assert!(project.files() == files);
    }

    #[test]
    fn a_planned_move_writes_nothing() {
        let project = Project::orders();
        let before = project.files();
        let mut edit = request(2, 2, after("5"));
        edit.dry_run = true;
        let report = project.store.move_rows(BOOK, false, &edit).unwrap();
        assert_eq!(report["state"], "planned");
        assert!(project.files() == before);
    }

    #[test]
    fn moves_that_name_no_rows_to_move_are_refused() {
        let project = Project::orders();
        let before = project.files();
        let refuse = |edit: MoveRequest| code(project.store.move_rows(BOOK, false, &edit));
        assert_eq!(refuse(request(2, 0, after("5"))), "invalid_count");
        assert_eq!(refuse(request(2, 1, after("2"))), "invalid_position");
        assert_eq!(refuse(request(2, 2, after("1"))), "invalid_position");
        let mut edit = request(2, 1, after("5"));
        edit.sheet = "無い".into();
        assert_eq!(refuse(edit), "sheet_not_found");
        let mut edit = request(2, 1, after("5"));
        edit.base = Some("0".repeat(64));
        assert_eq!(refuse(edit), "base_changed");
        assert!(project.files() == before);
    }

    #[test]
    fn rows_a_pending_operation_inserted_are_not_moved() {
        let project = Project::orders();
        project.insert_rows("new", after("2"), 1).unwrap();
        // Row 3 is the new row; rows 2 to 4 hold it between two originals.
        for (from, count) in [(3, 1), (2, 3)] {
            let edit = request(from, count, after("6"));
            assert_eq!(
                code(project.store.move_rows(BOOK, false, &edit)),
                "structural_edit_unsupported"
            );
        }
    }
}
