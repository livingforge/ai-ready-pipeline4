//! The cells of an element while row and column operations move them. A cell
//! names the row and the column it stands on rather than their numbers, so an
//! operation renumbers the lines after it and touches only the cells it
//! deletes or adds; addresses, IDs and header links are written once, after
//! the last operation. Moving the cells themselves took the operations times
//! the cells below them.
use super::*;

/// The axes of [`Moving::axes`].
const ROWS: usize = 0;
const COLUMNS: usize = 1;

/// A row or a column.
struct Line {
    /// Its number, none once deleted.
    at: Option<u32>,
    /// The cells on it, in the order of the lines crossing it.
    cells: Vec<usize>,
}

/// The rows or the columns of an element, by an index that stays theirs.
struct Axis {
    lines: Vec<Line>,
    /// The lines not deleted, by number.
    order: Vec<usize>,
}

impl Axis {
    fn new(mut numbers: Vec<u32>) -> Self {
        numbers.sort_unstable();
        numbers.dedup();
        Self {
            order: (0..numbers.len()).collect(),
            lines: numbers
                .into_iter()
                .map(|at| Line {
                    at: Some(at),
                    cells: vec![],
                })
                .collect(),
        }
    }

    /// The place in the order of the first line numbered `at` or higher.
    fn from(&self, at: u32) -> usize {
        self.order
            .partition_point(|&line| self.lines[line].at < Some(at))
    }

    fn find(&self, at: u32) -> Option<usize> {
        let line = *self.order.get(self.from(at))?;
        (self.lines[line].at == Some(at)).then_some(line)
    }

    /// The line numbered `at`, added without cells when there is none.
    fn line(&mut self, at: u32) -> usize {
        self.find(at).unwrap_or_else(|| {
            let line = self.lines.len();
            self.order.insert(self.from(at), line);
            self.lines.push(Line {
                at: Some(at),
                cells: vec![],
            });
            line
        })
    }
}

/// A header link of a cell.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    Cell(usize),
    /// The cell on this row and column, which may hold none until the new
    /// version is read.
    Place([usize; 2]),
}

struct MovingCell {
    /// The cell, its links left out while it moves.
    cell: Carried,
    /// Its row and column.
    place: [usize; 2],
    /// Whether its ID is made of its address and changes with it.
    named: bool,
    links: Vec<Link>,
}

pub(super) struct Moving {
    /// What the IDs made of an address begin with.
    prefix: String,
    axes: [Axis; 2],
    cells: Vec<MovingCell>,
}

impl Moving {
    /// Takes `cells`, those of an element on the sheet whose IDs begin with
    /// `prefix`.
    pub(super) fn new(cells: Vec<Carried>, prefix: String) -> Result<Self> {
        let points: Vec<(u32, u32)> = cells
            .iter()
            .map(|cell| point(&cell.value))
            .collect::<Result<_>>()?;
        let mut axes = [
            Axis::new(points.iter().map(|p| p.1).collect()),
            Axis::new(points.iter().map(|p| p.0).collect()),
        ];
        let by_id: HashMap<String, usize> = cells
            .iter()
            .enumerate()
            .map(|(index, cell)| Ok((string(&cell.value["id"])?.to_owned(), index)))
            .collect::<Result<_>>()?;
        let mut moving = vec![];
        for (mut cell, &(column, row)) in cells.into_iter().zip(&points) {
            // A link names a cell of the same element, as validation requires.
            let links = array(&cell.value["headers"])?
                .iter()
                .filter_map(|id| by_id.get(id.as_str()?).copied().map(Link::Cell))
                .collect();
            cell.value["headers"] = Value::Null;
            moving.push(MovingCell {
                place: [axes[ROWS].line(row), axes[COLUMNS].line(column)],
                named: string(&cell.value["id"])?.strip_prefix(prefix.as_str())
                    == Some(string(&cell.value["address"])?),
                links,
                cell,
            });
        }
        let mut order: Vec<usize> = (0..moving.len()).collect();
        order.sort_by_key(|&index| (points[index].1, points[index].0));
        for index in order {
            for (axis, line) in axes.iter_mut().zip(moving[index].place) {
                axis.lines[line].cells.push(index);
            }
        }
        Ok(Self {
            prefix,
            axes,
            cells: moving,
        })
    }

    /// The numbers of the first and the last row, or column, holding a cell.
    pub(super) fn extent(&self, rows: bool) -> Option<(u32, u32)> {
        let axis = &self.axes[usize::from(!rows)];
        let mut held = axis
            .order
            .iter()
            .map(|&line| &axis.lines[line])
            .filter(|line| !line.cells.is_empty());
        let first = held.next()?;
        let last = held.next_back().unwrap_or(first);
        Some((first.at?, last.at?))
    }

    /// Whether the row, or column, numbered `at` holds a cell.
    pub(super) fn holds(&self, rows: bool, at: u32) -> bool {
        let axis = &self.axes[usize::from(!rows)];
        axis.find(at)
            .is_some_and(|line| !axis.lines[line].cells.is_empty())
    }

    /// The numbers of the rows, or columns, holding a cell.
    pub(super) fn held(&self, rows: bool) -> impl Iterator<Item = u32> {
        let axis = &self.axes[usize::from(!rows)];
        axis.order
            .iter()
            .map(|&line| &axis.lines[line])
            .filter(|line| !line.cells.is_empty())
            .filter_map(|line| line.at)
    }

    /// Makes room for `count` lines at `at`. Returns how many cells moved.
    pub(super) fn insert(&mut self, rows: bool, at: u32, count: u32) -> usize {
        let axis = &mut self.axes[usize::from(!rows)];
        let mut moved = 0;
        for &line in &axis.order[axis.from(at)..] {
            let line = &mut axis.lines[line];
            line.at = line.at.map(|at| at + count);
            moved += line.cells.len();
        }
        moved
    }

    /// Deletes the `count` lines from `at` with their cells, telling `removed`
    /// the IDs of those the old extraction held. Returns how many cells moved.
    pub(super) fn delete(
        &mut self,
        rows: bool,
        at: u32,
        count: u32,
        mut removed: impl FnMut(&str),
    ) -> Result<usize> {
        let along = usize::from(!rows);
        let range = self.axes[along].from(at)..self.axes[along].from(at + count);
        for place in range.clone() {
            let line = self.axes[along].order[place];
            for index in std::mem::take(&mut self.axes[along].lines[line].cells) {
                if self.cells[index].cell.origin.is_some() {
                    removed(&self.id(index)?);
                }
                let crossing = self.cells[index].place[1 - along];
                let position = self.before(along, crossing, self.axes[along].lines[line].at);
                self.axes[1 - along].lines[crossing].cells.remove(position);
            }
        }
        let axis = &mut self.axes[along];
        for line in axis.order.drain(range) {
            axis.lines[line].at = None;
        }
        let mut moved = 0;
        for &line in &axis.order[axis.from(at)..] {
            let line = &mut axis.lines[line];
            line.at = line.at.map(|at| at - count);
            moved += line.cells.len();
        }
        Ok(moved)
    }

    /// How many cells of the line `crossing` the axis `along` lie on lines of
    /// that axis numbered below `at`.
    fn before(&self, along: usize, crossing: usize, at: Option<u32>) -> usize {
        self.axes[1 - along].lines[crossing]
            .cells
            .partition_point(|&index| {
                self.axes[along].lines[self.cells[index].place[along]].at < at
            })
    }

    /// The cell on the row and the column `place`.
    fn cell_at(&self, place: [usize; 2]) -> Option<usize> {
        let at = self.axes[ROWS].lines[place[ROWS]].at?;
        let index = *self.axes[COLUMNS].lines[place[COLUMNS]]
            .cells
            .get(self.before(ROWS, place[COLUMNS], Some(at)))?;
        (self.cells[index].place == place).then_some(index)
    }

    /// The cell `link` names, none when it holds none or was deleted.
    fn linked(&self, link: Link) -> Option<usize> {
        match link {
            Link::Cell(index) => self.position(self.cells[index].place).map(|_| index),
            Link::Place(place) => self.cell_at(place),
        }
    }

    /// The column and row of `place`, none once either is deleted.
    fn position(&self, place: [usize; 2]) -> Option<(u32, u32)> {
        Some((
            self.axes[COLUMNS].lines[place[COLUMNS]].at?,
            self.axes[ROWS].lines[place[ROWS]].at?,
        ))
    }

    /// The ID of the cell at `index`, which is not deleted.
    fn id(&self, index: usize) -> Result<String> {
        let cell = &self.cells[index];
        match self.position(cell.place) {
            Some(position) if cell.named => self.id_of(position),
            _ => Ok(string(&cell.cell.value["id"])?.to_owned()),
        }
    }

    fn id_of(&self, (column, row): (u32, u32)) -> Result<String> {
        Ok(format!("{}{}", self.prefix, address(row, column, true)?))
    }

    /// Adds the cells of the `count` lines room was made for at `at` to a
    /// table, shaped like its line `template`, or the `height` lines from it in
    /// turn. Each across position copies the template cell there, or the
    /// nearest earlier one on that position, so a label merged down over the
    /// template row still applies; the positions `skip` holds are left out.
    /// A header whose merge grows over the new line, and a header across the
    /// other axis, stay; any other header moves to the new line's own cell at
    /// its position. Cells the writeback left empty, and links to them, are
    /// dropped later.
    pub(super) fn extend(
        &mut self,
        rows: bool,
        (template, height): (u32, u32),
        at: u32,
        count: u32,
        merges: &Merges<'_>,
        skip: Option<&BTreeSet<u32>>,
    ) -> Result<()> {
        let along = usize::from(!rows);
        let across_kind = if rows { "column_header" } else { "row_header" };
        // The cells to copy are those the element held before the new lines.
        let mut copied = vec![];
        for new_line in at..at + count {
            let template = template + (new_line - at) % height;
            for &crossing in &self.axes[1 - along].order {
                let line = &self.axes[1 - along].lines[crossing];
                if line
                    .at
                    .is_some_and(|at| skip.is_some_and(|skip| skip.contains(&at)))
                {
                    continue;
                }
                let end = self.before(along, crossing, Some(template + 1));
                if let Some(&index) = line.cells[..end].last() {
                    copied.push((new_line, crossing, index));
                }
            }
        }
        for (new_line, crossing, index) in copied {
            let new_line = self.axes[along].line(new_line);
            let mut links = vec![];
            for link in self.cells[index].links.clone() {
                let Some(header) = self.linked(link) else {
                    continue;
                };
                // A header across the lines stays. The new line's own cell
                // heads it, unless a merge hides that cell: then the merge's
                // first cell does, the header itself when it is that merge's,
                // as a merge copied over the new lines is the new header.
                let link = if self.cells[header].cell.value["role"] == across_kind {
                    Link::Cell(header)
                } else {
                    let mut own = self.cells[header].place;
                    own[along] = new_line;
                    let (column, row) = self.position(own).context("header line missing")?;
                    match merges.hiding_at(column, row) {
                        None => Link::Place(own),
                        Some(merge) => {
                            let first = merge.split(':').next().unwrap_or(merge);
                            let (column, row) = crate::excel::coordinate(first)?;
                            Link::Place([
                                self.axes[ROWS].line(row),
                                self.axes[COLUMNS].line(column),
                            ])
                        }
                    }
                };
                if !links.contains(&link) {
                    links.push(link);
                }
            }
            let mut place = [crossing; 2];
            place[along] = new_line;
            let added = self.cells.len();
            let position = self.before(along, crossing, self.axes[along].lines[new_line].at);
            self.axes[1 - along].lines[crossing]
                .cells
                .insert(position, added);
            self.axes[along].lines[new_line].cells.push(added);
            let role = self.cells[index].cell.value["role"].clone();
            self.cells.push(MovingCell {
                cell: Carried {
                    value: json!({"id":null,"address":null,"role":role,"headers":null,
                        "text_state":"not_examined"}),
                    origin: None,
                },
                place,
                named: true,
                links,
            });
        }
        Ok(())
    }

    /// The cells left, with the addresses, IDs and links the operations gave
    /// them: those held before in their order, then those added.
    pub(super) fn finish(mut self) -> Result<Vec<Carried>> {
        let mut settled = Vec::with_capacity(self.cells.len());
        for index in 0..self.cells.len() {
            let Some((column, row)) = self.position(self.cells[index].place) else {
                continue;
            };
            let mut headers: Vec<Value> = vec![];
            for &link in &self.cells[index].links {
                let header = match (self.linked(link), link) {
                    (Some(header), _) => self.id(header)?,
                    // Still to be read from the new version, or deleted.
                    (None, Link::Place(place)) => match self.position(place) {
                        Some(position) => self.id_of(position)?,
                        None => continue,
                    },
                    (None, Link::Cell(_)) => continue,
                };
                if !headers.iter().any(|known| *known == header.as_str()) {
                    headers.push(json!(header));
                }
            }
            settled.push((index, self.id(index)?, address(row, column, true)?, headers));
        }
        Ok(settled
            .into_iter()
            .map(|(index, id, address, headers)| {
                let cell = &mut self.cells[index].cell;
                let mut value = std::mem::take(&mut cell.value);
                value["id"] = json!(id);
                value["address"] = json!(address);
                value["headers"] = json!(headers);
                Carried {
                    value,
                    origin: cell.origin.take(),
                }
            })
            .collect())
    }
}
