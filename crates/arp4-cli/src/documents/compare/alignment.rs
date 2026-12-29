//! Which rows and columns of two versions of a sheet are the same ones.
//!
//! The versions tell nothing of the edits between them, so the rows pair by
//! what they hold. A value found in one row says far more than one that every
//! third row holds: the values count by how rare they are, as words do in a
//! search. The pairs chosen are those most alike in total that keep the order
//! of the rows; a row that has left the order is then looked for among those
//! added. Numbers that only count the rows (`No`) name a place, not a row, and
//! hardly count, unless the rows kept the numbers they had.
use super::super::{BTreeMap, HashMap};
use crate::document_structure::align::{self, align};

/// A row or column of the two versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Line {
    Kept(usize, usize),
    /// Put elsewhere among the others.
    Moved(usize, usize),
    Removed(usize),
    Added(usize),
}

/// How two versions correspond.
#[derive(Default)]
pub(super) struct Alignment {
    /// The rows, by their places, in the order of the later version.
    pub rows: Vec<Line>,
    /// The column of the later version each of the earlier one is, on a
    /// sheet whose columns run through its rows.
    pub columns: Option<BTreeMap<u32, u32>>,
    /// The columns, by their numbers, not in the other version.
    pub removed: Vec<u32>,
    pub added: Vec<u32>,
    /// The columns of `columns` put elsewhere among the others.
    pub moved: Vec<(u32, u32)>,
    /// The columns of `columns`, by their numbers in the later version, that
    /// number the rows in both.
    pub numbered: Vec<u32>,
}

impl Alignment {
    /// Where the column `was` of the earlier version is in the later one: one
    /// neither kept nor removed, as of a single value, is as far from the last
    /// kept before it as it was, less those removed between them, or from the
    /// first kept when it was before all. None where the columns do not run
    /// through the rows.
    pub fn later_column(&self, was: u32) -> Option<u32> {
        let columns = self.columns.as_ref()?;
        // The columns removed are in their order.
        let removed = |before: u32| self.removed.partition_point(|at| *at < before) as u32;
        if let Some((&from, &to)) = columns.range(..=was).next_back() {
            return Some(to + (was - from) - (removed(was) - removed(from)));
        }
        let (from, to) = columns.first_key_value().map_or((0, 0), |(a, b)| (*a, *b));
        if from == 0 {
            return Some(was - removed(was));
        }
        to.checked_sub((from - was) - (removed(from) - removed(was)))
            .filter(|column| *column > 0)
    }
}

/// The least likeness of two rows, of 0 to 1, for them to be one.
const ALIKE: f32 = 0.35;
/// The likeness a pair of rows must exceed to be worth its place.
const WORTH: f32 = 0.2;
/// The least likeness of a row removed and one added for it to have moved.
const MOVED: f32 = 0.6;
/// The least likeness of two columns by the values they hold.
const COLUMN: f32 = 0.2;
/// The least likeness of two columns by what the same rows hold in them: half
/// the values, or the same heading.
const COLUMN_IN_PLACE: f32 = 0.5;
/// The least likeness of a column removed and one added for it to have moved.
const COLUMN_MOVED: f32 = 0.6;
/// How much a number that counts the rows counts for beside other values.
const NUMBERING: f32 = 0.1;
/// The least share of the rows with the numbers they had for those to name
/// the rows.
const NAMED: f32 = 0.95;
/// The least length of texts compared letter by letter.
const LONG: usize = 4;
/// The least share of the letters two unlike texts have in common.
const REWORDED: f32 = 0.4;
/// The most rows of one version times those of the other compared each with
/// each.
const MAX_COMPARED: usize = 1_000_000;
/// The most compared so at once where some rows are equal to one alone.
const MAX_AT_ONCE: usize = 40_000;

/// The least changes of a sheet for its tables to be looked at apart.
const APART: usize = 8;
/// The most places a sheet is tried to be parted at.
const MAX_PARTED: usize = 8;

/// The most columns of one version times those of the other compared each with
/// each.
const MAX_COLUMNS: usize = 1_000_000;

/// The cells of a row: its columns with their values.
pub(super) type Cells = Vec<(u32, String)>;

/// The values of both versions, each told by a number from 1.
#[derive(Default)]
struct Values {
    ids: HashMap<String, u32>,
    /// Whether each is a text.
    texts: Vec<bool>,
    /// The pairs of neighbouring letters of each long text, sorted.
    letters: Vec<Vec<u64>>,
}

impl Values {
    fn id(&mut self, value: &str) -> u32 {
        if let Some(id) = self.ids.get(value) {
            return *id;
        }
        let text = value.trim_matches('"');
        let letters: Vec<char> = if value.starts_with('"') {
            text.chars().collect()
        } else {
            vec![]
        };
        let mut pairs: Vec<u64> = if letters.len() < LONG {
            vec![]
        } else {
            letters
                .windows(2)
                .map(|pair| (u64::from(pair[0]) << 32) | u64::from(pair[1]))
                .collect()
        };
        pairs.sort_unstable();
        self.letters.push(pairs);
        self.texts.push(value.starts_with('"'));
        let id = self.letters.len() as u32;
        self.ids.insert(value.to_owned(), id);
        id
    }

    fn text(&self, id: u32) -> bool {
        self.texts[id as usize - 1]
    }

    /// How much of two unlike texts is alike: 0 for those that are others.
    fn likeness(&self, a: u32, b: u32) -> f32 {
        let (a, b) = (&self.letters[a as usize - 1], &self.letters[b as usize - 1]);
        if a.is_empty() || b.is_empty() {
            return 0.0;
        }
        let share = 2.0 * common(a, b) as f32 / (a.len() + b.len()) as f32;
        if share >= REWORDED { share } else { 0.0 }
    }
}

/// How many of two sorted lists are in both.
fn common<T: Ord>(a: &[T], b: &[T]) -> usize {
    let (mut i, mut j, mut count) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                (i, j, count) = (i + 1, j + 1, count + 1);
            }
        }
    }
    count
}

/// The rows of a version, each its columns with the numbers of their values.
type Side = Vec<Vec<(u32, u32)>>;

/// The rows as they are compared: in each the value and its weight at every
/// place, a place being a column both versions have, or, where columns are
/// not those of the whole page, the values in their order.
struct Compared {
    rows: Vec<Vec<(u32, f32)>>,
    /// What the values of each row weigh together.
    weights: Vec<f32>,
    /// The values of each row but its numbering.
    keys: Vec<Vec<u32>>,
}

struct Comparer<'a> {
    values: &'a Values,
    before: Compared,
    after: Compared,
    columnar: bool,
}

impl Comparer<'_> {
    /// How alike the row `i` and the row `j` are, of 0 to 1.
    fn alike(&self, i: usize, j: usize) -> f32 {
        let (a, b) = (&self.before.rows[i], &self.after.rows[j]);
        let whole = self.before.weights[i] + self.after.weights[j];
        if whole <= 0.0 {
            return 0.0;
        }
        let mut shared = 0.0;
        let unlike = |x: (u32, f32), y: (u32, f32)| match x.0 == 0 || y.0 == 0 {
            true => 0.0,
            false => (x.1 + y.1) / 2.0 * self.values.likeness(x.0, y.0),
        };
        if self.columnar {
            for (x, y) in a.iter().zip(b) {
                if x.0 != 0 && x.0 == y.0 {
                    shared += x.1;
                } else {
                    shared += unlike(*x, *y);
                }
            }
        } else {
            let mut taken = vec![false; b.len()];
            let mut left = vec![];
            for x in a {
                match (0..b.len()).find(|at| !taken[*at] && b[*at].0 == x.0) {
                    Some(at) => {
                        taken[at] = true;
                        shared += x.1;
                    }
                    None => left.push(*x),
                }
            }
            let others = (0..b.len()).filter(|at| !taken[*at]).map(|at| b[at]);
            for (x, y) in left.into_iter().zip(others) {
                shared += unlike(x, y);
            }
        }
        2.0 * shared / whole
    }

    /// The pairs `kept` with the rows left between two of them that still
    /// hold a value, at the same place, no other row does: most of the row was
    /// written anew.
    fn with_rewritten(&self, kept: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
        if !self.columnar {
            return kept;
        }
        let ends = (self.before.rows.len(), self.after.rows.len());
        let own = (ends.0.max(ends.1) as f32 + 1.0).ln() * 0.999;
        let telling = |row: &[(u32, f32)]| -> Vec<(usize, u32)> {
            let cells = row.iter().enumerate();
            cells
                .filter(|(_, (value, weight))| *value != 0 && *weight >= own)
                .map(|(place, (value, _))| (place, *value))
                .collect()
        };
        // At most two rows hold such a value, both of them perhaps here.
        let mut holding: HashMap<(usize, u32), Vec<usize>> = HashMap::default();
        for (j, row) in self.after.rows.iter().enumerate() {
            for cell in telling(row) {
                holding.entry(cell).or_default().push(j);
            }
        }
        let mut pairs = vec![];
        let (mut i, mut j) = (0, 0);
        for (to, at) in kept.into_iter().chain([ends]) {
            while i < to && j < at {
                let same = (telling(&self.before.rows[i]).iter())
                    .filter_map(|cell| holding.get(cell))
                    .flatten()
                    .copied()
                    .filter(|same| (j..at).contains(same))
                    .min();
                if let Some(same) = same {
                    pairs.push((i, same));
                    j = same + 1;
                }
                i += 1;
            }
            if (to, at) != ends {
                pairs.push((to, at));
            }
            (i, j) = (to + 1, at + 1);
        }
        pairs
    }

    /// Whether a row says enough to be known by it in another place.
    fn telling(&self, i: usize) -> bool {
        self.before.weights[i] >= (self.before.rows.len().max(self.after.rows.len()) as f32).ln()
    }

    /// The pairs of the rows `a` and `b`, in order.
    fn pairs(&self, a: std::ops::Range<usize>, b: std::ops::Range<usize>) -> Vec<(usize, usize)> {
        if a.is_empty() || b.is_empty() {
            return vec![];
        }
        // A row of many columns takes as long as many rows.
        let wide = 1 + self.before.rows[a.start].len() / 32;
        let compared = a.len() * b.len() * wide;
        let mut anchors = match compared <= MAX_AT_ONCE {
            true => vec![],
            false => self.anchors(a.clone(), b.clone()),
        };
        if anchors.is_empty() && compared <= MAX_COMPARED {
            return best(
                a.len(),
                b.len(),
                |i, j| self.alike(a.start + i, b.start + j),
                (ALIKE, WORTH),
            )
            .into_iter()
            .map(|(i, j)| (a.start + i, b.start + j))
            .collect();
        }
        if anchors.is_empty() {
            // Too many rows alike to compare each with each: equal ones pair
            // in order, and those between by how many values they share.
            let lines = |side: &Compared, of: std::ops::Range<usize>| -> Vec<Vec<String>> {
                of.map(|at| side.keys[at].iter().map(u32::to_string).collect())
                    .collect()
            };
            return align(
                &lines(&self.before, a.clone()),
                &lines(&self.after, b.clone()),
            )
            .into_iter()
            .filter_map(|step| match step {
                align::Step::Pair(i, j) => Some((a.start + i, b.start + j)),
                _ => None,
            })
            .filter(|(i, j)| self.alike(*i, *j) >= ALIKE)
            .collect();
        }
        let mut pairs = vec![];
        let (mut i, mut j) = (a.start, b.start);
        anchors.push((a.end, b.end));
        for (at, to) in anchors {
            pairs.extend(self.pairs(i..at, j..to));
            if at < a.end {
                pairs.push((at, to));
            }
            (i, j) = (at + 1, to + 1);
        }
        pairs
    }

    /// The rows equal to one row alone of the other version, the most that
    /// keep their order.
    fn anchors(&self, a: std::ops::Range<usize>, b: std::ops::Range<usize>) -> Vec<(usize, usize)> {
        let mut found: HashMap<&[u32], (Vec<usize>, Vec<usize>)> = HashMap::default();
        for at in a {
            let key = self.before.keys[at].as_slice();
            if self.telling(at) {
                found.entry(key).or_default().0.push(at);
            }
        }
        for at in b {
            if let Some(rows) = found.get_mut(self.after.keys[at].as_slice()) {
                rows.1.push(at);
            }
        }
        let mut pairs: Vec<(usize, usize)> = found
            .into_values()
            .filter_map(|(a, b)| match (a.as_slice(), b.as_slice()) {
                ([a], [b]) => Some((*a, *b)),
                _ => None,
            })
            .collect();
        pairs.sort_unstable();
        increasing(&pairs)
    }
}

/// The longest run of `pairs`, sorted by their first, whose second rises too.
fn increasing(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // The last pair of the best run of each length, and the pair before each.
    let mut ends: Vec<usize> = vec![];
    let mut before = vec![usize::MAX; pairs.len()];
    for (at, (_, second)) in pairs.iter().enumerate() {
        let length = ends.partition_point(|end| pairs[*end].1 < *second);
        if length > 0 {
            before[at] = ends[length - 1];
        }
        ends.truncate(ends.len().max(length));
        match ends.get_mut(length) {
            Some(end) => *end = at,
            None => ends.push(at),
        }
    }
    let mut run = vec![];
    let mut at = ends.last().copied().unwrap_or(usize::MAX);
    while at != usize::MAX {
        run.push(pairs[at]);
        at = before[at];
    }
    run.reverse();
    run
}

/// The pairs of `n` lines with `m` that keep their order and are the most
/// alike in total, each at `least` alike and counted above `worth`.
fn best(
    n: usize,
    m: usize,
    alike: impl Fn(usize, usize) -> f32,
    (least, worth): (f32, f32),
) -> Vec<(usize, usize)> {
    let at = |i: usize, j: usize| i * (m + 1) + j;
    let mut gain = vec![0.0_f32; n * m];
    let mut total = vec![0.0_f32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let like = alike(i, j);
            if like >= least {
                gain[i * m + j] = like - worth;
            }
            total[at(i, j)] = (total[at(i + 1, j + 1)] + gain[i * m + j])
                .max(total[at(i + 1, j)])
                .max(total[at(i, j + 1)]);
        }
    }
    let mut pairs = vec![];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        let own = gain[i * m + j];
        if own > 0.0 && total[at(i, j)] <= total[at(i + 1, j + 1)] + own {
            pairs.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if total[at(i, j)] <= total[at(i + 1, j)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// [`best`] of the columns, of which those at both ends that are `same` pair
/// without being compared with the others: a sheet can have thousands.
fn best_columns(
    (n, m): (usize, usize),
    alike: impl Fn(usize, usize) -> f32,
    same: f32,
    least: f32,
) -> Vec<(usize, usize)> {
    let short = n.min(m);
    let first = (0..short).take_while(|at| alike(*at, *at) >= same).count();
    let last = (1..=short - first)
        .take_while(|back| alike(n - back, m - back) >= same)
        .count();
    let (rows, columns) = (n - first - last, m - first - last);
    let mut pairs: Vec<(usize, usize)> = (0..first).map(|at| (at, at)).collect();
    if rows * columns <= MAX_COLUMNS {
        let found = best(
            rows,
            columns,
            |i, j| alike(first + i, first + j),
            (least, 0.0),
        );
        pairs.extend(found.into_iter().map(|(i, j)| (first + i, first + j)));
    }
    pairs.extend((1..=last).rev().map(|back| (n - back, m - back)));
    pairs
}

/// Whether the pair `(i, j)` keeps the order of those `found`.
fn fits(found: &BTreeMap<usize, usize>, i: usize, j: usize) -> bool {
    found.range(..i).next_back().is_none_or(|(_, to)| *to < j)
        && found
            .range(i..)
            .next()
            .is_none_or(|(at, to)| *at > i && *to > j)
}

/// The columns of a version by their numbers: the row and value of each cell.
fn columns_of(side: &Side) -> BTreeMap<u32, Vec<(usize, u32)>> {
    let mut columns: BTreeMap<u32, Vec<(usize, u32)>> = BTreeMap::new();
    for (row, cells) in side.iter().enumerate() {
        for (column, value) in cells {
            columns.entry(*column).or_default().push((row, *value));
        }
    }
    columns
}

/// The columns of `rows` that count the rows: 1, 2, 3 or F-01, F-02, F-03,
/// begun again or not.
fn numbered(rows: &[Cells]) -> Vec<u32> {
    /// How many cells a column has, and the numbers in them after a name.
    type Counted<'a> = (usize, Vec<(&'a str, u64)>);
    let mut read: BTreeMap<u32, Counted<'_>> = BTreeMap::new();
    for (column, value) in rows.iter().flatten() {
        let (cells, numbers) = read.entry(*column).or_default();
        *cells += 1;
        let text = value.trim_matches('"');
        let name = text.trim_end_matches(|c: char| c.is_ascii_digit());
        if let Ok(number) = text[name.len()..].parse() {
            numbers.push((name, number));
        }
    }
    read.into_iter()
        .filter(|(_, (cells, numbers))| {
            let steps = numbers
                .windows(2)
                .filter(|pair| {
                    pair[0].0 == pair[1].0 && (pair[1].1 == pair[0].1 + 1 || pair[1].1 == 1)
                })
                .count();
            numbers.len() >= 3
                && numbers.len() * 5 >= cells * 4 - 5
                && steps * 20 >= (numbers.len() - 1) * 19
        })
        .map(|(column, _)| column)
        .collect()
}

/// The columns that are one, by the values they hold whatever row those are
/// in: a heading only its own column holds counts for much.
fn columns_alike(before: &Side, after: &Side) -> Vec<(u32, u32)> {
    let (old, new) = (columns_of(before), columns_of(after));
    let counted = |columns: &BTreeMap<u32, Vec<(usize, u32)>>| -> Vec<(u32, BTreeMap<u32, f32>)> {
        columns
            .iter()
            .map(|(column, cells)| {
                let mut counts: BTreeMap<u32, f32> = BTreeMap::new();
                for (_, value) in cells {
                    *counts.entry(*value).or_default() += 1.0;
                }
                (*column, counts)
            })
            .collect()
    };
    let (old, new) = (counted(&old), counted(&new));
    let mut holding: HashMap<u32, f32> = HashMap::default();
    for (_, counts) in old.iter().chain(&new) {
        for value in counts.keys() {
            *holding.entry(*value).or_default() += 0.5;
        }
    }
    let many = old.len().max(new.len()) as f32 + 1.0;
    let weight = |value: u32| (many / holding[&value]).ln().max(0.05);
    let whole = |counts: &BTreeMap<u32, f32>| -> f32 {
        counts.iter().map(|(v, n)| n.sqrt() * weight(*v)).sum()
    };
    let (old_whole, new_whole): (Vec<f32>, Vec<f32>) = (
        old.iter().map(|(_, counts)| whole(counts)).collect(),
        new.iter().map(|(_, counts)| whole(counts)).collect(),
    );
    let alike = |i: usize, j: usize| {
        let shared: f32 = old[i]
            .1
            .iter()
            .filter_map(|(v, n)| Some(new[j].1.get(v)?.min(*n).sqrt() * weight(*v)))
            .sum();
        2.0 * shared / (old_whole[i] + new_whole[j])
    };
    let mut found: BTreeMap<usize, usize> =
        best_columns((old.len(), new.len()), alike, 0.9, COLUMN)
            .into_iter()
            .collect();
    // One whose values are all others is taken to be where it was, until the
    // rows tell.
    for (i, (column, _)) in old.iter().enumerate() {
        if let Ok(j) = new.binary_search_by_key(column, |(other, _)| *other)
            && fits(&found, i, j)
        {
            found.insert(i, j);
        }
    }
    found
        .into_iter()
        .map(|(i, j)| (old[i].0, new[j].0))
        .collect()
}

/// The columns of two versions once their rows pair.
struct Columns {
    kept: BTreeMap<u32, u32>,
    removed: Vec<u32>,
    added: Vec<u32>,
    moved: Vec<(u32, u32)>,
}

/// The columns that are one by what the rows `pairs` hold in them.
fn columns_in_place(
    values: &Values,
    before: &Side,
    after: &Side,
    pairs: &[(usize, usize)],
) -> Columns {
    let place = |of: &dyn Fn(&(usize, usize)) -> usize| -> HashMap<usize, usize> {
        pairs
            .iter()
            .enumerate()
            .map(|(at, p)| (of(p), at))
            .collect()
    };
    let cells = |side: &Side, places: &HashMap<usize, usize>| -> Vec<(u32, Vec<(usize, u32)>)> {
        columns_of(side)
            .into_iter()
            .map(|(column, cells)| {
                let kept = cells
                    .into_iter()
                    .filter_map(|(row, value)| Some((*places.get(&row)?, value)))
                    .collect::<Vec<_>>();
                (column, kept)
            })
            .filter(|(_, cells)| !cells.is_empty())
            .collect()
    };
    let old = cells(before, &place(&|p| p.0));
    let new = cells(after, &place(&|p| p.1));
    let alike = |i: usize, j: usize| -> f32 {
        let (a, b) = (&old[i].1, &new[j].1);
        let heading = if a[0] == b[0] { 0.5 } else { 0.0 };
        let (mut shared, mut at) = (0.0, 0);
        for (place, value) in a {
            while at < b.len() && b[at].0 < *place {
                at += 1;
            }
            match b.get(at) {
                Some((other, now)) if other == place => {
                    shared += if value == now {
                        1.0
                    } else {
                        values.likeness(*value, *now)
                    };
                }
                _ => {}
            }
        }
        heading + 2.0 * shared / (a.len() + b.len()) as f32
    };
    let mut found: BTreeMap<usize, usize> =
        best_columns((old.len(), new.len()), alike, 1.0, COLUMN_IN_PLACE)
            .into_iter()
            .collect();
    // A column whose values are others is itself where it was, unless it is
    // one of a table under another heading.
    let headed = |i: usize, j: usize| {
        let ((_, a), (_, b)) = (&old[i], &new[j]);
        let texts = values.text(a[0].1) && values.text(b[0].1);
        texts && old.len().min(new.len()) > 2 && a.len().min(b.len()) > 3
    };
    let mut taken: (Vec<bool>, Vec<bool>) = (vec![false; old.len()], vec![false; new.len()]);
    for (i, j) in &found {
        (taken.0[*i], taken.1[*j]) = (true, true);
    }
    for (i, (column, _)) in old.iter().enumerate() {
        if let Ok(j) = new.binary_search_by_key(column, |(other, _)| *other)
            && !taken.1[j]
            && !headed(i, j)
            && fits(&found, i, j)
        {
            found.insert(i, j);
            (taken.0[i], taken.1[j]) = (true, true);
        }
    }
    let mut moved = vec![];
    let left = |taken: &[bool]| taken.iter().filter(|taken| !**taken).count();
    let few = left(&taken.0) * left(&taken.1) <= MAX_COLUMNS;
    for (i, (column, a)) in old.iter().enumerate().filter(|_| few) {
        if taken.0[i] || a.len() < 3 {
            continue;
        }
        let other = (0..new.len())
            .filter(|j| !taken.1[*j])
            .map(|j| (alike(i, j), j))
            .filter(|(like, _)| *like >= COLUMN_MOVED)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, j)) = other {
            (taken.0[i], taken.1[j]) = (true, true);
            moved.push((*column, new[j].0));
        }
    }
    // One value is a cell filled in or cleared, no column.
    let left = |columns: &[(u32, Vec<(usize, u32)>)], taken: &[bool]| -> Vec<u32> {
        (columns.iter().zip(taken))
            .filter(|((_, cells), taken)| !**taken && cells.len() > 1)
            .map(|((column, _), _)| *column)
            .collect()
    };
    Columns {
        removed: left(&old, &taken.0),
        added: left(&new, &taken.1),
        kept: found
            .into_iter()
            .map(|(i, j)| (old[i].0, new[j].0))
            .chain(moved.iter().copied())
            .collect(),
        moved,
    }
}

/// Whether the rows `pairs` keep the values they had in the column `of`.
fn named(before: &Side, after: &Side, pairs: &[(usize, usize)], of: (u32, u32)) -> bool {
    let at = |row: &[(u32, u32)], column: u32| {
        let cell = row.iter().find(|cell| cell.0 == column);
        cell.map(|cell| cell.1)
    };
    let held: Vec<bool> = pairs
        .iter()
        .filter_map(|(i, j)| Some(at(&before[*i], of.0)? == at(&after[*j], of.1)?))
        .collect();
    held.iter().filter(|same| **same).count() as f32 >= held.len() as f32 * NAMED
}

/// The two versions as their rows are compared, over the columns `kept`, or
/// value by value without them.
fn compared(
    before: &Side,
    after: &Side,
    kept: Option<&[(u32, u32)]>,
    numbering: &[(u32, u32)],
) -> (Compared, Compared) {
    let place = |later: bool| -> HashMap<u32, usize> {
        kept.into_iter()
            .flatten()
            .enumerate()
            .map(|(at, (old, new))| (if later { *new } else { *old }, at))
            .collect()
    };
    let width = kept.map_or(0, <[_]>::len);
    let laid = |side: &Side, places: &HashMap<u32, usize>| -> Side {
        side.iter()
            .map(|cells| match kept {
                Some(_) => {
                    let mut row = vec![(0, 0); width];
                    for (column, value) in cells {
                        if let Some(at) = places.get(column) {
                            row[*at] = (*at as u32, *value);
                        }
                    }
                    row
                }
                // Every value counts alike, wherever it stands.
                None => cells.iter().map(|(_, value)| (0, *value)).collect(),
            })
            .collect()
    };
    let (old, new) = (laid(before, &place(false)), laid(after, &place(true)));
    let mut holding: HashMap<(u32, u32), f32> = HashMap::default();
    for cell in old.iter().chain(&new).flatten().filter(|cell| cell.1 != 0) {
        *holding.entry(*cell).or_default() += 0.5;
    }
    let numbering: Vec<bool> = kept
        .into_iter()
        .flatten()
        .map(|pair| numbering.contains(pair))
        .collect();
    let counts = |at: u32| numbering.get(at as usize).copied().unwrap_or(false);
    let many = before.len().max(after.len()) as f32 + 1.0;
    let weighed = |side: Side| -> Compared {
        let keys = side
            .iter()
            .map(|row| {
                row.iter()
                    .filter(|(at, _)| !counts(*at))
                    .map(|(_, value)| *value)
                    .collect()
            })
            .collect();
        let rows: Vec<Vec<(u32, f32)>> = side
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|cell| {
                        let Some(held) = holding.get(&cell) else {
                            return (0, 0.0);
                        };
                        let share = if counts(cell.0) { NUMBERING } else { 1.0 };
                        (cell.1, (many / held.max(1.0)).ln().max(0.1) * share)
                    })
                    .collect()
            })
            .collect();
        let weights = rows
            .iter()
            .map(|row| row.iter().map(|(_, weight)| weight).sum())
            .collect();
        Compared {
            rows,
            weights,
            keys,
        }
    };
    (weighed(old), weighed(new))
}

/// Aligns the rows, and with `columnar` the columns, of two versions.
pub(super) fn aligned(before: &[Cells], after: &[Cells], columnar: bool) -> Alignment {
    let mut values = Values::default();
    let mut side = |rows: &[Cells]| -> Side {
        rows.iter()
            .map(|cells| {
                cells
                    .iter()
                    .map(|(column, value)| (*column, values.id(value)))
                    .collect()
            })
            .collect()
    };
    let (old, new) = (side(before), side(after));
    let mut alignment = Alignment::default();
    let counting = match columnar {
        true => (numbered(before), numbered(after)),
        false => Default::default(),
    };
    let numbering = |kept: &[(u32, u32)]| -> Vec<(u32, u32)> {
        kept.iter()
            .filter(|(a, b)| counting.0.contains(a) && counting.1.contains(b))
            .copied()
            .collect()
    };
    let mut kept: Vec<(u32, u32)> = if columnar {
        columns_alike(&old, &new)
    } else {
        vec![]
    };
    // The columns are known better once the rows pair, and the rows once the
    // columns do.
    let mut round = 0;
    let mut names: Vec<(u32, u32)> = vec![];
    let (comparer, pairs) = loop {
        round += 1;
        let counted = numbering(&kept);
        let mut numbering = counted.clone();
        numbering.retain(|pair| !names.contains(pair));
        let (a, b) = compared(&old, &new, columnar.then_some(kept.as_slice()), &numbering);
        let comparer = Comparer {
            values: &values,
            before: a,
            after: b,
            columnar,
        };
        let pairs = comparer.with_rewritten(comparer.pairs(0..old.len(), 0..new.len()));
        if !columnar {
            break (comparer, pairs);
        }
        let columns = columns_in_place(&values, &old, &new, &pairs);
        let found: Vec<(u32, u32)> = columns.kept.iter().map(|(a, b)| (*a, *b)).collect();
        let mut naming = counted.clone();
        naming.retain(|pair| named(&old, &new, &pairs, *pair));
        if round == 4 || (found == kept && naming == names) {
            alignment.numbered = counted.iter().map(|(_, b)| *b).collect();
            alignment.removed = columns.removed;
            alignment.added = columns.added;
            alignment.moved = columns.moved;
            alignment.columns = Some(columns.kept);
            break (comparer, pairs);
        }
        (kept, names) = (found, naming);
    };
    alignment.rows = lines(&comparer, &pairs, old.len(), new.len());
    alignment
}

/// The columns, first and last, of a part of the sheet in the two versions
/// with how its rows correspond. They are the rows with a cell in the part.
pub(super) struct Part {
    pub before: (u32, u32),
    pub after: (u32, u32),
    pub alignment: Alignment,
}

/// The columns, first and last, of a part in the two versions.
type Range = ((u32, u32), (u32, u32));

/// The rows with a cell in the columns `of`, with those cells.
fn within(rows: &[Cells], of: (u32, u32)) -> Vec<Cells> {
    rows.iter()
        .map(|cells| -> Cells {
            let own = cells.iter().filter(|(at, _)| of.0 <= *at && *at <= of.1);
            own.cloned().collect()
        })
        .filter(|cells| !cells.is_empty())
        .collect()
}

/// How many changes `alignment` tells.
fn cost(before: &[Cells], after: &[Cells], alignment: &Alignment) -> usize {
    let empty = BTreeMap::new();
    let kept = alignment.columns.as_ref().unwrap_or(&empty);
    let mut told = alignment.removed.len() + alignment.added.len() + alignment.moved.len();
    let mut changed: BTreeMap<u32, usize> = BTreeMap::new();
    for line in &alignment.rows {
        let (Line::Kept(i, j) | Line::Moved(i, j)) = *line else {
            told += 1;
            continue;
        };
        told += usize::from(matches!(line, Line::Moved(..)));
        let mut now: BTreeMap<u32, &str> = (after[j].iter())
            .filter(|(at, _)| !alignment.added.contains(at))
            .map(|(at, value)| (*at, value.as_str()))
            .collect();
        for (at, value) in &before[i] {
            if alignment.removed.contains(at) {
                continue;
            }
            let to = kept.get(at).copied().unwrap_or(*at);
            if now.remove(&to) != Some(value.as_str()) {
                *changed.entry(to).or_default() += 1;
            }
        }
        for at in now.into_keys() {
            *changed.entry(at).or_default() += 1;
        }
    }
    let of = |(at, count): (&u32, &usize)| match alignment.numbered.contains(at) {
        true => 1,
        false => *count,
    };
    told + changed.iter().map(of).sum::<usize>()
}

/// The parts of a sheet whose rows correspond each in their own way: tables
/// side by side, when cells were put into one and the others stayed. A sheet
/// is one unless that tells far fewer changes.
pub(super) fn parts(before: &[Cells], after: &[Cells]) -> Vec<Part> {
    let whole = aligned(before, after, true);
    let mut parts = vec![];
    let all = (1, u32::MAX);
    divide((before, after), (all, all), whole, &mut parts);
    parts
}

fn divide(
    (before, after): (&[Cells], &[Cells]),
    (old, new): Range,
    whole: Alignment,
    parts: &mut Vec<Part>,
) {
    let told = cost(before, after, &whole);
    let mut best: Option<(usize, [Range; 2], [Alignment; 2])> = None;
    if told >= APART {
        for (from, to) in partings(before, after) {
            let sides = [
                ((old.0, from - 1), (new.0, to - 1)),
                ((from, old.1), (to, new.1)),
            ];
            let mut sum = 0;
            let halves = sides.map(|(old, new)| {
                let (a, b) = (within(before, old), within(after, new));
                let half = aligned(&a, &b, true);
                sum += cost(&a, &b, &half);
                half
            });
            if best.as_ref().is_none_or(|(least, ..)| sum < *least) {
                best = Some((sum, sides, halves));
            }
        }
    }
    match best {
        Some((sum, sides, halves)) if (sum + 2) * 5 < told * 4 => {
            for ((old, new), half) in sides.into_iter().zip(halves) {
                let cells = (within(before, old), within(after, new));
                divide((&cells.0, &cells.1), (old, new), half, parts);
            }
        }
        _ => parts.push(Part {
            before: old,
            after: new,
            alignment: whole,
        }),
    }
}

/// The columns, in the two versions, that begin after an empty one and may
/// begin another table: the widest gaps.
fn partings(before: &[Cells], after: &[Cells]) -> Vec<(u32, u32)> {
    let mut values = Values::default();
    let mut side = |rows: &[Cells]| -> Side {
        let mut row = |cells: &Cells| -> Vec<(u32, u32)> {
            (cells.iter().map(|(at, value)| (*at, values.id(value)))).collect()
        };
        rows.iter().map(&mut row).collect()
    };
    let (old, new) = (side(before), side(after));
    let kept = columns_alike(&old, &new);
    // The empty columns before each one that begins after some.
    let gaps = |side: &Side| -> Vec<(u32, u32)> {
        let columns: Vec<u32> = columns_of(side).into_keys().collect();
        (columns.windows(2))
            .filter(|pair| pair[1] - pair[0] > 1)
            .map(|pair| (pair[1], pair[1] - pair[0] - 1))
            .collect()
    };
    let (old, new) = (gaps(&old), gaps(&new));
    let mut found = vec![];
    for (from, wide) in &old {
        let apart = |to: &u32| kept.iter().all(|(a, b)| (a < from) == (b < to));
        let known = |to: &u32| kept.iter().any(|(a, b)| a >= from && b >= to);
        let other = new.iter().find(|(to, _)| apart(to) && known(to));
        if let Some((to, _)) = other {
            found.push((*wide, *from, *to));
        }
    }
    found.sort_by_key(|(wide, from, _)| (std::cmp::Reverse(*wide), *from));
    found.truncate(MAX_PARTED);
    found.into_iter().map(|(_, from, to)| (from, to)).collect()
}

/// The rows `pairs` keeps with the others, those that moved told as such.
fn lines(comparer: &Comparer<'_>, pairs: &[(usize, usize)], n: usize, m: usize) -> Vec<Line> {
    let mut kept: (Vec<bool>, Vec<bool>) = (vec![false; n], vec![false; m]);
    for (i, j) in pairs {
        (kept.0[*i], kept.1[*j]) = (true, true);
    }
    let left = |kept: &[bool]| -> Vec<usize> { (0..kept.len()).filter(|at| !kept[*at]).collect() };
    let (removed, added) = (left(&kept.0), left(&kept.1));
    let mut moved: BTreeMap<usize, usize> = BTreeMap::new();
    let mut found: Vec<(f32, usize, usize)> = vec![];
    if removed.len() * added.len() <= MAX_COMPARED {
        for &i in removed.iter().filter(|i| comparer.telling(**i)) {
            for &j in &added {
                let like = comparer.alike(i, j);
                if like >= MOVED {
                    found.push((like, i, j));
                }
            }
        }
    } else {
        let mut same: HashMap<&[u32], usize> = HashMap::default();
        for &j in &added {
            same.entry(&comparer.after.keys[j]).or_insert(j);
        }
        for &i in removed.iter().filter(|i| comparer.telling(**i)) {
            if let Some(j) = same.get(comparer.before.keys[i].as_slice()) {
                found.push((1.0, i, *j));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut gone = vec![false; n];
    for (_, i, j) in found {
        if !gone[i] && !moved.contains_key(&j) {
            gone[i] = true;
            moved.insert(j, i);
        }
    }
    // The lines beside one that moved went with it, however common they are.
    let mut beside: Vec<(usize, usize)> = moved.iter().map(|(j, i)| (*i, *j)).collect();
    while let Some((i, j)) = beside.pop() {
        let next = [Some((i + 1, j + 1)), i.checked_sub(1).zip(j.checked_sub(1))];
        for (i, j) in next.into_iter().flatten() {
            let free = i < n && j < m && !kept.0[i] && !kept.1[j];
            if free && !gone[i] && !moved.contains_key(&j) && comparer.alike(i, j) >= MOVED {
                gone[i] = true;
                moved.insert(j, i);
                beside.push((i, j));
            }
        }
    }
    let mut out = vec![];
    let (mut i, mut j) = (0, 0);
    for (pi, pj) in pairs.iter().copied().chain([(n, m)]) {
        out.extend((i..pi).filter(|at| !gone[*at]).map(Line::Removed));
        out.extend((j..pj).map(|at| match moved.get(&at) {
            Some(from) => Line::Moved(*from, at),
            None => Line::Added(at),
        }));
        if pi < n {
            out.push(Line::Kept(pi, pj));
        }
        (i, j) = (pi + 1, pj + 1);
    }
    out
}
