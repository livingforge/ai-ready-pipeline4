//! What two originals each changed of the one both came from, as
//! `documents compare --base` tells it. Of two files alone nothing says which
//! of them changed what differs: a row one added reads as one the other
//! removed. Each is compared with the base instead, and the changes of the
//! two are put side by side by where they are in the base.
use super::*;
use foldhash::HashSet;

/// A cell of the base: its sheet, row and column.
type Place = (String, u32, u32);

/// Whose a change is.
const A: &str = "a";
const B: &str = "b";
/// Both made it.
const BOTH: &str = "both";
/// Both changed the same thing, each to something else.
const CONFLICT: &str = "conflict";

/// One of the two originals with what it changed of the base.
struct Side<'v> {
    version: &'v Version,
    /// None for a change that is told with that of the other.
    changes: Vec<Option<Value>>,
    back: Back,
    /// What the cells hold, by their sheet and address, as they compare.
    values: HashMap<&'v str, HashMap<&'v str, String>>,
    /// How many cells of a column hold a value, by sheet.
    counts: HashMap<&'v str, HashMap<(u32, &'v str), usize>>,
}

/// A cell one of the two changed: its row's change and its place in it.
#[derive(Clone, Copy)]
struct At {
    item: usize,
    change: usize,
}

impl<'v> Side<'v> {
    fn new(version: &'v Version, changes: Vec<Value>, course: &Course) -> Self {
        Self {
            version,
            changes: changes.into_iter().map(Some).collect(),
            back: Back::new(course),
            values: HashMap::default(),
            counts: HashMap::default(),
        }
    }

    /// The changes not told yet of one of the kinds.
    fn of(&self, kinds: &[&str]) -> Vec<usize> {
        let changes = self.changes.iter().enumerate();
        changes
            .filter(|(_, change)| {
                let kind = change.as_ref().and_then(|change| change["kind"].as_str());
                kind.is_some_and(|kind| kinds.contains(&kind))
            })
            .map(|(at, _)| at)
            .collect()
    }

    fn change(&self, at: usize) -> &Value {
        self.changes[at].as_ref().unwrap_or(&Value::Null)
    }

    /// The sheet of a change as the base names it.
    fn sheet(&self, change: &Value) -> String {
        if let Some(sheet) = change["sheet_before"].as_str() {
            return sheet.to_owned();
        }
        let sheet = change["sheet"].as_str().unwrap_or_default();
        match change["kind"].as_str() {
            Some("row_removed" | "column_removed" | "sheet_removed") => sheet.to_owned(),
            _ => self.back.sheet(sheet).to_owned(),
        }
    }

    /// Every cell changed, by its place in the base.
    fn cells(&self) -> Result<BTreeMap<Place, At>> {
        let mut cells = BTreeMap::new();
        for item in self.of(&["row_changed", "row_moved"]) {
            let row = self.change(item);
            let sheet = self.sheet(row);
            let number = row["row_before"].as_u64().or(row["row"].as_u64());
            let number = u32::try_from(number.unwrap_or_default())?;
            let changes = row["changes"].as_array().into_iter().flatten();
            for (change, cell) in changes.enumerate() {
                let address = cell["cell_before"].as_str().or(cell["cell"].as_str());
                let (mut column, own) =
                    excel::coordinate(address.context("a cell has an address")?)?;
                // One the base has not is told by where it is now.
                if cell["before"].is_null() && cell.get("formula_before").is_none() {
                    let sheet = row["sheet"].as_str().unwrap_or_default();
                    column = self.back.column(sheet, own, column);
                }
                cells.insert((sheet.clone(), number, column), At { item, change });
            }
        }
        Ok(cells)
    }

    fn cell(&self, at: At) -> &Value {
        &self.change(at.item)["changes"][at.change]
    }

    /// What a cell holds, as it compares: two shown alike may differ.
    fn held(&mut self, sheet: &str, address: &str) -> Option<&str> {
        if !self.values.contains_key(sheet) {
            let found = self.version.sheets.iter();
            let found = found.filter(|read| read["name"].as_str() == Some(sheet));
            for read in found {
                let name = read["name"].as_str().unwrap_or_default();
                let cells = read.cells.iter().filter(|cell| holds(*cell));
                let cells = cells.map(|cell| (cell.address(), key(cell)));
                self.values.insert(name, cells.collect());
            }
        }
        let value = self.values.get(sheet)?.get(address)?;
        Some(value)
    }

    /// What the cell of a change holds now, with its formula.
    fn now(&mut self, at: At) -> (Option<String>, Value) {
        let sheet = self.change(at.item)["sheet"].as_str().unwrap_or_default();
        let (sheet, cell) = (sheet.to_owned(), self.cell(at));
        let formula = cell["formula_after"].clone();
        if cell["after"].is_null() {
            return (None, formula);
        }
        let address = cell["cell"].as_str().unwrap_or_default().to_owned();
        (self.held(&sheet, &address).map(str::to_owned), formula)
    }

    /// The values a row or column is told with, as they compare.
    fn listed(&mut self, at: usize) -> Vec<Option<String>> {
        let change = self.change(at);
        let sheet = change["sheet"].as_str().unwrap_or_default().to_owned();
        let cells = change["cells"].as_array().into_iter().flatten();
        let addresses: Vec<String> = cells
            .filter_map(|cell| cell[0].as_str().map(str::to_owned))
            .collect();
        let held = addresses
            .iter()
            .map(|at| self.held(&sheet, at).map(str::to_owned));
        held.collect()
    }

    /// Whether the cell `cell` of the row `at` added is one more than the cell
    /// above it, or one less than that below it.
    fn counts(&mut self, at: usize, cell: usize) -> Result<bool> {
        let change = self.change(at);
        let sheet = change["sheet"].as_str().unwrap_or_default().to_owned();
        let address = string(&change["cells"][cell][0])?.to_owned();
        self.follows_on(&sheet, &address)
    }

    /// Whether a cell is one more than the cell above it, or one less than
    /// that below it.
    fn follows_on(&mut self, sheet: &str, address: &str) -> Result<bool> {
        let (column, row) = excel::coordinate(address)?;
        let mut number = |row: u32| -> Result<Option<i64>> {
            let address = format!("{}{row}", excel::column_name(column)?);
            let held = self.held(sheet, &address);
            Ok(held.and_then(|held| held.trim_matches('"').parse().ok()))
        };
        let Some(own) = number(row)? else {
            return Ok(false);
        };
        let above = if row > 1 { number(row - 1)? } else { None };
        Ok(above.is_some_and(|above| above.checked_add(1) == Some(own))
            || number(row + 1)?.is_some_and(|below| own.checked_add(1) == Some(below)))
    }

    /// What names a row added: its first text no other row has in its column.
    fn name(&mut self, at: usize) -> Result<Option<String>> {
        let sheet = self.change(at)["sheet"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if !self.counts.contains_key(sheet.as_str()) {
            let found = self.version.sheets.iter();
            for read in found.filter(|read| read["name"].as_str() == Some(sheet.as_str())) {
                let mut counts = HashMap::default();
                for cell in &read.cells {
                    if let Some(text) = cell.value().as_str() {
                        let column = excel::coordinate(cell.address())?.0;
                        *counts.entry((column, text)).or_default() += 1;
                    }
                }
                let name = read["name"].as_str().unwrap_or_default();
                self.counts.insert(name, counts);
            }
        }
        let Some(counts) = self.counts.get(sheet.as_str()) else {
            return Ok(None);
        };
        for cell in self.change(at)["cells"].as_array().into_iter().flatten() {
            let (Some(address), Some(text)) = (cell[0].as_str(), cell[1].as_str()) else {
                continue;
            };
            let plain = text.trim().is_empty() || text.trim().parse::<f64>().is_ok();
            let column = excel::coordinate(address)?.0;
            if !plain && counts.get(&(column, text)) == Some(&1) {
                return Ok(Some(text.to_owned()));
            }
        }
        Ok(None)
    }
}

/// Whether a cell differs for what others hold, not for an edit of it.
fn follows(cell: &Value) -> bool {
    cell["recalculated"] == true || cell["renumbered"] == true
}

/// Compares what two versions changed of `base`, collecting what is told.
struct ThreeWay<'v> {
    base: &'v Version,
    /// The rows of the base with a value, by their sheet and number.
    rows: HashMap<(&'v str, u32), Row<'v>>,
    a: Side<'v>,
    b: Side<'v>,
    both: Vec<Value>,
    conflicts: Vec<Value>,
    /// What of the second is agreed on, as [`cell_named`] names a cell and
    /// written out whole for any other change.
    agreed: HashSet<String>,
}

/// A cell changed as `agreed` holds it, by the sheet and address it has now.
fn cell_named(sheet: &Value, cell: &Value) -> String {
    format!("{sheet} {} {}", cell["cell"], cell["cell_before"])
}

/// A row put elsewhere as `agreed` holds it.
fn move_named(row: &Value) -> String {
    format!("{} moved {}", row["sheet"], row["row"])
}

impl<'v> ThreeWay<'v> {
    fn new(base: &'v Version, a: Side<'v>, b: Side<'v>) -> Result<Self> {
        let all: Vec<usize> = (0..base.sheets.len()).collect();
        let rows = rows(&base.sheets, &all)?.into_iter();
        let named = |row: &Row<'_>| base.sheets[row.sheet]["name"].as_str().unwrap_or_default();
        Ok(Self {
            base,
            rows: rows.map(|row| ((named(&row), row.row), row)).collect(),
            a,
            b,
            both: vec![],
            conflicts: vec![],
            agreed: HashSet::default(),
        })
    }

    /// Puts the changes of the two side by side.
    fn run(&mut self) -> Result<()> {
        self.sheets();
        self.rewritten()?;
        self.columns()?;
        self.removed()?;
        self.cells()?;
        self.added()?;
        self.others()
    }

    /// What is told: first what the two do not agree on.
    fn told(mut self) -> Result<Vec<Value>> {
        self.run()?;
        let marked = |side: &str, changes: Vec<Value>| {
            let side = json!(side);
            let changes = changes.into_iter().map(move |mut change| {
                change["side"] = side.clone();
                change
            });
            changes.collect::<Vec<_>>()
        };
        let mut told = marked(CONFLICT, self.conflicts);
        told.extend(marked(BOTH, self.both));
        for (side, changes) in [(A, self.a.changes), (B, self.b.changes)] {
            told.extend(marked(side, changes.into_iter().flatten().collect()));
        }
        Ok(told)
    }

    /// Tells the changes `a` and `b` of one thing, which agree or do not.
    fn pair(&mut self, a: usize, b: usize, agree: bool) {
        let (Some(a), Some(b)) = (self.a.changes[a].take(), self.b.changes[b].take()) else {
            return;
        };
        if agree {
            self.agreed.insert(b.to_string());
            self.both.push(a);
        } else {
            let mut item = json!({"kind":a["kind"]});
            if let Some(sheet) = a.get("sheet") {
                item["sheet"] = sheet.clone();
            }
            (item["a"], item["b"]) = (a, b);
            self.conflicts.push(item);
        }
    }

    /// Pairs the changes of these kinds that are of one thing by `same`, and
    /// tells them as agreed on where `made` of them is one too.
    fn matched<K: std::hash::Hash + Eq>(
        &mut self,
        kinds: &[&str],
        same: impl Fn(&Side<'v>, &Value) -> Result<Option<K>>,
        agree: impl Fn(&Value, &Value) -> bool,
    ) -> Result<()> {
        let mut theirs: HashMap<K, Vec<usize>> = HashMap::default();
        for at in self.b.of(kinds).into_iter().rev() {
            if let Some(key) = same(&self.b, self.b.change(at))? {
                theirs.entry(key).or_default().push(at);
            }
        }
        for at in self.a.of(kinds) {
            let Some(key) = same(&self.a, self.a.change(at))? else {
                continue;
            };
            if let Some(other) = theirs.get_mut(&key).and_then(Vec::pop) {
                let agreed = agree(self.a.change(at), self.b.change(other));
                self.pair(at, other, agreed);
            }
        }
        Ok(())
    }

    fn sheets(&mut self) {
        for kind in ["sheet_removed", "sheet_renamed"] {
            let of = |side: &Side<'_>| -> HashMap<String, usize> {
                let found = side.of(&[kind]).into_iter();
                found.map(|at| (side.sheet(side.change(at)), at)).collect()
            };
            let theirs = of(&self.b);
            let mut ours: Vec<_> = of(&self.a).into_iter().collect();
            ours.sort_unstable();
            for (sheet, at) in ours {
                if let Some(other) = theirs.get(&sheet) {
                    let agreed = kind == "sheet_removed"
                        || self.a.change(at)["sheet"] == self.b.change(*other)["sheet"];
                    self.pair(at, *other, agreed);
                }
            }
        }
        // A sheet one removed while the other worked on it.
        for turned in [false, true] {
            let (gone, kept) = match turned {
                false => (&mut self.a, &self.b),
                true => (&mut self.b, &self.a),
            };
            let removed = gone.of(&["sheet_removed"]);
            if removed.is_empty() {
                continue;
            }
            let mut worked: HashMap<String, usize> = HashMap::default();
            for change in kept.changes.iter().flatten() {
                let cells = change["changes"].as_array();
                if change["kind"] == "column_renumbered"
                    || cells.is_some_and(|cells| cells.iter().all(follows))
                {
                    continue;
                }
                *worked.entry(kept.sheet(change)).or_default() += 1;
            }
            for at in removed {
                let sheet = gone.sheet(gone.change(at));
                if let Some(count) = worked.get(&sheet)
                    && let Some(change) = gone.changes[at].take()
                {
                    let other = json!({"kind":"sheet_changed","changes":count});
                    let (a, b) = if turned {
                        (other, change)
                    } else {
                        (change, other)
                    };
                    self.conflicts
                        .push(json!({"kind":"sheet_removed","sheet":sheet,"a":a,"b":b}));
                }
            }
        }
    }

    /// Pairs a row one wrote anew in its place with the row the other removed
    /// and the one it added, where both hold the same: which of the two a
    /// comparison tells depends on what else changed around the row.
    fn rewritten(&mut self) -> Result<()> {
        for turned in [false, true] {
            let (one, other) = match turned {
                false => (&mut self.a, &mut self.b),
                true => (&mut self.b, &mut self.a),
            };
            let mut removed = HashMap::default();
            for at in other.of(&["row_removed"]) {
                let change = other.change(at);
                if !change["columns"].is_string() {
                    removed.insert((other.sheet(change), change["row"].as_u64()), at);
                }
            }
            let mut written = vec![];
            for at in one.of(&["row_changed"]) {
                let change = one.change(at);
                let row = change["row_before"].as_u64().or(change["row"].as_u64());
                if let Some(gone) = removed.remove(&(one.sheet(change), row)) {
                    written.push((at, gone));
                }
            }
            if written.is_empty() {
                continue;
            }
            // The texts of a row, its numbers left out: rows are numbered anew.
            let texts = |held: &[Option<String>]| -> Option<Vec<Option<String>>> {
                let number = |held: &str| held.trim_matches('"').parse::<f64>().is_ok();
                let text = |held: &Option<String>| held.clone().filter(|held| !number(held));
                let texts: Vec<Option<String>> = held.iter().map(text).collect();
                texts.iter().any(Option::is_some).then_some(texts)
            };
            let mut added: HashMap<_, Vec<usize>> = HashMap::default();
            for at in other.of(&["row_added"]).into_iter().rev() {
                if let Some(texts) = texts(&other.listed(at)) {
                    let sheet = other.sheet(other.change(at));
                    added.entry((sheet, texts)).or_default().push(at);
                }
            }
            let sheets = &one.version.sheets;
            let all: Vec<usize> = (0..sheets.len()).collect();
            let mut rows_of: HashMap<(&str, u64), Row<'_>> = HashMap::default();
            for row in rows(sheets, &all)? {
                let name = sheets[row.sheet]["name"].as_str().unwrap_or_default();
                rows_of.insert((name, u64::from(row.row)), row);
            }
            for (at, gone) in written {
                let change = one.change(at);
                let base = one.sheet(change);
                let sheet = change["sheet"].as_str().unwrap_or_default().to_owned();
                let number = change["row"].as_u64().unwrap_or_default();
                let Some(row) = rows_of.get(&(sheet.as_str(), number)) else {
                    continue;
                };
                let ours: Vec<Option<String>> =
                    row.cells.iter().map(|(_, cell)| Some(key(*cell))).collect();
                let Some(texts) = texts(&ours) else {
                    continue;
                };
                let Some(places) = added.get_mut(&(base, texts)) else {
                    continue;
                };
                let Some(new) = places.pop() else { continue };
                let theirs = other.listed(new);
                let mut same = true;
                for (cell, (_, own)) in row.cells.iter().enumerate() {
                    same &= ours[cell] == theirs[cell]
                        || (one.follows_on(&sheet, own.address())? && other.counts(new, cell)?);
                }
                if !same {
                    places.push(new);
                    continue;
                }
                let made = [other.changes[gone].take(), other.changes[new].take()];
                let made = made.into_iter().flatten();
                let Some(change) = one.changes[at].take() else {
                    continue;
                };
                if turned {
                    let cells = change["changes"].as_array().into_iter().flatten();
                    let cells = cells.map(|cell| cell_named(&change["sheet"], cell));
                    self.agreed.extend(cells);
                    self.both.extend(made);
                } else {
                    self.agreed.extend(made.map(|change| change.to_string()));
                    self.both.push(change);
                }
            }
        }
        Ok(())
    }

    /// The cells one changed in the rows or columns the other removed.
    fn columns(&mut self) -> Result<()> {
        self.matched(
            &["column_removed"],
            |side, change| {
                let column = change["column"].as_str().unwrap_or_default();
                Ok(Some((side.sheet(change), column.to_owned())))
            },
            |_, _| true,
        )?;
        for turned in [false, true] {
            let gone = if turned { &self.b } else { &self.a };
            let mut removed = HashMap::default();
            for at in gone.of(&["column_removed"]) {
                let change = gone.change(at);
                let column = change["column"].as_str().unwrap_or_default();
                let column = excel::coordinate(&format!("{column}1"))?.0;
                removed.insert((gone.sheet(change), column), at);
            }
            self.lost(turned, removed.len(), |(sheet, _, column)| {
                removed.get(&(sheet.clone(), *column)).copied()
            })?;
        }
        Ok(())
    }

    fn removed(&mut self) -> Result<()> {
        self.matched(
            &["row_removed"],
            |side, change| {
                let first = change["cells"][0][0].as_str().unwrap_or_default();
                Ok(Some((side.sheet(change), first.to_owned())))
            },
            |_, _| true,
        )?;
        for turned in [false, true] {
            let gone = if turned { &self.b } else { &self.a };
            type Span = (u32, u32, usize);
            let mut removed: HashMap<(String, u32), Vec<Span>> = HashMap::default();
            for at in gone.of(&["row_removed"]) {
                let change = gone.change(at);
                let row = u32::try_from(change["row"].as_u64().unwrap_or_default())?;
                // Of tables side by side, the row of one alone is gone.
                let mut span = (1, u32::MAX);
                if change["columns"].is_string() {
                    let mut columns = vec![];
                    for cell in change["cells"].as_array().into_iter().flatten() {
                        columns.push(excel::coordinate(string(&cell[0])?)?.0);
                    }
                    let first = columns.iter().min().copied().unwrap_or(1);
                    span = (first, columns.iter().max().copied().unwrap_or(first));
                }
                let spans = removed.entry((gone.sheet(change), row)).or_default();
                spans.push((span.0, span.1, at));
            }
            self.lost(turned, removed.len(), |(sheet, row, column)| {
                let spans = removed.get(&(sheet.clone(), *row))?;
                let own = spans
                    .iter()
                    .find(|span| span.0 <= *column && *column <= span.1);
                own.map(|span| span.2)
            })?;
        }
        Ok(())
    }

    /// Tells what one removed (`a`, or `b` when `turned`) while the other
    /// changed a cell of it; `of` gives the removal a cell of the base is in.
    fn lost(
        &mut self,
        turned: bool,
        removals: usize,
        of: impl Fn(&Place) -> Option<usize>,
    ) -> Result<()> {
        if removals == 0 {
            return Ok(());
        }
        let kept = if turned { &self.a } else { &self.b };
        let mut changed: BTreeMap<usize, Vec<At>> = BTreeMap::new();
        for (place, at) in kept.cells()? {
            if let Some(removal) = of(&place)
                && !follows(kept.cell(at))
            {
                changed.entry(removal).or_default().push(at);
            }
        }
        let mut told = vec![];
        for (removal, cells) in changed {
            let (gone, kept) = match turned {
                false => (&mut self.a, &self.b),
                true => (&mut self.b, &self.a),
            };
            let changes: Vec<&Value> = cells.iter().map(|at| kept.cell(*at)).collect();
            let row = kept.change(cells[0].item);
            let mut other = json!({"kind":"row_changed","sheet":row["sheet"],"changes":changes});
            let Some(change) = gone.changes[removal].take() else {
                continue;
            };
            if change["kind"] == "row_removed" {
                other["row"] = row["row"].clone();
            }
            let mut item = json!({"kind":change["kind"],"sheet":change["sheet"]});
            for key in ["row", "column", "cells", "group"] {
                if let Some(value) = change.get(key) {
                    item[key] = value.clone();
                }
            }
            (item["a"], item["b"]) = if turned {
                (other, change)
            } else {
                (change, other)
            };
            self.conflicts.push(item);
            told.extend(cells);
        }
        let kept = if turned { &mut self.a } else { &mut self.b };
        taken(kept, &told);
        Ok(())
    }

    /// The cells both changed.
    fn cells(&mut self) -> Result<()> {
        let theirs = self.b.cells()?;
        /// The cells of a row told as agreed on, and as not.
        type Told = (Vec<At>, Vec<(At, At)>);
        let mut rows: BTreeMap<(usize, usize), (Place, Told)> = BTreeMap::new();
        let mut told = (vec![], vec![]);
        for (place, a) in self.a.cells()? {
            let Some(b) = theirs.get(&place).copied() else {
                continue;
            };
            let agreed = self.a.now(a) == self.b.now(b);
            // A total is another wherever the two changed what it adds up.
            if !agreed && (follows(self.a.cell(a)) || follows(self.b.cell(b))) {
                continue;
            }
            let row = rows
                .entry((a.item, b.item))
                .or_insert_with(|| (place, Default::default()));
            if agreed {
                let sheet = &self.b.change(b.item)["sheet"];
                self.agreed.insert(cell_named(sheet, self.b.cell(b)));
                row.1.0.push(a);
            } else {
                row.1.1.push((a, b));
            }
            told.0.push(a);
            told.1.push(b);
        }
        for ((a, b), ((sheet, row, _), (agreed, differ))) in rows {
            if !agreed.is_empty() {
                let mut item = self.a.change(a).clone();
                item["kind"] = json!("row_changed");
                item["changes"] = agreed.iter().map(|at| self.a.cell(*at).clone()).collect();
                self.both.push(item);
            }
            if differ.is_empty() {
                continue;
            }
            let mut item = json!({"kind":"row_changed","sheet":sheet,"row":row});
            if let Some(row) = self.rows.get(&(sheet.as_str(), row))
                && row.cells.len() > 1
            {
                let cells = row.cells.iter().map(|(_, cell)| *cell);
                item["cells"] = self.base.listed(cells);
            }
            if let Some(group) = self.a.change(a).get("group") {
                item["group"] = group.clone();
            }
            let mut sides = [vec![], vec![]];
            for (a, b) in &differ {
                let mut cells = [self.a.cell(*a).clone(), self.b.cell(*b).clone()];
                if cells[0]["after"] == cells[1]["after"] {
                    // Shown alike, they differ in what is not shown.
                    for (cell, now) in cells.iter_mut().zip([self.a.now(*a), self.b.now(*b)]) {
                        if let Some(value) = now.0 {
                            cell["after"] = serde_json::from_str(&value)?;
                        }
                    }
                }
                let [a, b] = cells;
                sides[0].push(a);
                sides[1].push(b);
            }
            let [ours, theirs] = sides;
            for (name, side, at, cells) in [(A, &self.a, a, ours), (B, &self.b, b, theirs)] {
                let row = side.change(at);
                item[name] = json!({"kind":"row_changed","sheet":row["sheet"],"row":row["row"],
                    "changes":cells});
            }
            self.conflicts.push(item);
        }
        taken(&mut self.a, &told.0);
        taken(&mut self.b, &told.1);
        Ok(())
    }

    /// The rows, columns and sheets both added.
    fn added(&mut self) -> Result<()> {
        // Those that hold the same first, then those of one name.
        let mut whole: HashMap<(String, Vec<Option<String>>), Vec<usize>> = HashMap::default();
        for at in self.b.of(&["row_added", "column_added"]).into_iter().rev() {
            let place = self.b.sheet(self.b.change(at));
            let kind = self.b.change(at)["kind"].to_string();
            let held = self.b.listed(at);
            whole.entry((kind + &place, held)).or_default().push(at);
        }
        for at in self.a.of(&["row_added", "column_added"]) {
            let place = self.a.sheet(self.a.change(at));
            let kind = self.a.change(at)["kind"].to_string();
            let held = self.a.listed(at);
            if let Some(other) = whole.get_mut(&(kind + &place, held)).and_then(Vec::pop) {
                self.pair(at, other, true);
            }
        }
        let mut named: HashMap<(String, String), Vec<usize>> = HashMap::default();
        for at in self.b.of(&["row_added"]).into_iter().rev() {
            if let Some(name) = self.b.name(at)? {
                let sheet = self.b.sheet(self.b.change(at));
                named.entry((sheet, name)).or_default().push(at);
            }
        }
        for at in self.a.of(&["row_added"]) {
            if let Some(name) = self.a.name(at)? {
                let sheet = self.a.sheet(self.a.change(at));
                if let Some(other) = named.get_mut(&(sheet, name)).and_then(Vec::pop) {
                    let agreed = self.numbered_apart(at, other)?;
                    self.pair(at, other, agreed);
                }
            }
        }
        self.matched(
            &["column_added"],
            |side, change| {
                let heading = change["cells"][0][1].as_str().map(str::to_owned);
                Ok(heading.map(|heading| (side.sheet(change), heading)))
            },
            |_, _| false,
        )?;
        let (ours, theirs) = (self.a.version, self.b.version);
        let whole = |version: &Version, name: &Value| -> Vec<(String, String)> {
            let sheets = version.sheets.iter().filter(|sheet| sheet["name"] == *name);
            let cells = sheets.flat_map(|sheet| sheet.cells.iter());
            cells
                .filter(|cell| holds(*cell))
                .map(|cell| (cell.address().to_owned(), key(cell)))
                .collect()
        };
        self.matched(
            &["sheet_added"],
            |_, change| Ok(change["sheet"].as_str().map(str::to_owned)),
            |a, b| whole(ours, &a["sheet"]) == whole(theirs, &b["sheet"]),
        )
    }

    /// Whether the rows added, `a` and `b`, differ in the numbers of the rows
    /// alone: each has the one that follows on the row above it there.
    fn numbered_apart(&mut self, a: usize, b: usize) -> Result<bool> {
        let (ours, theirs) = (self.a.listed(a), self.b.listed(b));
        if ours.len() != theirs.len() {
            return Ok(false);
        }
        for at in 0..ours.len() {
            if ours[at] != theirs[at] && !(self.a.counts(a, at)? && self.b.counts(b, at)?) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The comments, shapes and pictures, and the columns put elsewhere or
    /// numbered anew.
    fn others(&mut self) -> Result<()> {
        let after = |a: &Value, b: &Value| a["after"] == b["after"];
        self.matched(
            &["comment_added", "comment_changed", "comment_removed"],
            |side, change| {
                let sheet = change["sheet"].as_str().unwrap_or_default();
                if let Some(earlier) = change["cell_before"].as_str() {
                    let (column, row) = excel::coordinate(earlier)?;
                    return Ok(Some((side.back.sheet(sheet).to_owned(), row, column)));
                }
                let (column, row) = excel::coordinate(string(&change["cell"])?)?;
                Ok(Some(side.back.place(sheet, row, column)))
            },
            after,
        )?;
        self.matched(
            &["shape_changed", "shape_removed"],
            |side, change| Ok(Some((side.sheet(change), change["before"].to_string()))),
            after,
        )?;
        self.matched(
            &["shape_added"],
            |side, change| Ok(Some((side.sheet(change), change["after"].to_string()))),
            after,
        )?;
        self.matched(
            &["picture_removed"],
            |_, change| Ok(Some(change.to_string())),
            |_, _| true,
        )?;
        self.matched(
            &["picture_added"],
            |side, change| {
                let mut pictures = side.version.pictures.iter();
                let own = pictures.find(|picture| {
                    let mut place = picture.place.as_object().into_iter().flatten();
                    place.all(|(key, value)| change[key] == *value)
                });
                Ok(own.map(|picture| (change["sheet"].to_string(), picture.sha256.clone())))
            },
            |_, _| true,
        )?;
        self.matched(
            &["column_moved", "column_renumbered"],
            |_, change| Ok(Some(change.to_string())),
            |_, _| true,
        )
    }
}

/// Takes the cells `told` out of what one changed, and with the last of them
/// the row, unless it moved too.
fn taken(side: &mut Side<'_>, told: &[At]) {
    let mut by_row: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for at in told {
        by_row.entry(at.item).or_default().insert(at.change);
    }
    for (item, cells) in by_row {
        let Some(row) = &mut side.changes[item] else {
            continue;
        };
        let changes = row["changes"].as_array_mut();
        let left: Vec<Value> = changes
            .into_iter()
            .flat_map(std::mem::take)
            .enumerate()
            .filter(|(at, _)| !cells.contains(at))
            .map(|(_, change)| change)
            .collect();
        if !left.is_empty() {
            row["changes"] = json!(left);
        } else if row["kind"] == "row_moved" {
            if let Some(row) = row.as_object_mut() {
                row.remove("changes");
            }
        } else {
            side.changes[item] = None;
        }
    }
}

/// The change without the cells that differ for what others hold, none when
/// nothing else is left of it: what is told of a change a merge does not hold.
fn edited(mut change: Value) -> Option<Value> {
    if change["kind"] == "column_renumbered" {
        return None;
    }
    if let Some(cells) = change.get_mut("changes").and_then(Value::as_array_mut) {
        cells.retain(|cell| !follows(cell));
        if cells.is_empty() {
            if change["kind"] == "row_changed" {
                return None;
            }
            change.as_object_mut()?.remove("changes");
        }
    }
    Some(change)
}

/// What a version made of several branches holds of each.
pub(in crate::documents) struct Merged {
    /// What no branch changed so: changes of the common version made when the
    /// branches were put together.
    pub made: Vec<Value>,
    /// The branches in the order given.
    pub branches: Vec<Branch>,
}

/// What a merge holds of the changes a branch made of the common version.
#[derive(Default)]
pub(in crate::documents) struct Branch {
    /// How many it holds as they are.
    pub taken: usize,
    /// Those it does not hold (`merge`: `lost`), and those of what it holds
    /// something else in (`replaced`, with what that is under `instead` and,
    /// where that is of another branch, which one it is, by its place among
    /// them, under `from`).
    pub others: Vec<Value>,
}

/// Compares what `merge` changed of `common` with what the branches did.
fn merged(
    common: &Version,
    branches: Vec<(&Version, Compared)>,
    (merge, changed): (&Version, Compared),
) -> Result<Merged> {
    let mut held = vec![];
    let mut out = vec![];
    for (branch, compared) in branches {
        let ours = Side::new(branch, compared.changes, &compared.course);
        let theirs = Side::new(merge, changed.changes.clone(), &changed.course);
        let mut told = ThreeWay::new(common, ours, theirs)?;
        told.run()?;
        told.moves(&changed.changes)?;
        let mut branch = Branch {
            taken: told.both.len(),
            others: vec![],
        };
        for mut conflict in told.conflicts {
            let (mut change, instead) = (conflict["a"].take(), conflict["b"].take());
            // The changes in a sheet that is gone are each told as lost.
            if change["kind"] == "sheet_changed" {
                continue;
            }
            for key in ["sheet", "cells", "group"] {
                if change.get(key).is_none() && conflict.get(key).is_some() {
                    change[key] = conflict[key].take();
                }
            }
            change["merge"] = json!("replaced");
            change["instead"] = instead;
            branch.others.push(change);
        }
        let left = told.a.changes.into_iter().flatten().filter_map(edited);
        branch.others.extend(left.map(|mut change| {
            change["merge"] = json!("lost");
            change
        }));
        held.push(told.agreed);
        out.push(branch);
    }
    for (at, branch) in out.iter_mut().enumerate() {
        let of = |name: &str| {
            let mut held = held.iter().enumerate();
            held.find(|(other, held)| *other != at && held.contains(name))
                .map(|(other, _)| other)
        };
        for change in &mut branch.others {
            let Some(instead) = change.get_mut("instead") else {
                continue;
            };
            let sheet = instead["sheet"].clone();
            let whole = of(&instead.to_string());
            match instead.get_mut("changes").and_then(Value::as_array_mut) {
                Some(cells) => {
                    for cell in cells {
                        if let Some(other) = of(&cell_named(&sheet, cell)) {
                            cell["from"] = json!(other);
                        }
                    }
                }
                None => {
                    if let Some(other) = whole {
                        instead["from"] = json!(other);
                    }
                }
            }
        }
    }
    let held = |name: &str| held.iter().any(|held| held.contains(name));
    let mut made = vec![];
    for mut change in changed.changes {
        if held(&change.to_string()) {
            continue;
        }
        if change["kind"] == "row_moved" && held(&move_named(&change)) {
            change["kind"] = json!("row_changed");
        }
        let sheet = change["sheet"].clone();
        if let Some(cells) = change.get_mut("changes").and_then(Value::as_array_mut) {
            cells.retain(|cell| !held(&cell_named(&sheet, cell)));
        }
        let left = change["changes"]
            .as_array()
            .is_some_and(|cells| !cells.is_empty());
        match change["kind"].as_str() {
            Some("row_changed") if !left => continue,
            Some("row_moved") if !left => {
                change
                    .as_object_mut()
                    .map(|change| change.remove("changes"));
            }
            _ => {}
        }
        made.push(change);
    }
    Ok(Merged {
        made,
        branches: out,
    })
}

impl ThreeWay<'_> {
    /// Takes the rows and columns both put elsewhere, and those both numbered
    /// anew, as agreed on: where they are now differs with what else each
    /// added. `all` holds the changes of the second as they were.
    fn moves(&mut self, all: &[Value]) -> Result<()> {
        let of = |side: &Side<'_>, change: &Value| -> Option<(String, String)> {
            let of = match change["kind"].as_str()? {
                "row_moved" => &change["row_before"],
                "column_moved" => &change["column_before"],
                // Not by its column, which another added before it shifts.
                "column_renumbered" => &change["heading"],
                _ => return None,
            };
            let kind = change["kind"].as_str()?;
            Some((side.sheet(change), format!("{kind} {of}")))
        };
        let theirs: HashMap<_, _> = all
            .iter()
            .filter_map(|change| Some((of(&self.b, change)?, change)))
            .collect();
        for at in 0..self.a.changes.len() {
            let Some(ours) = &self.a.changes[at] else {
                continue;
            };
            let Some(other) = of(&self.a, ours).and_then(|name| theirs.get(&name)) else {
                continue;
            };
            if other["kind"] != "row_moved" {
                self.agreed.insert(other.to_string());
                self.both.extend(self.a.changes[at].take());
                continue;
            }
            self.agreed.insert(move_named(other));
            let mut change = ours.clone();
            let cells = change.as_object_mut().and_then(|row| row.remove("changes"));
            self.both.push(change);
            self.a.changes[at] = cells.map(|cells| {
                let mut left = ours.clone();
                left["kind"] = json!("row_changed");
                left["changes"] = cells;
                left
            });
        }
        Ok(())
    }
}

impl Store {
    /// What `merge`, made from the versions `branches`, holds of what each
    /// changed of `common`, which they came from, and what it changed itself.
    pub(in crate::documents) fn merged(
        &self,
        common: &Opened,
        branches: &[&Opened],
        merge: &Opened,
        kept: usize,
    ) -> Result<Merged> {
        let limits = self.asset_limits()?;
        let config = hash(&fs::read(under(&self.arp, "config.yml")?)?);
        let all: Vec<&&Opened> = [&common]
            .into_iter()
            .chain(branches)
            .chain([&merge])
            .collect();
        let formats: Vec<String> = all
            .iter()
            .map(|original| extension(&original.path))
            .collect();
        let hashes: Vec<&str> = all.iter().map(|original| original.hash.as_str()).collect();
        let changed = self.compared(common, merge, kept)?;
        let mut of = vec![];
        for branch in branches {
            of.push(self.compared(common, branch, kept)?);
        }
        let inputs = json!({"merge":hashes,"formats":formats,"config":config});
        let mut found = self.cached_result("compare", &inputs, kept, || {
            let mut read = vec![];
            for (branch, compared) in branches.iter().zip(of) {
                read.push((branch.version(&limits)?, compared));
            }
            let told = merged(
                common.version(&limits)?,
                read,
                (merge.version(&limits)?, changed),
            )?;
            let branches = told.branches.into_iter();
            let branches = branches.map(|branch| json!([branch.taken, branch.others]));
            Ok(json!({"made":told.made,"branches":branches.collect::<Vec<_>>()}))
        })?;
        let branches: Vec<(usize, Vec<Value>)> = serde_json::from_value(found["branches"].take())?;
        Ok(Merged {
            made: serde_json::from_value(found["made"].take())?,
            branches: branches
                .into_iter()
                .map(|(taken, others)| Branch { taken, others })
                .collect(),
        })
    }

    /// What the originals `a` and `b` each changed of `base`, which both came
    /// from: `changes`, each with whose it is (`side`): of `a` or `b` alone,
    /// made by both alike, or made by both of one thing in two ways, which
    /// holds what each made. Nothing but a cache is written.
    pub fn compare_with_base(&self, base: &Path, a: &Path, b: &Path) -> Result<Value> {
        let mut opened = vec![];
        for path in [base, a, b] {
            let (path, id) = self.resolve(path)?;
            ensure!(path.is_file(), "compare takes originals, not folders: {id}");
            ensure!(
                opened.iter().all(|known: &Opened| known.id != id),
                "{id} is given twice: name the two originals to compare, and with --base the one both came from"
            );
            opened.push(self.opened(&path, &id)?);
        }
        let [base, a, b] = &opened[..] else {
            bail!("three originals are compared");
        };
        let limits = self.asset_limits()?;
        let config = hash(&fs::read(under(&self.arp, "config.yml")?)?);
        let formats = [base, a, b].map(|original| extension(&original.path));
        // The two comparisons are kept too, beside what is made of them.
        let sides = [
            self.compared(base, a, result_cache::KEPT)?,
            self.compared(base, b, result_cache::KEPT)?,
        ];
        let mut result = json!({"base":base.id,"a":a.id,"b":b.id});
        let unchanged: Vec<String> = [a, b]
            .iter()
            .zip(&sides)
            .filter_map(|(original, side)| Some(format!("{}: {}", original.id, side.detail?)))
            .collect();
        if !unchanged.is_empty() {
            result["detail"] = json!(unchanged.join(" "));
        }
        let inputs = json!({"formats":formats,"base":base.hash,"a":a.hash,"b":b.hash,
            "config":config});
        result["changes"] = self.cached_result("compare", &inputs, result_cache::KEPT, || {
            let [ours, theirs] = sides;
            let ours = Side::new(a.version(&limits)?, ours.changes, &ours.course);
            let theirs = Side::new(b.version(&limits)?, theirs.changes, &theirs.course);
            let told = ThreeWay::new(base.version(&limits)?, ours, theirs)?.told()?;
            Ok(Value::Array(told))
        })?;
        Ok(result)
    }
}

/// How many changes of each kind there are of each side.
pub fn sides_counted(changes: &[Value]) -> Value {
    let mut counts = json!({});
    for side in [CONFLICT, BOTH, A, B] {
        let own: Vec<Value> = changes
            .iter()
            .filter(|change| change["side"] == side)
            .map(|change| json!({"kind":change["kind"]}))
            .collect();
        if !own.is_empty() {
            counts[side] = changes_counted(&own);
        }
    }
    counts
}

/// What [`Store::compare_with_base`] gives as a report to read: what the two
/// do not agree on first, then what both made, then what each made alone.
pub fn three_way_report(result: &Value) -> Result<String> {
    let mut out = format!(
        "# 変更内容\n\n- 元の版: {}\n- A: {}\n- B: {}\n",
        text(&result["base"]),
        text(&result["a"]),
        text(&result["b"])
    );
    if let Some(detail) = result["detail"].as_str() {
        out.push_str(&format!("\n{}\n", escaped(detail)));
    }
    let changes = array(&result["changes"])?;
    let of = |side: &str| -> Vec<Value> {
        let own = changes.iter().filter(|change| change["side"] == side);
        own.cloned().collect()
    };
    let conflicts = of(CONFLICT);
    out.push_str("\n## AとBで異なる変更（衝突）\n");
    if conflicts.is_empty() {
        out.push_str("\nありません。\n");
    } else {
        out.push_str("\n| シート | 対象 | 版 | 変更 | その版での場所 | 項目 | 変更前 | 変更後 |\n|---|---|---|---|---|---|---|---|\n");
    }
    for item in &conflicts {
        let of = row_named(&item["group"], &item["cells"]);
        for (name, side) in [("A", &item["a"]), ("B", &item["b"])] {
            let lines = match side["kind"].as_str() {
                Some("sheet_changed") => vec![Told {
                    change: "シートの中の変更".to_owned(),
                    place: String::new(),
                    heading: String::new(),
                    before: String::new(),
                    after: format!("{}件", side["changes"]),
                }],
                _ => told(side)?,
            };
            for line in lines {
                out.push_str(&format!(
                    "| {} | {of} | {name} | {} | {} | {} | {} | {} |\n",
                    text(&item["sheet"]),
                    line.change,
                    line.place,
                    line.heading,
                    line.before,
                    line.after
                ));
            }
        }
    }
    for (side, title) in [
        (BOTH, "AとBの両方にある同じ変更"),
        (A, "Aだけの変更"),
        (B, "Bだけの変更"),
    ] {
        out.push_str(&format!("\n## {title}\n"));
        let own = of(side);
        if own.is_empty() {
            out.push_str("\nありません。\n");
        }
        out.push_str(&changes_by_sheet(&own, "###")?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::super::test_project::*;
    use super::*;
    use crate::excel::test_workbook::Package;

    type Rows<'a> = Vec<Vec<&'a str>>;

    fn sheet(rows: &Rows<'_>) -> String {
        let mut all = vec![];
        for (y, row) in rows.iter().enumerate() {
            for (x, text) in row.iter().enumerate().filter(|(_, text)| !text.is_empty()) {
                let column = excel::column_name(x as u32 + 1).unwrap();
                all.push((format!("{column}{}", y + 1), *text));
            }
        }
        let all: Vec<(&str, &str)> = all.iter().map(|(a, b)| (a.as_str(), *b)).collect();
        cells(&all)
    }

    fn compared(base: Package, a: Package, b: Package) -> Value {
        let project = Project::empty();
        let files = [("元.xlsx", base), ("甲.xlsx", a), ("乙.xlsx", b)];
        for (id, package) in &files {
            fs::write(project.original(id), package.bytes()).unwrap();
        }
        let [base, a, b] = files.map(|(id, _)| PathBuf::from(id));
        project.store.compare_with_base(&base, &a, &b).unwrap()
    }

    fn rows_compared(base: &Rows<'_>, a: &Rows<'_>, b: &Rows<'_>) -> Value {
        let [base, a, b] = [base, a, b].map(|rows| book(&sheet(rows)));
        compared(base, a, b)
    }

    /// Each change as whose it is, its kind and what it is of.
    fn told(result: &Value) -> Vec<String> {
        let changes = result["changes"].as_array().unwrap().iter();
        changes
            .map(|change| {
                let place = [&change["row"], &change["column"], &change["sheet"]];
                let place = place.into_iter().find(|place| !place.is_null()).unwrap();
                format!(
                    "{} {} {}",
                    change["side"].as_str().unwrap(),
                    change["kind"].as_str().unwrap(),
                    place.as_str().map_or(place.to_string(), str::to_owned)
                )
            })
            .collect()
    }

    fn table() -> Rows<'static> {
        vec![
            vec!["項目名", "型", "桁数", "説明"],
            vec!["受注番号", "文字", "10", "自動で採番する"],
            vec!["受注日", "日付", "8", "当日を初期値とする"],
            vec!["得意先", "コード", "6", "マスタから選ぶ"],
            vec!["金額", "数値", "12", "税抜で表示する"],
            vec!["納期", "日付", "7", "翌営業日とする"],
            vec!["担当者", "コード", "5", "ログイン者とする"],
        ]
    }

    #[test]
    fn each_change_is_told_as_whose_it_is() {
        let (base, mut a, mut b) = (table(), table(), table());
        // One each, one alike, one in two ways.
        a[2][3] = "翌日も選べる";
        b[5][3] = "三営業日後とする";
        a[6][2] = "9";
        b[6][2] = "9";
        a[4][2] = "14";
        b[4][2] = "16";
        // The row of the last is edited by one elsewhere too.
        b[4][3] = "税込で表示する";
        a.insert(3, vec!["倉庫", "コード", "4", "新設した"]);
        b.push(vec!["備考", "文字", "200", "社内向けに残す"]);
        let result = rows_compared(&base, &a, &b);
        assert_eq!(
            super::super::super::sides_counted(result["changes"].as_array().unwrap()),
            json!({"conflict":{"row_changed":1},"both":{"row_changed":1},
                "a":{"row_added":1,"row_changed":1},"b":{"row_added":1,"row_changed":2}})
        );
        assert_eq!(
            told(&result),
            [
                "conflict row_changed 5",
                "both row_changed 8",
                "a row_changed 3",
                "a row_added 4",
                "b row_changed 5",
                "b row_changed 6",
                "b row_added 8",
            ],
            "{result:#}"
        );
        let conflict = &result["changes"][0];
        assert_eq!(conflict["cells"][0], json!(["A5", "金額"]));
        assert_eq!(conflict["a"]["row"], 6);
        assert_eq!(conflict["a"]["changes"][0]["cell"], "C6");
        for (side, value) in [("a", "14"), ("b", "16")] {
            let change = &conflict[side]["changes"][0];
            assert_eq!(change["before"], "12", "{result:#}");
            assert_eq!(change["after"], value, "{result:#}");
            assert_eq!(conflict[side]["changes"].as_array().unwrap().len(), 1);
        }
        let report = three_way_report(&result).unwrap();
        for line in [
            "| S | 金額 / 数値 / 12 | A | 変更 | C6 (旧 C5) |",
            "| S | 金額 / 数値 / 12 | B | 変更 | C5 |",
            "## AとBの両方にある同じ変更\n\n### S\n",
            "## Aだけの変更\n\n### S\n",
        ] {
            assert!(report.contains(line), "{line}\n{report}");
        }
    }

    #[test]
    fn what_one_removed_and_the_other_edited_is_a_conflict() {
        let (base, mut a, mut b) = (table(), table(), table());
        a.remove(5);
        a.remove(2);
        b[5][3] = "三営業日後とする";
        b.remove(2);
        assert_eq!(
            told(&rows_compared(&base, &a, &b)),
            ["conflict row_removed 6", "both row_removed 3"]
        );
        // The other way round, and with a column.
        let (mut a, mut b) = (table(), table());
        a[5][3] = "三営業日後とする";
        a[1][1] = "英数字";
        b.remove(5);
        for row in &mut b {
            row.remove(1);
        }
        let result = rows_compared(&base, &a, &b);
        assert_eq!(
            told(&result),
            ["conflict column_removed B", "conflict row_removed 6"],
            "{result:#}"
        );
        assert_eq!(
            result["changes"][1]["a"]["changes"][0]["after"],
            "三営業日後とする"
        );
        assert_eq!(result["changes"][1]["b"]["kind"], "row_removed");
    }

    #[test]
    fn a_row_both_added_is_one_when_they_name_it_alike() {
        let (base, mut a, mut b) = (table(), table(), table());
        a.insert(2, vec!["倉庫", "コード", "4", "マスタにある"]);
        b.insert(4, vec!["倉庫", "コード", "4", "マスタにある"]);
        assert_eq!(told(&rows_compared(&base, &a, &b)), ["both row_added 3"]);
        b[4][3] = "手で入力する";
        assert_eq!(
            told(&rows_compared(&base, &a, &b)),
            ["conflict row_added S"]
        );
        // Alike only in what other rows hold too.
        b[4][0] = "区分";
        assert_eq!(
            told(&rows_compared(&base, &a, &b)),
            ["a row_added 3", "b row_added 5"]
        );
    }

    #[test]
    fn a_total_and_the_numbers_of_the_rows_are_no_conflict() {
        let rows = |amounts: [&'static str; 3], total: &'static str| -> String {
            let table: Rows<'_> = vec![
                vec!["No", "品名", "金額"],
                vec!["1", "りんごの箱", amounts[0]],
                vec!["2", "みかんの袋", amounts[1]],
                vec!["3", "ぶどうの房", amounts[2]],
                vec!["", "合計の金額", "=SUM(C2:C4)"],
            ];
            sheet(&table).replace("<v>0</v>", &format!("<v>{total}</v>"))
        };
        let result = compared(
            book(&rows(["100", "200", "300"], "600")),
            book(&rows(["150", "200", "300"], "650")),
            book(&rows(["100", "200", "370"], "670")),
        );
        assert_eq!(
            told(&result),
            [
                "a row_changed 2",
                "a row_changed 5",
                "b row_changed 4",
                "b row_changed 5"
            ],
            "{result:#}"
        );
        assert_eq!(result["changes"][1]["changes"][0]["recalculated"], true);

        let numbered = |at: usize, name: &'static str, more: &'static str| -> Rows<'static> {
            let mut names = vec!["受注番号", "受注日付", "得意先名", "金額合計", "納期予定"];
            names.insert(at, name);
            if !more.is_empty() {
                names.insert(at, more);
            }
            const NUMBERS: [&str; 7] = ["1", "2", "3", "4", "5", "6", "7"];
            let rows = NUMBERS
                .iter()
                .zip(names)
                .map(|(number, name)| vec![*number, name, "説明"]);
            rows.collect()
        };
        let mut base = numbered(3, "", "");
        base.remove(3);
        for (row, number) in base.iter_mut().zip(["1", "2", "3", "4", "5"]) {
            row[0] = number;
        }
        let a = numbered(3, "倉庫番号", "");
        let b = numbered(3, "備考欄の文", "伝票の区分");
        let result = rows_compared(&base, &a, &b);
        assert!(
            told(&result)
                .iter()
                .all(|change| !change.starts_with("conflict")),
            "{result:#}"
        );
    }

    #[test]
    fn a_cell_is_of_one_place_though_columns_and_sheets_went_elsewhere() {
        let (base, mut a, mut b) = (table(), table(), table());
        for (at, row) in a.iter_mut().enumerate() {
            row.insert(1, ["必須", "要", "要", "任意", "要", "任意", "任意"][at]);
        }
        a[4][4] = "金額を示す";
        b[4][3] = "数字で示す";
        // A cell the base leaves empty, filled in by both.
        a[2].push("甲の注記");
        b[2].push("乙の注記");
        let named = |name: &str, rows: &Rows<'_>| {
            book(&cells(&[("A1", "表紙")])).and_sheet(name, worksheet(&sheet(rows)))
        };
        let result = compared(
            named("項目", &base),
            named("項目", &a),
            named("項目定義", &b),
        );
        assert_eq!(
            told(&result),
            [
                "conflict row_changed 3",
                "conflict row_changed 5",
                "a column_added B",
                "b sheet_renamed 項目定義",
            ],
            "{result:#}"
        );
        assert_eq!(result["changes"][1]["sheet"], "項目");
        assert_eq!(result["changes"][1]["a"]["changes"][0]["cell"], "E5");

        // One removed the sheet the other worked on.
        let without = book(&cells(&[("A1", "表紙")]));
        let result = compared(named("項目", &base), without, named("項目", &b));
        assert_eq!(told(&result)[0], "conflict sheet_removed 項目");
        assert_eq!(
            result["changes"][0]["b"],
            json!({"kind":"sheet_changed","changes":2})
        );
        // Not one the other left as it was.
        let without = book(&cells(&[("A1", "表紙")]));
        let result = compared(named("項目", &base), without, named("項目", &base));
        assert_eq!(told(&result), ["a sheet_removed 項目"]);
        assert!(result["detail"].as_str().unwrap().starts_with("乙.xlsx: "));
    }

    #[test]
    fn a_row_both_added_under_numbers_of_their_own_is_one() {
        let numbered = |names: &[&'static str]| -> Rows<'static> {
            let numbers = ["1", "2", "3", "4", "5", "6", "7"];
            let mut rows = vec![vec!["No", "項目名"]];
            rows.extend(names.iter().zip(numbers).map(|(name, no)| vec![no, *name]));
            rows
        };
        let base = numbered(&["受注番号", "受注日", "得意先", "金額"]);
        let a = numbered(&["受注番号", "受注日", "得意先", "金額", "備考"]);
        let b = numbered(&["受注番号", "受注日", "得意先", "金額", "倉庫", "備考"]);
        let result = rows_compared(&base, &a, &b);
        assert_eq!(
            told(&result),
            ["both row_added 6", "b row_added 6"],
            "{result:#}"
        );
    }
}
