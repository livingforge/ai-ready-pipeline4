//! Where the rows of one version are in the next, so that a row is followed
//! through every version of a document: a change told of row 5 in one version
//! and of row 7 in the next may be of one row.
use super::{Aligned, Version};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The columns, first and last, of a table in the two versions.
type Columns = ((u32, u32), (u32, u32));

/// The rows from `from` on, up to those of the next run, which are the rows
/// from `to` on of `sheet` in the later version.
#[derive(Serialize, Deserialize)]
struct Run {
    from: u32,
    sheet: String,
    to: u32,
    /// How many rows are sure to be so: to the last one both hold.
    rows: u32,
}

/// The rows of a sheet, or of one of its tables side by side.
#[derive(Serialize, Deserialize)]
struct Table {
    columns: Option<Columns>,
    runs: Vec<Run>,
    /// The columns both versions hold, in the later one and the earlier, by
    /// the later; none where the columns do not run through the rows.
    held: Vec<(u32, u32)>,
}

/// Where the sheets and rows of a version are in the next. The one with
/// nothing recorded leaves everything where it was.
#[derive(Default, Serialize, Deserialize)]
pub(in crate::documents) struct Course {
    /// The names of the sheets of the later version, in their order.
    pub order: Vec<String>,
    /// What each sheet of a workbook is named later, none for one removed.
    /// Pages are not told so: their lines go from one to another.
    pub(super) sheets: Option<BTreeMap<String, Option<String>>>,
    rows: BTreeMap<String, Vec<Table>>,
}

/// A row, by the column told of it and the columns of its table, when that
/// is one beside others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::documents) struct Place {
    pub sheet: String,
    pub row: u32,
    pub column: u32,
    pub columns: Option<(u32, u32)>,
}

impl Course {
    pub(super) fn new(after: &Version) -> Self {
        let names = after.sheets.iter();
        Self {
            order: names
                .filter_map(|sheet| sheet["name"].as_str().map(str::to_owned))
                .collect(),
            ..Self::default()
        }
    }

    /// Records where the rows of a table went.
    pub(super) fn add(&mut self, before: &Version, after: &Version, aligned: &Aligned<'_>) {
        let mut pairs: Vec<_> = aligned
            .pairs()
            .map(|(old, new)| ((old.sheet, old.row), (new.sheet, new.row)))
            .collect();
        pairs.sort_unstable();
        let name = |version: &Version, sheet: usize| {
            let name = version.sheets[sheet]["name"].as_str();
            name.unwrap_or_default().to_owned()
        };
        let columns = aligned.lines.columns.iter().flatten();
        let mut held: Vec<(u32, u32)> = columns.map(|(from, to)| (*to, *from)).collect();
        held.sort_unstable();
        for rows in pairs.chunk_by(|a, b| a.0.0 == b.0.0) {
            let runs = rows
                .chunk_by(|a, b| a.1.0 == b.1.0 && b.0.1 - a.0.1 == b.1.1.wrapping_sub(a.1.1))
                .map(|run| Run {
                    from: run[0].0.1,
                    sheet: name(after, run[0].1.0),
                    to: run[0].1.1,
                    rows: run[run.len() - 1].0.1 - run[0].0.1 + 1,
                })
                .collect();
            let tables = self.rows.entry(name(before, rows[0].0.0)).or_default();
            tables.push(Table {
                columns: aligned.apart,
                runs,
                held: held.clone(),
            });
        }
    }

    /// What the sheet is named in the later version, none when it is removed.
    pub fn sheet(&self, name: &str) -> Option<String> {
        if let Some(later) = self.sheets.as_ref().and_then(|sheets| sheets.get(name)) {
            return later.clone();
        }
        // A page is where the first line kept of it is.
        let first = self
            .rows
            .get(name)
            .and_then(|tables| tables[0].runs.first());
        Some(first.map_or(name, |run| run.sheet.as_str()).to_owned())
    }

    /// Where the row is in the later version, none when its sheet is removed.
    /// A row removed is told by its change; one that holds nothing goes with
    /// the rows above it.
    pub fn follow(&self, place: &Place) -> Option<Place> {
        let sheet = self.sheet(&place.sheet)?;
        let Some(tables) = self.rows.get(&place.sheet) else {
            return Some(Place {
                sheet,
                ..place.clone()
            });
        };
        let own = tables.iter().find(|table| match table.columns {
            Some(((first, last), _)) => first <= place.column && place.column <= last,
            None => true,
        });
        let table = own.unwrap_or(&tables[0]);
        let run = table.runs.partition_point(|run| run.from <= place.row);
        let run = &table.runs[run.saturating_sub(1)];
        let row = i64::from(place.row) - i64::from(run.from) + i64::from(run.to);
        let (column, columns) = match table.columns {
            Some(((from, _), later)) => {
                let along = place.column.saturating_sub(from);
                ((later.0 + along).min(later.1), Some(later))
            }
            None => (place.column, place.columns),
        };
        Some(Place {
            sheet: run.sheet.clone(),
            row: u32::try_from(row).unwrap_or(1).max(1),
            column,
            columns,
        })
    }
}

/// The way back: where what a later version holds is in the earlier one.
pub(in crate::documents) struct Back {
    /// The earlier name of each sheet renamed.
    sheets: BTreeMap<String, String>,
    /// The tables of each later sheet.
    tables: BTreeMap<String, Vec<BackTable>>,
}

struct BackTable {
    /// The columns, first and last, of a table beside others.
    columns: Option<(u32, u32)>,
    /// Its columns in the earlier version.
    earlier: Option<(u32, u32)>,
    /// The later row, the earlier sheet and row, and how many rows from them
    /// on, by the later row.
    runs: Vec<(u32, String, u32, u32)>,
    held: Vec<(u32, u32)>,
}

impl Back {
    pub fn new(course: &Course) -> Self {
        let named = course.sheets.iter().flatten();
        let sheets = named
            .filter_map(|(from, to)| Some((to.clone()?, from.clone())))
            .collect();
        let mut tables: BTreeMap<String, Vec<BackTable>> = BTreeMap::new();
        for (sheet, earlier) in &course.rows {
            for table in earlier {
                let mut runs: BTreeMap<&str, Vec<_>> = BTreeMap::new();
                for run in &table.runs {
                    let own = runs.entry(&run.sheet).or_default();
                    own.push((run.to, sheet.clone(), run.from, run.rows));
                }
                for (later, mut runs) in runs {
                    runs.sort_unstable();
                    let tables = tables.entry(later.to_owned()).or_default();
                    tables.push(BackTable {
                        columns: table.columns.map(|(_, later)| later),
                        earlier: table.columns.map(|(earlier, _)| earlier),
                        runs,
                        held: table.held.clone(),
                    });
                }
            }
        }
        Self { sheets, tables }
    }

    pub fn sheet<'a>(&'a self, later: &'a str) -> &'a str {
        self.sheets.get(later).map_or(later, String::as_str)
    }

    fn table(&self, sheet: &str, row: u32, column: u32) -> Option<&BackTable> {
        let tables = self.tables.get(sheet)?;
        let own = |table: &&BackTable| match table.columns {
            Some((first, last)) => first <= column && column <= last,
            None => table.runs.iter().any(|run| run.0 <= row),
        };
        // The lines of a page may be from several.
        match tables.len() {
            1 => tables.first(),
            _ => tables.iter().find(own).or(tables.first()),
        }
    }

    /// The column in the earlier version: one it holds nothing in is as far
    /// from the last before it that both hold as it is now.
    pub(super) fn column(&self, sheet: &str, row: u32, column: u32) -> u32 {
        let held = self.table(sheet, row, column).map(|table| &table.held[..]);
        let held = held.unwrap_or_default();
        match held[..held.partition_point(|(later, _)| *later <= column)].last() {
            Some((later, earlier)) => earlier + (column - later),
            None => column,
        }
    }

    /// The sheet, row and column in the earlier version.
    pub(super) fn place(&self, sheet: &str, row: u32, column: u32) -> (String, u32, u32) {
        let at = self.column(sheet, row, column);
        let runs = self.table(sheet, row, column).map(|table| &table.runs[..]);
        let runs = runs.unwrap_or_default();
        match runs[..runs.partition_point(|run| run.0 <= row)].last() {
            Some((to, sheet, from, _)) => (sheet.clone(), from + (row - to), at),
            None => (self.sheet(sheet).to_owned(), row, at),
        }
    }

    /// Where the row is in the earlier version. One added since is told by its
    /// change; one that holds nothing goes with the rows above it.
    pub fn follow(&self, place: &Place) -> Place {
        let (sheet, row, _) = self.place(&place.sheet, place.row, place.column);
        let table = self.table(&place.sheet, place.row, place.column);
        let apart = table.and_then(|table| table.columns.zip(table.earlier));
        let (column, columns) = match apart {
            Some((later, earlier)) => {
                let along = place.column.saturating_sub(later.0);
                ((earlier.0 + along).min(earlier.1), Some(earlier))
            }
            None => (place.column, place.columns),
        };
        Place {
            sheet,
            row,
            column,
            columns,
        }
    }
}
