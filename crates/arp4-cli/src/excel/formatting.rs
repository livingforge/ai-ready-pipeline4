//! Format operations (`format_cells`) written into a workbook last, after
//! its values, fonts and row and column operations: each operation names its
//! range in the cells the operations recorded before it leave, so those
//! recorded after it move the range as they move the cells. Only formats,
//! row heights, column widths and merges change; every value stays.
use super::fonts::{Line, Shown, SideLine, StyleFormats};
use super::import::{number_format_codes, sheet_parts};
use super::painting::{MergeList, Painting, Span, column_format, inside, row_format, span_of};
use super::references::Piece;
use super::*;
use std::cell::RefCell;
use std::rc::Rc;

/// The most cells one operation formats.
const MAX_CELLS: u64 = 1_000_000;

/// Writes `formats` into the workbook at `path`, which the other edits and
/// the row and column operations `structural` wrote of `original`, and
/// returns the parts they change. The lines and stripes of the tables rows
/// are inserted into and deleted from are kept up between them ([`upkeep`]).
pub(super) fn apply_formats(
    original: &Workbook,
    path: &Path,
    structural: &[StructuralOperation],
    formats: &[FormatOperation],
) -> Result<Vec<String>> {
    let mut tables = Tables::of(original, structural);
    // Without formats the original tells the upkeep, unless cells shifted
    // alone stand in other rows by then, and most tables need none: the
    // workbook written is not read for it.
    let kept;
    let formats = if formats.is_empty() && !tables.shifted() {
        kept = tables.operations()?;
        tables.upkeep.clear();
        kept.as_slice()
    } else {
        formats
    };
    if formats.is_empty() && tables.upkeep.is_empty() {
        return Ok(vec![]);
    }
    let book = Workbook::open(path)?;
    let styles_text = book
        .parts
        .get("xl/styles.xml")
        .map(|bytes| std::str::from_utf8(bytes))
        .transpose()?;
    // The operations of each sheet together: they change nothing of another,
    // and each worksheet is read and written once for all of them.
    let mut by_part: BTreeMap<&str, Vec<&FormatOperation>> = BTreeMap::new();
    let parts: BTreeMap<&str, &str> = book
        .sheets
        .iter()
        .map(|sheet| Ok((string(&sheet["name"])?, string(&sheet["part"])?)))
        .collect::<Result<_>>()?;
    for operation in formats {
        let part = parts
            .get(operation.sheet.as_str())
            .with_context(|| format!("format sheet {} is missing", operation.sheet))?;
        by_part.entry(*part).or_default().push(operation);
    }
    let mut names: BTreeMap<&str, &str> = BTreeMap::new();
    for name in tables.upkeep.keys() {
        if let Some(part) = parts.get(name) {
            by_part.entry(*part).or_default();
            names.insert(*part, *name);
        }
    }
    let mut styles = None;
    let shared = SharedStrings::new(&book.parts);
    let mut patched: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (part, formats) in by_part {
        let text = std::str::from_utf8(&book.parts[part])?;
        let doc = xml(text.as_bytes())?;
        let mut painting = Painting::new(text, &doc)?;
        let mut due = names
            .get(part)
            .and_then(|name| tables.upkeep.get(name))
            .map_or(&[][..], Vec::as_slice);
        let before = match names.get(part) {
            Some(name) => Some((*name, tables.text(name)?)),
            None => None,
        };
        let before_doc = before.map(|(_, text)| xml(text.as_bytes())).transpose()?;
        let before = match (before, &before_doc) {
            (Some((name, text)), Some(doc)) => Some(tables.before(name, text, doc)?),
            _ => None,
        };
        for operation in formats.into_iter().map(Some).chain([None]) {
            // What the rows inserted and deleted before it call for.
            while let (Some(before), [(after, upkeep), rest @ ..]) = (&before, due)
                && operation.is_none_or(|operation| *after < operation.preceding)
            {
                due = rest;
                let seen = Seen::new(before, structural, *after, Some(&mut painting));
                let kept = kept_up(upkeep, &seen, read_styles(&mut styles, styles_text)?)?;
                drop(seen);
                for operation in &kept {
                    paint(
                        &mut painting,
                        operation,
                        structural,
                        (&mut styles, styles_text),
                        &shared,
                    )?;
                }
            }
            if let Some(operation) = operation {
                paint(
                    &mut painting,
                    operation,
                    structural,
                    (&mut styles, styles_text),
                    &shared,
                )?;
                if let Some(before) = &before {
                    let styles = (&mut styles, styles_text);
                    before.paint_deleted(operation, structural, styles, &shared)?;
                }
            }
        }
        patched.insert(part.to_owned(), painting.write()?.into_bytes());
    }
    if let Some(styles) = styles {
        patched.insert("xl/styles.xml".into(), styles.finish()?.into_bytes());
    }
    patched.retain(|part, bytes| book.parts.get(part) != Some(bytes));
    if patched.is_empty() {
        return Ok(vec![]);
    }
    let staged = path.with_extension(format!(
        "formatted.{}",
        path.extension()
            .context("workbook without an extension")?
            .to_string_lossy()
    ));
    write_archive_without(&book.raw, &staged, &patched, &BTreeSet::new())?;
    // Formats change no value: every cell reads back as it was written.
    let written = Workbook::open(&staged)?;
    for (before, after) in book.cells.iter().zip(&written.cells) {
        let values = |cells: &[Cell]| -> BTreeMap<String, (Value, Option<Box<str>>)> {
            cells
                .iter()
                .map(|cell| {
                    (
                        cell.address.to_string(),
                        (cell.value.clone(), cell.formula.clone()),
                    )
                })
                .collect()
        };
        ensure!(
            values(before) == values(after),
            "a format operation changed cell values"
        );
    }
    fs::rename(&staged, path)?;
    Ok(patched.into_keys().collect())
}

/// The tables of the workbook `original` whose lines or stripes the row
/// operations of `structural` may change, by sheet.
struct Tables<'a> {
    original: &'a Workbook,
    structural: &'a [StructuralOperation],
    upkeep: BTreeMap<&'a str, Vec<(usize, Upkeep)>>,
}

impl<'a> Tables<'a> {
    /// Those of `structural`; none for a workbook without styles.
    fn of(original: &'a Workbook, structural: &'a [StructuralOperation]) -> Self {
        let styled = original.parts.contains_key("xl/styles.xml");
        let sheets: BTreeSet<&str> = structural
            .iter()
            .filter(|operation| styled && changes_tables(operation))
            .map(|operation| operation.sheet.as_str())
            .filter(|name| original.sheets.iter().any(|sheet| sheet["name"] == *name))
            .collect();
        Self {
            original,
            structural,
            upkeep: sheets
                .into_iter()
                .map(|name| (name, upkeep(name, structural)))
                .collect(),
        }
    }

    /// Whether cells of a sheet with such tables are shifted alone.
    fn shifted(&self) -> bool {
        (self.structural.iter()).any(|operation| {
            !operation.whole() && self.upkeep.contains_key(operation.sheet.as_str())
        })
    }

    /// The worksheet `name` of the original.
    fn text(&self, name: &str) -> Result<&'a str> {
        let sheet = self
            .original
            .sheets
            .iter()
            .find(|sheet| sheet["name"] == name)
            .with_context(|| format!("sheet {name} is missing"))?;
        Ok(std::str::from_utf8(
            &self.original.parts[string(&sheet["part"])?],
        )?)
    }

    /// The sheet `name` of the original, whose worksheet is `text`, read as
    /// `doc`.
    fn before<'o>(&self, name: &'o str, text: &'o str, doc: &'o Document<'o>) -> Result<Before<'o>>
    where
        'a: 'o,
    {
        Ok(Before {
            name,
            doc,
            painting: RefCell::new(Painting::new(text, doc)?),
        })
    }

    /// The format operations the upkeep takes where nothing else is
    /// formatted.
    fn operations(&self) -> Result<Vec<FormatOperation>> {
        let mut operations = vec![];
        if self.upkeep.is_empty() {
            return Ok(operations);
        }
        let styles =
            StyleFormats::new(std::str::from_utf8(&self.original.parts["xl/styles.xml"])?)?;
        for (name, upkeep) in &self.upkeep {
            let text = self.text(name)?;
            let doc = xml(text.as_bytes())?;
            let before = self.before(name, text, &doc)?;
            for (after, upkeep) in upkeep {
                let seen = Seen::new(&before, self.structural, *after, None);
                operations.extend(kept_up(upkeep, &seen, &styles)?);
            }
        }
        Ok(operations)
    }
}

/// Applies `operation` to its sheet, `painting`, whose rows and columns the
/// operations `structural` moved. `styles` is read from the styles part
/// `styles_text` when the first operation needs it.
fn paint<'a>(
    painting: &mut Painting<'_>,
    operation: &FormatOperation,
    structural: &[StructuralOperation],
    (styles, styles_text): (&mut Option<StyleFormats<'a>>, Option<&'a str>),
    shared: &SharedStrings<'_>,
) -> Result<()> {
    let later: Vec<&StructuralOperation> = structural[operation.preceding..]
        .iter()
        .filter(|later| later.sheet == operation.sheet)
        .collect();
    if let Some(to) = &operation.copy_to {
        return copy_formats(
            painting,
            operation,
            to,
            structural,
            (styles, styles_text),
            shared,
        );
    }
    // The cells' formats and a merge go with the cells a later shift
    // moves within its band; rows and columns keep their sizes. Cells
    // later insertions format like the formatted ones take the format too.
    let reached = reach(
        Area::parse(&operation.range)?,
        structural,
        operation.preceding,
        &operation.sheet,
        operation.merge,
    )?;
    if let Some(height) = operation.row_height {
        for &rows in &reached.rows {
            painting.set_row_heights(rows, height);
        }
    }
    if let Some(width) = operation.column_width {
        for &columns in &reached.columns {
            painting.set_column_widths(columns, width)?;
        }
    }
    let from = operation
        .from
        .as_deref()
        .map(|cell| -> Result<(u32, u32)> {
            let area = map_area(Area::parse(cell)?, &later)?.with_context(|| {
                format!(
                    "{}!{cell}, whose format {} copies, is deleted by a later operation",
                    operation.sheet, operation.id
                )
            })?;
            Ok((area.first_column(), area.first_row()))
        })
        .transpose()?;
    let needs_styles = from.is_some()
        || !operation.alignment.is_empty()
        || !operation.look.is_empty()
        || !operation.borders.is_empty();
    if needs_styles {
        let styles = read_styles(styles, styles_text)?;
        format_cells(painting, operation, structural, from, styles)?;
    }
    for part in reached.cells {
        let part = span_of(part)?;
        match operation.merge {
            Some(true) => painting.merge(&operation.range, part)?,
            // Cells deleted since may have taken the merge with them.
            Some(false)
                if reached.moved
                    && !painting
                        .merges_meeting(part)?
                        .iter()
                        .any(|merged| inside(merged.span, part)) => {}
            Some(false) => painting.unmerge(&operation.range, part)?,
            None => {}
        }
    }
    Ok(())
}

/// The formats of the workbook, read from the styles part `source` once.
fn read_styles<'s, 'a>(
    styles: &'s mut Option<StyleFormats<'a>>,
    source: Option<&'a str>,
) -> Result<&'s mut StyleFormats<'a>> {
    match styles {
        Some(styles) => Ok(styles),
        None => {
            let source =
                source.context("the workbook has no styles part, so ARP cannot format cells")?;
            Ok(styles.insert(StyleFormats::new(source)?))
        }
    }
}

/// The rows or columns the ones `insertion` inserts take their format from in
/// turn, where the operations `before` it leave them: the style rows of whole
/// rows, else the line before; none for a style row deleted since.
pub(super) fn style_lines(
    insertion: &StructuralOperation,
    before: &[StructuralOperation],
) -> Vec<Option<u32>> {
    if insertion.row_operation() && insertion.whole() {
        if let Some(above) = insertion.row_above(before) {
            return vec![Some(above)];
        }
        return (0..insertion.style_rows.max(1))
            .map(|offset| {
                let row = insertion.style_from? + offset;
                line_position(&insertion.sheet, row, before, true)
            })
            .collect();
    }
    vec![insertion.at.checked_sub(1).filter(|&line| line > 0)]
}

/// The format operations of `values` that change merges.
pub fn parse_merge_operations(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
) -> Result<Vec<FormatOperation>> {
    let changes = |value: &&Value| {
        value["kind"] == "copy_cells"
            || value["kind"] == "format_cells" && value["merge"].is_boolean()
    };
    if !values.iter().any(|value| changes(&value)) {
        return Ok(vec![]);
    }
    let mut formats = parse_format_operations(values, sheets)?;
    formats.retain(|format| format.merge.is_some() || format.copy_to.is_some());
    Ok(formats)
}

/// The merges of a sheet where its operations leave them.
pub struct WrittenMerges {
    list: MergeList,
    made: bool,
}

impl WrittenMerges {
    /// The merges of `sheet` as the row and column operations `structural`
    /// and then the `formats` recorded among them leave them: those the
    /// formats take apart are gone, and those they make are there where
    /// `made` asks for them. Without, they are the merges values are checked
    /// against before the trial write, which refuses a value a merge made
    /// hides.
    pub fn new(
        sheet: &Value,
        structural: &[StructuralOperation],
        formats: &[FormatOperation],
        made: bool,
    ) -> Result<Self> {
        let name = string(&sheet["name"])?;
        let mut merges = Self {
            list: MergeList::of(&merges_after(sheet, structural)?)?,
            made,
        };
        for format in formats.iter().filter(|format| format.sheet == name) {
            merges.apply(format, structural)?;
        }
        Ok(merges)
    }

    /// Changes them as `format` does, with the operations of `structural`
    /// recorded after it.
    pub fn apply(
        &mut self,
        format: &FormatOperation,
        structural: &[StructuralOperation],
    ) -> Result<()> {
        if let Some(to) = &format.copy_to {
            let later: Vec<&StructuralOperation> = structural
                .iter()
                .skip(format.preceding)
                .filter(|later| later.sheet == format.sheet)
                .collect();
            // A copy whose cells are gone is refused as it is written.
            let range = Area::parse(&format.range)?;
            let Some(source) = map_area(range, &later)? else {
                return Ok(());
            };
            let source = span_of(source)?;
            let to = Area::parse(to)?;
            let (inserted, pieces) = pasted(range, to, structural, format)?;
            let copied = if self.made {
                self.list.spans_inside(source)
            } else {
                vec![]
            };
            if let Some(target) = around(pieces.iter().map(|piece| (piece.columns, piece.rows))) {
                for piece in &pieces {
                    self.list.take_meeting((piece.columns, piece.rows), target);
                }
            }
            for piece in &inserted {
                self.list.take_inside((piece.columns, piece.rows));
            }
            for merged in copied {
                for pasted in pasted_merges(merged, source, to, structural, format)? {
                    self.list.put(pasted)?;
                }
            }
            return Ok(());
        }
        let Some(merge) = format.merge.filter(|merge| !merge || self.made) else {
            return Ok(());
        };
        let area = Area::parse(&format.range)?;
        let reached = reach(
            area,
            structural,
            format.preceding,
            &format.sheet,
            format.merge,
        )?;
        for part in reached.cells {
            let span = span_of(part)?;
            if merge {
                self.list.put(span)?;
            } else {
                self.list.take_inside(span);
            }
        }
        Ok(())
    }

    /// The first and last columns and rows of the range `columns`, `rows`
    /// with the whole of every merge it takes part of, as Excel selects a
    /// merged cell whole.
    pub fn widened(&self, columns: (u32, u32), rows: (u32, u32)) -> ((u32, u32), (u32, u32)) {
        self.list.widened((columns, rows))
    }

    /// The merge hiding the cell at `column` and `row`: one holding it that
    /// it is not the top left cell of.
    pub fn hiding(&self, cell: (u32, u32)) -> Option<&str> {
        self.list.hiding(cell)
    }

    /// The merges as A1 texts.
    pub fn into_value(self) -> Value {
        self.list.into_value()
    }
}

/// What a format operation reaches after the operations recorded after it.
struct Reach {
    /// The parts its cells take, with the cells inserted after it that
    /// Excel formats like them.
    cells: Vec<Area>,
    /// The rows that take its height: its own, though its cells are deleted
    /// since, and the whole ones inserted after it that Excel sizes like them.
    rows: Vec<(u32, u32)>,
    /// The columns that take its width, likewise.
    columns: BTreeSet<(u32, u32)>,
    /// Whether an operation after it moves cells of the sheet.
    moved: bool,
}

/// The cells of the format range `area` after the operations of `sheet`
/// recorded at `preceding` and after in `structural`. Excel formats an
/// inserted row like its style row, and an inserted column or cell like the
/// one before it, so a format the operation gives those reaches the inserted
/// cells as well: a row formatted and then copied by inserting rows after it
/// copies the format given, as in Excel. Rows inserted between its rows like
/// another row, or like none, keep the format they came with. A merge made
/// (`merge` true) stays whole, and only rows inserted with the merges of its
/// rows get it too; one taken apart is so in the rows inserted like its own,
/// which would get it.
fn reach(
    area: Area,
    structural: &[StructuralOperation],
    preceding: usize,
    sheet: &str,
    merge: Option<bool>,
) -> Result<Reach> {
    let mut cells = vec![area];
    let mut later = false;
    for (index, operation) in structural.iter().enumerate().skip(preceding) {
        if operation.sheet != sheet {
            continue;
        }
        later = true;
        let mut alike = vec![];
        let mut mapped = vec![];
        for part in cells {
            let (own, like) = through(part, operation, &structural[..index], merge)?;
            mapped.extend(own);
            alike.extend(like);
        }
        cells = mapped;
        cells.extend(alike);
    }
    // A merge left with one cell is none.
    if merge == Some(true) {
        cells.retain(|area| {
            [area.columns, area.rows]
                .iter()
                .any(|span| span.is_none_or(|(first, last)| first < last))
        });
    }
    Ok(Reach {
        cells,
        rows: sized(area, structural, preceding, sheet, true)?,
        columns: sized(area, structural, preceding, sheet, false)?
            .into_iter()
            .collect(),
        moved: later,
    })
}

/// Where the cells of `part`, formatted alike, are after `operation`, and
/// those it inserts like them; `merge` as for [`reach`].
pub(super) fn through(
    part: Area,
    operation: &StructuralOperation,
    before: &[StructuralOperation],
    merge: Option<bool>,
) -> Result<(Vec<Area>, Vec<Area>)> {
    let alike = match merge {
        _ if !operation.insertion() => vec![],
        Some(true) => merged_alike(part, operation, before),
        _ => formatted_alike(part, operation, before),
    };
    let left_out = if merge.is_none() {
        unlike(operation, &alike)
    } else {
        vec![]
    };
    let own = map_format_area(part, &[operation], merge == Some(true))?
        .into_iter()
        .flat_map(|area| without_rows(area, &left_out))
        .collect();
    Ok((own, alike))
}

/// The cells the operations of `sheet` recorded at `preceding` and after in
/// `structural` insert across columns right after or right before cells of
/// `area`, while they lie between two cells still: Excel gives them the
/// format of the one before them with only the lines both draw.
fn between_cells(
    area: Area,
    structural: &[StructuralOperation],
    preceding: usize,
    sheet: &str,
) -> Result<Vec<Area>> {
    let mut parts = vec![area];
    // Each with the cells around it at both sides.
    let mut found: Vec<(Area, Area)> = vec![];
    for (index, operation) in structural.iter().enumerate().skip(preceding) {
        if operation.sheet != sheet {
            continue;
        }
        let across = operation.insertion() && !operation.row_operation();
        let mut made = vec![];
        if across {
            for &part in parts.iter().chain(found.iter().map(|(cells, _)| cells)) {
                made.extend(inserted_beside(part, operation));
            }
        }
        let go = |area: Area| -> Result<Vec<Area>> {
            let (mut own, alike) = through(area, operation, &structural[..index], None)?;
            if !across {
                own.extend(alike);
            }
            Ok(own)
        };
        let mut moved = vec![];
        for (cells, around) in found {
            let (cells, around) = (go(cells)?, go(around)?);
            if cells.len() == around.len() {
                moved.extend(cells.into_iter().zip(around));
            }
        }
        moved.extend(made);
        found = moved;
        let mut left = vec![];
        for part in parts {
            left.extend(go(part)?);
        }
        parts = left;
    }
    Ok(found
        .into_iter()
        .filter(|(cells, around)| {
            cells.rows == around.rows
                && cells
                    .columns
                    .zip(around.columns)
                    .is_some_and(|(cells, around)| around.0 < cells.0 && cells.1 < around.1)
        })
        .map(|(cells, _)| cells)
        .collect())
}

/// The cells `operation` inserts across columns right after or right before
/// cells of `part`, and those with the cells at both sides of them.
fn inserted_beside(part: Area, operation: &StructuralOperation) -> Option<(Area, Area)> {
    let ((first, last), rows) = (part.columns?, part.rows?);
    let rows = match operation.band {
        Some(band) => (rows.0.max(band.0), rows.1.min(band.1)),
        None => rows,
    };
    let (at, end) = (operation.at, operation.at + operation.count);
    if at < 2 || end > MAX_COLUMN || !(first..=last + 1).contains(&at) || rows.0 > rows.1 {
        return None;
    }
    let cells = |columns| Area {
        columns: Some(columns),
        rows: Some(rows),
    };
    Some((cells((at, end - 1)), cells((at - 1, end))))
}

/// The rows `insertion` inserts that none of `alike`, the parts of them made
/// like others, has.
fn unlike(insertion: &StructuralOperation, alike: &[Area]) -> Vec<u32> {
    if !(insertion.insertion() && insertion.row_operation() && insertion.whole()) {
        return vec![];
    }
    (insertion.at..insertion.at + insertion.count)
        .filter(|row| {
            !alike
                .iter()
                .filter_map(|area| area.rows)
                .any(|(first, last)| (first..=last).contains(row))
        })
        .collect()
}

/// The rows (`rows`) or columns of `area` after the operations of `sheet`
/// recorded at `preceding` and after in `structural`, with the whole ones
/// inserted among them that take the height or width of one of them, without
/// those inserted like others. No operation on the other axis, nor one that
/// shifts cells within a band, changes them.
fn sized(
    area: Area,
    structural: &[StructuralOperation],
    preceding: usize,
    sheet: &str,
    rows: bool,
) -> Result<Vec<(u32, u32)>> {
    // The first line of the other axis stands for all of it.
    let whole = |span| Area {
        columns: Some(if rows { (1, 1) } else { span }),
        rows: Some(if rows { span } else { (1, 1) }),
    };
    let span = |area: Area| if rows { area.rows } else { area.columns };
    let mut spans: Vec<(u32, u32)> = span(area).into_iter().collect();
    for (index, operation) in structural.iter().enumerate().skip(preceding) {
        if operation.sheet != sheet || operation.row_operation() != rows || !operation.whole() {
            continue;
        }
        let mut alike = vec![];
        if operation.insertion() {
            for &lines in &spans {
                alike.extend(formatted_alike(
                    whole(lines),
                    operation,
                    &structural[..index],
                ));
            }
        }
        let left_out = unlike(operation, &alike);
        let mut moved = vec![];
        for lines in spans {
            if let Some(area) = map_area(whole(lines), &[operation])? {
                moved.extend(without_rows(area, &left_out).into_iter().filter_map(span));
            }
        }
        moved.extend(alike.into_iter().filter_map(span));
        spans = moved;
    }
    Ok(spans)
}

/// The parts of `area` without the rows `rows`, which are in order.
fn without_rows(area: Area, rows: &[u32]) -> Vec<Area> {
    let Some((start, last)) = area.rows else {
        return vec![area];
    };
    let mut first = start;
    let mut parts = vec![];
    for &row in rows.iter().filter(|row| (start..=last).contains(*row)) {
        if first < row {
            parts.push(Area {
                rows: Some((first, row - 1)),
                ..area
            });
        }
        first = row + 1;
    }
    if first <= last {
        parts.push(Area {
            rows: Some((first, last)),
            ..area
        });
    }
    parts
}

/// The ranges merged as `part` is among the rows `operation` inserts with the
/// merges of its style rows: one in each group of them, where `part` lies
/// within the style rows as the operations `before` it leave them.
fn merged_alike(
    part: Area,
    operation: &StructuralOperation,
    before: &[StructuralOperation],
) -> Vec<Area> {
    let Some((top, bottom)) = part.rows.filter(|_| operation.merges) else {
        return vec![];
    };
    let lines = style_lines(operation, before);
    let line = |row| lines.iter().position(|&line| line == Some(row));
    let (Some(first), Some(last)) = (line(top), line(bottom)) else {
        return vec![];
    };
    if last.checked_sub(first) != Some((bottom - top) as usize) {
        return vec![];
    }
    (operation.at..operation.at + operation.count)
        .step_by(lines.len())
        .map(|group| Area {
            columns: part.columns,
            rows: Some((group + first as u32, group + last as u32)),
        })
        .collect()
}

/// The cells `operation` inserts that take their format from the cells of
/// `part` (both as the operations `before` it leave them): the rows
/// whose style row lies in it, or the columns or cells after one of it.
fn formatted_alike(
    part: Area,
    operation: &StructuralOperation,
    before: &[StructuralOperation],
) -> Vec<Area> {
    let (Some(columns), Some(rows)) = (part.columns, part.rows) else {
        return vec![];
    };
    let inside = |span: (u32, u32), position: u32| (span.0..=span.1).contains(&position);
    let inserted = (operation.at, operation.at + operation.count - 1);
    let lines = style_lines(operation, before);
    let before = lines.first().copied().flatten();
    match (operation.row_operation(), operation.band) {
        // Whole rows take their style rows in turn.
        (true, None) => {
            let mut found: Vec<Area> = vec![];
            for (row, source) in (inserted.0..=inserted.1).zip(lines.iter().cycle()) {
                if !source.is_some_and(|source| inside(rows, source)) {
                    continue;
                }
                match found.last_mut() {
                    Some(last) if last.rows.is_some_and(|(_, end)| end + 1 == row) => {
                        last.rows = last.rows.map(|(start, _)| (start, row));
                    }
                    _ => found.push(Area {
                        columns: Some(columns),
                        rows: Some((row, row)),
                    }),
                }
            }
            found
        }
        (false, None) if before.is_some_and(|before| inside(columns, before)) => vec![Area {
            columns: Some(inserted),
            rows: Some(rows),
        }],
        // Cells shifted down or right take the cells above or left of them,
        // in the columns or rows of the band.
        (true, Some((first, last))) if before.is_some_and(|before| inside(rows, before)) => {
            let (low, high) = (columns.0.max(first), columns.1.min(last));
            if low > high {
                return vec![];
            }
            vec![Area {
                columns: Some((low, high)),
                rows: Some(inserted),
            }]
        }
        (false, Some((first, last))) if before.is_some_and(|before| inside(columns, before)) => {
            let (low, high) = (rows.0.max(first), rows.1.min(last));
            if low > high {
                return vec![];
            }
            vec![Area {
                columns: Some(inserted),
                rows: Some((low, high)),
            }]
        }
        _ => vec![],
    }
}

/// Where a cell the operations leave takes its number format from.
#[derive(Debug, PartialEq)]
pub(crate) enum FormatSource<'a> {
    /// A format operation gives it this code.
    Given(&'a str),
    /// The cell of the original at this column and row, whose format it has;
    /// a row or column of 0 is none, of a row or column inserted like no
    /// other.
    Cell(u32, u32),
}

/// Traces cells back to what gives them their number formats, as writing the
/// operations gives them: a cell of a row an operation inserts has the format
/// of its style row, one of a column or a band that of the cell before it.
pub(crate) struct NumberFormats<'a> {
    sheets: std::collections::HashMap<&'a str, SheetFormats<'a>>,
}

#[derive(Default)]
struct SheetFormats<'a> {
    operations: Vec<StructuralOperation>,
    /// The format operations recorded after each number of `operations`, by
    /// the cells they give a format to.
    given: Vec<AreaIndex<&'a FormatOperation>>,
}

impl<'a> NumberFormats<'a> {
    pub(crate) fn new(
        structural: &'a [StructuralOperation],
        formats: &'a [FormatOperation],
    ) -> Result<Self> {
        type Given<'a> = Vec<Vec<((u32, u32), (u32, u32), &'a FormatOperation)>>;
        let mut sheets: std::collections::HashMap<&str, (Vec<StructuralOperation>, Given<'a>)> =
            Default::default();
        let mut formats = formats
            .iter()
            .filter(|format| {
                format.copy_to.is_some()
                    || format.from.is_some()
                    || format.look.number_format.is_some()
            })
            .peekable();
        for index in 0..=structural.len() {
            while let Some(format) = formats.next_if(|format| format.preceding <= index) {
                let area = Area::parse(&format.range)?;
                let (mut columns, mut rows) = (
                    area.columns.unwrap_or((1, MAX_COLUMN)),
                    area.rows.unwrap_or((1, MAX_ROW)),
                );
                if let Some(to) = &format.copy_to {
                    let (column, row) = coordinate(to)?;
                    columns = (column, column + columns.1 - columns.0);
                    rows = (row, row + rows.1 - rows.0);
                }
                let (operations, given) = sheets.entry(&format.sheet).or_default();
                given.resize_with(operations.len() + 1, Vec::new);
                given[operations.len()].push((rows, columns, format));
            }
            if let Some(operation) = structural.get(index) {
                let (operations, _) = sheets.entry(&operation.sheet).or_default();
                operations.push(operation.clone());
            }
        }
        Ok(Self {
            sheets: sheets
                .into_iter()
                .map(|(name, (operations, given))| {
                    let given = given.into_iter().map(AreaIndex::new).collect();
                    (name, SheetFormats { operations, given })
                })
                .collect(),
        })
    }

    /// What gives the cell the operations leave at (`column`, `row`) of
    /// `sheet` its number format.
    pub(crate) fn of(&self, sheet: &str, at: (u32, u32)) -> Result<FormatSource<'a>> {
        let Some(SheetFormats { operations, given }) = self.sheets.get(sheet) else {
            return Ok(FormatSource::Cell(at.0, at.1));
        };
        let mut place = FormatPlace::new(at);
        for done in (0..=operations.len()).rev() {
            // The last format operation reaching the cell first; one taking
            // the format of another cell leads to what gave that its own.
            let mut before = usize::MAX;
            while let Some(found) = given.get(done).and_then(|given| {
                given
                    .containing(place.column, place.row)
                    .filter(|found| found.order < before)
                    .max_by_key(|found| found.order)
            }) {
                before = found.order;
                let format = found.value;
                if format.copy_to.is_some() {
                    let source = Area::parse(&format.range)?;
                    place = FormatPlace::new((
                        place.column - found.columns.0 + source.first_column(),
                        place.row - found.rows.0 + source.first_row(),
                    ));
                } else if let Some(code) = &format.look.number_format {
                    return Ok(FormatSource::Given(code));
                } else if let Some(from) = &format.from {
                    place = FormatPlace::new(coordinate(from)?);
                }
            }
            if let Some(last) = done.checked_sub(1) {
                place.before(operations, last);
            }
        }
        let (column, row) = place.original();
        Ok(FormatSource::Cell(column, row))
    }
}

/// The number formats the cells of a workbook show, those that hold nothing,
/// which its extraction does not record, too: the cell's own, else its row's,
/// else its column's.
pub(crate) struct ShownFormats<'a> {
    parts: std::borrow::Cow<'a, BTreeMap<String, Vec<u8>>>,
    /// The part of each worksheet, by its name.
    sheets: BTreeMap<String, String>,
    /// The code of each cell format (`cellXfs`).
    codes: Vec<String>,
    /// What each sheet asked for writes, read once.
    read: std::collections::HashMap<String, SheetStyles>,
}

/// The cell formats a worksheet writes, as indexes into `cellXfs`.
#[derive(Default)]
struct SheetStyles {
    cells: std::collections::HashMap<(u32, u32), usize>,
    rows: std::collections::HashMap<u32, usize>,
    /// `(min, max, format)`, from the left.
    columns: Vec<(u32, u32, usize)>,
    /// The last row given a height and the last column given a width, or 0.
    sized: (u32, u32),
}

impl ShownFormats<'static> {
    /// Those of the workbook file `raw`, of which no sheet is read yet.
    pub(crate) fn of_file(raw: &[u8]) -> Result<Self> {
        Self::new(std::borrow::Cow::Owned(Workbook::parts_of(raw)?))
    }
}

impl<'a> ShownFormats<'a> {
    fn new(parts: std::borrow::Cow<'a, BTreeMap<String, Vec<u8>>>) -> Result<Self> {
        let styles = parts
            .get("xl/styles.xml")
            .map(|bytes| xml(bytes))
            .transpose()?;
        let formats = number_format_codes(styles.as_ref())?;
        let codes = styles
            .iter()
            .filter_map(|doc| child(doc.root_element(), "cellXfs"))
            .flat_map(|xfs| xfs.children().filter(|n| n.has_tag_name((NS, "xf"))))
            .map(|xf| {
                xf.attribute("numFmtId")
                    .and_then(|id| formats.get(&id.parse().ok()?))
                    .map_or("General", String::as_str)
                    .to_owned()
            })
            .collect();
        drop(styles);
        let sheets = sheet_parts(&parts)?
            .0
            .into_iter()
            .map(|(name, part, _)| (name, part))
            .collect();
        Ok(Self {
            parts,
            sheets,
            codes,
            read: Default::default(),
        })
    }

    /// The number format of the cell at (`column`, `row`) of `sheet`; none
    /// where no worksheet has that name. The first cell of a sheet reads all
    /// of the sheet, the others none.
    pub(crate) fn of(&mut self, sheet: &str, (column, row): (u32, u32)) -> Result<Option<&str>> {
        if !self.read.contains_key(sheet) {
            let Some(bytes) = self.sheets.get(sheet).and_then(|part| self.parts.get(part)) else {
                return Ok(None);
            };
            self.read
                .insert(sheet.to_owned(), SheetStyles::read(bytes)?);
        }
        let styles = &self.read[sheet];
        let format = styles
            .cells
            .get(&(column, row))
            .or_else(|| styles.rows.get(&row))
            .copied()
            .or_else(|| {
                let at = styles.columns.partition_point(|(_, max, _)| *max < column);
                let (min, _, style) = styles.columns.get(at)?;
                (*min <= column).then_some(*style)
            });
        Ok(Some(
            format
                .and_then(|format| self.codes.get(format))
                .map_or("General", String::as_str),
        ))
    }
}

/// The last row and column of the worksheet `sheet` of the workbook file `raw`
/// holding a cell with a format, and the last ones given a height and a width;
/// 0 where there is none. Reads the worksheet.
pub fn formatted_extent(raw: &[u8], sheet: &str) -> Result<((u32, u32), (u32, u32))> {
    let mut formats = ShownFormats::of_file(raw)?;
    formats.of(sheet, (1, 1))?;
    let Some(styles) = formats.read.get(sheet) else {
        return Ok(((0, 0), (0, 0)));
    };
    let formatted = (styles.cells.iter())
        .filter(|(_, format)| **format != 0)
        .fold((0, 0), |(rows, columns), ((column, row), _)| {
            (rows.max(*row), columns.max(*column))
        });
    Ok((formatted, styles.sized))
}

impl SheetStyles {
    fn read(bytes: &[u8]) -> Result<Self> {
        let doc = xml(bytes)?;
        let root = doc.root_element();
        let mut styles = Self::default();
        let index = |node: Node<'_, '_>, name: &str| -> Option<usize> {
            node.attribute(name).and_then(|v| v.parse().ok())
        };
        for column in child(root, "cols")
            .iter()
            .flat_map(|cols| cols.children().filter(|n| n.has_tag_name((NS, "col"))))
        {
            let bound = |name| column.attribute(name).and_then(|v| v.parse::<u32>().ok());
            if let (Some(min), Some(max), Some(style)) =
                (bound("min"), bound("max"), index(column, "style"))
            {
                styles.columns.push((min, max, style));
            }
            if let (Some(max), Some(_)) = (bound("max"), column.attribute("width")) {
                styles.sized.1 = styles.sized.1.max(max.min(MAX_COLUMN));
            }
        }
        styles.columns.sort_unstable();
        for row in child(root, "sheetData")
            .iter()
            .flat_map(|data| data.children().filter(|n| n.has_tag_name((NS, "row"))))
        {
            let number = row.attribute("r").and_then(|r| r.parse().ok());
            if let (Some(number), Some(style)) = (number, row_format(&row)) {
                styles.rows.insert(number, style);
            }
            if let (Some(number), Some(_)) = (number, row.attribute("ht")) {
                styles.sized.0 = styles.sized.0.max(number);
            }
            for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
                if let Some(address) = cell.attribute("r") {
                    styles
                        .cells
                        .insert(coordinate(address)?, index(cell, "s").unwrap_or(0));
                }
            }
        }
        Ok(styles)
    }
}

/// Gives the cells of the range of `operation` its format, that of the cell
/// `from` first, and those the operations of `structural` after it insert
/// like them. A line is drawn at an edge of the range as it was recorded: it
/// stays with its cell, or goes with it when that is deleted, as in Excel.
fn format_cells(
    painting: &mut Painting<'_>,
    operation: &FormatOperation,
    structural: &[StructuralOperation],
    from: Option<(u32, u32)>,
    styles: &mut StyleFormats<'_>,
) -> Result<()> {
    let range = Area::parse(&operation.range)?;
    let recorded = span_of(range)?;
    let (mut inserted, own) = pasted(range, range, structural, operation)?;
    // The cells inserted across columns come last, after those beside them.
    inserted.sort_by_key(|piece| piece.alike.0);
    let cells: u64 = own
        .iter()
        .chain(&inserted)
        .map(|Piece { columns, rows, .. }| {
            u64::from(columns.1 - columns.0 + 1) * u64::from(rows.1 - rows.0 + 1)
        })
        .sum();
    ensure!(
        cells <= MAX_CELLS,
        "format range {} holds {cells} cells; format at most {MAX_CELLS} at a time",
        operation.range
    );
    // The format copied is read before any cell changes.
    let source = from
        .map(|(column, row)| painting.format_at(column, row))
        .transpose()?;
    let redrawn = source.is_some() || !operation.borders.is_empty();
    let ((left, _), (top, _)) = recorded;
    for piece in own.iter().chain(&inserted) {
        let mut next = BTreeMap::new();
        if piece.alike.0 && redrawn && piece.columns.1 < MAX_COLUMN {
            for row in piece.rows.0..=piece.rows.1 {
                next.insert(row, painting.format_at(piece.columns.1 + 1, row)?);
            }
        }
        painting.restyle((piece.columns, piece.rows), |column, row, current| {
            let mut style = source.unwrap_or(current);
            if !operation.alignment.is_empty() {
                style = styles.with_alignment(style, &operation.alignment)?;
            }
            let (across, down) = piece.offsets(column, row);
            let cell = (left + across, top + down);
            let lines = sides_of(&operation.borders, recorded, cell);
            let style = styles.with_look(style, &operation.look, &lines)?;
            Ok(Some(match next.get(&row) {
                Some(&next) if next != style => styles.with_shared_borders(style, next)?,
                _ => style,
            }))
        })?;
    }
    if redrawn {
        let beside = between_cells(range, structural, operation.preceding, &operation.sheet)?;
        share_lines(painting, &beside, styles)?;
    }
    if !operation.borders.is_empty() {
        face_neighbors(painting, operation, structural, styles)?;
    }
    Ok(())
}

/// Takes away the lines of the cells around the range of `operation` facing
/// it on the edges it gives a line or takes one from, as Excel keeps a line of
/// an edge with the cells it formats: the line goes with them when they move
/// or are deleted, and none is left where none is asked for. So do the cells
/// the operations of `structural` after it insert like those around it.
fn face_neighbors(
    painting: &mut Painting<'_>,
    operation: &FormatOperation,
    structural: &[StructuralOperation],
    styles: &mut StyleFormats<'_>,
) -> Result<()> {
    let recorded = span_of(Area::parse(&operation.range)?)?;
    let (columns, rows) = recorded;
    // The cells past each edge, the side of theirs facing it, and the side of
    // the range's cells there.
    let above = (rows.0 > 1).then(|| (columns, (rows.0 - 1, rows.0 - 1)));
    let below = (rows.1 < MAX_ROW).then(|| (columns, (rows.1 + 1, rows.1 + 1)));
    let left = (columns.0 > 1).then(|| ((columns.0 - 1, columns.0 - 1), rows));
    let right = (columns.1 < MAX_COLUMN).then(|| ((columns.1 + 1, columns.1 + 1), rows));
    let strips = [(above, 3, 2), (below, 2, 3), (left, 1, 0), (right, 0, 1)];
    const SIDES: [&str; 4] = ["left", "right", "top", "bottom"];
    for (strip, facing, side) in strips {
        let Some(strip) = strip else {
            continue;
        };
        let area = Area {
            columns: Some(strip.0),
            rows: Some(strip.1),
        };
        let (inserted, own) = pasted(area, area, structural, operation)?;
        let mut changed = false;
        for piece in own.iter().chain(&inserted) {
            painting.restyle((piece.columns, piece.rows), |column, row, current| {
                let (across, down) = piece.offsets(column, row);
                let cell = (
                    (strip.0.0 + across).clamp(columns.0, columns.1),
                    (strip.1.0 + down).clamp(rows.0, rows.1),
                );
                let given = sides_of(&operation.borders, recorded, cell)[side].is_some();
                if !given || !styles.draws(current, SIDES[facing])? {
                    return Ok(None);
                }
                changed = true;
                let mut lines: [Option<Option<Line>>; 4] = Default::default();
                lines[facing] = Some(None);
                let format = styles.with_look(current, &CellLook::default(), &lines)?;
                Ok(Some(format))
            })?;
        }
        if changed {
            let beside = between_cells(area, structural, operation.preceding, &operation.sheet)?;
            share_lines(painting, &beside, styles)?;
        }
    }
    Ok(())
}

/// Gives the cells of `parts`, inserted across columns between two cells, the
/// format of the one before them with only the lines both draw.
fn share_lines(
    painting: &mut Painting<'_>,
    parts: &[Area],
    styles: &mut StyleFormats<'_>,
) -> Result<()> {
    for &part in parts {
        let (columns, rows) = span_of(part)?;
        if columns.0 == 1 || columns.1 == MAX_COLUMN {
            continue;
        }
        for row in rows.0..=rows.1 {
            let style = painting.format_at(columns.0 - 1, row)?;
            let next = painting.format_at(columns.1 + 1, row)?;
            let shared = styles.with_shared_borders(style, next)?;
            painting.restyle((columns, (row, row)), |_, _, _| Ok(Some(shared)))?;
        }
    }
    Ok(())
}

/// Copies the formats, those of single characters among them where the text
/// is the same, and the merges of the cells of the range of `operation` (a
/// `copy_cells`) to the range of its size at `to`, both moved by the
/// operations of `structural` after it, as Excel pastes them: the merges
/// inside the place pasted to give way to those of the range copied, and one
/// reaching out of it is refused. Rows, columns and cells those operations
/// insert like cells pasted take the format pasted on those.
fn copy_formats<'a>(
    painting: &mut Painting<'_>,
    operation: &FormatOperation,
    to: &str,
    structural: &[StructuralOperation],
    (styles, styles_text): (&mut Option<StyleFormats<'a>>, Option<&'a str>),
    shared: &SharedStrings<'_>,
) -> Result<()> {
    let later: Vec<&StructuralOperation> = structural
        .iter()
        .skip(operation.preceding)
        .filter(|later| later.sheet == operation.sheet)
        .collect();
    let recorded = Area::parse(&operation.range)?;
    let size = |area: Area| -> Result<(u32, u32)> {
        let (columns, rows) = (
            area.columns.context("copied range without columns")?,
            area.rows.context("copied range without rows")?,
        );
        Ok((columns.1 - columns.0, rows.1 - rows.0))
    };
    let (width, height) = size(recorded)?;
    let source = copied_cells(&operation.id, recorded, &later)?;
    let (from_column, from_row) = (source.first_column(), source.first_row());
    let to = Area::parse(to)?;
    ensure!(
        to.first_column() + width <= MAX_COLUMN && to.first_row() + height <= MAX_ROW,
        "the cells {} copies to run past the end of the sheet",
        operation.id
    );
    let (inserted, pieces) = pasted(recorded, to, structural, operation)?;
    // The formats of the cells copied, read before any changes.
    let mut copies = Vec::with_capacity((width as usize + 1) * (height as usize + 1));
    for row in from_row..=from_row + height {
        for column in from_column..=from_column + width {
            copies.push((
                painting.format_at(column, row)?,
                painting.text_at(column, row, shared)?,
            ));
        }
    }
    // The cell of `piece` that is at the column and row, among those copied.
    let copy_at = |piece: &Piece, column: u32, row: u32| {
        let (right, down) = piece.offsets(column, row);
        down as usize * (width as usize + 1) + right as usize
    };
    for piece in &pieces {
        painting.restyle((piece.columns, piece.rows), |column, row, _| {
            Ok(Some(copies[copy_at(piece, column, row)].0))
        })?;
    }
    for piece in &inserted {
        // Across columns, Excel keeps only the borders the cells on both
        // sides of the insertion draw alike.
        let mut next = BTreeMap::new();
        if piece.alike.0 && piece.columns.1 < MAX_COLUMN {
            for row in piece.rows.0..=piece.rows.1 {
                next.insert(row, painting.format_at(piece.columns.1 + 1, row)?);
            }
        }
        painting.restyle((piece.columns, piece.rows), |column, row, _| {
            let format = copies[copy_at(piece, column, row)].0;
            Ok(Some(match next.get(&row) {
                Some(&next) if next != format => {
                    read_styles(styles, styles_text)?.with_shared_borders(format, next)?
                }
                _ => format,
            }))
        })?;
    }
    let faced = Area {
        columns: Some((to.first_column(), to.first_column() + width)),
        rows: Some((to.first_row(), to.first_row() + height)),
    };
    let faced = between_cells(faced, structural, operation.preceding, &operation.sheet)?;
    if !faced.is_empty() {
        share_lines(painting, &faced, read_styles(styles, styles_text)?)?;
    }
    for piece in &pieces {
        for row in piece.rows.0..=piece.rows.1 {
            for column in piece.columns.0..=piece.columns.1 {
                let text = std::mem::take(&mut copies[copy_at(piece, column, row)].1);
                painting.give_text(column, row, text, shared)?;
            }
        }
    }
    // The merges of the cells copied, and those of the place pasted to.
    let source = (
        (from_column, from_column + width),
        (from_row, from_row + height),
    );
    let copied = painting.merges_meeting(source)?;
    if let Some(merged) = copied.iter().find(|merged| !inside(merged.span, source)) {
        bail!(
            "the cells {} copies reach part of the merged range {}; copy the whole merge",
            operation.id,
            merged.reference
        );
    }
    // None when all of it is deleted since, and only cells inserted like it
    // are left.
    let target = around(pieces.iter().map(|piece| (piece.columns, piece.rows)));
    let mut pasted_on: BTreeMap<Span, String> = BTreeMap::new();
    for piece in &pieces {
        for merged in painting.merges_meeting((piece.columns, piece.rows))? {
            ensure!(
                target.is_some_and(|target| inside(merged.span, target)),
                "the cells {} copies to reach part of the merged range {}, which Excel would refuse; take it apart first (documents format --unmerge) or copy to another place",
                operation.id,
                merged.reference
            );
            pasted_on.insert(merged.span, merged.reference.clone());
        }
    }
    // Rows inserted since like those pasted to have the merges pasted, not
    // the ones that gave way to them.
    for piece in &inserted {
        let span = (piece.columns, piece.rows);
        for merged in painting.merges_meeting(span)? {
            if inside(merged.span, span) {
                pasted_on.insert(merged.span, merged.reference.clone());
            }
        }
    }
    for (span, reference) in pasted_on {
        painting.unmerge(&reference, span)?;
    }
    for merged in copied {
        for pasted in pasted_merges(merged.span, source, to, structural, operation)? {
            painting.add_merge(pasted, Some(merged.span))?;
        }
    }
    Ok(())
}

/// The cells around all of `spans`.
fn around(spans: impl Iterator<Item = Span>) -> Option<Span> {
    spans.reduce(|(c, r), (columns, rows)| {
        (
            (c.0.min(columns.0), c.1.max(columns.1)),
            (r.0.min(rows.0), r.1.max(rows.1)),
        )
    })
}

/// The cells inserted since that are made like those `operation` copies from
/// `range` to `to`, and the pieces those pasted are in now.
fn pasted(
    range: Area,
    to: Area,
    structural: &[StructuralOperation],
    operation: &FormatOperation,
) -> Result<(Vec<Piece>, Vec<Piece>)> {
    let (indexes, later): (Vec<usize>, Vec<&StructuralOperation>) = structural
        .iter()
        .enumerate()
        .skip(operation.preceding)
        .filter(|(_, later)| later.sheet == operation.sheet)
        .unzip();
    let pieces = pasted_and_like(range, to, &later, |index| {
        style_lines(later[index], &structural[..indexes[index]])
    })?;
    Ok(pieces.into_iter().partition(Piece::inserted))
}

/// Where the merge `merged` of the cells `source` is when `operation` copies
/// them to the cell `to` and the operations of `structural` recorded after it
/// follow: none when one cell is left of it, and in the rows inserted with
/// the merges of those pasted to as well.
fn pasted_merges(
    merged: Span,
    source: Span,
    to: Area,
    structural: &[StructuralOperation],
    operation: &FormatOperation,
) -> Result<Vec<Span>> {
    let moved =
        |(first, last): (u32, u32), from: u32, to: u32| (first - from + to, last - from + to);
    let pasted = Area {
        columns: Some(moved(merged.0, source.0.0, to.first_column())),
        rows: Some(moved(merged.1, source.1.0, to.first_row())),
    };
    reach(
        pasted,
        structural,
        operation.preceding,
        &operation.sheet,
        Some(true),
    )?
    .cells
    .into_iter()
    .map(span_of)
    .collect()
}

/// The rows of a worksheet by number, with the formats of their cells.
pub(super) struct Grid<'a> {
    pub(super) prefix: String,
    pub(super) rows: BTreeMap<u32, Node<'a, 'a>>,
}

impl<'a> Grid<'a> {
    pub(super) fn read(doc: &'a Document<'a>, text: &str) -> Result<Self> {
        let data = child(doc.root_element(), "sheetData").context("missing sheetData")?;
        let prefix = element_tag(&text[data.range()])?
            .strip_suffix("sheetData")
            .context("invalid sheetData tag")?
            .to_owned();
        let mut rows = BTreeMap::new();
        for row in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
            rows.insert(
                row.attribute("r").context("row without number")?.parse()?,
                row,
            );
        }
        Ok(Self { prefix, rows })
    }
}

/// The format a cell left out of `row` shows in `column`: the row's, else
/// the column's.
fn shown_format(doc: &Document<'_>, row: Option<Node<'_, '_>>, column: u32) -> usize {
    row.as_ref()
        .and_then(row_format)
        .unwrap_or_else(|| column_format(doc, column))
}

/// The number formats the cells `places` (a sheet, a column and a row) of the
/// workbook of `parts` show ([`ShownFormats`]); none for a cell of no
/// worksheet. Each sheet named is read once.
pub fn number_formats_at(
    parts: &BTreeMap<String, Vec<u8>>,
    places: &[(&str, (u32, u32))],
) -> Result<Vec<Option<String>>> {
    let mut formats = ShownFormats::new(std::borrow::Cow::Borrowed(parts))?;
    places
        .iter()
        .map(|&(sheet, at)| Ok(formats.of(sheet, at)?.map(str::to_owned)))
        .collect()
}

/// The sides (left, right, top, bottom) the `borders` of a format operation
/// draw on the cell at (`column`, `row`) of its range `columns` × `rows`; a
/// cell of the format's reach past the range takes the lines of the cell
/// of the range it is formatted like, nearest to it.
fn sides_of(
    borders: &[BorderLine],
    (columns, rows): ((u32, u32), (u32, u32)),
    (column, row): (u32, u32),
) -> [Option<Option<Line>>; 4] {
    let (column, row) = (
        column.clamp(columns.0, columns.1),
        row.clamp(rows.0, rows.1),
    );
    let mut sides: [Option<Option<Line>>; 4] = Default::default();
    for border in borders {
        let edges = border.edges.as_str();
        let outer = |side: &str| matches!(edges, "all" | "outline") || edges == side;
        let inner = |across: &str| matches!(edges, "all" | "inside") || edges == across;
        let drawn = [
            if column == columns.0 {
                outer("left")
            } else {
                inner("vertical")
            },
            if column == columns.1 {
                outer("right")
            } else {
                inner("vertical")
            },
            if row == rows.0 {
                outer("top")
            } else {
                inner("horizontal")
            },
            if row == rows.1 {
                outer("bottom")
            } else {
                inner("horizontal")
            },
        ];
        let line = (border.style != "none").then(|| (border.style.clone(), border.color.clone()));
        for (side, drawn) in sides.iter_mut().zip(drawn) {
            if drawn {
                *side = Some(line.clone());
            }
        }
    }
    sides
}

/// The merges of a worksheet as (columns, rows) with their elements.
pub(super) fn merges<'a>(doc: &'a Document<'a>) -> Result<Vec<(Span, Node<'a, 'a>)>> {
    child(doc.root_element(), "mergeCells")
        .into_iter()
        .flat_map(|merges| {
            merges
                .children()
                .filter(|n| n.has_tag_name((NS, "mergeCell")))
        })
        .map(|merge| {
            let area = Area::parse(merge.attribute("ref").context("merge without ref")?)?;
            Ok((
                (
                    area.columns.context("merge without columns")?,
                    area.rows.context("merge without rows")?,
                ),
                merge,
            ))
        })
        .collect()
}

/// How heavy a border line draws, to tell a table's outline from its inner
/// lines.
fn line_weight(style: &str) -> u8 {
    match style {
        "hair" => 1,
        "dotted" => 2,
        "dashed" | "dashDot" | "dashDotDot" => 3,
        "thin" => 4,
        "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => 5,
        "medium" => 6,
        "double" => 7,
        "thick" => 8,
        _ => 0,
    }
}

fn heavier(one: SideLine, other: SideLine) -> SideLine {
    let weight = |line: &SideLine| line.as_ref().map_or(0, |(style, _)| line_weight(style));
    if weight(&other) > weight(&one) {
        other
    } else {
        one
    }
}

/// The side's line as a format operation draws it: none when its color is
/// one a format operation cannot give (a theme or palette color).
fn as_line(line: &SideLine) -> Option<Option<Line>> {
    let Some((style, color)) = line else {
        return Some(None);
    };
    let attribute = |name: &str| {
        color
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let color = match (attribute("rgb"), attribute("indexed"), attribute("theme")) {
        _ if color.is_empty() => None,
        (Some(rgb), None, None) if rgb.len() == 8 && attribute("tint").is_none() => {
            Some(rgb[2..].to_ascii_uppercase())
        }
        _ => return None,
    };
    Some(Some((style.clone(), color)))
}

/// How the cells of a worksheet look, by column and row.
struct Looks<'a> {
    doc: &'a Document<'a>,
    grid: Grid<'a>,
    styles: &'a StyleFormats<'a>,
    /// The formats of the cells of a row, by column, read once a row.
    read: RefCell<BTreeMap<u32, Rc<BTreeMap<u32, usize>>>>,
}

impl<'a> Looks<'a> {
    fn new(doc: &'a Document<'a>, text: &str, styles: &'a StyleFormats<'a>) -> Result<Self> {
        Ok(Self {
            doc,
            grid: Grid::read(doc, text)?,
            styles,
            read: RefCell::default(),
        })
    }

    fn cells(&self, row: u32) -> Result<Rc<BTreeMap<u32, usize>>> {
        if let Some(cells) = self.read.borrow().get(&row) {
            return Ok(cells.clone());
        }
        let held = self.grid.rows.get(&row).into_iter();
        let held = held.flat_map(|row| row.children().filter(|n| n.has_tag_name((NS, "c"))));
        let mut cells = BTreeMap::new();
        for cell in held {
            if let Some(Ok((column, _))) = cell.attribute("r").map(coordinate) {
                cells.insert(column, cell.attribute("s").unwrap_or("0").parse()?);
            }
        }
        let cells = Rc::new(cells);
        self.read.borrow_mut().insert(row, cells.clone());
        Ok(cells)
    }

    /// The last column a cell of `row` is written in; 0 without any.
    fn widest(&self, row: u32) -> Result<u32> {
        let cells = self.cells(row)?;
        Ok(cells.keys().next_back().copied().unwrap_or(0))
    }

    fn format(&self, column: u32, row: u32) -> Result<usize> {
        Ok(match self.cells(row)?.get(&column) {
            Some(format) => *format,
            None => shown_format(self.doc, self.grid.rows.get(&row).copied(), column),
        })
    }

    /// The line drawn between `column` and the one after it in `row`.
    fn beside(&self, column: u32, row: u32) -> Result<SideLine> {
        let left = match column {
            0 => None,
            _ => (self.styles).line_on(self.format(column, row)?, "right")?,
        };
        let right = self.format(column + 1, row)?;
        Ok(heavier(left, self.styles.line_on(right, "left")?))
    }
}

/// What an operation recorded after a row was inserted laid over cells of it.
#[derive(Clone, Copy)]
enum Laid<'a> {
    /// A format, which may draw lines as well.
    Format(&'a FormatOperation),
    /// A merge made, or merges taken apart.
    Merge,
    /// The look of the cells copied, the first of them at this column and
    /// row now, pasted as the piece tells.
    Copy(Piece, (u32, u32)),
}

/// [`Laid`] over the columns of a row, by an operation recorded after so
/// many row and column operations.
#[derive(Clone, Copy)]
struct LaidOver<'a> {
    columns: (u32, u32),
    preceding: usize,
    laid: Laid<'a>,
}

/// How a cell of an inserted row is to look, and what of that is told: what
/// the formats laid over it since give.
#[derive(Clone, Copy)]
struct Model<'a> {
    /// The column and row of the cell it is to look like.
    cell: (u32, u32),
    /// Whether that is one copied over it.
    copied: bool,
    /// The places among those laid over the row of the first and the last
    /// format laid over the cell.
    formats: Option<(usize, usize)>,
    lines: bool,
    merge: bool,
    laid: &'a [LaidOver<'a>],
}

impl Model<'_> {
    /// Whether a format laid over the cell gives `aspect`, as
    /// [`Shown`] names it.
    fn gives(&self, column: u32, aspect: &str) -> bool {
        let Some((first, last)) = self.formats else {
            return false;
        };
        self.laid[first..=last].iter().any(|over| {
            matches!(over.laid, Laid::Format(format) if gives(format, aspect))
                && (over.columns.0..=over.columns.1).contains(&column)
        })
    }
}

/// Whether the format operation `format` gives the cells `aspect`, as
/// [`Shown`] names it.
fn gives(format: &FormatOperation, aspect: &str) -> bool {
    let (look, alignment) = (&format.look, &format.alignment);
    format.from.is_some()
        || match aspect {
            "b" => look.bold.is_some(),
            "i" => look.italic.is_some(),
            "strike" => look.strike.is_some(),
            "u" => look.underline.is_some(),
            "numFmtId" => look.number_format.is_some(),
            "wrapText" => alignment.wrap.is_some(),
            "shrinkToFit" => alignment.shrink.is_some(),
            "horizontal" => alignment.horizontal.is_some(),
            "vertical" => alignment.vertical.is_some(),
            _ => false,
        }
}

/// What the `formats` recorded after the first `since` operations of
/// `structural` laid over the rows `rows` of the sheet `name`, by row and in
/// the order recorded.
fn laid_over<'a>(
    name: &str,
    structural: &[StructuralOperation],
    formats: &'a [FormatOperation],
    since: usize,
    rows: &BTreeSet<u32>,
) -> Result<BTreeMap<u32, Vec<LaidOver<'a>>>> {
    let mut found: BTreeMap<u32, Vec<LaidOver>> = BTreeMap::new();
    let mut lay = |area: Area, preceding: usize, laid: Laid<'a>| {
        let over = LaidOver {
            columns: area.columns.unwrap_or((1, MAX_COLUMN)),
            preceding,
            laid,
        };
        let (first, last) = area.rows.unwrap_or((1, MAX_ROW));
        for &row in rows.range(first..=last) {
            found.entry(row).or_default().push(over);
        }
    };
    for format in formats {
        if format.sheet != name || format.preceding <= since {
            continue;
        }
        let area = Area::parse(&format.range)?;
        let preceding = format.preceding;
        if let Some(to) = &format.copy_to {
            let later: Vec<&StructuralOperation> = structural
                .iter()
                .skip(preceding)
                .filter(|later| later.sheet == name)
                .collect();
            let source = copied_cells(&format.id, area, &later)?;
            let first = (source.first_column(), source.first_row());
            let (inserted, pieces) = pasted(area, Area::parse(to)?, structural, format)?;
            for piece in pieces.into_iter().chain(inserted) {
                lay(piece.area(), preceding, Laid::Copy(piece, first));
            }
            continue;
        }
        for area in reach(area, structural, preceding, name, None)?.cells {
            lay(area, preceding, Laid::Format(format));
        }
        if format.merge.is_some() {
            for area in reach(area, structural, preceding, name, format.merge)?.cells {
                lay(area, preceding, Laid::Merge);
            }
        }
    }
    Ok(found)
}

/// Where a format laid over the rows inserted into the workbook `book` since
/// they were, or a merge made or taken apart in them, leaves a record that
/// reads unlike the ones around it. `book` is written with every operation,
/// those of `structural` and the `formats` recorded among them. Each is the
/// sheet, the row and the row it is like as the workbook shows them, and the
/// columns that differ in format (font, number format, alignment), in the
/// lines at their sides, and in merges. Cells copied over an inserted row
/// are compared with those copied. Told is only what a format laid over the
/// row gives: the row it is like may be given another look, or a link, of
/// its own, and a format may give an inserted row what it had, from its
/// style row in the workbook `original`. Fills are left out, as are the
/// lines above and below: a table's stripes and its bottom edge differ from
/// record to record. A text written where the row it is like holds none, as
/// a mark beside a table, may look like the value of its column that
/// `column_models` gives instead.
pub(super) fn inserted_row_differences(
    book: &Workbook,
    original: &Workbook,
    structural: &[StructuralOperation],
    formats: &[FormatOperation],
    column_models: &ColumnModels<'_>,
) -> Result<Vec<Value>> {
    let mut differences = Vec::new();
    let styles_of = |book: &'_ Workbook| -> Result<Option<String>> {
        let part = book.parts.get("xl/styles.xml");
        let text = part.map(|bytes| std::str::from_utf8(bytes)).transpose()?;
        Ok(text.map(str::to_owned))
    };
    let Some(styles_text) = styles_of(book)? else {
        return Ok(differences);
    };
    // The insertions compared by sheet, each with its place in the
    // operations; rows inserted like none are like no other.
    let mut sheets: BTreeMap<&str, Vec<(usize, &StructuralOperation)>> = BTreeMap::new();
    for (index, operation) in structural.iter().enumerate() {
        if operation.kind == OperationKind::InsertRows
            && operation.whole()
            && operation.style_from.is_some()
        {
            let own = sheets.entry(operation.sheet.as_str()).or_default();
            own.push((index, operation));
        }
    }
    if sheets.is_empty() {
        return Ok(differences);
    }
    let styles = StyleFormats::new(&styles_text)?;
    let original_text = styles_of(original)?;
    let original_styles = original_text
        .as_deref()
        .map(StyleFormats::new)
        .transpose()?;
    for (name, insertions) in sheets {
        let text_of = |book: &'_ Workbook| -> Result<Option<String>> {
            let sheet = book.sheets.iter().find(|sheet| sheet["name"] == name);
            sheet
                .map(|sheet| {
                    let part = &book.parts[string(&sheet["part"])?];
                    Ok(std::str::from_utf8(part)?.to_owned())
                })
                .transpose()
        };
        let Some(text) = text_of(book)? else {
            continue;
        };
        let doc = xml(text.as_bytes())?;
        let looks = Looks::new(&doc, &text, &styles)?;
        let sheet_merges = merges(&doc)?;
        let own: Vec<StructuralOperation> = structural
            .iter()
            .filter(|operation| operation.sheet == name)
            .cloned()
            .collect();

        // The merge over a cell, where it lies within the rows `from..=to`:
        // its columns and rows counted from the cell. A merge reaching past
        // the style rows is not one the inserted rows are given.
        let areas = sheet_merges.iter();
        let merged = AreaIndex::new(areas.map(|((c, r), _)| (*r, *c, ())).collect());
        let merge_at = |(column, row): (u32, u32), (from, to): (u32, u32)| {
            let area = merged.containing(column, row).next()?;
            let from_cell = |(first, last): (u32, u32), at: u32| (at - first, last - at);
            (from <= area.rows.0 && area.rows.1 <= to)
                .then(|| (from_cell(area.columns, column), from_cell(area.rows, row)))
        };

        // Each inserted row, with the insertion, its place in it and the row
        // it is like: a row deleted since is no longer there to compare.
        let mut compared = vec![];
        for &(index, operation) in &insertions {
            let first = operation.style_from.context("style row")?;
            for offset in 0..operation.count {
                let row = inserted_line(name, &operation.id, offset, structural, true);
                let like =
                    transform_index(first + offset % operation.style_rows.max(1), &own, true);
                if let (Some(row), Some(like)) = (row, like) {
                    compared.push((index, operation, offset, row, like));
                }
            }
        }
        let linked = book.links_on(name);
        let beside = column_models.get(name);
        let rows = compared.iter().map(|&(_, _, _, row, _)| row).collect();
        let laid = laid_over(name, structural, formats, insertions[0].0, &rows)?;
        // The sheet as it was, which only rows a format was laid over ask for.
        let original_text = match laid.is_empty() {
            true => None,
            false => text_of(original)?,
        };
        let original_doc = original_text.as_ref();
        let original_doc = original_doc.map(|text| xml(text.as_bytes())).transpose()?;
        let original_looks = match (&original_doc, &original_text, &original_styles) {
            (Some(doc), Some(text), Some(styles)) => Some(Looks::new(doc, text, styles)?),
            _ => None,
        };
        // The copies and the formats before the last insertion, by the number
        // of the sheet's operations recorded before and the rows and columns
        // laid over. Those left out are none a cell came with.
        let mut recorded: BTreeMap<usize, Vec<_>> = BTreeMap::new();
        let (mut done, mut counted) = (0, 0);
        let last = compared.iter().map(|(index, ..)| *index).max().unwrap_or(0);
        for format in formats.iter().filter(|format| {
            format.sheet == name && (format.copy_to.is_some() || format.preceding <= last)
        }) {
            let since = &structural[counted..format.preceding];
            done += since.iter().filter(|o| o.sheet == name).count();
            counted = format.preceding;
            let area = Area::parse(&format.range)?;
            let (mut columns, mut rows) = (
                area.columns.unwrap_or((1, MAX_COLUMN)),
                area.rows.unwrap_or((1, MAX_ROW)),
            );
            if let Some(to) = &format.copy_to {
                let (column, row) = coordinate(to)?;
                columns = (column, column + columns.1 - columns.0);
                rows = (row, row + rows.1 - rows.0);
            }
            let areas = recorded.entry(done).or_default();
            areas.push((rows, columns, format));
        }
        let recorded: BTreeMap<usize, AreaIndex<&FormatOperation>> = recorded
            .into_iter()
            .map(|(done, areas)| (done, AreaIndex::new(areas)))
            .collect();
        for (index, operation, offset, row, like) in compared {
            let laid: Vec<LaidOver> = laid
                .get(&row)
                .into_iter()
                .flatten()
                .filter(|over| over.preceding > index)
                .copied()
                .collect();
            if laid.is_empty() {
                continue;
            }
            // A merge may lie over cells the sheet does not hold.
            let merges = (laid.iter())
                .filter(|over| matches!(over.laid, Laid::Merge) && over.columns.1 < MAX_COLUMN)
                .map(|over| over.columns.1);
            // The cell of the original whose look the inserted one at
            // `column` came with, unless a copy was laid over it, or before
            // the row was inserted, a format of the kind `gives` tells.
            let came_as = |column: u32, gives: &dyn Fn(&FormatOperation) -> bool| {
                let looks = original_looks.as_ref()?;
                let mut place = FormatPlace::new((column, row));
                for done in (0..=own.len()).rev() {
                    let laid = recorded.get(&done);
                    if laid.is_some_and(|laid| {
                        laid.containing(place.column, place.row).any(|area| {
                            let format = area.value;
                            format.copy_to.is_some() || format.preceding <= index && gives(format)
                        })
                    }) {
                        return None;
                    }
                    if let Some(last) = done.checked_sub(1) {
                        place.before(&own, last);
                    }
                }
                let at = place.original();
                (at.0 > 0 && at.1 > 0).then_some((looks, at))
            };
            let width = looks.widest(row)?.max(looks.widest(like)?);
            let width = merges.fold(width, u32::max);
            let like_cell = |cell: (u32, u32), copied: bool| Model {
                cell,
                copied,
                formats: None,
                lines: false,
                merge: false,
                laid: &laid,
            };
            let models: Vec<Model> = (1..=width)
                .map(|column| {
                    let mut model = like_cell((column, like), false);
                    for (place, over) in laid.iter().enumerate() {
                        if !(over.columns.0..=over.columns.1).contains(&column) {
                            continue;
                        }
                        match over.laid {
                            Laid::Format(format) => {
                                let first = model.formats.map_or(place, |(first, _)| first);
                                model.formats = Some((first, place));
                                model.lines |= format.from.is_some() || !format.borders.is_empty();
                            }
                            Laid::Merge => model.merge = true,
                            Laid::Copy(piece, first) => {
                                let (right, down) = piece.offsets(column, row);
                                model = like_cell((first.0 + right, first.1 + down), true);
                            }
                        }
                    }
                    model
                })
                .collect();
            // By the row the columns are to look like, those that do not in
            // format, those in lines, and whether merges do.
            let mut unlike: BTreeMap<u32, (Vec<u32>, Vec<u32>, bool)> = BTreeMap::new();
            // The group of style rows the row is one of, around it and
            // around the row it is like.
            let size = operation.style_rows.max(1);
            let within = offset % size;
            let group = |row: u32| (row.saturating_sub(within), row + (size - 1 - within));
            let beside = |column: u32| beside?.get(&(column, row)).copied();
            for column in 0..=width {
                let place = column as usize;
                // The line right of `column`, drawn by a format laid over the
                // cell on either side of it. It belongs to the column it
                // closes, or to the first one on its left side.
                let left = place.checked_sub(1).map(|place| models[place]);
                let model = match (left, models.get(place)) {
                    (Some(left), _) if left.lines => Some(left.cell),
                    (_, Some(right)) if right.lines => Some((right.cell.0 - 1, right.cell.1)),
                    _ => None,
                };
                // The cells beside the values of the column the texts on
                // either side of the line are to look like.
                let values = [beside(column), beside(column + 1).map(|(c, r)| (c - 1, r))];
                if let Some(model) = model {
                    let line = looks.beside(column, row)?;
                    let mut as_value = false;
                    for (column, row) in values.into_iter().flatten() {
                        as_value |= looks.beside(column, row)? == line;
                    }
                    let drawn = |format: &FormatOperation| {
                        format.from.is_some() || !format.borders.is_empty()
                    };
                    if !as_value
                        && line != looks.beside(model.0, model.1)?
                        && !match (came_as(column.max(1), &drawn), came_as(column + 1, &drawn)) {
                            (Some((looks, (at, row))), Some(_)) => {
                                looks.beside(at - u32::from(column == 0), row)? == line
                            }
                            _ => false,
                        }
                    {
                        unlike.entry(model.1).or_default().1.push(column.max(1));
                    }
                }
                let Some(model) = left else {
                    continue;
                };
                let one = looks.format(column, row)?;
                let other = looks.format(model.cell.0, model.cell.1)?;
                if model.formats.is_some() && one != other {
                    let (one, other) = (styles.fill_and_rest(one)?, styles.fill_and_rest(other)?);
                    let value = match beside(column) {
                        Some((column, row)) => {
                            Some(styles.fill_and_rest(looks.format(column, row)?)?)
                        }
                        None => None,
                    };
                    // A link has a color and an underline of its own.
                    let links = linked((column, row)) != linked(model.cell);
                    let mut differs = false;
                    for aspect in one.1.keys().chain(other.1.keys()) {
                        if one.1.get(aspect) == other.1.get(aspect)
                            || (value.as_ref())
                                .is_some_and(|value| value.1.get(aspect) == one.1.get(aspect))
                            || links && matches!(aspect.as_str(), "u" | "color")
                            || !model.gives(column, aspect)
                        {
                            continue;
                        }
                        let came = match came_as(column, &|format| gives(format, aspect)) {
                            Some((looks, (column, row))) => {
                                let format = looks.format(column, row)?;
                                Some(looks.styles.fill_and_rest(format)?)
                            }
                            None => None,
                        };
                        if came.is_none_or(|came| came.1.get(aspect) != one.1.get(aspect)) {
                            differs = true;
                            break;
                        }
                    }
                    if differs {
                        unlike.entry(model.cell.1).or_default().0.push(column);
                    }
                }
                // Cells are copied with their merges whole.
                let bounds = |row| {
                    if model.copied {
                        (1, MAX_ROW)
                    } else {
                        group(row)
                    }
                };
                if model.merge
                    && (model.copied || operation.merges)
                    && merge_at((column, row), bounds(row))
                        != merge_at(model.cell, bounds(model.cell.1))
                    && beside(column).is_none_or(|value| {
                        let whole = (1, MAX_ROW);
                        merge_at((column, row), whole) != merge_at(value, whole)
                    })
                {
                    unlike.entry(model.cell.1).or_default().2 = true;
                }
            }
            for (like_row, (formats, mut lines, merges)) in unlike {
                lines.dedup();
                let mut differs = serde_json::Map::new();
                if !formats.is_empty() {
                    differs.insert("format".into(), json!(column_runs(&formats)?));
                }
                if !lines.is_empty() {
                    differs.insert("lines".into(), json!(column_runs(&lines)?));
                }
                if merges {
                    differs.insert("merges".into(), json!(true));
                }
                differences.push(json!({
                    "kind": "inserted_row_unlike",
                    "sheet": name,
                    "row": row,
                    "like_row": like_row,
                    "differs": differs,
                }));
            }
        }
        for (_, operation) in insertions {
            if let Some(difference) =
                bottom_line_left_above(name, operation, structural, &own, &looks)?
            {
                differences.push(difference);
            }
        }
    }
    Ok(differences)
}

/// Rows inserted right under the last record of a table and formatted like
/// another of its records leave the heavier line under that record, the
/// table's bottom edge, above them, and close the table with the line drawn
/// between records. Taking the last record's format moves the edge under
/// the new rows ([`moved_edges`]). A column counts where the line above the
/// new rows is heavier than the one under them and the one over the record,
/// and the record is formatted like the row the last new row takes its
/// format from but for fills and lines: a heading row over a new first
/// record is not.
fn bottom_line_left_above(
    name: &str,
    operation: &StructuralOperation,
    structural: &[StructuralOperation],
    own: &[StructuralOperation],
    looks: &Looks<'_>,
) -> Result<Option<Value>> {
    let styles = looks.styles;
    let Some(first) = operation.style_from else {
        return Ok(None);
    };
    let rows: Vec<u32> = (0..operation.count)
        .filter_map(|offset| inserted_line(name, &operation.id, offset, structural, true))
        .collect();
    let (Some(&top), Some(&bottom)) = (rows.iter().min(), rows.iter().max()) else {
        return Ok(None);
    };
    let size = operation.style_rows.max(1);
    let template = first + (operation.count - 1) % size;
    let Some(like) = transform_index(template, own, true) else {
        return Ok(None);
    };
    let above = top - 1;
    if top < 3 || bottom - top + 1 != operation.count || like == above {
        return Ok(None);
    }
    let between = |column: u32, row: u32| -> Result<SideLine> {
        Ok(heavier(
            styles.line_on(looks.format(column, row)?, "bottom")?,
            styles.line_on(looks.format(column, row + 1)?, "top")?,
        ))
    };
    let weight = |line: &SideLine| line.as_ref().map_or(0, |(style, _)| line_weight(style));
    let mut columns = Vec::new();
    for column in 1..=looks.widest(above)?.max(looks.widest(bottom)?) {
        let edge = weight(&between(column, above)?);
        if edge > weight(&between(column, bottom)?)
            && edge > weight(&between(column, above - 1)?)
            && styles.fill_and_rest(looks.format(column, above)?)?.1
                == styles.fill_and_rest(looks.format(column, like)?)?.1
        {
            columns.push(column);
        }
    }
    if columns.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({
        "kind": "bottom_line_above_inserted_rows",
        "sheet": name,
        "rows": format!("{top}:{bottom}"),
        "line_under_row": above,
        "columns": column_runs(&columns)?,
    })))
}

/// Columns in order as runs of letters: `A:C, F`.
fn column_runs(columns: &[u32]) -> Result<String> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &column in columns {
        match runs.last_mut() {
            Some(run) if run.1 + 1 == column || run.1 == column => run.1 = column,
            _ => runs.push((column, column)),
        }
    }
    Ok(runs
        .into_iter()
        .map(|(first, last)| {
            Ok(if first == last {
                column_name(first)?
            } else {
                format!("{}:{}", column_name(first)?, column_name(last)?)
            })
        })
        .collect::<Result<Vec<_>>>()?
        .join(", "))
}

/// What rows inserted into a table or deleted from it call for in its
/// format, once the formats recorded before the last of them are painted.
enum Upkeep {
    Edge(EdgeRun),
    /// The table's stripes ([`restriped`]).
    Stripes,
}

/// Rows inserted right under the rows they take their format from, the last
/// of them like the last of those.
struct EdgeRun {
    /// The operation the first of them comes from.
    id: String,
    /// The first and last style rows, in the original.
    style: (u32, u32),
    /// How many operations come before the first that inserts any of them.
    before: usize,
    /// The rows inserted that draw the last style row's bottom line above
    /// the last of them, by their operations and their places in these.
    rows: Vec<(String, u32)>,
}

/// Whether `operation` inserts rows like others or deletes rows.
fn changes_tables(operation: &StructuralOperation) -> bool {
    operation.whole()
        && (operation.kind == OperationKind::DeleteRows
            || (operation.kind == OperationKind::InsertRows && operation.style_from.is_some()))
}

/// The upkeep of the tables of the sheet `name` after `structural`, in
/// order, each with the index of the last operation it follows.
fn upkeep(name: &str, structural: &[StructuralOperation]) -> Vec<(usize, Upkeep)> {
    let mut found: Vec<(usize, Upkeep)> = edge_runs(name, structural)
        .into_iter()
        .map(|(after, run)| (after, Upkeep::Edge(run)))
        .collect();
    let striping = structural
        .iter()
        .rposition(|operation| operation.sheet == name && changes_tables(operation));
    found.extend(striping.map(|after| (after, Upkeep::Stripes)));
    found.sort_by_key(|(after, _)| *after);
    found
}

/// Where a table's bottom edge may have to move ([`moved_edge`]), with the
/// index of the last of the operations inserting the rows.
fn edge_runs(name: &str, structural: &[StructuralOperation]) -> Vec<(usize, EdgeRun)> {
    let own: Vec<StructuralOperation> = structural
        .iter()
        .filter(|operation| operation.sheet == name)
        .cloned()
        .collect();
    // Every inserted row in the cells every operation leaves: the original
    // row it takes its format from, and the operation's index.
    let mut inserted: BTreeMap<u32, (Option<u32>, usize, u32)> = BTreeMap::new();
    for (index, operation) in structural.iter().enumerate() {
        if operation.sheet != name
            || operation.kind != OperationKind::InsertRows
            || !operation.whole()
        {
            continue;
        }
        for offset in 0..operation.count {
            let Some(row) = inserted_line(name, &operation.id, offset, structural, true) else {
                continue;
            };
            let template = operation
                .style_from
                .map(|first| first + offset % operation.style_rows.max(1));
            inserted.insert(row, (template, index, offset));
        }
    }
    let mut runs = vec![];
    let mut done = BTreeSet::new();
    for operation in &own {
        let (Some(first), true) = (
            operation.style_from,
            operation.kind == OperationKind::InsertRows && operation.whole(),
        ) else {
            continue;
        };
        let size = operation.style_rows.max(1);
        let last = first + size - 1;
        // The record before the style rows, and the one before that, show
        // the line between records.
        if first < size + 2 || !done.insert(last) {
            continue;
        }
        let Some(placed) = transform_index(last, &own, true) else {
            continue;
        };
        let run: Vec<(Option<u32>, usize, u32)> = (placed + 1..)
            .map_while(|row| inserted.get(&row).copied())
            .collect();
        if !matches!(run.last(), Some(&(Some(template), ..)) if template == last) {
            continue;
        }
        let after = run.iter().map(|&(_, index, _)| index).max().unwrap_or(0);
        let before = run.iter().map(|&(_, index, _)| index).min().unwrap_or(0);
        let rows = run[..run.len() - 1]
            .iter()
            .filter(|(template, ..)| *template == Some(last))
            .map(|&(_, index, offset)| (structural[index].id.clone(), offset))
            .collect();
        runs.push((
            after,
            EdgeRun {
                id: operation.id.clone(),
                style: (first, last),
                before,
                rows,
            },
        ));
    }
    runs
}

/// A sheet of the original whose tables need upkeep.
struct Before<'o> {
    name: &'o str,
    doc: &'o Document<'o>,
    /// Tells the formats of the cells deleted since, as the operations
    /// before left them ([`Before::paint_deleted`]), and of all where nothing
    /// is painted.
    painting: RefCell<Painting<'o>>,
}

impl Before<'_> {
    /// Paints `operation` on the cells of the original too where one of
    /// `structural` recorded after it deletes rows or columns: those deleted
    /// had its format, and the upkeep reads the table with them. Sizes and
    /// merges are none of what it reads. A copy from or to cells that do not
    /// stand together in the original is left out.
    fn paint_deleted<'a>(
        &self,
        operation: &FormatOperation,
        structural: &[StructuralOperation],
        (styles, styles_text): (&mut Option<StyleFormats<'a>>, Option<&'a str>),
        shared: &SharedStrings<'_>,
    ) -> Result<()> {
        let (earlier, later) = structural.split_at(operation.preceding);
        if !later.iter().any(|later| {
            later.sheet == self.name
                && later.whole()
                && !later.insertion()
                && !matches!(later.kind, OperationKind::MoveColumns { .. })
        }) {
            return Ok(());
        }
        // The lines of the original among those from `first` to `last`, the
        // first and the last.
        let lines = |span: Option<(u32, u32)>, rows: bool| -> Result<Option<Option<(u32, u32)>>> {
            let Some((first, last)) = span else {
                return Ok(Some(None));
            };
            let origin = |position: u32| -> Result<Option<u32>> {
                let key = line_key(self.name, position, earlier, rows)?;
                Ok(original_line(&key, rows))
            };
            let find = |mut positions: Box<dyn Iterator<Item = u32>>| -> Result<Option<u32>> {
                positions
                    .find_map(|position| origin(position).transpose())
                    .transpose()
            };
            let ends = (
                find(Box::new(first..=last))?,
                find(Box::new((first..=last).rev()))?,
            );
            Ok(match ends {
                (Some(one), Some(other)) => Some(Some((one.min(other), one.max(other)))),
                _ => None,
            })
        };
        let area = |area: Area| -> Result<Option<Area>> {
            Ok(
                match (lines(area.columns, false)?, lines(area.rows, true)?) {
                    (Some(columns), Some(rows)) => Some(Area { columns, rows }),
                    _ => None,
                },
            )
        };
        let recorded = Area::parse(&operation.range)?;
        let Some(range) = area(recorded)? else {
            return Ok(());
        };
        let from = match &operation.from {
            Some(from) => match area(Area::parse(from)?)? {
                Some(from) => Some(from.render()?),
                None => return Ok(()),
            },
            None => None,
        };
        let mut painting = self.painting.borrow_mut();
        if let Some(to) = &operation.copy_to {
            let ((left, right), (top, bottom)) = span_of(range)?;
            let size = |((left, right), (top, bottom)): Span| (right - left, bottom - top);
            let to = Area::parse(to)?;
            let (width, height) = size(span_of(recorded)?);
            let to = Area {
                columns: Some((to.first_column(), to.first_column() + width)),
                rows: Some((to.first_row(), to.first_row() + height)),
            };
            let Some(to) = area(to)?.map(span_of).transpose()? else {
                return Ok(());
            };
            if [size(((left, right), (top, bottom))), size(to)] != [(width, height); 2] {
                return Ok(());
            }
            let mut copied = Vec::new();
            for row in top..=bottom {
                for column in left..=right {
                    copied.push(painting.format_at(column, row)?);
                }
            }
            let ((first, _), (start, _)) = to;
            return painting.restyle(to, |column, row, _| {
                let index =
                    (row - start) as usize * (width as usize + 1) + (column - first) as usize;
                Ok(Some(copied[index]))
            });
        }
        let painted = FormatOperation {
            range: range.render()?,
            from,
            row_height: None,
            column_width: None,
            merge: None,
            preceding: 0,
            ..operation.clone()
        };
        paint(&mut painting, &painted, &[], (styles, styles_text), shared)
    }
}

/// The formats of the cells of the original sheet as the operations painted
/// so far leave them, or as they were where nothing is painted.
struct Seen<'s, 'o, 'p> {
    before: &'s Before<'o>,
    painted: Option<RefCell<&'s mut Painting<'p>>>,
    /// The operations up to the last one the upkeep follows, those of the
    /// sheet among them, where they move rows and columns, and where the
    /// later ones move cells.
    until: &'s [StructuralOperation],
    own: Vec<StructuralOperation>,
    lines: CoordinateMap<'s>,
    later: CoordinateMap<'s>,
    /// Every operation, those of other sheets among them.
    all: &'s [StructuralOperation],
}

impl<'s, 'o, 'p> Seen<'s, 'o, 'p> {
    /// Those `painted` where upkeep is due after `structural[after]`.
    fn new(
        before: &'s Before<'o>,
        structural: &'s [StructuralOperation],
        after: usize,
        painted: Option<&'s mut Painting<'p>>,
    ) -> Self {
        let (until, later) = structural.split_at(after + 1);
        Self {
            before,
            painted: painted.map(RefCell::new),
            until,
            own: until
                .iter()
                .filter(|operation| operation.sheet == before.name)
                .cloned()
                .collect(),
            lines: CoordinateMap::new(until),
            later: CoordinateMap::new(later),
            all: structural,
        }
    }

    /// The format of the cell at the original `column` and `row` where the
    /// upkeep is due: another than the original has there where cells were
    /// shifted alone.
    fn format(&self, column: u32, row: u32) -> Result<usize> {
        if self.painted.is_some()
            && let Some((column, row)) = self.lines.lines_at(self.before.name, (column, row))?
            && let Some(format) = self.painted(column, row)?
        {
            return Ok(format);
        }
        self.before.painting.borrow_mut().format_at(column, row)
    }

    /// The format of the cell at `column` and `row` where the upkeep is due;
    /// none where nothing is painted, or for a cell deleted since.
    fn painted(&self, column: u32, row: u32) -> Result<Option<usize>> {
        let Some(painted) = &self.painted else {
            return Ok(None);
        };
        let address = format!("{}{row}", column_name(column)?);
        self.later
            .map_point(self.before.name, &address)?
            .map(|(column, row)| painted.borrow_mut().format_at(column, row))
            .transpose()
    }

    /// The fills of the cells of the original `row` in `columns`, and the
    /// rest of their formats.
    fn look(&self, row: u32, columns: &[u32], styles: &StyleFormats<'_>) -> Result<Look> {
        let (mut fills, mut rests) = (vec![], vec![]);
        for &column in columns {
            let (fill, rest) = styles.fill_and_rest(self.format(column, row)?)?;
            fills.push(fill);
            rests.push(rest);
        }
        Ok((fills, rests))
    }

    /// The look of the inserted `row` where the upkeep is due, `like` that of
    /// its style row but for what was painted on it since; `places` tells
    /// where the columns of `like` are.
    fn inserted_look(
        &self,
        row: u32,
        mut like: Look,
        places: &[(Option<u32>, Vec<u32>)],
        styles: &StyleFormats<'_>,
    ) -> Result<Look> {
        for (index, (column, _)) in places.iter().enumerate() {
            let painted = column.map(|column| self.painted(column, row)).transpose()?;
            if let Some(format) = painted.flatten() {
                (like.0[index], like.1[index]) = styles.fill_and_rest(format)?;
            }
        }
        Ok(like)
    }

    /// Where the original `column` is when the upkeep is due, if it is, and
    /// the columns inserted that take their format from it.
    fn placed(&self, column: u32) -> (Option<u32>, Vec<u32>) {
        let mut place = Some(column);
        let mut like: Vec<u32> = vec![];
        for operation in &self.own {
            if operation.row_operation() || !operation.whole() {
                continue;
            }
            let copied = operation.insertion()
                && place
                    .iter()
                    .chain(&like)
                    .any(|column| column + 1 == operation.at);
            place = place.and_then(|column| shift_index(column, operation));
            like.retain_mut(|column| match shift_index(*column, operation) {
                Some(moved) => {
                    *column = moved;
                    true
                }
                None => false,
            });
            if copied {
                like.extend(operation.at..operation.at + operation.count);
            }
        }
        like.sort_unstable();
        (place, like)
    }

    /// The format operation of the upkeep `id` for the cells of `row` from
    /// the column `start` to `end`.
    fn operation(&self, id: String, row: u32, (start, end): (u32, u32)) -> Result<FormatOperation> {
        Ok(FormatOperation {
            id,
            sheet: self.before.name.to_owned(),
            range: format!("{}{row}:{}{row}", column_name(start)?, column_name(end)?),
            from: None,
            alignment: Alignment::default(),
            look: CellLook::default(),
            borders: vec![],
            row_height: None,
            column_width: None,
            merge: None,
            copy_to: None,
            preceding: self.until.len(),
        })
    }

    /// The last original column the original `rows` hold a cell in or, where
    /// something is painted, have a format in; at least that one.
    fn widest(&self, rows: &[u32]) -> u32 {
        let last = |row: &u32| self.columns(*row).last().copied().unwrap_or(0);
        let held = rows.iter().map(last).max().unwrap_or(0);
        let Some(painted) = &self.painted else {
            return held;
        };
        let own = || (self.all.iter()).filter(|operation| operation.sheet == self.before.name);
        let formatted = rows.iter().filter_map(|&row| {
            let row = own().try_fold(row, |row, operation| {
                transform_index(row, std::slice::from_ref(operation), true)
            })?;
            Some(painted.borrow_mut().last_column(row))
        });
        let deleted: u32 = own()
            .filter(|operation| operation.whole() && operation.kind == OperationKind::DeleteColumns)
            .map(|operation| operation.count)
            .sum();
        held.max((formatted.max().unwrap_or(0) + deleted).min(MAX_COLUMN))
    }

    /// Whether the cell of the original `row` at `column` was still on that
    /// row after the first `count` operations: none of them shifted it alone.
    fn on_its_row(&self, column: u32, row: u32, count: usize) -> Result<bool> {
        let own = (self.all[..count].iter())
            .filter(|operation| operation.sheet == self.before.name)
            .count();
        let own = &self.own[..own];
        if own.iter().all(StructuralOperation::whole) {
            return Ok(true);
        }
        let address = format!("{}{row}", column_name(column)?);
        let place = map_coordinate(self.before.name, &address, own)?;
        let place = place.map(|place| coordinate(&place)).transpose()?;
        Ok(place.map(|(_, row)| row) == transform_index(row, own, true))
    }

    /// The columns of the cells the original `row` holds, in order.
    fn columns(&self, row: u32) -> Vec<u32> {
        self.before.painting.borrow_mut().columns_of(row)
    }
}

/// The format operations `upkeep` calls for, recorded right after the last
/// operation it follows.
fn kept_up(
    upkeep: &Upkeep,
    seen: &Seen<'_, '_, '_>,
    styles: &StyleFormats<'_>,
) -> Result<Vec<FormatOperation>> {
    match upkeep {
        Upkeep::Edge(run) => moved_edge(run, seen, styles),
        Upkeep::Stripes => restriped(seen, styles),
    }
}

/// Format operations that keep a table's bottom edge at its bottom when rows
/// are inserted right below its last record and take that record's format.
/// Excel's Insert copies the record whole, so the heavier line under it ends
/// up both inside the table and under the new rows; the record's inner line
/// goes in its place. A column is left as Excel leaves it unless the lines
/// between the records above agree, so that the line under the last record
/// is one the table draws only there, and where the rows above may be
/// headings, drawing none, unless the rows below draw it too.
fn moved_edge(
    run: &EdgeRun,
    seen: &Seen<'_, '_, '_>,
    styles: &StyleFormats<'_>,
) -> Result<Vec<FormatOperation>> {
    let (first, last) = run.style;
    let size = last + 1 - first;
    let sheet_merges = merges(seen.before.doc)?;
    // The line drawn between rows `above` and `above + 1` in `column`.
    let between = |column: u32, above: u32| -> Result<SideLine> {
        Ok(heavier(
            styles.line_on(seen.format(column, above)?, "bottom")?,
            styles.line_on(seen.format(column, above + 1)?, "top")?,
        ))
    };
    let widest = seen.widest(&[first - size - 1, first - size, first - 1, first, last]);
    // Whether the record below draws the line `edge` as the style rows do,
    // which are then the first of their table and not the last: the rows
    // above it are headings.
    let continued = |column: u32, edge: &SideLine| -> Result<bool> {
        let below = last + size;
        let (record, next) = (seen.format(column, last)?, seen.format(column, below)?);
        Ok(record == next
            || styles.fill_and_rest(record)?.1 == styles.fill_and_rest(next)?.1
                && between(column, below)? == *edge
                && between(column, below + size)? == *edge)
    };
    // The inner line each column takes in place of its edge, and columns
    // inserted between two that take the same.
    let mut lines: BTreeMap<u32, (SideLine, Option<Line>)> = BTreeMap::new();
    let mut like: Vec<(u32, Vec<u32>)> = vec![];
    for column in 1..=widest {
        let edge = styles.line_on(seen.format(column, last)?, "bottom")?;
        let inner = between(column, first - 1)?;
        let weight = |line: &SideLine| line.as_ref().map_or(0, |(s, _)| line_weight(s));
        // A merge down the rows read draws no line between them.
        if weight(&edge) <= weight(&inner)
            || !seen.on_its_row(column, last, run.before)?
            || inner.is_none() && continued(column, &edge)?
            || between(column, first - size - 1)? != inner
            || sheet_merges.iter().any(|((columns, rows), _)| {
                (columns.0..=columns.1).contains(&column)
                    && rows.0 < rows.1
                    && rows.0 <= last + 1
                    && first - size - 1 <= rows.1
            })
        {
            continue;
        }
        let (Some(line), (Some(placed), inserted)) = (as_line(&inner), seen.placed(column)) else {
            continue;
        };
        lines.insert(placed, (edge, line));
        if !inserted.is_empty() {
            like.push((placed, inserted));
        }
    }
    for (column, inserted) in like {
        let line = lines[&column].clone();
        let next = inserted.last().and_then(|last| lines.get(&(last + 1)));
        if next == Some(&line) {
            lines.extend(inserted.into_iter().map(|column| (column, line.clone())));
        }
    }
    let mut moved = vec![];
    let rows =
        transform_index(last, &seen.own, true)
            .into_iter()
            .chain(run.rows.iter().filter_map(|(id, offset)| {
                inserted_line(seen.before.name, id, *offset, seen.until, true)
            }));
    for row in rows {
        let mut spans: Vec<((u32, u32), Option<Line>)> = Vec::new();
        for (column, (edge, line)) in &lines {
            // A line given to a row inserted earlier stays.
            if let Some(format) = seen.painted(*column, row)?
                && styles.line_on(format, "bottom")? != *edge
            {
                continue;
            }
            match spans.last_mut() {
                Some((columns, drawn)) if columns.1 + 1 == *column && *drawn == *line => {
                    columns.1 = *column;
                }
                _ => spans.push(((*column, *column), line.clone())),
            }
        }
        for ((start, end), line) in spans {
            let (style, color) = line.unwrap_or_else(|| ("none".to_owned(), None));
            moved.push(FormatOperation {
                borders: vec![BorderLine {
                    edges: "bottom".into(),
                    style,
                    color,
                }],
                ..seen.operation(format!("{}-edge", run.id), row, (start, end))?
            });
        }
    }
    Ok(moved)
}

/// The fewest rows of a table whose fills alternate for it to be striped.
const STRIPED_ROWS: u32 = 4;

/// The fill of each cell of a row, and what else its format shows.
type Look = (Vec<String>, Vec<Rc<Shown>>);

/// Whether two rows next to each other alternate, given each row's fills and
/// the rest of its formats by column: their fills differ, and most of the
/// cells whose fills differ are alike but for them. A heading row differs
/// from a record in its font and alignment as well; a record may hold a
/// cell of a font of its own, as a remark in red.
fn alternate<T: PartialEq>(one: &(Vec<String>, Vec<T>), other: &(Vec<String>, Vec<T>)) -> bool {
    let (mut differ, mut alike) = (0, 0);
    for index in 0..one.0.len() {
        if one.0[index] != other.0[index] {
            differ += 1;
            if one.1[index] == other.1[index] {
                alike += 1;
            }
        }
    }
    differ > 0 && alike * 2 > differ
}

/// The most rows of `rows`, each with its number, that alternate one under
/// another.
fn alternating(rows: &[(u32, Look)]) -> u32 {
    let (mut run, mut most) = (0, 0);
    for (index, (row, look)) in rows.iter().enumerate() {
        let next = |back: usize| Some(&rows[index.checked_sub(back)?]);
        let turns = next(1).is_some_and(|(above, over)| above + 1 == *row && alternate(over, look));
        run = match turns {
            true if run < 2 || next(2).is_some_and(|(_, over)| over.0 == look.0) => run + 1,
            true => 2,
            false => 1,
        };
        most = most.max(run);
    }
    most
}

/// Whether the rows `table` of the original, too few to be striped, were
/// striped before the last of the operations with those inserted like them:
/// records of two rows, one filled, are. Rows inserted like a single one that
/// is filled share its fill and alternate with nothing.
fn grown_striped(
    seen: &Seen<'_, '_, '_>,
    table: &BTreeMap<u32, Look>,
    places: &[(Option<u32>, Vec<u32>)],
    styles: &StyleFormats<'_>,
) -> Result<bool> {
    let near = STRIPED_ROWS as usize - 1;
    let mut held: Vec<(u32, Look)> = (table.iter())
        .map(|(row, look)| (*row, look.clone()))
        .collect();
    let earlier = seen
        .own
        .split_last()
        .map_or(&[][..], |(_, earlier)| earlier);
    for operation in earlier {
        if !operation.row_operation() || !operation.whole() {
            continue;
        }
        held.retain_mut(|(row, _)| match shift_index(*row, operation) {
            Some(moved) => {
                *row = moved;
                true
            }
            None => false,
        });
        let start = held.partition_point(|(row, _)| *row < operation.at);
        let mut added = vec![];
        if let (OperationKind::InsertRows, Some(from)) = (&operation.kind, operation.style_from) {
            for offset in 0..operation.count {
                let Some(like) = table.get(&(from + offset % operation.style_rows.max(1))) else {
                    continue;
                };
                let name = seen.before.name;
                let look = match inserted_line(name, &operation.id, offset, seen.until, true) {
                    Some(row) => seen.inserted_look(row, like.clone(), places, styles)?,
                    None => like.clone(),
                };
                added.push((operation.at + offset, look));
            }
        }
        let end = start + added.len();
        held.splice(start..start, added);
        // The rows elsewhere stand as they did.
        let changed = start.saturating_sub(near)..(end + near).min(held.len());
        if alternating(&held[changed]) >= STRIPED_ROWS {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Format operations that keep a table's stripes alternating when rows are
/// inserted into it or deleted from it. A table striped by fills has rows
/// alike but for their fills (and lines), which alternate between two;
/// Excel's Insert gives a new row the fill of its style row and a Delete
/// takes a row's fill away with it, so two rows of one fill meet. Each row
/// of the table as the operations leave it takes the fill its place in the
/// alternation calls for, in the columns of its cells; a row given another
/// fill since keeps it.
fn restriped(seen: &Seen<'_, '_, '_>, styles: &StyleFormats<'_>) -> Result<Vec<FormatOperation>> {
    let mut restriped = Vec::new();
    let (name, own) = (seen.before.name, &seen.own);
    // Every inserted row in the cells every operation leaves, with the
    // original row it takes its format from.
    let mut inserted: BTreeMap<u32, Option<u32>> = BTreeMap::new();
    for operation in own {
        if operation.kind != OperationKind::InsertRows || !operation.whole() {
            continue;
        }
        for offset in 0..operation.count {
            let Some(row) = inserted_line(name, &operation.id, offset, seen.until, true) else {
                continue;
            };
            let template = operation
                .style_from
                .map(|first| first + offset % operation.style_rows.max(1));
            inserted.insert(row, template);
        }
    }
    // The original rows a change reaches: the style rows of insertions,
    // and the rows above and below each deleted row.
    let mut seeds: BTreeSet<u32> = inserted.values().flatten().copied().collect();
    for row in seen.before.painting.borrow().row_numbers() {
        if transform_index(row, own, true).is_none() {
            seeds.extend([row.saturating_sub(1), row + 1]);
        }
    }
    seeds.remove(&0);
    let mut done: BTreeSet<u32> = BTreeSet::new();
    for seed in seeds {
        if done.contains(&seed) || transform_index(seed, own, true).is_none() {
            continue;
        }
        let mut columns = seen.columns(seed);
        if columns.is_empty() {
            continue;
        }
        // Each row's fills across the columns, and the rest of its formats.
        let mut looks: BTreeMap<u32, Look> = BTreeMap::new();
        let mut look = |row: u32| -> Result<Look> {
            if let Some(found) = looks.get(&row) {
                return Ok(found.clone());
            }
            let look = seen.look(row, &columns, styles)?;
            looks.insert(row, look.clone());
            Ok(look)
        };
        let (mut first, mut last) = (seed, seed);
        while first > 1
            && alternate(&look(first - 1)?, &look(first)?)
            && (first + 1 > last || look(first + 1)?.0 == look(first - 1)?.0)
        {
            first -= 1;
        }
        while alternate(&look(last)?, &look(last + 1)?)
            && (last == first || look(last - 1)?.0 == look(last + 1)?.0)
        {
            last += 1;
        }
        done.extend(first..=last);
        // A plain row past the table looks like one of its unfilled rows: the
        // empty one below it, or one holding a note.
        let held = |row: u32| seen.columns(row).len();
        let width = (first..=last).map(held).max().unwrap_or(0);
        while first < last && held(first) * 2 < width {
            first += 1;
        }
        while first < last && held(last) * 2 < width {
            last -= 1;
        }
        if first == last {
            continue;
        }
        if last + 1 - first < STRIPED_ROWS {
            let places: Vec<_> = columns.iter().map(|&column| seen.placed(column)).collect();
            looks.retain(|row, _| (first..=last).contains(row));
            if !grown_striped(seen, &looks, &places, styles)? {
                continue;
            }
        }
        // A blank of an unfilled row has no cell: the columns the rows have
        // theirs in are striped as well where they alternate with the rest.
        let others: BTreeSet<u32> = (first..=last)
            .flat_map(|row| seen.columns(row))
            .filter(|column| columns.binary_search(column).is_err())
            .collect();
        for column in others {
            let fill = |row: u32| -> Result<String> {
                Ok(styles.fill_and_rest(seen.format(column, row)?)?.0)
            };
            let turns = [fill(first)?, fill(first + 1)?];
            let mut alternates = turns[0] != turns[1];
            for (row, wanted) in (first..=last).zip(turns.iter().cycle()) {
                alternates = alternates && fill(row)? == *wanted;
            }
            if alternates {
                columns.push(column);
            }
        }
        let places: Vec<(Option<u32>, Vec<u32>)> =
            columns.iter().map(|&column| seen.placed(column)).collect();
        let look = |row: u32| seen.look(row, &columns, styles);
        let pattern = [look(first)?.0, look(first + 1)?.0];
        // The original rows of the table where the operations leave them.
        let mut placed: BTreeMap<u32, u32> = BTreeMap::new();
        for row in first..=last {
            if let Some(at) = transform_index(row, own, true) {
                placed.insert(at, row);
            }
        }
        let Some(&top) = placed.keys().next() else {
            continue;
        };
        let in_table =
            |row: u32| matches!(inserted.get(&row), Some(Some(t)) if (first..=last).contains(t));
        let mut row = top;
        while row > 1 && in_table(row - 1) {
            row -= 1;
        }
        let mut changed: Vec<(u32, &Vec<String>)> = vec![];
        for turn in 0.. {
            let held = match (inserted.get(&row), placed.get(&row)) {
                (Some(Some(template)), _) if (first..=last).contains(template) => *template,
                (None, Some(original)) => *original,
                _ => break,
            };
            let wanted = &pattern[turn % 2];
            let mut held = look(held)?;
            if inserted.contains_key(&row) {
                held = seen.inserted_look(row, held, &places, styles)?;
            }
            let fills = held.0;
            if fills != *wanted && pattern.contains(&fills) {
                changed.push((row, wanted));
            }
            row += 1;
        }
        for (row, fills) in changed {
            // The columns striped, with those inserted like them: the others
            // keep their fills.
            let striped: BTreeMap<u32, &String> = places
                .iter()
                .zip(fills)
                .enumerate()
                .filter(|(index, _)| pattern[0][*index] != pattern[1][*index])
                .flat_map(|(_, ((column, like), fill))| {
                    column.iter().chain(like).map(move |column| (*column, fill))
                })
                .collect();
            let mut spans: Vec<((u32, u32), &String)> = vec![];
            for (column, fill) in striped {
                match spans.last_mut() {
                    Some((range, held)) if range.1 + 1 == column && *held == fill => {
                        range.1 = column;
                    }
                    _ => spans.push(((column, column), fill)),
                }
            }
            for ((start, end), fill) in spans {
                restriped.push(FormatOperation {
                    look: CellLook {
                        fill_of: Some(fill.clone()),
                        ..CellLook::default()
                    },
                    ..seen.operation(format!("stripes-{name}-{row}"), row, (start, end))?
                });
            }
        }
    }
    Ok(restriped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_workbook::Package;

    /// Cell formats by index: 0 plain, 1 bold, 2 red fill, 3 blue fill,
    /// 4 thin bottom line, 5 medium bottom line, 6 thin right line, 7 thin
    /// top line.
    fn styles() -> String {
        let side = |name: &str, style: &str| {
            format!(r#"<{name} style="{style}"><color indexed="64"/></{name}>"#)
        };
        let border = |left: &str, right: &str, top: &str, bottom: &str| {
            format!(
                "<border>{}{}{}{}<diagonal/></border>",
                if left.is_empty() {
                    "<left/>".into()
                } else {
                    side("left", left)
                },
                if right.is_empty() {
                    "<right/>".into()
                } else {
                    side("right", right)
                },
                if top.is_empty() {
                    "<top/>".into()
                } else {
                    side("top", top)
                },
                if bottom.is_empty() {
                    "<bottom/>".into()
                } else {
                    side("bottom", bottom)
                },
            )
        };
        let borders = [
            border("", "", "", ""),
            border("", "", "", "thin"),
            border("", "", "", "medium"),
            border("", "thin", "", ""),
            border("", "", "thin", ""),
        ]
        .concat();
        format!(
            concat!(
                r#"<styleSheet xmlns="{NS}">"#,
                r#"<fonts count="2"><font><sz val="11"/></font><font><b/><sz val="11"/></font></fonts>"#,
                r#"<fills count="4"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>"#,
                r#"<fill><patternFill patternType="solid"><fgColor rgb="FFFF0000"/></patternFill></fill>"#,
                r#"<fill><patternFill patternType="solid"><fgColor rgb="FF0000FF"/></patternFill></fill></fills>"#,
                r#"<borders count="5">{borders}</borders>"#,
                r#"<cellXfs count="8">"#,
                r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>"#,
                r#"<xf numFmtId="0" fontId="1" fillId="0" borderId="0" applyFont="1"/>"#,
                r#"<xf numFmtId="0" fontId="0" fillId="2" borderId="0" applyFill="1"/>"#,
                r#"<xf numFmtId="0" fontId="0" fillId="3" borderId="0" applyFill="1"/>"#,
                r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="1" applyBorder="1"/>"#,
                r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="2" applyBorder="1"/>"#,
                r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="3" applyBorder="1"/>"#,
                r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="4" applyBorder="1"/>"#,
                r#"</cellXfs></styleSheet>"#
            ),
            NS = NS,
            borders = borders
        )
    }

    fn worksheet(content: &str) -> String {
        format!(r#"<worksheet xmlns="{NS}">{content}</worksheet>"#)
    }

    /// The format index (`s`) of each cell of a worksheet, by address.
    fn cell_styles(text: &str) -> BTreeMap<String, String> {
        let doc = Document::parse(text).unwrap();
        doc.descendants()
            .filter(|n| n.has_tag_name((NS, "c")))
            .map(|c| {
                (
                    c.attribute("r").unwrap().to_owned(),
                    c.attribute("s").unwrap_or("0").to_owned(),
                )
            })
            .collect()
    }

    /// The `ref` of each merge of a worksheet, in order.
    fn merge_refs(text: &str) -> Vec<String> {
        let doc = Document::parse(text).unwrap();
        doc.descendants()
            .filter(|n| n.has_tag_name((NS, "mergeCell")))
            .map(|n| n.attribute("ref").unwrap().to_owned())
            .collect()
    }

    fn structural(kind: OperationKind, at: u32, count: u32) -> StructuralOperation {
        StructuralOperation {
            id: "ins".into(),
            sheet: "S".into(),
            kind,
            at,
            count,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        }
    }

    /// A number format is traced back over the operations as writing them
    /// gives it.
    #[test]
    fn a_number_format_is_traced_to_what_gives_it() {
        use FormatSource::{Cell, Given};
        let values = [
            json!({"id":"f1","kind":"format_cells","sheet":"S","range":"B2:B3","number_format":"0.0","reason":"r"}),
            // Rows 4 and 5 like rows 2 and 3.
            json!({"id":"r1","kind":"insert_rows","sheet":"S","at":4,"count":2,"style_from":2,"style_rows":2,"reason":"r"}),
            json!({"id":"f2","kind":"format_cells","sheet":"S","range":"B2","number_format":"0%","reason":"r"}),
            // Column C like column B.
            json!({"id":"c1","kind":"insert_columns","sheet":"S","at":3,"count":1,"reason":"r"}),
            json!({"id":"f3","kind":"copy_cells","sheet":"S","range":"B2:B3","to":"F8","reason":"r"}),
            json!({"id":"f4","kind":"format_cells","sheet":"S","range":"H3","from":"D9","reason":"r"}),
            json!({"id":"m1","kind":"move_columns","sheet":"S","at":2,"count":1,"to":1,"reason":"r"}),
            json!({"id":"d1","kind":"delete_rows","sheet":"S","at":1,"count":1,"reason":"r"}),
        ];
        let sheets = [json!({"name":"S"}), json!({"name":"T"})];
        let structural = parse_operations(&values, &sheets).unwrap();
        let formats = parse_format_operations(&values, &sheets).unwrap();
        let traced = NumberFormats::new(&structural, &formats).unwrap();
        for (sheet, address, expected) in [
            ("T", "B2", Cell(2, 2)),
            // B is column A now, and each row one higher.
            ("S", "A1", Given("0%")),
            ("S", "A2", Given("0.0")),
            ("S", "A3", Given("0.0")),
            ("S", "C1", Given("0%")),
            ("S", "C3", Given("0.0")),
            ("S", "A5", Cell(2, 4)),
            ("S", "D5", Cell(3, 4)),
            ("S", "B3", Cell(1, 2)),
            ("S", "F7", Given("0%")),
            ("S", "F8", Given("0.0")),
            ("S", "F9", Cell(5, 8)),
            ("S", "H2", Cell(3, 7)),
        ] {
            assert_eq!(
                traced.of(sheet, coordinate(address).unwrap()).unwrap(),
                expected,
                "{sheet}!{address}"
            );
        }
        // A row inserted like none given has the formats of the columns
        // alone, and so has one like a row deleted before those of that row.
        let values = [
            json!({"id":"r1","kind":"insert_rows","sheet":"S","at":4,"count":2,"reason":"r"}),
            json!({"id":"r2","kind":"insert_rows","sheet":"S","at":1,"count":1,"reason":"r"}),
            json!({"id":"c1","kind":"insert_columns","sheet":"S","at":1,"count":1,"reason":"r"}),
            json!({"id":"d1","kind":"delete_rows","sheet":"S","at":9,"count":1,"reason":"r"}),
            json!({"id":"r3","kind":"insert_rows","sheet":"S","at":9,"count":1,"style_from":6,"reason":"r"}),
        ];
        let structural = parse_operations(&values, &sheets).unwrap();
        let traced = NumberFormats::new(&structural, &[]).unwrap();
        assert_eq!(traced.of("S", (3, 6)).unwrap(), Cell(2, 0));
        assert_eq!(traced.of("S", (3, 7)).unwrap(), Cell(2, 4));
        assert_eq!(traced.of("S", (3, 1)).unwrap(), Cell(2, 0));
        assert_eq!(traced.of("S", (1, 7)).unwrap(), Cell(0, 4));
        assert_eq!(traced.of("S", (3, 9)).unwrap(), Cell(2, 6));
        assert_eq!(traced.of("S", (3, 10)).unwrap(), Cell(2, 7));
    }

    /// The formats of the cells a sheet holds nothing in: their own, their
    /// row's or their column's.
    #[test]
    fn a_blank_cell_has_the_format_of_itself_its_row_or_its_column() {
        let book = |parts: &[(&str, &str)]| {
            let mut writer = ZipWriter::new(Cursor::new(vec![]));
            for (name, text) in parts {
                writer
                    .start_file(*name, SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(text.as_bytes()).unwrap();
            }
            writer.finish().unwrap().into_inner()
        };
        let raw = book(&[
            (
                "xl/workbook.xml",
                r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="表" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            (
                "xl/styles.xml",
                r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="1"><numFmt numFmtId="164" formatCode="yyyy/m/d"/></numFmts><cellXfs count="4"><xf numFmtId="0"/><xf numFmtId="9"/><xf numFmtId="164"/><xf numFmtId="4"/></cellXfs></styleSheet>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols><col min="2" max="3" width="9" style="2"/><col min="5" max="5" width="9" style="1"/></cols><sheetData><row r="1"><c r="A1" s="1"/><c r="B1"/></row><row r="2" s="3" customFormat="1"><c r="C2" s="1"/></row><row r="3" s="3"/></sheetData></worksheet>"#,
            ),
        ]);
        let mut shown = ShownFormats::of_file(&raw).unwrap();
        for (address, expected) in [
            ("A1", "0%"),
            ("B1", "General"),
            ("B2", "#,##0.00"),
            ("C2", "0%"),
            ("C3", "yyyy/m/d"),
            ("D3", "General"),
            ("E9", "0%"),
            ("F9", "General"),
        ] {
            let at = coordinate(address).unwrap();
            assert_eq!(shown.of("表", at).unwrap(), Some(expected), "{address}");
        }
        assert_eq!(shown.of("別", (1, 1)).unwrap(), None);
    }

    /// Whole rows inserted at `at`, formatted like the row `style_from`.
    fn rows_like(at: u32, count: u32, style_from: u32) -> StructuralOperation {
        StructuralOperation {
            style_from: Some(style_from),
            ..structural(OperationKind::InsertRows, at, count)
        }
    }

    fn format_operation(range: &str) -> FormatOperation {
        FormatOperation {
            id: "fmt".into(),
            sheet: "S".into(),
            range: range.into(),
            from: None,
            alignment: Alignment::default(),
            look: CellLook::default(),
            borders: vec![],
            row_height: None,
            column_width: None,
            merge: None,
            copy_to: None,
            preceding: 0,
        }
    }

    /// The formats the tables of `book` take after `structural` where
    /// nothing else is formatted.
    fn kept(book: &Workbook, structural: &[StructuralOperation]) -> Vec<FormatOperation> {
        Tables::of(book, structural).operations().unwrap()
    }

    fn line(style: &str) -> Option<Option<Line>> {
        Some(Some((style.into(), None)))
    }

    /// `text` once `paint` changed the worksheet it holds.
    fn painted(text: &str, paint: impl FnOnce(&mut Painting<'_>) -> Result<()>) -> Result<String> {
        let doc = xml(text.as_bytes())?;
        let mut painting = Painting::new(text, &doc)?;
        paint(&mut painting)?;
        painting.write()
    }

    fn merge(text: &str, range: &str, columns: (u32, u32), rows: (u32, u32)) -> Result<String> {
        painted(text, |p| p.merge(range, (columns, rows)))
    }

    fn unmerge(text: &str, range: &str, columns: (u32, u32), rows: (u32, u32)) -> Result<String> {
        painted(text, |p| p.unmerge(range, (columns, rows)))
    }

    #[test]
    fn column_runs_join_neighbouring_and_repeated_columns() {
        assert_eq!(column_runs(&[1, 2, 3, 6, 6, 8]).unwrap(), "A:C, F, H");
        assert_eq!(column_runs(&[26, 27]).unwrap(), "Z:AA");
        assert_eq!(column_runs(&[]).unwrap(), "");
    }

    /// The heavier of two lines wins; of two alike, or a line against an
    /// unknown style, the first is kept.
    #[test]
    fn the_heavier_line_of_a_shared_edge_is_the_one_drawn() {
        let side = |style: &str| -> SideLine { Some((style.into(), vec![])) };
        assert!(line_weight("hair") < line_weight("thin"));
        assert!(line_weight("thin") < line_weight("medium"));
        assert!(line_weight("medium") < line_weight("double"));
        assert!(line_weight("double") < line_weight("thick"));
        assert_eq!(line_weight("unknown"), 0);
        assert_eq!(heavier(side("thin"), side("thick")), side("thick"));
        assert_eq!(heavier(side("thick"), side("thin")), side("thick"));
        assert_eq!(heavier(None, side("hair")), side("hair"));
        assert_eq!(heavier(side("thin"), None), side("thin"));
        let red = Some(("thin".into(), vec![("rgb".into(), "FFFF0000".into())]));
        assert_eq!(heavier(red.clone(), side("thin")), red);
        assert_eq!(heavier(side("unknown"), None), side("unknown"));
    }

    /// Only a plain RGB color or the automatic one can be drawn again by a
    /// format operation; a theme color, or a tinted one, cannot.
    #[test]
    fn a_line_is_drawn_again_only_in_a_color_a_format_operation_gives() {
        let with = |color: &[(&str, &str)]| -> SideLine {
            Some((
                "thin".into(),
                color
                    .iter()
                    .map(|(k, v)| ((*k).into(), (*v).into()))
                    .collect(),
            ))
        };
        assert_eq!(as_line(&None), Some(None));
        assert_eq!(as_line(&with(&[])), line("thin"));
        assert_eq!(
            as_line(&with(&[("rgb", "ff00aa11")])),
            Some(Some(("thin".into(), Some("00AA11".into()))))
        );
        assert_eq!(as_line(&with(&[("theme", "4")])), None);
        assert_eq!(
            as_line(&with(&[("rgb", "FF00AA11"), ("tint", "0.5")])),
            None
        );
        assert_eq!(as_line(&with(&[("indexed", "10")])), None);
        assert_eq!(as_line(&with(&[("rgb", "00AA11")])), None);
    }

    /// An outline draws on the range's edges only, inner lines between its
    /// cells, and a line given later on the same side wins.
    #[test]
    fn border_edges_fall_on_the_sides_of_the_cells_they_bound() {
        let border = |edges: &str, style: &str| BorderLine {
            edges: edges.into(),
            style: style.into(),
            color: None,
        };
        let range = ((2, 4), (2, 4));
        let outline = [border("outline", "thin")];
        assert_eq!(
            sides_of(&outline, range, (2, 2)),
            [line("thin"), None, line("thin"), None]
        );
        assert_eq!(sides_of(&outline, range, (3, 3)), [None, None, None, None]);
        assert_eq!(
            sides_of(&outline, range, (4, 4)),
            [None, line("thin"), None, line("thin")]
        );
        let inside = [border("inside", "dashed")];
        assert_eq!(
            sides_of(&inside, range, (3, 3)),
            std::array::from_fn(|_| line("dashed"))
        );
        assert_eq!(
            sides_of(&inside, range, (2, 2)),
            [None, line("dashed"), None, line("dashed")]
        );
        // A one-column range is both the left and right edge.
        assert_eq!(
            sides_of(&outline, ((3, 3), (2, 4)), (3, 3)),
            [line("thin"), line("thin"), None, None]
        );
        // Taken away after drawn: the top of the top row has no line.
        let later = [border("all", "thin"), border("top", "none")];
        assert_eq!(
            sides_of(&later, range, (3, 2)),
            [line("thin"), line("thin"), Some(None), line("thin")]
        );
        // A cell past the range, as an inserted column after it, takes the
        // lines of the nearest cell of the range.
        assert_eq!(
            sides_of(&outline, range, (5, 3)),
            sides_of(&outline, range, (4, 3))
        );
    }

    /// A cell left out shows its row's format when the row sets one, else
    /// its column's, else the default.
    #[test]
    fn a_cell_left_out_shows_its_rows_format_before_its_columns() {
        let text = worksheet(concat!(
            r#"<cols><col min="2" max="3" style="4"/></cols><sheetData>"#,
            r#"<row r="1" s="5" customFormat="1"><c r="A1" s="1"/></row>"#,
            r#"<row r="2" s="5"/>"#,
            r#"</sheetData>"#
        ));
        let doc = xml(text.as_bytes()).unwrap();
        let mut painting = Painting::new(&text, &doc).unwrap();
        let mut format = |column, row| painting.format_at(column, row).unwrap();
        assert_eq!(format(1, 1), 1);
        assert_eq!(format(2, 1), 5);
        // A row's style without customFormat is not shown.
        assert_eq!(format(1, 2), 0);
        assert_eq!(format(2, 2), 4);
        assert_eq!(format(3, 3), 4);
        assert_eq!(format(4, 3), 0);
    }

    /// Cells left out are added in column order, rows left out in row
    /// order, an empty row is opened, and the used range grows to hold them.
    #[test]
    fn restyling_adds_the_cells_and_rows_left_out_in_order() {
        let text = worksheet(concat!(
            r#"<dimension ref="A1:C3"/><sheetData>"#,
            r#"<row r="1" spans="1:3"><c r="A1"><v>1</v></c><c r="C1" s="1"/></row>"#,
            r#"<row r="3"/>"#,
            r#"</sheetData>"#
        ));
        let result = painted(&text, |p| {
            p.restyle(((2, 2), (1, 4)), |_, _, _| Ok(Some(5)))
        })
        .unwrap();
        assert_eq!(
            result,
            worksheet(concat!(
                r#"<dimension ref="A1:C4"/><sheetData>"#,
                r#"<row r="1"><c r="A1"><v>1</v></c><c r="B1" s="5"/><c r="C1" s="1"/></row>"#,
                r#"<row r="2"><c r="B2" s="5"/></row>"#,
                r#"<row r="3"><c r="B3" s="5"/></row>"#,
                r#"<row r="4"><c r="B4" s="5"/></row>"#,
                r#"</sheetData>"#
            ))
        );
    }

    /// Each cell is offered the format it has or shows; a cell left out is
    /// written for the default format only where its row gives it another,
    /// and none leaves a cell as it is.
    #[test]
    fn restyling_offers_each_cell_its_format_and_writes_only_changes() {
        let text = worksheet(
            r#"<sheetData><row r="1" s="3" customFormat="1"><c r="A1" s="2"><v>1</v></c></row></sheetData>"#,
        );
        let mut offered = vec![];
        let result = painted(&text, |p| {
            p.restyle(((1, 3), (1, 1)), |column, _, current| {
                offered.push((column, current));
                Ok(match column {
                    1 => None,
                    2 => Some(0),
                    _ => Some(current),
                })
            })
        })
        .unwrap();
        assert_eq!(offered, [(1, 2), (2, 3), (3, 3)]);
        let styles = cell_styles(&result);
        assert_eq!(styles["A1"], "2");
        assert_eq!(styles["B1"], "0");
        assert_eq!(styles["C1"], "3");
        assert_eq!(
            painted(&text, |p| p
                .restyle(((1, 1), (2, 2)), |_, _, _| Ok(Some(0))))
            .unwrap(),
            text
        );
        // No change at all leaves the text as it was.
        assert_eq!(
            painted(&text, |p| p
                .restyle(((1, 1), (1, 1)), |_, _, s| Ok(Some(s))))
            .unwrap(),
            text
        );
        // An empty sheetData takes the new rows.
        let empty = worksheet("<sheetData/>");
        assert_eq!(
            painted(&empty, |p| p
                .restyle(((1, 1), (2, 2)), |_, _, _| Ok(Some(1))))
            .unwrap(),
            worksheet(r#"<sheetData><row r="2"><c r="A2" s="1"/></row></sheetData>"#)
        );
    }

    /// A row added for a row left out goes before the next row, whose own
    /// height changes at the same place: rows 2 and 4 are added around
    /// row 3, whose opening tag is edited.
    #[test]
    fn a_row_added_before_a_row_whose_height_changes_is_written() {
        let text = worksheet(concat!(
            r#"<sheetData><row r="1" ht="30" customHeight="1"><c r="A1"><v>1</v></c></row>"#,
            r#"<row r="3"><c r="A3"><v>3</v></c></row></sheetData>"#
        ));
        let result = painted(&text, |p| {
            p.set_row_heights((1, 4), Some(15.5));
            Ok(())
        })
        .unwrap();
        let doc = Document::parse(&result).unwrap();
        let rows: Vec<(&str, Option<&str>)> = doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "row")))
            .map(|n| (n.attribute("r").unwrap(), n.attribute("ht")))
            .collect();
        assert_eq!(
            rows,
            [
                ("1", Some("15.5")),
                ("2", Some("15.5")),
                ("3", Some("15.5")),
                ("4", Some("15.5")),
            ]
        );
    }

    #[test]
    fn row_heights_are_set_on_rows_present_and_added_for_rows_left_out() {
        let text = worksheet(concat!(
            r#"<sheetData><row r="1" ht="30" customHeight="1"><c r="A1"><v>1</v></c></row>"#,
            r#"<row r="2"><c r="A2"><v>2</v></c></row>"#,
            r#"<row r="6"><c r="A6"><v>6</v></c></row></sheetData>"#
        ));
        let result = painted(&text, |p| {
            p.set_row_heights((1, 4), Some(15.5));
            Ok(())
        })
        .unwrap();
        let doc = Document::parse(&result).unwrap();
        let rows: Vec<(&str, Option<&str>, Option<&str>)> = doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "row")))
            .map(|n| {
                (
                    n.attribute("r").unwrap(),
                    n.attribute("ht"),
                    n.attribute("customHeight"),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("1", Some("15.5"), Some("1")),
                ("2", Some("15.5"), Some("1")),
                ("3", Some("15.5"), Some("1")),
                ("4", Some("15.5"), Some("1")),
                ("6", None, None),
            ]
        );
        assert_eq!(cell_styles(&result).len(), 3);
    }

    /// A height fitted to the text takes away the heights set, and adds no
    /// row: a row left out is already fitted.
    #[test]
    fn a_fitted_row_height_removes_the_height_set_and_adds_no_rows() {
        let text = worksheet(concat!(
            r#"<sheetData><row r="1" ht="30" customHeight="1"><c r="A1"><v>1</v></c></row>"#,
            r#"<row r="3" ht="12"/></sheetData>"#
        ));
        assert_eq!(
            painted(&text, |p| {
                p.set_row_heights((1, 4), None);
                Ok(())
            })
            .unwrap(),
            worksheet(concat!(
                r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row>"#,
                r#"<row r="3"/></sheetData>"#
            ))
        );
        let fitted = worksheet(r#"<sheetData><row r="2"/></sheetData>"#);
        assert_eq!(
            painted(&fitted, |p| {
                p.set_row_heights((1, 5), None);
                Ok(())
            })
            .unwrap(),
            fitted
        );
    }

    /// A column range reaching past the change is split where the change
    /// begins and ends, keeping its other settings; the columns no range
    /// holds take the width alone.
    #[test]
    fn column_widths_split_the_column_ranges_they_cross() {
        let text = worksheet(concat!(
            r#"<cols><col min="1" max="5" width="9" style="3" customWidth="1"/>"#,
            r#"<col min="8" max="8" width="2"/><col min="12" max="12" width="4"/></cols>"#,
            r#"<sheetData/>"#
        ));
        let result = painted(&text, |p| p.set_column_widths((3, 9), 12.0)).unwrap();
        let doc = Document::parse(&result).unwrap();
        let columns: Vec<[Option<&str>; 5]> = doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "col")))
            .map(|n| ["min", "max", "width", "style", "customWidth"].map(|name| n.attribute(name)))
            .collect();
        assert_eq!(
            columns,
            [
                [Some("1"), Some("2"), Some("9"), Some("3"), Some("1")],
                [Some("3"), Some("5"), Some("12"), Some("3"), Some("1")],
                [Some("6"), Some("7"), Some("12"), None, Some("1")],
                [Some("8"), Some("8"), Some("12"), None, Some("1")],
                [Some("9"), Some("9"), Some("12"), None, Some("1")],
                [Some("12"), Some("12"), Some("4"), None, None],
            ]
        );
    }

    /// A sheet without column settings is given them before its cells.
    #[test]
    fn column_widths_go_before_the_cells_of_a_sheet_without_them() {
        let text = format!(
            r#"<x:worksheet xmlns:x="{NS}"><x:sheetFormatPr defaultRowHeight="15"/><x:sheetData/></x:worksheet>"#
        );
        assert_eq!(
            painted(&text, |p| p.set_column_widths((1, 1), 7.5)).unwrap(),
            format!(
                r#"<x:worksheet xmlns:x="{NS}"><x:sheetFormatPr defaultRowHeight="15"/><x:cols><x:col min="1" max="1" width="7.5" customWidth="1"/></x:cols><x:sheetData/></x:worksheet>"#
            )
        );
    }

    /// A merge goes where the worksheet's schema places it, after the cells
    /// and before the page settings; it needs no cell but the top left one
    /// to be empty of values, and refuses one that holds a value or formula.
    #[test]
    fn a_range_whose_cells_past_the_first_are_empty_is_merged() {
        let text = worksheet(concat!(
            r#"<sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1" s="2"/></row>"#,
            r#"<row r="2"><c r="A2"><v></v></c></row></sheetData>"#,
            r#"<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>"#
        ));
        let merged = merge(&text, "A1:B2", (1, 2), (1, 2)).unwrap();
        assert_eq!(merge_refs(&merged), ["A1:B2"]);
        let doc = Document::parse(&merged).unwrap();
        let order: Vec<&str> = doc
            .root_element()
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name())
            .collect();
        assert_eq!(order, ["sheetData", "mergeCells", "pageMargins"]);
        assert_eq!(
            child(doc.root_element(), "mergeCells")
                .unwrap()
                .attribute("count"),
            Some("1")
        );
        for (cell, error) in [
            (r#"<c r="B2"><v>0</v></c>"#, "B2 holds a value"),
            (r#"<c r="B2"><f>A1</f></c>"#, "B2 holds a value"),
            (
                r#"<c r="B2" t="inlineStr"><is><t/></is></c>"#,
                "B2 holds a value",
            ),
        ] {
            let text = worksheet(&format!(
                r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="2">{cell}</row></sheetData>"#
            ));
            let message = merge(&text, "A1:B2", (1, 2), (1, 2))
                .unwrap_err()
                .to_string();
            assert!(message.contains(error), "{message}");
        }
    }

    /// A merge touching an existing one, even at one corner, is refused.
    #[test]
    fn a_merge_overlapping_another_is_refused() {
        let text =
            worksheet(r#"<sheetData/><mergeCells count="1"><mergeCell ref="B2:C3"/></mergeCells>"#);
        let message = merge(&text, "C3:D4", (3, 4), (3, 4))
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("overlaps the merged range B2:C3"),
            "{message}"
        );
        // Next to it, on either side, is not overlapping.
        let beside = merge(&text, "D2:E3", (4, 5), (2, 3)).unwrap();
        assert_eq!(merge_refs(&beside), ["B2:C3", "D2:E3"]);
        let below = merge(&text, "B4:C4", (2, 3), (4, 4)).unwrap();
        assert_eq!(merge_refs(&below), ["B2:C3", "B4:C4"]);
    }

    /// Only the merges wholly inside the range are taken apart; the last
    /// taken leaves no empty merge list behind.
    #[test]
    fn unmerging_takes_apart_only_the_merges_inside_the_range() {
        let text = worksheet(concat!(
            r#"<sheetData/><mergeCells count="3"><mergeCell ref="A1:B1"/>"#,
            r#"<mergeCell ref="A3:A4"/><mergeCell ref="C1:D2"/></mergeCells>"#
        ));
        let result = unmerge(&text, "A1:C4", (1, 3), (1, 4)).unwrap();
        assert_eq!(merge_refs(&result), ["C1:D2"]);
        let doc = Document::parse(&result).unwrap();
        assert_eq!(
            child(doc.root_element(), "mergeCells")
                .unwrap()
                .attribute("count"),
            Some("1")
        );
        let message = unmerge(&result, "A1:C4", (1, 3), (1, 4))
            .unwrap_err()
            .to_string();
        assert!(message.contains("A1:C4 holds no merged range"), "{message}");
        let all = unmerge(&result, "A1:D2", (1, 4), (1, 2)).unwrap();
        assert_eq!(all, worksheet("<sheetData/>"));
    }

    /// Whole rows inserted take their style rows in turn: only those whose
    /// style row lies in the formatted part are formatted like it, and
    /// neighbouring ones join into one area.
    #[test]
    fn rows_inserted_like_a_formatted_row_are_formatted_alike() {
        let part = Area {
            columns: Some((1, 2)),
            rows: Some((1, 1)),
        };
        assert_eq!(
            formatted_alike(part, &rows_like(5, 2, 1), &[]),
            [Area {
                columns: Some((1, 2)),
                rows: Some((5, 6)),
            }]
        );
        // Two style rows taken in turn: rows 5 and 7 are like row 1.
        let alternating = StructuralOperation {
            style_rows: 2,
            style_above: false,
            ..rows_like(5, 4, 1)
        };
        let rows: Vec<_> = formatted_alike(part, &alternating, &[])
            .into_iter()
            .map(|area| area.rows)
            .collect();
        assert_eq!(rows, [Some((5, 5)), Some((7, 7))]);
        // The style row is read where the operations done leave it.
        let done = [structural(OperationKind::InsertRows, 1, 1)];
        assert!(formatted_alike(part, &rows_like(5, 1, 1), &done).is_empty());
        let moved = Area {
            rows: Some((2, 2)),
            ..part
        };
        assert_eq!(formatted_alike(moved, &rows_like(5, 1, 1), &done).len(), 1);
        // Rows inserted without a style row take no format.
        assert!(
            formatted_alike(part, &structural(OperationKind::InsertRows, 2, 1), &[]).is_empty()
        );
    }

    /// Columns and cells inserted take the format of the ones before them,
    /// within the band of the shift; nothing comes before the first.
    #[test]
    fn columns_and_cells_inserted_after_a_formatted_one_are_formatted_alike() {
        let part = Area {
            columns: Some((1, 3)),
            rows: Some((1, 2)),
        };
        assert_eq!(
            formatted_alike(part, &structural(OperationKind::InsertColumns, 4, 2), &[]),
            [Area {
                columns: Some((4, 5)),
                rows: Some((1, 2)),
            }]
        );
        assert!(
            formatted_alike(part, &structural(OperationKind::InsertColumns, 5, 1), &[]).is_empty()
        );
        assert!(
            formatted_alike(part, &structural(OperationKind::InsertColumns, 1, 1), &[]).is_empty()
        );
        let band = |kind, at, band| StructuralOperation {
            band: Some(band),
            ..structural(kind, at, 2)
        };
        // Cells shifted down in columns B:E, under the part's row 2.
        assert_eq!(
            formatted_alike(part, &band(OperationKind::InsertRows, 3, (2, 5)), &[]),
            [Area {
                columns: Some((2, 3)),
                rows: Some((3, 4)),
            }]
        );
        assert!(formatted_alike(part, &band(OperationKind::InsertRows, 3, (4, 5)), &[]).is_empty());
        // Cells shifted right in row 2 only, after the part's column C.
        assert_eq!(
            formatted_alike(part, &band(OperationKind::InsertColumns, 4, (2, 9)), &[]),
            [Area {
                columns: Some((4, 5)),
                rows: Some((2, 2)),
            }]
        );
    }

    /// A row formatted and then copied by inserting rows like it reaches the
    /// rows inserted, which also take its height; operations recorded
    /// before it, or on another sheet, do not.
    #[test]
    fn a_format_reaches_the_rows_inserted_after_it_like_its_own() {
        let area = Area::parse("A2:B2").unwrap();
        let other = StructuralOperation {
            sheet: "T".into(),
            ..rows_like(1, 1, 2)
        };
        // The style row is named as the workbook read has it: row 1, which
        // the first insertion moves to row 2.
        let operations = [rows_like(1, 1, 2), other, rows_like(4, 2, 1)];
        let Reach { cells, rows, .. } = reach(area, &operations, 1, "S", None).unwrap();
        assert_eq!(
            cells,
            [
                Area::parse("A2:B2").unwrap(),
                Area {
                    columns: Some((1, 2)),
                    rows: Some((4, 5)),
                }
            ]
        );
        assert_eq!(rows, [(2, 2), (4, 5)]);
    }

    /// The rows and columns of a format keep the height and width given them
    /// though all of its cells are deleted across the other axis, and those
    /// inserted like them take these too.
    #[test]
    fn sizes_outlive_the_cells_they_were_given_with() {
        let area = Area::parse("A2:B3").unwrap();
        let delete = |kind| structural(kind, 1, 3);
        let reached = |operations: &[StructuralOperation]| {
            let reached = reach(area, operations, 0, "S", None).unwrap();
            let columns: Vec<_> = reached.columns.into_iter().collect();
            (reached.cells.len(), reached.rows, columns)
        };
        assert_eq!(
            reached(&[delete(OperationKind::DeleteColumns), rows_like(4, 2, 3)]),
            (0, vec![(2, 3), (4, 5)], vec![])
        );
        assert_eq!(
            reached(&[
                delete(OperationKind::DeleteRows),
                structural(OperationKind::InsertColumns, 3, 1)
            ]),
            (0, vec![], vec![(1, 2), (3, 3)])
        );
    }

    /// Rows inserted between formatted ones like a row elsewhere, or like
    /// none, keep the format and the height they came with; a merge they go
    /// into stays whole.
    #[test]
    fn a_format_leaves_out_the_rows_inserted_unlike_its_own() {
        let area = Area::parse("A2:B5").unwrap();
        let plain = structural(OperationKind::InsertRows, 4, 2);
        for operation in [rows_like(4, 2, 9), plain.clone()] {
            let Reach { cells, rows, .. } = reach(area, &[operation], 0, "S", None).unwrap();
            let around = ["A2:B3", "A6:B7"].map(|range| Area::parse(range).unwrap());
            assert_eq!(cells, around);
            assert_eq!(rows, [(2, 3), (6, 7)]);
        }
        // Two style rows in turn, one of them formatted.
        let mixed = StructuralOperation {
            style_rows: 2,
            style_above: false,
            ..rows_like(4, 2, 5)
        };
        let reached = reach(area, &[mixed], 0, "S", None).unwrap();
        let expected = ["A2:B4", "A6:B7", "A4:B4"].map(|range| Area::parse(range).unwrap());
        assert_eq!(reached.cells, expected);
        for merge in [true, false] {
            let reached = reach(area, std::slice::from_ref(&plain), 0, "S", Some(merge)).unwrap();
            assert_eq!(reached.cells, [Area::parse("A2:B7").unwrap()]);
        }
    }

    /// A merge made is given to no cell inserted beside or like its own and
    /// is gone when one cell is left of it; one taken apart is so in the rows
    /// inserted like its own.
    #[test]
    fn merges_stay_on_their_cells() {
        let cells = |merge, operation| {
            let area = Area::parse("B5:D5").unwrap();
            let reached = reach(area, &[operation], 0, "S", Some(merge)).unwrap();
            assert!(reached.moved);
            let shown: Vec<String> = reached.cells.iter().map(|a| a.render().unwrap()).collect();
            shown.join(" ")
        };
        let columns = |at, count| structural(OperationKind::InsertColumns, at, count);
        assert_eq!(cells(true, rows_like(6, 1, 5)), "B5:D5");
        assert_eq!(cells(true, columns(5, 1)), "B5:D5");
        assert_eq!(cells(true, columns(4, 1)), "B5:E5");
        assert_eq!(
            cells(true, structural(OperationKind::DeleteColumns, 3, 1)),
            "B5:C5"
        );
        assert_eq!(
            cells(true, structural(OperationKind::DeleteColumns, 3, 2)),
            ""
        );
        assert_eq!(cells(false, rows_like(6, 1, 5)), "B5:D5 B6:D6");
    }

    /// The formats and merges of the cells copied land on the cells copied
    /// to, the merges there giving way to those copied.
    #[test]
    fn copied_formats_and_merges_land_on_the_cells_copied_to() {
        let text = worksheet(concat!(
            r#"<sheetData><row r="1"><c r="A1" s="1"><v>1</v></c><c r="B1" s="1"/></row>"#,
            r#"<row r="2"><c r="A2" s="2"/><c r="B2" s="3"/></row>"#,
            r#"<row r="6"><c r="D6"><v>9</v></c></row></sheetData>"#,
            r#"<mergeCells count="2"><mergeCell ref="A1:B1"/><mergeCell ref="D6:E6"/></mergeCells>"#
        ));
        let operation = FormatOperation {
            copy_to: Some("D5".into()),
            ..format_operation("A1:B2")
        };
        let parts = BTreeMap::new();
        let shared = SharedStrings::new(&parts);
        let result = painted(&text, |p| {
            copy_formats(p, &operation, "D5", &[], (&mut None, None), &shared)
        })
        .unwrap();
        let styles = cell_styles(&result);
        for (cell, style) in [("D5", "1"), ("E5", "1"), ("D6", "2"), ("E6", "3")] {
            assert_eq!(styles[cell], style, "{cell}");
        }
        assert_eq!(merge_refs(&result), ["A1:B1", "D5:E5"]);
        // The value copied over stays: only formats are copied.
        assert!(
            result.contains(r#"<c r="D6" s="2"><v>9</v></c>"#),
            "{result}"
        );
    }

    /// Rows and columns inserted after or among cells pasted take the format
    /// pasted on the cells they are formatted like, not the one there before.
    #[test]
    fn cells_inserted_like_pasted_ones_take_the_format_pasted() {
        let text = worksheet(concat!(
            r#"<sheetData><row r="1"><c r="A1" s="1"/><c r="B1" s="2"/></row>"#,
            r#"<row r="2"><c r="A2" s="2"/><c r="B2" s="3"/></row></sheetData>"#
        ));
        let operation = FormatOperation {
            copy_to: Some("D5".into()),
            ..format_operation("A1:B2")
        };
        let parts = BTreeMap::new();
        let shared = SharedStrings::new(&parts);
        let source = styles();
        let pasted = |later: StructuralOperation| {
            let styles = &mut None;
            painted(&text, |p| {
                copy_formats(
                    p,
                    &operation,
                    "D5",
                    &[later],
                    (styles, Some(&source)),
                    &shared,
                )
            })
            .map(|result| cell_styles(&result))
            .unwrap()
        };
        let mut two = rows_like(7, 2, 5);
        two.style_rows = 2;
        for (later, expected) in [
            (rows_like(7, 1, 6), [("D7", "2"), ("E7", "3")]),
            (rows_like(6, 1, 5), [("D6", "1"), ("E7", "3")]),
            (two, [("D7", "1"), ("E8", "3")]),
            (
                structural(OperationKind::InsertColumns, 6, 1),
                [("F5", "2"), ("F6", "3")],
            ),
            (
                StructuralOperation {
                    band: Some((4, 4)),
                    ..structural(OperationKind::InsertRows, 7, 1)
                },
                [("D7", "2"), ("E6", "3")],
            ),
        ] {
            let shown = format!("{later:?}");
            let styles = pasted(later);
            for (cell, style) in expected {
                assert_eq!(
                    styles.get(cell).map(String::as_str),
                    Some(style),
                    "{cell} {shown}"
                );
            }
            assert!(!styles.contains_key("E9"), "{shown}");
        }
    }

    #[test]
    fn copying_formats_through_part_of_a_merge_is_refused() {
        let text = worksheet(concat!(
            r#"<sheetData/><mergeCells count="2"><mergeCell ref="A1:B1"/>"#,
            r#"<mergeCell ref="E6:F6"/></mergeCells>"#
        ));
        let parts = BTreeMap::new();
        let shared = SharedStrings::new(&parts);
        let refusal = |range: &str, to: &str, later: &[StructuralOperation]| {
            let operation = FormatOperation {
                copy_to: Some(to.into()),
                ..format_operation(range)
            };
            painted(&text, |p| {
                copy_formats(p, &operation, to, later, (&mut None, None), &shared)
            })
            .unwrap_err()
            .to_string()
        };
        let message = refusal("A2:B3", "D5", &[]);
        assert!(
            message.contains("part of the merged range E6:F6"),
            "{message}"
        );
        let message = refusal("A1:A1", "H1", &[]);
        assert!(message.contains("copy the whole merge"), "{message}");
        let delete = structural(OperationKind::DeleteRows, 3, 1);
        let message = refusal("A3:A3", "H1", &[delete]);
        assert!(
            message.contains("deleted by a later operation"),
            "{message}"
        );
        let insert = structural(OperationKind::InsertRows, 3, 1);
        let message = refusal("A2:A3", "H1", &[insert]);
        assert!(message.contains("record the copy after it"), "{message}");
        let message = refusal("A2:B2", "XFD1", &[]);
        assert!(message.contains("past the end of the sheet"), "{message}");
    }

    /// A line the range draws on an edge takes away the line its neighbour
    /// draws on the same edge, so that it goes with the range's cells; a
    /// neighbour's line on an edge the range does not draw stays.
    #[test]
    fn a_neighbours_line_on_an_edge_the_range_draws_is_taken_away() {
        let source = styles();
        let mut formats = StyleFormats::new(&source).unwrap();
        let text = worksheet(concat!(
            r#"<sheetData><row r="1"><c r="B1" s="4"/></row>"#,
            r#"<row r="2"><c r="A2" s="6"/><c r="B2" s="7"/><c r="C2" s="6"/></row>"#,
            r#"<row r="3"><c r="B3" s="7"/></row></sheetData>"#
        ));
        let operation = FormatOperation {
            borders: vec![BorderLine {
                edges: "top".into(),
                style: "thin".into(),
                color: None,
            }],
            ..format_operation("B2:B2")
        };
        let result = painted(&text, |p| face_neighbors(p, &operation, &[], &mut formats)).unwrap();
        let cells = cell_styles(&result);
        let above: usize = cells["B1"].parse().unwrap();
        assert_ne!(above, 4);
        assert_eq!(formats.line_on(above, "bottom").unwrap(), None);
        // B2 draws no bottom, left or right: B3's top and A2's right stay;
        // C2 draws its right side, which does not face B2.
        for (cell, style) in [("A2", "6"), ("B2", "7"), ("C2", "6"), ("B3", "7")] {
            assert_eq!(cells[cell], style, "{cell}");
        }
        // An edge given as no line is without the neighbour's too.
        let operation = FormatOperation {
            borders: vec![BorderLine {
                edges: "left".into(),
                style: "none".into(),
                color: None,
            }],
            ..format_operation("B2:B2")
        };
        let result = painted(&text, |p| face_neighbors(p, &operation, &[], &mut formats)).unwrap();
        let cells = cell_styles(&result);
        let left: usize = cells["A2"].parse().unwrap();
        assert_eq!(formats.line_on(left, "right").unwrap(), None);
        assert_eq!(cells["B1"], "4");
    }

    /// A workbook written with formats: the cells take a format of their
    /// own, the rows and columns their sizes, and every value stays.
    #[test]
    fn formats_are_written_into_the_workbook_and_values_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        let bytes = Package::content(
            r#"<dimension ref="A1"/><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>"#,
        )
        .styles(styles())
        .bytes();
        fs::write(&path, bytes).unwrap();
        let operation = FormatOperation {
            look: CellLook {
                bold: Some(true),
                ..CellLook::default()
            },
            row_height: Some(Some(20.0)),
            column_width: Some(15.0),
            ..format_operation("A1:B1")
        };
        let parts =
            apply_formats(&Workbook::open(&path).unwrap(), &path, &[], &[operation]).unwrap();
        // The plain format made bold is format 1, already listed: the styles
        // part is left as it was.
        assert_eq!(parts, ["xl/worksheets/sheet1.xml"]);
        let files: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(files.len(), 1, "the staged workbook is left behind");
        let book = Workbook::open(&path).unwrap();
        let sheet = std::str::from_utf8(&book.parts["xl/worksheets/sheet1.xml"]).unwrap();
        let cells = cell_styles(sheet);
        assert_eq!((cells["A1"].as_str(), cells["B1"].as_str()), ("1", "1"));
        let doc = Document::parse(sheet).unwrap();
        let row = doc
            .descendants()
            .find(|n| n.has_tag_name((NS, "row")))
            .unwrap();
        assert_eq!(row.attribute("ht"), Some("20"));
        let col = doc
            .descendants()
            .find(|n| n.has_tag_name((NS, "col")))
            .unwrap();
        assert_eq!(
            (
                col.attribute("min"),
                col.attribute("max"),
                col.attribute("width")
            ),
            (Some("1"), Some("2"), Some("15"))
        );
        assert_eq!(
            child(doc.root_element(), "dimension")
                .unwrap()
                .attribute("ref"),
            Some("A1:B1")
        );
        let values: Vec<(&str, Option<f64>)> = book.cells[0]
            .iter()
            .map(|cell| (&*cell.address, cell.value.as_f64()))
            .collect();
        assert_eq!(values, [("A1", Some(1.0))]);
    }

    /// Sizes need no styles part, and a change that leaves the workbook as
    /// it was writes nothing; formats need a styles part, and a sheet.
    #[test]
    fn formats_without_a_styles_part_or_sheet_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        let bytes =
            Package::content(r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>"#)
                .bytes();
        fs::write(&path, &bytes).unwrap();
        assert!(
            apply_formats(&Workbook::open(&path).unwrap(), &path, &[], &[])
                .unwrap()
                .is_empty()
        );
        let fitted = FormatOperation {
            row_height: Some(None),
            ..format_operation("A1")
        };
        assert!(
            apply_formats(&Workbook::open(&path).unwrap(), &path, &[], &[fitted])
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let bold = FormatOperation {
            look: CellLook {
                bold: Some(true),
                ..CellLook::default()
            },
            ..format_operation("A1")
        };
        let message = apply_formats(&Workbook::open(&path).unwrap(), &path, &[], &[bold])
            .unwrap_err()
            .to_string();
        assert!(message.contains("no styles part"), "{message}");
        let elsewhere = FormatOperation {
            sheet: "T".into(),
            column_width: Some(3.0),
            ..format_operation("A1")
        };
        let message = apply_formats(&Workbook::open(&path).unwrap(), &path, &[], &[elsewhere])
            .unwrap_err()
            .to_string();
        assert!(message.contains("format sheet T is missing"), "{message}");
    }

    /// An inserted row a format was laid over is reported where its font
    /// differs from its style row's, or the line between two of its cells
    /// does; a fill, as a table's stripe, is not.
    #[test]
    fn an_inserted_row_unlike_its_style_row_is_reported_but_for_fills() {
        let book = |inserted: &str| {
            Package::content(&format!(
                r#"<sheetData><row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c></row><row r="3">{inserted}</row></sheetData>"#
            ))
            .styles(styles())
            .workbook()
        };
        let operations = [rows_like(3, 1, 2)];
        let laid = |range: &str, after: usize| {
            let mut operation = format_operation(range);
            operation.look.bold = Some(true);
            operation.borders = vec![BorderLine {
                edges: "all".into(),
                style: "thin".into(),
                color: None,
            }];
            operation.preceding = after;
            [operation]
        };
        let original = book("");
        let inserted_row_differences = |book: &Workbook, structural: &[_], formats: &[_]| {
            inserted_row_differences(book, &original, structural, formats, &ColumnModels::new())
        };
        let unlike = book(r#"<c r="A3" s="2"/><c r="B3" s="1"/><c r="C3" s="6"/>"#);
        assert_eq!(
            inserted_row_differences(&unlike, &operations, &laid("A3:C3", 1)).unwrap(),
            [json!({
                "kind": "inserted_row_unlike",
                "sheet": "S",
                "row": 3,
                "like_row": 2,
                "differs": {"format": "B", "lines": "C"},
            })]
        );
        let striped = book(r#"<c r="A3" s="2"/><c r="B3" s="3"/>"#);
        assert!(
            inserted_row_differences(&striped, &operations, &laid("A3:C3", 1))
                .unwrap()
                .is_empty()
        );
        // Rows inserted without a style row are not compared.
        let plain = [structural(OperationKind::InsertRows, 3, 1)];
        assert!(
            inserted_row_differences(&unlike, &plain, &laid("A3:C3", 1))
                .unwrap()
                .is_empty()
        );
        // Nor is what the row it is like was given, before or since, or what
        // a format reaches of other cells.
        for formats in [laid("A2:C2", 1), laid("A2:C2", 0), laid("D3", 1)] {
            let found = inserted_row_differences(&unlike, &operations, &formats).unwrap();
            assert!(found.is_empty(), "{found:?}");
        }
    }

    /// Rows inserted below a table's last record and formatted like it carry
    /// its heavier bottom line; the record takes the line drawn between the
    /// records above in place of its own, in the columns whose lines between
    /// records agree.
    #[test]
    fn a_tables_bottom_edge_moves_under_rows_inserted_like_its_last_record() {
        let book = |b2: &str| {
            Package::content(&format!(
                concat!(
                    r#"<sheetData><row r="2"><c r="A2" s="4"/>{}</row>"#,
                    r#"<row r="3"><c r="A3" s="4"/><c r="B3" s="4"/></row>"#,
                    r#"<row r="4"><c r="A4" s="5"/><c r="B4" s="5"/></row>"#,
                    r#"<row r="5"><c r="A5" s="5"/><c r="B5" s="5"/></row></sheetData>"#
                ),
                b2
            ))
            .styles(styles())
            .workbook()
        };
        let operations = [rows_like(5, 1, 4)];
        let ranges = |book: &Workbook| -> Vec<(String, Vec<BorderLine>, usize)> {
            kept(book, &operations)
                .into_iter()
                .map(|operation| (operation.range, operation.borders, operation.preceding))
                .collect()
        };
        let thin = vec![BorderLine {
            edges: "bottom".into(),
            style: "thin".into(),
            color: None,
        }];
        assert_eq!(
            ranges(&book(r#"<c r="B2" s="4"/>"#)),
            [("A4:B4".to_owned(), thin.clone(), 1)]
        );
        // Column B draws no line between rows 2 and 3: it is left as is.
        assert_eq!(
            ranges(&book(r#"<c r="B2"/>"#)),
            [("A4:A4".to_owned(), thin, 1)]
        );
        // The first record of a table under headings that draw no line has
        // the line its others have, not the table's bottom edge.
        let headed = Package::content(concat!(
            r#"<sheetData><row r="3"><c r="A3" s="2"/></row>"#,
            r#"<row r="4"><c r="A4" s="4"/></row>"#,
            r#"<row r="5"><c r="A5" s="4"/></row></sheetData>"#
        ))
        .styles(styles())
        .workbook();
        assert!(kept(&headed, &[rows_like(5, 1, 4)]).is_empty());
        // Rows inserted like a record above the last move no edge.
        assert!(kept(&book(r#"<c r="B2" s="4"/>"#), &[rows_like(5, 1, 3)]).is_empty());
    }

    #[test]
    fn rows_alternate_when_their_fills_differ_and_the_rest_is_alike() {
        let row = |fills: &[&str], rests: &[&str]| -> (Vec<String>, Vec<String>) {
            (
                fills.iter().map(|s| (*s).to_owned()).collect(),
                rests.iter().map(|s| (*s).to_owned()).collect(),
            )
        };
        let red = row(&["red", "red", "red"], &["x", "x", "y"]);
        assert!(alternate(
            &red,
            &row(&["blue", "blue", "blue"], &["x", "x", "z"])
        ));
        // Half the cells alike is not most of them.
        assert!(!alternate(
            &row(&["red", "red"], &["x", "x"]),
            &row(&["blue", "blue"], &["x", "y"])
        ));
        // Without a fill differing, rows do not alternate.
        assert!(!alternate(&red, &red));
    }

    /// A row deleted from a table striped by fills leaves two rows of one
    /// fill meeting; the rows below take the fills the alternation calls
    /// for, in the striped columns.
    #[test]
    fn a_row_deleted_from_a_striped_table_restripes_the_rows_below() {
        let book = |rows: u32| {
            let rows: String = (1..=rows)
                .map(|row| {
                    let s = if row % 2 == 1 { 2 } else { 3 };
                    format!(
                        r#"<row r="{row}"><c r="A{row}" s="{s}"/><c r="B{row}" s="{s}"/></row>"#
                    )
                })
                .collect();
            Package::content(&format!("<sheetData>{rows}</sheetData>"))
                .styles(styles())
                .workbook()
        };
        let delete = [structural(OperationKind::DeleteRows, 3, 1)];
        let operations: Vec<(String, Option<String>)> = kept(&book(6), &delete)
            .into_iter()
            .map(|operation| (operation.range, operation.look.fill_of))
            .collect();
        let styles_text = styles();
        let formats = StyleFormats::new(&styles_text).unwrap();
        let (red, blue) = (
            formats.fill_and_rest(2).unwrap().0,
            formats.fill_and_rest(3).unwrap().0,
        );
        assert_eq!(
            operations,
            [
                ("A3:B3".to_owned(), Some(red.clone())),
                ("A4:B4".to_owned(), Some(blue)),
                ("A5:B5".to_owned(), Some(red)),
            ]
        );
        // Three rows alternating are too few to be a striped table, and stay
        // so with rows inserted like the one between them, which share its
        // fill: it is a row marked, and its mark stays with it.
        let delete = structural(OperationKind::DeleteRows, 2, 1);
        assert!(kept(&book(3), std::slice::from_ref(&delete)).is_empty());
        let inserted = |at, count, style_from, style_rows| StructuralOperation {
            id: format!("add-{at}"),
            style_from: Some(style_from),
            style_rows,
            ..structural(OperationKind::InsertRows, at, count)
        };
        let marked = [
            inserted(3, 2, 2, 1),
            structural(OperationKind::DeleteRows, 1, 1),
        ];
        assert!(kept(&book(3), &marked).is_empty());
        // Records of two rows are striped once there are two of them.
        let records = [inserted(3, 2, 1, 2), delete];
        assert!(!kept(&book(2), &records).is_empty());
    }

    /// A row formatted with those around it and then deleted had their
    /// format: the rows left are not read as striped by the one it had in
    /// the original.
    #[test]
    fn a_row_deleted_after_it_was_formatted_is_not_read_as_a_stripe() {
        let dir = tempfile::tempdir().unwrap();
        let rows: String = (1..=8)
            .map(|row| format!(r#"<row r="{row}"><c r="A{row}"><v>{row}</v></c></row>"#))
            .collect();
        let bytes = Package::content(&format!("<sheetData>{rows}</sheetData>"))
            .styles(styles())
            .bytes();
        let source = dir.path().join("source.xlsx");
        fs::write(&source, &bytes).unwrap();
        let original = Workbook::open(&source).unwrap();
        // The workbook as the deletion of row 4 leaves it.
        let rows: String = [1, 2, 3, 5, 6, 7, 8]
            .iter()
            .enumerate()
            .map(|(at, value)| {
                let row = at + 1;
                format!(r#"<row r="{row}"><c r="A{row}"><v>{value}</v></c></row>"#)
            })
            .collect();
        let written = Package::content(&format!("<sheetData>{rows}</sheetData>"))
            .styles(styles())
            .bytes();
        let path = dir.path().join("book.xlsx");
        fs::write(&path, written).unwrap();
        let fill = FormatOperation {
            look: CellLook {
                fill: Some("FFFF00".into()),
                ..CellLook::default()
            },
            ..format_operation("A3:A5")
        };
        let delete = [structural(OperationKind::DeleteRows, 4, 1)];
        apply_formats(&original, &path, &delete, &[fill]).unwrap();
        let book = Workbook::open(&path).unwrap();
        let sheet = std::str::from_utf8(&book.parts["xl/worksheets/sheet1.xml"]).unwrap();
        let cells = cell_styles(sheet);
        let plain = |cell: &str| cells.get(cell).is_none_or(|style| style == "0");
        assert_eq!(
            ["A2", "A3", "A4", "A5", "A6"].map(plain),
            [true, false, false, true, true],
            "{cells:?}"
        );
    }
}
