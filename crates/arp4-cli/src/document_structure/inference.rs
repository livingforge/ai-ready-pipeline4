//! Deterministic layout hypotheses; never used to change source cells.
//!
//! The inference reads positions, merges and formatting (bold, fill, border).
//! It compares cell texts for equality and recognizes note/list markers when
//! layout also supports prose, but does not assign table roles from words alone.
use super::*;
use crate::excel::coordinate;
use foldhash::{HashMap, HashSet};

mod filter;
mod outline;

#[derive(Clone)]
struct Cell<'a> {
    source: crate::extraction::Cell<'a>,
    /// The cell's style, from its sheet's table.
    style: &'a Value,
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}
impl Cell<'_> {
    /// Whether the cell holds something: a value, or a formula whose result
    /// the file does not hold, as programs other than Excel write it.
    fn nonempty(&self) -> bool {
        let value = self.source.value();
        if value.is_null() {
            self.formula()
        } else {
            value != ""
        }
    }
    /// The text_state the parser gives the cell: read when it holds text or
    /// a formula.
    fn text_state(&self) -> TextState {
        if self.nonempty() || self.source.formula().is_some() {
            TextState::Read
        } else {
            TextState::Empty
        }
    }
    fn bold(&self) -> bool {
        self.style["bold"] == true
    }
    fn fill(&self) -> u64 {
        self.style["fill"].as_u64().unwrap_or(0)
    }
    fn bordered(&self) -> bool {
        self.style["border"].as_u64().unwrap_or(0) > 0
    }
    fn string(&self) -> bool {
        self.source.kind() == CellKind::String
    }
    fn formula(&self) -> bool {
        self.source.formula().is_some()
    }
    fn text(&self) -> &str {
        self.source.value().as_str().unwrap_or("")
    }
    fn span(&self) -> (u32, u32) {
        (self.left, self.right)
    }
    /// Leading spaces and the indent level of the cell's format, which
    /// authors use to indent a child under its parent.
    fn indent(&self) -> usize {
        self.text()
            .chars()
            .take_while(|c| matches!(c, ' ' | '\u{3000}'))
            .count()
            + self.style["indent"].as_u64().unwrap_or(0) as usize
    }
}

/// Cells of a candidate table, as indices into the sheet's cells.
type Group = Vec<usize>;
/// A rectangle of the sheet: left, top, right, bottom.
type Extent = (u32, u32, u32, u32);
/// Header rows of an Excel table definition: (first row, row count).
type Explicit = Option<(u32, u32)>;

/// A table candidate and the candidate it is nested in, by key.
struct Candidate {
    key: usize,
    group: Group,
    explicit: Explicit,
    parent: Option<usize>,
}

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn bounds(cells: &[Cell<'_>], group: &[usize]) -> (u32, u32, u32, u32) {
    let of = || group.iter().map(|i| &cells[*i]);
    (
        of().map(|c| c.left).min().unwrap(),
        of().map(|c| c.top).min().unwrap(),
        of().map(|c| c.right).max().unwrap(),
        of().map(|c| c.bottom).max().unwrap(),
    )
}

/// The greatest of `rights` up to each of them. Of cells in column order, it
/// finds by bisection the first that may reach a column.
fn farthest(rights: impl Iterator<Item = u32>) -> Vec<u32> {
    rights
        .scan(0, |most, right| {
            *most = right.max(*most);
            Some(*most)
        })
        .collect()
}

/// Cells that start on `top`, in column order.
fn row<'a, 'b>(group: &[&'b Cell<'a>], top: u32) -> Vec<&'b Cell<'a>> {
    in_rows(group, top, top).to_vec()
}

/// Cells of a group sorted by (top, left) that start on the rows `first` to
/// `last`, found by bisection so that row-by-row reading stays linear.
fn in_rows<'g, 'a, 'b>(group: &'g [&'b Cell<'a>], first: u32, last: u32) -> &'g [&'b Cell<'a>] {
    debug_assert!(group.is_sorted_by_key(|c| (c.top, c.left)));
    let start = group.partition_point(|c| c.top < first);
    let end = start + group[start..].partition_point(|c| c.top <= last);
    &group[start..end]
}

/// The most rows a cell of the group is merged down over, after its first.
fn height(group: &[&Cell<'_>]) -> u32 {
    group.iter().map(|c| c.bottom - c.top).max().unwrap_or(0)
}

/// Cells of a group sorted by (top, left) that cover row `y`, in the group's
/// order. Only the rows within `height` (see [`height`]) above `y` can hold one.
fn covering<'g, 'a, 'b>(
    group: &'g [&'b Cell<'a>],
    height: u32,
    y: u32,
) -> impl Iterator<Item = &'b Cell<'a>> + 'g {
    in_rows(group, y.saturating_sub(height), y)
        .iter()
        .copied()
        .filter(move |c| c.bottom >= y)
}

fn valued<'a, 'b>(cells: Vec<&'b Cell<'a>>) -> Vec<&'b Cell<'a>> {
    cells.into_iter().filter(|c| c.nonempty()).collect()
}

/// The empty boxes (left, top, right, bottom, and whether it is an empty
/// merged range) that are fields of a ruled table. An empty merged range is a
/// field drawn on purpose; an empty ruled cell is one only when its row reaches
/// a value of `free` through boxes, so a ruled blank line between two tables
/// separates them.
fn fields(
    cells: &[Cell<'_>],
    free: &[usize],
    boxes: &[(Extent, bool)],
) -> Vec<(u32, u32, u32, u32)> {
    let mut at: HashMap<(u32, u32), usize> = HashMap::default();
    for (k, &((left, top, right, bottom), _)) in boxes.iter().enumerate() {
        for y in top..=bottom {
            for x in left..=right {
                at.insert((x, y), k);
            }
        }
    }
    let beside = |(left, top, right, bottom): (u32, u32, u32, u32)| {
        (top..=bottom).flat_map(move |y| [(left.wrapping_sub(1), y), (right.saturating_add(1), y)])
    };
    let mut reached = vec![false; boxes.len()];
    let mut pending = vec![];
    for c in free.iter().map(|&i| &cells[i]) {
        for position in beside((c.left, c.top, c.right, c.bottom)) {
            if let Some(&k) = at.get(&position)
                && !reached[k]
            {
                reached[k] = true;
                pending.push(k);
            }
        }
    }
    while let Some(k) = pending.pop() {
        for position in beside(boxes[k].0) {
            if let Some(&next) = at.get(&position)
                && !reached[next]
            {
                reached[next] = true;
                pending.push(next);
            }
        }
    }
    boxes
        .iter()
        .zip(reached)
        .filter(|((_, merged), reached)| *merged || *reached)
        .map(|((extent, _), _)| *extent)
        .collect()
}

/// Groups of cells that share an edge, directly or through the empty fields of
/// a ruled table (`boxes`: left, top, right, bottom; see [`fields`]). A box
/// joins what lies above or below it only across the same columns, and what
/// lies beside it only across the same rows, as the fields of one grid line up.
/// Boxes belong to no group. Corner-only contacts do not join two tables.
/// Returns single cells when the sheet exceeds the comparison budget.
fn components(
    cells: &[Cell<'_>],
    boxes: &[(u32, u32, u32, u32)],
    assigned: &BTreeSet<usize>,
) -> (Vec<Group>, bool) {
    let free: Vec<_> = (0..cells.len()).filter(|i| !assigned.contains(i)).collect();
    let mut budget = 2_000_000u64;
    // Cells, then boxes after them, as nodes of one union-find.
    let extent = |i: usize| -> (u32, u32, u32, u32) {
        match cells.get(i) {
            Some(c) => (c.left, c.top, c.right, c.bottom),
            None => boxes[i - cells.len()],
        }
    };
    let nodes: Vec<usize> = free
        .iter()
        .copied()
        .chain(cells.len()..cells.len() + boxes.len())
        .collect();
    let mut parent: Vec<_> = (0..cells.len() + boxes.len()).collect();
    let mut occupied: HashMap<(u32, u32), usize> = HashMap::default();
    let mut exhausted = false;
    for &i in &nodes {
        let (left, top, right, bottom) = extent(i);
        let area = u64::from(right - left + 1) * u64::from(bottom - top + 1);
        if area > budget {
            exhausted = true;
            break;
        }
        budget -= area;
        for y in top..=bottom {
            for x in left..=right {
                if let Some(j) = occupied.insert((x, y), i) {
                    let (r, s) = (root(&mut parent, j), root(&mut parent, i));
                    parent[s] = r;
                }
            }
        }
    }
    if !exhausted {
        for &i in &nodes {
            let (left, top, right, bottom) = extent(i);
            let beside = (top..=bottom).map(|y| ((right.saturating_add(1), y), true));
            let below = (left..=right).map(|x| ((x, bottom.saturating_add(1)), false));
            for (position, across) in beside.chain(below) {
                let Some(&j) = occupied.get(&position) else {
                    continue;
                };
                let other = extent(j);
                let aligned = if across {
                    (other.1, other.3) == (top, bottom)
                } else {
                    (other.0, other.2) == (left, right)
                };
                if (i < cells.len() && j < cells.len()) || aligned {
                    let (r, s) = (root(&mut parent, j), root(&mut parent, i));
                    parent[s] = r;
                }
            }
        }
        // A cell merged across columns joins the empty fields of one row that
        // line its whole top or bottom edge, as a name merged to the end of
        // a band under a band of fields.
        for &i in &free {
            let (left, top, right, bottom) = extent(i);
            if right == left {
                continue;
            }
            for y in [top.checked_sub(1), bottom.checked_add(1)]
                .into_iter()
                .flatten()
            {
                let along: Option<Vec<usize>> = (left..=right)
                    .map(|x| {
                        occupied.get(&(x, y)).copied().filter(|&j| {
                            let (l, t, r, b) = extent(j);
                            j >= cells.len() && t == y && b == y && l >= left && r <= right
                        })
                    })
                    .collect();
                for j in along.into_iter().flatten() {
                    let (r, s) = (root(&mut parent, j), root(&mut parent, i));
                    parent[s] = r;
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Group> = BTreeMap::new();
    for &i in &free {
        let key = if exhausted { i } else { root(&mut parent, i) };
        groups.entry(key).or_default().push(i);
    }
    (groups.into_values().collect(), exhausted)
}

/// Sparse, unbordered text with an explicit note marker beside a bordered
/// column is a side annotation, not a bridge between neighboring tables. A
/// bordered cell in that column (typically its header) keeps it in the grid.
/// So is sparse plain text in the margin left of a bordered grid.
fn side_annotations(cells: &[Cell<'_>], assigned: &BTreeSet<usize>) -> Vec<usize> {
    let mut columns = HashMap::<u32, Vec<&Cell<'_>>>::default();
    let mut bordered_rows = HashMap::<u32, Vec<u32>>::default();
    for cell in cells.iter().filter(|c| c.nonempty()) {
        columns.entry(cell.left).or_default().push(cell);
        if cell.bordered() {
            bordered_rows.entry(cell.left).or_default().push(cell.top);
        }
    }
    // A column may host another table farther down the sheet. Only the
    // contiguous bordered run next to the annotation defines its context.
    let mut bordered_runs = HashMap::<(u32, u32), (u32, u32)>::default();
    for (column, rows) in &mut bordered_rows {
        rows.sort_unstable();
        rows.dedup();
        let mut start = 0;
        while start < rows.len() {
            let mut end = start + 1;
            while end < rows.len() && rows[end - 1].checked_add(1) == Some(rows[end]) {
                end += 1;
            }
            if end - start >= 3 {
                for &row in &rows[start..end] {
                    bordered_runs.insert((*column, row), (rows[start], rows[end - 1]));
                }
            }
            start = end;
        }
    }
    let annotation = |c: &Cell<'_>| {
        c.string()
            && c.text().trim_start().starts_with('※')
            && !c.bold()
            && !c.bordered()
            && c.fill() == 0
            && c.left == c.right
    };
    // Marks written in the margin left of a bordered grid, such as revision
    // marks: plain text in the column just outside its first column, beside a
    // few of its records but not its first row.
    let plain = |c: &Cell<'_>| c.string() && !c.bordered() && c.fill() == 0 && !c.bold();
    // The cells ending in each column, in row order.
    let mut ending = HashMap::<u32, Vec<&Cell<'_>>>::default();
    for cell in cells.iter().filter(|c| c.nonempty()) {
        ending.entry(cell.right).or_default().push(cell);
    }
    // Whether the cells of a margin column beside a bordered run are a few
    // plain ones below its first row, by column and run.
    let mut sparse = HashMap::<(u32, u32, u32), bool>::default();
    let mut margins = vec![];
    for (i, c) in cells.iter().enumerate() {
        if assigned.contains(&i) || !c.nonempty() || !plain(c) {
            continue;
        }
        let Some(&(top, bottom)) = bordered_runs.get(&(c.right + 1, c.top)) else {
            continue;
        };
        let few = *sparse.entry((c.right, top, bottom)).or_insert_with(|| {
            let column = &ending[&c.right];
            let local = &column[column.partition_point(|o| o.top < top)
                ..column.partition_point(|o| o.top <= bottom)];
            local.iter().all(|o| plain(o) && o.top > top)
                && local.len() * 2 <= (bottom - top) as usize
        });
        if c.top > top && few {
            margins.push(i);
        }
    }
    margins
        .into_iter()
        .chain(
            cells
                .iter()
                .enumerate()
                .filter(|(i, c)| {
                    !assigned.contains(i)
                        && c.nonempty()
                        && annotation(c)
                        && c.left.checked_sub(1).is_some_and(|left| {
                            bordered_runs
                                .get(&(left, c.top))
                                .is_some_and(|(top, bottom)| {
                                    columns.get(&c.left).is_some_and(|column| {
                                        let first = column.partition_point(|cell| cell.top < *top);
                                        let last =
                                            column.partition_point(|cell| cell.top <= *bottom);
                                        let local = &column[first..last];
                                        !local.is_empty()
                                            && local.len() <= 2
                                            && local.iter().all(|cell| annotation(cell))
                                    })
                                })
                        })
                })
                .map(|(i, _)| i),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Plain list items between grids, or a short list beside many bordered
/// records, are prose candidates. A marker alone is insufficient: a list can
/// also be the value of a column in an otherwise regular table.
fn prose_bullets(cells: &[Cell<'_>], assigned: &BTreeSet<usize>) -> Vec<usize> {
    let bullet = |c: &Cell<'_>| {
        c.string()
            && c.nonempty()
            && !c.bordered()
            && !c.bold()
            && c.fill() == 0
            && matches!(
                c.text().trim_start().chars().next(),
                Some('・' | '●' | '○' | '•')
            )
    };
    let mut row_counts = HashMap::<u32, (usize, usize, usize)>::default();
    let mut bordered_left = HashMap::<u32, BTreeSet<u32>>::default();
    let mut bullet_rows = HashMap::<u32, Vec<u32>>::default();
    for c in cells.iter().filter(|c| c.nonempty()) {
        let counts = row_counts.entry(c.top).or_default();
        counts.0 += 1;
        counts.1 += usize::from(c.bordered());
        counts.2 += usize::from(c.bordered() && (c.bold() || c.fill() != 0));
        if c.bordered() {
            bordered_left.entry(c.right + 1).or_default().insert(c.top);
        }
        if bullet(c) {
            bullet_rows.entry(c.left).or_default().push(c.top);
        }
    }
    // Whether each run of bullets on consecutive rows of a column lies beside
    // bordered records, decided once for the run rather than for every bullet
    // in it, by (column, row).
    let mut beside = HashMap::<(u32, u32), bool>::default();
    for (&column, rows) in &mut bullet_rows {
        rows.sort_unstable();
        rows.dedup();
        let mut start = 0;
        while start < rows.len() {
            let mut end = start + 1;
            while end < rows.len() && rows[end - 1].checked_add(1) == Some(rows[end]) {
                end += 1;
            }
            let run = &rows[start..end];
            let listed = bordered_left.get(&column).is_some_and(|neighbor| {
                run.len() >= 2
                    && neighbor.len() >= run.len() * 2
                    && run.iter().all(|row| neighbor.contains(row))
            });
            for &row in run {
                beside.insert((column, row), listed);
            }
            start = end;
        }
    }
    cells
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            if assigned.contains(i) || !bullet(c) {
                return false;
            }
            let isolated = row_counts.get(&c.top).is_some_and(|counts| counts.0 == 1)
                && c.top
                    .checked_sub(1)
                    .and_then(|row| row_counts.get(&row))
                    .is_some_and(|counts| counts.1 >= 2)
                && c.top
                    .checked_add(1)
                    .and_then(|row| row_counts.get(&row))
                    .is_some_and(|counts| counts.2 >= 2);
            if isolated {
                return true;
            }
            beside.get(&(c.left, c.top)).copied().unwrap_or(false)
        })
        .map(|(i, _)| i)
        .collect()
}

/// The extent of each group, `None` for an empty one.
fn extents(cells: &[Cell<'_>], groups: &[Group]) -> Vec<Option<Extent>> {
    groups
        .iter()
        .map(|group| (!group.is_empty()).then(|| bounds(cells, group)))
        .collect()
}

/// Groups by the left column, top row and right column of their extents,
/// kept as the extents change, so a group is found by its edge rather than
/// among all groups.
struct ByEdge(HashMap<(u32, u32, u32), Vec<usize>>);

impl ByEdge {
    fn new(extents: &[Option<Extent>], keep: impl Fn(usize) -> bool) -> Self {
        let mut index: HashMap<(u32, u32, u32), Vec<usize>> = HashMap::default();
        for (i, extent) in extents.iter().enumerate() {
            if let Some((left, top, right, _)) = extent
                && keep(i)
            {
                index.entry((*left, *top, *right)).or_default().push(i);
            }
        }
        Self(index)
    }

    fn get(&self, edge: (u32, u32, u32)) -> &[usize] {
        self.0.get(&edge).map_or(&[], Vec::as_slice)
    }

    /// Moves group `i` from the edge of `from` to that of `to`.
    fn change(&mut self, i: usize, from: Option<Extent>, to: Option<Extent>) {
        if let Some((left, top, right, _)) = from
            && let Some(groups) = self.0.get_mut(&(left, top, right))
        {
            groups.retain(|&g| g != i);
        }
        if let Some((left, top, right, _)) = to {
            self.0.entry((left, top, right)).or_default().push(i);
        }
    }
}

/// Attaches a standalone caption across a single blank row, except the document heading.
fn attach_captions(cells: &[Cell<'_>], remaining: &mut [Group]) {
    let captions: Vec<_> = remaining
        .iter()
        .enumerate()
        .filter(|(_, g)| g.len() == 1)
        .map(|(i, g)| (i, g[0]))
        .collect();
    let mut extents = extents(cells, remaining);
    // Only groups of several cells take a caption; a group keeps that size,
    // as captions join only them and only a caption leaves its group.
    let mut by_edge = ByEdge::new(&extents, |i| remaining[i].len() > 1);
    for (slot, id) in captions {
        if remaining[slot].is_empty() {
            continue;
        }
        let caption = &cells[id];
        if caption.top <= 2 || !caption.bold() || caption.left == caption.right {
            continue;
        }
        let candidates: Vec<_> = by_edge
            .get((caption.left, caption.bottom + 2, caption.right))
            .iter()
            .copied()
            .filter(|&i| i != slot && remaining[i].len() > 1)
            .collect();
        if let [target] = candidates.as_slice() {
            remaining[*target].push(id);
            remaining[slot].clear();
            let extent = Some(bounds(cells, &remaining[*target]));
            by_edge.change(*target, extents[*target], extent);
            extents[*target] = extent;
            extents[slot] = None;
        }
    }
}

/// Attaches a row of bold headers to the records that begin one blank row
/// below it in the same columns.
fn attach_headers(cells: &[Cell<'_>], remaining: &mut [Group]) {
    let mut extents = extents(cells, remaining);
    let mut by_edge = ByEdge::new(&extents, |_| true);
    for slot in 0..remaining.len() {
        let head = &remaining[slot];
        let (left, top, right, bottom) = match (head.as_slice(), extents[slot]) {
            ([] | [_], _) | (_, None) => continue,
            (_, Some(extent)) => extent,
        };
        if top != bottom
            || !head
                .iter()
                .all(|i| cells[*i].bold() && cells[*i].nonempty())
        {
            continue;
        }
        let spans: BTreeSet<_> = head.iter().map(|i| cells[*i].span()).collect();
        let targets: Vec<_> = by_edge
            .get((left, bottom + 2, right))
            .iter()
            .copied()
            .filter(|&other| {
                let group = &remaining[other];
                if other == slot || group.is_empty() {
                    return false;
                }
                let t = bottom + 2;
                let first: Vec<_> = group.iter().filter(|i| cells[**i].top == t).collect();
                first
                    .iter()
                    .map(|i| cells[**i].span())
                    .collect::<BTreeSet<_>>()
                    == spans
                    && !first.iter().all(|i| cells[**i].bold())
            })
            .collect();
        if let [target] = targets.as_slice() {
            let head = std::mem::take(&mut remaining[slot]);
            remaining[*target].extend(head);
            let extent = Some(bounds(cells, &remaining[*target]));
            by_edge.change(*target, extents[*target], extent);
            by_edge.change(slot, extents[slot], None);
            extents[*target] = extent;
            extents[slot] = None;
        }
    }
}

/// Joins columns set apart by one blank column to the table on their left
/// when they cover the same rows and have no row labels of their own.
fn join_columns(cells: &[Cell<'_>], remaining: &mut [Group]) {
    // A group's extent, whether it is one column, and whether it has row
    // labels of its own, kept for the groups not yet joined.
    let shape = |group: &Group| {
        let (left, top, right, bottom) = bounds(cells, group);
        let single = group.iter().all(|i| cells[*i].left == left);
        let labelled = group
            .iter()
            .map(|i| &cells[*i])
            .any(|c| c.left == left && c.top > top && c.string() && c.nonempty());
        ((left, top, right, bottom), single, labelled)
    };
    let mut shapes: Vec<_> = remaining
        .iter()
        .map(|group| (!group.is_empty()).then(|| shape(group)))
        .collect();
    // Groups by their first column and their first and last rows, in order.
    let mut by_edge: HashMap<(u32, u32, u32), Vec<usize>> = HashMap::default();
    for (b, found) in shapes.iter().enumerate() {
        if let Some(((left, top, _, bottom), ..)) = found {
            by_edge.entry((*left, *top, *bottom)).or_default().push(b);
        }
    }
    // Once over the groups is enough: what joins a group lies on its right
    // and covers its rows, so only its last column changes. No group that
    // found none to join finds one later, and the edges stay as gathered.
    for a in 0..remaining.len() {
        while let Some(((_, top, right, bottom), false, _)) = shapes[a] {
            let joined = right
                .checked_add(2)
                .and_then(|left| by_edge.get(&(left, top, bottom)))
                .into_iter()
                .flatten()
                .find_map(|&b| {
                    let ((_, _, right, _), single, labelled) = shapes[b]?;
                    (single || !labelled).then_some((b, right))
                });
            let Some((b, last)) = joined else { break };
            let moved = std::mem::take(&mut remaining[b]);
            remaining[a].extend(moved);
            if let Some(((_, _, right, _), ..)) = &mut shapes[a] {
                *right = last;
            }
            shapes[b] = None;
        }
    }
}

/// A stepped row-label column may not touch the rest of its row. Join short,
/// bordered fragments under the same header when their rows already contain
/// records to the right: the header of the first column, or one merged over
/// columns to step across, with other columns on its left. A shared outer
/// border alone does not qualify.
fn attach_stepped_labels(cells: &[Cell<'_>], groups: &mut Vec<Candidate>) -> Result<()> {
    let mut candidate_headers = vec![];
    for Candidate {
        group: table,
        explicit,
        ..
    } in groups.iter()
    {
        if explicit.is_some() || table.len() < 4 {
            candidate_headers.push(vec![]);
            continue;
        }
        let view: Vec<_> = table.iter().map(|&i| &cells[i]).collect();
        let layout = layout(&view, None)?;
        let stubs = layout.header.map_or(vec![], |header| {
            view.iter()
                .filter(|c| {
                    c.top == header.0
                        && c.bottom == header.1
                        && (c.left == layout.left || c.right > c.left)
                        && c.right < layout.right
                })
                .map(|c| (header.1, c.left, c.right, layout.bottom))
                .collect()
        });
        candidate_headers.push(stubs);
    }
    let mut moves = vec![];
    for (source, candidate) in groups.iter().enumerate() {
        let (fragment, explicit) = (&candidate.group, candidate.explicit);
        if explicit.is_some()
            || fragment.len() > 3
            || fragment
                .iter()
                .any(|&i| !cells[i].nonempty() || !cells[i].bordered() || !cells[i].string())
        {
            continue;
        }
        let targets: Vec<_> = groups
            .iter()
            .zip(&candidate_headers)
            .enumerate()
            .filter_map(|(target, (Candidate { group: table, .. }, stubs))| {
                if target == source {
                    return None;
                }
                let fits = stubs
                    .iter()
                    .any(|&(header_end, stub_left, stub_right, bottom)| {
                        fragment.iter().all(|&i| {
                            let c = &cells[i];
                            c.top > header_end
                                && c.bottom <= bottom
                                && c.left >= stub_left
                                && c.right <= stub_right
                                && table.iter().map(|&i| &cells[i]).any(|record| {
                                    record.top <= c.top
                                        && record.bottom >= c.top
                                        && record.left > stub_right
                                        && record.nonempty()
                                        && record.bordered()
                                })
                        })
                    });
                fits.then_some(target)
            })
            .collect();
        if let [target] = targets.as_slice() {
            moves.push((source, *target));
        }
    }
    for (source, target) in moves {
        let fragment = std::mem::take(&mut groups[source].group);
        groups[target].group.extend(fragment);
    }
    groups.retain(|candidate| !candidate.group.is_empty());
    for candidate in groups {
        candidate
            .group
            .sort_by_key(|&i| (cells[i].top, cells[i].left));
    }
    Ok(())
}

/// Where a table's title and header rows are.
struct Layout {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
    /// Every cell is in one column.
    single: bool,
    /// The first row is one cell across the whole table.
    caption: bool,
    /// First and last header row.
    header: Option<(u32, u32)>,
    /// The header row is as plain as the records ([`plain_header`]): weaker
    /// evidence than a marked one that a table begins there.
    plain: bool,
}

/// A repeated, numbered record key such as `TC-510`. The suffix is a value
/// shape, not a document-specific word; it can link bands whose formatting
/// and column widths change between pages.
fn numbered_key(text: &str) -> Option<(&str, usize, u64)> {
    let start = text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (prefix, digits) = text.split_at(start);
    if digits.len() < 2 || !prefix.chars().any(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some((prefix, digits.len(), digits.parse().ok()?))
}

/// A run of numbered record keys: their prefix, digit count, and first and
/// last number.
type Series = (String, usize, u64, u64);

fn record_series(group: &[&Cell<'_>], left: u32) -> Option<Series> {
    let keys: Vec<_> = group
        .iter()
        .filter(|c| c.left == left && c.nonempty())
        .filter_map(|c| numbered_key(c.text()))
        .collect();
    let first = *keys.first()?;
    if keys.len() < 2
        || !keys.iter().enumerate().all(|(offset, key)| {
            key.0 == first.0
                && key.1 == first.1
                && first.2.checked_add(offset as u64) == Some(key.2)
        })
    {
        return None;
    }
    Some((first.0.to_owned(), first.1, first.2, keys.last()?.2))
}

/// The last row of the headings that start on the rows `top` to `end`, where
/// some are merged down past `end`: the row they reach when the rows between
/// hold subheadings, each under a wider heading merged across its columns, or
/// hold nothing. So do rows of second lines written under headings of their
/// own width without merging ([`second_lines`]). Other rows of cells that
/// each lie under a heading of their own width are records beside a label
/// merged down over them, as a category over its records, and the headings
/// end at `end`.
fn headings_end(group: &[&Cell<'_>], top: u32, mut end: u32) -> u32 {
    loop {
        let heads = valued(in_rows(group, top, end).to_vec());
        let Some(deep) = heads.iter().map(|c| c.bottom).max().filter(|d| *d > end) else {
            return end;
        };
        let below = valued(in_rows(group, end + 1, deep).to_vec());
        let subheading = |c: &&Cell<'_>| {
            heads.iter().any(|h| {
                h.bottom < c.top && h.left <= c.left && c.right <= h.right && h.span() != c.span()
            })
        };
        if !below.is_empty()
            && !below.iter().any(subheading)
            && !second_lines(group, &heads, &below, deep)
        {
            return end;
        }
        end = deep;
    }
}

/// Whether the cells `below` the headings `heads`, down to the row `deep`
/// that those merged down reach, are second lines of headings rather than
/// records: all texts, and either all notes in brackets or of a unit, as
/// (千円) under 売上, or texts over numbers where most headings are merged
/// down to `deep`, as authors merge down every heading of one line. Records
/// beside a category merged down leave most headings of the row unmerged.
fn second_lines(group: &[&Cell<'_>], heads: &[&Cell<'_>], below: &[&Cell<'_>], deep: u32) -> bool {
    if below.iter().any(|c| number_like(c)) {
        return false;
    }
    let note = |c: &&Cell<'_>| {
        let text = c.text().trim();
        text.starts_with("単位")
            || [
                ('(', ')'),
                ('（', '）'),
                ('[', ']'),
                ('［', '］'),
                ('【', '】'),
                ('〔', '〕'),
            ]
            .iter()
            .any(|(open, close)| text.starts_with(*open) && text.ends_with(*close))
    };
    if below.iter().all(note) {
        return true;
    }
    let merged = heads.iter().filter(|h| h.bottom == deep).count();
    if merged * 2 <= heads.len()
        || !heads
            .iter()
            .all(|h| h.bottom == deep || h.bottom < below[0].top)
    {
        return false;
    }
    // How many values lie under each of them, and whether all are numbers:
    // gathered in one pass, as a wide table has many of both.
    let mut under: HashMap<(u32, u32), (usize, bool)> =
        below.iter().map(|c| (c.span(), (0, true))).collect();
    for c in group.iter().filter(|c| c.top > deep && c.nonempty()) {
        if let Some((count, numbers)) = under.get_mut(&c.span()) {
            *count += 1;
            *numbers = *numbers && number_like(c);
        }
    }
    under
        .values()
        .any(|&(count, numbers)| count >= 2 && numbers)
}

/// Whether a cell starting on the rows `top` to `end` is a label merged down
/// over records after `end` rather than a heading: it reaches the last row,
/// or its column holds another cell of its look merged down below it, as the
/// categories of a list are. Its row is then a record, and no heading row.
fn labels_merged_down(group: &[&Cell<'_>], top: u32, end: u32) -> bool {
    let bottom = group.iter().map(|c| c.bottom).max().unwrap_or(end);
    in_rows(group, top, end)
        .iter()
        .filter(|h| h.nonempty() && h.bottom > end)
        .any(|h| {
            h.bottom == bottom
                || group.iter().any(|c| {
                    c.top > h.bottom
                        && c.bottom > c.top
                        && c.span() == h.span()
                        && c.nonempty()
                        && (c.bold(), c.fill()) == (h.bold(), h.fill())
                })
        })
}

/// Whether `c` holds a number, a date or a time, or a text written as one:
/// digits with a sign, a currency mark, separators and a short unit, as
/// "1,200円", "12.5%" or "2026/10/01". The cells of a document without cell
/// types are all text.
fn number_like(c: &Cell<'_>) -> bool {
    static NUMBER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = NUMBER.get_or_init(|| {
        regex::Regex::new(r"^[+\-−△▲]?[¥￥$€]?\(?\d[\d,，]*(?:[.:/\-]\d+)*\)?\s*[^\d\s]{0,2}$")
            .expect("the pattern of a number is valid")
    });
    !c.string() || pattern.is_match(c.text().trim())
}

/// Whether the numbers written in `texts` count on from one another by one
/// step, as years and months do. They may start again once, from the first
/// of them (1月 after 12月).
fn counts(texts: &[&str]) -> bool {
    let digits = |text: &&str| -> Option<i64> {
        let number: String = text.chars().filter(char::is_ascii_digit).collect();
        number.parse().ok()
    };
    texts
        .iter()
        .map(digits)
        .collect::<Option<Vec<_>>>()
        .is_some_and(|n| {
            let step = n
                .windows(2)
                .map(|pair| pair[1] - pair[0])
                .find(|by| *by > 0);
            let again = n.windows(2).filter(|pair| pair[1] < pair[0]).count();
            step.is_some_and(|step| {
                again <= 1
                    && n.windows(2).all(|pair| {
                        pair[1] - pair[0] == step
                            || (pair[1] < pair[0] && (pair[1] == 1 || pair[1] == step))
                    })
            })
        })
}

/// The header rows of a table whose source draws its boundary and does not
/// tell its header, as a Word table without repeated or emphasized rows and
/// a ruled table of a PDF page: the first row of a table of three or more
/// columns, `first_height` rows of the sheet, with the rows of the
/// subheadings under it ([`headings_end`]). None when that row reads as a
/// record: a label of it is merged down over records ([`labels_merged_down`]),
/// or it holds a number over numbers and no text over numbers. Numbers that
/// count on from one another, as years and months, are headings, and may
/// start again once, as the months of a year that begins in April (12月 and
/// then 1月). A text its column holds again tells nothing: a heading as 必須
/// stands over that mark. A number or a date over words, over a code or over
/// one number alone, and a code, is a value beside its label, as in the rows
/// of a form, and the row a record too, unless the numbers of the row count
/// on from one another.
fn assumed_header_rows(
    group: &[&Cell<'_>],
    (left, top, right, bottom): Extent,
    first_height: u32,
    rows: u32,
) -> u32 {
    // Cells filled differently tell the rows that head the table, as those
    // of a sheet do: the first rows in fills no record uses. A first row
    // filled in part, its fills in the same columns as those of the next,
    // is a row of labels beside their values, and no heading.
    let fills: BTreeSet<u64> = valued(group.to_vec()).iter().map(|c| c.fill()).collect();
    if fills.len() >= 2 && rows >= 2 {
        if let Some(end) = header_end(group, top, false).filter(|end| *end < bottom) {
            return end - top + 1;
        }
        let filled = |y: u32| -> BTreeSet<u32> {
            valued(row(group, y))
                .iter()
                .filter(|c| c.fill() != 0)
                .map(|c| c.left)
                .collect()
        };
        // The first rows whose cells are all filled, where a row after
        // them is not, are set apart as headings are.
        let tops: BTreeSet<u32> = valued(group.to_vec()).iter().map(|c| c.top).collect();
        let whole = |y: &&u32| valued(row(group, **y)).iter().all(|c| c.fill() != 0);
        let leading = tops.iter().take_while(whole).count();
        if leading > 0
            && leading < tops.len()
            && let Some(after) = tops.iter().nth(leading)
        {
            return after - top;
        }
        let first = filled(top);
        let all = valued(row(group, top)).len();
        let next = group.iter().map(|c| c.top).filter(|y| *y > top).min();
        if !first.is_empty() && first.len() < all && next.is_some_and(|y| filled(y) == first) {
            return 0;
        }
    }
    if right - left < 2 || rows < 2 {
        return 0;
    }
    let end = headings_end(group, top, top + first_height.max(1) - 1);
    if end >= bottom || labels_merged_down(group, top, end) {
        return 0;
    }
    let heads = valued(in_rows(group, top, end).to_vec());
    let body = valued(group.iter().copied().filter(|c| c.top > end).collect());
    let (mut contrast, mut counted) = (false, vec![]);
    // The numbers of the row that stand over no column of numbers, and
    // whether it holds a code.
    let (mut over_words, mut codes) = (vec![], false);
    let code =
        |c: &Cell<'_>| identifier(c) && c.text().chars().filter(char::is_ascii_digit).count() >= 3;
    for h in &heads {
        let under: Vec<_> = body.iter().filter(|c| c.span() == h.span()).collect();
        let numbers = under.len() >= 2 && under.iter().all(|c| number_like(c));
        match (number_like(h), numbers) {
            (false, true) => contrast = true,
            (true, true) => counted.push(h.text().trim()),
            // Over words, over a code or over one number: no column of
            // numbers stands under it.
            (true, false) if !under.is_empty() => over_words.push(h.text().trim()),
            // A code is a value whatever stands under it: a date, a
            // number or another code as well as words.
            (false, false) if code(h) => codes = true,
            _ => {}
        }
    }
    let counting = counted.len() >= 2 && counts(&counted);
    if !counted.is_empty() && !counting && !contrast {
        return 0;
    }
    let figures: Vec<&str> = counted.iter().chain(&over_words).copied().collect();
    if codes || (!over_words.is_empty() && !(figures.len() >= 2 && counts(&figures))) {
        return 0;
    }
    end - top + 1
}

/// The last header row when the rows from `header_top` are set apart from the
/// records by bold text or by a fill the records do not use.
fn header_end(group: &[&Cell<'_>], header_top: u32, single: bool) -> Option<u32> {
    let first_all = row(group, header_top);
    let first = valued(first_all.clone());
    let last = |cells: &[&Cell<'_>]| cells.iter().map(|c| c.bottom).max().unwrap();
    let all_bold = |cells: &[&Cell<'_>]| cells.iter().all(|c| c.bold());
    if first.is_empty() {
        return None;
    }
    // Merged headings may have unfilled placeholder cells. Compare the cells
    // that actually carry headings, rather than the placeholders underneath.
    // Headings may be filled differently, such as a group of columns or the
    // weekend in its own color; each is still a fill.
    let shades: BTreeSet<u64> = first.iter().map(|c| c.fill()).collect();
    let shaded = !shades.contains(&0);
    let shade = |c: &&Cell<'_>| shades.contains(&c.fill());
    // Whether the header may go on into a row: its headings in its fills,
    // and no formula, though its value is not yet calculated, as records may
    // keep every column's fill under its heading.
    let heading = |line: &[&Cell<'_>]| {
        line.iter()
            .all(|c| !c.formula() && (!c.nonempty() || shade(c)))
    };
    // Fills that the header rows share and no record uses.
    let mut fill_end = None;
    if shaded && (first.len() >= 2 || single) {
        let mut end = headings_end(group, header_top, header_top);
        'header: loop {
            let next = row(group, end + 1);
            let headings = valued(next.clone());
            if headings.is_empty() || !heading(&next) {
                break;
            }
            // A heading merged down takes the rows beside it, which must be
            // headings too, as a category merged down beside its records is
            // none.
            let mut reach = last(&headings);
            let mut y = end + 2;
            while y <= reach {
                let beside = row(group, y);
                if !heading(&beside) {
                    break 'header;
                }
                reach = valued(beside)
                    .iter()
                    .map(|c| c.bottom)
                    .fold(reach, u32::max);
                y += 1;
            }
            end = reach;
        }
        let next_row = group
            .iter()
            .filter(|c| c.top > end && c.nonempty())
            .map(|c| c.top)
            .min();
        // Records may keep the header's fill on their labels at the left, as a
        // list written across the page shades its header row and label columns.
        if next_row.is_some_and(|at| {
            let line: Vec<_> = group
                .iter()
                .filter(|c| c.top == at && c.nonempty())
                .collect();
            let plain = line.iter().filter(|c| !shade(c)).map(|c| c.left).min();
            plain.is_some_and(|x| line.iter().all(|c| !shade(c) || c.right < x))
        }) || calculated_under(group, &first, end)
        {
            fill_end = Some(end);
        }
    }
    let bold = first.iter().filter(|c| c.bold()).count();
    // One header cell left plain does not make the row a record.
    let mostly_bold = bold == first.len() || (bold >= 2 && bold * 3 >= first.len() * 2);
    let under = valued(row(group, last(&first) + 1));
    // A lone bold cell merged across several columns of a bold row is a group header.
    let group_header = first.len() == 1
        && first[0].bold()
        && first[0].right > first[0].left
        && under.len() >= 2
        && all_bold(&under);
    let mut bold_end = None;
    if (first.len() >= 2 && mostly_bold) || group_header || (single && first[0].bold()) {
        let mut end = headings_end(group, header_top, header_top);
        if !single {
            loop {
                let next_all = row(group, end + 1);
                let next = valued(next_all.clone());
                // A bold row in the records' fill under shaded headers is a record, such as a total.
                if next.len() < 2
                    || !all_bold(&next)
                    || (shaded && next_all.iter().any(|c| c.fill() == 0))
                {
                    break;
                }
                end = last(&next);
            }
        }
        bold_end = Some(end);
        // Bold text tells nothing when every row is bold.
        if !group.iter().any(|c| c.top > end) {
            bold_end =
                Some(fill_end.unwrap_or_else(|| headings_end(group, header_top, header_top)));
        }
    }
    bold_end.max(fill_end)
}

/// The functions a total is taken with.
const TOTALS: [&str; 7] = [
    "SUM", "SUBTOTAL", "AVERAGE", "COUNT", "COUNTA", "MAX", "MIN",
];
/// The blank rows that may stand between the parts of one table.
const MOST_BLANK_ROWS: u32 = 4;

/// Whether `c` totals its column over rows above it: a formula of a sum,
/// count, average, maximum, minimum or subtotal over a range of its own column
/// that ends above it, as SUM(G2:G9) in G10.
fn totals_above(c: &Cell<'_>) -> bool {
    static AGGREGATE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = AGGREGATE.get_or_init(|| {
        regex::Regex::new(&format!(
            r"^\s*=?\s*(?i:{})\((?:\d+\s*,\s*)?\$?([A-Z]+)\$?(\d+):\$?([A-Z]+)\$?(\d+)\)\s*$",
            TOTALS.join("|")
        ))
        .expect("the pattern of a total is valid")
    });
    let Some(formula) = c.source.formula() else {
        return false;
    };
    let Some(parts) = pattern.captures(formula) else {
        return false;
    };
    let Ok(column) = crate::excel::column_name(c.left) else {
        return false;
    };
    let last: u32 = parts[4].parse().unwrap_or(u32::MAX);
    parts[1] == *column && parts[3] == *column && last < c.top
}

/// Whether the rows after `end` are records set apart from the text headings
/// over them by what they hold rather than by their look: of three headings or
/// more, one over a column whose cells, in two records or more, are all
/// formulas, numbers or dates.
fn calculated_under(group: &[&Cell<'_>], headings: &[&Cell<'_>], end: u32) -> bool {
    if headings.len() < 3 || !headings.iter().all(|h| h.string()) {
        return false;
    }
    debug_assert!(headings.is_sorted_by_key(|h| h.left));
    // The rows under each heading, and whether all they hold is calculated.
    let mut below = vec![(BTreeSet::new(), true); headings.len()];
    for c in group
        .iter()
        .filter(|c| c.top > end && (c.nonempty() || c.formula()))
    {
        if let Some(at) = heading_over(headings, c) {
            let (rows, calculated) = &mut below[at];
            rows.insert(c.top);
            *calculated &= c.formula() || !c.string();
        }
    }
    below
        .iter()
        .any(|(rows, calculated)| rows.len() >= 2 && *calculated)
}

/// Which of `headings`, the cells of one row in column order, `c` lies under,
/// found by bisection: a wide table has as many headings as columns, and
/// asking each of them for each cell takes the square of the columns.
fn heading_over(headings: &[&Cell<'_>], c: &Cell<'_>) -> Option<usize> {
    let at = headings
        .partition_point(|h| h.left <= c.left)
        .checked_sub(1)?;
    (c.right <= headings[at].right).then_some(at)
}

/// The last row of a heading row written as plain as its records: three or
/// more distinct texts of one look over two or more records whose every
/// value lies under one of them, one heading over values, one or more, that
/// are all numbers, dates or formulas. Two columns may be labels beside their values
/// instead, and a row of marked labels between plain values is a form.
fn plain_header(group: &[&Cell<'_>], header_top: u32) -> Option<u32> {
    let first = valued(row(group, header_top));
    let end = headings_end(group, header_top, header_top);
    let texts: BTreeSet<&str> = first.iter().map(|c| c.text().trim()).collect();
    let looks: BTreeSet<(bool, u64)> = first.iter().map(|c| (c.bold(), c.fill())).collect();
    if first.len() < 3
        || looks.len() != 1
        || !first.iter().all(|c| c.string())
        || texts.len() != first.len()
        || texts.contains("")
    {
        return None;
    }
    debug_assert!(first.is_sorted_by_key(|h| h.left));
    let mut rows = BTreeSet::new();
    // Whether each heading stands over values that are all no texts; `None`
    // over no value.
    let mut contrast = vec![None; first.len()];
    for c in group.iter().filter(|c| c.top > end && c.nonempty()) {
        let at = heading_over(&first, c)?;
        rows.insert(c.top);
        *contrast[at].get_or_insert(true) &= !c.string();
    }
    (rows.len() >= 2 && contrast.contains(&Some(true))).then_some(end)
}

fn layout(group: &[&Cell<'_>], explicit: Explicit) -> Result<Layout> {
    let left = group.iter().map(|c| c.left).min().unwrap();
    let right = group.iter().map(|c| c.right).max().unwrap();
    let top = group.iter().map(|c| c.top).min().unwrap();
    let bottom = group.iter().map(|c| c.bottom).max().unwrap();
    let single = group.iter().all(|c| c.span() == group[0].span());
    let first = row(group, top);
    // A heading row: two cells or more, all text set apart by bold or fill,
    // across the whole width.
    let heading_row = |y: u32| {
        let line = valued(row(group, y));
        line.len() >= 2
            && line
                .iter()
                .all(|c| c.string() && (c.bold() || c.fill() != 0))
            && line.first().is_some_and(|c| c.left == left)
            && line.last().is_some_and(|c| c.right == right)
    };
    let caption = explicit.is_none()
        && !single
        && first.len() == 1
        && ((first[0].span() == (left, right) && (first[0].bold() || right > left))
            // A bold title written in the first cell right over the heading.
            || (first[0].left == left
                && first[0].bold()
                && first[0].fill() == 0
                && first[0].string()
                && heading_row(first[0].bottom + 1)));
    let header_top = if caption { first[0].bottom + 1 } else { top };
    let mut header = match explicit {
        Some((_, 0)) => None,
        Some((top, count)) => Some((
            top,
            top.checked_add(count - 1)
                .context("table header range overflow")?,
        )),
        None => header_end(group, header_top, single).map(|end| (header_top, end)),
    };
    if header.is_none() && explicit.is_none() && !single {
        let first = valued(row(group, header_top));
        if first.len() >= 3
            && first.iter().all(|c| c.string())
            && numbered_key(first[0].text()).is_none()
            && record_series(group, left).is_some()
            && group
                .iter()
                .any(|c| c.top > header_top && c.left == left && numbered_key(c.text()).is_some())
        {
            header = Some((header_top, header_top));
        }
    }
    let mut plain = false;
    if header.is_none() && explicit.is_none() && !single {
        header = plain_header(group, header_top).map(|end| (header_top, end));
        plain = header.is_some();
    }
    if header.is_none() && explicit.is_none() && !single && !caption {
        let columns: BTreeSet<_> = group.iter().map(|c| c.left).collect();
        if columns.len() >= 3 && labels_down(group, left) {
            header = Some((
                header_top,
                row(group, header_top)
                    .iter()
                    .map(|c| c.bottom)
                    .max()
                    .unwrap(),
            ));
        }
    }
    // A label merged down over the records from the first row makes it a record.
    if explicit.is_none()
        && header.is_some_and(|(first, last)| labels_merged_down(group, first, last))
    {
        header = None;
        plain = false;
    }
    Ok(Layout {
        left,
        top,
        right,
        bottom,
        single,
        caption,
        header,
        plain,
    })
}

/// Records in columns: every row, two or more, starts with a marked label at
/// `left` and nothing else is marked.
fn labels_down(group: &[&Cell<'_>], left: u32) -> bool {
    let marked = |c: &Cell<'_>| c.bold() || c.fill() != 0;
    let tops: BTreeSet<_> = group.iter().map(|c| c.top).collect();
    let labelled = group
        .iter()
        .all(|c| (c.left == left) == marked(c) && (c.left != left || c.string()));
    // Every row starts at the left edge.
    let complete = || {
        group
            .iter()
            .filter(|c| c.left == left)
            .map(|c| c.top)
            .collect::<BTreeSet<_>>()
            .len()
            == tops.len()
    };
    labelled && tops.len() >= 2 && complete()
}

/// Rows of bold labels after the first record. A row that repeats the last
/// header row is a repeated header; a row with other columns begins another
/// table, from the returned row.
fn later_headers(
    group: &[&Cell<'_>],
    header: (u32, u32),
    split: bool,
) -> (BTreeSet<u32>, Option<u32>) {
    let labels = |cells: Vec<&Cell<'_>>| -> BTreeMap<(u32, u32), String> {
        cells
            .iter()
            .map(|c| (c.span(), c.text().to_owned()))
            .collect()
    };
    let leaf = labels(valued(
        group
            .iter()
            .copied()
            .filter(|c| c.top >= header.0 && c.top <= header.1 && c.bottom == header.1)
            .collect(),
    ));
    let tops: Vec<_> = group
        .iter()
        .map(|c| c.top)
        .filter(|t| *t > header.1)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    // The header rows' labels with their places relative to the first row.
    let height = header.1 - header.0;
    let block = |start: u32| -> BTreeSet<(u32, u32, (u32, u32), &str)> {
        in_rows(group, start, start + height)
            .iter()
            .filter(|c| c.nonempty())
            .map(|c| (c.top - start, c.bottom - start, c.span(), c.text()))
            .collect()
    };
    let original = block(header.0);
    let mut repeated = BTreeSet::new();
    let mut k = 1;
    while k + 1 < tops.len() {
        // The whole header written again, such as after a page break, in any look.
        if original.len() >= 2 && block(tops[k]) == original {
            repeated.extend(tops[k]..=tops[k] + height);
            k = tops.partition_point(|t| *t <= tops[k] + height);
            continue;
        }
        let at = k;
        k += 1;
        let cells = valued(row(group, tops[at]));
        if cells.len() < 2 || !cells.iter().all(|c| c.bold() && c.string()) {
            continue;
        }
        let found = labels(cells);
        if found == leaf || (found.len() == leaf.len() && found.values().eq(leaf.values())) {
            repeated.insert(tops[at]);
        } else if split
            && (found.keys().eq(leaf.keys()) || !found.keys().all(|span| leaf.contains_key(span)))
        {
            // A lone cell directly above the new header is that table's title.
            let titled = at >= 2 && valued(row(group, tops[at - 1])).len() == 1;
            return (repeated, Some(tops[if titled { at - 1 } else { at }]));
        }
    }
    (repeated, None)
}

/// The columns and text of each cell of a header row.
type Headers = Vec<((u32, u32), String)>;

/// Last row of the initial column header, compared only to suggest a possible
/// continuation. Equal headings never merge two tables by themselves.
fn leaf_signature(cells: &[Cell<'_>], indices: &[usize], explicit: Explicit) -> Result<Headers> {
    let mut group: Vec<_> = indices.iter().map(|i| &cells[*i]).collect();
    group.sort_by_key(|c| (c.top, c.left));
    let Some((first, last)) = layout(&group, explicit)?.header else {
        return Ok(vec![]);
    };
    Ok(group
        .into_iter()
        .filter(|c| {
            c.top >= first && c.top <= last && c.bottom == last && c.string() && c.nonempty()
        })
        .map(|c| (c.span(), c.text().to_owned()))
        .collect())
}

/// Whether the table of `indices`, in order, keeps the header
/// [`leaf_signature`] reads of it whatever cells are added below it in its
/// columns: a header of one row with no cell merged down, over a row of
/// values, that its bold text or its fill sets apart from that row alone.
/// Other headers depend on all the cells under them.
fn steady_header(cells: &[Cell<'_>], indices: &[usize]) -> bool {
    let row_at = |top: u32| -> Vec<&Cell<'_>> {
        let start = indices.partition_point(|&i| cells[i].top < top);
        indices[start..]
            .iter()
            .map(|&i| &cells[i])
            .take_while(|c| c.top == top)
            .collect()
    };
    let Some(top) = indices.first().map(|&i| cells[i].top) else {
        return false;
    };
    let all = row_at(top);
    let first = valued(all.clone());
    let line = valued(row_at(top + 1));
    if first.len() < 2 || line.is_empty() || all.iter().any(|c| c.bottom > top) {
        return false;
    }
    let shades: BTreeSet<u64> = first.iter().map(|c| c.fill()).collect();
    let shaded = !shades.contains(&0);
    // A row under it that is not all bold, nor in its fills, is no header
    // row, and ends the header there ([`header_end`]).
    !line.iter().all(|c| c.bold())
        && if shaded {
            !line.iter().any(|c| shades.contains(&c.fill()))
        } else {
            first.iter().all(|c| c.bold())
        }
}

/// Removes unformatted rows from the top and the bottom of a bordered table:
/// a title, a unit note or a footnote written against the table.
fn strip(cells: &[Cell<'_>], boxes: &Boxes, group: &mut Group, leftovers: &mut Vec<usize>) {
    let valued: Vec<_> = group.iter().filter(|i| cells[**i].nonempty()).collect();
    if valued.iter().filter(|i| cells[***i].bordered()).count() * 2 < valued.len().max(1) {
        return;
    }
    let plain = |i: &usize| !cells[*i].bordered() && cells[*i].fill() == 0;
    // The cells starting on each row, from the top, as the group orders
    // them: taking one row off the whole group at a time read all of it for
    // every row of a long run of plain rows.
    let mut order = group.clone();
    order.sort_by_key(|i| cells[*i].top);
    let rows: Vec<&[usize]> = order
        .chunk_by(|a, b| cells[*a].top == cells[*b].top)
        .collect();
    // The leftmost and rightmost columns of each row and those under it.
    let mut sides = vec![(u32::MAX, 0); rows.len() + 1];
    for (k, row) in rows.iter().enumerate().rev() {
        let (left, right) = sides[k + 1];
        sides[k] = (
            left.min(row.iter().map(|i| cells[*i].left).min().unwrap()),
            right.max(row.iter().map(|i| cells[*i].right).max().unwrap()),
        );
    }
    // Of the plain rows on top, those directly over the first formatted row
    // with as many cells as it has are the headings of its columns; a field
    // that row leaves empty counts where a heading stands over it. The rows
    // over them are titles and notes, however many cells each of them has.
    // One cell heads the columns of no table of several: over a formatted
    // title of one cell it is a note as well.
    let formatted = rows
        .iter()
        .position(|row| !row.iter().all(plain))
        .unwrap_or(rows.len());
    let columns = |i: &usize| (cells[*i].left, cells[*i].right);
    let over_all = |heads: &[usize], under: &[usize]| {
        heads.len() == under.len() || {
            let mut fields: HashSet<(u32, u32)> = under.iter().map(columns).collect();
            let held = fields.len();
            let row = cells[under[0]].top;
            fields.extend(boxes.on(row).map(|(left, _, right, _)| (left, right)));
            let over: HashSet<(u32, u32)> = heads.iter().map(columns).collect();
            let covered = under.iter().filter(|i| over.contains(&columns(i))).count();
            covered == held && over.iter().all(|columns| fields.contains(columns))
        }
    };
    let mut headings = formatted;
    while headings > 0
        && let Some(under) = rows.get(headings)
        && over_all(rows[headings - 1], under)
        && (under.len() > 1 || sides[headings].0 == sides[headings].1)
        && rows[headings - 1].iter().map(|i| cells[*i].bottom).max()
            == Some(cells[under[0]].top - 1)
    {
        headings -= 1;
    }
    let title = |at: &usize| {
        let (left, right) = sides[*at];
        matches!(rows[*at], [only] if cells[*only].span() == (left, right) && right > left)
    };
    let start = (0..headings).find(title).unwrap_or(headings);
    let mut end = rows.len();
    while end > start && rows[end - 1].iter().all(plain) {
        end -= 1;
    }
    if start == 0 && end == rows.len() {
        return;
    }
    leftovers.extend(rows[..start].iter().copied().flatten());
    leftovers.extend(rows[end..].iter().rev().copied().flatten());
    let kept = (start < end).then(|| (cells[rows[start][0]].top, cells[rows[end - 1][0]].top));
    group.retain(|i| kept.is_some_and(|(top, last)| (top..=last).contains(&cells[*i].top)));
}

/// Splits a group of touching cells into the tables it holds, each with the
/// index in the result of the table it is nested in.
fn refine(
    cells: &[Cell<'_>],
    boxes: &Boxes,
    mut group: Group,
    leftovers: &mut Vec<usize>,
) -> Result<Vec<(Group, Option<usize>)>> {
    // The tables split off on the right, the rightmost first.
    let mut rights: Vec<Group> = vec![];
    let mut tables = loop {
        strip(cells, boxes, &mut group, leftovers);
        if group.is_empty() {
            break vec![];
        }
        group.sort_by_key(|i| (cells[*i].top, cells[*i].left));
        // Two grids can touch along a full vertical edge, or be joined only by
        // empty fields of a ruled sheet. A header and record labels on both
        // sides, with what one grid would share but they do not, give a much
        // stronger boundary than adjacency gives evidence of one wide grid. A
        // title or a note across both, bordered with them, belongs to neither.
        if let Some(left) = split_touching_tables(cells, boxes, &group, &mut rights)? {
            group = left;
        } else if let Some((outer, inner)) = bands(cells, &group)
            && let Some(left) = split_touching_tables(cells, boxes, &inner, &mut rights)?
        {
            leftovers.extend(outer);
            group = left;
        } else {
            break refine_one(cells, boxes, group, leftovers)?;
        }
    };
    for right in rights.into_iter().rev() {
        append(&mut tables, refine(cells, boxes, right, leftovers)?, None);
    }
    Ok(tables)
}

/// [`refine`] for a group that holds no two tables side by side, in order:
/// forms over a table, tables within its records and tables under it.
fn refine_one(
    cells: &[Cell<'_>],
    boxes: &Boxes,
    group: Group,
    leftovers: &mut Vec<usize>,
) -> Result<Vec<(Group, Option<usize>)>> {
    let view: Vec<_> = group.iter().map(|i| &cells[*i]).collect();
    let header = layout(&view, None)?.header;
    // Ruled rows of labels and values, such as a table's name and storage,
    // written directly over the header of its column list are a form of their own.
    if header.is_none()
        && let Some(&first) = view.first()
        && frame_row(&row(&view, first.top))
    {
        let mut below = first.bottom + 1;
        loop {
            let line = row(&view, below);
            if line.is_empty() || !frame_row(&line) {
                break;
            }
            below = line.iter().map(|c| c.bottom).max().unwrap() + 1;
        }
        let (upper, lower): (Group, Group) = group.iter().partition(|i| cells[**i].top < below);
        let rest: Vec<_> = lower.iter().map(|i| &cells[*i]).collect();
        if !rest.is_empty()
            && rest.iter().all(|c| c.top >= below)
            && layout(&rest, None)?
                .header
                .is_some_and(|(top, _)| top == below)
        {
            let mut tables = vec![(upper, None)];
            append(&mut tables, refine(cells, boxes, lower, leftovers)?, None);
            return Ok(tables);
        }
    }
    let children = nested_tables(&view, header);
    if !children.is_empty() {
        // The children over each row, so a cell is checked against those
        // only rather than against every child.
        let mut over: HashMap<u32, Vec<usize>> = HashMap::default();
        for (k, &(_, top, _, bottom)) in children.iter().enumerate() {
            for y in top..=bottom {
                over.entry(y).or_default().push(k);
            }
        }
        let mut parent = vec![];
        let mut inside: Vec<Group> = vec![vec![]; children.len()];
        for i in group {
            let c = &cells[i];
            let mut held = false;
            for &k in over.get(&c.top).into_iter().flatten() {
                let (left, _, right, _) = children[k];
                if c.left >= left && c.right <= right {
                    inside[k].push(i);
                    held = true;
                }
            }
            if !held {
                parent.push(i);
            }
        }
        let mut tables = vec![(parent, None)];
        for child in inside {
            append(
                &mut tables,
                refine(cells, boxes, child, leftovers)?,
                Some(0),
            );
        }
        return Ok(tables);
    }
    let at = match header {
        Some(header) => later_headers(&view, header, true).1,
        None => None,
    };
    let Some(at) = at else {
        return Ok(vec![(group, None)]);
    };
    let (upper, lower) = group.into_iter().partition(|i| cells[*i].top < at);
    let mut tables = vec![(upper, None)];
    append(&mut tables, refine(cells, boxes, lower, leftovers)?, None);
    Ok(tables)
}

/// Appends tables found in a part of a group; their own top-level tables are
/// nested in `parent`, an index of `tables`.
fn append(
    tables: &mut Vec<(Group, Option<usize>)>,
    found: Vec<(Group, Option<usize>)>,
    parent: Option<usize>,
) {
    let offset = tables.len();
    for (group, nested) in found {
        tables.push((group, nested.map(|p| p + offset).or(parent)));
    }
}

/// Header-like text: a bold or filled label.
fn labelled(c: &Cell<'_>) -> bool {
    c.string() && c.nonempty() && (c.bold() || c.fill() != 0)
}

/// A number that numbers the records: a number, digits, or circled numbers
/// such as ① that refer to the same mark on a screen image.
fn number_mark(c: &Cell<'_>) -> bool {
    let text = c.text().trim();
    c.source.value().is_number()
        || (!text.is_empty()
            && text.chars().all(|ch| {
                ch.is_ascii_digit()
                    || matches!(ch, '\u{2460}'..='\u{2473}' | '\u{24EA}' | '\u{24F5}'..='\u{24FE}'
                        | '\u{2776}'..='\u{2793}' | '\u{3251}'..='\u{325F}' | '\u{32B1}'..='\u{32BF}')
            }))
}

/// An identifier such as `J01` or `SPW0010`, or a date written as text:
/// ASCII letters, digits and separators with at least one digit.
fn identifier(c: &Cell<'_>) -> bool {
    let text = c.text().trim();
    text.chars().any(|ch| ch.is_ascii_digit())
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '/' | ':'))
}

/// A ruled row of labels and values, such as the frame atop a form sheet:
/// filled labels alternate with plain values, two pairs or more. A label may
/// stand before an empty field, a value not yet written.
fn frame_row(line: &[&Cell<'_>]) -> bool {
    let line = valued(line.to_vec());
    let label = |c: &Cell<'_>| c.fill() != 0 && c.string();
    line.len() >= 4
        && line.iter().all(|c| c.bordered())
        && label(line[0])
        && line.windows(2).all(|pair| {
            if label(pair[1]) {
                !label(pair[0]) || pair[0].right + 1 < pair[1].left
            } else {
                label(pair[0])
            }
        })
        && line.iter().filter(|c| !label(c)).count() >= 2
}

/// Child tables written inside the records of a table, as (left, top, right,
/// bottom). A child starts at a row of two or more adjoining labels of one look that spans
/// only part of the table's columns, beside a parent cell merged down across
/// that row; it is a table of its own only when records follow its labels.
/// It ends before a blank row, a cell crossing its columns, a single cell across
/// all its columns (the parent's text), the next child's labels, or, when the
/// parent's keys are on its left, the next parent record.
fn nested_tables(group: &[&Cell<'_>], header: Option<(u32, u32)>) -> Vec<(u32, u32, u32, u32)> {
    let left = group.iter().map(|c| c.left).min().unwrap();
    let right = group.iter().map(|c| c.right).max().unwrap();
    let top = group.iter().map(|c| c.top).min().unwrap();
    let bottom = group.iter().map(|c| c.bottom).max().unwrap();
    let body_top = header.map_or(top + 1, |h| h.1 + 1);
    let tall = height(group);
    let mut found: Vec<(u32, u32, u32, u32)> = vec![];
    let taken = |found: &[(u32, u32, u32, u32)], c: &Cell<'_>| {
        found
            .iter()
            .any(|&(l, t, r, b)| c.left <= r && c.right >= l && c.top <= b && c.bottom >= t)
    };
    for r in body_top..=bottom {
        let line = row(group, r);
        let mut k = 0;
        while k < line.len() {
            // A maximal run of adjoining labels of one look starting on this row.
            let look = |c: &Cell<'_>| (c.bold(), c.fill());
            let mut end = k;
            while end < line.len()
                && labelled(line[end])
                && (end == k
                    || (line[end - 1].right.checked_add(1) == Some(line[end].left)
                        && look(line[end]) == look(line[k])))
            {
                end += 1;
            }
            if end == k {
                k += 1;
                continue;
            }
            let run = &line[k..end];
            k = end;
            let (x0, x1) = (run[0].left, run[run.len() - 1].right);
            if run.len() < 2 || (x0 == left && x1 == right) || run.iter().any(|c| taken(&found, c))
            {
                continue;
            }
            let outside = |c: &Cell<'_>| c.right < x0 || c.left > x1;
            let crossing =
                |c: &Cell<'_>| (c.left < x0 && c.right >= x0) || (c.left <= x1 && c.right > x1);
            // A parent cell merged down across the labels holds the child.
            if !covering(group, tall, r).any(|c| outside(c) && c.bottom > r) {
                continue;
            }
            let keys_left = x0 > left;
            let mut last = r;
            let mut records = false;
            for y in r + 1..=bottom {
                let starting = row(group, y);
                let within: Vec<_> = starting
                    .iter()
                    .copied()
                    .filter(|c| c.left >= x0 && c.right <= x1)
                    .collect();
                let covered =
                    covering(group, tall, y).any(|c| c.top < y && c.left >= x0 && c.right <= x1);
                let next_labels = records
                    && within.len() >= 2
                    && within.iter().all(|c| labelled(c))
                    && within[0].left == x0
                    && within[within.len() - 1].right == x1;
                let parent_text = matches!(within.as_slice(), [c] if c.span() == (x0, x1));
                let next_record =
                    keys_left && starting.iter().any(|c| c.right < x0 && c.nonempty());
                if starting.iter().any(|c| crossing(c))
                    || (within.is_empty() && !covered)
                    || next_labels
                    || parent_text
                    || next_record
                {
                    break;
                }
                records |= within.iter().any(|c| c.nonempty() && !labelled(c));
                last = y;
            }
            if records {
                found.push((x0, r, x1, last));
            }
        }
    }
    found
}

/// The empty fields of a sheet's ruled tables (left, top, right, bottom; see
/// [`fields`]), found by the row they start on rather than among all of them,
/// as a ruled template leaves one for each empty cell.
struct Boxes {
    all: Vec<Extent>,
    /// The boxes starting on each row, in their order.
    by_top: HashMap<u32, Vec<usize>>,
    /// The boxes across several columns, in the order of their top rows.
    wide: Vec<usize>,
}

impl Boxes {
    fn new(all: Vec<Extent>) -> Self {
        let mut by_top: HashMap<u32, Vec<usize>> = HashMap::default();
        for (k, &(_, top, _, _)) in all.iter().enumerate() {
            by_top.entry(top).or_default().push(k);
        }
        let mut wide: Vec<usize> = (0..all.len()).filter(|&k| all[k].2 > all[k].0).collect();
        wide.sort_by_key(|&k| all[k].1);
        Self { all, by_top, wide }
    }

    /// The boxes starting on `row`.
    fn on(&self, row: u32) -> impl Iterator<Item = Extent> + '_ {
        self.by_top
            .get(&row)
            .into_iter()
            .flatten()
            .map(|&k| self.all[k])
    }

    /// The first box starting on `row` within the columns `left` to `right`.
    fn starting(&self, row: u32, left: u32, right: u32) -> Option<Extent> {
        self.by_top
            .get(&row)?
            .iter()
            .map(|&k| self.all[k])
            .find(|&(l, _, r, _)| l >= left && r <= right)
    }

    /// The boxes across several columns within the rectangle (left, top,
    /// right, bottom).
    fn wide_within(&self, (left, top, right, bottom): Extent) -> impl Iterator<Item = Extent> + '_ {
        let start = self.wide.partition_point(|&k| self.all[k].1 < top);
        let end = self.wide.partition_point(|&k| self.all[k].1 <= bottom);
        self.wide[start..end]
            .iter()
            .map(|&k| self.all[k])
            .filter(move |&(l, _, r, b)| l >= left && r <= right && b <= bottom)
    }
}

/// One side of a column edge that two grids touching along it would share,
/// when the side reads as a table of its own: a header from its first row,
/// or labels down its first column, and names or numbers counting up by one
/// on at least half of the rows under its header.
struct Side {
    left: u32,
    right: u32,
    top: u32,
    /// Its last row, carried down by the empty boxes of the grid below it.
    bottom: u32,
    /// The last header row; `None` when labels run down its first column.
    header_end: Option<u32>,
    /// A heading merged down through every header row, as authors merge down
    /// the headings that have no subheadings.
    merged_down: bool,
    /// The rows (first, last) of the labels in its first column merged down
    /// over several records.
    merged: Vec<(u32, u32)>,
    /// The row and look (bold, fill) of each cell with a value.
    looks: Vec<(u32, (bool, u64))>,
}

fn side(cells: &[Cell<'_>], boxes: &Boxes, side: &[usize]) -> Result<Option<Side>> {
    let (left, top, right, last_value) = bounds(cells, side);
    let bottom = carried_down(boxes, left, right, last_value);
    let view: Vec<_> = side.iter().map(|&i| &cells[i]).collect();
    // One column, though merged across several, as row labels of a grid
    // whose records lie on the other side.
    let columns: BTreeSet<u32> = view.iter().map(|c| c.left).collect();
    if columns.len() < 2 || bottom < top + 2 {
        return Ok(None);
    }
    // Every column starts on its first row, written or a field of the grid,
    // as a column of the other table standing lower does not.
    let mut starting: BTreeSet<u32> = BTreeSet::new();
    for (l, r) in view
        .iter()
        .filter(|c| c.top == top)
        .map(|c| c.span())
        .chain(boxes.on(top).map(|(l, _, r, _)| (l, r)))
    {
        starting.extend(l.max(left)..=r.min(right));
    }
    if starting.len() < (right - left + 1) as usize {
        return Ok(None);
    }
    let layout = layout(&view, None)?;
    let header_end = match layout.header {
        Some((first, end)) if first == top && !layout.plain => Some(end),
        None if labels_down(&view, left) => None,
        _ => return Ok(None),
    };
    // Its header rows hold headings only, as the records of the other table
    // beside them do not.
    if header_end.is_some_and(|end| {
        view.iter()
            .any(|c| c.top <= end && c.nonempty() && !c.bold() && c.fill() == 0)
    }) {
        return Ok(None);
    }
    let Some(merged) = record_labels(&view, left, (top, last_value), header_end) else {
        return Ok(None);
    };
    Ok(Some(Side {
        left,
        right,
        top,
        bottom,
        header_end,
        merged_down: header_end
            .is_some_and(|end| end > top && view.iter().any(|c| c.top == top && c.bottom == end)),
        merged,
        looks: view
            .iter()
            .filter(|c| c.nonempty())
            .map(|c| (c.top, (c.bold(), c.fill())))
            .collect(),
    }))
}

/// The rows (first, last) of the labels merged down over several records in
/// the first column, `left`, of a side whose cells stand on the rows `top` to
/// `last`; `None` when that column does not name the records of its header.
fn record_labels(
    cells: &[&Cell<'_>],
    left: u32,
    (top, last): (u32, u32),
    header_end: Option<u32>,
) -> Option<Vec<(u32, u32)>> {
    let body = header_end.map_or(top, |end| end + 1);
    let labels: Vec<_> = cells
        .iter()
        .filter(|c| c.left == left && c.top >= body && c.nonempty())
        .collect();
    // Every row under its header, written or not.
    let rows = (last + 1).saturating_sub(body) as usize;
    // Fewer header rows than those under them: a side read alone may take
    // records that keep their columns' fills for headings.
    if (body - top) as usize > rows {
        return None;
    }
    // Labels of the records: names, as a sparse column of notes or a column
    // of marks such as `●` beside another table labels none, or numbers
    // counting the records.
    let names: Vec<_> = labels
        .iter()
        .filter(|c| c.string() && c.text().chars().any(char::is_alphanumeric))
        .collect();
    let named: usize = names.iter().map(|c| (c.bottom - c.top + 1) as usize).sum();
    let numbers: Option<Vec<f64>> = labels.iter().map(|c| c.source.value().as_f64()).collect();
    let counted = numbers.is_some_and(|n| {
        n.len() >= 2 && n.len() * 2 >= rows && n.windows(2).all(|w| w[1] == w[0] + 1.0)
    });
    if header_end.is_some() && !(names.len() >= 2 && named * 2 >= rows) && !counted {
        return None;
    }
    Some(
        labels
            .iter()
            .filter(|c| c.bottom > c.top)
            .map(|c| (c.top, c.bottom))
            .collect(),
    )
}

/// Whether two tables of their own on either side of a column edge are two
/// tables rather than one wide grid. One grid ends its columns on one row,
/// reads its header on the same rows and needs no empty column inside.
fn apart(a: &Side, b: &Side, boxes: &Boxes) -> bool {
    // An empty column that only empty fields of a ruled grid bridge.
    let gap = b.left > a.right + 1;
    let looks = |side: &Side, rows: std::ops::RangeInclusive<u32>| -> BTreeSet<(bool, u64)> {
        side.looks
            .iter()
            .filter(|(y, _)| rows.contains(y))
            .map(|(_, look)| *look)
            .collect()
    };
    // A header ending lower on one side, with headings starting on those
    // rows, unless the other side's cells there look like them: one header
    // read further on one side, as a row of subheadings in a fill of its own.
    // Headings merged down through those rows tell neither.
    let headers = match (a.header_end, b.header_end) {
        (Some(x), Some(y)) if x != y => {
            let rows = x.min(y) + 1..=x.max(y);
            let (short, long) = if x < y { (a, b) } else { (b, a) };
            let headings = looks(long, rows.clone());
            !headings.is_empty() && looks(short, rows).is_disjoint(&headings)
        }
        (x, y) => x != y,
    };
    let ends = a.bottom != b.bottom || headers;
    // A side starting higher whose headings without subheadings are merged
    // down through its header rows would have merged down those of the other
    // side as well, or drawn their empty fields there.
    let (higher, lower) = if a.top <= b.top { (a, b) } else { (b, a) };
    let stepped = higher.top < lower.top
        && higher.merged_down
        && (higher.top..lower.top).all(|y| {
            boxes
                .on(y)
                .all(|(l, _, r, _)| r < lower.left || l > lower.right)
        });
    // Labels merged down on the right that run past where one on the left
    // ends do not nest under it, as one grid's categories do.
    let crossing = a.merged.iter().any(|&(_, end)| {
        b.merged
            .iter()
            .any(|&(first, last)| first <= end && end < last)
    });
    // Headings of another fill on each side do not part them by themselves:
    // a grid's columns may be shaded by the subject they hold.
    gap || ends || stepped || crossing
}

/// The most heading rows of one look [`Leading`] tells of.
const LEADING_ROWS: usize = 4;

/// The first rows of a group whose cells are all of one look, bold or filled,
/// and hold no formula: its heading rows, where the row after them is plain.
struct Leading {
    first: u32,
    /// The last of them; before `first` where there are none, or more than
    /// [`LEADING_ROWS`].
    last: u32,
    /// The first column with a cell on each of the first rows, and the first
    /// with one of another look or a formula.
    begun: [u32; LEADING_ROWS + 1],
    odd: [u32; LEADING_ROWS + 1],
}

impl Leading {
    /// Those of `group`, in order, which starts on the row `first`.
    fn of(cells: &[Cell<'_>], group: &[usize], first: u32) -> Self {
        let mut begun = [u32::MAX; LEADING_ROWS + 1];
        let mut odd = begun;
        let look = |c: &Cell<'_>| (c.bold(), c.fill());
        // In row order, so the first cell is the leftmost of the first row.
        let shared = look(&cells[group[0]]);
        for c in group.iter().map(|&i| &cells[i]) {
            let Some(begun) = begun.get_mut((c.top - first) as usize) else {
                break;
            };
            *begun = c.left.min(*begun);
            if look(c) != shared || shared == (false, 0) || c.formula() {
                let odd = &mut odd[(c.top - first) as usize];
                *odd = c.left.min(*odd);
            }
        }
        let mut rows = Self {
            first,
            last: 0,
            begun,
            odd,
        };
        rows.last = rows.last_upto(u32::MAX - 1);
        rows
    }

    /// The last of them in the columns up to `seam`, some of which hold a
    /// cell on the first row.
    fn last_upto(&self, seam: u32) -> u32 {
        let count = (0..=LEADING_ROWS)
            .take_while(|&y| self.begun[y] <= seam && self.odd[y] > seam)
            .count();
        let count = if count > LEADING_ROWS { 0 } else { count };
        self.first + count as u32 - 1
    }
}

/// What the columns on one side of a column edge show without the side being
/// read as a table: enough to tell, for most edges of a wide table, that no
/// two tables part there ([`Outline::may_part`]). Its first row is that of
/// the group, wherever the side itself begins.
#[derive(Clone, Copy)]
struct Outline {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
    /// A value on the group's first row that is neither bold nor filled.
    plain_first: bool,
    /// A cell on that row merged down.
    deep_first: bool,
    /// A value on the row after it, and one neither bold nor filled.
    next: bool,
    plain_next: bool,
    /// In its first column: a cell neither bold nor filled, and one merged
    /// down.
    plain_label: bool,
    merged_label: bool,
    /// A bold or filled cell in its first column, and in any other.
    marked_label: bool,
    marked: bool,
    /// How many values each of the [`Leading`] rows holds, and whether a
    /// cell of them is merged down past the last.
    leading: [u32; LEADING_ROWS],
    past_leading: bool,
    /// On the row after them: a value neither bold nor filled, and one that
    /// is, in its first column and in any other.
    plain_after: bool,
    marked_label_after: bool,
    marked_after: bool,
}

impl Outline {
    fn of(c: &Cell<'_>, rows: &Leading) -> Self {
        let first = rows.first;
        let plain = !c.bold() && c.fill() == 0;
        let (starts, follows) = (c.top == first, c.top == first + 1 && c.nonempty());
        let after = c.top == rows.last + 1 && c.nonempty();
        let mut leading = [0; LEADING_ROWS];
        if c.top <= rows.last && c.nonempty() {
            leading[(c.top - first) as usize] = 1;
        }
        Self {
            left: c.left,
            top: c.top,
            right: c.right,
            bottom: c.bottom,
            plain_first: starts && plain && c.nonempty(),
            deep_first: starts && c.bottom > c.top,
            next: follows,
            plain_next: follows && plain,
            plain_label: plain,
            merged_label: c.bottom > c.top,
            marked_label: !plain,
            marked: false,
            leading,
            past_leading: c.top <= rows.last && c.bottom > rows.last,
            plain_after: after && plain,
            marked_label_after: after && !plain,
            marked_after: false,
        }
    }

    /// The outline of both together, `self` starting no farther right.
    fn with(self, other: Self) -> Self {
        let same = self.left == other.left;
        Self {
            left: self.left,
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
            plain_first: self.plain_first || other.plain_first,
            deep_first: self.deep_first || other.deep_first,
            next: self.next || other.next,
            plain_next: self.plain_next || other.plain_next,
            plain_label: self.plain_label || (same && other.plain_label),
            merged_label: self.merged_label || (same && other.merged_label),
            marked_label: self.marked_label || (same && other.marked_label),
            marked: self.marked || other.marked || (!same && other.marked_label),
            leading: std::array::from_fn(|y| self.leading[y] + other.leading[y]),
            past_leading: self.past_leading || other.past_leading,
            plain_after: self.plain_after || other.plain_after,
            marked_label_after: self.marked_label_after || (same && other.marked_label_after),
            marked_after: self.marked_after
                || other.marked_after
                || (!same && other.marked_label_after),
        }
    }

    /// Whether [`side`] may find labels down the first column and no header.
    fn labelled(&self) -> bool {
        !self.plain_label && !self.marked
    }

    /// Whether [`side`] may find a table in a group that starts on `first`:
    /// the values of its header are all bold or filled.
    fn may_be_table(&self, first: u32) -> bool {
        self.top > first || !self.plain_first || self.labelled()
    }

    /// Whether a header of the side is the group's first row alone: no
    /// heading is merged down, and the next row is empty or holds a value
    /// that no header row holds.
    fn one_row_header(&self, first: u32) -> bool {
        self.top == first && !self.deep_first && (!self.next || self.plain_next)
    }

    /// Whether a header of the side is the [`Leading`] rows, all of them: each
    /// holds two values or more, no heading is merged down past the last, and
    /// the values of the row after them are plain, but for its label.
    fn leading_header(&self, rows: &Leading) -> bool {
        rows.last >= rows.first
            && self.top == rows.first
            && (rows.first..=rows.last).all(|y| self.leading[(y - rows.first) as usize] >= 2)
            && !self.past_leading
            && self.plain_after
            && !self.marked_after
    }

    /// Whether [`side`] and [`apart`] may tell two tables on the two sides of
    /// a column edge of a group that starts with `rows`. Never `false` where
    /// they do, so that only the other edges need be read.
    fn may_part(&self, right: &Self, boxes: &Boxes, rows: &Leading) -> bool {
        let first = rows.first;
        if !self.may_be_table(first) || !right.may_be_table(first) {
            return false;
        }
        // Two sides whose headers are the same rows, and that begin and end on
        // the same rows, are parted by nothing but a column between them or
        // labels merged down on both.
        let alike = (self.one_row_header(first) && right.one_row_header(first))
            || (self.leading_header(rows) && right.leading_header(rows));
        !(alike
            && !self.labelled()
            && !right.labelled()
            && right.left <= self.right + 1
            && !(self.merged_label && right.merged_label)
            && carried_down(boxes, self.left, self.right, self.bottom)
                == carried_down(boxes, right.left, right.right, right.bottom))
    }
}

/// The last row of the columns `left` to `right`, whose cells end on
/// `bottom`: empty boxes of the grid below them carry it down.
fn carried_down(boxes: &Boxes, left: u32, right: u32, mut bottom: u32) -> u32 {
    while let Some((_, _, _, b)) = boxes.starting(bottom + 1, left, right) {
        bottom = b;
    }
    bottom
}

/// The outline of two ranges of columns together, `a` left of `b`; `None`
/// where no cell is.
fn joined(a: Option<Outline>, b: Option<Outline>) -> Option<Outline> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.with(b)),
        (a, b) => a.or(b),
    }
}

/// What the columns of a group up to one of them hold, besides their outline.
#[derive(Clone, Copy, Default)]
struct Held {
    values: usize,
    /// How many of the values are bordered.
    bordered: usize,
    /// A bordered or filled cell on the group's first row.
    drawn_first: bool,
    /// The last row a cell starts on, and a bordered or filled cell on it.
    last_row: u32,
    drawn_last: bool,
    /// A cell merged down from the group's first row to the last of the
    /// [`Leading`] rows.
    merged_down: bool,
}

impl Held {
    fn add(&mut self, c: &Cell<'_>, rows: &Leading) {
        let drawn = c.bordered() || c.fill() != 0;
        self.values += usize::from(c.nonempty());
        self.bordered += usize::from(c.nonempty() && c.bordered());
        self.drawn_first |= drawn && c.top == rows.first;
        if c.top > self.last_row {
            self.last_row = c.top;
            self.drawn_last = false;
        }
        self.drawn_last |= drawn && c.top == self.last_row;
        self.merged_down |= c.top == rows.first && c.bottom == rows.last && rows.last > rows.first;
    }

    /// Whether [`strip`] takes no row off these columns, going by their first
    /// and last rows.
    fn stays_whole(&self) -> bool {
        self.bordered * 2 < self.values.max(1) || (self.drawn_first && self.drawn_last)
    }
}

/// The columns of a group of touching cells, read once for all the tables
/// that part along them: what the columns up to each one hold stays the same
/// while the tables right of it are split off.
struct Outlines<'g, 'c> {
    cells: &'g [Cell<'c>],
    boxes: &'g Boxes,
    rows: Leading,
    extent: Extent,
    /// The cells by the column they start in, each column from the top, and
    /// where each column begins among them.
    by_column: Vec<usize>,
    begins: Vec<usize>,
    /// By the columns after the first: the outline of each and of all up to
    /// it, and what those hold.
    columns: Vec<Option<Outline>>,
    upto: Vec<Option<Outline>>,
    held: Vec<Held>,
    /// The last of the columns from the first on that all have a cell or an
    /// empty box starting on the first row.
    started: u32,
    /// [`record_labels`] of the group under its [`Leading`] rows.
    labels: Option<Vec<(u32, u32)>>,
}

impl<'g, 'c> Outlines<'g, 'c> {
    /// Those of `group`, in order.
    fn of(cells: &'g [Cell<'c>], boxes: &'g Boxes, group: &[usize]) -> Self {
        let extent = bounds(cells, group);
        let (left, first, right, last) = extent;
        let width = (right - left + 1) as usize;
        let rows = Leading::of(cells, group, first);
        let mut by_column = group.to_vec();
        by_column.sort_by_key(|&i| cells[i].left);
        let mut begins = vec![];
        let mut columns = vec![None; width];
        let mut held = vec![];
        let mut sum = Held::default();
        let mut at = 0;
        for (column, x) in columns.iter_mut().zip(left..) {
            begins.push(at);
            while let Some(c) = by_column.get(at).map(|&i| &cells[i])
                && c.left == x
            {
                *column = joined(*column, Some(Outline::of(c, &rows)));
                sum.add(c, &rows);
                at += 1;
            }
            held.push(sum);
        }
        begins.push(at);
        let mut upto = columns.clone();
        for at in 1..upto.len() {
            upto[at] = joined(upto[at - 1], upto[at]);
        }
        let mut starting: Vec<(u32, u32)> = group
            .iter()
            .map(|&i| &cells[i])
            .take_while(|c| c.top == first)
            .map(Cell::span)
            .chain(boxes.on(first).map(|(l, _, r, _)| (l, r)))
            .collect();
        starting.sort_unstable();
        let started = starting.into_iter().fold(left - 1, |started, (l, r)| {
            if l <= started + 1 {
                started.max(r)
            } else {
                started
            }
        });
        let named: Vec<_> = by_column[..begins[1]].iter().map(|&i| &cells[i]).collect();
        let labels = record_labels(&named, left, (first, last), Some(rows.last));
        Self {
            cells,
            boxes,
            rows,
            extent,
            by_column,
            begins,
            columns,
            upto,
            held,
            started,
            labels,
        }
    }

    fn at(&self, column: u32) -> usize {
        (column - self.extent.0) as usize
    }

    /// The cells that start in the columns `from` to `to`, in order.
    fn between(&self, from: u32, to: u32) -> Group {
        let mut group =
            self.by_column[self.begins[self.at(from)]..self.begins[self.at(to) + 1]].to_vec();
        group.sort_by_key(|&i| (self.cells[i].top, self.cells[i].left));
        group
    }

    /// Whether two tables may part after the column `seam`, which no cell
    /// crosses, where `right` is the outline of the columns after it.
    fn may_part(&self, seam: u32, right: Option<&Outline>) -> bool {
        match (&self.upto[self.at(seam)], right) {
            (Some(a), Some(b)) => a.may_part(b, self.boxes, &self.rows),
            _ => false,
        }
    }

    /// What [`side`] finds of the columns up to `seam`, which no cell
    /// crosses, but for the looks of its cells, where its header is the
    /// [`Leading`] rows: rows of two headings or more, all bold or in one
    /// fill, over a row that is not. `None` where only reading them tells.
    fn told(&self, seam: u32) -> Option<Option<Side>> {
        let (left, top, _, last) = self.extent;
        let outline = self.upto[self.at(seam)]?;
        if !outline.leading_header(&self.rows) || outline.bottom != last {
            return None;
        }
        let right = outline.right;
        let bottom = carried_down(self.boxes, left, right, last);
        let Some(merged) = &self.labels else {
            return Some(None);
        };
        Some((bottom >= top + 2 && self.started >= right).then(|| Side {
            left,
            right,
            top,
            bottom,
            header_end: Some(self.rows.last),
            merged_down: self.held[self.at(seam)].merged_down,
            merged: merged.clone(),
            looks: vec![],
        }))
    }

    /// Whether the columns up to `seam`, left alone, are read as they are
    /// here: on the same rows, under the same [`Leading`] rows, and with no
    /// row taken off them.
    fn stand(&self, seam: u32) -> bool {
        let (_, top, _, last) = self.extent;
        self.upto[self.at(seam)].is_some_and(|o| (o.top, o.bottom) == (top, last))
            && self.rows.last_upto(seam) == self.rows.last
            && self.held[self.at(seam)].stays_whole()
    }
}

/// Splits tables side by side off the right of a group of touching cells, in
/// order, and adds them to `rights`, the rightmost first. Returns the rest,
/// in which more may part, or `None` when no table was split off.
///
/// Each table is split off what the ones before it left, as if that were the
/// whole group. Reading all of it again for each of them would take the square
/// of the tables, so they are split off on one reading of the columns for as
/// long as it holds for what is left ([`Outlines::stand`]).
fn split_touching_tables(
    cells: &[Cell<'_>],
    boxes: &Boxes,
    group: &[usize],
    rights: &mut Vec<Group>,
) -> Result<Option<Group>> {
    let (left, top, mut right, last) = bounds(cells, group);
    if right - left < 3 {
        return Ok(None);
    }
    // Whether a cell ends in each column. Whether a cell of the group, or an
    // empty box of the grid within its range, crosses each seam, the right
    // edge of a column: found once for all seams, as a span from column l to r
    // crosses the seams after l to r - 1.
    let mut ends = vec![false; (right - left + 1) as usize];
    let mut starts = vec![0i64; (right - left + 2) as usize];
    let spans = group
        .iter()
        .map(|&i| (cells[i].left, cells[i].right))
        .inspect(|(_, r)| ends[(r - left) as usize] = true)
        .chain(
            boxes
                .wide_within((left, top, right, last))
                .map(|(l, _, r, _)| (l, r)),
        );
    for (l, r) in spans.filter(|(l, r)| r > l) {
        starts[(l - left) as usize] += 1;
        starts[(r - left) as usize] -= 1;
    }
    let mut crossed = vec![false; starts.len()];
    let mut open = 0;
    for (at, change) in starts.into_iter().enumerate() {
        open += change;
        crossed[at] = open > 0;
    }
    let outlines = Outlines::of(cells, boxes, group);
    let mut split = false;
    // The outline of the columns after the seam, up to `right`.
    let mut after = None;
    for seam in (left + 1..right).rev() {
        after = joined(outlines.columns[(seam + 1 - left) as usize], after);
        // An empty box of the grid across the seam joins the two sides.
        // Reading both sides takes as long as the group is large, and a wide
        // table has as many seams as columns: only those are read where the
        // outlines leave it open.
        if seam + 1 >= right
            || !ends[(seam - left) as usize]
            || crossed[(seam - left) as usize]
            || !outlines.may_part(seam, after.as_ref())
        {
            continue;
        }
        let b = outlines.between(seam + 1, right);
        let Some(y) = side(cells, boxes, &b)? else {
            continue;
        };
        let x = match outlines.told(seam) {
            // Headers that end on one row leave the looks of the cells out.
            Some(Some(x)) if x.header_end == y.header_end => Some(x),
            Some(None) => None,
            _ => side(cells, boxes, &outlines.between(left, seam))?,
        };
        if x.is_some_and(|x| apart(&x, &y, boxes)) {
            rights.push(b);
            split = true;
            right = seam;
            after = None;
            if !outlines.stand(seam) {
                break;
            }
        }
    }
    Ok(split.then(|| {
        let mut rest = group.to_vec();
        rest.retain(|&i| cells[i].right <= right);
        rest
    }))
}

/// The rows over and under the rest of a group that hold one cell each, when
/// one of them spans the whole group: a title or a note across tables side by
/// side, with plain text over the title. Returns them and the rest.
fn bands(cells: &[Cell<'_>], group: &[usize]) -> Option<(Group, Group)> {
    let (left, _, right, _) = bounds(cells, group);
    let whole = |i: usize| cells[i].span() == (left, right);
    let plain = |i: usize| !cells[i].bordered() && cells[i].fill() == 0;
    let mut spanned = false;
    let mut start = 0;
    while let Some(&i) = group.get(start) {
        // In row order, so the next cell starts on the first row after it.
        let alone = group
            .get(start + 1)
            .is_none_or(|&j| cells[j].top > cells[i].bottom);
        if !alone || !(whole(i) || plain(i)) {
            break;
        }
        spanned |= whole(i);
        start += 1;
    }
    let mut end = group.len();
    while end > start {
        let i = group[end - 1];
        let alone = group[start..end - 1]
            .iter()
            .rev()
            .all(|&j| cells[j].bottom < cells[i].top);
        if !alone || !whole(i) {
            break;
        }
        spanned = true;
        end -= 1;
    }
    (spanned && start < end).then(|| {
        let outer = group[..start]
            .iter()
            .chain(&group[end..])
            .copied()
            .collect();
        (outer, group[start..end].to_vec())
    })
}

/// Which cells of the records are row labels.
enum Labels {
    /// Text cells that end at or before this column.
    Through(u32),
    /// Text cells that begin in one of these columns.
    Columns(BTreeSet<u32>),
    /// Text cells within one of these column spans (left, right).
    Spans(Vec<(u32, u32)>),
    /// Filled text cells: the labels of a form, wherever they stand.
    Marked,
    None,
}

/// The last of the adjoining `heads`, two or more and as many as possible,
/// that stand with the first over a tree across the columns of its levels:
/// every record starts one name there, in different columns, and a name runs
/// to the right edge, spills over empty cells or is merged down over its
/// descendants. `starts` holds the values of the records by the row they
/// start on, each in column order.
///
/// Which right edges leave one name in every record is found record by
/// record, for all of them at once: a wide table has as many pairs of
/// headings as the square of its columns, and most of its columns are told
/// apart at their first record.
fn tree_end(starts: &BTreeMap<u32, Vec<&Cell<'_>>>, heads: &[&Cell<'_>]) -> Option<usize> {
    let left = heads[0].left;
    // The right edges left, from the second heading's on.
    let (mut least, mut most) = (heads.get(1)?.right, heads[heads.len() - 1].right);
    let mut lefts = HashSet::default();
    for line in starts.values() {
        let mut names = line[line.partition_point(|c| c.left < left)..].iter();
        let c = names.next()?;
        least = least.max(c.right);
        if let Some(next) = names.next() {
            most = most.min(next.right - 1);
        }
        if c.left < c.right && c.bottom == c.top {
            most = most.min(c.right);
        }
        // A number is no name of a level: the numbers of a list and the codes
        // beside them, each left out here and there, are two columns of a
        // table with cells left empty.
        if least > most || !c.string() || number_like(c) {
            return None;
        }
        lefts.insert(c.left);
    }
    let end = heads.partition_point(|h| h.right <= most).checked_sub(1)?;
    (lefts.len() >= 2 && heads[end].right >= least).then_some(end)
}

/// The columns that name the records under a header whose first row has
/// cells merged down through every header row, and the last column of the
/// stub (`heads`: the first header row's cells in column order, without the
/// last column). Design documents merge down every heading without
/// subheadings, attributes included, so a merged-down heading alone does not
/// make its column a row label. From the left, a column names the records
/// while it holds a value in every record and its values seldom repeat within
/// the label on its left, until a column of names that are not codes, such as
/// a function's name after its ID, tells every record apart with the labels
/// on its left; a later column that happens not to repeat, such as a
/// description, is an attribute. A heading with subheadings names them only over stepped names,
/// one value in each record. Under a one-row header, the walk runs only where
/// names step across columns or indents, as in a folder tree, and besides the
/// first column only such stepped names are labels. Adjoining headings, one
/// for each level of a tree, are one label area when each record starts one
/// name there; under a header of several rows, each of them is merged down
/// through all the rows. Numbers and digit codes that do not name the records, such as
/// level numbers, are passed over; the first other column that does not name
/// them ends the stub. `None` when no heading is merged down and no names
/// step, or no column names the records.
fn stub_labels(
    group: &[&Cell<'_>],
    heads: &[&Cell<'_>],
    merged_down: &dyn Fn(&Cell<'_>) -> bool,
    body: &dyn Fn(&Cell<'_>) -> bool,
) -> Option<(u32, Vec<(u32, u32)>)> {
    let mut starts: BTreeMap<u32, Vec<&Cell<'_>>> = BTreeMap::new();
    let mut columns: BTreeMap<u32, Vec<&Cell<'_>>> = BTreeMap::new();
    for &c in group.iter().filter(|c| body(c) && c.nonempty()) {
        starts.entry(c.top).or_default().push(c);
        columns.entry(c.left).or_default().push(c);
    }
    let records: BTreeSet<u32> = starts.keys().copied().collect();
    let tall = height(group);
    // The values of the body within the columns, in the group's order.
    let values = |left: u32, right: u32| -> Vec<&Cell<'_>> {
        let mut values: Vec<&Cell<'_>> = columns
            .range(left..=right)
            .flat_map(|(_, column)| column)
            .copied()
            .filter(|c| c.right <= right)
            .collect();
        values.sort_by_key(|c| (c.top, c.left));
        values
    };
    let one_each = |values: &[&Cell<'_>]| {
        let tall = height(values);
        records
            .iter()
            .all(|&y| covering(values, tall, y).count() == 1)
    };
    // Names that start in different columns and run to the right edge, merged
    // or spilling over empty cells, or that differ in indent.
    let steps = |values: &[&Cell<'_>]| {
        let right = values.iter().map(|c| c.right).max();
        (values.iter().map(|c| c.left).collect::<HashSet<_>>().len() >= 2
            && values
                .iter()
                .all(|c| Some(c.right) == right || c.left == c.right))
            || values
                .iter()
                .map(|c| c.indent())
                .collect::<HashSet<_>>()
                .len()
                >= 2
    };
    let layered = heads.iter().any(|c| merged_down(c));
    // Label areas: a heading's columns, or adjoining headings over one tree.
    let mut areas: Vec<(u32, u32, bool)> = heads
        .iter()
        .map(|c| (c.left, c.right, merged_down(c)))
        .collect();
    // Under a header of several rows, each level's heading is merged down
    // through all of them.
    let mut tree_area = None;
    // The last heading of the run of adjoining headings from each heading,
    // and of the run of headings merged down through the header.
    let mut adjoined = vec![0; heads.len()];
    let mut merged_through = vec![None; heads.len()];
    for k in (0..heads.len()).rev() {
        adjoined[k] = match heads.get(k + 1) {
            Some(next) if heads[k].right.checked_add(1) == Some(next.left) => adjoined[k + 1],
            _ => k,
        };
        merged_through[k] = merged_down(heads[k])
            .then(|| merged_through.get(k + 1).copied().flatten().unwrap_or(k));
    }
    for start in 0..heads.len() {
        // As far right as the headings adjoin and are of one level each.
        let last = if layered {
            merged_through[start].map_or(start, |last| adjoined[start].min(last))
        } else {
            adjoined[start]
        };
        if last > start
            && let Some(end) = tree_end(&starts, &heads[start..=last])
        {
            let end = start + end;
            areas.splice(start..=end, [(heads[start].left, heads[end].right, false)]);
            tree_area = Some(start);
            break;
        }
    }
    if !layered
        && tree_area.is_none()
        && !heads.iter().any(|head| {
            let values = values(head.left, head.right);
            values.iter().all(|c| c.string()) && one_each(&values) && steps(&values)
        })
    {
        return None;
    }
    let key = |c: &Cell<'_>| !c.string() || number_mark(c);
    // The names in the label areas tell every record apart.
    let distinguished = |spans: &[(u32, u32)]| {
        let names: HashSet<Vec<&str>> = records
            .iter()
            .map(|&y| {
                covering(group, tall, y)
                    .filter(|c| {
                        body(c)
                            && c.nonempty()
                            && !key(c)
                            && spans.iter().any(|&(l, r)| c.left >= l && c.right <= r)
                    })
                    .map(|c| c.text())
                    .collect()
            })
            .collect();
        names.len() == records.len()
    };
    let mut next = areas.first()?.0;
    let mut end = None;
    let mut spans: Vec<(u32, u32)> = vec![];
    for (k, &(left, right, merged)) in areas.iter().enumerate() {
        if left != next {
            break;
        }
        let values = values(left, right);
        if values.is_empty() {
            break;
        }
        // A cell across several columns, such as a total, covers the row.
        let complete = records.iter().all(|&y| {
            covering(group, tall, y)
                .any(|c| body(c) && c.nonempty() && c.left <= right && c.right >= left)
        });
        let single = one_each(&values);
        let stepped = if tree_area == Some(k) {
            true
        } else if layered {
            merged || single
        } else {
            single && (k == 0 || steps(&values))
        };
        // Distinct values per group: the nearest label on the left merged
        // down across more rows, such as a subsystem over its tables.
        let owner = |c: &Cell<'_>| {
            spans.iter().rev().find_map(|&(l, r)| {
                // Merged down over the whole of `c`, so over its first row.
                covering(group, tall, c.top)
                    .find(|o| {
                        body(o)
                            && o.nonempty()
                            && o.left >= l
                            && o.right <= r
                            && o.bottom >= c.bottom
                            && o.bottom - o.top > c.bottom - c.top
                    })
                    .map(|o| (o.left, o.top))
            })
        };
        let distinct = values
            .iter()
            .map(|c| (owner(c), c.text()))
            .collect::<HashSet<_>>()
            .len();
        if complete && stepped && distinct * 5 >= values.len() * 4 {
            spans.push((left, right));
            if values.iter().any(|c| !key(c) && !identifier(c)) && distinguished(&spans) {
                end = Some(right);
                break;
            }
        } else if !((merged || single) && values.iter().all(|c| key(c))) {
            break;
        }
        end = Some(right);
        next = right + 1;
    }
    Some((end?, spans)).filter(|(_, spans)| !spans.is_empty())
}

/// The last column of the row labels of records grouped by labels merged down
/// column by column, as a hierarchy of categories over named records: from
/// `label_left`, past numbers, columns of text with one value in every
/// record, the first merged down over two records or more and each later one
/// within the values of those on its left, then the column of names that
/// tells the records of a group apart. Each of them has a heading of its own
/// among the `header` rows, as a folder tree drawn the same way under one
/// heading over its levels has not. `None` without two such levels, or one
/// and the names after it.
fn merged_levels(
    group: &[&Cell<'_>],
    header: Option<(u32, u32)>,
    body: &dyn Fn(&Cell<'_>) -> bool,
    label_left: u32,
) -> Option<u32> {
    let (first, last) = header?;
    let headed = |x: u32| {
        group.iter().any(|c| {
            c.top >= first && c.bottom <= last && c.left == x && c.right == x && c.nonempty()
        })
    };
    let mut columns: BTreeMap<u32, Vec<&Cell<'_>>> = BTreeMap::new();
    for c in group.iter().filter(|c| body(c) && c.nonempty()) {
        columns.entry(c.left).or_default().push(c);
    }
    let records: Vec<u32> = columns
        .values()
        .flatten()
        .map(|c| c.top)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    // The records from the first `c` reaches to the one after its last.
    let reached = |c: &Cell<'_>| {
        (
            records.partition_point(|&y| y < c.top),
            records.partition_point(|&y| y <= c.bottom),
        )
    };
    // One value of the column in every record, the column alone: each record
    // counted by the cells reaching it, where they start and after they end.
    let one_each = |cells: &[&Cell<'_>]| {
        if !cells.iter().all(|c| c.right == c.left) {
            return false;
        }
        let mut changes = vec![0i64; records.len() + 1];
        for c in cells {
            let (from, to) = reached(c);
            changes[from] += 1;
            changes[to] -= 1;
        }
        let mut reaching = 0;
        changes[..records.len()].iter().all(|change| {
            reaching += change;
            reaching == 1
        })
    };
    // The cell of a level holding `c`. A level's cells come by their tops and
    // reach each record once, and `c` starts at a record, so only the last
    // cell starting at or above `c` can hold it.
    let holder = |level: &[&Cell<'_>], c: &Cell<'_>| {
        let at = level.partition_point(|o| o.top <= c.top).checked_sub(1)?;
        (c.bottom <= level[at].bottom).then_some(at)
    };
    let mut x = label_left;
    while let Some(cells) = columns.get(&x)
        && one_each(cells)
        && cells.iter().all(|c| !c.string() || number_mark(c))
    {
        x += 1;
    }
    let mut levels: Vec<&Vec<&Cell<'_>>> = vec![];
    while let Some(cells) = columns.get(&x)
        && headed(x)
        && one_each(cells)
        && cells.iter().all(|c| c.string() && !number_mark(c))
        && levels
            .iter()
            .all(|outer| cells.iter().all(|c| holder(outer, c).is_some()))
    {
        if cells.iter().any(|c| {
            let (from, to) = reached(c);
            to - from >= 2
        }) {
            levels.push(cells);
            x += 1;
            continue;
        }
        // Names, each once within the innermost category.
        let innermost = levels.last()?;
        let owner = |c: &Cell<'_>| holder(innermost, c);
        let distinct = cells
            .iter()
            .map(|c| (owner(c), c.text()))
            .collect::<HashSet<_>>()
            .len();
        return (distinct == cells.len()).then_some(x);
    }
    (levels.len() >= 2).then(|| x - 1)
}

/// Roles and header links of one table, or `None` when the group is not a table.
fn interpret(
    cells: &[Cell<'_>],
    indices: &[usize],
    explicit: Explicit,
    sheet_index: usize,
) -> Result<Option<Vec<ElementCell>>> {
    let mut group: Vec<_> = indices.iter().map(|i| &cells[*i]).collect();
    group.sort_by_key(|c| (c.top, c.left));
    let Layout {
        left,
        top,
        right,
        bottom,
        single,
        caption,
        header,
        ..
    } = layout(&group, explicit)?;
    let nonempty = valued(group.clone());
    // Numbered prose steps have the same rectangular occupancy as a two-column
    // table, but their punctuation, long sentence cells and lack of grid styling
    // identify a list rather than records with fields.
    if explicit.is_none()
        && right == left + 1
        && header.is_none()
        && nonempty
            .iter()
            .all(|c| !c.bordered() && !c.bold() && c.fill() == 0)
    {
        let rows: BTreeSet<_> = nonempty.iter().map(|c| c.top).collect();
        let steps = rows.iter().enumerate().all(|(index, at)| {
            let line = valued(row(&group, *at));
            line.len() == 2
                && line[0].left == left
                && (line[0].text().trim() == format!("{}.", index + 1)
                    || line[0]
                        .source
                        .value()
                        .as_f64()
                        .is_some_and(|number| number == (index + 1) as f64))
                && line[1].string()
                && line[1].text().chars().count() >= 8
        });
        if rows.len() >= 3 && steps {
            return Ok(None);
        }
    }
    let mut row_counts = BTreeMap::<u32, usize>::new();
    for c in &nonempty {
        *row_counts.entry(c.top).or_default() += 1;
    }
    let multi_rows = row_counts.values().filter(|v| **v >= 2).count();
    let frame_row = header.is_none() && row_counts.len() == 1 && frame_row(&group);
    let is_table = explicit.is_some()
        || frame_row
        || (nonempty.len() >= 3
            && (multi_rows >= 2
                || (caption
                    && group[0].bold()
                    && multi_rows >= 1
                    && nonempty
                        .iter()
                        .filter(|c| row_counts[&c.top] >= 2)
                        .all(|c| c.bordered()))
                || (single && header.is_some() && nonempty.iter().all(|c| c.bordered()))));
    if !is_table {
        return Ok(None);
    }
    let in_header =
        |c: &Cell<'_>| header.is_some_and(|(first, last)| c.top >= first && c.top <= last);
    let repeated = match header {
        Some(header) => later_headers(&group, header, false).0,
        None => BTreeSet::new(),
    };
    let body_top = header.map_or(if caption { group[0].bottom + 1 } else { top }, |h| h.1 + 1);
    // A cell across the whole table heads the records below it.
    let band = |c: &Cell<'_>| {
        !single
            && c.span() == (left, right)
            && c.top >= body_top
            && c.bottom < bottom
            && c.nonempty()
    };
    let body = |c: &Cell<'_>| c.top >= body_top && !repeated.contains(&c.top) && !band(c);
    // The last row totals the records when it starts with words merged
    // across columns and holds nothing but numbers after them, as 合計 is
    // written across the columns that name the records. A source without
    // cell types tells it by no formula.
    let summed: Option<&Cell<'_>> = group
        .iter()
        .copied()
        .find(|c| {
            body(c)
                && c.left == left
                && c.right > c.left
                && c.right < right
                && c.top == c.bottom
                && c.bottom == bottom
                && c.top >= body_top + 2
                && c.string()
                && c.nonempty()
                && !number_like(c)
        })
        .filter(|label| {
            let mut after = group
                .iter()
                .filter(|c| c.top == label.top && c.left > label.right && c.nonempty())
                .peekable();
            after.peek().is_some() && after.all(|c| number_like(c))
        });
    let summed_row = summed.map(|label| label.top);
    let leaf: Vec<_> = group
        .iter()
        .filter(|c| in_header(c) && header.is_some_and(|h| c.bottom == h.1) && c.nonempty())
        .collect();
    // A list folded into several blocks repeats its header labels; each block starts with its own label.
    let one_row = header.is_some_and(|(first, last)| first == last);
    let folded = (2..=leaf.len() / 2).find(|period| {
        one_row
            && leaf.len() % period == 0
            && (0..leaf.len()).all(|i| leaf[i].text() == leaf[i % period].text())
    });
    // Row labels start at the first column holding records. It is the left
    // edge unless a nested table took the records of the leftmost columns.
    let label_left = if group.iter().any(|c| body(c) && c.left == left) {
        left
    } else {
        group
            .iter()
            .filter(|c| body(c) && c.nonempty())
            .map(|c| c.left)
            .min()
            .unwrap_or(left)
    };
    // Header cells merged down through the whole header stand over the columns
    // that may name the records; one in the last column heads those records.
    let mut heads: Vec<_> = group
        .iter()
        .copied()
        .filter(|c| {
            header.is_some_and(|(first, _)| c.top == first)
                && c.right < right
                && c.right >= label_left
                && c.nonempty()
        })
        .collect();
    heads.sort_by_key(|c| c.left);
    let stub = header.and_then(|(first, last)| {
        let merged_down = |c: &Cell<'_>| c.top == first && c.bottom == last && c.bottom > c.top;
        stub_labels(&group, &heads, &merged_down, &body)
    });
    let stub_end = stub.as_ref().map(|(end, _)| *end).or_else(|| {
        // A broad first header may name staggered row labels in several
        // columns, without a vertically merged stub below it.
        group
            .iter()
            .filter(|c| {
                in_header(c)
                    && c.left == left
                    && c.right < right
                    && c.right > left
                    && group
                        .iter()
                        .filter(|other| {
                            body(other)
                                && other.left >= left
                                && other.right <= c.right
                                && other.string()
                                && other.nonempty()
                        })
                        .map(|other| other.left)
                        .collect::<BTreeSet<_>>()
                        .len()
                        >= 2
            })
            .map(|c| c.right)
            .max()
    });
    let through = stub_end.unwrap_or_else(|| {
        group
            .iter()
            .filter(|c| c.left == label_left && (label_left == left || body(c)))
            .map(|c| c.right)
            .min()
            .unwrap_or(label_left)
    });
    // A list numbered in its first column, such as items ① to ⑧ beside a
    // screen image, is named by the column of names after the numbers as
    // well, or by the IDs there, which name the records before the names
    // after them. So is a list numbered after a category merged down over
    // its records, such as the records of a file layout.
    let through = if stub_end.is_none() && label_left == left && header.is_some() {
        let starting = |x: u32| -> Vec<&&Cell<'_>> {
            group
                .iter()
                .filter(|c| body(c) && c.nonempty() && c.left == x && Some(c.top) != summed_row)
                .collect()
        };
        let records: BTreeSet<u32> = group
            .iter()
            .filter(|c| body(c) && c.nonempty() && Some(c.top) != summed_row)
            .map(|c| c.top)
            .collect();
        // One cell in every record, each standing under a heading of its own
        // through every header row, not under a group of columns, such as the
        // source item of a mapping.
        // The column ends where its heading does: a value merged across the
        // columns after it, such as a reserved row's name, does not widen it.
        // A heading merged down through the header rows or left blank below
        // is the column's own.
        let column = |x: u32| -> Option<(u32, Vec<&&Cell<'_>>)> {
            let cells = starting(x);
            let own_heading = group.iter().find(|c| {
                in_header(c)
                    && header.is_some_and(|(first, last)| {
                        c.top == first
                            && (c.bottom == last
                                || !group.iter().any(|o| {
                                    in_header(o)
                                        && o.nonempty()
                                        && o.top > c.bottom
                                        && o.left <= c.right
                                        && o.right >= c.left
                                }))
                    })
                    && c.left == x
            });
            let right = own_heading?.right;
            cells.first()?;
            (cells.len() == records.len()
                && cells.iter().map(|c| c.top).collect::<BTreeSet<_>>() == records)
                .then_some((right, cells))
        };
        let numbered =
            |cells: &[&&Cell<'_>]| cells.len() >= 2 && cells.iter().all(|c| number_mark(c));
        let first = starting(left);
        let category = first.len() < records.len()
            && first.iter().any(|c| c.bottom > c.top)
            && first.iter().all(|c| c.string() && !number_mark(c));
        let mut at = None;
        if first.len() >= 2 && first.iter().all(|c| c.right == through && number_mark(c)) {
            at = Some(through + 1);
        } else if category && let Some((end, numbers)) = column(through + 1) {
            at = numbered(&numbers).then_some(end + 1);
        }
        // A code names a record only with the name after it; a date written
        // as text, with no letters, is an attribute.
        let code = |c: &Cell<'_>| {
            let text = c.text().trim();
            text.chars().any(|ch| ch.is_ascii_alphabetic())
                && text.chars().any(|ch| ch.is_ascii_digit() || ch == '_')
                && text
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        };
        // Names or IDs that do not repeat within the category on their left.
        let first: Vec<&Cell<'_>> = first.into_iter().copied().collect();
        let first_tall = height(&first);
        let owner = |c: &Cell<'_>| {
            covering(&first, first_tall, c.top)
                .find(|_| category)
                .map(|o| o.top)
        };
        let distinct = |cells: &[&&Cell<'_>]| {
            cells
                .iter()
                .map(|c| (owner(c), c.text()))
                .collect::<HashSet<_>>()
                .len()
                == cells.len()
        };
        // IDs right after the numbers name the records when they do not
        // repeat. IDs that repeat, as job IDs numbered anew under each job
        // net, name none, nor do the IDs after them: the names after those do.
        let mut names = at.and_then(column);
        let ids = names
            .as_ref()
            .is_some_and(|(_, cells)| cells.iter().all(|c| code(c)) && distinct(cells));
        while !ids
            && let Some((end, cells)) = &names
            && cells.iter().all(|c| code(c))
        {
            names = column(end + 1);
        }
        match names {
            Some((end, cells))
                if (ids
                    || cells
                        .iter()
                        .all(|c| c.string() && !number_mark(c) && !identifier(c) && !code(c)))
                    && distinct(&cells) =>
            {
                end
            }
            _ => through,
        }
    } else {
        through
    };
    let columns: BTreeSet<_> = group.iter().filter(|c| body(c)).map(|c| c.left).collect();
    // The written body cells starting in each column, in the group's order,
    // gathered once for the tests of every column.
    let mut written: HashMap<u32, Vec<&Cell<'_>>> = HashMap::default();
    for c in group.iter().filter(|c| body(c) && c.nonempty()) {
        written.entry(c.left).or_default().push(c);
    }
    let column_all = |column: u32, test: &dyn Fn(&Cell<'_>) -> bool| {
        written
            .get(&column)
            .is_some_and(|cells| cells.iter().all(|c| test(c)))
    };
    // A vertically merged label groups several records. When the adjoining
    // column names each record and later columns contain numbers, both left
    // columns are row labels, even though only the first touches the edge.
    // So does a label written only on the first record of its group, blank
    // below, over a table of several columns of numbers, as regions over
    // their cities in monthly figures.
    let first_only = || {
        let records: BTreeSet<u32> = group
            .iter()
            .filter(|c| body(c) && c.nonempty())
            .map(|c| c.top)
            .collect();
        let at_left: Vec<&&Cell<'_>> = group
            .iter()
            .filter(|c| body(c) && c.left == left && c.nonempty())
            .collect();
        let firsts: BTreeSet<u32> = at_left.iter().map(|c| c.top).collect();
        // Each label stands over two records or more, blank below it.
        let grouping = at_left.iter().all(|c| c.string())
            && firsts.iter().all(|&y| {
                records
                    .range(y + 1..)
                    .next()
                    .is_some_and(|next| !firsts.contains(next))
            });
        let measures: BTreeSet<u32> = group
            .iter()
            .filter(|c| body(c) && c.left > left + 1 && c.nonempty() && !c.string())
            .map(|c| c.left)
            .collect();
        grouping
            && firsts.len() >= 2
            && firsts.len() < records.len()
            && records.first() == firsts.first()
            && measures.len() >= 2
    };
    let nested_labels = !single
        && through == left
        && (group
            .iter()
            .any(|c| body(c) && c.left == left && c.bottom > c.top && c.string() && c.nonempty())
            || first_only())
        && left
            .checked_add(1)
            .is_some_and(|next| column_all(next, &|c| c.string()))
        && group
            .iter()
            .any(|c| body(c) && c.left > left + 1 && c.nonempty() && !c.string());
    // A year column is an identifier axis even when Excel stores the years as
    // numbers. Require a year heading, several distinct four-digit years and
    // numeric measures to avoid treating ordinary measures as row labels.
    let year_labels = header.is_some() && {
        let year_heading = group.iter().any(|c| {
            in_header(c)
                && c.left == left
                && (c.text().contains('年')
                    || c.text().eq_ignore_ascii_case("year")
                    || c.text().eq_ignore_ascii_case("fy"))
        });
        let years: Vec<_> = group
            .iter()
            .filter(|c| body(c) && c.left == left && c.nonempty())
            .collect();
        year_heading
            && years.len() >= 3
            && years.iter().all(|c| {
                c.source
                    .value()
                    .as_f64()
                    .is_some_and(|year| (1900.0..=2100.0).contains(&year) && year.fract() == 0.0)
            })
            && years
                .windows(2)
                .all(|pair| pair[0].source.value() != pair[1].source.value())
            && group
                .iter()
                .any(|c| body(c) && c.left > left && c.nonempty() && !c.string())
    };
    let labels = if single {
        Labels::None
    } else if let Some(period) = folded {
        Labels::Columns(leaf.iter().step_by(period).map(|c| c.left).collect())
    } else {
        // A form marks its labels with a fill and leaves the values plain.
        let shaded: BTreeSet<_> = columns
            .iter()
            .copied()
            .filter(|column| column_all(*column, &|c| c.fill() != 0 && c.string()))
            .collect();
        let plain = columns
            .iter()
            .any(|column| column_all(*column, &|c| c.fill() == 0));
        let texts: Vec<_> = columns
            .iter()
            .copied()
            .filter(|column| column_all(*column, &|c| c.string()))
            .collect();
        // Labels of a form may not line up in columns when its rows divide
        // the width differently; each row still alternates labels and values.
        let form = frame_row
            || header.is_none()
                && shaded.contains(&left)
                && group
                    .iter()
                    .filter(|c| body(c) && c.nonempty())
                    .map(|c| c.top)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .filter(|&y| {
                        let line = valued(row(&group, y));
                        line.iter().filter(|c| c.fill() != 0 && c.string()).count() >= 2
                            && line.iter().any(|c| c.fill() == 0)
                    })
                    .count()
                    >= 2;
        if form {
            Labels::Marked
        } else if header.is_none() && plain && shaded.contains(&left) && shaded.len() >= 2 {
            Labels::Columns(shaded)
        } else if year_labels {
            Labels::Through(left)
        } else if let Some(end) = merged_levels(&group, header, &body, label_left)
            .filter(|end| stub.as_ref().is_none_or(|(last, _)| end > last))
        {
            // Levels merged down reaching past the headings merged down, as
            // the names under a group of columns.
            Labels::Through(end)
        } else if let Some((_, spans)) = &stub {
            Labels::Spans(spans.clone())
        } else if nested_labels {
            Labels::Through(left + 1)
        } else if group
            .iter()
            .any(|c| body(c) && c.right <= through && c.string())
        {
            Labels::Through(through)
        } else if let (Some(_), [column]) = (header, texts.as_slice()) {
            // The only column of text among numbers names the records.
            Labels::Columns(BTreeSet::from([*column]))
        } else {
            Labels::Through(through)
        }
    };
    let in_labels = |c: &Cell<'_>| match &labels {
        Labels::Through(limit) => c.right <= *limit,
        Labels::Columns(columns) => columns.contains(&c.left),
        // A label across all the label columns, such as a total.
        Labels::Spans(spans) => {
            spans.iter().any(|&(l, r)| c.left >= l && c.right <= r)
                || (c.left <= spans[0].0 && c.right >= spans[spans.len() - 1].1)
        }
        Labels::Marked => c.fill() != 0,
        Labels::None => false,
    };
    // Rows under the last label that total the records: a text beside a
    // formula summing its column over the rows above, as 合計 left of
    // SUM(G2:G9) when the labels of the records leave the row blank. The
    // text labels the row, which stands for no record and continues no
    // label above it.
    let last_label = group
        .iter()
        .filter(|c| body(c) && c.nonempty() && in_labels(c))
        .map(|c| c.bottom)
        .max();
    let mut total_labels: HashSet<(u32, u32)> = HashSet::default();
    let mut total_rows: BTreeSet<u32> = BTreeSet::new();
    if let Some(label) = summed {
        total_labels.insert((label.top, label.left));
        total_rows.insert(label.top);
    }
    for f in group
        .iter()
        .filter(|c| body(c) && last_label.is_some_and(|last| c.top > last) && totals_above(c))
    {
        if let Some(text) = group
            .iter()
            .filter(|t| t.top == f.top && t.right < f.left && t.string() && t.nonempty())
            .max_by_key(|t| t.right)
        {
            total_labels.insert((text.top, text.left));
            total_rows.insert(f.top);
        }
    }
    let role = |c: &Cell<'_>| {
        if caption && c.top == top {
            "text"
        } else if in_header(c) || repeated.contains(&c.top) {
            "column_header"
        } else if band(c)
            || total_labels.contains(&(c.top, c.left))
            || (in_labels(c) && (c.string() || (year_labels && c.left == left)))
        {
            "row_header"
        } else {
            "data"
        }
    };
    let roles: Vec<_> = group.iter().map(|c| role(c)).collect();
    // Every cell looks for its headers, so roles are computed once and
    // only header cells are searched, not the whole table per cell.
    let mut header_rows: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    let mut bands = vec![];
    let mut label_rows: HashMap<u32, Vec<usize>> = HashMap::default();
    let mut label_columns: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, c) in group.iter().enumerate() {
        match roles[i] {
            "column_header" => header_rows.entry(c.top).or_default().push(i),
            "row_header" if band(c) => bands.push(i),
            "row_header" => {
                for y in c.top..=c.bottom {
                    label_rows.entry(y).or_default().push(i);
                }
                label_columns.entry(c.left).or_default().push(i);
            }
            _ => {}
        }
    }
    // Bands of different looks nest: a look first seen after another is a
    // level below it, as the band of a job under the band of its job net.
    let mut looks: Vec<(bool, u64)> = vec![];
    let mut band_parents: HashMap<usize, Vec<usize>> = HashMap::default();
    let mut open_bands: Vec<(usize, usize)> = vec![];
    for &i in &bands {
        let look = (group[i].bold(), group[i].fill());
        let level = match looks.iter().position(|l| *l == look) {
            Some(level) => level,
            None => {
                looks.push(look);
                looks.len() - 1
            }
        };
        while open_bands.last().is_some_and(|&(_, l)| l >= level) {
            open_bands.pop();
        }
        band_parents.insert(i, open_bands.iter().map(|&(b, _)| b).collect());
        open_bands.push((i, level));
    }
    // A repeated header stands in for the header cells it repeats.
    let repeats: HashSet<usize> = header_rows
        .iter()
        .filter(|(row, _)| repeated.contains(row))
        .flat_map(|(_, headers)| headers.iter().copied())
        .collect();
    // Rows that a label does not reach across.
    let barriers: BTreeSet<_> = bands
        .iter()
        .map(|i| group[*i].top)
        .chain(repeated.iter().copied())
        .collect();
    // Label columns that a cell of the row stands in, including one across
    // several columns such as a total, which a label above does not continue into.
    let occupied: HashSet<_> = group
        .iter()
        .flat_map(|c| {
            label_columns
                .range(c.left..=c.right)
                .flat_map(move |(column, _)| (c.top..=c.bottom).map(move |y| (*column, y)))
        })
        .collect();
    // Indented labels belong to the nearest label above with a smaller indent.
    // Names stepped across the columns of one label span indent by the column
    // they start in.
    let area = |c: &Cell<'_>| match &labels {
        Labels::Spans(spans) => spans
            .iter()
            .find(|&&(l, r)| c.left >= l && c.right <= r)
            .map_or(c.left, |&(l, _)| l),
        _ => c.left,
    };
    let level = |c: &Cell<'_>| (c.left - area(c), c.indent());
    let mut areas: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for column_labels in label_columns.values() {
        for &i in column_labels {
            areas.entry(area(group[i])).or_default().push(i);
        }
    }
    let mut parents: HashMap<usize, Vec<usize>> = HashMap::default();
    for column in areas.values_mut() {
        column.sort_by_key(|&i| (group[i].top, group[i].left));
        let mut open: Vec<usize> = vec![];
        for (k, &i) in column.iter().enumerate() {
            if k > 0
                && barriers
                    .range(group[column[k - 1]].top..=group[i].top)
                    .next()
                    .is_some()
            {
                open.clear();
            }
            while open
                .last()
                .is_some_and(|p| level(group[*p]) >= level(group[i]))
            {
                open.pop();
            }
            if !open.is_empty() {
                parents.insert(i, open.clone());
            }
            if group[i].nonempty() {
                open.push(i);
            }
        }
    }
    // A heading reaches over the columns after it that no written heading of
    // its row stands over when a value is merged across its column and
    // theirs, as 区分 over a major category and a minor one beside it, the
    // major one merged across both where it has no minor one. A blank
    // heading it reaches over heads nothing.
    let mut reaches: HashMap<usize, u32> = HashMap::default();
    let merged_across: Vec<&Cell<'_>> = group
        .iter()
        .copied()
        .filter(|c| c.right > c.left && !in_header(c))
        .collect();
    for headers in header_rows.values() {
        let written: Vec<usize> = headers
            .iter()
            .copied()
            .filter(|&i| group[i].nonempty())
            .collect();
        let written_to = farthest(written.iter().map(|&i| group[i].right));
        for &i in &written {
            let h = group[i];
            let mut end = h.right;
            while end < right {
                let next = end + 1;
                let headed = written
                    .partition_point(|&j| group[j].left <= next)
                    .checked_sub(1)
                    .is_some_and(|last| written_to[last] >= next);
                let joined = || {
                    merged_across
                        .iter()
                        .any(|c| c.left >= h.left && c.left <= end && c.right >= next)
                };
                if headed || !joined() {
                    break;
                }
                end = next;
            }
            if end > h.right {
                reaches.insert(i, end);
            }
        }
    }
    let reach_of = |i: usize| reaches.get(&i).copied().unwrap_or(group[i].right);
    let mut reached: HashSet<usize> = HashSet::default();
    for headers in header_rows.values() {
        let reaching: Vec<(u32, u32)> = headers
            .iter()
            .filter_map(|i| Some((group[*i].right, *reaches.get(i)?)))
            .collect();
        for &j in headers.iter().filter(|&&j| !group[j].nonempty()) {
            let under = reaching
                .iter()
                .any(|&(right, end)| right < group[j].left && group[j].right <= end);
            if under {
                reached.insert(j);
            }
        }
    }
    let id_for = |c: &Cell| format!("s{}-{}", sheet_index + 1, c.source.address());
    // The header rows in order.
    struct HeaderRow<'h> {
        row: u32,
        headers: &'h [usize],
        /// How far right its cells reach up to each of them.
        reaching: Vec<u32>,
        /// The row past which the same row written again stands in for all of
        /// it: the last row that one reaches. A table goes on under as many
        /// repeats as it has pages.
        until: Option<u32>,
    }
    let mut again: HashMap<Vec<_>, u32> = HashMap::default();
    let mut linked_rows: Vec<HeaderRow<'_>> = header_rows
        .iter()
        .rev()
        .map(|(&row, headers)| {
            let until = repeated.contains(&row).then(|| {
                let written = headers
                    .iter()
                    .map(|&i| {
                        let h = group[i];
                        (h.span(), h.bottom - row, h.nonempty(), h.text())
                    })
                    .collect();
                let reached = headers.iter().map(|&i| group[i].bottom).max();
                again.insert(written, reached.unwrap_or(row))
            });
            HeaderRow {
                row,
                headers,
                reaching: farthest(headers.iter().map(|&i| reach_of(i))),
                until: until.flatten(),
            }
        })
        .collect();
    linked_rows.reverse();
    // The header cells each cell links to, in the header rows above it.
    let header_links = |c: &Cell<'_>, current: &str| -> Vec<usize> {
        let mut links = vec![];
        let above = linked_rows.partition_point(|line| line.row < c.top);
        for line in &linked_rows[..above] {
            let HeaderRow {
                headers,
                reaching,
                until,
                ..
            } = line;
            if until.is_some_and(|until| until < c.top) {
                continue;
            }
            // Only those that may stand over a column of the cell: a wide
            // table has as many headings as columns to link.
            let from = reaching.partition_point(|&right| right < c.left);
            let to = headers.partition_point(|&i| group[i].left <= c.right);
            let above: Vec<_> = headers[from.min(to)..to]
                .iter()
                .copied()
                .filter(|&i| group[i].bottom < c.top && !reached.contains(&i))
                .collect();
            let covering: Vec<_> = above
                .iter()
                .copied()
                .filter(|&i| group[i].left <= c.left && reach_of(i) >= c.right)
                .collect();
            if !covering.is_empty() || current == "column_header" {
                links.extend(covering);
                continue;
            }
            // A value merged across several headers, or wider than its header.
            let within: Vec<_> = above
                .iter()
                .copied()
                .filter(|&i| group[i].left >= c.left && reach_of(i) <= c.right)
                .collect();
            if current == "row_header"
                && let Some(&first) = within.iter().min_by_key(|&&i| group[i].left)
            {
                // A label merged across deeper label columns, as a name one
                // level up written over the levels it has none of, is named
                // by the heading of the column it starts in.
                links.push(first);
            } else if !within.is_empty() {
                links.extend(within);
            } else if let Some(widest) = above
                .iter()
                .copied()
                .filter(|&i| group[i].left <= c.right && reach_of(i) >= c.left)
                .max_by_key(|&i| {
                    let h = group[i];
                    (
                        reach_of(i).min(c.right) - h.left.max(c.left),
                        std::cmp::Reverse(h.left),
                    )
                })
            {
                links.push(widest);
            }
        }
        // Of a header cell written again, the last repeat linked
        // stands in for the copies above it.
        let mut last_repeat: HashMap<((u32, u32), &str), u32> = HashMap::default();
        for &i in links.iter().filter(|i| repeats.contains(i)) {
            let top = last_repeat
                .entry((group[i].span(), group[i].text()))
                .or_default();
            *top = (*top).max(group[i].top);
        }
        links.retain(|&i| {
            last_repeat
                .get(&(group[i].span(), group[i].text()))
                .is_none_or(|&top| group[i].top >= top)
        });
        links
    };
    // The last row the header cells of the first k header rows reach, so
    // that cells under all of them, spanning the same columns, link alike.
    let header_tops: Vec<u32> = header_rows.keys().copied().collect();
    let mut reach = vec![0; header_tops.len() + 1];
    for (k, headers) in header_rows.values().enumerate() {
        let bottom = headers.iter().map(|&i| group[i].bottom).max().unwrap_or(0);
        reach[k + 1] = reach[k].max(bottom);
    }
    // Headings stacked in one column, one on each header row, over records
    // written on as many lines, such as a logical name over a physical one:
    // the k-th heading heads the k-th line of each record. A record starts
    // on the lines where the first column holds a value.
    let stacked: Vec<((u32, u32), Vec<usize>)> = match header {
        Some((first, last)) if last > first => {
            let depth = (last - first + 1) as usize;
            let mut spans: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
            for headers in header_rows.values() {
                for &i in headers {
                    spans.entry(group[i].span()).or_default().push(i);
                }
            }
            let starts: Vec<u32> = group
                .iter()
                .filter(|c| c.left == left && c.top > last && c.nonempty())
                .map(|c| c.top)
                .collect();
            let lined = starts.len() >= 2
                && starts
                    .iter()
                    .all(|&y| ((y - last - 1) as usize).is_multiple_of(depth));
            // The values under the headings look unlike them; labels of a
            // form written as the headings are would be headings of no rows.
            let plain = |(l, r): (u32, u32), heads: &[usize]| {
                group
                    .iter()
                    .filter(|c| c.top > last && c.left >= l && c.right <= r && c.nonempty())
                    .all(|c| {
                        heads
                            .iter()
                            .all(|&i| (group[i].bold(), group[i].fill()) != (c.bold(), c.fill()))
                    })
            };
            spans
                .into_iter()
                .filter(|(span, heads)| {
                    lined
                        && heads.len() == depth
                        && heads.iter().all(|&i| group[i].top == group[i].bottom)
                        && plain(*span, heads)
                })
                .map(|(span, mut heads)| {
                    heads.sort_by_key(|&i| group[i].top);
                    (span, heads)
                })
                .collect()
        }
        _ => vec![],
    };
    let stacked_line = |c: &Cell<'_>, links: &mut Vec<usize>| {
        let Some((first, last)) = header else {
            return;
        };
        if c.top <= last || c.bottom > c.top {
            return;
        }
        let depth = (last - first + 1) as usize;
        for ((l, r), heads) in &stacked {
            if *l <= c.left && *r >= c.right {
                let line = heads[(c.top - last - 1) as usize % depth];
                links.retain(|i| !heads.contains(i) || *i == line);
            }
        }
    };
    // The labels that may label the cells of a row, found once for all of
    // them: a list folded into many blocks has as many columns of labels.
    struct Beside {
        /// From the right, by the column they end in.
        by_right: Vec<usize>,
        /// From the left, by the column they start in.
        by_left: Vec<usize>,
        /// Labels of a form that start on the row, followed directly by
        /// other labels.
        grouping: Vec<usize>,
    }
    let labels_beside = |y: u32| -> Beside {
        let own = label_rows.get(&y).map(Vec::as_slice).unwrap_or_default();
        let mut beside = own.to_vec();
        // A label left blank continues the label above it. Stepped
        // names have their parents instead: a row naming itself in a
        // label span continues no other name of that span. A label
        // starting on the row in an outer column, such as a subtotal
        // under the last record of a group, starts anew: a deeper
        // label above it belongs to the group before.
        let levels: HashSet<u32> = own.iter().map(|&o| area(group[o])).collect();
        let started = |o: &&usize| group[**o].top == y;
        let outer = own.iter().filter(started).map(|&o| area(group[o])).min();
        for (column, labels) in &label_columns {
            let level = area(group[labels[0]]);
            if total_rows.contains(&y)
                || occupied.contains(&(*column, y))
                || levels.contains(&level)
                || outer.is_some_and(|outer| outer < level)
            {
                continue;
            }
            let above = labels.partition_point(|&i| group[i].top < y);
            if let Some(&i) = above.checked_sub(1).and_then(|k| labels.get(k))
                && barriers.range(group[i].top..=y).next().is_none()
            {
                beside.push(i);
            }
        }
        let grouping = if matches!(labels, Labels::Marked) {
            let starts: HashSet<u32> = own.iter().filter(started).map(|&o| group[o].left).collect();
            own.iter()
                .filter(started)
                .copied()
                .filter(|&o| starts.contains(&(group[o].right + 1)))
                .collect()
        } else {
            vec![]
        };
        let mut by_right = beside.clone();
        by_right.sort_by_key(|&i| std::cmp::Reverse(group[i].right));
        let mut by_left = beside;
        by_left.sort_by_key(|&i| group[i].left);
        Beside {
            by_right,
            by_left,
            grouping,
        }
    };
    let mut beside: Option<(u32, Beside)> = None;
    let mut alike: HashMap<(usize, u32, u32), Vec<usize>> = HashMap::default();
    let interpreted = group
        .iter()
        .enumerate()
        .map(|(index, c)| {
            let current = roles[index];
            let mut links = vec![];
            let wide = !single && c.span() == (left, right);
            if current != "text" && !(wide && !in_header(c) && current != "column_header") {
                let rows_above = header_tops.partition_point(|&top| top < c.top);
                links = if current != "column_header" && reach[rows_above] < c.top {
                    alike
                        .entry((rows_above, c.left, c.right))
                        .or_insert_with(|| header_links(c, current))
                        .clone()
                } else {
                    header_links(c, current)
                };
                stacked_line(c, &mut links);
            }
            if matches!(current, "data" | "row_header") && !band(c) {
                // The cells come row by row.
                if beside.as_ref().is_none_or(|(row, _)| *row != c.top) {
                    beside = Some((c.top, labels_beside(c.top)));
                }
                let (_, beside) = beside.as_ref().unwrap();
                let before = beside.by_right[beside
                    .by_right
                    .partition_point(|&i| group[i].right >= c.left)..]
                    .iter()
                    .copied()
                    .filter(|&i| i != index);
                // Labels in adjoining columns form one hierarchy; a label of
                // another block of columns is not this cell's label. Columns
                // passed over within the stub, such as numbers between a
                // section and the item names, do not part them.
                let passed_over = |to: u32| match &labels {
                    Labels::Spans(spans) => spans.last().is_some_and(|&(_, r)| to <= r + 1),
                    Labels::Through(limit) => to <= limit.saturating_add(1),
                    _ => false,
                };
                let mut edge = c.left;
                let mut chosen = vec![];
                for (k, i) in before.enumerate() {
                    let adjoining = group[i].right.checked_add(1) == Some(edge)
                        || (group[i].right < edge && passed_over(edge));
                    if (k == 0 && current == "data") || adjoining {
                        chosen.push(i);
                        edge = group[i].left;
                    } else {
                        break;
                    }
                }
                if chosen.is_empty()
                    && current == "data"
                    && let Some(&i) = beside.by_left[beside
                        .by_left
                        .partition_point(|&i| group[i].left <= c.right)..]
                        .iter()
                        .find(|&&i| i != index)
                {
                    chosen.push(i);
                }
                for i in chosen.into_iter().chain([index]) {
                    if i != index {
                        links.push(i);
                    }
                    links.extend(parents.get(&i).into_iter().flatten());
                }
                // A form label followed directly by other labels groups them
                // and heads the rest of its row, as an estimate over its kinds.
                links.extend(
                    beside
                        .grouping
                        .iter()
                        .copied()
                        .filter(|&i| group[i].right < c.left),
                );
                let above = bands.partition_point(|&i| group[i].top < c.top);
                if let Some(&nearest) = above.checked_sub(1).and_then(|k| bands.get(k)) {
                    links.push(nearest);
                    links.extend(&band_parents[&nearest]);
                }
            }
            if band(c) {
                links.extend(band_parents.get(&index).into_iter().flatten());
            }
            links.retain(|&i| i != index);
            links.sort_unstable();
            links.dedup();
            Ok(ElementCell::new(
                &id_for(c),
                c.source.address(),
                links
                    .into_iter()
                    .map(|i| id_for(group[i]).into_boxed_str())
                    .collect::<Vec<_>>(),
                Role::parse(current)?,
                c.text_state(),
            ))
        })
        .collect::<Result<_>>()?;
    Ok(Some(interpreted))
}

/// The parent of each explicit table definition, by index, from the name of
/// the definition it is nested in.
fn explicit_parents(tables: &[Value]) -> Result<Vec<Option<usize>>> {
    let names: HashMap<&str, usize> = tables
        .iter()
        .enumerate()
        .filter_map(|(i, t)| Some((t["name"].as_str()?, i)))
        .collect();
    let parents: Vec<Option<usize>> = tables
        .iter()
        .map(|t| match t["parent"].as_str() {
            Some(name) => names
                .get(name)
                .copied()
                .map(Some)
                .context("unknown parent table definition"),
            None => Ok(None),
        })
        .collect::<Result<_>>()?;
    for start in 0..parents.len() {
        let mut table = start;
        for _ in 0..=parents.len() {
            match parents[table] {
                Some(parent) => table = parent,
                None => break,
            }
        }
        ensure!(parents[table].is_none(), "cyclic table definitions");
    }
    Ok(parents)
}

/// The written cells of a table, read once for the tables nested in it: in
/// the order of their rows and columns, with its column headers apart and
/// the most rows a cell is merged down over after its first.
struct Members<'p, 'c, 'a> {
    cells: Vec<(&'c Cell<'a>, &'p ElementCell)>,
    headers: Vec<(&'c Cell<'a>, &'p ElementCell)>,
    tall: u32,
}

impl<'p, 'c, 'a> Members<'p, 'c, 'a> {
    fn new(by_address: &HashMap<&str, &'c Cell<'a>>, parent: &'p Element) -> Result<Self> {
        let mut cells = vec![];
        for cell in &parent.cells {
            let c = *by_address
                .get(cell.address())
                .context("parent cell missing from extraction")?;
            if c.nonempty() {
                cells.push((c, cell));
            }
        }
        cells.sort_by_key(|(c, _)| (c.top, c.left));
        let headers = cells
            .iter()
            .copied()
            .filter(|(_, cell)| cell.role == Role::ColumnHeader)
            .collect();
        let tall = cells
            .iter()
            .map(|(c, _)| c.bottom - c.top)
            .max()
            .unwrap_or(0);
        Ok(Self {
            cells,
            headers,
            tall,
        })
    }

    /// The cells of the table that qualify a table nested in it at `child`
    /// (left, top, right, bottom): the lowest column headers above the child's
    /// columns, and the table's cells beside the child, those of the records
    /// it belongs to.
    fn context(&self, child: (u32, u32, u32, u32)) -> Vec<Value> {
        let (x0, r0, x1, r1) = child;
        let above: Vec<_> = self
            .headers
            .iter()
            .filter(|(c, _)| c.left <= x1 && c.right >= x0 && c.bottom < r0)
            .collect();
        let lowest = above.iter().map(|(c, _)| c.bottom).max();
        // Only cells starting within `tall` rows above the child reach it.
        let first = r0.saturating_sub(self.tall);
        let start = self.cells.partition_point(|(c, _)| c.top < first);
        let end = self.cells.partition_point(|(c, _)| c.top <= r1);
        let mut chosen: Vec<_> = above
            .into_iter()
            .filter(|(c, _)| Some(c.bottom) == lowest)
            .chain(self.cells[start..end].iter().filter(|(c, cell)| {
                cell.role != Role::ColumnHeader
                    && cell.role != Role::Text
                    && (c.right < x0 || c.left > x1)
                    && c.top <= r1
                    && c.bottom >= r0
            }))
            .collect();
        chosen.sort_by_key(|(c, _)| (c.top, c.left));
        chosen
            .into_iter()
            .map(|(_, cell)| json!(cell.id()))
            .collect()
    }
}

/// Where text explaining a table stands against it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Against {
    /// Directly above, within its columns, from the column before them as a
    /// heading set out to the left, or across all of them: a title or a unit
    /// of the whole table.
    Above,
    /// Directly right of its records: notes on the records of their rows.
    Right,
    /// Directly under it, starting within its columns: a note on it.
    Below,
}

/// Takes from `leftovers` the text written against the tables of the sheet,
/// those of `output`, but the cells `apart`, such as those a merge hides,
/// into text elements of their own that the tables they explain list as
/// descriptions. Text merged across all the
/// columns of a table, directly or one row above it, explains it, as a title
/// over tables side by side. Text both above one table and under another is the title of
/// the table under it.
fn describe(
    cells: &[Cell<'_>],
    apart: &BTreeSet<usize>,
    leftovers: &mut Vec<usize>,
    output: &mut Vec<Element>,
    sheet_index: usize,
) -> Result<()> {
    let by_address: HashMap<&str, &Cell<'_>> =
        cells.iter().map(|c| (c.source.address(), c)).collect();
    let tables: Vec<(usize, Extent)> = (0..output.len())
        .filter(|&e| output[e]["kind"] == "table" && output[e].get("parent").is_none())
        .filter_map(|e| {
            let placed: Vec<_> = output[e]
                .cells
                .iter()
                .filter_map(|cell| by_address.get(cell.address()))
                .collect();
            Some((
                e,
                (
                    placed.iter().map(|c| c.left).min()?,
                    placed.iter().map(|c| c.top).min()?,
                    placed.iter().map(|c| c.right).max()?,
                    placed.iter().map(|c| c.bottom).max()?,
                ),
            ))
        })
        .collect();
    if tables.is_empty() {
        return Ok(());
    }
    // The tables, by their places in `tables`, that start on each row, end on
    // each row and end a column before each column: a text can explain only
    // a table it touches, and a sheet of many tables took the product of its
    // texts and tables to compare each with all.
    let mut by_top: HashMap<u32, Vec<usize>> = HashMap::default();
    let mut by_bottom: HashMap<u32, Vec<usize>> = HashMap::default();
    let mut by_right: HashMap<u32, Vec<usize>> = HashMap::default();
    for (k, (_, (_, top, right, bottom))) in tables.iter().enumerate() {
        by_top.entry(*top).or_default().push(k);
        by_bottom.entry(*bottom).or_default().push(k);
        by_right.entry(*right).or_default().push(k);
    }
    let mut explaining: BTreeMap<(Against, Vec<usize>), Vec<usize>> = BTreeMap::new();
    leftovers.retain(|&i| {
        let c = &cells[i];
        if apart.contains(&i) || !c.nonempty() {
            return true;
        }
        fn touching(
            map: &HashMap<u32, Vec<usize>>,
            key: Option<u32>,
        ) -> impl Iterator<Item = usize> + '_ {
            key.and_then(|key| map.get(&key))
                .into_iter()
                .flatten()
                .copied()
        }
        let against = |place: Against| -> Vec<usize> {
            let mut near: Vec<usize> = match place {
                Against::Above => touching(&by_top, c.bottom.checked_add(1))
                    .chain(touching(&by_top, c.bottom.checked_add(2)))
                    .collect(),
                Against::Right => touching(&by_right, c.left.checked_sub(1)).collect(),
                Against::Below => touching(&by_bottom, c.top.checked_sub(1)).collect(),
            };
            near.sort_unstable();
            near.into_iter()
                .map(|k| &tables[k])
                .filter(|(_, (left, top, right, bottom))| {
                    let within = c.left >= *left && c.left <= *right;
                    match place {
                        Against::Above => {
                            let across = c.right > c.left && c.left <= *left && c.right >= *right;
                            (c.bottom + 1 == *top
                                && ((c.left + 1 >= *left && c.left <= *right) || across))
                                || (c.bottom + 2 == *top && across)
                        }
                        Against::Right => {
                            c.left == right + 1 && c.top >= *top && c.bottom <= *bottom
                        }
                        Against::Below => c.top == bottom + 1 && within,
                    }
                })
                .map(|(e, _)| *e)
                .collect()
        };
        for place in [Against::Above, Against::Right, Against::Below] {
            let mut explained = against(place);
            // A title merged across columns over a table explains every
            // table under it within them, as a title over tables written
            // side by side or one after another does.
            if place == Against::Above && !explained.is_empty() && c.right > c.left {
                explained = tables
                    .iter()
                    .filter(|(e, (left, top, right, _))| {
                        explained.contains(e)
                            || (*top > c.bottom && *left >= c.left && *right <= c.right)
                    })
                    .map(|(e, _)| *e)
                    .collect();
            }
            if !explained.is_empty() {
                explaining.entry((place, explained)).or_default().push(i);
                return false;
            }
        }
        true
    });
    let mut texts: Vec<_> = explaining.into_iter().collect();
    texts.sort_by_key(|(_, members)| members.iter().map(|&i| (cells[i].top, cells[i].left)).min());
    let mut descriptions: BTreeMap<usize, Vec<(Against, String)>> = BTreeMap::new();
    let sheet = output[0]["sheet"].clone();
    for (k, ((place, explained), mut members)) in texts.into_iter().enumerate() {
        members.sort_by_key(|&i| (cells[i].top, cells[i].left));
        let id = format!("sheet-{}-text-{}", sheet_index + 1, k + 1);
        let reason = match place {
            Against::Above => {
                "Text directly above a table, within its columns, set out one column to their left or across all of them: its title or a note on the whole table."
            }
            Against::Right => {
                "Text directly right of a table's records: notes on the records of their rows."
            }
            Against::Below => {
                "Text directly under a table, starting within its columns: a note on the table."
            }
        };
        for e in explained {
            descriptions.entry(e).or_default().push((place, id.clone()));
        }
        output.push(Element::new(
            json!({"id":id,"kind":"text","sheet":sheet,"evidence":[],
                "reading":{"method":"parser","actor":"arp4","reason":format!("{reason} The tables it explains list it as a description, a layout hypothesis requiring review.")}}),
            members
                .iter()
                .map(|&i| {
                    let c = &cells[i];
                    ElementCell::new(
                        &format!("s{}-{}", sheet_index + 1, c.source.address()),
                        c.source.address(),
                        Vec::new(),
                        Role::Text,
                        c.text_state(),
                    )
                })
                .collect(),
        ));
    }
    for (e, mut ids) in descriptions {
        ids.sort_by_key(|(place, _)| *place);
        output[e]["descriptions"] = json!(ids.into_iter().map(|(_, id)| id).collect::<Vec<_>>());
    }
    Ok(())
}

pub(super) fn elements(extraction: &Extraction) -> Result<Vec<Element>> {
    let sheets: Vec<_> = extraction.sheets.iter().enumerate().collect();
    let read = crate::data::shared_out(
        sheets,
        |(_, sheet)| sheet.cells.len(),
        |(sheet_index, sheet)| sheet_elements(sheet_index, sheet),
    );
    let mut output = vec![];
    for (sheet_index, sheet) in read.into_iter().enumerate() {
        let sheet = sheet?.numbered(sheet_index, output.len());
        output.extend(sheet);
    }
    Ok(output)
}

/// The headings of the cells of `sheet` by their addresses, as the tables
/// inferred from it give them: the column headings of a cell from the top
/// down, or its row headings where it has none above it.
pub(super) fn headings(sheet: &crate::extraction::Sheet) -> Result<BTreeMap<String, Vec<String>>> {
    let mut headings = BTreeMap::new();
    for element in &sheet_elements(0, sheet)?.elements {
        let named: HashMap<&str, (Role, &str)> = element
            .cells
            .iter()
            .map(|cell| (cell.id(), (cell.role, cell.address())))
            .collect();
        for cell in &element.cells {
            let of = |role: Role| -> Vec<String> {
                cell.headers
                    .iter()
                    .filter_map(|id| named.get(&**id))
                    .filter(|(own, _)| *own == role)
                    .map(|(_, address)| (*address).to_owned())
                    .collect()
            };
            let mut found = of(Role::ColumnHeader);
            if found.is_empty() {
                found = of(Role::RowHeader);
            }
            if !found.is_empty() {
                headings.insert(cell.address().to_owned(), found);
            }
        }
    }
    Ok(headings)
}

/// The rows of the column headings over the rows of a sheet.
pub(crate) struct HeadingRows {
    /// The first rows of the headings over each row, by the tables inferred
    /// from the sheet: those of the headings of its cells. A row no table
    /// gives a heading is not there.
    read: BTreeMap<u32, BTreeSet<u32>>,
    /// The last row of the headings that start on a row, where a merge takes
    /// one of them further down.
    ends: BTreeMap<u32, u32>,
    /// The row of the headings and the last row of each table of Excel and of
    /// the filter, which go on past a row without a value.
    ranges: Vec<(u32, u32)>,
}

impl HeadingRows {
    /// The rows of the headings over `row`; none where the sheet gives none.
    /// Looks through the tables of the sheet: it is asked for the rows drawn,
    /// a few hundred at most.
    pub(crate) fn over(&self, row: u32) -> BTreeSet<u32> {
        let ranged = || {
            let (heading, _) = *(self.ranges.iter())
                .find(|(heading, last)| (heading + 1..=*last).contains(&row))?;
            // The rows of the range above it may have headings of more levels.
            let above = self.read.range(heading + 1..row).next_back();
            Some(above.map_or_else(|| BTreeSet::from([heading]), |(_, over)| over.clone()))
        };
        let starts = self.read.get(&row).cloned().or_else(ranged);
        (starts.into_iter().flatten())
            .flat_map(|start| start..=self.ends.get(&start).copied().unwrap_or(start))
            .filter(|heading| *heading < row)
            .collect()
    }
}

/// The rows of the column headings over the rows of `sheet`.
pub(super) fn heading_rows(sheet: &crate::extraction::Sheet) -> Result<HeadingRows> {
    let row =
        |cell: &ElementCell| -> Result<u32> { Ok(crate::excel::coordinate(cell.address())?.1) };
    let mut merged: HashMap<(u32, u32), u32> = HashMap::default();
    for merge in array(&sheet["merges"])? {
        let ((left, top), (_, bottom)) = range(string(merge)?)?;
        merged.insert((left, top), bottom);
    }
    let mut read: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut ends: BTreeMap<u32, u32> = BTreeMap::new();
    for element in &sheet_elements(0, sheet)?.elements {
        let mut headings: HashMap<&str, u32> = HashMap::default();
        for cell in &element.cells {
            if cell.role == Role::ColumnHeader {
                let place = crate::excel::coordinate(cell.address())?;
                headings.insert(cell.id(), place.1);
                if let Some(bottom) = merged.get(&place) {
                    let end = ends.entry(place.1).or_insert(*bottom);
                    *end = (*end).max(*bottom);
                }
            }
        }
        for cell in &element.cells {
            let own = row(cell)?;
            let over = cell.headers.iter().filter_map(|id| headings.get(&**id));
            for heading in over.filter(|heading| **heading < own) {
                read.entry(own).or_default().insert(*heading);
            }
        }
    }
    let mut ranges = vec![];
    for table in crate::extraction::Fields::tables(sheet) {
        let ((_, top), (_, bottom)) = range(string(&table["range"])?)?;
        let headings = table["header_rows"].as_u64().unwrap_or(0) as u32;
        if headings > 0 {
            ranges.push((top + headings - 1, bottom));
        }
    }
    if let Some(filter) = sheet.fields.get("auto_filter") {
        let ((_, top), (_, bottom)) = range(string(filter)?)?;
        ranges.push((top, bottom));
    }
    Ok(HeadingRows { read, ends, ranges })
}

/// The elements of a sheet, read beside the other sheets. The ID of a table
/// numbers it among the elements of the whole document, so it is given last
/// ([`Self::numbered`]); until then its table is known by its place here.
struct SheetElements {
    elements: Vec<Element>,
    /// The tables nested in another, with that other.
    nested: Vec<(usize, usize)>,
    /// The tables that may go on another, with where in the reason of their
    /// reading that is told, and that other.
    continuing: Vec<(usize, usize, usize)>,
}

impl SheetElements {
    /// The elements with the IDs of the tables, and what names a table by
    /// its ID, for `before` elements of the sheets before this one.
    fn numbered(self, sheet_index: usize, before: usize) -> Vec<Element> {
        let Self {
            mut elements,
            nested,
            continuing,
        } = self;
        let id = |at: usize| format!("sheet-{}-table-{}", sheet_index + 1, before + at + 1);
        for (at, element) in elements.iter_mut().enumerate() {
            if element["kind"] == "table" {
                element["id"] = json!(id(at));
            }
        }
        for (at, parent) in nested {
            elements[at]["parent"]["element"] = json!(id(parent));
        }
        for (at, place, previous) in continuing {
            if let Value::String(reason) = &mut elements[at]["reading"]["reason"] {
                reason.insert_str(place, &format!(" Possible continuation of {}: matching leaf headers after one blank row; confirm whether these are one table or two.", id(previous)));
            }
        }
        elements
    }
}

/// The elements of the sheet `sheet`, the `sheet_index`th.
fn sheet_elements(sheet_index: usize, sheet: &crate::extraction::Sheet) -> Result<SheetElements> {
    let mut spans = BTreeMap::new();
    for m in array(&sheet["merges"])? {
        let (a, b) = string(m)?.split_once(':').context("invalid merge")?;
        spans.insert(a, coordinate(b)?);
    }
    let mut cells = vec![];
    for c in &sheet.cells {
        let (left, top) = coordinate(c.address())?;
        let (right, bottom) = spans.get(c.address()).copied().unwrap_or((left, top));
        cells.push(Cell {
            source: c,
            style: crate::extraction::style(sheet, c)?,
            left,
            top,
            right,
            bottom,
        });
    }
    cells.sort_by_key(|c| (c.top, c.left));
    // A cell a merge hides is not shown, whatever it holds (such as a
    // calculation kept under a merged heading): it joins no table, where
    // it would read as a record or a heading, and is left unassigned.
    let mut hidden = BTreeSet::new();
    if !spans.is_empty() {
        let merges = crate::excel::Merges::new(&sheet["merges"])?;
        for (i, cell) in cells.iter().enumerate() {
            if merges.hiding_at(cell.left, cell.top).is_some() {
                hidden.insert(i);
            }
        }
    }
    let read = |filtered| laid_out(sheet_index, sheet, &cells, &hidden, filtered);
    let found = read(None)?;
    // The tables are read again only where a filter, or else the rows kept in
    // view and printed on every page, tells other headings.
    let filtered = if let Some(filter) = sheet.fields.get("auto_filter") {
        let ((left, top), (right, bottom)) = range(string(filter)?)?;
        filter::Filtered::read(&cells, &hidden, (left, top, right, bottom))
    } else if let Some(end) = sheet.fields.get("heading_end") {
        let end = end.as_u64().and_then(|end| u32::try_from(end).ok());
        filter::Filtered::under(&cells, &hidden, end.context("invalid heading_end")?)
    } else {
        None
    };
    match filtered {
        Some(filtered) if !filtered.told_by(&cells, &found.elements) => read(Some(filtered)),
        _ => Ok(found),
    }
}

/// [`sheet_elements`] from its `cells`, in order, of which merges hide those
/// `hidden`, with the table that its filter or its frozen rows tell.
fn laid_out(
    sheet_index: usize,
    sheet: &crate::extraction::Sheet,
    cells: &[Cell<'_>],
    hidden: &BTreeSet<usize>,
    filtered: Option<filter::Filtered>,
) -> Result<SheetElements> {
    let mut output: Vec<Element> = vec![];
    let mut nested_tables = vec![];
    let mut continuing = vec![];
    let mut assigned = hidden.clone();
    let mut groups: Vec<Candidate> = vec![];
    // What the parts of a drawn table leave out of them.
    let mut parted: Vec<usize> = vec![];
    // Explicit table boundaries have precedence over layout heuristics. A
    // table nested in another claims its cells first; the outer table
    // keeps the rest of its range.
    if let Some(tables) = sheet.lists.get("tables") {
        let tables: Vec<Value> = tables.items().collect();
        let tables = &tables;
        let mut rows: BTreeMap<u32, Vec<(u32, usize)>> = BTreeMap::new();
        if !tables.is_empty() {
            for (i, cell) in cells.iter().enumerate() {
                if !hidden.contains(&i) {
                    rows.entry(cell.top).or_default().push((cell.left, i));
                }
            }
        }
        let within = |row: &[(u32, usize)], first: u32, last: u32| -> Vec<usize> {
            let start = row.partition_point(|(column, _)| *column < first);
            let end = row.partition_point(|(column, _)| *column <= last);
            row[start..end].iter().map(|(_, i)| *i).collect()
        };
        let parents = explicit_parents(tables)?;
        let ancestors = |mut table: usize| {
            let mut chain = vec![];
            while let Some(parent) = parents[table] {
                chain.push(parent);
                table = parent;
            }
            chain
        };
        let mut order: Vec<usize> = (0..tables.len()).collect();
        order.sort_by_key(|&t| std::cmp::Reverse(ancestors(t).len()));
        let mut owner: HashMap<usize, usize> = HashMap::default();
        let mut found = vec![];
        for t in order {
            let bounds = range(string(&tables[t]["range"])?)?;
            let mut indices = vec![];
            for i in rows
                .range(bounds.0.1..=bounds.1.1)
                .flat_map(|(_, row)| within(row, bounds.0.0, bounds.1.0))
            {
                match owner.get(&i) {
                    None => {
                        owner.insert(i, t);
                        indices.push(i);
                    }
                    Some(&inner) => ensure!(
                        ancestors(inner).contains(&t),
                        "overlapping table definitions"
                    ),
                }
            }
            assigned.extend(indices.iter().copied());
            found.push((
                t,
                indices,
                bounds,
                tables[t]["header_rows"].as_u64().map(|rows| rows as u32),
            ));
        }
        found.sort_by_key(|(t, ..)| *t);
        // Keys for the tables one drawn table is parted into, past
        // those of the tables the source draws.
        let mut parted_base = tables.len();
        for (t, mut indices, bounds, stated) in found {
            // Rows of labels and values ruled over the header of a list,
            // as a table's name and storage over its columns, are drawn
            // as one table with it where the source rules them together:
            // they are parted as those of a sheet are ([`refine`]).
            if stated.is_none() && parents[t].is_none() && !parents.contains(&Some(t)) {
                let mut view: Vec<_> = indices.iter().map(|i| &cells[*i]).collect();
                view.sort_by_key(|c| (c.top, c.left));
                if view
                    .first()
                    .is_some_and(|first| frame_row(&row(&view, first.top)))
                {
                    let parts = refine(cells, &Boxes::new(vec![]), indices.clone(), &mut parted)?;
                    if parts.len() > 1 {
                        let count = parts.len();
                        for (offset, (group, parent)) in parts.into_iter().enumerate() {
                            groups.push(Candidate {
                                key: parted_base + offset,
                                group,
                                explicit: None,
                                parent: parent.map(|p| parted_base + p),
                            });
                        }
                        parted_base += count;
                        continue;
                    }
                }
            }
            // The source tells the header rows, or leaves them to be read
            // from the table's own cells.
            let mut header_rows = match stated {
                Some(rows) => rows,
                None => {
                    let mut group: Vec<_> = indices.iter().map(|i| &cells[*i]).collect();
                    group.sort_by_key(|c| (c.top, c.left));
                    let heights = tables[t]["row_heights"].as_array();
                    assumed_header_rows(
                        &group,
                        (bounds.0.0, bounds.0.1, bounds.1.0, bounds.1.1),
                        heights
                            .and_then(|h| h.first())
                            .and_then(Value::as_u64)
                            .unwrap_or(1) as u32,
                        heights.map_or(bounds.1.1 - bounds.0.1 + 1, |h| h.len() as u32),
                    )
                }
            };
            let mut header_top = bounds.0.1;
            // Group headers written directly above an outermost table:
            // bold cells within its columns, at least one merged across several.
            if header_rows > 0
                && parents[t].is_none()
                && let Some(row) = header_top.checked_sub(1).and_then(|top| rows.get(&top))
            {
                let above: Vec<_> = within(row, bounds.0.0, bounds.1.0)
                    .into_iter()
                    .filter(|i| !assigned.contains(i))
                    .collect();
                let cell = |i: &usize| &cells[*i];
                if above.iter().all(|i| {
                    let c = cell(i);
                    c.bold() && c.nonempty() && c.bottom == c.top && c.right <= bounds.1.0
                }) && above.iter().any(|i| cell(i).right > cell(i).left)
                {
                    assigned.extend(above.iter().copied());
                    indices.extend(above);
                    header_top -= 1;
                    header_rows += 1;
                }
            }
            indices.sort_by_key(|&i| (cells[i].top, cells[i].left));
            groups.push(Candidate {
                key: t,
                group: indices,
                explicit: Some((header_top, header_rows)),
                parent: parents[t],
            });
        }
    }
    // The table a filter tells comes next, before the looks of the rest.
    let mut under_filter = None;
    if let Some(filtered) = filtered
        && !filtered.cells.iter().any(|i| assigned.contains(i))
    {
        let key = groups.iter().map(|c| c.key + 1).max().unwrap_or(0);
        under_filter = Some((key, filtered.told));
        assigned.extend(filtered.cells.iter().copied());
        groups.push(Candidate {
            key,
            group: filtered.cells,
            explicit: Some(filtered.header),
            parent: None,
        });
    }
    let mut leftovers = side_annotations(cells, &assigned);
    leftovers.extend(parted);
    leftovers.extend(hidden.iter().copied());
    assigned.extend(leftovers.iter().copied());
    let prose = prose_bullets(cells, &assigned);
    leftovers.extend(prose);
    assigned.extend(leftovers.iter().copied());
    // An empty merged range is one box; other ranges list single cells.
    let merged: HashSet<&str> = array(&sheet["merges"])?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut boxes = vec![];
    for r in array(sheet.fields.get("bordered_blanks").unwrap_or(&json!([])))? {
        let ((left, top), (right, bottom)) = range(string(r)?)?;
        if merged.contains(string(r)?) {
            boxes.push(((left, top, right, bottom), true));
        } else {
            for y in top..=bottom {
                for x in left..=right {
                    boxes.push(((x, y, x, y), false));
                }
            }
        }
    }
    let free: Vec<_> = (0..cells.len()).filter(|i| !assigned.contains(i)).collect();
    let boxes = fields(cells, &free, &boxes);
    let (mut remaining, exhausted) = components(cells, &boxes, &assigned);
    if exhausted {
        leftovers.extend(remaining.into_iter().flatten());
    } else {
        attach_captions(cells, &mut remaining);
        attach_headers(cells, &mut remaining);
        join_columns(cells, &mut remaining);
        let boxes = Boxes::new(boxes);
        // Keys past every key so far: those of the groups added last.
        let mut base = groups.iter().map(|c| c.key + 1).max().unwrap_or(0);
        for group in remaining.into_iter().filter(|g| !g.is_empty()) {
            let found = refine(cells, &boxes, group, &mut leftovers)?;
            let count = found.len();
            for (offset, (table, parent)) in found.into_iter().enumerate() {
                groups.push(Candidate {
                    key: base + offset,
                    group: table,
                    explicit: None,
                    parent: parent.map(|p| base + p),
                });
            }
            base += count;
        }
    }
    groups.retain(|candidate| !candidate.group.is_empty());
    groups.sort_by_key(|candidate| {
        candidate
            .group
            .iter()
            .map(|i| (cells[*i].top, cells[*i].left))
            .min()
            .unwrap()
    });
    // The keys of the candidates a table is nested in. Only candidates
    // with no parent and holding no table are joined below, so joining
    // them leaves this as it is.
    let holding: HashSet<usize> = groups.iter().filter_map(|c| c.parent).collect();
    let nested = |c: &Candidate| c.parent.is_some() || holding.contains(&c.key);
    let in_order = |group: &mut Group| group.sort_by_key(|&i| (cells[i].top, cells[i].left));
    // A short blank band can be a page or writing break inside one table.
    // Join when the two bands occupy the same horizontal extent, nothing
    // is written between them, and the
    // lower one repeats the upper one's leaf headers, as a table goes on
    // under its header written again, or when numbered record keys
    // continue exactly. This also tolerates changed logical column widths
    // in the lower band. Nested tables keep their place.
    let view = |ids: &[usize]| -> Vec<_> {
        let mut v: Vec<_> = ids.iter().map(|&i| &cells[i]).collect();
        v.sort_by_key(|c| (c.top, c.left));
        v
    };
    let shape = |group: &[usize]| {
        let extent = bounds(cells, group);
        (extent, record_series(&view(group), extent.0))
    };
    // The extent and record series of the last band, once read, and
    // whether its cells are in order. A band joining it lies below every
    // cell of it in the same columns, so the joined band's cells in order
    // are its own followed by those of the band joining it, and its keys
    // are those of the lower band, run on from the upper band's first
    // when they continue them: both are kept rather than read again from
    // the whole band. So are its headers, once read, where no cell below
    // the band changes them ([`steady_header`]).
    type Band = (Extent, Option<Series>, bool, Option<Headers>);
    let mut last: Option<Band> = None;
    let mut bands: Vec<Candidate> = Vec::with_capacity(groups.len());
    for b in std::mem::take(&mut groups) {
        let Some(a) = bands.last_mut() else {
            bands.push(b);
            continue;
        };
        if a.explicit.is_some() || b.explicit.is_some() || nested(a) || nested(&b) {
            bands.push(b);
            last = None;
            continue;
        }
        let (a_extent, a_series, a_sorted, mut a_headers) = match last.take() {
            Some(known) => known,
            None => {
                let (extent, series) = shape(&a.group);
                (extent, series, false, None)
            }
        };
        let (b_extent, b_series) = shape(&b.group);
        let (al, _, ar, ab) = a_extent;
        let (bl, bt, br, _) = b_extent;
        let continued = match (&a_series, &b_series) {
            (Some((ap, aw, _, last_key)), Some((bp, bw, first, _))) => {
                ap == bp && aw == bw && last_key.checked_add(1) == Some(*first)
            }
            _ => false,
        };
        // Nothing written between them within their columns, such as the
        // title of the lower band.
        let between = || {
            let start = cells.partition_point(|c| c.top <= ab);
            let end = cells.partition_point(|c| c.top < bt);
            cells[start..end]
                .iter()
                .any(|c| c.nonempty() && c.right >= al && c.left <= ar)
        };
        let same_table = al == bl
            && ar == br
            && bt > ab
            && bt - ab <= MOST_BLANK_ROWS + 1
            && !between()
            && {
                let later = view(&b.group);
                let later_layout = layout(&later, None)?;
                !(later_layout.caption
                    && later
                        .iter()
                        .any(|c| c.top == later_layout.top && c.nonempty()))
            }
            && {
                // Read the upper band's headers only when the lower has
                // some or its keys continue.
                let b_headers = leaf_signature(cells, &b.group, None)?;
                if b_headers.is_empty() {
                    continued
                } else {
                    let a_headers = match &mut a_headers {
                        Some(known) => known,
                        unread => unread.insert(leaf_signature(cells, &a.group, None)?),
                    };
                    *a_headers == b_headers
                        || (continued
                            && (a_headers.is_empty()
                                || (a_headers.len() == b_headers.len()
                                    && a_headers
                                        .iter()
                                        .zip(&b_headers)
                                        .all(|(first, second)| first.1 == second.1))))
                }
            };
        if same_table {
            let mut next = b.group;
            if !a_sorted {
                in_order(&mut a.group);
            }
            in_order(&mut next);
            let series = match (a_series, b_series) {
                (Some((prefix, width, first, _)), Some((.., b_last))) if continued => {
                    Some((prefix, width, first, b_last))
                }
                (_, lower) => lower,
            };
            let joined = (
                al.min(bl),
                a_extent.1.min(bt),
                ar.max(br),
                ab.max(b_extent.3),
            );
            // The band before this one joined it holds its first cells.
            let headers = a_headers.filter(|_| steady_header(cells, &a.group));
            a.group.extend(next);
            last = Some((joined, series, true, headers));
        } else {
            bands.push(b);
            last = Some((b_extent, b_series, false, None));
        }
    }
    groups = bands;
    // A blank line inside a hierarchy parts it in two. The lower part goes
    // on under the upper one when it starts deeper than the upper part's
    // top level, or at that level with no heading of its own, as the
    // next top-level name, within its width, and the two read as one
    // hierarchy.
    let free = |c: &Candidate| c.explicit.is_none() && !nested(c);
    // The column spans of the cells over each row, made when first needed.
    let mut spans: Option<HashMap<u32, Vec<(u32, u32)>>> = None;
    // The extent of the last part, kept as parts join it.
    let mut last: Option<Extent> = None;
    let mut parts: Vec<Candidate> = Vec::with_capacity(groups.len());
    for b in std::mem::take(&mut groups) {
        let (bl, bt, br, bb) = bounds(cells, &b.group);
        let Some(a) = parts.last_mut() else {
            last = Some((bl, bt, br, bb));
            parts.push(b);
            continue;
        };
        let (al, at, ar, ab) = last.expect("the extent of the last part");
        let gap = ab + 1;
        let mut joined = None;
        // A next top-level name heads records written across columns, as
        // notes written down the first column do not.
        let sibling = || {
            bl == al
                && b.group
                    .iter()
                    .all(|&i| !cells[i].bold() && cells[i].fill() == 0)
                && b.group
                    .iter()
                    .map(|&i| cells[i].left)
                    .collect::<BTreeSet<_>>()
                    .len()
                    >= 2
        };
        if free(a) && free(&b) && bt == gap + 1 && (bl > al || sibling()) && br <= ar {
            let spans = spans.get_or_insert_with(|| {
                let mut spans: HashMap<u32, Vec<(u32, u32)>> = HashMap::default();
                for c in cells {
                    for y in c.top..=c.bottom {
                        spans.entry(y).or_default().push((c.left, c.right));
                    }
                }
                spans
            });
            let blank = !spans
                .get(&gap)
                .is_some_and(|line| line.iter().any(|&(left, right)| left <= ar && right >= al));
            if blank {
                let mut group = [a.group.as_slice(), b.group.as_slice()].concat();
                in_order(&mut group);
                if outline::outline(cells, &group, sheet_index).is_some() {
                    joined = Some(group);
                }
            }
        }
        if let Some(group) = joined {
            a.group = group;
            last = Some((al.min(bl), at.min(bt), ar.max(br), ab.max(bb)));
        } else {
            last = Some((bl, bt, br, bb));
            parts.push(b);
        }
    }
    groups = parts;
    attach_stepped_labels(cells, &mut groups)?;
    type PrecedingTable = ((u32, u32, u32, u32), Vec<((u32, u32), String)>, usize, bool);
    let mut preceding: Option<PrecedingTable> = None;
    // Output index of each interpreted candidate, by key.
    let mut interpreted_tables: HashMap<usize, usize> = HashMap::default();
    let mut nested = vec![];
    // Attaching labels may have dropped candidates nested in others.
    let holding: HashSet<usize> = groups.iter().filter_map(|c| c.parent).collect();
    for candidate in &groups {
        let (indices, explicit) = (&candidate.group, candidate.explicit);
        let free =
            explicit.is_none() && candidate.parent.is_none() && !holding.contains(&candidate.key);
        // Records grouped by labels merged down column by column under
        // their headings are a table, though the records start further
        // right where a label is merged down over them, and a value
        // merged down over several records leaves its column sparse.
        let grouped = || -> Result<bool> {
            let mut group: Vec<_> = indices.iter().map(|i| &cells[*i]).collect();
            group.sort_by_key(|c| (c.top, c.left));
            let layout = layout(&group, explicit)?;
            Ok(layout.header.is_some_and(|(_, last)| {
                merged_levels(&group, layout.header, &|c| c.top > last, layout.left).is_some()
            }))
        };
        let hierarchy = (free && !grouped()?)
            .then(|| outline::outline(cells, indices, sheet_index))
            .flatten();
        // Names stepped down one column, by indent, leading spaces or
        // branch marks, are an outline of text rather than a table: no
        // column beside them holds what they name.
        if hierarchy.is_some() && {
            let (left, _, right, _) = bounds(cells, indices);
            indices.iter().all(|&i| cells[i].span() == (left, right))
        } {
            leftovers.extend(indices);
            preceding = None;
            continue;
        }
        let stepped = hierarchy.is_some();
        let competing = hierarchy.as_ref().and_then(|h| h.competing.clone());
        let interpreted = match hierarchy {
            Some(hierarchy) => Some(hierarchy.cells),
            None => interpret(cells, indices, explicit, sheet_index)?,
        };
        let Some(interpreted) = interpreted else {
            leftovers.extend(indices);
            preceding = None;
            continue;
        };
        let rectangle = bounds(cells, indices);
        let signature = if explicit.is_none() {
            leaf_signature(cells, indices, explicit)?
        } else {
            vec![]
        };
        // The cells give the range; the reason leaves it out, so moving the
        // table does not change its reading.
        let mut reason = format!(
            "{}. Header links are layout hypotheses requiring review.",
            if let Some((_, told)) = under_filter.filter(|(key, _)| *key == candidate.key) {
                told
            } else if explicit.is_some() {
                "Explicit table boundary from the source"
            } else if candidate.parent.is_some() {
                "Labels and records written within the records of another table, beside its merged cells"
            } else if stepped {
                "A hierarchy of names stepped across columns, indented, numbered by level or merged down; each name heads the deeper names after it"
            } else {
                "Adjacent cell regions with repeated row fields; headers set apart by bold text or fill, and aligned row labels"
            }
        );
        if explicit.is_none()
            && signature.len() >= 2
            && let Some((above, headings, previous, true)) = &preceding
            && (above.0, above.2) == (rectangle.0, rectangle.2)
            && above.3.checked_add(2) == Some(rectangle.1)
            && *headings == signature
        {
            continuing.push((output.len(), reason.len(), *previous));
        }
        if let Some(competing) = competing {
            reason.push(' ');
            reason.push_str(&competing);
        }
        preceding = Some((rectangle, signature, output.len(), explicit.is_none()));
        let element = Element::new(
            json!({"id":null,"kind":"table","sheet":sheet["name"],"evidence":[],
                    "reading":{"method":"parser","actor":"arp4","reason":reason}}),
            interpreted,
        );
        if let Some(parent) = candidate.parent {
            nested.push((output.len(), parent, rectangle));
        }
        interpreted_tables.insert(candidate.key, output.len());
        output.push(element);
    }
    // A table whose parent was not read as a table stands on its own.
    let by_address: HashMap<&str, &Cell<'_>> =
        cells.iter().map(|c| (c.source.address(), c)).collect();
    let mut contexts = vec![];
    {
        // Each parent's cells are read once for all the tables nested in it.
        let mut parents: HashMap<usize, Members<'_, '_, '_>> = HashMap::default();
        for (child, parent, rectangle) in nested {
            if let Some(&parent) = interpreted_tables.get(&parent) {
                let members = match parents.entry(parent) {
                    std::collections::hash_map::Entry::Occupied(found) => found.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(Members::new(&by_address, &output[parent])?)
                    }
                };
                contexts.push((child, parent, members.context(rectangle)));
            }
        }
    }
    for (child, parent, context) in contexts {
        output[child]["parent"] = json!({"element":null,"context":context});
        nested_tables.push((child, parent));
    }
    // The paragraphs of a drawing on a slide are its text, no table's.
    let mut drawn = hidden.clone();
    let paragraphs: HashSet<&str> = sheet
        .fields
        .get("drawings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|drawing| drawing["paragraphs"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    if !paragraphs.is_empty() {
        drawn.extend((0..cells.len()).filter(|&i| paragraphs.contains(cells[i].source.address())));
    }
    describe(cells, &drawn, &mut leftovers, &mut output, sheet_index)?;
    if !leftovers.is_empty() {
        leftovers.sort_unstable();
        let interpreted = leftovers
            .iter()
            .map(|i| {
                let c = &cells[*i];
                ElementCell::new(
                    &format!("s{}-{}", sheet_index + 1, c.source.address()),
                    c.source.address(),
                    Vec::new(),
                    Role::Unassigned,
                    c.text_state(),
                )
            })
            .collect();
        let fields = json!({"id":format!("sheet-{}",sheet_index+1),"kind":"text","sheet":sheet["name"],"evidence":[],
                "reading":{"method":"parser","actor":"arp4","reason":if exhausted {"Layout comparison budget reached; roles remain unassigned."} else {"Captured cells outside confident table candidates; roles remain unassigned."}}});
        output.push(Element::new(fields, interpreted));
    }
    Ok(SheetElements {
        elements: output,
        nested: nested_tables,
        continuing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The inferred elements, as JSON.
    fn element_values(extraction: &Extraction) -> Result<Vec<Value>> {
        Ok(elements(extraction)?
            .iter()
            .map(Element::to_value)
            .collect())
    }

    #[test]
    #[ignore = "manual explicit table inference performance measurement"]
    fn measure_explicit_tables() {
        for count in [100, 400, 1_600] {
            let cells: Vec<_> = (1..=count * 5)
                .flat_map(|row| {
                    [
                        cell(&format!("A{row}"), "key"),
                        cell(&format!("B{row}"), "value"),
                    ]
                })
                .collect();
            let tables: Vec<_> = (0..count)
                .map(
                    |index| json!({"range":format!("A{}:B{}",index*5+1,index*5+5),"header_rows":1}),
                )
                .collect();
            let extraction =
                json!({"sheets":[{"name":"S","cells":cells,"tables":tables,"merges":[]}]});
            let mut times = vec![];
            let mut digest = String::new();
            for _ in 0..5 {
                let start = std::time::Instant::now();
                let output =
                    element_values(&crate::extraction::sample(extraction.clone())).unwrap();
                times.push(start.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(output.len(), count as usize);
                digest = hash(&encoded(&json!(output)));
            }
            times.sort_by(f64::total_cmp);
            eprintln!(
                "explicit_tables count={count} median_ms={:.3} sha256={digest}",
                times[2]
            );
        }
    }
    fn cell(address: &str, value: &str) -> Value {
        json!({"address":address,"value":value,"type":"string","formula":null,"style":{"bold":false,"fill":0,"border":0}})
    }
    fn number(address: &str, value: u32) -> Value {
        json!({"address":address,"value":value,"type":"number","formula":null,"style":{"bold":false,"fill":0,"border":0}})
    }
    /// The roles of the cells of the sheet `cells` makes, by address.
    fn roles(cells: Vec<Value>) -> BTreeMap<String, String> {
        merged_roles(cells, &[])
    }
    /// The roles of the cells of the sheet `cells` and `merges` make.
    fn merged_roles(cells: Vec<Value>, merges: &[&str]) -> BTreeMap<String, String> {
        let extraction = json!({"sheets":[{"name":"S","cells":cells,"merges":merges}]});
        element_values(&crate::extraction::sample(extraction.clone()))
            .unwrap()
            .iter()
            .flat_map(|e| e["cells"].as_array().unwrap().clone())
            .map(|c| {
                let role = c["role"].as_str().unwrap_or("").to_owned();
                (c["address"].as_str().unwrap().to_owned(), role)
            })
            .collect()
    }
    #[test]
    fn a_plain_row_of_texts_over_numbers_heads_its_columns() {
        let mut cells = vec![cell("A1", "No"), cell("B1", "項目"), cell("C1", "説明")];
        for row in 2..=4 {
            cells.push(number(&format!("A{row}"), row - 1));
            cells.push(cell(&format!("B{row}"), &format!("項目{row}")));
            cells.push(cell(&format!("C{row}"), &format!("説明{row}")));
        }
        let found = roles(cells);
        for heading in ["A1", "B1", "C1"] {
            assert_eq!(found[heading], "column_header", "{found:?}");
        }
        assert_ne!(found["B2"], "column_header");
    }
    #[test]
    fn labels_beside_values_are_no_plain_heading_row() {
        // Two columns: each row a label and its value.
        let mut pairs = vec![cell("A1", "項目"), cell("B1", "内容")];
        for (row, label) in [(2, "幅"), (3, "高さ")] {
            pairs.push(cell(&format!("A{row}"), label));
            pairs.push(number(&format!("B{row}"), row * 10));
        }
        let found = roles(pairs);
        assert!(found.values().all(|r| r != "column_header"), "{found:?}");
        // A form: shaded labels between plain values.
        let shaded = |address: &str, value: &str| {
            let mut c = cell(address, value);
            c["style"]["fill"] = json!(2);
            c
        };
        let mut form = vec![];
        for (row, labels) in [
            (1, ["名前", "部署", "役職"]),
            (2, ["年齢", "入社", "内線"]),
            (3, ["身長", "体重", "血液型"]),
        ] {
            for (k, label) in labels.into_iter().enumerate() {
                let label_at = format!("{}{row}", ["A", "C", "E"][k]);
                let value_at = format!("{}{row}", ["B", "D", "F"][k]);
                form.push(shaded(&label_at, label));
                form.push(if row == 1 {
                    cell(&value_at, &format!("値{k}"))
                } else {
                    number(&value_at, row * 10 + k as u32)
                });
            }
        }
        let found = roles(form);
        assert!(found.values().all(|r| r != "column_header"), "{found:?}");
    }
    #[test]
    fn records_keeping_their_columns_fills_are_no_heading_rows() {
        // An evaluation sheet filled by column from its two heading rows
        // down, categories merged down at the left, a score calculated in F
        // and the totals under the records.
        let filled = |mut c: Value, fill: u32| {
            c["style"]["fill"] = json!(fill);
            c
        };
        let calculated = |address: &str, value: u32, fill: u32| {
            let mut c = filled(number(address, value), fill);
            c["formula"] = json!(format!("XLOOKUP(E{},M!A:A,M!B:B,0)", &address[1..]));
            c
        };
        let fills = [2, 2, 2, 3, 4, 5, 2, 2];
        let columns = ["A", "B", "C", "D", "E", "F", "G", "H"];
        for scored_from in [3, 4] {
            let mut cells = vec![];
            for (row, headings) in [
                (
                    1,
                    [
                        "評価シート",
                        "評価基準",
                        "入力項目",
                        "入力内容",
                        "選択値",
                        "補足",
                        "判定",
                        "備考",
                    ],
                ),
                (
                    2,
                    [
                        "基本評価",
                        "評価項目",
                        "区分",
                        "説明",
                        "入力",
                        "点数",
                        "判定",
                        "備考",
                    ],
                ),
            ] {
                for (k, heading) in headings.into_iter().enumerate() {
                    cells.push(filled(
                        cell(&format!("{}{row}", columns[k]), heading),
                        fills[k],
                    ));
                }
            }
            for row in 3..=10 {
                if row == 3 || row == 8 {
                    let category = if row == 3 {
                        "基本評価"
                    } else {
                        "補助評価"
                    };
                    cells.push(filled(cell(&format!("A{row}"), category), fills[0]));
                }
                for (k, value) in [(1, "項目"), (2, "区分"), (3, "説明文"), (4, "あり")] {
                    let at = format!("{}{row}", columns[k]);
                    cells.push(filled(cell(&at, &format!("{value}{row}")), fills[k]));
                }
                // The first record may be scored later than the others.
                if row >= scored_from {
                    cells.push(calculated(&format!("F{row}"), row % 3, fills[5]));
                }
            }
            cells.push(filled(cell("A11", "総合スコア"), fills[0]));
            cells.push(calculated("B11", 7, 0));
            cells.push(filled(cell("A12", "最終判定"), fills[0]));
            cells.push(calculated("B12", 2, 0));
            let found = merged_roles(cells, &["A3:A7", "A8:A10"]);
            for heading in ["A1", "H1", "A2", "F2", "H2"] {
                assert_eq!(found[heading], "column_header", "{scored_from}: {found:?}");
            }
            for record in ["A3", "B3", "B4", "F5", "B10"] {
                assert_ne!(found[record], "column_header", "{scored_from}: {found:?}");
            }
        }
    }
    /// Categories merged down in column A, each over `per` records of a
    /// name in B and what `value` gives in C, from row `top`.
    fn categories(top: u32, per: u32, value: &dyn Fn(u32) -> Value) -> (Vec<Value>, Vec<String>) {
        let (mut cells, mut merges) = (vec![], vec![]);
        for group in 0..2 {
            let first = top + group * per;
            cells.push(cell(&format!("A{first}"), &format!("分類{group}")));
            merges.push(format!("A{first}:A{}", first + per - 1));
            for row in first..first + per {
                cells.push(cell(&format!("B{row}"), &format!("品名{row}")));
                let mut c = value(row);
                c["address"] = json!(format!("C{row}"));
                cells.push(c);
            }
        }
        (cells, merges)
    }
    #[test]
    fn a_label_merged_down_over_records_is_no_heading_over_them() {
        let headers = |cells: Vec<Value>, merges: &[String]| -> Vec<String> {
            let merges: Vec<&str> = merges.iter().map(String::as_str).collect();
            merged_roles(cells, &merges)
                .into_iter()
                .filter(|(_, role)| role == "column_header")
                .map(|(address, _)| address)
                .collect()
        };
        // Every cell bold, and no heading row: the first category is merged
        // down over records, as the second is.
        let (mut cells, merges) = categories(1, 3, &|row| number("", row));
        for c in &mut cells {
            c["style"]["bold"] = json!(true);
        }
        assert_eq!(headers(cells, &merges), Vec::<String>::new());
        // Plain, the first record holding a text where the others a number.
        let (cells, merges) = categories(1, 3, &|row| {
            if row == 1 {
                cell("", "未定")
            } else {
                number("", row)
            }
        });
        assert_eq!(headers(cells, &merges), Vec::<String>::new());
        // A heading row over the categories heads the columns, alone.
        let (mut cells, merges) = categories(2, 3, &|row| number("", row));
        cells.extend([cell("A1", "分類"), cell("B1", "品名"), cell("C1", "価格")]);
        assert_eq!(headers(cells, &merges), ["A1", "B1", "C1"]);
        // A heading merged down beside one merged across its subheadings
        // takes their row.
        let (mut cells, mut merges) = categories(3, 3, &|row| number("", row));
        for row in 3..=8 {
            cells.push(number(&format!("D{row}"), row));
        }
        let mut heads = vec![
            cell("A1", "分類"),
            cell("B1", "品名"),
            cell("C1", "売上"),
            cell("C2", "国内"),
            cell("D2", "海外"),
        ];
        for c in &mut heads {
            c["style"]["bold"] = json!(true);
        }
        cells.extend(heads);
        merges.extend(["A1:A2", "B1:B2", "C1:D1"].map(str::to_owned));
        assert_eq!(headers(cells, &merges), ["A1", "B1", "C1", "C2", "D2"]);
    }
    #[test]
    fn a_table_that_tells_no_header_is_read_from_its_cells() {
        // The header rows of a table defined without `header_rows`.
        let header_rows = |cells: Vec<Value>, merges: &[&str], table: Value| -> usize {
            let extraction =
                json!({"sheets":[{"name":"S","cells":cells,"merges":merges,"tables":[table]}]});
            let elements = element_values(&crate::extraction::sample(extraction)).unwrap();
            elements[0]["cells"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["role"] == "column_header")
                .map(|c| c["address"].as_str().unwrap()[1..].to_owned())
                .collect::<BTreeSet<_>>()
                .len()
        };
        let table = |range: &str| json!({"name":"table-1","range":range,"totals_rows":0});
        let grid = |rows: &[&[&str]]| -> Vec<Value> {
            let mut cells = vec![];
            for (r, row) in rows.iter().enumerate() {
                for (c, text) in row.iter().enumerate() {
                    if !text.is_empty() {
                        cells.push(cell(&format!("{}{}", ["A", "B", "C", "D"][c], r + 1), text));
                    }
                }
            }
            cells
        };
        // The first row of three columns or more, as a mark 必須 under its
        // heading; two columns are labels beside values.
        let fields = grid(&[
            &["項目", "型", "必須"],
            &["得意先", "CHAR(5)", "必須"],
            &["数量", "NUMBER(7)", "必須"],
        ]);
        assert_eq!(header_rows(fields, &[], table("A1:C3")), 1);
        let pairs = grid(&[&["項目", "内容"], &["幅", "10"], &["高さ", "20"]]);
        assert_eq!(header_rows(pairs, &[], table("A1:B3")), 0);
        // Categories merged down from the first row: every row is a record.
        let (cells, merges) = categories(1, 3, &|row| cell("", &format!("備考{row}")));
        let merges: Vec<&str> = merges.iter().map(String::as_str).collect();
        assert_eq!(header_rows(cells.clone(), &merges, table("A1:C6")), 0);
        // The source may still tell that the first row is a header.
        let mut stated = table("A1:C6");
        stated["header_rows"] = json!(1);
        assert_eq!(header_rows(cells, &merges, stated), 1);
        // A number over numbers is a record; years counting on are headings,
        // and so is any row with a text over numbers.
        let records = grid(&[
            &["りんご", "120", "青森"],
            &["みかん", "80", "愛媛"],
            &["ぶどう", "300", "山梨"],
        ]);
        assert_eq!(header_rows(records, &[], table("A1:C3")), 0);
        let years = grid(&[
            &["項目", "2023", "2024"],
            &["売上", "1,200", "1,350"],
            &["利益", "90", "110"],
        ]);
        assert_eq!(header_rows(years, &[], table("A1:C3")), 1);
        // The months of a year that begins in April count on past December.
        let months = grid(&[
            &["部門", "11月", "12月", "1月"],
            &["営業部", "120", "80", "95"],
            &["開発部", "300", "210", "180"],
        ]);
        assert_eq!(header_rows(months, &[], table("A1:D3")), 1);
        // Numbers in no order are a record still.
        let amounts = grid(&[
            &["りんご", "120", "80", "300"],
            &["みかん", "80", "95", "20"],
            &["ぶどう", "300", "210", "180"],
        ]);
        assert_eq!(header_rows(amounts, &[], table("A1:D3")), 0);
        let mixed = grid(&[
            &["品名", "2024", "単価"],
            &["りんご", "120", "30円"],
            &["みかん", "80", "20円"],
        ]);
        assert_eq!(header_rows(mixed, &[], table("A1:C3")), 1);
        // The two rows of a form: a date over one number and a number over
        // a code are values beside their labels, as a number over words is.
        let dated = grid(&[
            &["承認者", "加藤 真理", "作成日", "2026/01/17"],
            &["件名", "月次報告書", "版数", "1.7"],
        ]);
        assert_eq!(header_rows(dated, &[], table("A1:D2")), 0);
        let coded = grid(&[
            &["作成者", "加藤 真理", "版数", "2.0"],
            &["件名", "基本設計書", "文書番号", "DOC-1864"],
        ]);
        assert_eq!(header_rows(coded, &[], table("A1:D2")), 0);
        // Years over one record count on, and head it.
        let record = grid(&[&["項目", "2023", "2024"], &["売上", "1,200", "1,350"]]);
        assert_eq!(header_rows(record, &[], table("A1:C2")), 1);
        // A heading merged across its subheadings takes their row.
        let layered = grid(&[
            &["分類", "売上", "", "備考"],
            &["", "国内", "海外", ""],
            &["果物", "10", "20", "a"],
            &["野菜", "30", "40", "b"],
        ]);
        assert_eq!(
            header_rows(layered, &["A1:A2", "B1:C1", "D1:D2"], table("A1:D4")),
            2
        );
        // Second lines written under headings without merging across: a
        // note of the unit, and a text over numbers where the other
        // headings are merged down.
        let unit = grid(&[
            &["品名", "売上", "利益"],
            &["", "(千円)", "（千円）"],
            &["りんご", "120", "30"],
            &["みかん", "80", "20"],
        ]);
        assert_eq!(header_rows(unit, &["A1:A2"], table("A1:C4")), 2);
        let second = grid(&[
            &["品名", "産地", "単価", "備考"],
            &["", "", "税込", ""],
            &["りんご", "青森", "120", "a"],
            &["みかん", "愛媛", "80", "b"],
        ]);
        assert_eq!(
            header_rows(second, &["A1:A2", "B1:B2", "D1:D2"], table("A1:D4")),
            2
        );
        // A first row of the source over two rows of the sheet, as a Word
        // cell of two paragraphs, is one row.
        let tall = grid(&[
            &["項目", "単価", "備考"],
            &["", "(円)", ""],
            &["りんご", "120", "a"],
            &["みかん", "80", "b"],
        ]);
        let mut heights = table("A1:C4");
        heights["row_heights"] = json!([2, 1, 1]);
        assert_eq!(header_rows(tall, &["A1:A2", "C1:C2"], heights), 2);
    }
    #[test]
    fn a_cell_a_merge_hides_joins_no_table() {
        // Group-A merged over three records, with a calculation kept in A2
        // under the merge: Excel shows only Group-A.
        let mut cells = vec![cell("A1", "Group-A")];
        for row in 1..=3 {
            cells.push(cell(&format!("B{row}"), &format!("Detail-{row}")));
            cells.push(cell(
                &format!("C{row}"),
                if row == 3 { "Yes" } else { "No" },
            ));
        }
        let shown = element_values(&crate::extraction::sample(
            json!({"sheets":[{"name":"S","cells":cells.clone(),"merges":["A1:A3"]}]}),
        ))
        .unwrap();
        cells.push(json!({"address":"A2","formula":"MAX(C1:C3)","value":0}));
        let found = element_values(&crate::extraction::sample(
            json!({"sheets":[{"name":"S","cells":cells,"merges":["A1:A3"]}]}),
        ))
        .unwrap();
        let tables = |elements: &[Value]| -> Vec<Value> {
            elements
                .iter()
                .filter(|e| e["kind"] == "table")
                .cloned()
                .collect()
        };
        assert_eq!(tables(&found), tables(&shown), "{found:?}");
        let apart: Vec<_> = found
            .iter()
            .filter(|e| e["kind"] == "text")
            .flat_map(|e| e["cells"].as_array().unwrap().clone())
            .collect();
        assert_eq!(apart.len(), 1, "{found:?}");
        assert_eq!(apart[0]["address"], "A2");
        assert_eq!(apart[0]["role"], "unassigned");
    }
    #[test]
    fn the_heading_over_a_cell_is_the_one_a_scan_finds() {
        // Headings over B, D to F and G, none over C; records of one to
        // three columns from each column.
        fn over(c: crate::extraction::Cell<'_>, width: u32) -> Cell<'_> {
            let (left, top) = coordinate(c.address()).unwrap();
            Cell {
                source: c,
                style: &Value::Null,
                left,
                top,
                right: left + width - 1,
                bottom: top,
            }
        }
        let columns = ["A", "B", "C", "D", "E", "F", "G", "H"];
        let mut values = vec![cell("B1", "x"), cell("D1", "x"), cell("G1", "x")];
        values.extend(columns.map(|column| cell(&format!("{column}2"), "y")));
        let extraction = crate::extraction::sample(json!({"sheets":[{"name":"S","cells":values}]}));
        let sources: Vec<_> = extraction.sheets[0].cells.iter().collect();
        let headings: Vec<_> = sources[..3]
            .iter()
            .zip([1, 3, 1])
            .map(|(c, width)| over(*c, width))
            .collect();
        let headings: Vec<_> = headings.iter().collect();
        let mut found = 0;
        for source in &sources[3..] {
            for width in 1..=3 {
                let c = over(*source, width);
                let scan = headings
                    .iter()
                    .position(|h| h.left <= c.left && c.right <= h.right);
                assert_eq!(heading_over(&headings, &c), scan, "{:?}", c.span());
                found += usize::from(scan.is_some());
            }
        }
        assert_eq!(found, 8);
    }
    #[test]
    fn a_plain_heading_row_of_a_wide_table_needs_numbers_under_one_heading() {
        // 60 columns of texts: a heading row only where one column, the last,
        // holds numbers, and none where a record stands under no heading.
        let at =
            |column: u32, row: u32| format!("{}{row}", crate::excel::column_name(column).unwrap());
        let table = |numbers: bool, headless: bool| {
            let mut cells = vec![];
            for column in 1..=60 {
                if !(headless && column == 30) {
                    cells.push(cell(&at(column, 1), &format!("項目{column}")));
                }
            }
            for row in 2..=4 {
                for column in 1..=60 {
                    cells.push(if numbers && column == 60 {
                        number(&at(column, row), row)
                    } else {
                        cell(&at(column, row), &format!("値{row}の{column}"))
                    });
                }
            }
            roles(cells)
        };
        let headers = |found: &BTreeMap<String, String>| {
            found.values().filter(|r| *r == "column_header").count()
        };
        assert_eq!(headers(&table(true, false)), 60);
        assert_eq!(headers(&table(false, false)), 0);
        assert_eq!(headers(&table(true, true)), 0);
    }
    #[test]
    fn bands_under_a_header_written_again_are_one_table_however_many() {
        // Each band: a row of headings, two records, an empty row. Marked
        // headings go on through every band; plain ones, read as headings by
        // the numbers under them alone, only through one more.
        let sheet = |bands: u32, marked: bool| {
            let mut cells = vec![];
            for band in 0..bands {
                let top = band * 4 + 1;
                for (column, text) in [("A", "名称"), ("B", "区分"), ("C", "値")] {
                    let mut heading = cell(&format!("{column}{top}"), text);
                    heading["style"]["fill"] = json!(u32::from(marked) * 2);
                    cells.push(heading);
                }
                for row in top + 1..=top + 2 {
                    cells.push(cell(&format!("A{row}"), &format!("名{row}")));
                    cells.push(cell(&format!("B{row}"), &format!("区{row}")));
                    cells.push(number(&format!("C{row}"), row));
                }
            }
            json!({"sheets":[{"name":"S","cells":cells,"merges":[]}]})
        };
        let tables = |bands, marked| {
            element_values(&crate::extraction::sample(sheet(bands, marked)))
                .unwrap()
                .into_iter()
                .filter(|e| e["kind"] == "table")
                .collect::<Vec<_>>()
        };
        let marked = tables(6, true);
        assert_eq!(marked.len(), 1, "{marked:?}");
        // A record links to the headings written last above it, and to no
        // copy of them further up.
        let cells = marked[0]["cells"].as_array().unwrap();
        let value = cells.iter().find(|c| c["address"] == "C22").unwrap();
        assert_eq!(value["headers"], json!(["s1-C21", "s1-A22"]), "{value}");
        assert_eq!(tables(6, false).len(), 3);
    }
    #[test]
    fn rows_and_covering_cells_are_those_a_scan_finds() {
        let values: Vec<_> = (1..=12)
            .flat_map(|row| ["A", "B", "C"].map(|column| cell(&format!("{column}{row}"), "x")))
            .collect();
        // B2 is merged down to B5 and C7 to C12; A and the rest are single.
        fn extent(c: crate::extraction::Cell<'_>) -> Cell<'_> {
            let (left, top) = coordinate(c.address()).unwrap();
            let bottom = match c.address() {
                "B2" => 5,
                "C7" => 12,
                _ => top,
            };
            Cell {
                source: c,
                style: &Value::Null,
                left,
                top,
                right: left,
                bottom,
            }
        }
        let extraction = crate::extraction::sample(json!({"sheets":[{"name":"S","cells":values}]}));
        let cells: Vec<_> = extraction.sheets[0].cells.iter().map(extent).collect();
        let group: Vec<_> = cells.iter().collect();
        let tall = height(&group);
        assert_eq!(tall, 5);
        let at = |found: Vec<&Cell<'_>>| -> Vec<(u32, u32)> {
            found.iter().map(|c| (c.left, c.top)).collect()
        };
        for y in 0..=13 {
            let scan: Vec<_> = group.iter().copied().filter(|c| c.top == y).collect();
            assert_eq!(at(row(&group, y)), at(scan), "row {y}");
            let scan: Vec<_> = group
                .iter()
                .copied()
                .filter(|c| c.top <= y && c.bottom >= y)
                .collect();
            assert_eq!(at(covering(&group, tall, y).collect()), at(scan), "row {y}");
        }
    }
    #[test]
    fn boxes_found_by_row_are_those_a_scan_finds() {
        // Single fields and merged ones over several columns or rows.
        let mut seed = 3u64;
        let mut next = |bound: u32| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % u64::from(bound)) as u32 + 1
        };
        let all: Vec<Extent> = (0..300)
            .map(|_| {
                let (left, top) = (next(12), next(30));
                let (width, height) = if next(3) == 1 {
                    (next(4) - 1, next(3) - 1)
                } else {
                    (0, 0)
                };
                (left, top, left + width, top + height)
            })
            .collect();
        let boxes = Boxes::new(all.clone());
        for row in 0..=32 {
            for left in 1..=12 {
                for right in left..=14 {
                    let scan = all
                        .iter()
                        .copied()
                        .find(|&(l, t, r, _)| t == row && l >= left && r <= right);
                    assert_eq!(boxes.starting(row, left, right), scan);
                }
            }
        }
        for (left, top, right, bottom) in [(1, 1, 14, 31), (3, 5, 9, 12), (2, 10, 5, 10)] {
            for seam in left..right {
                let scan = all.iter().any(|&(l, t, r, b)| {
                    l <= seam && r > seam && l >= left && r <= right && t >= top && b <= bottom
                });
                let found = boxes
                    .wide_within((left, top, right, bottom))
                    .any(|(l, _, r, _)| l <= seam && r > seam);
                assert_eq!(found, scan, "seam {seam}");
            }
        }
    }

    #[test]
    fn columns_joined_in_one_pass_are_those_joined_one_at_a_time() {
        // The first two groups that join, looked for anew after each.
        fn first(cells: &[Cell<'_>], groups: &[Group]) -> Option<(usize, usize)> {
            let filled = |i: &usize| !groups[*i].is_empty();
            for a in (0..groups.len()).filter(filled) {
                let (left, top, right, bottom) = bounds(cells, &groups[a]);
                if groups[a].iter().all(|&i| cells[i].left == left) {
                    continue;
                }
                for b in (0..groups.len()).filter(filled) {
                    let (l, t, _, u) = bounds(cells, &groups[b]);
                    let own = || groups[b].iter().map(|&i| &cells[i]);
                    let labelled =
                        own().any(|c| c.left == l && c.top > t && c.string() && c.nonempty());
                    if (l, t, u) == (right + 2, top, bottom)
                        && (own().all(|c| c.left == l) || !labelled)
                    {
                        return Some((a, b));
                    }
                }
            }
            None
        }
        let mut seed = 5u64;
        let mut next = |bound: u32| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % u64::from(bound)) as u32
        };
        let (mut joins, mut chained) = (0, 0);
        for _ in 0..400 {
            // Bands of groups side by side, a column or two apart, some
            // of them shorter or labelled, gathered in no order.
            let mut values = vec![];
            let mut groups: Vec<Group> = vec![];
            for band in 0..3 {
                let mut left = 0;
                for _ in 0..6 {
                    let (width, height) = (next(3), 2 + next(5) / 4);
                    let labelled = next(3) == 0;
                    let mut group = vec![];
                    for y in 0..=height {
                        for x in 0..=width {
                            let column = char::from(b'A' + (left + x) as u8);
                            let address = format!("{column}{}", band * 6 + y + 1);
                            group.push(values.len());
                            values.push(if y == 0 || (labelled && x == 0) {
                                cell(&address, "x")
                            } else {
                                number(&address, y)
                            });
                        }
                    }
                    groups.push(group);
                    left += width + 2 + next(5) / 4;
                    if left > 22 {
                        break;
                    }
                }
            }
            for i in (1..groups.len()).rev() {
                groups.swap(i, next(i as u32 + 1) as usize);
            }
            let extraction =
                crate::extraction::sample(json!({"sheets":[{"name":"S","cells":values}]}));
            let cells: Vec<_> = extraction.sheets[0]
                .cells
                .iter()
                .map(|c| {
                    let (left, top) = coordinate(c.address()).unwrap();
                    Cell {
                        source: c,
                        style: &Value::Null,
                        left,
                        top,
                        right: left,
                        bottom: top,
                    }
                })
                .collect();
            let mut scan = groups.clone();
            let mut into = BTreeSet::new();
            while let Some((a, b)) = first(&cells, &scan) {
                let moved = std::mem::take(&mut scan[b]);
                scan[a].extend(moved);
                joins += 1;
                chained += usize::from(!into.insert(a));
            }
            join_columns(&cells, &mut groups);
            assert_eq!(groups, scan);
        }
        assert!(
            joins > 400 && chained > 50,
            "{joins} joins, {chained} chained"
        );
    }

    #[test]
    fn a_column_edge_two_tables_part_at_is_never_passed_over() {
        // Two blocks of cells side by side, each with a heading row and
        // labels marked or not, merged cells, gaps, other first and last
        // rows and empty boxes under them. Reading both sides of every edge
        // tells where two tables part.
        let mut seed = 11u64;
        let mut one_in = |n: u32| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33).is_multiple_of(u64::from(n))
        };
        let styles = [
            json!({}),
            json!({"bold":true}),
            json!({"fill":1}),
            json!({"fill":2}),
        ];
        let (mut parted, mut passed, mut read, mut deep_passed) = (0, 0, 0, 0);
        let (mut told_sides, mut told_none, mut stood) = (0, 0, 0);
        for _ in 0..8000 {
            // Left, top, right, bottom, style and value of each cell.
            let mut drawn: Vec<(Extent, usize, Value)> = vec![];
            let mut fields: Vec<Extent> = vec![];
            let mut left = 1;
            for _ in 0..2 {
                let columns = if one_in(3) { 2 } else { 4 };
                let top = if one_in(4) { 2 } else { 1 };
                let last = if one_in(4) { 5 } else { 6 };
                let deep = one_in(2);
                let merged_down = one_in(2);
                let labelled = one_in(3);
                let heading = if one_in(6) {
                    0
                } else {
                    1 + usize::from(one_in(2))
                };
                for x in left..left + columns {
                    let mut y = top;
                    while y <= last {
                        let head = y == top || (deep && y == top + 1);
                        let mut style = if head { heading } else { 0 };
                        if labelled && x == left && !head {
                            style = 1;
                        }
                        if one_in(25) {
                            style = 3;
                        }
                        let merged = u32::from(
                            y < last
                                && if head {
                                    deep && merged_down && y == top && !one_in(3)
                                } else {
                                    x == left && one_in(6)
                                },
                        );
                        let value = if one_in(12) {
                            Value::Null
                        } else if x > left && !head && one_in(2) {
                            json!(y)
                        } else {
                            json!(format!("v{x}{y}"))
                        };
                        drawn.push(((x, y, x, y + merged), style, value));
                        y += merged + 1;
                    }
                    if one_in(12) {
                        fields.push((x, last + 1, x, last + 1));
                    }
                }
                left += columns + u32::from(one_in(8));
            }
            drawn.sort_by_key(|((left, top, ..), ..)| (*top, *left));
            let values: Vec<Value> = drawn
                .iter()
                .map(|((x, y, ..), _, value)| {
                    let column = crate::excel::column_name(*x).unwrap();
                    let kind = if value.is_number() {
                        "number"
                    } else {
                        "string"
                    };
                    json!({"address":format!("{column}{y}"),"value":value,"type":kind,
                        "formula":null,"style":{}})
                })
                .collect();
            let extraction =
                crate::extraction::sample(json!({"sheets":[{"name":"S","cells":values}]}));
            let cells: Vec<Cell<'_>> = extraction.sheets[0]
                .cells
                .iter()
                .zip(&drawn)
                .map(|(source, ((left, top, right, bottom), style, _))| Cell {
                    source,
                    style: &styles[*style],
                    left: *left,
                    top: *top,
                    right: *right,
                    bottom: *bottom,
                })
                .collect();
            let boxes = Boxes::new(fields);
            let group: Group = (0..cells.len()).collect();
            let extent = bounds(&cells, &group);
            let outlines = Outlines::of(&cells, &boxes, &group);
            for seam in extent.0..extent.2 {
                let after = (seam + 1..=extent.2)
                    .map(|x| outlines.columns[outlines.at(x)])
                    .fold(None, joined);
                let (a, b): (Group, Group) = group.iter().partition(|i| cells[**i].right <= seam);
                let read_left = side(&cells, &boxes, &a).unwrap();
                // What is told of the left side is what reading it finds.
                if let Some(told) = outlines.told(seam) {
                    let all = |s: &Side| {
                        (
                            (s.left, s.top, s.right, s.bottom),
                            (s.header_end, s.merged_down, s.merged.clone()),
                        )
                    };
                    assert_eq!(
                        told.as_ref().map(all),
                        read_left.as_ref().map(all),
                        "seam {seam} of {drawn:?}"
                    );
                    *(if told.is_some() {
                        &mut told_sides
                    } else {
                        &mut told_none
                    }) += 1;
                }
                // Where they stand, reading the left side alone tells the same.
                if outlines.stand(seam) {
                    let (mut alone, mut off) = (a.clone(), vec![]);
                    strip(&cells, &boxes, &mut alone, &mut off);
                    assert_eq!((&alone, off.len()), (&a, 0), "seam {seam} of {drawn:?}");
                    let again = Leading::of(&cells, &a, bounds(&cells, &a).1);
                    assert_eq!(
                        (again.first, again.last),
                        (outlines.rows.first, outlines.rows.last)
                    );
                    stood += 1;
                }
                let two = read_left
                    .zip(side(&cells, &boxes, &b).unwrap())
                    .is_some_and(|(a, b)| apart(&a, &b, &boxes));
                let open = outlines.may_part(seam, after.as_ref());
                assert!(open || !two, "seam {seam} of {drawn:?}");
                parted += usize::from(two);
                passed += usize::from(!open);
                read += usize::from(open && !two);
                // Passed over by a header of two rows on both sides.
                let deep = |side: Option<Outline>| {
                    side.is_some_and(|side| side.leading_header(&outlines.rows))
                };
                deep_passed += usize::from(
                    !open
                        && outlines.rows.last > outlines.rows.first
                        && deep(outlines.upto[outlines.at(seam)])
                        && deep(after),
                );
            }
        }
        // Each happens often enough to tell something.
        assert!(
            parted > 200 && passed > 2000 && read > 200 && deep_passed > 100,
            "{parted} {passed} {read} {deep_passed}"
        );
        assert!(
            told_sides > 200 && told_none > 200 && stood > 2000,
            "{told_sides} {told_none} {stood}"
        );
    }

    /// The end of a tree is the one that trying every pair of headings finds.
    #[test]
    fn a_tree_across_columns_ends_where_trying_every_end_finds() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut below = |n: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % u64::from(n)) as u32
        };
        let style = json!({});
        let (mut found, mut short, mut none) = (0, 0, 0);
        for _ in 0..20000 {
            // Left, right, bottom and value of the names of each record; the
            // headings stand on the first row.
            let width = 3 + below(4);
            let mut drawn: Vec<(Extent, Value)> = vec![];
            let mut x = 1;
            while x <= width {
                let right = if below(8) == 0 { width.min(x + 1) } else { x };
                drawn.push(((x, 1, right, 1), json!("h")));
                x = right + 1;
            }
            let headings = drawn.len();
            for y in 2..=2 + below(3) {
                let mut x = 1 + below(3);
                while x <= width {
                    let right = match below(4) {
                        0 => width,
                        1 => width.min(x + 1),
                        _ => x,
                    };
                    let value = if below(12) == 0 {
                        json!(y)
                    } else {
                        json!("name")
                    };
                    drawn.push(((x, y, right, y + u32::from(below(5) == 0)), value));
                    x = right + 1 + below(7);
                }
            }
            let values: Vec<Value> = drawn
                .iter()
                .map(|((x, y, ..), value)| {
                    let column = crate::excel::column_name(*x).unwrap();
                    let kind = if value.is_number() {
                        "number"
                    } else {
                        "string"
                    };
                    json!({"address":format!("{column}{y}"),"value":value,"type":kind,
                        "formula":null,"style":{}})
                })
                .collect();
            let extraction =
                crate::extraction::sample(json!({"sheets":[{"name":"S","cells":values}]}));
            let cells: Vec<Cell<'_>> = extraction.sheets[0]
                .cells
                .iter()
                .zip(&drawn)
                .map(|(source, ((left, top, right, bottom), _))| Cell {
                    source,
                    style: &style,
                    left: *left,
                    top: *top,
                    right: *right,
                    bottom: *bottom,
                })
                .collect();
            let heads: Vec<_> = cells[..headings].iter().collect();
            let mut starts: BTreeMap<u32, Vec<&Cell<'_>>> = BTreeMap::new();
            for c in &cells[headings..] {
                starts.entry(c.top).or_default().push(c);
            }
            let holds = |left: u32, right: u32| {
                let mut lefts = BTreeSet::new();
                starts.values().all(|line| {
                    let names: Vec<_> = line
                        .iter()
                        .filter(|c| c.left >= left && c.right <= right)
                        .collect();
                    let [c] = names.as_slice() else {
                        return false;
                    };
                    lefts.insert(c.left);
                    c.string()
                        && !number_like(c)
                        && (c.right == right || c.left == c.right || c.bottom > c.top)
                }) && lefts.len() >= 2
            };
            for start in 0..headings {
                let tried = (start + 1..headings)
                    .rev()
                    .find(|&end| holds(heads[start].left, heads[end].right));
                let told = tree_end(&starts, &heads[start..]).map(|end| start + end);
                assert_eq!(told, tried, "from {start} of {drawn:?}");
                match told {
                    Some(end) if end + 1 < headings => short += 1,
                    Some(_) => found += 1,
                    None => none += 1,
                }
            }
        }
        assert!(
            found > 500 && short > 500 && none > 5000,
            "{found} {short} {none}"
        );
    }

    #[test]
    fn records_under_a_repeated_header_link_to_its_last_repeat() {
        let head = |address: &str, value: &str| json!({"address":address,"value":value,"type":"string","formula":null,"style":{"bold":true,"fill":1,"border":1}});
        let record = |address: &str, value: &str| json!({"address":address,"value":value,"type":"string","formula":null,"style":{"bold":false,"fill":0,"border":1}});
        let mut cells = vec![];
        for row in 1..=8 {
            if [1, 4, 7].contains(&row) {
                cells.extend([
                    head(&format!("A{row}"), "ID"),
                    head(&format!("B{row}"), "名前"),
                    head(&format!("C{row}"), "種別"),
                ]);
            } else {
                cells.extend([
                    record(&format!("A{row}"), &format!("K-{row:02}")),
                    record(&format!("B{row}"), &format!("名前{row}")),
                    record(&format!("C{row}"), &format!("種別{row}")),
                ]);
            }
        }
        let extraction = json!({"sheets":[{"name":"S","merges":[],"cells":cells}]});
        let result = element_values(&crate::extraction::sample(extraction.clone())).unwrap();
        let table = result.iter().find(|e| e["kind"] == "table").unwrap();
        let headers = |address: &str| -> Vec<String> {
            let found = table["cells"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["address"] == address)
                .unwrap();
            found["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| h.as_str().unwrap().to_owned())
                .filter(|h| h.starts_with("s1-C"))
                .collect()
        };
        assert_eq!(headers("C2"), ["s1-C1"]);
        assert_eq!(headers("C5"), ["s1-C4"]);
        assert_eq!(headers("C8"), ["s1-C7"]);
    }
    #[test]
    fn explicit_table_takes_precedence_and_honors_no_header() {
        let extraction = json!({"sheets":[{"name":"S","merges":[],"tables":[{"range":"B2:C3","header_rows":1}],
            "cells":[cell("A2","outside"),cell("B2","Key"),cell("C2","Value"),cell("B3","x"),cell("C3","y")]}]});
        let result = element_values(&crate::extraction::sample(extraction.clone())).unwrap();
        let table = result.iter().find(|e| e["kind"] == "table").unwrap();
        assert_eq!(table["cells"].as_array().unwrap().len(), 4);
        let data = table["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["address"] == "C3")
            .unwrap();
        assert!(
            data["headers"]
                .as_array()
                .unwrap()
                .contains(&json!("s1-C2"))
        );
        let mut no_header = extraction.clone();
        no_header["sheets"][0]["tables"][0]["header_rows"] = json!(0);
        let result = element_values(&crate::extraction::sample(no_header.clone())).unwrap();
        assert!(
            result
                .iter()
                .flat_map(|e| e["cells"].as_array().unwrap())
                .all(|c| c["role"] != "column_header")
        );
    }
    #[test]
    fn explicit_tables_select_sparse_columns_and_reject_overlaps() {
        let mut extraction = json!({"sheets":[{"name":"S","merges":[],
            "tables":[{"range":"D2:E5","header_rows":0},{"range":"A2:B5","header_rows":0}],
            "cells":[cell("E5","e"),cell("A2","a"),cell("D2","d"),cell("B5","b")]}]});
        let result = element_values(&crate::extraction::sample(extraction.clone())).unwrap();
        let addresses = |table: &Value| {
            table["cells"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["address"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(addresses(&result[0]), ["A2", "B5"]);
        assert_eq!(addresses(&result[1]), ["D2", "E5"]);
        extraction["sheets"][0]["tables"][1]["range"] = json!("A2:E5");
        assert!(
            element_values(&crate::extraction::sample(extraction.clone()))
                .unwrap_err()
                .to_string()
                .contains("overlapping")
        );
    }
    #[test]
    fn tables_are_numbered_and_named_among_the_elements_of_every_sheet() {
        let sheet = |name: &str| {
            json!({"name":name,"merges":[],
                "cells":[cell("A1","ID"),cell("B1","Detail"),cell("A2","1"),cell("B2","Key"),
                    cell("C2","Value"),cell("B3","k"),cell("C3","v")],
                "tables":[{"name":"outer","range":"A1:C3","header_rows":1},
                    {"name":"inner","range":"B2:C3","header_rows":1,"parent":"outer"}]})
        };
        let sheets: Vec<_> = ["S", "T", "U"].map(sheet).into();
        let elements =
            element_values(&crate::extraction::sample(json!({"sheets":sheets}))).unwrap();
        let ids: Vec<_> = elements
            .iter()
            .map(|e| (e["id"].as_str().unwrap(), e["parent"]["element"].as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("sheet-1-table-1", None),
                ("sheet-1-table-2", Some("sheet-1-table-1")),
                ("sheet-2-table-3", None),
                ("sheet-2-table-4", Some("sheet-2-table-3")),
                ("sheet-3-table-5", None),
                ("sheet-3-table-6", Some("sheet-3-table-5")),
            ]
        );
    }

    #[test]
    fn a_table_that_may_go_on_another_names_it_by_the_number_it_is_given() {
        let element = |kind: &str, id: Value, reason: &str| {
            let fields = json!({"id":id,"kind":kind,"sheet":"S","evidence":[],
                "reading":{"method":"parser","actor":"arp4","reason":reason}});
            Element::new(fields, vec![])
        };
        let numbered = SheetElements {
            elements: vec![
                element("table", Value::Null, "Read."),
                element("table", Value::Null, "Read. Or otherwise."),
                element("text", json!("sheet-2-text-1"), "Read."),
            ],
            nested: vec![],
            continuing: vec![(1, "Read.".len(), 0)],
        }
        .numbered(1, 4);
        let told: Vec<_> = numbered
            .iter()
            .map(|e| {
                (
                    e["id"].as_str().unwrap(),
                    e["reading"]["reason"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                ("sheet-2-table-5", "Read."),
                (
                    "sheet-2-table-6",
                    "Read. Possible continuation of sheet-2-table-5: matching leaf headers after one blank row; confirm whether these are one table or two. Or otherwise."
                ),
                ("sheet-2-text-1", "Read."),
            ]
        );
    }

    #[test]
    fn explicit_nested_tables_claim_their_cells_and_name_their_context() {
        let cells: Vec<_> = [
            ("A1", "Item"),
            ("B1", "Checks"),
            ("A2", "Code"),
            ("B2", "Kind"),
            ("C2", "Message"),
            ("B3", "Required"),
            ("C3", "E001"),
            ("A4", "Date"),
            ("B4", "none"),
        ]
        .into_iter()
        .map(|(address, value)| cell(address, value))
        .collect();
        let tables = json!([
            {"name":"outer","range":"A1:C4","header_rows":1},
            {"name":"inner","range":"B2:C3","header_rows":1,"parent":"outer"}
        ]);
        let mut extraction = json!({"sheets":[{"name":"S","merges":["A2:A3","B1:C1","B4:C4"],
            "tables":tables,"cells":cells}]});
        let result = element_values(&crate::extraction::sample(extraction.clone())).unwrap();
        let addresses = |table: &Value| -> Vec<String> {
            table["cells"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["address"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(addresses(&result[0]), ["A1", "B1", "A2", "A4", "B4"]);
        assert_eq!(addresses(&result[1]), ["B2", "C2", "B3", "C3"]);
        assert_eq!(
            result[1]["parent"],
            json!({"element":"sheet-1-table-1","context":["s1-B1","s1-A2"]})
        );
        extraction["sheets"][0]["tables"][0]["parent"] = json!("inner");
        assert!(
            element_values(&crate::extraction::sample(extraction.clone()))
                .unwrap_err()
                .to_string()
                .contains("cyclic")
        );
    }
    #[test]
    fn cells_link_column_headers_and_merged_row_headers_in_table_order() {
        let cells: Vec<_> = [
            ("A1", "Group"),
            ("B1", "Item"),
            ("C1", "Value"),
            ("A2", "G1"),
            ("B2", "x"),
            ("C2", "1"),
            ("B3", "y"),
            ("C3", "2"),
            ("A4", "G2"),
            ("B4", "z"),
            ("C4", "3"),
        ]
        .into_iter()
        .map(|(address, value)| cell(address, value))
        .collect();
        let extraction = json!({"sheets":[{"name":"S","merges":["A2:A3"],
            "tables":[{"range":"A1:C4","header_rows":1}],"cells":cells}]});
        let result = element_values(&crate::extraction::sample(extraction.clone())).unwrap();
        let headers = |address: &str| {
            result[0]["cells"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["address"] == address)
                .unwrap()["headers"]
                .clone()
        };
        // The items name the records of each group.
        assert_eq!(headers("C3"), json!(["s1-C1", "s1-A2", "s1-B3"]));
        assert_eq!(headers("B3"), json!(["s1-B1", "s1-A2"]));
        assert_eq!(headers("C4"), json!(["s1-C1", "s1-A4", "s1-B4"]));
        assert_eq!(headers("A4"), json!(["s1-A1"]));
        assert_eq!(headers("B1"), json!([]));
    }
    /// The cells of a sheet of an order list: `above`, then from row `top` a
    /// heading row, bold unless `plain_headings`, and two ruled records of
    /// three columns.
    fn order_list(above: &[(&str, &str)], top: u32, plain_headings: bool) -> Vec<Value> {
        let mut cells: Vec<_> = above.iter().map(|(a, v)| cell(a, v)).collect();
        for (n, record) in [
            ["品番", "品名", "数量"],
            ["P-1", "ねじ", "3"],
            ["P-2", "釘", "4"],
        ]
        .into_iter()
        .enumerate()
        {
            for (column, value) in ["A", "B", "C"].into_iter().zip(record) {
                let mut c = cell(&format!("{column}{}", top + n as u32), value);
                c["style"]["border"] = json!(u32::from(n > 0 || !plain_headings));
                c["style"]["bold"] = json!(n == 0 && !plain_headings);
                cells.push(c);
            }
        }
        cells
    }
    #[test]
    fn plain_lines_over_a_ruled_table_are_no_rows_of_it() {
        // One title line or several, of one cell or two, stay out of the
        // table: its headings are its first formatted row.
        for above in [
            &[("A1", "商品一覧")][..],
            &[("A1", "商品一覧"), ("A2", "2026年度版")],
            &[("A1", "商品一覧"), ("A2", "2026年度版"), ("A3", "社外秘")],
            &[
                ("A1", "商品一覧"),
                ("C1", "作成 山田"),
                ("A2", "2026年度版"),
            ],
        ] {
            let top = above.last().unwrap().0[1..].parse::<u32>().unwrap() + 1;
            let found = roles(order_list(above, top, false));
            for (address, _) in above {
                assert!(
                    !["column_header", "row_header", "data"].contains(&&*found[*address]),
                    "{found:?}"
                );
            }
            for column in ["A", "B", "C"] {
                assert_eq!(
                    found[&format!("{column}{top}")],
                    "column_header",
                    "{found:?}"
                );
            }
            assert_eq!(found[&format!("C{}", top + 1)], "data", "{found:?}");
        }
        // So do those over a title of one cell that is formatted, though it
        // has as many cells as they have.
        for style in ["border", "fill", "bold"] {
            let mut cells = order_list(&[("A1", "文書番号 1"), ("A2", "社外秘")], 4, false);
            let mut banner = cell("A3", "商品一覧");
            banner["style"][style] = if style == "bold" {
                json!(true)
            } else {
                json!(1)
            };
            cells.push(banner);
            let sheet = json!({"sheets":[{"name":"S","cells":cells,"merges":["A3:C3"]}]});
            let elements = element_values(&crate::extraction::sample(sheet)).unwrap();
            let table = elements.iter().find(|e| e["kind"] == "table").unwrap();
            for cell in table["cells"].as_array().unwrap() {
                assert!(
                    !["A1", "A2"].contains(&cell["address"].as_str().unwrap()),
                    "{elements:?}"
                );
            }
        }
        // A plain row directly over ruled records, one cell to a column,
        // belongs to them, under title lines as well.
        for above in [&[][..], &[("A1", "商品一覧"), ("A2", "2026年度版")]] {
            let top = above.len() as u32 + 1;
            let found = roles(order_list(above, top, true));
            for (address, _) in above {
                assert_eq!(
                    found[*address],
                    if *address == "A1" && above.len() > 1 {
                        "unassigned"
                    } else {
                        "text"
                    },
                    "{found:?}"
                );
            }
            assert_ne!(found[&format!("C{top}")], "text", "{found:?}");
            assert_ne!(found[&format!("C{top}")], "unassigned", "{found:?}");
            // So it does where the first record leaves a ruled field empty.
            let mut cells = order_list(above, top, true);
            for c in cells.iter_mut().filter(|c| c["value"] != "") {
                if c["address"] == format!("B{}", top + 1) {
                    c["value"] = json!("");
                } else if c["address"] == format!("C{}", top + 1) {
                    *c = number(&format!("C{}", top + 1), 3);
                    c["style"]["border"] = json!(1);
                } else if c["address"] == format!("C{}", top + 2) {
                    *c = number(&format!("C{}", top + 2), 4);
                    c["style"]["border"] = json!(1);
                }
            }
            let found = roles(cells);
            for column in ["A", "B", "C"] {
                assert_eq!(
                    found[&format!("{column}{top}")],
                    "column_header",
                    "{found:?}"
                );
            }
        }
    }
    #[test]
    fn a_formula_without_its_result_is_a_value_of_its_table() {
        // A department merged down over its lines, and a total row, as written
        // by a program that does not calculate.
        let ruled = |mut c: Value| {
            c["style"]["border"] = json!(1);
            c
        };
        let sheet = |result: Value| {
            let mut cells = vec![];
            for (row, record) in [
                (1, ["部署", "品名", "金額"]),
                (2, ["営業", "ねじ", ""]),
                (3, ["", "釘", ""]),
                (4, ["開発", "板", ""]),
                (5, ["", "棒", ""]),
                (6, ["合計", "", ""]),
            ] {
                for (column, value) in ["A", "B", "C"].into_iter().zip(record) {
                    let mut c = cell(&format!("{column}{row}"), value);
                    if row == 1 {
                        c["style"]["fill"] = json!(2);
                    } else if column == "C" {
                        c = number(&format!("C{row}"), row * 10);
                    }
                    cells.push(ruled(c));
                }
            }
            let total = cells.last_mut().unwrap();
            total["formula"] = json!("SUM(C2:C5)");
            total["value"] = result;
            let extraction =
                json!({"sheets":[{"name":"S","cells":cells,"merges":["A2:A3","A4:A5","A6:B6"]}]});
            element_values(&crate::extraction::sample(extraction)).unwrap()
        };
        let uncalculated = sheet(Value::Null);
        assert_eq!(uncalculated, sheet(json!(140)));
        let total = uncalculated[0]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["address"] == "C6")
            .unwrap();
        assert_eq!(total["role"], "data");
        assert_eq!(total["headers"], json!(["s1-C1", "s1-A6"]));
    }
    #[test]
    fn diagonal_tables_stay_separate_and_notes_remain_unassigned() {
        let mut cells = vec![];
        for address in ["A1", "B1", "A2", "B2", "C3", "D3", "C4", "D4", "J10"] {
            cells.push(cell(address, "text"));
        }
        let result = element_values(&crate::extraction::sample(
            json!({"sheets":[{"name":"S","merges":[],"cells":cells}]}),
        ))
        .unwrap();
        assert_eq!(result.iter().filter(|e| e["kind"] == "table").count(), 2);
        let note = result.iter().find(|e| e["kind"] == "text").unwrap();
        assert_eq!(note["cells"][0]["address"], "J10");
        assert_eq!(note["cells"][0]["role"], "unassigned");
    }
}
