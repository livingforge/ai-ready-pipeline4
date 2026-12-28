//! One worksheet while format operations are applied to it, one after
//! another. The worksheet is read once: each operation reads the formats the
//! ones before it left and changes what is held here, and the worksheet is
//! written once when all are applied. A script gives hundreds of operations
//! to one sheet, so nothing here goes over the whole sheet for each.
use super::fonts::{Line, StyleFormats};
use super::formatting::Grid;
use super::*;
use foldhash::HashMap;

/// The first and last columns, and the first and last rows, of a range.
pub(super) type Span = ((u32, u32), (u32, u32));

pub(super) fn span_of(area: Area) -> Result<Span> {
    Ok((
        area.columns.context("format range without columns")?,
        area.rows.context("format range without rows")?,
    ))
}

fn area_of((columns, rows): Span) -> Area {
    Area {
        columns: Some(columns),
        rows: Some(rows),
    }
}

/// Whether `inner` lies in `outer`.
pub(super) fn inside(inner: Span, outer: Span) -> bool {
    outer.0.0 <= inner.0.0
        && inner.0.1 <= outer.0.1
        && outer.1.0 <= inner.1.0
        && inner.1.1 <= outer.1.1
}

/// Whether two ranges share a cell.
fn overlap(one: Span, other: Span) -> bool {
    one.0.0 <= other.0.1 && other.0.0 <= one.0.1 && one.1.0 <= other.1.1 && other.1.0 <= one.1.1
}

/// Whether `cell` holds a value or a formula.
fn holds_value(cell: Node<'_, '_>) -> bool {
    child(cell, "f").is_some()
        || child(cell, "is").is_some()
        || child(cell, "v").is_some_and(|v| v.text().is_some_and(|t| !t.is_empty()))
}

/// A merge of the worksheet.
#[derive(Clone)]
pub(super) struct Merged {
    pub(super) span: Span,
    /// The range as the worksheet writes it.
    pub(super) reference: String,
    /// Its element, unless an operation made it.
    element: Option<std::ops::Range<usize>>,
    /// The merge it is a copy of.
    copy_of: Option<Span>,
}

/// The merges of a worksheet by their first row, so that those meeting a
/// range are found without going over all.
#[derive(Default, Clone)]
pub(super) struct MergeList {
    /// By first row and the order the worksheet lists them in.
    placed: BTreeMap<(u32, usize), Merged>,
    /// The most rows a merge reaches below its first.
    reach: u32,
    next: usize,
    /// The elements taken out.
    removed: Vec<std::ops::Range<usize>>,
}

impl MergeList {
    fn add(&mut self, merged: Merged) {
        let rows = merged.span.1;
        self.reach = self.reach.max(rows.1 - rows.0);
        self.placed.insert((rows.0, self.next), merged);
        self.next += 1;
    }

    /// The merges sharing a cell with `span`, in the order listed.
    fn meeting(&self, span: Span) -> Vec<(u32, usize)> {
        let rows = span.1;
        let mut found: Vec<(u32, usize)> = self
            .placed
            .range((rows.0.saturating_sub(self.reach), 0)..=(rows.1, usize::MAX))
            .filter(|(_, merged)| overlap(merged.span, span))
            .map(|(key, _)| *key)
            .collect();
        found.sort_unstable_by_key(|(_, order)| *order);
        found
    }

    fn remove(&mut self, key: (u32, usize)) {
        if let Some(element) = self.placed.remove(&key).and_then(|merged| merged.element) {
            self.removed.push(element);
        }
    }

    /// The merges of the ranges `merges`, as A1 texts.
    pub(super) fn of(merges: &Value) -> Result<Self> {
        let mut list = Self::default();
        for merge in array(merges)? {
            list.put(span_of(Area::parse(string(merge)?)?)?)?;
        }
        Ok(list)
    }

    /// Adds a merge of `span`.
    pub(super) fn put(&mut self, span: Span) -> Result<()> {
        self.add(Merged {
            span,
            reference: area_of(span).render()?,
            element: None,
            copy_of: None,
        });
        Ok(())
    }

    /// Takes the merges inside `span` out.
    pub(super) fn take_inside(&mut self, span: Span) {
        self.take_meeting(span, span);
    }

    /// Takes the merges sharing a cell with `span` and inside `within` out.
    pub(super) fn take_meeting(&mut self, span: Span, within: Span) {
        for key in self.meeting(span) {
            if inside(self.placed[&key].span, within) {
                self.remove(key);
            }
        }
    }

    /// The ranges of the merges inside `span`.
    pub(super) fn spans_inside(&self, span: Span) -> Vec<Span> {
        self.meeting(span)
            .iter()
            .map(|key| self.placed[key].span)
            .filter(|merge| inside(*merge, span))
            .collect()
    }

    /// `span` with the whole of every merge it takes part of.
    pub(super) fn widened(&self, mut span: Span) -> Span {
        loop {
            let before = span;
            for key in self.meeting(span) {
                let (columns, rows) = self.placed[&key].span;
                span = (
                    (span.0.0.min(columns.0), span.0.1.max(columns.1)),
                    (span.1.0.min(rows.0), span.1.1.max(rows.1)),
                );
            }
            if before == span {
                return span;
            }
        }
    }

    /// The first merge listed that holds the cell at `column` and `row` and
    /// does not begin there.
    pub(super) fn hiding(&self, (column, row): (u32, u32)) -> Option<&str> {
        self.meeting(((column, column), (row, row)))
            .iter()
            .map(|key| &self.placed[key])
            .find(|merged| (merged.span.0.0, merged.span.1.0) != (column, row))
            .map(|merged| merged.reference.as_str())
    }

    /// The merges in the order listed, as A1 texts.
    pub(super) fn into_value(self) -> Value {
        let mut merges: Vec<(usize, String)> = self
            .placed
            .into_iter()
            .map(|((_, order), merged)| (order, merged.reference))
            .collect();
        merges.sort_unstable();
        merges
            .into_iter()
            .map(|(_, reference)| json!(reference))
            .collect()
    }
}

/// A worksheet and what the operations so far change in it.
pub(super) struct Painting<'a> {
    text: &'a str,
    doc: &'a Document<'a>,
    grid: Grid<'a>,
    /// The cells of the rows met, by column.
    cells: HashMap<u32, BTreeMap<u32, Node<'a, 'a>>>,
    /// The formats the columns met show in cells left out.
    columns: HashMap<u32, usize>,
    /// The formats given, by row and column.
    formats: BTreeMap<(u32, u32), usize>,
    /// The texts copied to cells holding the same with other formats of their
    /// characters, by row and column.
    texts: BTreeMap<(u32, u32), HeldText>,
    /// The cells formats were given to, for the used range.
    used: Option<Span>,
    /// The heights given to rows: points, or none for the height Excel fits.
    heights: BTreeMap<u32, Option<f64>>,
    /// The column ranges with their other attributes, once a width changes.
    widths: Option<Vec<(u32, u32, String)>>,
    /// The merges, once an operation asks for them.
    merges: Option<MergeList>,
    /// Those the worksheet held before.
    merged_before: MergeList,
}

impl<'a> Painting<'a> {
    /// The worksheet `text`, which `doc` is parsed from.
    pub(super) fn new(text: &'a str, doc: &'a Document<'a>) -> Result<Self> {
        Ok(Self {
            text,
            doc,
            grid: Grid::read(doc, text)?,
            cells: HashMap::default(),
            columns: HashMap::default(),
            formats: BTreeMap::new(),
            texts: BTreeMap::new(),
            used: None,
            heights: BTreeMap::new(),
            widths: None,
            merges: None,
            merged_before: MergeList::default(),
        })
    }

    /// The cell the worksheet holds at `column` of `row`.
    fn cell(&mut self, column: u32, row: u32) -> Option<Node<'a, 'a>> {
        let node = *self.grid.rows.get(&row)?;
        self.cells
            .entry(row)
            .or_insert_with(|| cells_of(node))
            .get(&column)
            .copied()
    }

    /// The format of the cell at (`column`, `row`) as the operations so far
    /// leave it, or of the cell left out there: its row's, else its column's.
    pub(super) fn format_at(&mut self, column: u32, row: u32) -> Result<usize> {
        if let Some(format) = self.formats.get(&(row, column)) {
            return Ok(*format);
        }
        if let Some(cell) = self.cell(column, row) {
            return Ok(cell.attribute("s").unwrap_or("0").parse()?);
        }
        if let Some(format) = self.grid.rows.get(&row).and_then(row_format) {
            return Ok(format);
        }
        let doc = self.doc;
        Ok(*self
            .columns
            .entry(column)
            .or_insert_with(|| column_format(doc, column)))
    }

    /// The text of the cell at (`column`, `row`) as the copies so far leave
    /// it.
    pub(super) fn text_at(
        &mut self,
        column: u32,
        row: u32,
        shared: &SharedStrings<'_>,
    ) -> Result<Option<HeldText>> {
        if let Some(held) = self.texts.get(&(row, column)) {
            return Ok(Some(held.clone()));
        }
        match self.cell(column, row) {
            Some(cell) => super::held_text(cell, self.text, shared),
            None => Ok(None),
        }
    }

    /// Has the cell at (`column`, `row`) take the formats and readings the
    /// characters of `text` have, or have none, if it holds the same text.
    pub(super) fn give_text(
        &mut self,
        column: u32,
        row: u32,
        text: Option<HeldText>,
        shared: &SharedStrings<'_>,
    ) -> Result<()> {
        if let Some(given) = text
            && let Some(held) = self.text_at(column, row, shared)?
            && held.text == given.text
            && held.own != given.own
        {
            self.texts.insert((row, column), given);
        }
        Ok(())
    }

    /// Gives each cell of `span` the format `style_for` makes of the format
    /// it has or shows (none: unchanged). Cells the worksheet leaves out are
    /// added, holding only the format.
    pub(super) fn restyle(
        &mut self,
        span: Span,
        mut style_for: impl FnMut(u32, u32, usize) -> Result<Option<usize>>,
    ) -> Result<()> {
        let (columns, rows) = span;
        for row in rows.0..=rows.1 {
            for column in columns.0..=columns.1 {
                let current = self.format_at(column, row)?;
                let Some(style) = style_for(column, row, current)? else {
                    continue;
                };
                let there =
                    self.formats.contains_key(&(row, column)) || self.cell(column, row).is_some();
                // A cell left out is not added for the default format, but
                // where its row or column gives it another.
                let changes = style != current || !there && style != 0;
                if changes {
                    self.formats.insert((row, column), style);
                }
            }
        }
        self.used = Some(self.used.map_or(span, |(c, r)| {
            (
                (c.0.min(columns.0), c.1.max(columns.1)),
                (r.0.min(rows.0), r.1.max(rows.1)),
            )
        }));
        Ok(())
    }

    /// Takes away the lines of the cells around `span` facing it where its
    /// cells draw that edge, as Excel keeps a line of an edge with the cells
    /// it formats: the line goes with them when they move or are deleted.
    pub(super) fn face_neighbors(
        &mut self,
        (columns, rows): Span,
        styles: &mut StyleFormats<'_>,
    ) -> Result<()> {
        // The cells past each edge, the side of theirs facing it, and the
        // side of the range's cells there.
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
            // The formats of the range's cells along the edge.
            let nearest = |column: u32, row: u32| {
                (
                    column.clamp(columns.0, columns.1),
                    row.clamp(rows.0, rows.1),
                )
            };
            let mut edge = HashMap::default();
            for row in strip.1.0..=strip.1.1 {
                for column in strip.0.0..=strip.0.1 {
                    let cell = nearest(column, row);
                    edge.insert(cell, self.format_at(cell.0, cell.1)?);
                }
            }
            self.restyle(strip, |column, row, current| {
                if !styles.draws(current, SIDES[facing])?
                    || !styles.draws(edge[&nearest(column, row)], SIDES[side])?
                {
                    return Ok(None);
                }
                let mut lines: [Option<Option<Line>>; 4] = Default::default();
                lines[facing] = Some(None);
                Ok(Some(styles.with_look(
                    current,
                    &CellLook::default(),
                    &lines,
                )?))
            })?;
        }
        Ok(())
    }

    /// Makes the rows of `rows` `height` points high, or fitted by Excel to
    /// their text when `height` is none.
    pub(super) fn set_row_heights(&mut self, rows: (u32, u32), height: Option<f64>) {
        self.heights
            .extend((rows.0..=rows.1).map(|row| (row, height)));
    }

    /// Makes the columns of `columns` `width` characters wide: the column
    /// ranges are split where the change begins and ends.
    pub(super) fn set_column_widths(&mut self, columns: (u32, u32), width: f64) -> Result<()> {
        let ranges = match self.widths.take() {
            Some(ranges) => ranges,
            None => column_ranges(self.doc, self.text)?,
        };
        let width_attributes = |attributes: &str| -> Result<String> {
            let opening = format!("<col {attributes}/>");
            let opening = set_xml_attribute(&opening, "width", &width.to_string())?;
            let opening = set_xml_attribute(&opening, "customWidth", "1")?;
            Ok(opening
                .trim_start_matches("<col")
                .trim_end_matches("/>")
                .trim()
                .to_owned())
        };
        let mut result = Vec::with_capacity(ranges.len() + 2);
        let mut covered = vec![];
        for (min, max, attributes) in ranges {
            if max < columns.0 || min > columns.1 {
                result.push((min, max, attributes));
                continue;
            }
            if min < columns.0 {
                result.push((min, columns.0 - 1, attributes.clone()));
            }
            let (first, last) = (min.max(columns.0), max.min(columns.1));
            result.push((first, last, width_attributes(&attributes)?));
            covered.push((first, last));
            if max > columns.1 {
                result.push((columns.1 + 1, max, attributes));
            }
        }
        // Columns no range held take the width alone.
        let mut next = columns.0;
        covered.sort_unstable();
        let mut gaps = vec![];
        for (first, last) in covered {
            if first > next {
                gaps.push((next, first - 1));
            }
            next = next.max(last + 1);
        }
        if next <= columns.1 {
            gaps.push((next, columns.1));
        }
        for (first, last) in gaps {
            result.push((first, last, width_attributes("")?));
        }
        result.sort_by_key(|(min, _, _)| *min);
        self.widths = Some(result);
        Ok(())
    }

    fn merge_list(&mut self) -> Result<&mut MergeList> {
        if self.merges.is_none() {
            let mut list = MergeList::default();
            for (span, node) in super::formatting::merges(self.doc)? {
                list.add(Merged {
                    span,
                    reference: node.attribute("ref").unwrap_or_default().to_owned(),
                    element: Some(node.range()),
                    copy_of: None,
                });
            }
            self.merged_before = list.clone();
            self.merges = Some(list);
        }
        self.merges.as_mut().context("merges read above")
    }

    /// The merges sharing a cell with `span`, in the order the worksheet
    /// lists them.
    pub(super) fn merges_meeting(&mut self, span: Span) -> Result<Vec<Merged>> {
        let list = self.merge_list()?;
        Ok(list
            .meeting(span)
            .iter()
            .map(|key| list.placed[key].clone())
            .collect())
    }

    /// Merges `span`, which meets no other merge, as a copy of the merge
    /// `copy_of`. What it holds is looked at once every operation is applied
    /// ([`Self::ensure_none_hidden`]).
    pub(super) fn add_merge(&mut self, span: Span, copy_of: Option<Span>) -> Result<()> {
        let reference = area_of(span).render()?;
        self.merge_list()?.add(Merged {
            span,
            reference,
            element: None,
            copy_of,
        });
        Ok(())
    }

    /// Merges `span`; `range` names it in a refusal.
    pub(super) fn merge(&mut self, range: &str, span: Span) -> Result<()> {
        if let Some(existing) = self.merges_meeting(span)?.first() {
            bail!(
                "{range} overlaps the merged range {}; take that merge apart first",
                existing.reference
            );
        }
        self.add_merge(span, None)
    }

    /// Refuses the merges the operations made and left that hide a value:
    /// Excel shows only the top left cell of a merge. One hidden by a merge
    /// of the worksheet before is as it was, as is one copied with the merge
    /// that hid it.
    fn ensure_none_hidden(&mut self) -> Result<()> {
        let Some(list) = &self.merges else {
            return Ok(());
        };
        let made: Vec<(Span, String, Option<Span>)> = list
            .placed
            .values()
            .filter(|merged| merged.element.is_none())
            .map(|merged| (merged.span, merged.reference.clone(), merged.copy_of))
            .collect();
        for ((columns, rows), range, copy_of) in made {
            let present: Vec<u32> = self
                .grid
                .rows
                .range(rows.0..=rows.1)
                .map(|(row, _)| *row)
                .collect();
            for row in present {
                let node = self.grid.rows[&row];
                let cells = self.cells.entry(row).or_insert_with(|| cells_of(node));
                let held: Vec<u32> = cells
                    .range(columns.0..=columns.1)
                    .filter(|&(&column, cell)| {
                        (column, row) != (columns.0, rows.0) && holds_value(*cell)
                    })
                    .map(|(&column, _)| column)
                    .collect();
                for column in held {
                    if let Some((from, over)) = copy_of
                        && self
                            .cell(column - columns.0 + from.0, row - rows.0 + over.0)
                            .is_some_and(holds_value)
                    {
                        continue;
                    }
                    let before = &self.merged_before;
                    let hidden = before
                        .meeting(((column, column), (row, row)))
                        .iter()
                        .any(|key| {
                            let (c, r) = before.placed[key].span;
                            (c.0, r.0) != (column, row)
                        });
                    ensure!(
                        hidden,
                        "{}{row} holds a value the merge of {range} would hide; clear it, or merge a range only its top left cell fills",
                        column_name(column)?
                    );
                }
            }
        }
        Ok(())
    }

    /// Takes the merges inside `span` apart; `range` names it in a refusal.
    pub(super) fn unmerge(&mut self, range: &str, span: Span) -> Result<()> {
        let list = self.merge_list()?;
        let within: Vec<_> = list
            .meeting(span)
            .into_iter()
            .filter(|key| inside(list.placed[key].span, span))
            .collect();
        ensure!(
            !within.is_empty(),
            "{range} holds no merged range to take apart"
        );
        for key in within {
            list.remove(key);
        }
        Ok(())
    }

    /// The worksheet with every change made.
    pub(super) fn write(mut self) -> Result<String> {
        self.ensure_none_hidden()?;
        let mut edits = vec![];
        self.write_rows(&mut edits)?;
        self.write_columns(&mut edits)?;
        let mut added = vec![];
        let mut taken_apart = false;
        if let Some(list) = self.merges.take() {
            taken_apart = !list.removed.is_empty();
            edits.extend(list.removed.into_iter().map(|range| (range, String::new())));
            let mut made: Vec<_> = list
                .placed
                .into_iter()
                .filter(|(_, merged)| merged.element.is_none())
                .map(|((_, order), merged)| (order, merged.reference))
                .collect();
            made.sort_unstable();
            added.extend(made.into_iter().map(|(_, reference)| reference));
        }
        // What is added before an element goes in ahead of its own change.
        edits.sort_by_key(|(range, _)| (range.start, range.end));
        let mut result = splice(self.text, edits, "format")?;
        if let Some(used) = self.used {
            result = cover_dimension(&result, area_of(used))?;
        }
        if taken_apart {
            result = tidy_containers(result)?;
        }
        if !added.is_empty() {
            result = add_merges(&result, &added)?;
        }
        Ok(result)
    }

    /// The changes writing the formats and heights given into the rows.
    fn write_rows(&mut self, edits: &mut Vec<(std::ops::Range<usize>, String)>) -> Result<()> {
        let text = self.text;
        let prefix = self.grid.prefix.clone();
        let mut given: BTreeMap<u32, Vec<(u32, usize)>> = BTreeMap::new();
        let texts = std::mem::take(&mut self.texts);
        for &(row, column) in texts.keys() {
            let format = self.format_at(column, row)?;
            self.formats.insert((row, column), format);
        }
        for ((row, column), format) in std::mem::take(&mut self.formats) {
            given.entry(row).or_default().push((column, format));
        }
        let heights = std::mem::take(&mut self.heights);
        for row in heights.keys() {
            given.entry(*row).or_default();
        }
        let sized = |opening: &str, height: Option<&Option<f64>>| -> Result<String> {
            match height {
                None => Ok(opening.to_owned()),
                Some(Some(height)) => set_xml_attribute(
                    &set_xml_attribute(opening, "ht", &height.to_string())?,
                    "customHeight",
                    "1",
                ),
                Some(None) => {
                    remove_xml_attribute(&remove_xml_attribute(opening, "ht")?, "customHeight")
                }
            }
        };
        let mut new_rows = vec![];
        for (number, formats) in given {
            let height = heights.get(&number);
            let cell = |column: u32, format: usize| -> Result<String> {
                Ok(format!(
                    r#"<{prefix}c r="{}{number}" s="{format}"/>"#,
                    column_name(column)?
                ))
            };
            let Some(row) = self.grid.rows.get(&number).copied() else {
                if formats.is_empty() && !matches!(height, Some(Some(_))) {
                    continue;
                }
                let opening = sized(&format!(r#"<{prefix}row r="{number}"/>"#), height)?;
                new_rows.push((
                    number,
                    if formats.is_empty() {
                        opening
                    } else {
                        let cells: String = formats
                            .iter()
                            .map(|(column, format)| cell(*column, *format))
                            .collect::<Result<_>>()?;
                        format!("{}>{cells}</{prefix}row>", unclosed(&opening))
                    },
                ));
                continue;
            };
            let held = self.cells.entry(number).or_insert_with(|| cells_of(row));
            let mut added = vec![];
            for (column, format) in formats {
                match held.get(&column) {
                    Some(node) if texts.contains_key(&(number, column)) => {
                        let address = format!("{}{number}", column_name(column)?);
                        let given = &texts[&(number, column)];
                        let body = match &given.own {
                            Some(own) => own.clone(),
                            None => scalar_body(&prefix, &json!(given.text))?,
                        };
                        edits.push((
                            node.range(),
                            cell_element(&address, &prefix, Some(&format.to_string()), &body),
                        ));
                    }
                    Some(node) => {
                        if node.attribute("s").unwrap_or("0") != format.to_string() {
                            let opening = opening_range(text, *node)?;
                            edits.push((
                                opening.clone(),
                                set_xml_attribute(&text[opening], "s", &format.to_string())?,
                            ));
                        }
                    }
                    None => added.push((column, format)),
                }
            }
            let place = opening_range(text, row)?;
            let mut opening = sized(&text[place.clone()], height)?;
            if !added.is_empty() {
                opening = remove_xml_attribute(&opening, "spans")?;
            }
            let raw = &text[row.range()];
            if !added.is_empty() && raw.trim_end().ends_with("/>") {
                let cells: String = added
                    .iter()
                    .map(|(column, format)| cell(*column, *format))
                    .collect::<Result<_>>()?;
                edits.push((
                    row.range(),
                    format!("{}>{cells}</{prefix}row>", unclosed(&opening)),
                ));
                continue;
            }
            if opening != text[place.clone()] {
                edits.push((place, opening));
            }
            if added.is_empty() {
                continue;
            }
            // Each new cell goes before the first cell right of it.
            let end = row.range().start + raw.rfind("</").context("invalid row")?;
            for (column, format) in added {
                let at = held
                    .range(column..)
                    .next()
                    .map_or(end, |(_, next)| next.range().start);
                edits.push((at..at, cell(column, format)?));
            }
        }
        if new_rows.is_empty() {
            return Ok(());
        }
        let data = child(self.doc.root_element(), "sheetData").context("missing sheetData")?;
        let raw = &text[data.range()];
        if raw.trim_end().ends_with("/>") {
            edits.push((
                data.range(),
                format!(
                    "<{prefix}sheetData>{}</{prefix}sheetData>",
                    new_rows.into_iter().map(|(_, row)| row).collect::<String>()
                ),
            ));
            return Ok(());
        }
        let end = data.range().start + raw.rfind("</").context("invalid sheetData")?;
        for (number, row) in new_rows {
            let at = self
                .grid
                .rows
                .range(number..)
                .next()
                .map_or(end, |(_, next)| next.range().start);
            edits.push((at..at, row));
        }
        Ok(())
    }

    /// The change writing the column widths given.
    fn write_columns(&self, edits: &mut Vec<(std::ops::Range<usize>, String)>) -> Result<()> {
        let Some(ranges) = &self.widths else {
            return Ok(());
        };
        let root = self.doc.root_element();
        let prefix = element_tag(&self.text[root.range()])?
            .strip_suffix("worksheet")
            .context("invalid worksheet tag")?;
        let rendered: String = ranges
            .iter()
            .map(|(min, max, attributes)| {
                let attributes = if attributes.is_empty() {
                    String::new()
                } else {
                    format!(" {attributes}")
                };
                format!(r#"<{prefix}col min="{min}" max="{max}"{attributes}/>"#)
            })
            .collect();
        let place = match child(root, "cols") {
            Some(cols) => cols.range(),
            None => {
                // cols goes before sheetData, after the sheet's format.
                let data = child(root, "sheetData").context("missing sheetData")?;
                data.range().start..data.range().start
            }
        };
        edits.push((place, format!("<{prefix}cols>{rendered}</{prefix}cols>")));
        Ok(())
    }
}

/// The cells of `row` by column, the first where a column is given twice.
fn cells_of<'a>(row: Node<'a, 'a>) -> BTreeMap<u32, Node<'a, 'a>> {
    let mut cells = BTreeMap::new();
    for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
        if let Some((column, _)) = cell.attribute("r").and_then(|r| coordinate(r).ok()) {
            cells.entry(column).or_insert(cell);
        }
    }
    cells
}

/// The opening tag `opening` without its end, `>` or `/>`.
fn unclosed(opening: &str) -> &str {
    opening
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim_end()
}

/// The format a row gives the cells it leaves out, when it sets one.
pub(super) fn row_format(row: &Node<'_, '_>) -> Option<usize> {
    matches!(row.attribute("customFormat"), Some("1" | "true"))
        .then(|| row.attribute("s")?.parse().ok())
        .flatten()
}

/// The format a column gives the cells left out of it.
pub(super) fn column_format(doc: &Document<'_>, column: u32) -> usize {
    child(doc.root_element(), "cols")
        .into_iter()
        .flat_map(|cols| cols.children().filter(|n| n.has_tag_name((NS, "col"))))
        .find_map(|col| {
            let min: u32 = col.attribute("min")?.parse().ok()?;
            let max: u32 = col.attribute("max")?.parse().ok()?;
            (min..=max)
                .contains(&column)
                .then(|| col.attribute("style")?.parse().ok())
                .flatten()
        })
        .unwrap_or(0)
}

/// Each column range of the worksheet as (min, max, its other attributes).
fn column_ranges(doc: &Document<'_>, text: &str) -> Result<Vec<(u32, u32, String)>> {
    child(doc.root_element(), "cols")
        .into_iter()
        .flat_map(|cols| cols.children().filter(|n| n.has_tag_name((NS, "col"))))
        .map(|col| {
            let min: u32 = col.attribute("min").context("col without min")?.parse()?;
            let max: u32 = col.attribute("max").context("col without max")?.parse()?;
            let (opening, _) = xml_opening(&text[col.range()])?;
            let opening = remove_xml_attribute(&remove_xml_attribute(opening, "min")?, "max")?;
            let attributes = unclosed(&opening)
                .split_once(char::is_whitespace)
                .map_or("", |(_, rest)| rest)
                .trim()
                .to_owned();
            Ok((min, max, attributes))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worksheet(content: &str) -> String {
        format!(r#"<worksheet xmlns="{NS}">{content}</worksheet>"#)
    }

    type Change = fn(&mut Painting<'_>) -> Result<()>;

    fn painted(text: &str, changes: &[Change]) -> String {
        let doc = xml(text.as_bytes()).unwrap();
        let mut painting = Painting::new(text, &doc).unwrap();
        for change in changes {
            change(&mut painting).unwrap();
        }
        painting.write().unwrap()
    }

    /// Operations applied to a worksheet read once leave it as they do when
    /// it is written and read again after each.
    #[test]
    fn changes_made_together_are_those_made_one_after_another() {
        let text = worksheet(concat!(
            r#"<dimension ref="A1:D5"/><cols><col min="1" max="6" width="9" style="3"/></cols>"#,
            r#"<sheetData><row r="1" spans="1:3"><c r="A1"><v>1</v></c><c r="C1" s="1"/></row>"#,
            r#"<row r="3" s="2" customFormat="1"/><row r="5" ht="12"><c r="D5" s="4"/></row></sheetData>"#,
            r#"<mergeCells count="2"><mergeCell ref="A7:B8"/><mergeCell ref="F1:G2"/></mergeCells>"#
        ));
        let changes: [Change; 11] = [
            |p| p.restyle(((2, 3), (1, 4)), |_, _, format| Ok(Some(format + 10))),
            |p| {
                p.set_row_heights((2, 6), Some(20.5));
                Ok(())
            },
            |p| p.merge("C4:D4", ((3, 4), (4, 4))),
            // The formats the first change gave are read, not the original's.
            |p| p.restyle(((3, 4), (3, 6)), |_, _, format| Ok(Some(format * 2))),
            |p| p.set_column_widths((2, 3), 30.0),
            |p| p.unmerge("A7:B8", ((1, 2), (7, 8))),
            |p| {
                p.set_row_heights((5, 5), None);
                Ok(())
            },
            |p| p.set_column_widths((3, 8), 4.5),
            |p| p.merge("A7:A9", ((1, 1), (7, 9))),
            |p| p.unmerge("A1:G9", ((3, 7), (1, 9))),
            |p| p.merge("F2:F3", ((6, 6), (2, 3))),
        ];
        let mut apart = text.clone();
        for change in changes {
            apart = painted(&apart, &[change]);
        }
        let together = painted(&text, &changes);
        assert_eq!(together, apart);
        for held in [
            r#"<c r="A1"><v>1</v></c><c r="B1" s="13"/><c r="C1" s="11"/>"#,
            r#"<c r="B3" s="12"/><c r="C3" s="24"/><c r="D3" s="4"/>"#,
            r#"<mergeCells count="2"><mergeCell ref="A7:A9"/><mergeCell ref="F2:F3"/>"#,
        ] {
            assert!(together.contains(held), "{held}: {together}");
        }
    }

    /// Whether a merge hides a value is told by the merges left: one taken
    /// apart again hides none, one copied hides as one made does, and a value
    /// a merge of the worksheet hid stays hidden.
    #[test]
    fn only_the_merges_left_hide_values() {
        let text = worksheet(concat!(
            r#"<sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c></row>"#,
            r#"<row r="3"><c r="A3"><v>1</v></c><c r="B3"><v>2</v></c></row></sheetData>"#,
            r#"<mergeCells count="1"><mergeCell ref="A3:B3"/></mergeCells>"#
        ));
        let written = |changes: &[Change]| -> Result<String> {
            let doc = xml(text.as_bytes())?;
            let mut painting = Painting::new(&text, &doc)?;
            for change in changes {
                change(&mut painting)?;
            }
            painting.write()
        };
        let made: Change = |p| p.merge("A1:B1", ((1, 2), (1, 1)));
        let copied: Change = |p| p.add_merge(((1, 2), (1, 1)), Some(((1, 2), (5, 5))));
        for change in [made, copied] {
            let error = written(&[change]).unwrap_err().to_string();
            assert!(error.starts_with("B1 holds a value"), "{error}");
        }
        written(&[made, |p| p.unmerge("A1:B1", ((1, 2), (1, 1)))]).unwrap();
        written(&[
            |p| p.unmerge("A3:B3", ((1, 2), (3, 3))),
            |p| p.add_merge(((1, 2), (3, 3)), None),
        ])
        .unwrap();
        // Copied with the merge that hid it.
        written(&[|p| p.add_merge(((1, 2), (1, 1)), Some(((1, 2), (3, 3))))]).unwrap();
    }

    /// A merge made before is met by a later one and taken apart like those
    /// of the worksheet; one reaching from far above is found.
    #[test]
    fn merges_made_and_read_are_found_alike() {
        let text = worksheet(
            r#"<sheetData/><mergeCells count="1"><mergeCell ref="B2:B900"/></mergeCells>"#,
        );
        let doc = xml(text.as_bytes()).unwrap();
        let mut painting = Painting::new(&text, &doc).unwrap();
        painting.merge("C5:D5", ((3, 4), (5, 5))).unwrap();
        for (cells, found) in [
            (((1, 2), (899, 899)), "B2:B900"),
            (((4, 9), (1, 9)), "C5:D5"),
        ] {
            let error = painting.merge("X", cells).unwrap_err().to_string();
            assert!(error.contains(found), "{error}");
        }
        assert!(painting.unmerge("X", ((4, 4), (5, 5))).is_err());
        painting.unmerge("X", ((1, 4), (1, 900))).unwrap();
        assert_eq!(painting.write().unwrap(), worksheet("<sheetData/>"));
    }
}
