//! Format operations (`format_cells`) written into a workbook last, after
//! its values, fonts and row and column operations: each operation names its
//! range in the cells the operations recorded before it leave, so those
//! recorded after it move the range as they move the cells. Only formats,
//! row heights, column widths and merges change; every value stays.
use super::fonts::{Line, SideLine, StyleFormats};
use super::painting::{MergeList, Painting, Span, column_format, inside, row_format, span_of};
use super::*;

/// The most cells one operation formats.
const MAX_CELLS: u64 = 1_000_000;

/// Writes `formats` into the workbook at `path`, which the other edits and
/// the row and column operations `structural` wrote, and returns the parts
/// they change.
pub(super) fn apply_formats(
    path: &Path,
    structural: &[StructuralOperation],
    formats: &[FormatOperation],
) -> Result<Vec<String>> {
    if formats.is_empty() {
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
    let mut styles = None;
    let shared = SharedStrings::new(&book.parts);
    let mut patched: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (part, formats) in by_part {
        let text = std::str::from_utf8(&book.parts[part])?;
        let doc = xml(text.as_bytes())?;
        let mut painting = Painting::new(text, &doc)?;
        for operation in formats {
            paint(
                &mut painting,
                operation,
                structural,
                (&mut styles, styles_text),
                &shared,
            )?;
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
        return copy_formats(painting, operation, to, &later, shared);
    }
    let Some(range) = map_area(Area::parse(&operation.range)?, &later)? else {
        return Ok(());
    };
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
    if needs_styles && styles.is_none() {
        let source =
            styles_text.context("the workbook has no styles part, so ARP cannot format cells")?;
        *styles = Some(StyleFormats::new(source)?);
    }
    format_sheet(
        painting,
        operation,
        (range, &reached),
        from,
        styles.as_mut(),
    )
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
            let pieces = pasted_pieces(range, to, &later)?;
            let copied = if self.made {
                self.list.spans_inside(source)
            } else {
                vec![]
            };
            if let Some(target) = around(&pieces) {
                for piece in &pieces {
                    self.list.take_meeting((piece.columns, piece.rows), target);
                }
            }
            for merged in copied {
                if let Some(pasted) = pasted_merge(merged, source, to, &later)? {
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
    /// The rows and columns that take its height and width: its own, and
    /// the whole ones inserted after it that Excel sizes like them.
    sized: Vec<Area>,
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
/// (`merge` true) stays whole and is given to no cell inserted; one taken
/// apart is so in the rows inserted like its own too, which would get it.
fn reach(
    area: Area,
    structural: &[StructuralOperation],
    preceding: usize,
    sheet: &str,
    merge: Option<bool>,
) -> Result<Reach> {
    let mut cells = vec![area];
    let mut sized = vec![area];
    let mut later = false;
    for (index, operation) in structural.iter().enumerate().skip(preceding) {
        if operation.sheet != sheet {
            continue;
        }
        later = true;
        let done: Vec<StructuralOperation> = structural[..index]
            .iter()
            .filter(|done| operation.insertion() && done.sheet == sheet)
            .cloned()
            .collect();
        let whole_rows = operation.insertion() && operation.row_operation() && operation.whole();
        // The rows inserted that none of `alike` is formatted like.
        let unlike = |alike: &[Area]| -> Vec<u32> {
            if !whole_rows {
                return vec![];
            }
            (operation.at..operation.at + operation.count)
                .filter(|row| {
                    !alike
                        .iter()
                        .filter_map(|area| area.rows)
                        .any(|(first, last)| (first..=last).contains(row))
                })
                .collect()
        };
        let mut alike = vec![];
        let mut mapped = vec![];
        for part in cells {
            let like = if operation.insertion() && merge != Some(true) {
                formatted_alike(part, operation, &done)
            } else {
                vec![]
            };
            let left_out = if merge.is_none() {
                unlike(&like)
            } else {
                vec![]
            };
            for area in map_format_area(part, &[operation], merge == Some(true))? {
                mapped.extend(without_rows(area, &left_out));
            }
            alike.extend(like);
        }
        cells = mapped;
        let left_out = unlike(&alike);
        let mut moved = vec![];
        for area in sized {
            if let Some(area) = map_area(area, &[operation])? {
                moved.extend(without_rows(area, &left_out));
            }
        }
        sized = moved;
        // Whole rows and columns take the height or width of the ones they
        // are formatted like.
        if operation.whole() {
            for area in &alike {
                sized.push(if operation.row_operation() {
                    Area {
                        columns: None,
                        rows: area.rows,
                    }
                } else {
                    Area {
                        columns: area.columns,
                        rows: None,
                    }
                });
            }
        }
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
        sized,
        moved: later,
    })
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

/// The cells `operation` inserts that take their format from the cells of
/// `part` (both as the operations `done` before it leave them): the rows
/// whose style row lies in it, or the columns or cells after one of it.
fn formatted_alike(
    part: Area,
    operation: &StructuralOperation,
    done: &[StructuralOperation],
) -> Vec<Area> {
    let (Some(columns), Some(rows)) = (part.columns, part.rows) else {
        return vec![];
    };
    let inside = |span: (u32, u32), position: u32| (span.0..=span.1).contains(&position);
    let inserted = (operation.at, operation.at + operation.count - 1);
    let before = operation.at.checked_sub(1).filter(|&before| before > 0);
    match (operation.row_operation(), operation.band) {
        // Whole rows take their style rows in turn.
        (true, None) => {
            let mut found: Vec<Area> = vec![];
            for offset in 0..operation.count {
                let source = operation
                    .style_from
                    .map(|from| from + offset % operation.style_rows.max(1))
                    .and_then(|from| transform_index(from, done, true));
                if !source.is_some_and(|source| inside(rows, source)) {
                    continue;
                }
                let row = operation.at + offset;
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

/// Applies `operation` to `range` (in the cells of the written workbook) and
/// the cells it `reached`, its format copied from the cell `from`.
fn format_sheet(
    painting: &mut Painting<'_>,
    operation: &FormatOperation,
    (range, reached): (Area, &Reach),
    from: Option<(u32, u32)>,
    styles: Option<&mut StyleFormats<'_>>,
) -> Result<()> {
    let range = span_of(range)?;
    let parts = reached
        .cells
        .iter()
        .map(|part| span_of(*part))
        .collect::<Result<Vec<_>>>()?;
    if let Some(styles) = styles {
        let cells: u64 = parts
            .iter()
            .map(|(columns, rows)| {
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
        for &part in &parts {
            painting.restyle(part, |column, row, current| {
                let mut style = source.unwrap_or(current);
                if !operation.alignment.is_empty() {
                    style = styles.with_alignment(style, &operation.alignment)?;
                }
                let lines = sides_of(&operation.borders, range, (column, row));
                Ok(Some(styles.with_look(style, &operation.look, &lines)?))
            })?;
        }
        if !operation.borders.is_empty() {
            painting.face_neighbors(range, styles)?;
        }
    }
    if let Some(height) = operation.row_height {
        for rows in reached.sized.iter().filter_map(|area| area.rows) {
            painting.set_row_heights(rows, height);
        }
    }
    if let Some(width) = operation.column_width {
        let sized: BTreeSet<(u32, u32)> = reached
            .sized
            .iter()
            .filter_map(|area| area.columns)
            .collect();
        for columns in sized {
            painting.set_column_widths(columns, width)?;
        }
    }
    for &part in &parts {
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

/// Copies the formats, those of single characters among them where the text
/// is the same, and the merges of the cells of the range of `operation` (a
/// `copy_cells`) to the range of its size at `to`, both moved by the
/// operations recorded after it (`later`), as Excel pastes them: the merges
/// inside the place pasted to give way to those of the range copied, and one
/// reaching out of it is refused. Rows, columns and cells those operations
/// insert among the cells pasted keep the format they came with.
fn copy_formats(
    painting: &mut Painting<'_>,
    operation: &FormatOperation,
    to: &str,
    later: &[&StructuralOperation],
    shared: &SharedStrings<'_>,
) -> Result<()> {
    let recorded = Area::parse(&operation.range)?;
    let size = |area: Area| -> Result<(u32, u32)> {
        let (columns, rows) = (
            area.columns.context("copied range without columns")?,
            area.rows.context("copied range without rows")?,
        );
        Ok((columns.1 - columns.0, rows.1 - rows.0))
    };
    let (width, height) = size(recorded)?;
    let source = copied_cells(&operation.id, recorded, later)?;
    let (from_column, from_row) = (source.first_column(), source.first_row());
    let to = Area::parse(to)?;
    ensure!(
        to.first_column() + width <= MAX_COLUMN && to.first_row() + height <= MAX_ROW,
        "the cells {} copies to run past the end of the sheet",
        operation.id
    );
    let pieces = pasted_pieces(recorded, to, later)?;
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
        let right = piece.right + column - piece.columns.0;
        let down = piece.down + row - piece.rows.0;
        down as usize * (width as usize + 1) + right as usize
    };
    for piece in &pieces {
        painting.restyle((piece.columns, piece.rows), |column, row, _| {
            Ok(Some(copies[copy_at(piece, column, row)].0))
        })?;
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
    let Some(target) = around(&pieces) else {
        return Ok(());
    };
    let mut pasted_on: BTreeMap<Span, String> = BTreeMap::new();
    for piece in &pieces {
        for merged in painting.merges_meeting((piece.columns, piece.rows))? {
            ensure!(
                inside(merged.span, target),
                "the cells {} copies to reach part of the merged range {}, which Excel would refuse; take it apart first (documents format --unmerge) or copy to another place",
                operation.id,
                merged.reference
            );
            pasted_on.insert(merged.span, merged.reference.clone());
        }
    }
    for (span, reference) in pasted_on {
        painting.unmerge(&reference, span)?;
    }
    for merged in copied {
        if let Some(pasted) = pasted_merge(merged.span, source, to, later)? {
            painting.add_merge(pasted, Some(merged.span))?;
        }
    }
    Ok(())
}

/// The cells around all of `pieces`.
fn around(pieces: &[Piece]) -> Option<Span> {
    pieces
        .iter()
        .map(|piece| (piece.columns, piece.rows))
        .reduce(|(c, r), (columns, rows)| {
            (
                (c.0.min(columns.0), c.1.max(columns.1)),
                (r.0.min(rows.0), r.1.max(rows.1)),
            )
        })
}

/// Where the merge `merged` of the cells `source` is when they are copied to
/// the cell `to` and the operations `later` follow; none when one cell is
/// left of it.
fn pasted_merge(
    merged: Span,
    source: Span,
    to: Area,
    later: &[&StructuralOperation],
) -> Result<Option<Span>> {
    let moved =
        |(first, last): (u32, u32), from: u32, to: u32| (first - from + to, last - from + to);
    let pasted = Area {
        columns: Some(moved(merged.0, source.0.0, to.first_column())),
        rows: Some(moved(merged.1, source.1.0, to.first_row())),
    };
    map_merge(pasted, later)?.map(span_of).transpose()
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

    fn cell(&self, column: u32, row: u32) -> Option<Node<'a, 'a>> {
        self.rows.get(&row)?.children().find(|cell| {
            cell.has_tag_name((NS, "c"))
                && cell
                    .attribute("r")
                    .and_then(|r| coordinate(r).ok())
                    .is_some_and(|(c, _)| c == column)
        })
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
/// workbook of `parts` show, one that holds nothing by its row or column;
/// none for a cell of no worksheet. Each sheet named is read once.
pub fn number_formats_at(
    parts: &BTreeMap<String, Vec<u8>>,
    places: &[(&str, (u32, u32))],
) -> Result<Vec<Option<String>>> {
    let styles = parts
        .get("xl/styles.xml")
        .map(|bytes| xml(bytes))
        .transpose()?;
    let codes = super::import::number_format_codes(styles.as_ref())?;
    let of_format: Vec<&str> = styles
        .as_ref()
        .and_then(|styles| child(styles.root_element(), "cellXfs"))
        .into_iter()
        .flat_map(|list| list.children().filter(Node::is_element))
        .map(|format| {
            format
                .attribute("numFmtId")
                .and_then(|id| codes.get(&id.parse().ok()?))
                .map_or("General", String::as_str)
        })
        .collect();
    let mut by_sheet: foldhash::HashMap<&str, Vec<usize>> = Default::default();
    for (index, (sheet, _)) in places.iter().enumerate() {
        by_sheet.entry(*sheet).or_default().push(index);
    }
    let mut found = vec![None; places.len()];
    for (name, part, _) in super::import::sheet_parts(parts)?.0 {
        let Some(here) = by_sheet.remove(name.as_str()) else {
            continue;
        };
        let text = std::str::from_utf8(&parts[&part])?;
        let doc = xml(text.as_bytes())?;
        let grid = Grid::read(&doc, text)?;
        let wanted: foldhash::HashSet<(u32, u32)> =
            here.iter().map(|index| places[*index].1).collect();
        let rows: BTreeSet<u32> = wanted.iter().map(|(_, row)| *row).collect();
        let mut held = foldhash::HashMap::default();
        for cell in rows
            .iter()
            .filter_map(|row| grid.rows.get(row))
            .flat_map(|row| row.children().filter(|n| n.has_tag_name((NS, "c"))))
        {
            let place = coordinate(cell.attribute("r").context("missing cell address")?)?;
            if wanted.contains(&place) {
                held.insert(place, cell.attribute("s").unwrap_or("0").parse()?);
            }
        }
        for index in here {
            let (column, row) = places[index].1;
            let format = held
                .get(&(column, row))
                .copied()
                .unwrap_or_else(|| shown_format(&doc, grid.rows.get(&row).copied(), column));
            found[index] = Some(of_format.get(format).unwrap_or(&"General").to_string());
        }
    }
    Ok(found)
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
        _ if color.is_empty() || attribute("auto").is_some_and(|auto| auto == "1") => None,
        (Some(rgb), None, None) if rgb.len() == 8 && attribute("tint").is_none() => {
            Some(rgb[2..].to_ascii_uppercase())
        }
        (None, Some("64"), None) => None,
        _ => return None,
    };
    Some(Some((style.clone(), color)))
}

/// Where the rows inserted into the workbook `book`, written with every
/// operation of `structural` applied, no longer look like the rows they took
/// their formats from: a format laid over them since, or a merge made or
/// taken apart, leaves a record that reads unlike the ones around it. Each
/// is the sheet, the row and the row it is like as the workbook shows them,
/// and the columns that differ in format (font, number format, alignment),
/// in the lines at their sides, and in merges. Fills are left out, as are
/// the lines above and below: a table's stripes and its bottom edge differ
/// from record to record.
pub(super) fn inserted_row_differences(
    book: &Workbook,
    structural: &[StructuralOperation],
) -> Result<Vec<Value>> {
    let mut differences = Vec::new();
    let Some(styles_text) = book
        .parts
        .get("xl/styles.xml")
        .map(|bytes| std::str::from_utf8(bytes))
        .transpose()?
    else {
        return Ok(differences);
    };
    let sheets: BTreeSet<&str> = structural
        .iter()
        .filter(|operation| {
            operation.kind == OperationKind::InsertRows
                && operation.whole()
                && operation.style_from.is_some()
        })
        .map(|operation| operation.sheet.as_str())
        .collect();
    if sheets.is_empty() {
        return Ok(differences);
    }
    let styles = StyleFormats::new(styles_text)?;
    let mut rests: BTreeMap<usize, String> = BTreeMap::new();
    for name in sheets {
        let Some(part) = book
            .sheets
            .iter()
            .find(|sheet| sheet["name"] == name)
            .map(|sheet| string(&sheet["part"]))
            .transpose()?
        else {
            continue;
        };
        let text = std::str::from_utf8(&book.parts[part])?;
        let doc = xml(text.as_bytes())?;
        let grid = Grid::read(&doc, text)?;
        let sheet_merges = merges(&doc)?;
        let own: Vec<StructuralOperation> = structural
            .iter()
            .filter(|operation| operation.sheet == name)
            .cloned()
            .collect();
        let format = |column: u32, row: u32| -> Result<usize> {
            Ok(match grid.cell(column, row) {
                Some(cell) => cell.attribute("s").unwrap_or("0").parse()?,
                None => shown_format(&doc, grid.rows.get(&row).copied(), column),
            })
        };
        // The line drawn between `column` and the one after it in `row`.
        let beside = |column: u32, row: u32| -> Result<SideLine> {
            let left = match column {
                0 => None,
                _ => styles.line_on(format(column, row)?, "right")?,
            };
            Ok(heavier(
                left,
                styles.line_on(format(column + 1, row)?, "left")?,
            ))
        };
        // The merges within the rows `from..=to` that lie over `row`: their
        // columns, and their rows counted from it. A merge reaching past
        // the style rows is not one the inserted rows are given.
        let merged = |row: u32, (from, to): (u32, u32)| -> BTreeSet<((u32, u32), (i64, i64))> {
            sheet_merges
                .iter()
                .filter(|((_, rows), _)| {
                    (rows.0..=rows.1).contains(&row) && from <= rows.0 && rows.1 <= to
                })
                .map(|((columns, rows), _)| {
                    (
                        *columns,
                        (
                            i64::from(rows.0) - i64::from(row),
                            i64::from(rows.1) - i64::from(row),
                        ),
                    )
                })
                .collect()
        };
        let widest = |row: u32| -> u32 {
            grid.rows
                .get(&row)
                .into_iter()
                .flat_map(|row| row.children().filter(|n| n.has_tag_name((NS, "c"))))
                .filter_map(|cell| cell.attribute("r").and_then(|r| coordinate(r).ok()))
                .map(|(column, _)| column)
                .max()
                .unwrap_or(0)
        };
        for operation in &own {
            let (Some(first), true) = (
                operation.style_from,
                operation.kind == OperationKind::InsertRows && operation.whole(),
            ) else {
                continue;
            };
            for offset in 0..operation.count {
                // A row deleted since is no longer there to compare.
                let Some(row) = inserted_line(name, &operation.id, offset, structural, true) else {
                    continue;
                };
                let Some(like) =
                    transform_index(first + offset % operation.style_rows.max(1), &own, true)
                else {
                    continue;
                };
                let width = widest(row).max(widest(like));
                let mut formats = Vec::new();
                let mut lines = Vec::new();
                for column in 0..=width {
                    if beside(column, row)? != beside(column, like)? {
                        // The line belongs to the column it closes, or to
                        // the first one on its left side.
                        lines.push(column.max(1));
                    }
                    if column == 0 {
                        continue;
                    }
                    let mut rest = |format: usize| -> Result<String> {
                        if let Some(rest) = rests.get(&format) {
                            return Ok(rest.clone());
                        }
                        let rest = styles.fill_and_rest(format)?.1;
                        rests.insert(format, rest.clone());
                        Ok(rest)
                    };
                    let (one, other) = (format(column, row)?, format(column, like)?);
                    if one != other && rest(one)? != rest(other)? {
                        formats.push(column);
                    }
                }
                lines.dedup();
                // The group of style rows the row is one of, around it and
                // around the row it is like.
                let size = operation.style_rows.max(1);
                let within = offset % size;
                let group = |row: u32| (row.saturating_sub(within), row + (size - 1 - within));
                let merges_differ =
                    operation.merges && merged(row, group(row)) != merged(like, group(like));
                if formats.is_empty() && lines.is_empty() && !merges_differ {
                    continue;
                }
                let mut differs = serde_json::Map::new();
                if !formats.is_empty() {
                    differs.insert("format".into(), json!(column_runs(&formats)?));
                }
                if !lines.is_empty() {
                    differs.insert("lines".into(), json!(column_runs(&lines)?));
                }
                if merges_differ {
                    differs.insert("merges".into(), json!(true));
                }
                differences.push(json!({
                    "kind": "inserted_row_unlike",
                    "sheet": name,
                    "row": row,
                    "like_row": like,
                    "differs": differs,
                }));
            }
            if let Some(difference) = bottom_line_left_above(
                name, operation, structural, &own, &styles, &format, &widest,
            )? {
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
    styles: &StyleFormats<'_>,
    format: &impl Fn(u32, u32) -> Result<usize>,
    widest: &impl Fn(u32) -> u32,
) -> Result<Option<Value>> {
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
            styles.line_on(format(column, row)?, "bottom")?,
            styles.line_on(format(column, row + 1)?, "top")?,
        ))
    };
    let weight = |line: &SideLine| line.as_ref().map_or(0, |(style, _)| line_weight(style));
    let mut columns = Vec::new();
    for column in 1..=widest(above).max(widest(bottom)) {
        let edge = weight(&between(column, above)?);
        if edge > weight(&between(column, bottom)?)
            && edge > weight(&between(column, above - 1)?)
            && styles.fill_and_rest(format(column, above)?)?.1
                == styles.fill_and_rest(format(column, like)?)?.1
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

/// Format operations that keep a table's bottom edge at its bottom when rows
/// are inserted right below its last record and take that record's format.
/// Excel's Insert copies the record whole, so the heavier line under it ends
/// up both inside the table and under the new rows; the record's inner line
/// goes in its place. A column is left as Excel leaves it unless the lines
/// between the records above agree, so that the line under the last record
/// is one the table draws only there. Each operation comes with the index of
/// the last row operation of the rows it follows, so it is applied in turn
/// with the format operations recorded around it; its range is in the cells
/// every operation leaves.
pub(super) fn moved_edges(
    book: &Workbook,
    structural: &[StructuralOperation],
) -> Result<Vec<(usize, FormatOperation)>> {
    let mut moved = Vec::new();
    let Some(styles_text) = book
        .parts
        .get("xl/styles.xml")
        .map(|bytes| std::str::from_utf8(bytes))
        .transpose()?
    else {
        return Ok(moved);
    };
    let sheets: BTreeSet<&str> = structural
        .iter()
        .filter(|operation| {
            operation.kind == OperationKind::InsertRows
                && operation.whole()
                && operation.style_from.is_some()
        })
        .map(|operation| operation.sheet.as_str())
        .collect();
    if sheets.is_empty() {
        return Ok(moved);
    }
    let styles = StyleFormats::new(styles_text)?;
    for name in sheets {
        let Some(part) = book
            .sheets
            .iter()
            .find(|sheet| sheet["name"] == name)
            .map(|sheet| string(&sheet["part"]))
            .transpose()?
        else {
            continue;
        };
        let text = std::str::from_utf8(&book.parts[part])?;
        let doc = xml(text.as_bytes())?;
        let grid = Grid::read(&doc, text)?;
        let sheet_merges = merges(&doc)?;
        let own: Vec<StructuralOperation> = structural
            .iter()
            .filter(|operation| operation.sheet == name)
            .cloned()
            .collect();
        // Every inserted row in the cells every operation leaves: the
        // original row it takes its format from, and the operation's index.
        let mut inserted: BTreeMap<u32, (Option<u32>, usize)> = BTreeMap::new();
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
                inserted.insert(row, (template, index));
            }
        }
        let format = |column: u32, row: u32| -> Result<usize> {
            Ok(match grid.cell(column, row) {
                Some(cell) => cell.attribute("s").unwrap_or("0").parse()?,
                None => shown_format(&doc, grid.rows.get(&row).copied(), column),
            })
        };
        // The line drawn between rows `above` and `above + 1` in `column`.
        let between = |column: u32, above: u32| -> Result<SideLine> {
            Ok(heavier(
                styles.line_on(format(column, above)?, "bottom")?,
                styles.line_on(format(column, above + 1)?, "top")?,
            ))
        };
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
            // The record before the style rows, and the one before that,
            // show the line between records.
            if first < size + 2 || !done.insert(last) {
                continue;
            }
            let Some(placed) = transform_index(last, &own, true) else {
                continue;
            };
            let run: Vec<(u32, Option<u32>, usize)> = (placed + 1..)
                .map_while(|row| inserted.get(&row).map(|&(t, i)| (row, t, i)))
                .collect();
            let Some(&(_, Some(bottom_template), _)) = run.last() else {
                continue;
            };
            if bottom_template != last {
                continue;
            }
            let after = run.iter().map(|&(_, _, index)| index).max().unwrap_or(0);
            // The rows that draw the record's bottom line inside the table.
            let rows: Vec<u32> = std::iter::once(placed)
                .chain(
                    run[..run.len() - 1]
                        .iter()
                        .filter(|&&(_, template, _)| template == Some(last))
                        .map(|&(row, _, _)| row),
                )
                .collect();
            let widest = [first - size - 1, first - size, first - 1, first, last]
                .iter()
                .filter_map(|row| grid.rows.get(row))
                .flat_map(|row| row.children().filter(|n| n.has_tag_name((NS, "c"))))
                .filter_map(|cell| cell.attribute("r").and_then(|r| coordinate(r).ok()))
                .map(|(column, _)| column)
                .max()
                .unwrap_or(0);
            // The inner line each column takes in place of its edge.
            let mut lines: Vec<(u32, Option<Line>)> = Vec::new();
            for column in 1..=widest {
                let edge = styles.line_on(format(column, last)?, "bottom")?;
                let inner = between(column, first - 1)?;
                let weight = |line: &SideLine| line.as_ref().map_or(0, |(s, _)| line_weight(s));
                // A merge down the rows read draws no line between them.
                if weight(&edge) <= weight(&inner)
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
                let (Some(line), Some(placed_column)) =
                    (as_line(&inner), transform_index(column, &own, false))
                else {
                    continue;
                };
                lines.push((placed_column, line));
            }
            lines.sort_by_key(|(column, _)| *column);
            let mut spans: Vec<((u32, u32), Option<Line>)> = Vec::new();
            for (column, line) in lines {
                match spans.last_mut() {
                    Some((columns, drawn)) if columns.1 + 1 == column && *drawn == line => {
                        columns.1 = column;
                    }
                    _ => spans.push(((column, column), line)),
                }
            }
            for row in rows {
                for ((start, end), line) in &spans {
                    let (style, color) = line.clone().unwrap_or_else(|| ("none".to_owned(), None));
                    moved.push((
                        after,
                        FormatOperation {
                            id: format!("{}-edge", operation.id),
                            sheet: name.to_owned(),
                            range: format!(
                                "{}{row}:{}{row}",
                                column_name(*start)?,
                                column_name(*end)?
                            ),
                            from: None,
                            alignment: Alignment::default(),
                            look: CellLook::default(),
                            borders: vec![BorderLine {
                                edges: "bottom".into(),
                                style,
                                color,
                            }],
                            row_height: None,
                            column_width: None,
                            merge: None,
                            copy_to: None,
                            preceding: structural.len(),
                        },
                    ));
                }
            }
        }
    }
    Ok(moved)
}

/// The fewest rows of a table whose fills alternate for it to be striped.
const STRIPED_ROWS: u32 = 4;

/// Whether two rows next to each other alternate, given each row's fills and
/// the rest of its formats by column: their fills differ, and most of the
/// cells whose fills differ are alike but for them. A heading row differs
/// from a record in its font and alignment as well; a record may hold a
/// cell of a font of its own, as a remark in red.
fn alternate(one: &(Vec<String>, Vec<String>), other: &(Vec<String>, Vec<String>)) -> bool {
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

/// Format operations that keep a table's stripes alternating when rows are
/// inserted into it or deleted from it. A table striped by fills has rows
/// alike but for their fills (and lines), which alternate between two;
/// Excel's Insert gives a new row the fill of its style row and a Delete
/// takes a row's fill away with it, so two rows of one fill meet. Each row
/// of the table as the operations leave it takes the fill its place in the
/// alternation calls for, in the columns of its cells. Each operation comes
/// with the index of the last row operation of its sheet, so it is applied
/// in turn with the format operations recorded around it; its range is in
/// the cells every operation leaves.
pub(super) fn restriped(
    book: &Workbook,
    structural: &[StructuralOperation],
) -> Result<Vec<(usize, FormatOperation)>> {
    let mut restriped = Vec::new();
    let Some(styles_text) = book
        .parts
        .get("xl/styles.xml")
        .map(|bytes| std::str::from_utf8(bytes))
        .transpose()?
    else {
        return Ok(restriped);
    };
    let row_changes = |operation: &StructuralOperation| {
        operation.whole()
            && (operation.kind == OperationKind::DeleteRows
                || (operation.kind == OperationKind::InsertRows && operation.style_from.is_some()))
    };
    let sheets: BTreeSet<&str> = structural
        .iter()
        .filter(|operation| row_changes(operation))
        .map(|operation| operation.sheet.as_str())
        .collect();
    if sheets.is_empty() {
        return Ok(restriped);
    }
    let styles = StyleFormats::new(styles_text)?;
    for name in sheets {
        let Some(part) = book
            .sheets
            .iter()
            .find(|sheet| sheet["name"] == name)
            .map(|sheet| string(&sheet["part"]))
            .transpose()?
        else {
            continue;
        };
        let text = std::str::from_utf8(&book.parts[part])?;
        let doc = xml(text.as_bytes())?;
        let grid = Grid::read(&doc, text)?;
        let own: Vec<StructuralOperation> = structural
            .iter()
            .filter(|operation| operation.sheet == name)
            .cloned()
            .collect();
        let Some(after) = structural
            .iter()
            .rposition(|operation| operation.sheet == name && row_changes(operation))
        else {
            continue;
        };
        // Every inserted row in the cells every operation leaves, with the
        // original row it takes its format from.
        let mut inserted: BTreeMap<u32, Option<u32>> = BTreeMap::new();
        for operation in &own {
            if operation.kind != OperationKind::InsertRows || !operation.whole() {
                continue;
            }
            for offset in 0..operation.count {
                let Some(row) = inserted_line(name, &operation.id, offset, structural, true) else {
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
        for &row in grid.rows.keys() {
            if transform_index(row, &own, true).is_none() {
                seeds.extend([row.saturating_sub(1), row + 1]);
            }
        }
        seeds.remove(&0);
        let format = |column: u32, row: u32| -> Result<usize> {
            Ok(match grid.cell(column, row) {
                Some(cell) => cell.attribute("s").unwrap_or("0").parse()?,
                None => shown_format(&doc, grid.rows.get(&row).copied(), column),
            })
        };
        let mut done: BTreeSet<u32> = BTreeSet::new();
        for seed in seeds {
            if done.contains(&seed) || transform_index(seed, &own, true).is_none() {
                continue;
            }
            let columns: Vec<u32> = grid
                .rows
                .get(&seed)
                .into_iter()
                .flat_map(|row| row.children().filter(|n| n.has_tag_name((NS, "c"))))
                .filter_map(|cell| cell.attribute("r").and_then(|r| coordinate(r).ok()))
                .map(|(column, _)| column)
                .collect();
            if columns.is_empty() {
                continue;
            }
            // Each row's fills across the columns, and the rest of its formats.
            let mut looks: BTreeMap<u32, (Vec<String>, Vec<String>)> = BTreeMap::new();
            let mut look = |row: u32| -> Result<(Vec<String>, Vec<String>)> {
                if let Some(found) = looks.get(&row) {
                    return Ok(found.clone());
                }
                let mut fills = vec![];
                let mut rests = vec![];
                for &column in &columns {
                    let (fill, rest) = styles.fill_and_rest(format(column, row)?)?;
                    fills.push(fill);
                    rests.push(rest);
                }
                looks.insert(row, (fills.clone(), rests.clone()));
                Ok((fills, rests))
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
            if last + 1 - first < STRIPED_ROWS {
                continue;
            }
            let pattern = [look(first)?.0, look(first + 1)?.0];
            // The original rows of the table where the operations leave them.
            let mut placed: BTreeMap<u32, u32> = BTreeMap::new();
            for row in first..=last {
                if let Some(at) = transform_index(row, &own, true) {
                    placed.insert(at, row);
                }
            }
            let Some(&top) = placed.keys().next() else {
                continue;
            };
            let in_table = |row: u32| matches!(inserted.get(&row), Some(Some(t)) if (first..=last).contains(t));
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
                if look(held)?.0 != *wanted {
                    changed.push((row, wanted));
                }
                row += 1;
            }
            for (row, fills) in changed {
                let mut spans: Vec<((u32, u32), &String)> = vec![];
                for (index, (&column, fill)) in columns.iter().zip(fills).enumerate() {
                    // The columns striped: the others keep their fills.
                    if pattern[0][index] == pattern[1][index] {
                        continue;
                    }
                    let Some(column) = transform_index(column, &own, false) else {
                        continue;
                    };
                    match spans.last_mut() {
                        Some((range, held)) if range.1 + 1 == column && *held == fill => {
                            range.1 = column;
                        }
                        _ => spans.push(((column, column), fill)),
                    }
                }
                for ((start, end), fill) in spans {
                    restriped.push((
                        after,
                        FormatOperation {
                            id: format!("stripes-{name}-{row}"),
                            sheet: name.to_owned(),
                            range: format!(
                                "{}{row}:{}{row}",
                                column_name(start)?,
                                column_name(end)?
                            ),
                            from: None,
                            alignment: Alignment::default(),
                            look: CellLook {
                                fill_of: Some(fill.clone()),
                                ..CellLook::default()
                            },
                            borders: vec![],
                            row_height: None,
                            column_width: None,
                            merge: None,
                            copy_to: None,
                            preceding: structural.len(),
                        },
                    ));
                }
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
            merges: false,
            vba_unchanged: false,
            band: None,
        }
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
        assert_eq!(as_line(&with(&[("auto", "1")])), line("thin"));
        assert_eq!(as_line(&with(&[("indexed", "64")])), line("thin"));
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
        let Reach { cells, sized, .. } = reach(area, &operations, 1, "S", None).unwrap();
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
        assert_eq!(
            sized,
            [
                Area::parse("A2:B2").unwrap(),
                Area {
                    columns: None,
                    rows: Some((4, 5)),
                }
            ]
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
            let Reach { cells, sized, .. } = reach(area, &[operation], 0, "S", None).unwrap();
            let around = ["A2:B3", "A6:B7"].map(|range| Area::parse(range).unwrap());
            assert_eq!(cells, around);
            assert_eq!(sized, around);
        }
        // Two style rows in turn, one of them formatted.
        let mixed = StructuralOperation {
            style_rows: 2,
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
        let result = painted(&text, |p| copy_formats(p, &operation, "D5", &[], &shared)).unwrap();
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

    #[test]
    fn copying_formats_through_part_of_a_merge_is_refused() {
        let text = worksheet(concat!(
            r#"<sheetData/><mergeCells count="2"><mergeCell ref="A1:B1"/>"#,
            r#"<mergeCell ref="E6:F6"/></mergeCells>"#
        ));
        let parts = BTreeMap::new();
        let shared = SharedStrings::new(&parts);
        let refusal = |range: &str, to: &str, later: &[&StructuralOperation]| {
            let operation = FormatOperation {
                copy_to: Some(to.into()),
                ..format_operation(range)
            };
            painted(&text, |p| copy_formats(p, &operation, to, later, &shared))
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
        let message = refusal("A3:A3", "H1", &[&delete]);
        assert!(
            message.contains("deleted by a later operation"),
            "{message}"
        );
        let insert = structural(OperationKind::InsertRows, 3, 1);
        let message = refusal("A2:A3", "H1", &[&insert]);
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
        let result = painted(&text, |p| p.face_neighbors(((2, 2), (2, 2)), &mut formats)).unwrap();
        let cells = cell_styles(&result);
        let above: usize = cells["B1"].parse().unwrap();
        assert_ne!(above, 4);
        assert_eq!(formats.line_on(above, "bottom").unwrap(), None);
        // B2 draws no bottom, left or right: B3's top and A2's right stay;
        // C2 draws its right side, which does not face B2.
        for (cell, style) in [("A2", "6"), ("B2", "7"), ("C2", "6"), ("B3", "7")] {
            assert_eq!(cells[cell], style, "{cell}");
        }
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
        let parts = apply_formats(&path, &[], &[operation]).unwrap();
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
        assert!(apply_formats(&path, &[], &[]).unwrap().is_empty());
        let fitted = FormatOperation {
            row_height: Some(None),
            ..format_operation("A1")
        };
        assert!(apply_formats(&path, &[], &[fitted]).unwrap().is_empty());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let bold = FormatOperation {
            look: CellLook {
                bold: Some(true),
                ..CellLook::default()
            },
            ..format_operation("A1")
        };
        let message = apply_formats(&path, &[], &[bold]).unwrap_err().to_string();
        assert!(message.contains("no styles part"), "{message}");
        let elsewhere = FormatOperation {
            sheet: "T".into(),
            column_width: Some(3.0),
            ..format_operation("A1")
        };
        let message = apply_formats(&path, &[], &[elsewhere])
            .unwrap_err()
            .to_string();
        assert!(message.contains("format sheet T is missing"), "{message}");
    }

    /// An inserted row is reported where its font differs from its style
    /// row's, or the line between two of its cells does; a fill, as a
    /// table's stripe, is not.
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
        let unlike = book(r#"<c r="A3" s="2"/><c r="B3" s="1"/><c r="C3" s="6"/>"#);
        assert_eq!(
            inserted_row_differences(&unlike, &operations).unwrap(),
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
            inserted_row_differences(&striped, &operations)
                .unwrap()
                .is_empty()
        );
        // Rows inserted without a style row are not compared.
        let plain = [structural(OperationKind::InsertRows, 3, 1)];
        assert!(
            inserted_row_differences(&unlike, &plain)
                .unwrap()
                .is_empty()
        );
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
        let ranges = |book: &Workbook| -> Vec<(usize, String, Vec<BorderLine>, usize)> {
            moved_edges(book, &operations)
                .unwrap()
                .into_iter()
                .map(|(after, operation)| {
                    (
                        after,
                        operation.range,
                        operation.borders,
                        operation.preceding,
                    )
                })
                .collect()
        };
        let thin = vec![BorderLine {
            edges: "bottom".into(),
            style: "thin".into(),
            color: None,
        }];
        assert_eq!(
            ranges(&book(r#"<c r="B2" s="4"/>"#)),
            [(0, "A4:B4".to_owned(), thin.clone(), 1)]
        );
        // Column B draws no line between rows 2 and 3: it is left as is.
        assert_eq!(
            ranges(&book(r#"<c r="B2"/>"#)),
            [(0, "A4:A4".to_owned(), thin, 1)]
        );
        // Rows inserted like a record above the last move no edge.
        assert!(
            moved_edges(&book(r#"<c r="B2" s="4"/>"#), &[rows_like(5, 1, 3)])
                .unwrap()
                .is_empty()
        );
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
        let operations: Vec<(usize, String, Option<String>)> = restriped(&book(6), &delete)
            .unwrap()
            .into_iter()
            .map(|(after, operation)| (after, operation.range, operation.look.fill_of))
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
                (0, "A3:B3".to_owned(), Some(red.clone())),
                (0, "A4:B4".to_owned(), Some(blue)),
                (0, "A5:B5".to_owned(), Some(red)),
            ]
        );
        // Three rows alternating are too few to be a striped table.
        let delete = [structural(OperationKind::DeleteRows, 2, 1)];
        assert!(restriped(&book(3), &delete).unwrap().is_empty());
    }
}
