//! What one original changed of another, as `documents compare` tells it: the
//! versions of a design kept as files of their own names
//! (`20260101_設計書.xlsx`, `YYY対応版_設計書.xlsx`) hold their history in no
//! record. Both originals are read as import reads them and nothing is
//! recorded: neither needs to be a document, and an original another
//! supersedes is compared as any other.
//!
//! A change is told where a reader of the original finds it: by its sheet, its
//! address and the heading of its column. The rows pair by the values they
//! share, so a row inserted leaves those below it as they were.
use super::*;
use crate::document_structure::{
    align::{Step, align},
    headings,
};
use alignment::{Alignment, Line, aligned, parts};
use std::{
    cell::{Cell as Slot, OnceCell},
    collections::btree_map::Entry,
};

mod alignment;
mod course;
mod naming;
mod three_way;
pub(super) use course::{Back, Course, Place};
use naming::{Heading, Headings};
pub use three_way::{sides_counted, three_way_report};

/// The least share of the rows of two sheets of different names that are the
/// same, for one to be the other renamed.
const RENAMED_ROWS: f64 = 0.5;

/// The least share of their cells, each with its column, for the same where a
/// small edit of most rows left few of them as they were. Different sheets
/// written on one form, that share fewer rows than that, had up to 0.69 of
/// their cells alike in the 138 workbooks measured; the versions of one sheet
/// whose columns stayed had 0.80 or more.
const RENAMED_CELLS: f64 = 0.75;

/// The least number of rows numbered anew for that to be told once.
const NUMBERED_ANEW: usize = 3;

/// What `documents compare` does not look at, told when it finds nothing in
/// two originals that differ.
const NOT_COMPARED: &str = "The files differ, but not in what compare reads: values, formulas, comments, shape texts and pictures. Formats, charts, links, input rules, print settings and hidden rows, columns and sheets are not compared.";

/// Told of two originals of the same bytes.
const SAME: &str = "The two files are the same, byte for byte.";

/// An original as it is compared.
struct Version {
    sheets: Vec<Sheet>,
    date1904: bool,
    pictures: Vec<Picture>,
}

struct Picture {
    sha256: String,
    /// The name of the picture, with where it is shown.
    place: Value,
}

/// A row holding a value: its sheet, its number and its cells by column.
struct Row<'a> {
    sheet: usize,
    row: u32,
    cells: Vec<(u32, Cell<'a>)>,
}

/// The value a cell is aligned by. A computed cell is aligned by its result,
/// where both versions hold their results ([`valued`]).
fn key(cell: Cell<'_>) -> String {
    cell.value().to_json().to_string()
}

/// Whether the cell is calculated and its result is not saved, as in a
/// workbook written with edits and not opened in Excel since.
fn uncalculated(cell: Cell<'_>) -> bool {
    cell.kind() == CellKind::Formula && cell.value().is_null()
}

fn holds(cell: Cell<'_>) -> bool {
    cell.formula().is_some()
        || uncalculated(cell)
        || !(cell.value().is_null() || cell.value().as_str() == Some(""))
}

/// The rows of the sheets `of`, one sheet after another.
fn rows<'a>(sheets: &'a [Sheet], of: &[usize]) -> Result<Vec<Row<'a>>> {
    let mut out = vec![];
    for &index in of {
        let mut rows: BTreeMap<u32, Vec<(u32, Cell<'a>)>> = BTreeMap::new();
        for cell in &sheets[index].cells {
            if holds(cell) {
                let (column, row) = excel::coordinate(cell.address())?;
                rows.entry(row).or_default().push((column, cell));
            }
        }
        for (row, mut cells) in rows {
            cells.sort_by_key(|(column, _)| *column);
            out.push(Row {
                sheet: index,
                row,
                cells,
            });
        }
    }
    Ok(out)
}

impl<'a> Row<'a> {
    /// The cell in the column `at`.
    fn at(&self, at: u32) -> Option<Cell<'a>> {
        let found = self.cells.binary_search_by_key(&at, |(column, _)| *column);
        found.ok().map(|index| self.cells[index].1)
    }
}

/// The rows as they are aligned: the column and the value of each cell. Where
/// results are not saved in one of the versions, a calculated cell is any
/// other in both, or a row would be another for the results it lost.
fn valued(before: &[Row<'_>], after: &[Row<'_>]) -> [Vec<alignment::Cells>; 2] {
    let mut cells = before.iter().chain(after).flat_map(|row| &row.cells);
    let unsaved = cells.any(|(_, cell)| uncalculated(*cell));
    let key = |cell: Cell<'_>| match cell.kind() {
        CellKind::Formula if unsaved => "=".to_owned(),
        _ => key(cell),
    };
    [before, after].map(|rows| {
        rows.iter()
            .map(|row| {
                let cells = row.cells.iter();
                cells.map(|(at, cell)| (*at, key(*cell))).collect()
            })
            .collect()
    })
}

/// The rows with a cell in the columns `of`, with those cells.
fn within<'a>(rows: &[Row<'a>], of: (u32, u32)) -> Vec<Row<'a>> {
    rows.iter()
        .map(|row| Row {
            sheet: row.sheet,
            row: row.row,
            cells: (row.cells.iter())
                .filter(|(at, _)| of.0 <= *at && *at <= of.1)
                .copied()
                .collect(),
        })
        .filter(|row| !row.cells.is_empty())
        .collect()
}

/// The two versions of the rows with how they correspond.
struct Aligned<'a> {
    before: Vec<Row<'a>>,
    after: Vec<Row<'a>>,
    lines: Alignment,
    /// The columns, first and last, in the two versions, of a table whose
    /// rows moved without those beside it.
    apart: Option<((u32, u32), (u32, u32))>,
}

impl<'a> Aligned<'a> {
    /// The pages of two versions.
    fn pages(before: Vec<Row<'a>>, after: Vec<Row<'a>>) -> Self {
        let [earlier, later] = valued(&before, &after);
        let lines = aligned(&earlier, &later, false);
        Self {
            before,
            after,
            lines,
            apart: None,
        }
    }

    /// The tables of a sheet whose rows correspond each in their own way:
    /// mostly the sheet as one.
    fn sheet(before: Vec<Row<'a>>, after: Vec<Row<'a>>) -> Vec<Self> {
        let [earlier, later] = valued(&before, &after);
        let mut found = parts(&earlier, &later);
        if found.len() == 1 {
            return found
                .pop()
                .map(|part| Self {
                    before,
                    after,
                    lines: part.alignment,
                    apart: None,
                })
                .into_iter()
                .collect();
        }
        found
            .into_iter()
            .map(|part| Self {
                before: within(&before, part.before),
                after: within(&after, part.after),
                lines: part.alignment,
                apart: Some((part.before, part.after)),
            })
            .collect()
    }

    /// The rows both versions hold.
    fn pairs(&self) -> impl Iterator<Item = (&Row<'a>, &Row<'a>)> {
        self.lines.rows.iter().filter_map(|line| match *line {
            Line::Kept(i, j) | Line::Moved(i, j) => Some((&self.before[i], &self.after[j])),
            _ => None,
        })
    }

    /// Where the rows moved, and the columns.
    fn moved(&self) -> (HashMap<u32, u32>, HashMap<u32, u32>) {
        let rows = self.lines.rows.iter().filter_map(|line| match *line {
            Line::Moved(i, j) => Some((self.before[i].row, self.after[j].row)),
            _ => None,
        });
        (rows.collect(), self.lines.moved.iter().copied().collect())
    }
}

/// How many values two lines share, one held twice counted twice.
fn shared(a: &[String], b: &[String]) -> usize {
    let mut left: HashMap<&str, usize> = HashMap::default();
    for value in a {
        *left.entry(value).or_default() += 1;
    }
    b.iter()
        .filter(|value| {
            left.get_mut(value.as_str())
                .is_some_and(|count| match count {
                    0 => false,
                    _ => {
                        *count -= 1;
                        true
                    }
                })
        })
        .count()
}

/// The lines inserted and deleted between those `kept`, by their numbers from
/// and to. Between two of them only the difference tells: whether the lines
/// there are others or the same is not known to a formula.
fn shifts(kept: &BTreeMap<u32, u32>, removed: &[u32], added: &[u32]) -> excel::Shifts {
    let mut shifts = vec![];
    let (mut from, mut to) = (0, 0);
    let next = |lines: &[u32], after: u32, end: u32| {
        let first = lines.get(lines.partition_point(|line| *line <= after));
        first.filter(|line| **line < end).map(|line| line - after)
    };
    for (&old, &new) in kept {
        // Lines that pass one another are no shift.
        if new <= to {
            continue;
        }
        let (gone, come) = (old - from, new - to);
        let first = match come > gone {
            true => next(added, to, new),
            false => next(removed, from, old),
        };
        if gone != come {
            shifts.push(excel::Shift {
                at: from + first.unwrap_or(1).min(come.min(gone)),
                removed: gone.saturating_sub(come),
                added: come.saturating_sub(gone),
            });
        }
        (from, to) = (old, new);
    }
    excel::Shifts::new(shifts)
}

/// How the rows and columns of a sheet, whose tables are `tables`, went. A row
/// moved is one deleted and one inserted to those it left and came between.
fn followed(tables: &[Aligned<'_>]) -> excel::Followed {
    let mut followed = excel::Followed::default();
    let mut columns: (BTreeMap<u32, u32>, Vec<u32>, Vec<u32>) = Default::default();
    for table in tables {
        let (before, after) = (&table.before, &table.after);
        let mut kept = BTreeMap::new();
        let (mut removed, mut added) = (vec![], vec![]);
        for line in &table.lines.rows {
            match *line {
                Line::Kept(i, j) => {
                    kept.insert(before[i].row, after[j].row);
                }
                Line::Moved(i, j) => {
                    removed.push(before[i].row);
                    added.push(after[j].row);
                }
                Line::Removed(i) => removed.push(before[i].row),
                Line::Added(j) => added.push(after[j].row),
            }
        }
        removed.sort_unstable();
        let band = table.apart.map(|(before, _)| before);
        let rows = shifts(&kept, &removed, &added);
        followed.rows.push((band, rows));
        let moved = &table.lines.moved;
        let kept = table.lines.columns.iter().flatten();
        let kept = kept.map(|(from, to)| (*from, *to));
        columns.0.extend(kept.filter(|pair| !moved.contains(pair)));
        columns.1.extend(&table.lines.removed);
        columns.1.extend(moved.iter().map(|pair| pair.0));
        columns.2.extend(&table.lines.added);
        columns.2.extend(moved.iter().map(|pair| pair.1));
    }
    columns.1.sort_unstable();
    columns.2.sort_unstable();
    followed.columns = shifts(&columns.0, &columns.1, &columns.2);
    // A row of one table alone is no row of the sheet to follow.
    if let [sheet] = tables {
        (followed.moved_rows, followed.moved_columns) = sheet.moved();
    }
    followed
}

/// The cells of a row in the two versions that are one cell.
fn cell_pairs<'a>(
    before: &Row<'a>,
    after: &Row<'a>,
    alignment: &Alignment,
) -> Vec<(Option<Cell<'a>>, Option<Cell<'a>>)> {
    let Some(kept) = &alignment.columns else {
        // The columns of a page are those of each table on it: the cells of
        // a row are aligned by themselves.
        let values = |row: &Row<'_>| -> Vec<Vec<String>> {
            row.cells.iter().map(|(_, cell)| vec![key(*cell)]).collect()
        };
        return align(&values(before), &values(after))
            .into_iter()
            .map(|step| match step {
                Step::Pair(i, j) => (Some(before.cells[i].1), Some(after.cells[j].1)),
                Step::Delete(i) => (Some(before.cells[i].1), None),
                Step::Insert(j) => (None, Some(after.cells[j].1)),
            })
            .collect();
    };
    let mut pairs: BTreeMap<(u32, u8), (Option<Cell<'a>>, Option<Cell<'a>>)> = BTreeMap::new();
    for (column, cell) in &before.cells {
        if let Some(to) = kept.get(column) {
            pairs.entry((*to, 1)).or_default().0 = Some(*cell);
        } else if !alignment.removed.contains(column) {
            pairs.entry((*column, 0)).or_default().0 = Some(*cell);
        }
    }
    for (column, cell) in &after.cells {
        if !alignment.added.contains(column) {
            pairs.entry((*column, 1)).or_default().1 = Some(*cell);
        }
    }
    pairs.into_values().collect()
}

/// The pairs of sheets compared with each other, those of no counterpart
/// alone, in the order of the later version, the removed ones last.
fn sheet_pairs(before: &[Sheet], after: &[Sheet]) -> Result<Vec<(Option<usize>, Option<usize>)>> {
    let of_name = |sheets: &[Sheet], name: &Value| sheets.iter().position(|s| s["name"] == *name);
    let mut found: Vec<Option<usize>> = after
        .iter()
        .map(|sheet| of_name(before, &sheet["name"]))
        .collect();
    let mut left: Vec<usize> = (0..before.len())
        .filter(|at| !found.contains(&Some(*at)))
        .collect();
    let unsaved = {
        let new = (0..after.len()).filter(|at| found[*at].is_none());
        let unpaired = left.iter().map(|at| &before[*at]);
        let mut cells = unpaired
            .chain(new.map(|at| &after[at]))
            .flat_map(|sheet| &sheet.cells);
        cells.any(uncalculated)
    };
    // The rows of a sheet, and its cells with their columns.
    // Results not saved in one of the versions tell no sheet from another.
    let read = |sheets: &[Sheet], at: usize| -> Result<(Vec<String>, Vec<String>)> {
        let (mut whole, mut cells) = (vec![], vec![]);
        for mut row in rows(sheets, &[at])? {
            if unsaved {
                (row.cells).retain(|(_, cell)| cell.kind() != CellKind::Formula);
                if row.cells.is_empty() {
                    continue;
                }
            }
            let values: Vec<String> = row.cells.iter().map(|(_, cell)| key(*cell)).collect();
            whole.push(values.join("\n"));
            let columns = row.cells.iter().map(|(column, _)| *column);
            cells.extend(
                columns
                    .zip(&values)
                    .map(|(at, value)| format!("{at} {value}")),
            );
        }
        Ok((whole, cells))
    };
    let share = |old: &[String], new: &[String]| {
        shared(old, new) as f64 / old.len().max(new.len()).max(1) as f64
    };
    let mut alike: Vec<(f64, usize, usize)> = vec![];
    if !left.is_empty() && found.contains(&None) {
        let earlier = left.iter().map(|at| Ok((*at, read(before, *at)?)));
        let earlier = earlier.collect::<Result<Vec<_>>>()?;
        for at in (0..after.len()).filter(|at| found[*at].is_none()) {
            let new = read(after, at)?;
            for (old_at, old) in &earlier {
                let (rows, cells) = (share(&old.0, &new.0), share(&old.1, &new.1));
                if rows >= RENAMED_ROWS || cells >= RENAMED_CELLS {
                    alike.push((rows.max(cells), at, *old_at));
                }
            }
        }
    }
    // The most alike first: sheets written on one form are like each other.
    alike.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, at, old_at) in alike {
        if found[at].is_none() && left.contains(&old_at) {
            found[at] = Some(old_at);
            left.retain(|at| *at != old_at);
        }
    }
    Ok(found
        .into_iter()
        .enumerate()
        .map(|(at, old)| (old, Some(at)))
        .chain(left.into_iter().map(|at| (Some(at), None)))
        .collect())
}

/// The places of the pages read as one, in the earlier version and the later.
type Pages = (Vec<usize>, Vec<usize>);

/// The pages of a document that are read as one: its slides, their notes, the
/// pages of a PDF. A page added or a line gone to the next page moves the
/// rest, which is no change of it.
fn page_groups(before: &[Sheet], after: &[Sheet]) -> Result<Vec<Pages>> {
    let mut groups: Vec<(String, Pages)> = vec![];
    for (later, sheets) in [(false, before), (true, after)] {
        for (at, sheet) in sheets.iter().enumerate() {
            let kind = string(&sheet["name"])?.trim_end_matches(|c: char| c.is_ascii_digit());
            let group = match groups.iter().position(|(name, _)| name == kind) {
                Some(group) => group,
                None => {
                    groups.push((kind.to_owned(), Default::default()));
                    groups.len() - 1
                }
            };
            let (old, new) = &mut groups[group].1;
            if later { new } else { old }.push(at);
        }
    }
    Ok(groups.into_iter().map(|(_, group)| group).collect())
}

impl Version {
    /// The text the cell shows.
    fn shown(&self, cell: Cell<'_>) -> String {
        excel::number_format::display(&cell.value().to_json(), cell.number_format(), self.date1904)
    }

    /// The cells as pairs of address and text.
    fn listed<'c>(&self, cells: impl Iterator<Item = Cell<'c>>) -> Value {
        cells
            .map(|cell| json!([cell.address(), self.shown(cell)]))
            .collect()
    }

    fn name(&self, sheet: usize) -> &Value {
        &self.sheets[sheet]["name"]
    }
}

/// Compares two versions, collecting the changes in `items`.
struct Comparison<'a> {
    before: &'a Version,
    after: &'a Version,
    before_headings: Headings<'a>,
    after_headings: Headings<'a>,
    /// The rows of the earlier version the later ones are, each by its sheet
    /// and number.
    earlier: HashMap<(usize, u32), (usize, u32)>,
    /// The rows of the earlier version that are still there.
    kept: HashSet<(usize, u32)>,
    /// How the rows and columns of the earlier sheets went, by their names in
    /// lower case, for the formulas that refer to them.
    followed: HashMap<String, excel::Followed>,
    /// The sheets renamed.
    renamed: excel::SheetsFollowed,
    items: Vec<Value>,
    course: Course,
}

impl<'a> Comparison<'a> {
    fn new(before: &'a Version, after: &'a Version) -> Self {
        Self {
            before,
            after,
            before_headings: Headings::new(before),
            after_headings: Headings::new(after),
            earlier: HashMap::default(),
            kept: HashSet::default(),
            followed: HashMap::default(),
            renamed: excel::SheetsFollowed::default(),
            items: vec![],
            course: Course::new(after),
        }
    }

    fn workbooks(&mut self) -> Result<()> {
        let (before, after) = (self.before, self.after);
        let mut compared = vec![];
        let mut renamed = vec![];
        let mut sheets = BTreeMap::new();
        // Every sheet is aligned before one is told: a formula refers to
        // the rows and columns of others.
        for (old, new) in sheet_pairs(&before.sheets, &after.sheets)? {
            let Some((old, new)) = old.zip(new) else {
                if let Some(old) = old {
                    sheets.insert(string(before.name(old))?.to_owned(), None);
                }
                compared.push((old, new, None));
                continue;
            };
            let (from, to) = (string(before.name(old))?, string(after.name(new))?);
            sheets.insert(from.to_owned(), Some(to.to_owned()));
            if from != to {
                renamed.push((from, to));
            }
            let tables =
                Aligned::sheet(rows(&before.sheets, &[old])?, rows(&after.sheets, &[new])?);
            let name = string(before.name(old))?;
            self.followed.insert(name.to_lowercase(), followed(&tables));
            for table in &tables {
                self.course.add(before, after, table);
            }
            compared.push((Some(old), Some(new), Some(tables)));
        }
        self.course.sheets = Some(sheets);
        self.renamed = excel::SheetsFollowed::renamed(renamed);
        for (old, new, tables) in compared {
            match (old, new, tables) {
                (Some(old), Some(new), Some(tables)) => {
                    let (from, to) = (before.name(old), after.name(new));
                    if from != to {
                        self.items
                            .push(json!({"kind":"sheet_renamed","sheet":to,"before":from}));
                    }
                    for table in &tables {
                        self.sheets(table)?;
                    }
                    self.comments(old, new, &tables)?;
                    self.shapes(&[old], &[new])?;
                }
                // Told by its name and size: it is read whole in its original.
                (None, Some(new), _) => {
                    let rows = rows(&after.sheets, &[new])?.len();
                    self.items
                        .push(json!({"kind":"sheet_added","sheet":after.name(new),"rows":rows}));
                }
                (Some(old), ..) => {
                    let rows = rows(&before.sheets, &[old])?.len();
                    self.items
                        .push(json!({"kind":"sheet_removed","sheet":before.name(old),"rows":rows}));
                }
                (None, None, _) => {}
            }
        }
        Ok(())
    }

    fn pages(&mut self) -> Result<()> {
        for (old, new) in page_groups(&self.before.sheets, &self.after.sheets)? {
            let lines = Aligned::pages(
                rows(&self.before.sheets, &old)?,
                rows(&self.after.sheets, &new)?,
            );
            self.course.add(self.before, self.after, &lines);
            self.sheets(&lines)?;
            self.shapes(&old, &new)?;
        }
        Ok(())
    }

    /// The changes of the columns and rows of a sheet, or of pages read as one.
    fn sheets(&mut self, aligned: &Aligned<'_>) -> Result<()> {
        let (before, after) = (self.before, self.after);
        let lines = &aligned.lines;
        for (old, new) in aligned.pairs() {
            let old = (old.sheet, old.row);
            self.earlier.insert((new.sheet, new.row), old);
            self.kept.insert(old);
        }
        for column in &lines.removed {
            let cells = aligned.pairs().filter_map(|(row, _)| row.at(*column));
            self.items.push(json!({"kind":"column_removed",
                "sheet":before.name(aligned.before[0].sheet),
                "column":excel::column_name(*column)?,"cells":before.listed(cells)}));
        }
        for column in &lines.added {
            let cells = aligned.pairs().filter_map(|(_, row)| row.at(*column));
            self.items.push(json!({"kind":"column_added",
                "sheet":after.name(aligned.after[0].sheet),
                "column":excel::column_name(*column)?,"cells":after.listed(cells)}));
        }
        for (from, to) in &lines.moved {
            let heading = aligned.pairs().find_map(|(_, row)| row.at(*to));
            self.items.push(json!({"kind":"column_moved",
                "sheet":after.name(aligned.after[0].sheet),
                "column":excel::column_name(*to)?,"column_before":excel::column_name(*from)?,
                "heading":heading.map(|cell| after.shown(cell))}));
        }
        let first = self.items.len();
        let anew = self.numbered_anew(aligned)?;
        for line in &lines.rows {
            let (kind, version, row) = match *line {
                Line::Kept(i, j) => {
                    self.row(&aligned.before[i], &aligned.after[j], lines, &anew, false)?;
                    continue;
                }
                Line::Moved(i, j) => {
                    self.row(&aligned.before[i], &aligned.after[j], lines, &anew, true)?;
                    continue;
                }
                Line::Removed(i) => ("row_removed", before, &aligned.before[i]),
                Line::Added(j) => ("row_added", after, &aligned.after[j]),
            };
            let mut item = json!({"kind":kind,"sheet":version.name(row.sheet),"row":row.row,
                "cells":version.listed(row.cells.iter().map(|(_, cell)| *cell))});
            let names = match kind {
                "row_removed" => &mut self.before_headings,
                _ => &mut self.after_headings,
            };
            if let Some(group) = names.group(row)? {
                item["group"] = group;
            }
            self.items.push(item);
        }
        if let Some((_, (from, to))) = aligned.apart {
            // The other cells of these rows are of other tables.
            let used = aligned
                .after
                .iter()
                .flat_map(|row| row.cells.iter().map(|(at, _)| *at));
            let to = used.max().unwrap_or(from).min(to);
            let columns = format!("{}:{}", excel::column_name(from)?, excel::column_name(to)?);
            for item in &mut self.items[first..] {
                item["columns"] = json!(columns);
            }
        }
        Ok(())
    }

    /// The columns that number the rows and do so anew, as when a row put
    /// among them moved every number after it: each is told once, and the rows
    /// not for that alone.
    fn numbered_anew(&mut self, aligned: &Aligned<'_>) -> Result<BTreeSet<u32>> {
        let mut anew = BTreeSet::new();
        for column in &aligned.lines.numbered {
            let mut cells = vec![];
            for (old, new) in aligned.pairs() {
                for (a, b) in cell_pairs(old, new, &aligned.lines) {
                    let (Some(a), Some(b)) = (a, b) else { continue };
                    let own = new
                        .cells
                        .iter()
                        .any(|(at, cell)| at == column && cell.address() == b.address());
                    if own
                        && key(a) != key(b)
                        && uncalculated(a) == uncalculated(b)
                        && a.formula().is_some() == b.formula().is_some()
                    {
                        cells.push((old, new, a, b));
                    }
                }
            }
            if cells.len() < NUMBERED_ANEW {
                continue;
            }
            let (old, new, was, first) = cells[0];
            let mut item = json!({"kind":"column_renumbered","sheet":self.after.name(new.sheet),
                "column":excel::column_name(*column)?});
            if let Some(heading) =
                self.heading((old, Some(was)), (new, Some(first)), &aligned.lines)?
            {
                item["heading"] = json!(heading);
            }
            item["cells"] = cells
                .iter()
                .map(|(_, _, a, b)| {
                    json!([b.address(), self.before.shown(*a), self.after.shown(*b)])
                })
                .collect();
            self.items.push(item);
            anew.insert(*column);
        }
        Ok(anew)
    }

    /// The change of a row, none when it is where and as it was. A number
    /// given `anew` in one of those columns is told with the others there.
    fn row(
        &mut self,
        old: &Row<'_>,
        new: &Row<'_>,
        lines: &Alignment,
        anew: &BTreeSet<u32>,
        moved: bool,
    ) -> Result<()> {
        let mut changes = vec![];
        for (a, b) in cell_pairs(old, new, lines) {
            let Some(change) = self.cell((old, a), (new, b), lines)? else {
                continue;
            };
            let numbered = a.is_some()
                && change.get("formula_after").is_none()
                && match b {
                    Some(cell) => anew.contains(&excel::coordinate(cell.address())?.0),
                    None => false,
                };
            if !numbered {
                let numbers = |cell: Cell<'_>| -> Result<bool> {
                    let column = excel::coordinate(cell.address())?.0;
                    Ok(cell.formula().is_none() && lines.numbered.contains(&column))
                };
                let mut change = change;
                if let (Some(_), Some(cell)) = (a, b)
                    && numbers(cell)?
                {
                    // Too few to be told once, but no edit of the row.
                    change["renumbered"] = json!(true);
                }
                changes.push(change);
            }
        }
        if changes.is_empty() && !moved {
            return Ok(());
        }
        let kind = if moved { "row_moved" } else { "row_changed" };
        let mut item = json!({"kind":kind,"sheet":self.after.name(new.sheet),"row":new.row});
        if !changes.is_empty() {
            item["changes"] = json!(changes);
        }
        if moved || old.row != new.row {
            item["row_before"] = json!(old.row);
        }
        if self.before.name(old.sheet) != self.after.name(new.sheet) && old.sheet != new.sheet {
            item["sheet_before"] = self.before.name(old.sheet).clone();
        }
        // The whole row tells whose the change is, unless it is the change.
        if moved || new.cells.len() > 1 {
            item["cells"] = self.after.listed(new.cells.iter().map(|(_, cell)| *cell));
        }
        if let Some(group) = self.after_headings.group(new)? {
            item["group"] = group;
        }
        self.items.push(item);
        Ok(())
    }

    /// The headings of a cell that is in both rows, or in one. Below a blank
    /// row put into a table, the later version reads as another table: one
    /// without headings, or with a record for them. The cell keeps those it
    /// had.
    fn heading(
        &mut self,
        (old_row, old): (&Row<'_>, Option<Cell<'_>>),
        (new_row, new): (&Row<'_>, Option<Cell<'_>>),
        lines: &Alignment,
    ) -> Result<Option<String>> {
        let before = match (old, new) {
            (Some(cell), _) => {
                let heading = self.before_headings.of(old_row.sheet, cell.address())?;
                heading.cloned()
            }
            // One blank before, where the columns are the same.
            (None, Some(cell)) => {
                let column = excel::coordinate(cell.address())?.0;
                if lines.later_column(column) == Some(column) {
                    let row = (old_row.sheet, old_row.row);
                    self.before_headings.blank(row, column)?
                } else {
                    None
                }
            }
            (None, None) => None,
        };
        let after = match new {
            Some(cell) => {
                let heading = self.after_headings.of(new_row.sheet, cell.address())?;
                heading.cloned()
            }
            None => None,
        };
        if let Some(Heading { text, row }) = after {
            let later = (new_row.sheet, row);
            let taken = match self.earlier.get(&later) {
                Some(&earlier) => self.before_headings.record(earlier)?,
                // A record put in below the blank row, the headings above it
                // being there yet.
                None => {
                    before.as_ref().is_some_and(|own| {
                        own.row != old_row.row && self.kept.contains(&(old_row.sheet, own.row))
                    }) && self.after_headings.apart(later)?
                }
            };
            if !taken {
                return Ok(Some(text));
            }
        }
        Ok(before.map(|own| own.text))
    }

    /// The change of a cell between two rows that are one, none when it holds
    /// what it did. `cell` is where it is in the later version, one cleared
    /// too; where the columns do not tell that, as on a page, only
    /// `cell_before`, where it was, is told.
    fn cell(
        &mut self,
        (old_row, old): (&Row<'_>, Option<Cell<'_>>),
        (new_row, new): (&Row<'_>, Option<Cell<'_>>),
        lines: &Alignment,
    ) -> Result<Option<Value>> {
        let old_sheet = old_row.sheet;
        let formula = |cell: Option<Cell<'_>>| cell.and_then(|c| c.formula().map(str::to_owned));
        let (was, is) = (formula(old), formula(new));
        let moved = match (&was, &is) {
            (Some(was), Some(is)) => {
                let sheet = string(self.before.name(old_sheet))?;
                excel::formula_followed(was, is, sheet, &self.followed, &self.renamed)
                    .unwrap_or(was == is)
            }
            (None, None) => true,
            _ => false,
        };
        let value = |cell: Option<Cell<'_>>| cell.map_or(Value::Null, |c| c.value().to_json());
        let (x, y) = (value(old), value(new));
        if x == y && moved {
            return Ok(None);
        }
        // A result one of the two does not have tells no change.
        if moved && old.is_some_and(uncalculated) != new.is_some_and(uncalculated) {
            return Ok(None);
        }
        let mut change = json!({});
        let place = match (old, new) {
            (_, Some(new)) => Some(new.address().to_owned()),
            (Some(old), None) => match lines.later_column(excel::coordinate(old.address())?.0) {
                // What another cell holds is not what was cleared.
                Some(column) if new_row.at(column).is_none() => {
                    Some(format!("{}{}", excel::column_name(column)?, new_row.row))
                }
                _ => None,
            },
            (None, None) => None,
        };
        if let Some(place) = &place {
            change["cell"] = json!(place);
        }
        if let Some(old) = old
            && place.as_deref() != Some(old.address())
        {
            change["cell_before"] = json!(old.address());
        }
        if let Some(heading) = self.heading((old_row, old), (new_row, new), lines)? {
            change["heading"] = json!(heading);
        }
        let shown = |version: &Version, cell: Option<Cell<'_>>| {
            cell.map_or(Value::Null, |cell| json!(version.shown(cell)))
        };
        let (mut a, mut b) = (shown(self.before, old), shown(self.after, new));
        if x != y && a == b {
            // Shown alike, as a number rounded or written as text.
            (a, b) = (x, y);
        }
        change["before"] = a;
        change["after"] = b;
        if moved && is.is_some() {
            // Its formula is as it was: what it reads has changed.
            change["recalculated"] = json!(true);
        }
        if !moved {
            change["formula_before"] = json!(was);
            change["formula_after"] = json!(is);
            if was == is {
                change["detail"] = json!(
                    "The formula is written as it was, but the cells it refers to have moved: it now reads others."
                );
            }
        }
        Ok(Some(change))
    }

    /// The changes of the comments of a sheet, those on a cell together.
    fn comments(&mut self, old: usize, new: usize, tables: &[Aligned<'_>]) -> Result<()> {
        let moved: Vec<HashMap<u32, u32>> = tables
            .iter()
            .map(|table| table.pairs().map(|(a, b)| (a.row, b.row)).collect())
            .collect();
        let removed: Vec<BTreeSet<u32>> = tables
            .iter()
            .map(|table| {
                let lines = table.lines.rows.iter();
                lines
                    .filter_map(|line| match *line {
                        Line::Removed(i) => Some(table.before[i].row),
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        // Those of a row removed went with it, whatever is there now.
        let mut gone = vec![];
        let mut read = |sheet: &Sheet, moves: bool| -> Result<BTreeMap<(u32, u32), Vec<String>>> {
            let mut comments: BTreeMap<_, Vec<String>> = BTreeMap::new();
            for comment in sheet["comments"].as_array().into_iter().flatten() {
                let (mut column, mut row) = excel::coordinate(string(&comment["address"])?)?;
                if moves {
                    let own = tables.iter().position(|table| match table.apart {
                        Some(((first, last), _)) => first <= column && column <= last,
                        None => true,
                    });
                    let own = own.unwrap_or_default();
                    if removed[own].contains(&row) {
                        gone.push(json!({"kind":"comment_removed","sheet":self.after.name(new),
                            "cell_before":comment["address"],"before":comment["text"],"after":null}));
                        continue;
                    }
                    row = moved[own].get(&row).copied().unwrap_or(row);
                    let columns = tables[own].lines.columns.as_ref();
                    column = columns
                        .and_then(|columns| columns.get(&column).copied())
                        .unwrap_or(column);
                }
                let text = comment["text"].as_str().unwrap_or_default().to_owned();
                comments.entry((row, column)).or_default().push(text);
            }
            Ok(comments)
        };
        let before = read(&self.before.sheets[old], true)?;
        let after = read(&self.after.sheets[new], false)?;
        self.items.append(&mut gone);
        for at in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
            let (a, b) = (before.get(at), after.get(at));
            if a == b {
                continue;
            }
            let kind = match (a, b) {
                (None, _) => "comment_added",
                (_, None) => "comment_removed",
                _ => "comment_changed",
            };
            let text = |texts: Option<&Vec<String>>| texts.map(|texts| texts.join("\n"));
            self.items
                .push(json!({"kind":kind,"sheet":self.after.name(new),
                "cell":format!("{}{}", excel::column_name(at.1)?, at.0),
                "before":text(a),"after":text(b)}));
        }
        Ok(())
    }

    /// The changes of the texts of shapes: a shape keeps its ID while it is
    /// edited, and one of the same text is itself under another ID.
    fn shapes(&mut self, old: &[usize], new: &[usize]) -> Result<()> {
        type Shapes = Vec<(String, String, Value)>;
        let read = |version: &Version, of: &[usize]| -> Result<Shapes> {
            let mut shapes = vec![];
            for &at in of {
                for (id, shape) in shape_texts(&version.sheets[at].fields)? {
                    let text = string(&shape["text"])?.to_owned();
                    shapes.push((id, text, version.name(at).clone()));
                }
            }
            Ok(shapes)
        };
        let (mut before, mut after) = (read(self.before, old)?, read(self.after, new)?);
        before.retain(|(_, text, _)| {
            let same = after.iter().position(|(_, other, _)| other == text);
            if let Some(at) = same {
                after.remove(at);
            }
            same.is_none()
        });
        for (id, text, sheet) in before {
            let same = after.iter().position(|(other, ..)| *other == id);
            self.items.push(match same {
                Some(at) => {
                    let (_, now, sheet) = after.remove(at);
                    json!({"kind":"shape_changed","sheet":sheet,"before":text,"after":now})
                }
                None => json!({"kind":"shape_removed","sheet":sheet,"before":text,"after":null}),
            });
        }
        for (_, text, sheet) in after {
            self.items
                .push(json!({"kind":"shape_added","sheet":sheet,"before":null,"after":text}));
        }
        Ok(())
    }

    /// The pictures only one version shows, told apart by their bytes.
    fn pictures(&mut self) {
        let mut later: Vec<&Picture> = self.after.pictures.iter().collect();
        let mut told = |kind: &str, picture: &Picture| {
            let mut item = json!({"kind":kind});
            for (key, value) in picture.place.as_object().into_iter().flatten() {
                item[key] = value.clone();
            }
            self.items.push(item);
        };
        for picture in &self.before.pictures {
            match later.iter().position(|p| p.sha256 == picture.sha256) {
                Some(at) => {
                    later.remove(at);
                }
                None => told("picture_removed", picture),
            }
        }
        for picture in later {
            told("picture_added", picture);
        }
    }
}

/// What a format is compared as: originals of one family hold the same parts.
pub(super) fn family(format: &str) -> &str {
    use crate::document_source::{EXCEL_FORMATS, HTML_FORMATS, POWERPOINT_FORMATS, WORD_FORMATS};
    for (name, formats) in [
        ("Excel", EXCEL_FORMATS),
        ("Word", WORD_FORMATS),
        ("PowerPoint", POWERPOINT_FORMATS),
        ("HTML", HTML_FORMATS),
    ] {
        if formats.contains(&format) {
            return name;
        }
    }
    format
}

/// An original to compare, its bytes read and its content when first needed:
/// one between two others is compared with both.
pub(super) struct Opened {
    path: PathBuf,
    pub id: String,
    hash: String,
    /// When and by whom Office saved it last, where it says so.
    pub saved: (Option<String>, Option<String>),
    raw: Slot<Vec<u8>>,
    version: OnceCell<Version>,
}

impl Opened {
    fn version(&self, limits: &crate::project::AssetLimits) -> Result<&Version> {
        if self.version.get().is_none() {
            let version = read_version(&self.path, self.raw.take(), limits)
                .map_err(|error| unread(&self.id, error))?;
            let _ = self.version.set(version);
        }
        self.version.get().context("the original was read")
    }
}

/// What one original changed of another, and where its rows are in it.
#[derive(Default)]
pub(super) struct Compared {
    pub changes: Vec<Value>,
    pub course: Course,
    /// Why there are no changes.
    pub detail: Option<&'static str>,
}

/// When and by whom an Office package was saved last, as Office wrote it into
/// it (`docProps/core.xml`); a copy of the file keeps both.
fn saved(raw: &[u8]) -> (Option<String>, Option<String>) {
    let read = || -> Option<(Option<String>, Option<String>)> {
        let mut package = crate::document_source::office_archive(raw).ok()?;
        let mut part = package.by_name("docProps/core.xml").ok()?;
        let bytes = crate::document_source::read_entry(&mut part).ok()?;
        let xml = String::from_utf8(bytes).ok()?;
        let xml = roxmltree::Document::parse(&xml).ok()?;
        let of = |name: &str| {
            xml.root_element()
                .children()
                .find(|node| node.tag_name().name() == name)
                .and_then(|node| node.text())
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
        };
        Some((of("modified"), of("lastModifiedBy")))
    };
    read().unwrap_or_default()
}

/// How many of the changes there are of each kind.
pub fn changes_counted(changes: &[Value]) -> Value {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for change in changes {
        *counts
            .entry(change["kind"].as_str().unwrap_or(""))
            .or_default() += 1;
    }
    json!(counts)
}

impl Store {
    /// What the original `after` changed of the original `before`: `changes`,
    /// in the order of `after`, with the two under `before` and `after`.
    /// Neither needs to be imported, and nothing but a cache is written.
    pub fn compare_originals(&self, before: &Path, after: &Path) -> Result<Value> {
        let (before, before_id) = self.resolve(before)?;
        let (after, after_id) = self.resolve(after)?;
        ensure!(
            before.is_file() && after.is_file(),
            "compare takes two originals, not folders"
        );
        ensure!(
            before != after,
            "{before_id} is given twice: name the earlier original, then the later one"
        );
        let [before, after] =
            [(before, before_id), (after, after_id)].map(|(path, id)| self.opened(&path, &id));
        let (before, after) = (before?, after?);
        let compared = self.compared(&before, &after, result_cache::KEPT)?;
        let mut result = json!({"before":before.id,"after":after.id,"changes":compared.changes});
        if let Some(detail) = compared.detail {
            result["detail"] = json!(detail);
        }
        Ok(result)
    }

    /// Reads the bytes of an original to compare, which compare can read.
    pub(super) fn opened(&self, path: &Path, id: &str) -> Result<Opened> {
        self.ensure_comparable(path, id)?;
        let raw = crate::data::read_original(path)?;
        Ok(Opened {
            path: path.to_owned(),
            id: id.to_owned(),
            hash: hash(&raw),
            saved: saved(&raw),
            raw: Slot::new(raw),
            version: OnceCell::new(),
        })
    }

    /// What `after` changed of `before`, saved with the newest `kept` others.
    pub(super) fn compared(
        &self,
        before: &Opened,
        after: &Opened,
        kept: usize,
    ) -> Result<Compared> {
        let families = [before, after].map(|original| extension(&original.path));
        ensure!(
            family(&families[0]) == family(&families[1]),
            "{} and {} are in different formats; compare takes two of one application",
            before.id,
            after.id
        );
        if before.hash == after.hash {
            return Ok(Compared {
                detail: Some(SAME),
                ..Compared::default()
            });
        }
        // The names tell how the bytes are read; the limits, which pictures.
        let limits = self.asset_limits()?;
        let config = hash(&fs::read(under(&self.arp, "config.yml")?)?);
        let inputs = json!({"formats":families,"hashes":[before.hash,after.hash],"config":config});
        let mut found = self.cached_result("compare", &inputs, kept, || {
            let mut comparison = Comparison::new(before.version(&limits)?, after.version(&limits)?);
            if family(&families[0]) == "Excel" {
                comparison.workbooks()?;
            } else {
                comparison.pages()?;
            }
            comparison.pictures();
            Ok(json!({"changes":comparison.items,"course":comparison.course}))
        })?;
        let changes: Vec<Value> = serde_json::from_value(found["changes"].take())?;
        Ok(Compared {
            detail: changes.is_empty().then_some(NOT_COMPARED),
            changes,
            course: serde_json::from_value(found["course"].take())?,
        })
    }

    /// Refuses an original import does not read as it is.
    pub(super) fn ensure_comparable(&self, path: &Path, id: &str) -> Result<()> {
        let ext = extension(path);
        if let Some(replacement) = crate::document_source::binary_office_replacement(&ext) {
            bail!(
                "{id} is in a binary Office format, which compare does not read: save it in Office as {replacement} below the sources folder and compare that copy, or with the user's approval convert it with documents convert --approved-by"
            );
        }
        let formats = crate::document_source::input_formats();
        ensure!(
            formats.contains(&ext.as_str()),
            "{id}: compare supports .{}",
            formats.join("/.")
        );
        if crate::document_source::is_text_original(&ext) {
            self.text_original_limit()?
                .ensure_within(id, fs::metadata(path)?.len())?;
        }
        if let Some(protected) = self.protection_of(path, id)? {
            return Err(anyhow::Error::from(protected).context(format!("{id} was not compared")));
        }
        Ok(())
    }
}

/// Why the original `id` was not read, telling which of the two it is.
fn unread(id: &str, error: anyhow::Error) -> anyhow::Error {
    let Some(payload) = crate::data::rejection(&error) else {
        return error.context(format!("{id} could not be read"));
    };
    let mut payload = payload.clone();
    payload["message"] = json!(format!(
        "{id}: {}",
        payload["message"].as_str().unwrap_or("could not be read")
    ));
    Rejection(payload).into()
}

/// Reads the original at `path`, of the bytes `raw`, for comparison. The words
/// in its pictures are not read.
fn read_version(
    path: &Path,
    raw: Vec<u8>,
    limits: &crate::project::AssetLimits,
) -> Result<Version> {
    let mut source = Source::from_bytes(path, raw)?;
    let mut pictures = vec![];
    let mut date1904 = false;
    if let Source::Excel(book) = &mut source {
        book.hold_filled()?;
        date1904 = book.date1904;
        for sheet in &book.sheets {
            for drawing in array(&sheet["drawings"])? {
                if let Some(part) = drawing["image"]["part"].as_str() {
                    pictures.push(Picture {
                        sha256: hash(&book.parts[part]),
                        place: json!({"sheet":sheet["name"],"picture":drawing["image"]["asset"]}),
                    });
                }
            }
        }
    }
    let images = source.image_assets(limits)?;
    for (name, bytes) in &images.files {
        let mut place = json!({"picture":name});
        if let Some(pages) = images.pages.get(name) {
            place["pages"] = json!(pages);
        }
        pictures.push(Picture {
            sha256: hash(bytes),
            place,
        });
    }
    let (sheets, _) = source.into_extraction()?;
    Ok(Version {
        sheets,
        date1904,
        pictures,
    })
}

/// A text as a cell of a Markdown table holds it.
pub(super) fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace("\r\n", "\n")
        .replace(['\n', '\r'], "<br>")
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => escaped(text),
        other => escaped(&other.to_string()),
    }
}

/// The labels of the group a row is in and its first values, which are most
/// often what names it.
pub(super) fn row_named(group: &Value, cells: &Value) -> String {
    let texts = |cells: &Value| -> Vec<String> {
        let cells = cells.as_array().into_iter().flatten();
        cells
            .filter_map(|cell| cell[1].as_str())
            .filter(|text| !text.trim().is_empty() && text.chars().count() <= 30)
            .take(3)
            .map(escaped)
            .collect()
    };
    [texts(group), texts(cells)].concat().join(" / ")
}

/// A change as a report tells it, on a line for each cell changed.
pub(super) struct Told {
    pub change: String,
    pub place: String,
    pub heading: String,
    pub before: String,
    pub after: String,
}

/// The changes [`Store::compare_originals`] gives as a report to read or to
/// paste into a table: a table for each sheet, a line for each cell changed
/// and each row added or removed.
pub fn comparison_report(result: &Value) -> Result<String> {
    let mut out = format!(
        "# 変更内容\n\n- 変更前: {}\n- 変更後: {}\n",
        text(&result["before"]),
        text(&result["after"])
    );
    if let Some(detail) = result["detail"].as_str() {
        out.push_str(&format!("\n{detail}\n"));
    }
    out.push_str(&changes_by_sheet(array(&result["changes"])?, "##")?);
    Ok(out)
}

/// The changes in a table for each sheet, under headings that start with
/// `level`.
pub(super) fn changes_by_sheet(changes: &[Value], level: &str) -> Result<String> {
    let mut out = String::new();
    let mut sheet: Option<&Value> = None;
    for item in changes {
        if sheet != Some(&item["sheet"]) {
            sheet = Some(&item["sheet"]);
            let name = match &item["sheet"] {
                Value::Null => "文書全体".to_owned(),
                name => text(name),
            };
            out.push_str(&format!(
                "\n{level} {name}\n\n| 変更 | 場所 | 対象の行 | 項目 | 変更前 | 変更後 |\n|---|---|---|---|---|---|\n"
            ));
        }
        let of = match item["kind"].as_str() {
            Some("row_changed" | "row_moved") => row_named(&item["group"], &item["cells"]),
            // The change itself lists the row.
            _ => row_named(&item["group"], &Value::Null),
        };
        for told in told(item)? {
            out.push_str(&format!(
                "| {} | {} | {of} | {} | {} | {} |\n",
                told.change, told.place, told.heading, told.before, told.after
            ));
        }
    }
    Ok(out)
}

/// The lines a report tells the change `item` on.
pub(super) fn told(item: &Value) -> Result<Vec<Told>> {
    let cells = |item: &Value| -> String {
        let cells = item["cells"].as_array().into_iter().flatten();
        cells
            .map(|cell| text(&cell[1]))
            .collect::<Vec<_>>()
            .join(" / ")
    };
    let mut lines = vec![];
    let mut line = |change: &str, place: &str, heading: &str, before: &str, after: &str| {
        lines.push(Told {
            change: change.to_owned(),
            place: place.to_owned(),
            heading: heading.to_owned(),
            before: before.to_owned(),
            after: after.to_owned(),
        });
    };
    let rows = |item: &Value| format!("{}行", item["rows"]);
    // Where a row is: one of a table beside others by its columns too.
    let row = |row: &Value| match item["columns"].as_str() {
        Some(columns) => format!("{row}行目 ({columns})"),
        None => format!("{row}行目"),
    };
    let (before, after) = (text(&item["before"]), text(&item["after"]));
    match string(&item["kind"])? {
        "row_changed" | "row_moved" => {
            if item["kind"] == "row_moved" {
                let earlier = match item["sheet_before"].as_str() {
                    Some(sheet) => format!("{} {}行目", escaped(sheet), item["row_before"]),
                    None => format!("{}行目", item["row_before"]),
                };
                line(
                    "行の移動",
                    &row(&item["row"]),
                    "",
                    &earlier,
                    &row(&item["row"]),
                );
            }
            for change in item["changes"].as_array().into_iter().flatten() {
                let value = |value: &str, formula: &str| match change[formula].as_str() {
                    Some(formula) => {
                        format!("{} (={})", text(&change[value]), escaped(formula))
                    }
                    None => text(&change[value]),
                };
                let place = match (change["cell"].as_str(), change["cell_before"].as_str()) {
                    (Some(cell), Some(earlier)) => format!("{} (旧 {earlier})", escaped(cell)),
                    (None, Some(earlier)) => format!("旧 {}", escaped(earlier)),
                    _ => text(&change["cell"]),
                };
                let mut after = value("after", "formula_after");
                if change["detail"].is_string() {
                    after.push_str("（数式は同じで、参照先のセルが変わっています）");
                }
                if change["recalculated"] == true {
                    after.push_str("（再計算の結果）");
                }
                line(
                    "変更",
                    &place,
                    &text(&change["heading"]),
                    &value("before", "formula_before"),
                    &after,
                );
            }
        }
        // What a merge holds in place of a change in a sheet it removed.
        "sheet_changed" => line("シートの中の変更", "", "", "", ""),
        "row_added" => line("行の追加", &row(&item["row"]), "", "", &cells(item)),
        "row_removed" => line(
            "行の削除",
            &format!("旧 {}", row(&item["row"])),
            "",
            &cells(item),
            "",
        ),
        "column_added" => line(
            "列の追加",
            &format!("{}列", text(&item["column"])),
            "",
            "",
            &cells(item),
        ),
        "column_removed" => line(
            "列の削除",
            &format!("旧 {}列", text(&item["column"])),
            "",
            &cells(item),
            "",
        ),
        "column_moved" => line(
            "列の移動",
            &format!("{}列", text(&item["column"])),
            &text(&item["heading"]),
            &format!("{}列", text(&item["column_before"])),
            &format!("{}列", text(&item["column"])),
        ),
        "column_renumbered" => line(
            "番号の振り直し",
            &format!("{}列", text(&item["column"])),
            &text(&item["heading"]),
            "",
            &format!("{}行の番号", array(&item["cells"])?.len()),
        ),
        "sheet_added" => line("シートの追加", "", "", "", &rows(item)),
        "sheet_removed" => line("シートの削除", "", "", &rows(item), ""),
        "sheet_renamed" => line("シート名の変更", "", "", &before, &text(&item["sheet"])),
        kind => {
            let (what, how) = kind.split_once('_').context("unknown change")?;
            let what = match what {
                "comment" => "コメント",
                "shape" => "図形の文字",
                "picture" => "画像",
                _ => bail!("unknown change: {kind}"),
            };
            let how = match how {
                "added" => "追加",
                "removed" => "削除",
                _ => "変更",
            };
            let place = match item["pages"].as_array() {
                Some(pages) => pages
                    .iter()
                    .map(|page| format!("{page}ページ"))
                    .collect::<Vec<_>>()
                    .join("、"),
                None => match item["cell_before"].as_str() {
                    Some(earlier) => format!("旧 {}", escaped(earlier)),
                    None => text(&item["cell"]),
                },
            };
            let picture = text(&item["picture"]);
            let (before, after) = match kind {
                "picture_added" => (String::new(), picture),
                "picture_removed" => (picture, String::new()),
                _ => (before, after),
            };
            line(&format!("{what}の{how}"), &place, "", &before, &after);
        }
    }
    if let Some(merge) = item["merge"].as_str() {
        not_taken(item, merge, &mut lines)?;
    }
    Ok(lines)
}

/// Tells on the lines of a change of a branch that a version made of several
/// does not hold it, and what it holds instead.
fn not_taken(item: &Value, merge: &str, lines: &mut [Told]) -> Result<()> {
    let from = |of: &Value| match of["from"].as_u64() {
        Some(version) => format!("（版{version}の変更）"),
        // Many changes, of whichever version.
        None if of["kind"] == "sheet_changed" => String::new(),
        None => "（合わせたときの変更）".to_owned(),
    };
    let instead = &item["instead"];
    let cells = instead["changes"].as_array().filter(|cells| {
        // The cells of a row, changed to two values, are told in one order.
        item["changes"].as_array().map(Vec::len) == Some(cells.len())
    });
    let how = match merge {
        "lost" => "入っていない",
        _ => "別の内容になった",
    };
    // A row put elsewhere is told on a line before those of its cells.
    let first = lines.len() - cells.map_or(lines.len(), Vec::len);
    let whole = match instead.is_null() || cells.is_some() {
        true => String::new(),
        false => {
            let told = told(instead)?;
            let told = told.iter().map(|told| {
                let what = [&told.change, &told.place, &told.after];
                let what = what.into_iter().filter(|text| !text.is_empty());
                what.cloned().collect::<Vec<_>>().join(" ")
            });
            let told = told.collect::<Vec<_>>().join("、");
            let of = instead["changes"]
                .as_array()
                .and_then(|cells| cells.first());
            format!("{told}{}", from(of.unwrap_or(instead)))
        }
    };
    for (at, line) in lines.iter_mut().enumerate() {
        line.change = format!("{}（版{}の変更、{how}）", line.change, item["branch"]);
        let now = match cells.and_then(|cells| cells.get(at.checked_sub(first)?)) {
            Some(cell) => format!("{}{}", text(&cell["after"]), from(cell)),
            None => whole.clone(),
        };
        if !now.is_empty() {
            line.after = format!("{} → {now}", line.after);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(name: &str, rows: &[&[&str]]) -> Value {
        let mut cells = vec![];
        for (y, row) in rows.iter().enumerate() {
            for (x, text) in row.iter().enumerate().filter(|(_, text)| !text.is_empty()) {
                let address = format!("{}{}", excel::column_name(x as u32 + 1).unwrap(), y + 1);
                let (value, formula) = match text.strip_prefix('=') {
                    Some(formula) => (json!("1"), json!(formula)),
                    None => (json!(text), Value::Null),
                };
                cells.push(json!({"id":format!("c-1-{address}"),"address":address,
                    "value":value,"formula":formula,"number_format":"General"}));
            }
        }
        json!({"name":name,"cells":cells,"merges":[],"drawings":[],"tables":[]})
    }

    fn version(sheets: &[Value]) -> Version {
        Version {
            sheets: crate::extraction::sample(json!({"sheets":sheets})).sheets,
            date1904: false,
            pictures: vec![],
        }
    }

    fn workbooks(before: &[Value], after: &[Value]) -> Vec<Value> {
        let (before, after) = (version(before), version(after));
        let mut comparison = Comparison::new(&before, &after);
        comparison.workbooks().unwrap();
        comparison.items
    }

    /// Each change as its kind and where it is.
    fn told(items: &[Value]) -> Vec<String> {
        items
            .iter()
            .map(|item| {
                let place = [&item["row"], &item["column"], &item["cell"]]
                    .into_iter()
                    .find(|place| !place.is_null())
                    .map_or(item["sheet"].as_str().unwrap_or("").to_owned(), |place| {
                        place.as_str().map_or(place.to_string(), str::to_owned)
                    });
                format!("{} {place}", item["kind"].as_str().unwrap())
            })
            .collect()
    }

    const TABLE: [&[&str]; 5] = [
        &["No", "項目", "型", "備考"],
        &["1", "受注番号", "文字", "採番する"],
        &["2", "受注日", "日付", "当日を示す"],
        &["3", "得意先", "文字", "検索できる"],
        &["4", "金額", "数値", "税抜で示す"],
    ];

    #[test]
    fn a_row_inserted_leaves_the_rows_below_it_as_they_were() {
        let mut later = TABLE.to_vec();
        later.insert(2, &["9", "区分", "コード", "新設した"]);
        later[4] = &["3", "得意先", "文字", "入力もできる"];
        let items = workbooks(&[sheet("項目", &TABLE)], &[sheet("項目", &later)]);
        assert_eq!(told(&items), ["row_added 3", "row_changed 5"]);
        assert_eq!(items[1]["row_before"], 4);
        let change = &items[1]["changes"][0];
        assert_eq!(change["cell"], "D5");
        assert_eq!(change["cell_before"], "D4");
        assert_eq!(change["before"], "検索できる");
        assert_eq!(change["after"], "入力もできる");
        assert_eq!(items[1]["cells"][1], json!(["B5", "得意先"]));
    }

    #[test]
    fn a_column_added_with_values_changes_no_row() {
        let later: Vec<Vec<&str>> = TABLE
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != 2)
            .map(|(at, row)| {
                let mut row = row.to_vec();
                row.insert(2, ["桁", "10", "", "20", "30"][at]);
                row
            })
            .collect();
        let later: Vec<&[&str]> = later.iter().map(Vec::as_slice).collect();
        let items = workbooks(&[sheet("項目", &TABLE)], &[sheet("項目", &later)]);
        assert_eq!(told(&items), ["column_added C", "row_removed 3"]);
        assert_eq!(
            items[0]["cells"],
            json!([["C1", "桁"], ["C2", "10"], ["C3", "20"], ["C4", "30"]])
        );
        let back = workbooks(&[sheet("項目", &later)], &[sheet("項目", &TABLE)]);
        assert_eq!(told(&back), ["column_removed C", "row_added 3"]);
    }

    /// A formula left as it was tells no change where one of the versions
    /// holds no result for it, as a workbook exported without calculating
    /// has none, nor does a cell an array formula fills.
    #[test]
    fn a_result_not_saved_is_no_change() {
        use super::super::test_project::*;
        let limits = crate::project::AssetLimits::of(&json!({})).unwrap();
        let read = |raw: Vec<u8>| read_version(Path::new(BOOK), raw, &limits).unwrap();
        let project = Project::workbook(&arrays());
        let before = read(arrays().bytes());
        project
            .values(json!([{"sheet":"S","cell":"A3","before":7,"after":1}]))
            .unwrap();
        let after = read(project.written().raw);
        for (before, after) in [(&before, &after), (&after, &before)] {
            let mut comparison = Comparison::new(before, after);
            comparison.workbooks().unwrap();
            let told = told(&comparison.items);
            assert_eq!(told, ["row_changed 3"], "{:?}", comparison.items);
            let changes = comparison.items[0]["changes"].as_array().unwrap();
            assert_eq!(changes.len(), 1, "{changes:?}");
        }
        project.delete_rows("op", "6", 1).unwrap();
        let after = read(project.written().raw);
        let mut comparison = Comparison::new(&before, &after);
        comparison.workbooks().unwrap();
        assert_eq!(told(&comparison.items), ["row_changed 3", "row_removed 6"]);
    }

    /// An empty text an array formula fills a cell with is a result saved: it
    /// becoming another is a change.
    #[test]
    fn a_cell_filled_with_an_empty_text_is_calculated() {
        use super::super::test_project::*;
        let limits = crate::project::AssetLimits::of(&json!({})).unwrap();
        let read = |shown: &str| {
            let content = format!(
                r#"<sheetData><row r="1"><c r="A1"><v>7</v></c><c r="B1" t="str"><f t="array" ref="B1:B2">IF(A1:A2&gt;Z1,"要","")</f><v>要</v></c></row><row r="2"><c r="A2"><v>5</v></c><c r="B2" t="str"><v>{shown}</v></c></row></sheetData>"#
            );
            read_version(Path::new(BOOK), book(&content).bytes(), &limits).unwrap()
        };
        let (empty, needed) = (read(""), read("要"));
        for (before, after) in [(&empty, &needed), (&needed, &empty)] {
            let mut comparison = Comparison::new(before, after);
            comparison.workbooks().unwrap();
            assert_eq!(told(&comparison.items), ["row_changed 2"]);
        }
    }

    #[test]
    fn a_cell_filled_in_beside_the_table_is_a_cell_changed() {
        let mut later = TABLE.to_vec();
        later[1] = &["1", "受注番号", "文字", "採番する", "要確認"];
        let items = workbooks(&[sheet("項目", &TABLE)], &[sheet("項目", &later)]);
        assert_eq!(told(&items), ["row_changed 2"]);
        assert_eq!(items[0]["changes"][0]["cell"], "E2");
        assert_eq!(items[0]["changes"][0]["before"], Value::Null);
    }

    #[test]
    fn a_cell_cleared_is_named_where_it_would_be_now() {
        let of = |later: &[&[&str]]| workbooks(&[sheet("項目", &TABLE)], &[sheet("項目", later)]);
        let cleared = |items: &[Value], at: usize| {
            let change = &items[at]["changes"][0];
            assert_eq!(change["after"], Value::Null, "{items:?}");
            (change["cell"].clone(), change["cell_before"].clone())
        };
        // Where it was, no cell of the row above that is there now is named.
        let mut later = TABLE.to_vec();
        later.insert(2, &["9", "区分", "コード", "新設した"]);
        later[4] = &["3", "得意先", "文字"];
        let items = of(&later);
        assert_eq!(told(&items), ["row_added 3", "row_changed 5"]);
        assert_eq!(cleared(&items, 1), (json!("D5"), json!("D4")));
        assert_eq!(super::told(&items[1]).unwrap()[0].place, "D5 (旧 D4)");

        // Nor one of the column put in its place.
        let mut later: Vec<Vec<&str>> = TABLE
            .iter()
            .map(|row| [&row[..2], &row[3..]].concat())
            .collect();
        later[4].pop();
        let later: Vec<&[&str]> = later.iter().map(Vec::as_slice).collect();
        let items = of(&later);
        assert_eq!(told(&items), ["column_removed C", "row_changed 5"]);
        assert_eq!(cleared(&items, 1), (json!("C5"), json!("D5")));

        // One value beside the table is of no column kept or removed.
        let mut noted = TABLE.to_vec();
        noted[3] = &["3", "得意先", "文字", "検索できる", "要確認"];
        let items = workbooks(&[sheet("項目", &noted)], &[sheet("項目", &later)]);
        let row = items.iter().find(|item| item["row"] == 4).unwrap();
        assert_eq!(row["changes"][0]["cell"], "D4", "{row}");
        assert_eq!(row["changes"][0]["cell_before"], "E4", "{row}");

        // Before all the columns kept, it is as far from the first of them.
        let widened = |left: &[&str], more: usize| -> Vec<Vec<String>> {
            let rows = TABLE.iter().zip(left);
            rows.map(|(row, left)| {
                let blank = (0..more).map(|_| String::new());
                (blank.chain([(*left).to_owned()]))
                    .chain(row.iter().map(|text| (*text).to_owned()))
                    .collect()
            })
            .collect()
        };
        let of = |rows: &[Vec<String>]| {
            let rows: Vec<Vec<&str>> = rows
                .iter()
                .map(|row| row.iter().map(String::as_str).collect())
                .collect();
            let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
            sheet("項目", &rows)
        };
        let items = workbooks(
            &[of(&widened(&["", "", "", "要確認", "", ""], 0))],
            &[of(&widened(&["", "", "", "", "", ""], 1))],
        );
        let row = items.iter().find(|item| item["row"] == 4).unwrap();
        assert_eq!(row["changes"][0]["cell"], "B4", "{row}");
        assert_eq!(row["changes"][0]["cell_before"], "A4", "{row}");

        // The columns of a page do not tell where it would be.
        let page = |last: &[&str]| version(&[sheet("p", &[&["目的", "範囲を示す文"], last])]);
        let (before, after) = (
            page(&["対象の部門", "営業部", "済"]),
            page(&["対象の部門", "営業部"]),
        );
        let mut comparison = Comparison::new(&before, &after);
        comparison.pages().unwrap();
        let items = comparison.items;
        assert_eq!(cleared(&items, 0), (Value::Null, json!("C2")));
        assert_eq!(super::told(&items[0]).unwrap()[0].place, "旧 C2");
    }

    #[test]
    fn a_formula_whose_references_followed_an_inserted_row_is_unchanged() {
        let before: [&[&str]; 4] = [
            &["項目", "値", "倍"],
            &["甲の行", "2", "=B2*2"],
            &["乙の行", "3", "=B3*2"],
            &["丙の行", "4", "=B4*2"],
        ];
        let after: [&[&str]; 5] = [
            &["項目", "値", "倍"],
            &["新しい行", "8", "=B2*2"],
            &["甲の行", "2", "=B3*2"],
            &["乙の行", "3", "=B4*3"],
            &["丙の行", "4", "=B5*2"],
        ];
        let items = workbooks(&[sheet("計算", &before)], &[sheet("計算", &after)]);
        assert_eq!(told(&items), ["row_added 2", "row_changed 4"]);
        let changes = items[1]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["formula_before"], "B3*2");
        assert_eq!(changes[0]["formula_after"], "B4*3");
    }

    #[test]
    fn a_formula_is_unchanged_only_when_it_followed_what_it_refers_to() {
        let data = |added: bool| {
            let mut rows: Vec<&[&str]> = vec![&["項目", "値"], &["甲の行", "2"], &["乙の行", "3"]];
            if added {
                rows.insert(2, &["丙の行", "4"]);
            }
            rows
        };
        let sums: [&[&str]; 3] = [
            &["広がる範囲", "=SUM(明細!B2:B3)"],
            &["ずれる参照", "=明細!B3"],
            &["ずれない参照", "=明細!B2"],
        ];
        let before = [sheet("明細", &data(false)), sheet("集計", &sums)];
        // As Excel leaves them, the sheet renamed too.
        let mut followed = sums;
        followed[0] = &["広がる範囲", "=SUM('明細 (新)'!B2:B4)"];
        followed[1] = &["ずれる参照", "='明細 (新)'!B4"];
        followed[2] = &["ずれない参照", "='明細 (新)'!B2"];
        let after = [sheet("明細 (新)", &data(true)), sheet("集計", &followed)];
        assert_eq!(
            told(&workbooks(&before, &after)),
            ["sheet_renamed 明細 (新)", "row_added 3"]
        );
        // As a program that only writes rows leaves them.
        let after = [sheet("明細", &data(true)), sheet("集計", &sums)];
        let items = workbooks(&before, &after);
        assert_eq!(
            told(&items),
            ["row_added 3", "row_changed 1", "row_changed 2"]
        );
        let change = &items[2]["changes"][0];
        assert_eq!(change["formula_before"], change["formula_after"]);
        assert!(change["detail"].is_string(), "{change}");
    }

    /// A table of `count` rows, each a number, a name of its own and a kind.
    fn listed(names: &[&str]) -> Vec<Vec<String>> {
        let mut rows = vec![vec!["No".to_owned(), "項目".to_owned(), "型".to_owned()]];
        for (at, name) in names.iter().enumerate() {
            let kind = ["文字", "数値"][at % 2];
            rows.push(vec![
                (at + 1).to_string(),
                (*name).to_owned(),
                kind.to_owned(),
            ]);
        }
        rows
    }

    fn of(name: &str, rows: &[Vec<String>]) -> Value {
        let rows: Vec<Vec<&str>> = (rows.iter())
            .map(|row| row.iter().map(String::as_str).collect())
            .collect();
        let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
        sheet(name, &rows)
    }

    const NAMES: [&str; 8] = [
        "受注番号",
        "得意先",
        "納期",
        "倉庫",
        "担当者",
        "金額",
        "税額",
        "備考",
    ];

    #[test]
    fn rows_numbered_anew_are_told_once() {
        let mut later = listed(&NAMES);
        later.insert(3, vec!["0".into(), "部門".into(), "コード".into()]);
        for (at, row) in later.iter_mut().enumerate().skip(1) {
            row[0] = at.to_string();
        }
        let items = workbooks(&[of("項目", &listed(&NAMES))], &[of("項目", &later)]);
        assert_eq!(told(&items), ["column_renumbered A", "row_added 4"]);
        assert_eq!(items[0]["cells"].as_array().unwrap().len(), 6);
        assert_eq!(items[0]["cells"][0], json!(["A5", "3", "4"]));
    }

    /// A blank row put into a table parts it, and the rows below read as a
    /// table headed by the first of them: their columns are those they were.
    #[test]
    fn a_change_below_a_blank_row_put_in_keeps_the_heading_of_its_column() {
        let mut before = vec![vec!["番号".to_owned(), "品名".into(), "数量".into()]];
        for at in 1..=5 {
            before.push(vec![
                format!("N-{at}"),
                format!("品{at}"),
                (at * 5).to_string(),
            ]);
        }
        // Numbers under a text tell a heading.
        let of = |rows: &[Vec<String>]| {
            let mut sheet = of("項目", rows);
            for cell in sheet["cells"].as_array_mut().unwrap() {
                if let Ok(number) = cell["value"].as_str().unwrap().parse::<i64>() {
                    cell["value"] = json!(number);
                }
            }
            sheet
        };
        for (changed, blank) in [(2, 2), (4, 2), (4, 3)] {
            let mut later = before.clone();
            later[changed][1] = "別の品".into();
            later.insert(blank, vec![String::new(); 3]);
            let items = workbooks(&[of(&before)], &[of(&later)]);
            assert_eq!(told(&items), [format!("row_changed {}", changed + 2)]);
            assert_eq!(items[0]["changes"][0]["heading"], "品名", "{items:?}");
        }
        // So does a cell filled in, and one below a record put in there too.
        let mut held = before.clone();
        held[4][1].clear();
        let mut later = before.clone();
        later.insert(3, vec!["N-9".into(), "新しい品".into(), "7".into()]);
        later.insert(3, vec![String::new(); 3]);
        let items = workbooks(&[of(&held)], &[of(&later)]);
        assert_eq!(told(&items), ["row_added 5", "row_changed 7"]);
        assert_eq!(items[1]["changes"][0]["heading"], "品名", "{items:?}");
        // A heading written anew is told as it reads now, also where the
        // blank row is put between it and a title.
        let mut later = before.clone();
        later[0][1] = "商品".into();
        later[2][1] = "別の品".into();
        let items = workbooks(&[of(&before)], &[of(&later)]);
        assert_eq!(items[1]["changes"][0]["heading"], "商品", "{items:?}");
        let titled = |rows: &[Vec<String>], blank: bool| {
            let mut titled = vec![vec!["項目の一覧".to_owned()]];
            titled.extend(blank.then(Vec::new));
            titled.extend_from_slice(rows);
            of(&titled)
        };
        let items = workbooks(&[titled(&before, false)], &[titled(&later, true)]);
        assert_eq!(items[1]["changes"][0]["heading"], "商品", "{items:?}");
    }

    #[test]
    fn a_row_keeping_its_number_is_changed_however_much_of_it_is() {
        let mut later = listed(&NAMES);
        for row in later.iter_mut().skip(1) {
            row[1] = format!("新{}", row[0]);
        }
        let items = workbooks(&[of("項目", &listed(&NAMES))], &[of("項目", &later)]);
        assert_eq!(items.len(), 8, "{:?}", told(&items));
        assert!(items.iter().all(|item| item["kind"] == "row_changed"));
    }

    #[test]
    fn a_row_and_a_column_put_elsewhere_have_moved() {
        let mut later = listed(&NAMES);
        let row = later.remove(7);
        later.insert(2, row);
        later[2][2] = "整数".into();
        let before = [
            of("項目", &listed(&NAMES)),
            sheet(
                "集計",
                &[&["税額の行", "=項目!B8"], &["次の行", "=項目!B3"]],
            ),
        ];
        // The formulas followed the rows, that moved and that shifted.
        let after = [
            of("項目", &later),
            sheet(
                "集計",
                &[&["税額の行", "=項目!B3"], &["次の行", "=項目!B4"]],
            ),
        ];
        let items = workbooks(&before, &after);
        assert_eq!(told(&items), ["row_moved 3"]);
        assert_eq!(items[0]["row_before"], 8);
        assert_eq!(items[0]["changes"][0]["cell"], "C3");

        let mut later = listed(&NAMES);
        for row in &mut later {
            let name = row.remove(1);
            row.push(name);
        }
        let items = workbooks(&[of("項目", &listed(&NAMES))], &[of("項目", &later)]);
        assert_eq!(items.len(), 1, "{:?}", told(&items));
        assert_eq!(items[0]["kind"], "column_moved");
    }

    #[test]
    fn a_row_put_into_one_of_two_tables_side_by_side_leaves_the_other() {
        let codes: Vec<String> = (0..8).map(|at| format!("区分コード{at}の説明")).collect();
        let beside = |left: &[Vec<String>]| -> Vec<Vec<String>> {
            (0..left.len().max(9))
                .map(|at| {
                    let mut row = left.get(at).cloned().unwrap_or(vec![String::new(); 3]);
                    row.push(String::new());
                    if at > 0 && at <= 8 {
                        row.extend([format!("K{}", at * at + 3), codes[at - 1].clone()]);
                    }
                    row
                })
                .collect()
        };
        let mut left = listed(&NAMES);
        left.insert(2, vec!["99".into(), "部門".into(), "コード".into()]);
        let before = beside(&listed(&NAMES));
        let items = workbooks(&[of("項目", &before)], &[of("項目", &beside(&left))]);
        assert_eq!(told(&items), ["row_added 3"]);
        assert_eq!(items[0]["columns"], "A:C");
    }

    #[test]
    fn values_without_a_heading_change_in_their_column() {
        let before: [&[&str]; 3] = [&["合計", "120"], &["件数", "8"], &["平均", "15"]];
        let after: [&[&str]; 3] = [&["合計", "150"], &["件数", "10"], &["平均", "18"]];
        let items = workbooks(&[sheet("集計", &before)], &[sheet("集計", &after)]);
        assert_eq!(
            told(&items),
            ["row_changed 1", "row_changed 2", "row_changed 3"]
        );
    }

    #[test]
    fn sheets_are_told_as_renamed_added_and_removed() {
        let other: [&[&str]; 2] = [&["版", "改訂内容"], &["1.0", "初版を作成"]];
        let items = workbooks(
            &[sheet("項目", &TABLE), sheet("旧資料", &other)],
            &[
                sheet("表紙", &[&["設計書の表紙"]]),
                sheet("項目定義", &TABLE),
            ],
        );
        assert_eq!(
            told(&items),
            [
                "sheet_added 表紙",
                "sheet_renamed 項目定義",
                "sheet_removed 旧資料"
            ]
        );
        assert_eq!(items[1]["before"], "項目");
        assert_eq!(items[2]["rows"], 2);
    }

    #[test]
    fn a_sheet_renamed_with_a_small_edit_of_every_row_is_the_same_sheet() {
        let written = |end: &str, name: &str| -> Vec<Vec<String>> {
            let row = |(at, item): (usize, &&str)| {
                let texts = [
                    &at.to_string(),
                    *item,
                    "画面",
                    "必須",
                    &format!("{item}{end}"),
                ];
                texts.map(str::to_owned).to_vec()
            };
            let mut rows = vec![vec![name.to_owned()]];
            rows.extend(NAMES.iter().enumerate().map(row));
            rows
        };
        let before = of("附票_入力", &written("を送る", "附票"));
        let after = of("戸籍の附票_入力", &written("を送る。", "附票"));
        let items = workbooks(&[before], &[after]);
        assert_eq!(items[0]["kind"], "sheet_renamed", "{:?}", told(&items));
        assert_eq!(items.len(), 1 + NAMES.len());
        assert_eq!(items[1]["changes"][0]["after"], "受注番号を送る。");
    }

    #[test]
    fn a_sheet_on_the_form_of_one_removed_is_another() {
        let form = |names: &[&str]| -> Vec<Vec<String>> {
            let row = |(at, name): (usize, &&str)| {
                let texts = [
                    &(at + 1).to_string(),
                    "表示",
                    *name,
                    &format!("{name}を示す"),
                ];
                texts.map(str::to_owned).to_vec()
            };
            names.iter().enumerate().map(row).collect()
        };
        let others = [
            "請求先",
            "締め日",
            "入金額",
            "残高",
            "消込",
            "回収",
            "督促",
            "口座",
        ];
        let before = of("受注画面", &form(&NAMES));
        let after = of("請求画面", &form(&others));
        assert_eq!(
            told(&workbooks(&[before], &[after])),
            ["sheet_added 請求画面", "sheet_removed 受注画面"]
        );
    }

    #[test]
    fn sheets_of_one_form_renamed_together_each_keep_their_own() {
        let mut second = listed(&NAMES);
        second[1][1] = "請求番号".into();
        second[2][1] = "請求先".into();
        let before = [of("受注", &listed(&NAMES)), of("請求", &second)];
        // The one that comes first is the more like the other.
        let mut edited = second.clone();
        edited[3][2] = "整数".into();
        let after = [of("請求画面", &edited), of("受注画面", &listed(&NAMES))];
        let items = workbooks(&before, &after);
        let renamed = items.iter().filter(|item| item["kind"] == "sheet_renamed");
        let renamed: Vec<_> = renamed
            .map(|item| (&item["before"], &item["sheet"]))
            .collect();
        assert_eq!(
            renamed,
            [
                (&json!("請求"), &json!("請求画面")),
                (&json!("受注"), &json!("受注画面"))
            ]
        );
    }

    #[test]
    fn an_unlike_row_in_the_place_of_another_is_one_removed_and_one_added() {
        let mut later = TABLE.to_vec();
        later[3] = &["7", "配送区分", "コード", "便を選ぶ"];
        let items = workbooks(&[sheet("項目", &TABLE)], &[sheet("項目", &later)]);
        assert_eq!(told(&items), ["row_removed 4", "row_added 4"]);
    }

    #[test]
    fn a_comment_follows_its_cell_and_a_shape_its_id() {
        let mut later = TABLE.to_vec();
        later.insert(1, &["9", "区分", "コード", "新設した"]);
        let (mut before, mut after) = (sheet("項目", &TABLE), sheet("項目", &later));
        before["comments"] =
            json!([{"address":"B2","text":"採番の規則"},{"address":"B3","text":"要確認"}]);
        after["comments"] =
            json!([{"address":"B3","text":"採番の規則"},{"address":"B4","text":"確認済み"}]);
        let shape = |id: u32, text: &str| json!({"id":format!("xl/drawings/drawing1.xml#{id}"),"text":text});
        before["drawings"] = json!([shape(1, "入力"), shape(2, "確認")]);
        after["drawings"] = json!([shape(5, "入力"), shape(2, "承認"), shape(6, "登録")]);
        let items = workbooks(&[before], &[after]);
        assert_eq!(
            told(&items),
            [
                "row_added 2",
                "comment_changed B4",
                "shape_changed 項目",
                "shape_added 項目"
            ]
        );
        assert_eq!(items[1]["before"], "要確認");
        assert_eq!(
            (&items[2]["before"], &items[2]["after"]),
            (&json!("確認"), &json!("承認"))
        );
    }

    #[test]
    fn slides_are_read_as_one_whichever_slide_a_line_is_on() {
        let slide = |at: u32, lines: &[&[&str]]| sheet(&format!("slide-{at}"), lines);
        let before = version(&[
            slide(1, &[&["提案の概要"], &["目的を示す"]]),
            slide(2, &[&["移行の計画"], &["三月に始める"]]),
        ]);
        let after = version(&[
            slide(1, &[&["提案の概要"], &["目的を示す"]]),
            slide(2, &[&["体制の案内"], &["窓口は一つ"]]),
            slide(3, &[&["移行の計画"], &["四月に始める"]]),
        ]);
        let mut comparison = Comparison::new(&before, &after);
        comparison.pages().unwrap();
        let items = comparison.items;
        assert_eq!(
            told(&items),
            ["row_added 1", "row_added 2", "row_changed 2"]
        );
        assert_eq!(items[0]["sheet"], "slide-2");
        assert_eq!(items[2]["sheet"], "slide-3");
    }

    #[test]
    fn a_line_is_followed_to_the_slide_it_went_to() {
        let before = version(&[
            sheet("slide-1", &[&["受注管理の刷新"], &["目的と範囲"]]),
            sheet("slide-2", &[&["現状の課題"], &["入力が二重になる"]]),
        ]);
        let after = version(&[
            sheet("slide-1", &[&["受注管理の刷新"], &["目的と範囲"]]),
            sheet("slide-2", &[&["目次を加えた"]]),
            sheet(
                "slide-3",
                &[&["改訂"], &["現状の課題"], &["入力が二重になる"]],
            ),
        ]);
        let mut comparison = Comparison::new(&before, &after);
        comparison.pages().unwrap();
        let place = |sheet: &str, row| Place {
            sheet: sheet.to_owned(),
            row,
            column: 1,
            columns: None,
        };
        let course = comparison.course;
        let followed = |sheet, row| course.follow(&place(sheet, row));
        assert_eq!(followed("slide-1", 2), Some(place("slide-1", 2)));
        assert_eq!(followed("slide-2", 2), Some(place("slide-3", 3)));
        assert_eq!(course.sheet("slide-2").as_deref(), Some("slide-3"));
        assert_eq!(course.order, ["slide-1", "slide-2", "slide-3"]);
    }

    #[test]
    fn a_report_keeps_a_cell_on_its_line_of_the_table() {
        let result = json!({"before":"旧.xlsx","after":"新.xlsx","changes":[
            {"kind":"row_changed","sheet":"項目","row":2,
                "cells":[["A2","1"],["B2","受注番号"]],"changes":[
                {"cell":"B2","heading":"備考","before":"a|b","after":"c\nd"}]},
            {"kind":"picture_added","picture":"image-001.png","pages":[3]}]});
        let report = comparison_report(&result).unwrap();
        assert!(
            report.contains("| 変更 | B2 | 1 / 受注番号 | 備考 | a\\|b | c<br>d |"),
            "{report}"
        );
        assert!(report.contains("## 文書全体"), "{report}");
        assert!(
            report.contains("| 画像の追加 | 3ページ |  |  |  | image-001.png |"),
            "{report}"
        );
    }

    #[test]
    fn a_report_names_a_row_by_its_group() {
        let result = json!({"before":"旧.xlsx","after":"新.xlsx","changes":[
            {"kind":"row_changed","sheet":"項目","row":3,"group":[["A2","IF-01"]],
                "cells":[["C3","受注番号"]],"changes":[
                {"cell":"C3","before":"番号","after":"受注番号"}]},
            {"kind":"row_added","sheet":"項目","row":4,"group":[["A2","IF-01"]],
                "cells":[["C4","受注日"]]}]});
        let report = comparison_report(&result).unwrap();
        for line in [
            "| 変更 | C3 | IF-01 / 受注番号 |  | 番号 | 受注番号 |",
            "| 行の追加 | 4行目 | IF-01 |  |  | 受注日 |",
        ] {
            assert!(report.contains(line), "{report}");
        }
    }
}
