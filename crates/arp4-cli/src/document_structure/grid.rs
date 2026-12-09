//! How corrections name cells: by the identities of their rows and columns,
//! which a layout keeps while rows and columns move, and as ranges of the
//! cells of an extraction.
use super::*;
use foldhash::HashMap;

/// A cell position: its column and row number, as [`crate::excel::coordinate`]
/// gives them.
pub(super) type Point = (u32, u32);

/// The identities of the rows and columns of an axis by position. A row or
/// column at the position its identity names (`r7` for row 7, `C` for column
/// 3), as every one is until rows or columns move, is held by its position
/// alone: a large sheet has a row for each of its texts, and their
/// identities held as texts, by position and by identity, took several
/// times the room of the rows. The others are held by position and by
/// identity.
#[derive(Default)]
struct Axis {
    /// The positions of the rows or columns at the position their identity
    /// names, in order.
    named: Vec<u32>,
    ids: BTreeMap<u32, String>,
    positions: HashMap<String, u32>,
    rows: bool,
}

impl Axis {
    fn new<S: AsRef<str>>(
        identities: impl IntoIterator<Item = (u32, S)>,
        rows: bool,
    ) -> Result<Self> {
        let mut axis = Self {
            rows,
            ..Self::default()
        };
        for (position, id) in identities {
            let id = id.as_ref();
            if axis.named_position(id) == Some(position) {
                axis.named.push(position);
                continue;
            }
            ensure!(
                axis.positions.insert(id.to_owned(), position).is_none()
                    && axis.ids.insert(position, id.to_owned()).is_none(),
                "duplicate row or column identity"
            );
        }
        axis.named.sort_unstable();
        ensure!(
            axis.named.windows(2).all(|pair| pair[0] < pair[1])
                && axis.ids.keys().all(|at| !axis.is_named(*at))
                && axis
                    .positions
                    .keys()
                    .all(|id| axis.named_position(id).is_none_or(|at| !axis.is_named(at))),
            "duplicate row or column identity"
        );
        Ok(axis)
    }

    /// The position the identity `id` names: `n` for a row `r<n>` and the
    /// number of the column for a column of capital letters, as an address
    /// writes them.
    fn named_position(&self, id: &str) -> Option<u32> {
        if self.rows {
            let digits = id.strip_prefix('r')?;
            let number: u32 = digits.parse().ok()?;
            (number > 0 && !digits.starts_with(['0', '+'])).then_some(number)
        } else if !id.is_empty() && id.len() <= 3 && id.bytes().all(|b| b.is_ascii_uppercase()) {
            let (column, _) = crate::excel::coordinate(&format!("{id}1")).ok()?;
            (crate::excel::column_name(column).ok()? == id).then_some(column)
        } else {
            None
        }
    }

    fn is_named(&self, position: u32) -> bool {
        self.named.binary_search(&position).is_ok()
    }

    /// The identity of the row or column at `position`.
    fn id(&self, position: u32) -> Option<std::borrow::Cow<'_, str>> {
        if self.is_named(position) {
            return Some(if self.rows {
                format!("r{position}").into()
            } else {
                crate::excel::column_name(position).ok()?.into()
            });
        }
        self.ids.get(&position).map(|id| id.as_str().into())
    }

    /// The position of the row or column `id`.
    fn position(&self, id: &str) -> Option<u32> {
        match self.positions.get(id) {
            Some(&position) => Some(position),
            None => self.named_position(id).filter(|&at| self.is_named(at)),
        }
    }
}

/// The identities of the rows and columns of each sheet, at the positions of
/// the extraction a correction journal belongs to. A correction names a cell
/// by them, so a row or column inserted before it changes its position but
/// not its name. A sheet without identities names its cells by address.
#[derive(Default)]
pub struct Axes {
    sheets: HashMap<String, (Axis, Axis)>,
}

impl Axes {
    /// Names the cells of `sheet` by the identities of `rows` and `columns`,
    /// each with its position: a row identity `r<n>` reads as the number n and
    /// a column identity of capital letters as itself, so cells keep their
    /// addresses until rows or columns move; any other identity reads in
    /// brackets, as in `J[ins-1]`.
    pub fn insert(
        &mut self,
        sheet: &str,
        rows: impl IntoIterator<Item = (u32, impl AsRef<str>)>,
        columns: impl IntoIterator<Item = (u32, impl AsRef<str>)>,
    ) -> Result<()> {
        let axes = (Axis::new(rows, true)?, Axis::new(columns, false)?);
        ensure!(
            self.sheets.insert(sheet.to_owned(), axes).is_none(),
            "duplicate sheet axes"
        );
        Ok(())
    }

    /// The name of the cell at `point` on `sheet`.
    pub(super) fn name(&self, sheet: &str, (column, row): Point) -> Result<String> {
        let Some((rows, columns)) = self.sheets.get(sheet) else {
            return Ok(format!("{}{row}", crate::excel::column_name(column)?));
        };
        let column = columns
            .id(column)
            .with_context(|| format!("{sheet}: column {column} has no identity"))?;
        let row = rows
            .id(row)
            .with_context(|| format!("{sheet}: row {row} has no identity"))?;
        let column = if !column.is_empty() && column.bytes().all(|b| b.is_ascii_uppercase()) {
            column.into_owned()
        } else {
            format!("[{column}]")
        };
        let row = match row.strip_prefix('r') {
            Some(number) if number.parse::<u32>().is_ok_and(|n| format!("r{n}") == *row) => {
                number.to_owned()
            }
            _ => format!("[{row}]"),
        };
        Ok(format!("{column}{row}"))
    }

    /// The position of the cell `name` names on `sheet`.
    pub(super) fn point(&self, sheet: &str, name: &str) -> Result<Point> {
        let Some((rows, columns)) = self.sheets.get(sheet) else {
            return crate::excel::coordinate(name);
        };
        let (column, row) = if let Some(rest) = name.strip_prefix('[') {
            let (column, row) = rest
                .split_once(']')
                .with_context(|| format!("invalid cell name {name}"))?;
            (column.to_owned(), row)
        } else {
            let split = name
                .find(|c: char| !c.is_ascii_uppercase())
                .with_context(|| format!("invalid cell name {name}"))?;
            (name[..split].to_owned(), &name[split..])
        };
        let row = match row.strip_prefix('[') {
            Some(id) => id
                .strip_suffix(']')
                .with_context(|| format!("invalid cell name {name}"))?
                .to_owned(),
            None => format!("r{row}"),
        };
        let column = columns
            .position(&column)
            .with_context(|| format!("{sheet}: no column {column} for {name}"))?;
        let row = rows
            .position(&row)
            .with_context(|| format!("{sheet}: no row {row} for {name}"))?;
        Ok((column, row))
    }

    /// The name of the range from `first` to `last` on `sheet`: one cell's
    /// name when they are the same cell.
    pub(super) fn range(&self, sheet: &str, (first, last): (Point, Point)) -> Result<String> {
        let first_name = self.name(sheet, first)?;
        Ok(if first == last {
            first_name
        } else {
            format!("{first_name}:{}", self.name(sheet, last)?)
        })
    }

    /// The first and last cell of the range `name` names on `sheet`.
    pub(super) fn bounds(&self, sheet: &str, name: &str) -> Result<(Point, Point)> {
        let (first, last) = name.split_once(':').unwrap_or((name, name));
        let (first, last) = (self.point(sheet, first)?, self.point(sheet, last)?);
        ensure!(
            first.0 <= last.0 && first.1 <= last.1,
            "{sheet}: reversed range {name}"
        );
        Ok((first, last))
    }
}

/// The cells of a sheet of an extraction, by row and column.
#[derive(Default)]
pub(super) struct Cells(BTreeMap<u32, BTreeSet<u32>>);

impl Cells {
    pub(super) fn of<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Result<Self> {
        let mut cells = Self::default();
        for address in addresses {
            let (column, row) = crate::excel::coordinate(address)?;
            cells.0.entry(row).or_default().insert(column);
        }
        Ok(cells)
    }

    /// How many cells lie between columns `left` and `right` of rows `top`
    /// to `bottom`.
    fn count(&self, (left, top): Point, (right, bottom): Point) -> usize {
        if left > right || top > bottom {
            return 0;
        }
        self.0
            .range(top..=bottom)
            .map(|(_, columns)| columns.range(left..=right).count())
            .sum()
    }

    /// The cells of the range from `first` to `last`, row by row.
    pub(super) fn within(&self, (first, last): (Point, Point)) -> Vec<Point> {
        self.0
            .range(first.1..=last.1)
            .flat_map(|(row, columns)| {
                columns
                    .range(first.0..=last.0)
                    .map(move |column| (*column, *row))
            })
            .collect()
    }

    /// The fewest ranges, found greedily, whose cells read row by row and range
    /// after range are `points` in their order. Each point must be a cell of
    /// the sheet, and no point may come twice.
    pub(super) fn ranges(&self, points: &[Point]) -> Vec<(Point, Point)> {
        let mut ranges = vec![];
        let mut start = 0;
        while start < points.len() {
            // The points from `start` on are taken into a range while the
            // cells of their bounds, row by row, begin with them; the range
            // ends at the last point that completes those cells.
            let (mut left, mut right, top) = (points[start].0, points[start].0, points[start].1);
            let mut bottom = top;
            // The cells within the bounds.
            let mut cells = 1;
            let mut end = start;
            let mut next = start + 1;
            while let Some(&(column, row)) = points.get(next) {
                let (previous_column, previous_row) = points[next - 1];
                if (row, column) <= (previous_row, previous_column) {
                    break;
                }
                if column < left || column > right {
                    (left, right) = (left.min(column), right.max(column));
                    cells = self.count((left, top), (right, bottom));
                }
                if row > bottom {
                    cells += self.count((left, bottom + 1), (right, row));
                    bottom = row;
                }
                // The cells after this point in its row, the last of the bounds.
                let after = self.count((column + 1, row), (right, row));
                let taken = next - start + 1;
                if cells - after != taken {
                    break;
                }
                if after == 0 {
                    end = next;
                }
                next += 1;
            }
            let bounds = points[start..=end].iter().fold(
                ((u32::MAX, u32::MAX), (0, 0)),
                |((left, top), (right, bottom)), &(column, row)| {
                    (
                        (left.min(column), top.min(row)),
                        (right.max(column), bottom.max(row)),
                    )
                },
            );
            ranges.push(bounds);
            start = end + 1;
        }
        ranges
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(addresses: &[&str]) -> Cells {
        Cells::of(addresses.iter().copied()).unwrap()
    }

    fn points(addresses: &[&str]) -> Vec<Point> {
        addresses
            .iter()
            .map(|a| crate::excel::coordinate(a).unwrap())
            .collect()
    }

    #[test]
    fn ranges_read_back_the_cells_in_their_order() {
        let sheet = cells(&["B2", "D2", "B3", "C3", "D3", "F3", "B5", "D5"]);
        for members in [
            vec!["B2", "D2", "B3", "C3", "D3"],
            vec!["B2", "D2", "B3", "D3", "B5"],
            vec!["D3", "B2", "F3"],
            vec!["B5", "D5"],
        ] {
            let members = points(&members);
            let ranges = sheet.ranges(&members);
            let read: Vec<_> = ranges.iter().flat_map(|r| sheet.within(*r)).collect();
            assert_eq!(read, members, "{ranges:?}");
        }
        assert_eq!(
            sheet.ranges(&points(&["B2", "D2", "B3", "C3", "D3"])).len(),
            1
        );
    }

    #[test]
    fn cells_are_named_by_the_identities_of_their_rows_and_columns() {
        let mut axes = Axes::default();
        axes.insert(
            "S",
            [(1, "r1"), (2, "ins-1"), (3, "r2"), (4, "r4"), (5, "r05")],
            [(1, "A"), (2, "add-1"), (3, "B"), (4, "D")],
        )
        .unwrap();
        for (point, name) in [
            ((1, 1), "A1"),
            ((3, 3), "B2"),
            ((1, 2), "A[ins-1]"),
            ((2, 3), "[add-1]2"),
            ((4, 4), "D4"),
            ((1, 5), "A[r05]"),
        ] {
            assert_eq!(axes.name("S", point).unwrap(), name);
            assert_eq!(axes.point("S", name).unwrap(), point);
        }
        assert_eq!(axes.name("other", (2, 3)).unwrap(), "B3");
        assert!(axes.name("S", (5, 1)).is_err());
        assert!(axes.point("S", "A3").is_err());
        assert!(axes.point("S", "C1").is_err());
        // An identity held at its own position and at another is held twice.
        let mut twice = Axes::default();
        assert!(
            twice
                .insert("S", [(2, "r2"), (5, "r2")], [(1, "A")])
                .is_err()
        );
        let mut twice = Axes::default();
        assert!(
            twice
                .insert("S", [(5, "r2"), (2, "r2")], [(1, "A")])
                .is_err()
        );
        let mut twice = Axes::default();
        assert!(
            twice
                .insert("S", [(1, "r1")], [(1, "A"), (1, "x")])
                .is_err()
        );
    }
}
