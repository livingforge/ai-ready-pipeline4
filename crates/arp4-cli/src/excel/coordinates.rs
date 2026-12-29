use super::*;

pub(super) fn moved_column(column: u32, from: u32, count: u32, to: u32) -> u32 {
    if (from..from + count).contains(&column) {
        return to + column - from;
    }
    if to < from && (to..from).contains(&column) {
        return column + count;
    }
    if to > from && (from + count..to + count).contains(&column) {
        return column - count;
    }
    column
}

pub fn coordinate(address: &str) -> Result<(u32, u32)> {
    let (column, row) = cell_coordinate(address)?;
    ensure!(
        (1..=1048576).contains(&row),
        "Excel coordinate outside bounds"
    );
    Ok((column, row))
}

/// The column and row of the cell `address` as an extraction names its
/// cells: [`coordinate`] without the bound on rows, which the sheet of a text
/// original or an HTML page passes.
pub fn cell_coordinate(address: &str) -> Result<(u32, u32)> {
    let split = address
        .find(|c: char| c.is_ascii_digit())
        .context("invalid Excel coordinate")?;
    let (letters, row) = address.split_at(split);
    ensure!(
        !letters.is_empty() && !row.starts_with('0'),
        "invalid Excel coordinate"
    );
    let mut column = 0u32;
    for b in letters.bytes() {
        ensure!(b.is_ascii_uppercase(), "invalid Excel column");
        column = column
            .checked_mul(26)
            .and_then(|c| c.checked_add(u32::from(b - b'A' + 1)))
            .context("Excel column overflow")?;
    }
    let row: u32 = row.parse()?;
    ensure!(
        (1..=16384).contains(&column),
        "Excel coordinate outside bounds"
    );
    Ok((column, row))
}
/// Ranges indexed for per-cell lookups: sorted by first row, with the furthest
/// last row reached up to each one, so a lookup stops once every earlier range
/// ends above the cell instead of scanning all ranges for every cell.
pub(super) struct AreaIndex<T> {
    areas: Vec<IndexedArea<T>>,
    reach: Vec<u32>,
}

/// First and last row or column, inclusive.
type Span = (u32, u32);

pub(super) struct IndexedArea<T> {
    pub(super) rows: Span,
    pub(super) columns: Span,
    /// Position in the sheet's list, so the first listed range wins.
    pub(super) order: usize,
    pub(super) value: T,
}

impl<T: Copy> AreaIndex<T> {
    /// Indexes `(rows, columns, value)` in the order the sheet lists them.
    pub(super) fn new(areas: Vec<(Span, Span, T)>) -> Self {
        let mut areas: Vec<_> = areas
            .into_iter()
            .enumerate()
            .map(|(order, (rows, columns, value))| IndexedArea {
                rows,
                columns,
                order,
                value,
            })
            .collect();
        areas.sort_by_key(|area| area.rows.0);
        let reach = areas
            .iter()
            .scan(0, |reach, area| {
                *reach = area.rows.1.max(*reach);
                Some(*reach)
            })
            .collect();
        Self { areas, reach }
    }

    pub(super) fn containing(
        &self,
        column: u32,
        row: u32,
    ) -> impl Iterator<Item = &IndexedArea<T>> {
        let end = self.areas.partition_point(|area| area.rows.0 <= row);
        (0..end)
            .rev()
            .take_while(move |&i| self.reach[i] >= row)
            .map(move |i| &self.areas[i])
            .filter(move |area| {
                row <= area.rows.1 && (area.columns.0..=area.columns.1).contains(&column)
            })
    }
}

/// A sheet's merged ranges, parsed once for the cells checked against them.
pub struct Merges<'a>(AreaIndex<&'a str>);

impl<'a> Merges<'a> {
    pub fn new(merges: &'a Value) -> Result<Self> {
        let mut areas = vec![];
        for merge in array(merges)? {
            let merge = string(merge)?;
            let (a, b) = merge.split_once(':').context("invalid merge")?;
            let (c1, r1) = coordinate(a)?;
            let (c2, r2) = coordinate(b)?;
            areas.push(((r1, r2), (c1, c2), merge));
        }
        Ok(Self(AreaIndex::new(areas)))
    }

    /// The merged range that hides `address`: one containing it without it being its
    /// top-left cell. Excel shows only the top-left value, so such cells are never written.
    pub fn hiding(&self, address: &str) -> Result<Option<&'a str>> {
        let (column, row) = coordinate(address)?;
        Ok(self.hiding_at(column, row))
    }

    /// [`Merges::hiding`] the cell at `column` and `row`.
    pub fn hiding_at(&self, column: u32, row: u32) -> Option<&'a str> {
        self.0
            .containing(column, row)
            .filter(|merge| (column, row) != (merge.columns.0, merge.rows.0))
            .min_by_key(|merge| merge.order)
            .map(|merge| merge.value)
    }

    /// Rejects writing `address` of `sheet` when one of the merges hides it.
    pub fn ensure_not_hidden(&self, sheet: &str, address: &str) -> Result<()> {
        let (column, row) = coordinate(address)?;
        self.ensure_not_hidden_at(sheet, (column, row))
    }

    /// [`Merges::ensure_not_hidden`] for the cell at a (column, row) point.
    pub fn ensure_not_hidden_at(&self, sheet: &str, (column, row): (u32, u32)) -> Result<()> {
        if let Some(merge) = self.hiding_at(column, row) {
            let address = format!("{}{row}", column_name(column)?);
            bail!(
                "{sheet}!{address} is hidden by merged range {merge}: Excel shows only the top-left cell of a merge, so write the value there or add the row or column outside the merge"
            );
        }
        Ok(())
    }
}

/// A sheet's computed ranges (see the extraction's `computed`), parsed once for
/// the cells checked against them. Excel overwrites values written there.
pub struct ComputedRanges<'a> {
    sheet: &'a Value,
    index: AreaIndex<(&'a str, &'a str)>,
}

impl<'a> ComputedRanges<'a> {
    pub fn new(sheet: &'a Value) -> Result<Self> {
        let mut areas = vec![];
        for computed in sheet["computed"].as_array().into_iter().flatten() {
            let range = string(&computed["range"])?;
            let area = Area::parse(range)?;
            areas.push((
                area.rows.unwrap_or((1, u32::MAX)),
                area.columns.unwrap_or((1, u32::MAX)),
                (string(&computed["kind"])?, range),
            ));
        }
        Ok(Self {
            sheet,
            index: AreaIndex::new(areas),
        })
    }

    /// The computed range holding `address`, as its kind and range.
    pub fn find(&self, address: &str) -> Result<Option<(&'a str, &'a str)>> {
        let (column, row) = coordinate(address)?;
        Ok(self
            .index
            .containing(column, row)
            .min_by_key(|computed| computed.order)
            .map(|computed| computed.value))
    }

    /// Rejects writing `address` when Excel fills it from a computed range.
    pub fn ensure_not_computed(&self, address: &str) -> Result<()> {
        if let Some((kind, range)) = self.find(address)? {
            let source = match kind {
                "array" => "an array formula or spill",
                "data_table" => "a What-If data table",
                _ => "a pivot table",
            };
            bail!(
                "{}!{address} is filled by {source} over {range}, which Excel recalculates over any value written there; change its source instead",
                string(&self.sheet["name"])?
            );
        }
        Ok(())
    }
}

/// The ranges of a sheet one formula fills (array formulas with their
/// spills, What-If data tables), where operations leave them, parsed once for
/// the cells looked up in them.
pub struct FilledRanges {
    /// The kind of each and the range as it is now.
    ranges: Vec<(&'static str, String)>,
    index: AreaIndex<usize>,
}

impl FilledRanges {
    pub fn new(sheet: &Value, operations: &[StructuralOperation]) -> Result<Self> {
        let own = sheet_operations(string(&sheet["name"])?, operations);
        let (mut ranges, mut areas) = (vec![], vec![]);
        for computed in sheet["computed"].as_array().into_iter().flatten() {
            let kind = match string(&computed["kind"])? {
                "array" => "an array formula or its spill",
                "data_table" => "a What-If data table",
                _ => continue,
            };
            let area = Area::parse(string(&computed["range"])?)?;
            let met = operations_meeting(area, &own, kind)?;
            let Some(area) = map_area(area, &met.iter().collect::<Vec<_>>())? else {
                continue;
            };
            areas.push((
                area.rows.unwrap_or((1, u32::MAX)),
                area.columns.unwrap_or((1, u32::MAX)),
                ranges.len(),
            ));
            ranges.push((kind, area.render()?));
        }
        Ok(Self {
            ranges,
            index: AreaIndex::new(areas),
        })
    }

    /// Whether the sheet has none.
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// What fills the cell at (`column`, `row`), and the range it fills.
    pub fn at(&self, (column, row): (u32, u32)) -> Option<(&'static str, &str)> {
        let found = self.index.containing(column, row).next()?;
        let (kind, range) = &self.ranges[found.value];
        Some((kind, range))
    }
}

/// The sheet's merged ranges as the written workbook keeps them after
/// `operations`: an insertion inside a merge grows it, like Excel, and an
/// insertion copying the merges of its style rows makes them again.
pub fn merges_after(sheet: &Value, operations: &[StructuralOperation]) -> Result<Value> {
    let own = sheet_operations(string(&sheet["name"])?, operations);
    if own.iter().any(|operation| operation.merges) {
        let mut state = MergeState::new(sheet)?;
        for operation in own {
            state.apply(operation)?;
        }
        return state.visible();
    }
    let mut merges = vec![];
    for merge in array(&sheet["merges"])? {
        if let Some(mapped) = map_merge(Area::parse(string(merge)?)?, &own)? {
            merges.push(json!(mapped.render()?));
        }
    }
    Ok(Value::Array(merges))
}

/// The ranges the cells of `range` take after `operations`, those of its
/// sheet: rows and columns inserted inside belong to it, those deleted leave
/// it. None when all its cells are deleted; several when cells shifted within
/// a band split it.
pub fn range_after(range: &str, operations: &[&StructuralOperation]) -> Result<Vec<String>> {
    map_format_area(Area::parse(range)?, operations, false)?
        .iter()
        .map(Area::render)
        .collect()
}

/// The recorded operations that read or replace the format of cells as they
/// are written, by the cells: a row or column inserted takes the format of the
/// one it is like, a copy that of its source, and a copy replaces the format
/// of its destination. Fonts are written before all of them, whatever order
/// they were recorded in, so one given now would reach the copies too, or be
/// replaced. Made once for the cells looked up.
pub struct FormatUses<'a> {
    map: CoordinateMap<'a>,
    /// By sheet, with whether the operation is an insertion.
    sheets: foldhash::HashMap<&'a str, AreaIndex<(&'a str, bool)>>,
    /// The first insertion like each original row, on the sheets where cells
    /// stay on their rows: many rows are inserted one after another.
    rows: foldhash::HashMap<(&'a str, u32), &'a str>,
}

impl<'a> FormatUses<'a> {
    pub fn new(
        structural: &'a [StructuralOperation],
        formats: &'a [FormatOperation],
    ) -> Result<Self> {
        let mut by_sheet: foldhash::HashMap<&str, Vec<(usize, &StructuralOperation)>> =
            Default::default();
        for (index, operation) in structural.iter().enumerate() {
            by_sheet
                .entry(&operation.sheet)
                .or_default()
                .push((index, operation));
        }
        let mut like_rows: foldhash::HashMap<(&str, u32), &str> = Default::default();
        // Each range with the operations of its sheet before it applied.
        let mut used: Vec<(&str, usize, Area, (&str, bool))> = vec![];
        for (sheet, own) in &by_sheet {
            let shifted = own.iter().any(|(_, operation)| !operation.whole());
            for (index, operation) in own.iter().filter(|(_, operation)| operation.insertion()) {
                let by = (operation.id.as_str(), true);
                let rows = operation.row_operation();
                if rows && operation.whole() {
                    if let Some(from) = operation.style_from {
                        let taken = operation.style_rows.max(1).min(operation.count);
                        for row in from..from + taken {
                            if !shifted {
                                like_rows.entry((*sheet, row)).or_insert(by.0);
                                continue;
                            }
                            // The cells on the row then, from whatever row.
                            let before = &structural[..*index];
                            if let Some(row) = line_position(sheet, row, before, true) {
                                let area = Area {
                                    columns: None,
                                    rows: Some((row, row)),
                                };
                                used.push((sheet, *index, area, by));
                            }
                        }
                    }
                } else if operation.at > 1 {
                    let line = Some((operation.at - 1, operation.at - 1));
                    let area = if rows {
                        Area {
                            columns: operation.band,
                            rows: line,
                        }
                    } else {
                        Area {
                            columns: line,
                            rows: operation.band,
                        }
                    };
                    used.push((sheet, *index, area, by));
                }
            }
        }
        for format in formats {
            let by = (format.id.as_str(), false);
            let range = Area::parse(&format.range)?;
            let mut push = |area| used.push((&format.sheet, format.preceding, area, by));
            if let Some(to) = &format.copy_to {
                push(range);
                for piece in pasted_pieces(range, Area::parse(to)?, &[])? {
                    push(Area {
                        columns: Some(piece.columns),
                        rows: Some(piece.rows),
                    });
                }
            } else if let Some(from) = &format.from {
                push(range);
                push(Area::parse(from)?);
            }
        }
        let mut areas: foldhash::HashMap<&str, Vec<_>> = Default::default();
        for (sheet, preceding, area, by) in used {
            let own = by_sheet.get(sheet).map_or(&[][..], Vec::as_slice);
            let later: Vec<&StructuralOperation> = own
                [own.partition_point(|(index, _)| *index < preceding)..]
                .iter()
                .map(|(_, operation)| *operation)
                .collect();
            for area in map_format_area(area, &later, false)? {
                areas.entry(sheet).or_default().push((
                    area.rows.unwrap_or((1, u32::MAX)),
                    area.columns.unwrap_or((1, u32::MAX)),
                    by,
                ));
            }
        }
        Ok(Self {
            map: CoordinateMap::new(structural),
            sheets: areas
                .into_iter()
                .map(|(sheet, areas)| (sheet, AreaIndex::new(areas)))
                .collect(),
            rows: like_rows,
        })
    }

    /// The first operation using the format of the original cell `address` of
    /// `sheet`: any for a font of the whole cell, and a copy for one of a
    /// range of its text, which inserted lines do not take.
    pub fn first(&self, sheet: &str, address: &str, whole: bool) -> Result<Option<&'a str>> {
        if whole && let Some(&operation) = self.rows.get(&(sheet, coordinate(address)?.1)) {
            return Ok(Some(operation));
        }
        let Some(areas) = self.sheets.get(sheet) else {
            return Ok(None);
        };
        let Some((column, row)) = self.map.map_point(sheet, address)? else {
            return Ok(None);
        };
        Ok(areas
            .containing(column, row)
            .filter(|area| whole || !area.value.1)
            .min_by_key(|area| area.order)
            .map(|area| area.value.0))
    }
}

/// The merges insertions copy from their style rows, where `operations`
/// leave them, as A1 ranges.
pub fn copied_merges(sheet: &Value, operations: &[StructuralOperation]) -> Result<Vec<String>> {
    let mut state = MergeState::new(sheet)?;
    for operation in sheet_operations(string(&sheet["name"])?, operations) {
        state.apply(operation)?;
    }
    state.copies()
}

/// Whether two areas share a cell; a missing span is the whole sheet.
pub(super) fn overlap(a: Area, b: Area) -> bool {
    let meet = |x: Option<(u32, u32)>, y: Option<(u32, u32)>| match (x, y) {
        (Some((a1, a2)), Some((b1, b2))) => a1 <= b2 && b1 <= a2,
        _ => true,
    };
    meet(a.rows, b.rows) && meet(a.columns, b.columns)
}

/// Whether an area is one cell, which Excel keeps as no merge.
fn single(area: Area) -> bool {
    area.columns.is_some_and(|(a, b)| a == b) && area.rows.is_some_and(|(a, b)| a == b)
}

/// Whether `operation` shifts cells up or down within a band of columns, so
/// that a row holds cells of other rows of the original.
fn shifts_rows(operation: &StructuralOperation) -> bool {
    operation.row_operation() && !operation.whole()
}

/// The columns of a merge, all for None, and the rows of the original it is on.
type OnRows = (Option<(u32, u32)>, (u32, u32));

/// The merges of the extraction `sheet` by the rows of the original they are
/// on after `operations`, as rows inserted like these take them. None where
/// no cells are shifted up or down within a band: each is on its own rows.
pub(crate) fn merges_on_rows(
    sheet: &Value,
    operations: &[StructuralOperation],
) -> Result<Option<Vec<String>>> {
    let own = sheet_operations(string(&sheet["name"])?, operations);
    if !own.iter().any(|operation| shifts_rows(operation)) {
        return Ok(None);
    }
    let mut state = MergeState::new(sheet)?;
    for operation in own {
        state.apply(operation)?;
    }
    let merges = state.on_rows((1, MAX_ROW))?;
    let ranges = merges.into_iter().flatten().map(|(columns, rows)| {
        let rows = Some(rows);
        Area { columns, rows }.render()
    });
    ranges.collect::<Result<_>>().map(Some)
}

/// Keeps merge coordinates current as structural operations are applied in
/// order. Singleton areas remain internally so each operation is applied to
/// the same ranges as prefix recalculation. An insertion copying the merges
/// of its style rows adds them over each group of rows it inserts.
pub(crate) struct MergeState {
    areas: Vec<Area>,
    /// Which of `areas` an insertion copied from its style rows.
    copied: Vec<bool>,
    /// The merges of the original sheet, which style rows name.
    originals: Vec<Area>,
    /// The operations applied so far.
    done: Vec<StructuralOperation>,
}

impl MergeState {
    pub(crate) fn new(sheet: &Value) -> Result<Self> {
        let areas: Vec<Area> = array(&sheet["merges"])?
            .iter()
            .map(|merge| Area::parse(string(merge)?))
            .collect::<Result<_>>()?;
        Ok(Self {
            copied: vec![false; areas.len()],
            originals: areas.clone(),
            areas,
            done: vec![],
        })
    }

    pub(crate) fn apply(&mut self, operation: &StructuralOperation) -> Result<()> {
        let mut areas = Vec::with_capacity(self.areas.len());
        let mut copied = Vec::with_capacity(self.areas.len());
        for (&area, &copy) in self.areas.iter().zip(&self.copied) {
            if let Some(mapped) = merge_through(area, &[operation])? {
                areas.push(mapped);
                copied.push(copy);
            }
        }
        if operation.merges && operation.kind == OperationKind::InsertRows {
            let from = operation
                .style_from
                .context("merges are copied from style rows")?;
            let height = operation.style_rows.max(1);
            let template = self.on_rows((from, from + height - 1))?.with_context(|| {
                format!(
                    "operation {} copies the merges of rows an earlier operation deletes",
                    operation.id
                )
            })?;
            // The copies lie in the inserted rows, so only a merge reaching
            // them, or a copy made before, can be under one: they are checked
            // against those, in the order of the areas, rather than all. Each
            // group of copies keeps to its own style-row-high band, so a copy
            // meets no copy of an earlier group.
            let inserted = Area {
                columns: None,
                rows: Some((
                    operation.at,
                    operation
                        .at
                        .saturating_add(operation.count.saturating_sub(1)),
                )),
            };
            let nearby: Vec<Area> = areas
                .iter()
                .copied()
                .filter(|&other| !single(other) && overlap(inserted, other))
                .collect();
            let mut group_copies = vec![];
            for group in 0..operation.count / height {
                group_copies.clear();
                for &(columns, (top, bottom)) in &template {
                    let first = operation.at + group * height + (top - from);
                    let area = Area {
                        columns,
                        rows: Some((first, first + (bottom - top))),
                    };
                    if let Some(&other) = nearby
                        .iter()
                        .chain(&group_copies)
                        .find(|&&other| overlap(area, other))
                    {
                        bail!(
                            "operation {} would merge {} over the merged range {}; insert the rows outside that merge",
                            operation.id,
                            area.render()?,
                            other.render()?
                        );
                    }
                    if !single(area) {
                        group_copies.push(area);
                    }
                    areas.push(area);
                    copied.push(true);
                }
            }
        }
        if !operation.unmerged.is_empty() {
            // Rows inserted later take no merge taken apart before.
            let done: Vec<&StructuralOperation> = self.done.iter().collect();
            let mut held = Vec::with_capacity(self.originals.len());
            for &original in &self.originals {
                let gone = match map_area(original, &done)? {
                    Some(area) => {
                        merge_through(area, &[operation])?.is_none()
                            && map_area(area, &[operation])?.is_some()
                    }
                    None => false,
                };
                if !gone {
                    held.push(original);
                }
            }
            self.originals = held;
        }
        self.areas = areas;
        self.copied = copied;
        self.done.push(operation.clone());
        Ok(())
    }

    /// The merges within the `rows` of the original, which rows inserted now
    /// take of them: the columns each is over now, and its rows of the
    /// original. None where an operation before deleted one.
    fn on_rows(&self, rows: (u32, u32)) -> Result<Option<Vec<OnRows>>> {
        let done: Vec<&StructuralOperation> = self.done.iter().collect();
        let within = |(top, bottom): (u32, u32)| rows.0 <= top && bottom <= rows.1;
        let mut merges = vec![];
        if done.iter().any(|operation| shifts_rows(operation)) {
            // A row holds the merges shifted onto it, not all its own.
            for area in self.areas.iter().filter(|area| !single(**area)) {
                let Some((top, bottom)) = area.rows else {
                    continue;
                };
                let of_original = |row| super::original_position(row, &done, true);
                if let (Some(top), Some(bottom)) = (of_original(top), of_original(bottom))
                    && within((top, bottom))
                {
                    merges.push((area.columns, (top, bottom)));
                }
            }
            return Ok(Some(merges));
        }
        for &original in self.originals.iter().filter(|area| !single(**area)) {
            let Some(held) = original.rows.filter(|&held| within(held)) else {
                continue;
            };
            let Some(current) = map_area(original, &done)? else {
                return Ok(None);
            };
            merges.push((current.columns, held));
        }
        Ok(Some(merges))
    }

    pub(crate) fn visible(&self) -> Result<Value> {
        Ok(Value::Array(
            self.areas
                .iter()
                .filter(|area| !single(**area))
                .map(|area| area.render().map(|range| json!(range)))
                .collect::<Result<_>>()?,
        ))
    }

    /// The merges insertions copied, where the operations so far leave them.
    fn copies(&self) -> Result<Vec<String>> {
        self.areas
            .iter()
            .zip(&self.copied)
            .filter(|(area, copy)| **copy && !single(**area))
            .map(|(area, _)| area.render())
            .collect()
    }
}
pub fn column_number(name: &str) -> Result<u32> {
    coordinate(&format!("{name}1")).map(|(column, _)| column)
}
pub fn column_name(mut column: u32) -> Result<String> {
    ensure!((1..=16384).contains(&column), "Excel column outside bounds");
    let mut out = String::new();
    while column > 0 {
        let digit = ((column - 1) % 26) as u8;
        out.push(char::from(b'A' + digit));
        column = (column - 1) / 26;
    }
    Ok(out.chars().rev().collect())
}

/// Where whole rows or columns put the row or column `position`: cells
/// shifted within a band move no row or column.
pub(super) fn transform_index(
    mut position: u32,
    operations: &[StructuralOperation],
    row: bool,
) -> Option<u32> {
    for operation in operations {
        if operation.row_operation() != row || !operation.whole() {
            continue;
        }
        position = shift_index(position, operation)?;
    }
    Some(position)
}

/// The place that gives a cell its format, followed back over the operations
/// of its sheet as writing them gives formats: a cell that moves keeps the
/// one it has, the row's or column's of a cell left out among them, a row
/// inserted has that of its style row, and a column or cell inserted that of
/// the one before it. A row or column of 0 is none, as for a row inserted
/// like no other: the format of the other line is left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FormatPlace {
    pub(super) column: u32,
    pub(super) row: u32,
    /// The original style row that was deleted before the row like it was
    /// inserted: no operation before that reaches it any more.
    deleted: Option<u32>,
}

impl FormatPlace {
    pub(super) fn new((column, row): (u32, u32)) -> Self {
        Self {
            column,
            row,
            deleted: None,
        }
    }

    /// Goes back over the operation `operations[index]` of the sheet.
    pub(super) fn before(&mut self, operations: &[StructuralOperation], index: usize) {
        let operation = &operations[index];
        if !operation.moves_cell(self.column, self.row) {
            return;
        }
        let rows = operation.row_operation();
        let position = if rows {
            &mut self.row
        } else {
            &mut self.column
        };
        let end = operation.at + operation.count;
        *position = match operation.kind {
            // The block moved back to where it was.
            OperationKind::MoveColumns { to } => {
                moved_column(*position, to, operation.count, operation.at)
            }
            _ if *position < operation.at => *position,
            OperationKind::DeleteRows | OperationKind::DeleteColumns => *position + operation.count,
            _ if *position >= end => *position - operation.count,
            _ if rows && operation.whole() => match operation.row_above(&operations[..index]) {
                Some(above) => above,
                None => {
                    let offset = (*position - operation.at) % operation.style_rows.max(1);
                    let like = operation.style_from.map(|from| from + offset);
                    match like.and_then(|row| transform_index(row, &operations[..index], true)) {
                        Some(row) => row,
                        None => {
                            self.deleted = like;
                            0
                        }
                    }
                }
            },
            _ => operation.at - 1,
        };
    }

    /// The place `at` leads to before all of `operations`.
    pub(super) fn of(at: (u32, u32), operations: &[StructuralOperation]) -> (u32, u32) {
        let mut place = Self::new(at);
        for index in (0..operations.len()).rev() {
            place.before(operations, index);
        }
        place.original()
    }

    /// The column and row of the original, once every operation is gone back
    /// over.
    pub(super) fn original(self) -> (u32, u32) {
        (self.column, self.deleted.unwrap_or(self.row))
    }
}

/// Where the row (`rows`) or column `position` of the original of `sheet` is
/// after `operations`; none for one they delete. Only whole rows and columns
/// of its own axis move it: neither a column deleted nor cells shifted within
/// a band do, which a cell of the row or column would show.
pub fn line_position(
    sheet: &str,
    position: u32,
    operations: &[StructuralOperation],
    rows: bool,
) -> Option<u32> {
    line_operations(sheet, operations, rows).try_fold(position, shift_index)
}

/// Where the `offset`-th row or column the operation `insertion` inserts is
/// after `operations`, moved as [`line_position`] moves one; none for one
/// they delete, and when none of them inserts it.
pub fn inserted_line(
    sheet: &str,
    insertion: &str,
    offset: u32,
    operations: &[StructuralOperation],
    rows: bool,
) -> Option<u32> {
    let mut later = line_operations(sheet, operations, rows);
    let operation = later.find(|operation| operation.id == insertion)?;
    if !operation.insertion() || offset >= operation.count {
        return None;
    }
    later.try_fold(operation.at.checked_add(offset)?, shift_index)
}

/// The operations that insert, delete or move whole rows (`rows`) or columns
/// of `sheet`.
fn line_operations<'a>(
    sheet: &str,
    operations: &'a [StructuralOperation],
    rows: bool,
) -> impl DoubleEndedIterator<Item = &'a StructuralOperation> {
    operations.iter().filter(move |operation| {
        operation.sheet == sheet && operation.row_operation() == rows && operation.whole()
    })
}

/// Where one operation puts `position` on its axis; none when it deletes it
/// or pushes it past the sheet's end.
pub(super) fn shift_index(position: u32, operation: &StructuralOperation) -> Option<u32> {
    match operation.kind {
        OperationKind::MoveColumns { to } => {
            Some(moved_column(position, operation.at, operation.count, to))
        }
        OperationKind::InsertRows | OperationKind::InsertColumns => {
            if position >= operation.at {
                position.checked_add(operation.count)
            } else {
                Some(position)
            }
        }
        OperationKind::DeleteRows | OperationKind::DeleteColumns => {
            let end = operation.at.checked_add(operation.count)?;
            if (operation.at..end).contains(&position) {
                None
            } else if position >= end {
                Some(position - operation.count)
            } else {
                Some(position)
            }
        }
    }
}

/// Maps a drawing marker in 1-based row or column `position`. A marker at the
/// very start of its row or column (`boundary`, offset 0) sits on the edge before
/// it, so rows or columns inserted there go after it. Returns the new position
/// and whether the marker's row or column was deleted (its offset then no longer
/// fits and becomes 0).
pub(super) fn map_anchor_index(
    mut position: u32,
    operations: &[StructuralOperation],
    row: bool,
    boundary: bool,
) -> Result<(u32, bool)> {
    let mut deleted = false;
    for operation in operations {
        if operation.row_operation() != row || !operation.whole() {
            continue;
        }
        match operation.kind {
            OperationKind::MoveColumns { to } => {
                position = moved_column(position, operation.at, operation.count, to);
            }
            OperationKind::InsertRows | OperationKind::InsertColumns => {
                let moves = if boundary {
                    position > operation.at
                } else {
                    position >= operation.at
                };
                if moves {
                    position = position
                        .checked_add(operation.count)
                        .context("drawing anchor coordinate overflow")?;
                }
            }
            OperationKind::DeleteRows | OperationKind::DeleteColumns => {
                let end = operation
                    .at
                    .checked_add(operation.count)
                    .context("drawing operation range overflow")?;
                if (operation.at..end).contains(&position) {
                    deleted |= !(boundary && position == operation.at);
                    position = operation.at;
                } else if position >= end {
                    position -= operation.count;
                }
            }
        }
    }
    Ok((position, deleted))
}

pub fn map_coordinate(
    sheet: &str,
    address: &str,
    operations: &[StructuralOperation],
) -> Result<Option<String>> {
    let (column, row) = coordinate(address)?;
    let mut mapped_column = column;
    let mut mapped_row = row;
    for operation in operations
        .iter()
        .filter(|operation| operation.sheet == sheet)
    {
        if !operation.moves_cell(mapped_column, mapped_row) {
            continue;
        }
        let rows = operation.row_operation();
        let position = if rows {
            &mut mapped_row
        } else {
            &mut mapped_column
        };
        *position = match shift_index(*position, operation) {
            Some(mapped) => mapped,
            None if !matches!(
                operation.kind,
                OperationKind::DeleteRows | OperationKind::DeleteColumns
            ) =>
            {
                bail!(if rows {
                    "row coordinate overflow"
                } else {
                    "column coordinate overflow"
                })
            }
            None => return Ok(None),
        };
    }
    Ok(Some(format!(
        "{}{}",
        column_name(mapped_column)?,
        mapped_row
    )))
}

/// [`map_coordinate`] for the many cells of a sheet or a workbook: a row is
/// mapped through the row operations of its sheet and a column through its
/// column operations once, rather than every cell through every operation,
/// which grew with the cells times the pending operations.
pub struct CoordinateMap<'a> {
    operations: &'a [StructuralOperation],
    /// The sheets with cells shifted within a band, found once.
    shifted: foldhash::HashSet<&'a str>,
    /// Each axis's mapped positions, by sheet; none for a deleted one.
    rows: std::cell::RefCell<foldhash::HashMap<String, foldhash::HashMap<u32, Option<u32>>>>,
    columns: std::cell::RefCell<foldhash::HashMap<String, foldhash::HashMap<u32, Option<u32>>>>,
}

impl<'a> CoordinateMap<'a> {
    pub fn new(operations: &'a [StructuralOperation]) -> Self {
        Self {
            operations,
            shifted: operations
                .iter()
                .filter(|operation| !operation.whole())
                .map(|operation| operation.sheet.as_str())
                .collect(),
            rows: Default::default(),
            columns: Default::default(),
        }
    }

    /// Where the cell `address` of `sheet` is after the operations, as
    /// [`map_coordinate`] gives it.
    pub fn map(&self, sheet: &str, address: &str) -> Result<Option<String>> {
        self.map_point(sheet, address)?
            .map(|(column, row)| Ok(format!("{}{}", column_name(column)?, row)))
            .transpose()
    }

    /// [`CoordinateMap::map`] as a (column, row) point.
    pub fn map_point(&self, sheet: &str, address: &str) -> Result<Option<(u32, u32)>> {
        // Cells shifted in a band move by both coordinates, so the axes are
        // not mapped apart.
        if self.shifted.contains(sheet) {
            return map_coordinate(sheet, address, self.operations)?
                .map(|mapped| coordinate(&mapped))
                .transpose();
        }
        self.lines_at(sheet, coordinate(address)?)
    }

    /// Where the `column` and the `row` of `sheet` are after the operations,
    /// whichever cells shifted in a band stand there.
    pub(super) fn lines_at(
        &self,
        sheet: &str,
        (column, row): (u32, u32),
    ) -> Result<Option<(u32, u32)>> {
        let Some(row) = self.axis(sheet, row, true)? else {
            return Ok(None);
        };
        let Some(column) = self.axis(sheet, column, false)? else {
            return Ok(None);
        };
        Ok(Some((column, row)))
    }

    fn axis(&self, sheet: &str, position: u32, rows: bool) -> Result<Option<u32>> {
        let cache = if rows { &self.rows } else { &self.columns };
        if let Some(&mapped) = cache
            .borrow()
            .get(sheet)
            .and_then(|axis| axis.get(&position))
        {
            return Ok(mapped);
        }
        let mut mapped = Some(position);
        for operation in self.operations.iter().filter(|operation| {
            operation.sheet == sheet && operation.whole() && operation.row_operation() == rows
        }) {
            let Some(current) = mapped else { break };
            let next = shift_index(current, operation);
            mapped = if matches!(
                operation.kind,
                OperationKind::DeleteRows | OperationKind::DeleteColumns
            ) {
                next
            } else {
                Some(next.with_context(|| {
                    if rows {
                        "row coordinate overflow"
                    } else {
                        "column coordinate overflow"
                    }
                })?)
            };
        }
        cache
            .borrow_mut()
            .entry(sheet.to_owned())
            .or_default()
            .insert(position, mapped);
        Ok(mapped)
    }
}

/// Whether row or column operations remove an original axis position.
pub(crate) fn axis_deleted(
    mut position: u32,
    operations: &[StructuralOperation],
    row: bool,
) -> Result<bool> {
    for operation in operations {
        if operation.row_operation() != row || !operation.whole() {
            continue;
        }
        if let OperationKind::MoveColumns { to } = operation.kind {
            position = moved_column(position, operation.at, operation.count, to);
            continue;
        }
        let end = operation
            .at
            .checked_add(operation.count)
            .context("coordinate operation range overflow")?;
        if operation.insertion() {
            if position >= operation.at {
                position = position
                    .checked_add(operation.count)
                    .context("coordinate overflow")?;
            }
        } else if (operation.at..end).contains(&position) {
            return Ok(true);
        } else if position >= end {
            position -= operation.count;
        }
    }
    Ok(false)
}

/// The final position of the row (`row`) or column of `sheet` with `key`, as
/// [`axis_key`] names it; none for one an operation deletes or no row or
/// column of the sheet has.
pub fn key_position(
    sheet: &str,
    key: &str,
    operations: &[StructuralOperation],
    row: bool,
) -> Option<u32> {
    if let Some(position) = original_line(key, row) {
        return line_position(sheet, position, operations, row);
    }
    let (id, number) = key.rsplit_once('-')?;
    let offset = number.parse::<u32>().ok()?.checked_sub(1)?;
    inserted_line(sheet, id, offset, operations, row)
}

/// The number of the row (`row`) or column of the original `key` names, as
/// [`axis_key`] names it; none for one an operation inserts.
pub fn original_line(key: &str, row: bool) -> Option<u32> {
    if row {
        let number: u32 = key.strip_prefix('r')?.parse().ok()?;
        ((1..=1_048_576).contains(&number) && key == format!("r{number}")).then_some(number)
    } else if key.bytes().all(|b| b.is_ascii_uppercase()) {
        column_number(key).ok()
    } else {
        None
    }
}

/// The key of the row or column at final `position` on its axis: `r<n>` or
/// the column letters of the original row or column it was, or `<operation
/// ID>-<n>` for the n-th one an operation inserted. Whole rows and columns
/// set it; cells shifted within a band move no row or column.
pub fn axis_key(position: u32, operations: &[StructuralOperation], row: bool) -> Result<String> {
    key_before(position, operations.iter().rev(), row)
}

/// [`axis_key`] of a row (`rows`) or column of `sheet` after its operations
/// among `operations`.
pub fn line_key(
    sheet: &str,
    position: u32,
    operations: &[StructuralOperation],
    rows: bool,
) -> Result<String> {
    key_before(
        position,
        line_operations(sheet, operations, rows).rev(),
        rows,
    )
}

/// [`axis_key`] going back through `operations`, the last first.
fn key_before<'a>(
    mut position: u32,
    operations: impl Iterator<Item = &'a StructuralOperation>,
    row: bool,
) -> Result<String> {
    for operation in operations.filter(|o| o.row_operation() == row && o.whole()) {
        let end = operation.at + operation.count;
        if let OperationKind::MoveColumns { to } = operation.kind {
            position = (1..=MAX_COLUMN.max(position))
                .find(|&column| moved_column(column, operation.at, operation.count, to) == position)
                .context("moved column without an origin")?;
            continue;
        }
        if operation.insertion() {
            if (operation.at..end).contains(&position) {
                return Ok(format!("{}-{}", operation.id, position - operation.at + 1));
            }
            if position >= end {
                position -= operation.count;
            }
        } else if position >= operation.at {
            position += operation.count;
        }
    }
    Ok(if row {
        format!("r{position}")
    } else {
        column_name(position)?
    })
}

/// Where a cell the operations leave came from: a cell of the original, or
/// one an operation inserted.
#[derive(Debug, PartialEq, Eq)]
pub enum Origin {
    /// The original cell, by address.
    Original(String),
    /// A cell of the `offset`-th row or column, or line of cells, `operation`
    /// inserts, in the column (for rows) or row (for columns) that had the
    /// key `across` ([`axis_key`]) when it did: one of the original, or one
    /// an operation before inserted.
    Inserted {
        operation: String,
        offset: u32,
        across: String,
    },
}

/// Where the cell at final (`column`, `row`) of `sheet` comes from, going
/// back through `operations`. A cell of a whole row or column inserted is
/// named by where it was inserted, as cells shifted since may have moved it
/// off that row or column, whose key then names another cell; one of both a
/// row and a column inserted, by the later of the two.
pub fn origin_of(
    sheet: &str,
    (column, row): (u32, u32),
    operations: &[StructuralOperation],
) -> Result<Origin> {
    let own: Vec<&StructuralOperation> = operations
        .iter()
        .filter(|operation| operation.sheet == sheet)
        .collect();
    let shown = (column, row);
    let (mut column, mut row) = shown;
    for (index, operation) in own.iter().enumerate().rev() {
        if !operation.moves_cell(column, row) {
            continue;
        }
        let rows = operation.row_operation();
        let position = if rows { &mut row } else { &mut column };
        if let OperationKind::MoveColumns { to } = operation.kind {
            *position = (1..=MAX_COLUMN.max(*position))
                .find(|&c| moved_column(c, operation.at, operation.count, to) == *position)
                .context("moved column without an origin")?;
            continue;
        }
        let end = operation.at + operation.count;
        if operation.insertion() {
            if (operation.at..end).contains(position) {
                let offset = *position - operation.at;
                let across = if rows { column } else { row };
                return Ok(Origin::Inserted {
                    operation: operation.id.clone(),
                    offset,
                    across: key_before(across, own[..index].iter().rev().copied(), !rows)?,
                });
            }
            if *position >= end {
                *position -= operation.count;
            }
        } else if *position >= operation.at {
            *position += operation.count;
        }
    }
    // A deletion brings empty rows or columns in at the end of the sheet,
    // which the original has no place for.
    if row > MAX_ROW || column > MAX_COLUMN {
        return Err(Rejection(json!({"code":"target_not_found","message":format!(
            "{sheet}!{}{} came in at the end of the sheet when a recorded operation deleted cells, and the original has no cell for it yet: write the deletion to the original first (documents export, then documents apply), then use the cell",
            column_name(shown.0)?, shown.1
        )}))
        .into());
    }
    Ok(Origin::Original(format!("{}{row}", column_name(column)?)))
}

/// Where the cell of `sheet` in the row and the column with the keys `row`
/// and `column` ([`axis_key`]) is after `operations`: the one both held when
/// the later of them came to be, which cells shifted since may have moved off
/// them. None for one they delete.
pub fn cell_position(
    sheet: &str,
    row: &str,
    column: &str,
    operations: &[StructuralOperation],
) -> Result<Option<String>> {
    let inserted = |key: &str, rows: bool| {
        let (id, number) = key.rsplit_once('-')?;
        let at = operations.iter().position(|operation| {
            operation.id == id
                && operation.sheet == sheet
                && operation.row_operation() == rows
                && operation.insertion()
        })?;
        Some((at, number.parse::<u32>().ok()?.checked_sub(1)?))
    };
    let (of_row, of_column) = (inserted(row, true), inserted(column, false));
    let ((at, offset), across) = match (of_row, of_column) {
        (None, None) => {
            let (Some(row), Some(column)) =
                (original_line(row, true), original_line(column, false))
            else {
                bail!("{row}/{column} names no row and column of {sheet}");
            };
            return map_coordinate(sheet, &format!("{}{row}", column_name(column)?), operations);
        }
        (Some(of_row), None) => (of_row, column),
        (None, Some(of_column)) => (of_column, row),
        (Some(of_row), Some(of_column)) if of_row.0 > of_column.0 => (of_row, column),
        (Some(_), Some(of_column)) => (of_column, row),
    };
    Ok(resolve_insertion(sheet, &operations[at].id, offset, across, operations).ok())
}

/// Where the cell of the `offset`-th row or column, or line of cells, the
/// operation `insertion` of `sheet` inserts is after `operations`, in the
/// column (for rows) or row (for columns) with the key `across`
/// ([`axis_key`]) before that operation, as [`Origin::Inserted`] names it.
pub fn resolve_insertion(
    sheet: &str,
    insertion: &str,
    offset: u32,
    across: &str,
    operations: &[StructuralOperation],
) -> Result<String> {
    let index = operations
        .iter()
        .position(|operation| operation.id == insertion)
        .context("unknown insertion operation")?;
    let operation = &operations[index];
    ensure!(operation.sheet == sheet, "insertion sheet mismatch");
    ensure!(
        operation.insertion(),
        "target requires an insertion operation"
    );
    ensure!(
        offset < operation.count,
        "insertion offset outside operation"
    );
    let rows = operation.row_operation();
    // `at` counts the operations before it on the same axis; those on the
    // other put the column or row it crosses where it was then.
    let across = key_position(sheet, across, &operations[..index], !rows)
        .context("insertion target was deleted or overflowed")?;
    let along = operation
        .at
        .checked_add(offset)
        .context("inserted coordinate overflow")?;
    let (mut column, mut row) = if rows {
        (across, along)
    } else {
        (along, across)
    };
    // Cells inserted in a band exist in its columns or rows only.
    ensure!(
        operation.moves_cell(column, row),
        "{} inserts no cell there: it shifts cells within its band only",
        operation.id
    );
    for later in operations[index + 1..]
        .iter()
        .filter(|later| later.sheet == sheet)
    {
        if !later.moves_cell(column, row) {
            continue;
        }
        let position = if later.row_operation() {
            &mut row
        } else {
            &mut column
        };
        *position =
            shift_index(*position, later).context("insertion target was deleted or overflowed")?;
    }
    Ok(format!("{}{row}", column_name(column)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cell of an extraction may lie past the last row of a workbook, as
    /// the line of a long text original does; a workbook's may not.
    #[test]
    fn an_extraction_cell_lies_past_the_rows_of_a_workbook() {
        assert_eq!(cell_coordinate("B1048577").unwrap(), (2, 1_048_577));
        assert!(coordinate("B1048577").is_err());
        assert_eq!(coordinate("XFD1048576").unwrap(), (16384, 1_048_576));
        for invalid in ["", "A", "1", "A0", "A01", "a1", "XFE1", "A1B"] {
            assert!(cell_coordinate(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn incremental_merges_match_prefix_recalculation() {
        let sheet = json!({"name":"S","merges":["A1:B1","D3:E5","G7:H8"]});
        let operations: Vec<_> = [
            (OperationKind::DeleteColumns, 2, 1),
            (OperationKind::InsertColumns, 2, 1),
            (OperationKind::InsertRows, 4, 2),
            (OperationKind::DeleteRows, 8, 1),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (kind, at, count))| StructuralOperation {
            id: format!("op-{index}"),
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
        })
        .collect();
        let mut state = MergeState::new(&sheet).unwrap();
        for (index, operation) in operations.iter().enumerate() {
            state.apply(operation).unwrap();
            assert_eq!(
                state.visible().unwrap(),
                merges_after(&sheet, &operations[..=index]).unwrap()
            );
        }
    }

    #[test]
    fn an_insertion_copies_the_merges_of_its_style_rows_over_each_group() {
        // A form laid out over rows 3 and 4: a name merged down both, a
        // label merged across each.
        let sheet = json!({"name":"S","merges":["A3:A4","B3:C3","B4:C4","E1:F1"]});
        let operation = |id: &str, at, count, style_from, style_rows, merges| StructuralOperation {
            id: id.into(),
            sheet: "S".into(),
            kind: OperationKind::InsertRows,
            at,
            count,
            style_from,
            style_rows,
            style_above: false,
            merges,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        let copy = operation("copy", 5, 4, Some(3), 2, true);
        // A later insertion above moves the copies with the originals.
        let later = operation("later", 2, 1, None, 1, false);
        assert_eq!(
            copied_merges(&sheet, std::slice::from_ref(&copy)).unwrap(),
            ["A5:A6", "B5:C5", "B6:C6", "A7:A8", "B7:C7", "B8:C8"]
        );
        assert_eq!(
            copied_merges(&sheet, &[copy.clone(), later.clone()]).unwrap(),
            ["A6:A7", "B6:C6", "B7:C7", "A8:A9", "B8:C8", "B9:C9"]
        );
        let merges = merges_after(&sheet, &[copy, later]).unwrap();
        assert!(merges.as_array().unwrap().contains(&json!("A4:A5")));
        // Rows inserted inside a merge grow it; a copy over its columns
        // would overlap it.
        let sheet = json!({"name":"S","merges":["A2:B2","A3:A4"]});
        let inside = operation("inside", 4, 1, Some(2), 1, true);
        let error = merges_after(&sheet, &[inside]).unwrap_err().to_string();
        assert!(
            error.contains("A4:B4 over the merged range A3:A5"),
            "{error}"
        );
        // Copies of overlapping merges overlap each other in the first group.
        let sheet = json!({"name":"S","merges":["A1:B1","B1:C1"]});
        let overlapping = operation("overlapping", 2, 3, Some(1), 1, true);
        let error = merges_after(&sheet, &[overlapping])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("B2:C2 over the merged range A2:B2"),
            "{error}"
        );
    }

    #[test]
    fn cached_axis_deletion_matches_coordinate_mapping() {
        let operations = [
            (OperationKind::InsertRows, 3, 2),
            (OperationKind::DeleteRows, 5, 2),
            (OperationKind::InsertColumns, 2, 1),
            (OperationKind::DeleteColumns, 4, 2),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (kind, at, count))| StructuralOperation {
            id: format!("op-{index}"),
            sheet: "Sheet1".into(),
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
        })
        .collect::<Vec<_>>();
        for row in 1..20 {
            for column in 1..10 {
                let address = format!("{}{}", column_name(column).unwrap(), row);
                let mapped = map_coordinate("Sheet1", &address, &operations).unwrap();
                let deleted = axis_deleted(row, &operations, true).unwrap()
                    || axis_deleted(column, &operations, false).unwrap();
                assert_eq!(mapped.is_none(), deleted, "{address}");
            }
        }
    }

    #[test]
    fn a_coordinate_map_places_cells_as_mapping_each_does() {
        let operations = [
            ("Sheet1", OperationKind::InsertRows, 3, 2),
            ("Sheet2", OperationKind::DeleteRows, 2, 3),
            ("Sheet1", OperationKind::DeleteRows, 5, 2),
            ("Sheet1", OperationKind::InsertColumns, 2, 1),
            ("Sheet1", OperationKind::MoveColumns { to: 7 }, 3, 2),
            ("Sheet1", OperationKind::DeleteColumns, 4, 2),
            ("Sheet1", OperationKind::InsertRows, 1, 1),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (sheet, kind, at, count))| StructuralOperation {
            id: format!("op-{index}"),
            sheet: sheet.into(),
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
        })
        .collect::<Vec<_>>();
        let map = CoordinateMap::new(&operations);
        // Twice, the second time from what the first saved.
        for _ in 0..2 {
            for sheet in ["Sheet1", "Sheet2", "Sheet3"] {
                for row in 1..20 {
                    for column in 1..12 {
                        let address = format!("{}{}", column_name(column).unwrap(), row);
                        assert_eq!(
                            map.map(sheet, &address).unwrap(),
                            map_coordinate(sheet, &address, &operations).unwrap(),
                            "{sheet}!{address}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn merge_lookups_find_the_hiding_range() {
        // The tall first merge reaches past the later ones, so lookups below
        // them must keep scanning back to it.
        let merges = json!(["A1:A100", "C2:C3", "E5:F6"]);
        let merges = Merges::new(&merges).unwrap();
        assert_eq!(merges.hiding("A50").unwrap(), Some("A1:A100"));
        assert_eq!(merges.hiding("A1").unwrap(), None);
        assert_eq!(merges.hiding("C3").unwrap(), Some("C2:C3"));
        assert_eq!(merges.hiding("F6").unwrap(), Some("E5:F6"));
        assert_eq!(merges.hiding("E5").unwrap(), None);
        assert_eq!(merges.hiding("B50").unwrap(), None);
        assert_eq!(merges.hiding("A101").unwrap(), None);
        assert!(merges.ensure_not_hidden("Data", "C3").is_err());
    }

    #[test]
    fn computed_lookups_prefer_the_first_listed_range() {
        let sheet = json!({"name": "Data", "computed": [
            {"kind": "pivot", "range": "B5:D9"},
            {"kind": "array", "range": "C1:C6"},
        ]});
        let computed = ComputedRanges::new(&sheet).unwrap();
        assert_eq!(computed.find("C5").unwrap(), Some(("pivot", "B5:D9")));
        assert_eq!(computed.find("C2").unwrap(), Some(("array", "C1:C6")));
        assert_eq!(computed.find("A5").unwrap(), None);
        assert_eq!(computed.find("C10").unwrap(), None);
        assert!(computed.ensure_not_computed("D9").is_err());
    }
}
