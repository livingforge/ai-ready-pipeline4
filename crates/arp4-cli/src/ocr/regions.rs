//! The parts of a picture its words were laid out in ([`super::laid`]): its
//! tables, the figure it draws and the blocks of the rest of its text, each
//! with the box it covers and the cells of the layout it holds.
//!
//! A block of text is made of the rows the layout reads one after another
//! that stand one under another: each row reaches over some of the width of
//! the one before it and starts below it, no further down than a gap of
//! [`GAP`] times the taller of the two rows. Their own height, not that of
//! the text of the whole picture, measures the gap: the digits of a table
//! beside them are lower than their letters. The space set after a
//! paragraph keeps it in its block. A heading set close over its paragraph
//! is of its block; the columns of a page are a block each, as their rows do not
//! reach over one another, and so are the parts of a page a wider gap
//! sets apart. A table or a figure between rows parts them too.

use serde_json::{Value, json};

/// The widest gap between the rows of a block, in heights of the taller of
/// them: the space set after a paragraph is about half a line, and a row of
/// lower-case Latin alone stands in a box lower than its line.
const GAP: f64 = 2.0;
/// How far, in heights of the taller of them, a row may start above the
/// bottom of the one before it and be of its block: the rows of a block
/// touch where their lines are set close.
const OVERLAP: f64 = 0.5;

/// A cell of the layout: its row and column, and the box `[x0, y0, x1,
/// y1]` its words cover in the picture.
pub(super) struct Placed {
    pub row: u32,
    pub column: u32,
    pub bounds: [f64; 4],
}

/// A table of the layout: the rows and columns of its range, `[first
/// column, first row, last column, last row]`, and where it lies in the
/// picture, `[x0, y0, x1, y1]`, where that is known.
pub(super) struct Ruled {
    pub range: [u32; 4],
    pub bounds: Option<[f64; 4]>,
}

/// The regions of a layout whose `cells` (in the order they are read) hold
/// text `em` high, with the `tables` of the layout and the `figure` the
/// picture draws (`[x0, y0, x1, y1]`), in the order they are read: a figure
/// that holds no cell last. Each is turned by no angle: the picture it is
/// laid out in is level.
pub(super) fn regions(
    cells: &[Placed],
    tables: &[Ruled],
    figure: Option<[f64; 4]>,
    em: f64,
) -> Vec<Value> {
    let em = em.max(1.0);
    let in_table = |cell: &Placed| {
        tables.iter().position(|table| {
            (table.range[1]..=table.range[3]).contains(&cell.row)
                && (table.range[0]..=table.range[2]).contains(&cell.column)
        })
    };
    let in_figure = |cell: &Placed| {
        figure.is_some_and(|f| {
            let middle = [
                (cell.bounds[0] + cell.bounds[2]) / 2.0,
                (cell.bounds[1] + cell.bounds[3]) / 2.0,
            ];
            (f[0]..=f[2]).contains(&middle[0]) && (f[1]..=f[3]).contains(&middle[1])
        })
    };
    // The rows the figure's text is read in, from the first to the last: a
    // cell on them beside the figure is of it too, as the cells of a region
    // are those of a range.
    let figure_rows = cells
        .iter()
        .filter(|cell| in_table(cell).is_none() && in_figure(cell))
        .fold(None, |rows: Option<[u32; 2]>, cell| {
            Some(rows.map_or([cell.row, cell.row], |[first, last]| {
                [first.min(cell.row), last.max(cell.row)]
            }))
        });
    // Each region with the first row it holds, to be put in order by.
    let mut found: Vec<(u32, Region)> = vec![];
    let mut tabled: Vec<Option<usize>> = vec![None; tables.len()];
    let mut figured: Option<usize> = None;
    // The rows of text: each with the box its cells cover and the columns
    // they are in.
    let mut rows: Vec<(u32, [f64; 4], [u32; 2])> = vec![];
    for cell in cells {
        if let Some(table) = in_table(cell) {
            let at = *tabled[table].get_or_insert_with(|| {
                found.push((tables[table].range[1], Region::new("table")));
                found.len() - 1
            });
            found[at].1.hold(cell);
        } else if figure_rows.is_some_and(|[first, last]| (first..=last).contains(&cell.row)) {
            let at = *figured.get_or_insert_with(|| {
                found.push((cell.row, Region::new("figure")));
                found.len() - 1
            });
            found[at].1.hold(cell);
        } else {
            match rows.last_mut() {
                Some((row, bounds, columns)) if *row == cell.row => {
                    *bounds = union(*bounds, cell.bounds);
                    *columns = [columns[0].min(cell.column), columns[1].max(cell.column)];
                }
                _ => rows.push((cell.row, cell.bounds, [cell.column, cell.column])),
            }
        }
    }
    // The rows of text into blocks.
    let mut last: Option<(u32, [f64; 4])> = None;
    for (row, bounds, columns) in rows {
        let goes_on = last.is_some_and(|(above, before)| {
            let gap = bounds[1] - before[3];
            // A row is held no lower than the lowest a line of the picture
            // is laid out as.
            let high = (bounds[3] - bounds[1])
                .max(before[3] - before[1])
                .max(0.6 * em);
            above + 1 == row
                && bounds[0] < before[2]
                && before[0] < bounds[2]
                && gap <= GAP * high
                && gap >= -OVERLAP * high
                // Nothing the layout reads between them.
                && !found.iter().any(|(first, region)| {
                    region.kind != "text" && (above..row).contains(first)
                })
        });
        if !goes_on {
            found.push((row, Region::new("text")));
        }
        let region = &mut found.last_mut().expect("a block").1;
        region.hold(&Placed {
            row,
            column: columns[0],
            bounds,
        });
        region.columns[1] = region.columns[1].max(columns[1]);
        last = Some((row, bounds));
    }
    // Each table holds its range and lies where it is ruled, beyond the
    // words it holds; one that holds no word is a region where it lies.
    for (table, at) in tables.iter().zip(&tabled) {
        let region = match at {
            Some(at) => &mut found[*at].1,
            None if table.bounds.is_some() => {
                found.push((table.range[1], Region::new("table")));
                &mut found.last_mut().expect("a table").1
            }
            None => continue,
        };
        region.rows = [table.range[1], table.range[3]];
        region.columns = [table.range[0], table.range[2]];
        if let Some(bounds) = table.bounds {
            region.bounds = Some(bounds);
        }
    }
    if let Some(f) = figure {
        match figured {
            Some(at) => found[at].1.bounds = Some(f),
            None => found.push((
                u32::MAX,
                Region {
                    kind: "figure",
                    rows: [u32::MAX, 0],
                    columns: [u32::MAX, 0],
                    bounds: Some(f),
                },
            )),
        }
    }
    found.sort_by_key(|(first, _)| *first);
    found
        .into_iter()
        .filter_map(|(_, region)| region.record())
        .collect()
}

/// A region as it is gathered: its kind, the rows and columns of the cells
/// it holds and the box it covers.
struct Region {
    kind: &'static str,
    rows: [u32; 2],
    columns: [u32; 2],
    bounds: Option<[f64; 4]>,
}

impl Region {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            rows: [u32::MAX, 0],
            columns: [u32::MAX, 0],
            bounds: None,
        }
    }

    fn hold(&mut self, cell: &Placed) {
        self.rows = [self.rows[0].min(cell.row), self.rows[1].max(cell.row)];
        self.columns = [
            self.columns[0].min(cell.column),
            self.columns[1].max(cell.column),
        ];
        self.bounds = Some(match self.bounds {
            Some(bounds) => union(bounds, cell.bounds),
            None => cell.bounds,
        });
    }

    /// The region as the layout records it: none for one that covers no
    /// box.
    fn record(self) -> Option<Value> {
        let b = self.bounds?;
        let mut record = json!({
            "kind":self.kind,
            "box":[
                b[0].round() as i64,
                b[1].round() as i64,
                (b[2] - b[0]).round() as i64,
                (b[3] - b[1]).round() as i64
            ],
            "angle":0.0
        });
        if self.rows[0] <= self.rows[1] {
            let name =
                |column: u32| crate::excel::column_name(column).expect("a column of a sheet");
            record["range"] = json!(format!(
                "{}{}:{}{}",
                name(self.columns[0]),
                self.rows[0],
                name(self.columns[1]),
                self.rows[1]
            ));
        }
        Some(record)
    }
}

fn union(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

#[cfg(test)]
mod tests {
    use super::{Placed, Ruled, regions};
    use serde_json::json;

    /// A cell of one line 20 high at `(x, y)`, `wide` across.
    fn cell(row: u32, column: u32, x: f64, y: f64, wide: f64) -> Placed {
        Placed {
            row,
            column,
            bounds: [x, y, x + wide, y + 20.0],
        }
    }

    #[test]
    fn a_heading_and_two_columns_are_three_blocks_where_the_columns_stand_apart() {
        // A heading over the left column, close to it; the left column read
        // down, then the right one; a note set apart by a wider gap.
        let mut cells = vec![cell(1, 1, 60.0, 40.0, 100.0)];
        for n in 0..4 {
            cells.push(cell(2 + n, 1, 60.0, 80.0 + 30.0 * f64::from(n), 400.0));
        }
        for n in 0..4 {
            cells.push(cell(6 + n, 1, 700.0, 80.0 + 30.0 * f64::from(n), 400.0));
        }
        cells.push(cell(10, 1, 60.0, 300.0, 300.0));
        let found = regions(&cells, &[], None, 20.0);
        assert_eq!(
            found,
            json!([
                {"kind":"text","box":[60, 40, 400, 150],"angle":0.0,"range":"A1:A5"},
                {"kind":"text","box":[700, 80, 400, 110],"angle":0.0,"range":"A6:A9"},
                {"kind":"text","box":[60, 300, 300, 20],"angle":0.0,"range":"A10:A10"}
            ])
            .as_array()
            .unwrap()
            .clone()
        );
    }

    #[test]
    fn a_paragraph_ending_in_a_short_latin_row_is_of_its_block_by_the_height_of_its_rows() {
        // Rows 20 high in a picture whose text is laid out 14 high, as the
        // digits of a table make it: a paragraph ending in a row of
        // lower-case Latin, 11 high, the next set half a line below; then a
        // part of the page set apart by more than two rows.
        let short = Placed {
            row: 2,
            column: 1,
            bounds: [60.0, 134.0, 100.0, 145.0],
        };
        let cells = vec![
            cell(1, 1, 60.0, 100.0, 400.0),
            short,
            cell(3, 1, 60.0, 175.0, 400.0),
            cell(4, 1, 60.0, 205.0, 400.0),
            cell(5, 1, 60.0, 270.0, 400.0),
        ];
        let ranges: Vec<String> = regions(&cells, &[], None, 14.0)
            .iter()
            .map(|r| r["range"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ranges, ["A1:A4", "A5:A5"]);
    }

    #[test]
    fn a_table_holds_its_range_and_a_figure_the_rows_its_text_is_read_in() {
        // A table whose last column holds nothing on its rows, and one with
        // no word at all; a figure whose second row has a word beside it.
        let cells = vec![
            cell(1, 1, 50.0, 40.0, 60.0),
            cell(2, 1, 50.0, 70.0, 60.0),
            cell(4, 1, 400.0, 300.0, 60.0),
            cell(5, 1, 400.0, 340.0, 60.0),
            cell(5, 2, 300.0, 340.0, 20.0),
        ];
        let tables = [
            Ruled {
                range: [1, 1, 3, 2],
                bounds: Some([40.0, 30.0, 400.0, 100.0]),
            },
            Ruled {
                range: [1, 3, 2, 3],
                bounds: Some([40.0, 120.0, 400.0, 160.0]),
            },
        ];
        let found = regions(&cells, &tables, Some([350.0, 280.0, 600.0, 400.0]), 20.0);
        let ranges: Vec<(&str, &str)> = found
            .iter()
            .map(|r| (r["kind"].as_str().unwrap(), r["range"].as_str().unwrap()))
            .collect();
        assert_eq!(
            ranges,
            [("table", "A1:C2"), ("table", "A3:B3"), ("figure", "A4:B5")]
        );
    }

    #[test]
    fn a_table_parts_the_text_about_it_and_covers_its_rulings() {
        let cells = vec![
            cell(1, 1, 40.0, 40.0, 200.0),
            cell(2, 1, 50.0, 80.0, 60.0),
            cell(2, 2, 250.0, 80.0, 60.0),
            cell(3, 1, 50.0, 110.0, 60.0),
            cell(3, 2, 250.0, 110.0, 60.0),
            cell(4, 1, 40.0, 150.0, 200.0),
        ];
        let tables = [Ruled {
            range: [1, 2, 2, 3],
            bounds: Some([40.0, 70.0, 440.0, 140.0]),
        }];
        let found = regions(&cells, &tables, Some([500.0, 30.0, 700.0, 200.0]), 20.0);
        assert_eq!(
            found,
            json!([
                {"kind":"text","box":[40, 40, 200, 20],"angle":0.0,"range":"A1:A1"},
                {"kind":"table","box":[40, 70, 400, 70],"angle":0.0,"range":"A2:B3"},
                {"kind":"text","box":[40, 150, 200, 20],"angle":0.0,"range":"A4:A4"},
                {"kind":"figure","box":[500, 30, 200, 170],"angle":0.0}
            ])
            .as_array()
            .unwrap()
            .clone()
        );
    }
}
