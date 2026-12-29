//! The changes of a document through its versions, as `documents history`
//! tells them: what each version changed of the one it was made from, or,
//! read together, what became of each row. Of a version made of several
//! branches it tells what that changed itself and what of the branches it
//! does not hold. The history is no record of its own: it is read from the
//! originals each time, so it cannot disagree with them.
use super::compare::{
    Back, Compared, Course, Opened, Place, changes_by_sheet, changes_counted, escaped, row_named,
    told,
};
use super::versions::Descent;
use super::*;
use foldhash::HashSet;

/// How a history lists the changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum By {
    /// What each version changed, one version after another.
    Version,
    /// What became of each row that changed, in the order of the last
    /// version.
    Row,
}

/// The number of no row: a place that is of a sheet.
const NO_ROW: u32 = 0;

/// What a change is of: a row, a sheet for what it holds beside its rows, or
/// with none the whole document.
type Spot = Option<Place>;

/// Where a spot is looked for, by its sheet and row. Two tables side by side
/// may each have a row there.
type SpotKey = (Option<String>, u32);

fn spot_key(spot: &Spot) -> SpotKey {
    match spot {
        Some(place) => (Some(place.sheet.clone()), place.row),
        None => (None, NO_ROW),
    }
}

/// Whether two rows of one number are of one table.
fn one_table(known: &Place, new: &Place) -> bool {
    match (known.columns, new.columns) {
        (Some((first, last)), _) => first <= new.column && new.column <= last,
        (None, Some((first, last))) => first <= known.column && known.column <= last,
        (None, None) => true,
    }
}

/// Rows by their sheet and number.
type Rows = HashMap<(String, u32), Vec<Place>>;

fn holds(rows: &Rows, place: &Place) -> bool {
    let rows = rows.get(&(place.sheet.clone(), place.row));
    rows.is_some_and(|rows| rows.iter().any(|row| one_table(row, place)))
}

/// Where the rows of a version (`from`) are in one made from it (`to`).
struct Step {
    from: usize,
    to: usize,
    course: Course,
    back: Back,
    /// The rows only the earlier has, the rows only the later has and the
    /// sheets only the later has.
    removed: Rows,
    added: Rows,
    sheets_added: HashSet<String>,
}

impl Step {
    fn new(from: usize, to: usize, changes: &[Value], course: Course) -> Result<Self> {
        let mut step = Self {
            from,
            to,
            back: Back::new(&course),
            course,
            removed: Rows::default(),
            added: Rows::default(),
            sheets_added: HashSet::default(),
        };
        for change in changes {
            let rows = match change["kind"].as_str() {
                Some("row_removed") => &mut step.removed,
                Some("row_added") => &mut step.added,
                Some("sheet_added") => {
                    let sheet = string(&change["sheet"])?;
                    step.sheets_added.insert(sheet.to_owned());
                    continue;
                }
                _ => continue,
            };
            if let Some(place) = spot_of(change)? {
                let key = (place.sheet.clone(), place.row);
                rows.entry(key).or_default().push(place);
            }
        }
        Ok(step)
    }

    /// Where it is in the later version, none for the outer when it is gone.
    fn later(&self, spot: &Spot) -> Option<Spot> {
        let Some(place) = spot else {
            return Some(None);
        };
        if place.row == NO_ROW {
            let sheet = self.course.sheet(&place.sheet)?;
            return Some(Some(Place {
                sheet,
                ..place.clone()
            }));
        }
        if holds(&self.removed, place) {
            return None;
        }
        self.course.follow(place).map(Some)
    }

    /// Where it is in the earlier version, none for the outer when it was not
    /// there: what is there comes back to where it is told of now.
    fn earlier(&self, spot: &Spot) -> Option<Spot> {
        let Some(place) = spot else {
            return Some(None);
        };
        if self.sheets_added.contains(&place.sheet) || holds(&self.added, place) {
            return None;
        }
        let earlier = match place.row {
            NO_ROW => Place {
                sheet: self.back.sheet(&place.sheet).to_owned(),
                ..place.clone()
            },
            _ => self.back.follow(place),
        };
        let earlier = Some(earlier);
        let again = self.later(&earlier)?;
        (spot_key(&again) == spot_key(spot)).then_some(earlier)
    }
}

/// The changes gathered by what they are of, in whichever versions.
#[derive(Default)]
struct Gathered {
    /// The changes of each, in the order they were put.
    changes: Vec<Vec<Value>>,
    /// The one each was found to be one with, itself where none.
    joined: Vec<usize>,
    /// What is told of a place in each version.
    at: Vec<HashMap<SpotKey, Vec<(Spot, usize)>>>,
    /// The sheets of each version, in their order.
    order: Vec<Vec<String>>,
}

/// Whether a change is told where it was in the earlier version.
fn of_earlier(change: &Value) -> bool {
    matches!(
        change["kind"].as_str(),
        Some("row_removed" | "column_removed" | "sheet_removed" | "shape_removed")
            | Some("picture_removed")
    ) || (change["cell"].is_null() && change["cell_before"].is_string())
}

/// What a change is of, where it tells it.
fn spot_of(change: &Value) -> Result<Spot> {
    let Some(sheet) = change["sheet"].as_str() else {
        return Ok(None);
    };
    let whole = |row, column, columns| Place {
        sheet: sheet.to_owned(),
        row,
        column,
        columns,
    };
    let own = change["cell"].as_str().or(change["cell_before"].as_str());
    // A cell cleared may be told by where it was alone.
    let cleared = &change["changes"][0];
    let first = [
        &cleared["cell"],
        &cleared["cell_before"],
        &change["cells"][0][0],
    ];
    let address = own.or_else(|| first.iter().find_map(|address| address.as_str()));
    let (column, row) = match address {
        Some(address) => excel::coordinate(address)?,
        None => (1, NO_ROW),
    };
    let row = match (change["row"].as_u64(), own) {
        (Some(row), _) => u32::try_from(row)?,
        (None, Some(_)) => row,
        // The cells of a column are not one row.
        (None, None) => return Ok(Some(whole(NO_ROW, 1, None))),
    };
    let columns = match change["columns"].as_str().and_then(|of| of.split_once(':')) {
        Some((first, last)) => Some((
            excel::coordinate(&format!("{first}1"))?.0,
            excel::coordinate(&format!("{last}1"))?.0,
        )),
        None => None,
    };
    Ok(Some(whole(row, column, columns)))
}

impl Gathered {
    fn new(versions: usize) -> Self {
        Self {
            at: (0..versions).map(|_| HashMap::default()).collect(),
            order: vec![vec![]; versions],
            ..Self::default()
        }
    }

    /// The one `item` was found to be one with.
    fn one(&self, mut item: usize) -> usize {
        while self.joined[item] != item {
            item = self.joined[item];
        }
        item
    }

    /// Tells that `item` is at `spot` in a version: one with what is told of
    /// it there already.
    fn join(&mut self, version: usize, spot: Spot, item: usize) {
        let known = self.at[version].entry(spot_key(&spot)).or_default();
        let same = known.iter().find(|(known, _)| match (known, &spot) {
            (Some(known), Some(new)) => one_table(known, new),
            _ => true,
        });
        match same.map(|(_, other)| *other) {
            Some(other) => {
                let (a, b) = (self.one(item), self.one(other));
                self.joined[a.max(b)] = a.min(b);
            }
            None => known.push((spot, item)),
        }
    }

    /// Adds a change the version `number` made of the version `before`, told
    /// where it is in one of the two versions.
    fn put(&mut self, number: usize, before: usize, after: usize, mut change: Value) -> Result<()> {
        let version = if of_earlier(&change) { before } else { after };
        let spot = spot_of(&change)?;
        change["version"] = json!(number);
        let item = self.changes.len();
        self.changes.push(vec![change]);
        self.joined.push(item);
        self.join(version, spot, item);
        Ok(())
    }

    /// What is told of a version, in one order on every page.
    fn spots(&self, version: usize) -> Vec<(Spot, usize)> {
        let mut spots: Vec<_> = self.at[version].values().flatten().cloned().collect();
        spots.sort_by_cached_key(|(spot, item)| (*item, spot_key(spot)));
        spots
    }

    /// Follows what is told of through `steps`, in the order of the versions
    /// they lead to: back to where it was first, then to wherever it went.
    /// What two branches changed of one row meets in the version they share.
    fn follow(&mut self, steps: &[Step]) {
        for step in steps.iter().rev() {
            for (spot, item) in self.spots(step.to) {
                if let Some(earlier) = step.earlier(&spot) {
                    self.join(step.from, earlier, item);
                }
            }
        }
        for step in steps {
            for (spot, item) in self.spots(step.from) {
                if let Some(later) = step.later(&spot) {
                    self.join(step.to, later, item);
                }
            }
        }
    }

    /// What became of each, the rows of the last version in their order,
    /// each sheet's after what is told of the sheet, and those of sheets
    /// removed last but for what is told of the whole document.
    fn listed(mut self, steps: &[Step]) -> Vec<Value> {
        self.follow(steps);
        let last = self.at.len() - 1;
        // Where each is in each version that has it.
        let mut held: Vec<HashMap<usize, Spot>> = vec![];
        for version in 0..self.at.len() {
            let mut own = HashMap::default();
            for (spot, item) in self.spots(version) {
                own.entry(self.one(item)).or_insert(spot);
            }
            held.push(own);
        }
        // The first version that no longer had what the last has not, and the
        // one it was made from.
        let mut removed: HashMap<usize, (usize, usize)> = HashMap::default();
        for step in steps {
            for item in held[step.from].keys() {
                if !held[step.to].contains_key(item) && !held[last].contains_key(item) {
                    removed.entry(*item).or_insert((step.to + 1, step.from));
                }
            }
        }
        let mut changes: BTreeMap<usize, Vec<Value>> = BTreeMap::new();
        for (item, own) in std::mem::take(&mut self.changes).into_iter().enumerate() {
            changes.entry(self.one(item)).or_default().extend(own);
        }
        let order: HashMap<&str, usize> = self.order[last]
            .iter()
            .enumerate()
            .map(|(at, sheet)| (sheet.as_str(), at))
            .collect();
        let mut told: Vec<Told> = changes
            .into_iter()
            .map(|(item, mut changes)| {
                changes.sort_by_key(|change| change["version"].as_u64());
                let removed = removed.get(&item);
                let at = removed.map_or(last, |(_, from)| *from);
                Told {
                    spot: held[at].remove(&item).flatten(),
                    removed: removed.map(|(number, _)| *number),
                    changes,
                }
            })
            .collect();
        told.sort_by_cached_key(|told| {
            let (sheet, row) = spot_key(&told.spot);
            let gone = told.removed.is_some() && row == NO_ROW;
            let at = match &sheet {
                Some(sheet) if !gone => order.get(sheet.as_str()).copied(),
                Some(_) => None,
                None => return (usize::MAX, sheet, row, 0),
            };
            let column = told.spot.as_ref().map_or(0, |place| place.column);
            (at.unwrap_or(usize::MAX - 1), sheet, row, column)
        });
        told.into_iter().map(Told::item).collect()
    }
}

/// What became of a row, or of what a sheet or the document holds beside its
/// rows, through the versions.
struct Told {
    /// Where it is in the last version, or was when it was removed.
    spot: Spot,
    /// The version that removed it.
    removed: Option<usize>,
    changes: Vec<Value>,
}

impl Told {
    fn item(self) -> Value {
        let (sheet, row) = spot_key(&self.spot);
        let mut item = json!({});
        if let Some(sheet) = sheet {
            item["sheet"] = json!(sheet);
        }
        if row != NO_ROW {
            item["row"] = json!(row);
        }
        if let Some(removed) = self.removed {
            item["removed"] = json!(removed);
        }
        let mut changes = self.changes;
        // The row as the last change of it tells it, unless that is one that
        // lists it itself.
        let mut cells: Option<Value> = None;
        for change in &mut changes {
            let kept = change.get("merge").is_none();
            match change["kind"].as_str() {
                Some("row_changed" | "row_moved") => {
                    let own = change.as_object_mut();
                    let own = own.and_then(|change| change.remove("cells"));
                    // One a merge does not hold tells the row as it is not.
                    if own.is_some() && (kept || cells.is_none()) {
                        cells = own;
                    }
                }
                Some("row_added" | "row_removed") if kept => cells = None,
                _ => {}
            }
            // The group the row is in, as the last change tells it.
            if let Some(change) = change.as_object_mut()
                && let Some(own) = change.remove("group")
            {
                item["group"] = own;
            }
            // Told once where the row is still where it was changed.
            for key in ["sheet", "row"] {
                if change.get(key).is_some()
                    && change[key] == item[key]
                    && let Some(change) = change.as_object_mut()
                {
                    change.remove(key);
                }
            }
        }
        if let Some(cells) = cells {
            item["cells"] = cells;
        }
        item["changes"] = json!(changes);
        item
    }
}

/// For each version made of several branches, the nearest version all of them
/// came from, when there is one.
fn common_versions(versions: &[Descent]) -> Vec<Option<usize>> {
    let mut common = vec![None; versions.len()];
    if versions.iter().all(|version| version.from.len() < 2) {
        return common;
    }
    // What each came from, itself among them. The versions are in order: the
    // last of those shared came from the others, or from another line of them.
    let mut came: Vec<HashSet<usize>> = vec![];
    for (at, version) in versions.iter().enumerate() {
        if let [first, others @ ..] = &version.from[..]
            && !others.is_empty()
        {
            let shared = came[*first].iter().copied();
            common[at] = shared
                .filter(|of| others.iter().all(|other| came[*other].contains(of)))
                .max();
        }
        let mut own: HashSet<usize> = HashSet::from_iter([at]);
        for base in &version.from {
            own.extend(&came[*base]);
        }
        came.push(own);
    }
    common
}

/// Told of a merge of versions no common one is recorded of.
const NO_COMMON: &str = "No version is recorded that all of these came from: the changes are told against the first of them, and those of the others not held are not told. Record what they were made from with documents versions --made.";

impl Store {
    /// The changes of a document through its versions: of `originals`, each
    /// made from the one before it, or with one alone, of the versions it is
    /// recorded to have come from, along every branch it holds.
    ///
    /// `versions` lists them, each after those it was made from (`made_from`),
    /// with when and by whom Office saved it last and how many changes of each
    /// kind it made; of one made of several branches (`merged`), how much of
    /// each it holds. `changes` lists the changes `by` version, or by row.
    /// Nothing but a cache is written.
    pub fn version_history(&self, originals: &[PathBuf], by: By) -> Result<Value> {
        let mut paths = vec![];
        let mut others = vec![];
        let versions = if let [one] = originals {
            let (descent, known) = self.version_descent(&one.to_string_lossy())?;
            for version in &descent {
                let id = &version.id;
                match self.original(&self.source_path(id)?)? {
                    Some(path) => paths.push(path),
                    None => bail!(self.version_missing(id)?),
                }
            }
            others = known;
            descent
        } else {
            let mut listed: Vec<Descent> = vec![];
            for original in originals {
                let (path, id) = self.resolve(original)?;
                ensure!(path.is_file(), "history takes originals, not folders: {id}");
                ensure!(
                    listed.iter().all(|known| known.id != id),
                    "{id} is given twice"
                );
                let from = listed.len().checked_sub(1).into_iter().collect();
                listed.push(Descent { id, from });
                paths.push(path);
            }
            listed
        };
        ensure!(!versions.is_empty(), "name the versions of a document");
        let common = common_versions(&versions);
        // An original is held until the last version compared with it.
        let mut last: Vec<usize> = (0..versions.len()).collect();
        // Every page of a history reads all the comparisons.
        let mut kept = result_cache::KEPT;
        for (at, version) in versions.iter().enumerate() {
            for base in version.from.iter().chain(&common[at]) {
                last[*base] = at;
            }
            kept += 3 * version.from.len();
        }
        let mut opened: Vec<Option<Opened>> = vec![];
        let mut listed = vec![];
        let mut changes = vec![];
        let mut gathered = Gathered::new(versions.len());
        let mut steps: Vec<Step> = vec![];
        for (at, (version, path)) in versions.iter().zip(&paths).enumerate() {
            let number = at + 1;
            opened.push(Some(self.opened(path, &version.id)?));
            let held = |at: usize| opened[at].as_ref().context("an original is held");
            let own = held(at)?;
            let mut told = json!({"version":number,"document_id":version.id});
            if !version.from.is_empty() {
                let from = version.from.iter().map(|base| base + 1);
                told["made_from"] = from.collect();
            }
            for (key, value) in [("saved", &own.saved.0), ("saved_by", &own.saved.1)] {
                if let Some(value) = value {
                    told[key] = json!(value);
                }
            }
            // Where each change is told of the version made and of another.
            let mut made: Vec<(usize, usize, Value)> = vec![];
            match &version.from[..] {
                [] => {}
                [base] => {
                    let compared = self.compared(held(*base)?, own, kept)?;
                    told["summary"] = changes_counted(&compared.changes);
                    if let Some(detail) = compared.detail {
                        told["detail"] = json!(detail);
                    }
                    if by == By::Row {
                        steps.push(Step::new(*base, at, &compared.changes, compared.course)?);
                    }
                    let changes = compared.changes.into_iter();
                    made.extend(changes.map(|change| (*base, at, change)));
                }
                [first, rest @ ..] => {
                    let (from, branches) = match common[at] {
                        Some(common) => (common, &version.from[..]),
                        None => (*first, rest),
                    };
                    let mut originals = vec![];
                    for branch in branches {
                        originals.push(held(*branch)?);
                    }
                    let merged = self.merged(held(from)?, &originals, own, kept)?;
                    told["summary"] = changes_counted(&merged.made);
                    let changes = merged.made.into_iter();
                    made.extend(changes.map(|change| (from, at, change)));
                    let mut held_of = vec![];
                    for (branch, of) in branches.iter().zip(merged.branches) {
                        let mut counts = json!({"version":branch + 1,"taken":of.taken});
                        if common[at].is_some() {
                            for how in ["replaced", "lost"] {
                                let own = of.others.iter().filter(|item| item["merge"] == how);
                                counts[how] = json!(own.count());
                            }
                            for mut change in of.others {
                                change["branch"] = json!(branch + 1);
                                if let Some(instead) = change.get_mut("instead") {
                                    numbered(instead, branches);
                                }
                                made.push((from, *branch, change));
                            }
                        }
                        held_of.push(counts);
                    }
                    told["merged"] = json!({"branches":held_of});
                    match common[at] {
                        Some(common) => told["merged"]["common"] = json!(common + 1),
                        None => told["detail"] = json!(NO_COMMON),
                    }
                    if by == By::Row {
                        for base in &version.from {
                            let Compared {
                                changes, course, ..
                            } = self.compared(held(*base)?, own, kept)?;
                            steps.push(Step::new(*base, at, &changes, course)?);
                        }
                    }
                }
            }
            match by {
                By::Version => changes.extend(made.into_iter().map(|(.., mut change)| {
                    change["version"] = json!(number);
                    change
                })),
                By::Row => {
                    // Two of the same bytes are not told the sheets of.
                    let own = steps.iter().rev().take_while(|step| step.to == at);
                    let named = own
                        .map(|step| &step.course.order)
                        .find(|order| !order.is_empty());
                    gathered.order[at] = match (named, version.from.first()) {
                        (Some(order), _) => order.clone(),
                        (None, Some(base)) => gathered.order[*base].clone(),
                        (None, None) => vec![],
                    };
                    let (earlier, later): (Vec<_>, Vec<_>) = made
                        .into_iter()
                        .partition(|(.., change)| of_earlier(change));
                    for (from, to, change) in earlier.into_iter().chain(later) {
                        gathered.put(number, from, to, change)?;
                    }
                }
            }
            listed.push(told);
            for (known, last) in last.iter().enumerate().take(number) {
                if *last == at {
                    opened[known] = None;
                }
            }
        }
        if by == By::Row {
            changes = gathered.listed(&steps);
        }
        let mut result = json!({"versions":listed,"changes":changes});
        if !others.is_empty() {
            result["other_versions"] = json!(others);
        }
        Ok(result)
    }
}

/// Tells of what a merge holds instead which version it is of, by its number,
/// where a branch is told by its place among `branches`.
fn numbered(instead: &mut Value, branches: &[usize]) {
    let number = |of: &mut Value| {
        if let Some(branch) = of.get("from").and_then(Value::as_u64) {
            of["from"] = json!(branches[branch as usize] + 1);
        }
    };
    match instead.get_mut("changes").and_then(Value::as_array_mut) {
        Some(cells) => cells.iter_mut().for_each(number),
        None => number(instead),
    }
}

/// The history [`Store::version_history`] gives `by` version or row as a
/// report to read or to paste into a table.
pub fn history_report(result: &Value, by: By) -> Result<String> {
    let mut out = String::from(
        "# 変更履歴\n\n| 版 | 文書 | もとの版 | 最終保存 | 保存者 | 変更件数 |\n|---|---|---|---|---|---|\n",
    );
    let versions = array(&result["versions"])?;
    let listed = |numbers: &Value| -> String {
        let numbers = numbers.as_array().into_iter().flatten();
        numbers.map(Value::to_string).collect::<Vec<_>>().join("、")
    };
    for version in versions {
        let text = |key: &str| escaped(version[key].as_str().unwrap_or_default());
        let count = version["summary"].as_object().map(|counts| {
            let counts = counts.values().filter_map(Value::as_u64);
            counts.sum::<u64>().to_string()
        });
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            version["version"],
            text("document_id"),
            listed(&version["made_from"]),
            text("saved"),
            text("saved_by"),
            count.unwrap_or_else(|| "-".to_owned())
        ));
    }
    for version in versions
        .iter()
        .filter(|version| version["merged"].is_object())
    {
        out.push_str(&merge_table(version, &listed(&version["made_from"]))?);
    }
    let changes = array(&result["changes"])?;
    if by == By::Row {
        out.push_str(&changes_by_row(changes)?);
        return Ok(out);
    }
    let mut left = changes.as_slice();
    for version in &versions[1..] {
        let end = left
            .partition_point(|change| change["version"].as_u64() <= version["version"].as_u64());
        let (own, rest) = left.split_at(end);
        left = rest;
        out.push_str(&format!(
            "\n## 版{} {}\n",
            version["version"],
            escaped(string(&version["document_id"])?)
        ));
        if let Some(detail) = version["detail"].as_str() {
            out.push_str(&format!("\n{detail}\n"));
        }
        // Those a merge does not hold of its branches come after its own.
        let own_end = own.partition_point(|change| change["merge"].is_null());
        let (own, not_held) = own.split_at(own_end);
        if version["merged"].is_object() && own.is_empty() {
            out.push_str("\n合わせたときに加わった変更はありません。\n");
        }
        out.push_str(&changes_by_sheet(own, "###")?);
        if !not_held.is_empty() {
            out.push_str("\n### 合わせた版の変更のうち、そのままでは入っていないもの\n");
            // Those of each branch follow one another: a sheet is told once.
            let mut sheets: HashMap<&str, usize> = HashMap::default();
            let mut of_sheet: Vec<Vec<Value>> = vec![];
            for change in not_held {
                let sheet = change["sheet"].as_str().unwrap_or_default();
                let at = *sheets.entry(sheet).or_insert(of_sheet.len());
                if at == of_sheet.len() {
                    of_sheet.push(vec![]);
                }
                of_sheet[at].push(change.clone());
            }
            out.push_str(&changes_by_sheet(&of_sheet.concat(), "####")?);
        }
    }
    Ok(out)
}

/// How much a version made of several branches holds of each.
fn merge_table(version: &Value, from: &str) -> Result<String> {
    let mut out = format!("\n版{}は、版{from}を合わせた版です。", version["version"]);
    if let Some(common) = version["merged"]["common"].as_u64() {
        out.push_str(&format!(
            "件数は、共通のもとの版（版{common}）からの変更です。"
        ));
    }
    out.push_str("\n\n| 合わせた版 | そのまま入った変更 | 別の内容になった変更 | 入っていない変更 |\n|---|---|---|---|\n");
    for branch in array(&version["merged"]["branches"])? {
        let count = |key: &str| match branch[key].as_u64() {
            Some(count) => count.to_string(),
            None => "-".to_owned(),
        };
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            branch["version"],
            count("taken"),
            count("replaced"),
            count("lost")
        ));
    }
    Ok(out)
}

/// What became of each row in a table for each sheet: a line for each change,
/// with the version that made it and where the row was then.
fn changes_by_row(items: &[Value]) -> Result<String> {
    let mut out = String::new();
    let mut sheet: Option<&Value> = None;
    for item in items {
        if sheet != Some(&item["sheet"]) {
            sheet = Some(&item["sheet"]);
            let name = item["sheet"]
                .as_str()
                .map_or("文書全体".to_owned(), escaped);
            out.push_str(&format!(
                "\n## {name}\n\n| 現在の場所 | 対象の行 | 版 | 変更 | その版での場所 | 項目 | 変更前 | 変更後 |\n|---|---|---|---|---|---|---|---|\n"
            ));
        }
        let changes = array(&item["changes"])?;
        let place = match (&item["row"], &item["removed"]) {
            (_, Value::Number(version)) => format!("（版{version}で削除）"),
            (Value::Null, _) => String::new(),
            (row, _) => format!("{row}行目"),
        };
        let cells = [&item["cells"]]
            .into_iter()
            .chain(changes.iter().rev().map(|change| &change["cells"]))
            .find(|cells| cells.is_array());
        let of = match (cells, item["row"].is_null()) {
            (Some(cells), false) => row_named(&item["group"], cells),
            _ => String::new(),
        };
        for change in changes {
            let version = &change["version"];
            let mut change = change.clone();
            for key in ["sheet", "row"] {
                if change.get(key).is_none() {
                    change[key] = item[key].clone();
                }
            }
            for told in told(&change)? {
                out.push_str(&format!(
                    "| {place} | {of} | {version} | {} | {} | {} | {} | {} |\n",
                    told.change, told.place, told.heading, told.before, told.after
                ));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;
    use crate::excel::test_workbook::Package;

    /// The rows as a worksheet from the column `left` and the row 1 on, the
    /// empty texts left out.
    fn at(left: u32, rows: &[&[&str]]) -> Vec<(String, String)> {
        let mut out = vec![];
        for (y, row) in rows.iter().enumerate() {
            for (x, text) in row.iter().enumerate().filter(|(_, text)| !text.is_empty()) {
                let column = excel::column_name(left + x as u32).unwrap();
                out.push((format!("{column}{}", y + 1), (*text).to_owned()));
            }
        }
        out
    }

    #[test]
    fn a_row_with_a_cell_cleared_is_of_the_table_the_cell_was_in() {
        let row = json!({"kind":"row_changed","sheet":"S","row":4,"row_before":3,
            "columns":"H:L","changes":[{"cell_before":"I3","before":"済","after":null}]});
        let place = spot_of(&row).unwrap().unwrap();
        assert_eq!((place.row, place.column), (4, 9));
        assert!(!of_earlier(&row));
    }

    fn sheet(tables: &[(u32, &[&[&str]])]) -> String {
        let all: Vec<_> = tables
            .iter()
            .flat_map(|(left, rows)| at(*left, rows))
            .collect();
        let all: Vec<(&str, &str)> = all.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        cells(&all)
    }

    fn history(versions: &[(&str, Package)], by: By) -> Value {
        let project = Project::empty();
        let mut paths = vec![];
        for (id, package) in versions {
            fs::write(project.original(id), package.bytes()).unwrap();
            paths.push(PathBuf::from(id));
        }
        project.store.version_history(&paths, by).unwrap()
    }

    /// Each item as where it is and what each version did to it.
    fn read(result: &Value) -> Vec<String> {
        let items = result["changes"].as_array().unwrap().iter();
        items
            .map(|item| {
                let changes: Vec<String> = item["changes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|change| {
                        let kind = change["kind"].as_str().unwrap();
                        let row = change["row"].as_u64().map(|row| format!("@{row}"));
                        format!("{}:{kind}{}", change["version"], row.unwrap_or_default())
                    })
                    .collect();
                let gone = if item["removed"].is_null() { "" } else { "x" };
                format!(
                    "{}{}{gone} {}",
                    item["sheet"].as_str().unwrap_or("-"),
                    item["row"]
                        .as_u64()
                        .map_or(String::new(), |row| format!("!{row}")),
                    changes.join(" ")
                )
            })
            .collect()
    }

    const HEAD: &[&str] = &["項目", "型", "説明"];
    const ORDER: &[&str] = &["受注番号", "文字", "自動で採番する"];
    const DAY: &[&str] = &["受注日", "日付", "当日を初期値とする"];
    const CLIENT: &[&str] = &["得意先", "コード", "得意先マスタから選ぶ"];
    const AMOUNT: &[&str] = &["金額", "数値", "税抜で表示する"];
    const NOTE: &[&str] = &["備考", "文字", "社内向けに残す"];

    #[test]
    fn a_row_is_followed_through_the_versions_wherever_it_goes() {
        let client = |text| ["得意先", "コード", text];
        let (typed, asked) = (client("手入力もできる"), client("確認画面を出す"));
        let versions = [
            (
                "一.xlsx",
                sheet(&[(1, &[HEAD, ORDER, DAY, CLIENT, AMOUNT])]),
            ),
            (
                "二.xlsx",
                sheet(&[(1, &[HEAD, ORDER, NOTE, DAY, &typed, AMOUNT])]),
            ),
            (
                "三.xlsx",
                sheet(&[(
                    1,
                    &[
                        &["設計の版 3"],
                        &["改訂中"],
                        HEAD,
                        ORDER,
                        NOTE,
                        DAY,
                        &asked,
                        AMOUNT,
                    ],
                )]),
            ),
            (
                "四.xlsx",
                sheet(&[(
                    1,
                    &[
                        &["設計の版 3"],
                        &["改訂中"],
                        HEAD,
                        ORDER,
                        DAY,
                        &asked,
                        AMOUNT,
                    ],
                )]),
            ),
        ]
        .map(|(id, content)| (id, book(&content)));
        let result = history(&versions, By::Row);
        assert_eq!(
            read(&result),
            [
                "S!1 3:row_added",
                "S!2 3:row_added",
                // Added in one version and removed in a later one.
                "S!5x 2:row_added@3 4:row_removed",
                "S!6 2:row_changed@5 3:row_changed@7",
            ],
            "{result:#}"
        );
        let client = &result["changes"][3];
        assert_eq!(client["cells"][0], json!(["A7", "得意先"]));
        assert_eq!(
            client["changes"][0]["changes"][0]["before"],
            "得意先マスタから選ぶ"
        );
        assert_eq!(
            client["changes"][1]["changes"][0]["after"],
            "確認画面を出す"
        );
        assert_eq!(result["changes"][2]["removed"], 4);

        let report = history_report(&result, By::Row).unwrap();
        assert!(
            report.contains("| 6行目 | 得意先 / コード / 確認画面を出す | 3 | 変更 | C7 (旧 C5) | 得意先 | 手入力もできる | 確認画面を出す |"),
            "{report}"
        );
        assert!(
            report.contains(
                "| （版4で削除） | 備考 / 文字 / 社内向けに残す | 2 | 行の追加 | 3行目 |"
            ),
            "{report}"
        );

        let by_version = history(&versions, By::Version);
        let made: Vec<u64> = by_version["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|change| change["version"].as_u64().unwrap())
            .collect();
        assert_eq!(made, [2, 2, 3, 3, 3, 4]);
        assert_eq!(
            by_version["versions"][1]["summary"],
            json!({"row_added":1,"row_changed":1})
        );
        assert!(by_version["versions"][0].get("summary").is_none());
        let report = history_report(&by_version, By::Version).unwrap();
        for line in [
            "| 1 | 一.xlsx |  |  |  | - |",
            "| 3 | 三.xlsx | 2 |  |  | 3 |",
            "## 版4 四.xlsx\n\n### S\n",
        ] {
            assert!(report.contains(line), "{line}\n{report}");
        }
    }

    #[test]
    fn a_sheet_keeps_its_history_under_a_later_name_and_ends_when_removed() {
        let day = ["受注日", "日付", "翌日も選べる"];
        let rows: [&[&[&str]]; 2] = [
            &[HEAD, ORDER, DAY, CLIENT, AMOUNT],
            &[HEAD, ORDER, &day, CLIENT, AMOUNT],
        ];
        let named = |name: &str, content: &[&[&str]]| {
            book(&sheet(&[(1, &[&["表紙"]])])).and_sheet(name, worksheet(&sheet(&[(1, content)])))
        };
        let versions = [
            ("一.xlsx", named("項目", rows[0])),
            ("二.xlsx", named("項目", rows[1])),
            ("三.xlsx", named("項目定義", rows[1])),
            ("四.xlsx", book(&sheet(&[(1, &[&["表紙"]])]))),
        ];
        let result = history(&versions[..3], By::Row);
        assert_eq!(
            read(&result),
            ["項目定義 3:sheet_renamed", "項目定義!3 2:row_changed"],
            "{result:#}"
        );
        // The sheet's name then is told with the change.
        assert_eq!(result["changes"][1]["changes"][0]["sheet"], "項目");
        assert_eq!(
            read(&history(&versions, By::Row)),
            [
                "項目定義x 3:sheet_renamed 4:sheet_removed",
                "項目定義!3x 2:row_changed",
            ]
        );
    }

    #[test]
    fn rows_beside_each_other_have_each_their_own_history() {
        let codes: Vec<[String; 2]> = (1..=8)
            .map(|n| [format!("K{n:02}"), format!("区分の名称{n}")])
            .collect();
        let codes: Vec<Vec<&str>> = codes
            .iter()
            .map(|row| row.iter().map(String::as_str).collect())
            .collect();
        let left: Vec<&[&str]> = vec![HEAD, ORDER, DAY, CLIENT, AMOUNT, NOTE];
        let right: Vec<&[&str]> = codes.iter().map(Vec::as_slice).collect();
        let mut inserted = left.clone();
        inserted.insert(1, &["伝票区分", "コード", "新設した"]);
        let changed_code = ["K04", "改めた名称"];
        let mut changed = right.clone();
        changed[3] = &changed_code;
        let client = ["得意先", "コード", "手入力もできる"];
        let mut edited = inserted.clone();
        edited[4] = &client;
        // The right table changes where it was, the left one a row lower.
        let versions = [
            ("一.xlsx", sheet(&[(1, &left), (6, &right)])),
            ("二.xlsx", sheet(&[(1, &inserted), (6, &changed)])),
            ("三.xlsx", sheet(&[(1, &edited), (6, &changed)])),
        ]
        .map(|(id, content)| (id, book(&content)));
        let result = history(&versions, By::Row);
        assert_eq!(
            read(&result),
            ["S!2 2:row_added", "S!4 2:row_changed", "S!5 3:row_changed"],
            "{result:#}"
        );
    }

    /// The history of the last of `versions`, each with those it was made from.
    fn descended(versions: &[(&str, &[&str], Package)], by: By) -> Value {
        let project = Project::empty();
        for (id, _, package) in versions {
            fs::write(project.original(id), package.bytes()).unwrap();
        }
        for (id, from, _) in versions.iter().filter(|(_, from, _)| !from.is_empty()) {
            let from: Vec<String> = from.iter().map(|id| (*id).to_owned()).collect();
            project.store.made_from(id, &from).unwrap();
        }
        let last = PathBuf::from(versions[versions.len() - 1].0);
        project.store.version_history(&[last], by).unwrap()
    }

    /// Each change as the version that made it, what it is, where, and for
    /// one of a branch what the merge holds of it.
    fn made(result: &Value) -> Vec<String> {
        let changes = result["changes"].as_array().unwrap().iter();
        changes
            .map(|change| {
                let of = |cell: &Value| format!("{}={}", cell["cell"], cell["after"]);
                let cells = |change: &Value| -> String {
                    let cells = change["changes"].as_array().into_iter().flatten();
                    let cells = cells.map(|cell| match cell["from"].as_u64() {
                        Some(from) => format!("{} of {from}", of(cell)),
                        None => of(cell),
                    });
                    cells.collect::<Vec<_>>().join(" ").replace('"', "")
                };
                let mut told = format!(
                    "{}:{}@{} {}",
                    change["version"],
                    change["kind"].as_str().unwrap(),
                    change["row"],
                    cells(change)
                );
                if let Some(merge) = change["merge"].as_str() {
                    told += &format!(" {merge} from {}", change["branch"]);
                }
                if let Some(instead) = change.get("instead") {
                    let kind = instead["kind"].as_str().unwrap();
                    told += &format!(" now {kind} {}", cells(instead));
                    if let Some(from) = instead["from"].as_u64() {
                        told += &format!("of {from}");
                    }
                }
                told.replace("  ", " ").trim_end().to_owned()
            })
            .collect()
    }

    /// Two branches of a table and the version that merged them: the first
    /// changed 受注日 and 金額 and added 備考, the second changed 金額 and
    /// 納期 and removed 担当者; the merge took 金額 of the second, left the
    /// change of 納期 out, and changed 得意先 itself.
    fn branched() -> Vec<(&'static str, &'static [&'static str], Package)> {
        const DUE: &[&str] = &["納期", "日付", "翌営業日とする"];
        const STAFF: &[&str] = &["担当者", "コード", "ログイン者とする"];
        const DAY_A: &[&str] = &["受注日", "日付", "翌日も選べる"];
        const AMOUNT_A: &[&str] = &["金額", "数値", "税込で表示する"];
        const AMOUNT_B: &[&str] = &["金額", "数値", "両方を表示する"];
        const DUE_B: &[&str] = &["納期", "日付", "三営業日とする"];
        const CLIENT_C: &[&str] = &["得意先", "コード", "手入力もできる"];
        let of = |rows: &[&[&str]]| book(&sheet(&[(1, rows)]));
        vec![
            (
                "元.xlsx",
                &[],
                of(&[HEAD, ORDER, DAY, CLIENT, AMOUNT, DUE, STAFF]),
            ),
            (
                "甲.xlsx",
                &["元.xlsx"],
                of(&[HEAD, ORDER, NOTE, DAY_A, CLIENT, AMOUNT_A, DUE, STAFF]),
            ),
            (
                "乙.xlsx",
                &["元.xlsx"],
                of(&[HEAD, ORDER, DAY, CLIENT, AMOUNT_B, DUE_B]),
            ),
            (
                "統合.xlsx",
                &["甲.xlsx", "乙.xlsx"],
                of(&[HEAD, ORDER, NOTE, DAY_A, CLIENT_C, AMOUNT_B, DUE]),
            ),
        ]
    }

    #[test]
    fn a_merge_tells_what_it_made_and_what_it_does_not_hold_of_its_branches() {
        let result = descended(&branched(), By::Version);
        assert_eq!(
            made(&result),
            [
                "2:row_added@3",
                "2:row_changed@4 C4=翌日も選べる",
                "2:row_changed@6 C6=税込で表示する",
                "3:row_changed@5 C5=両方を表示する",
                "3:row_changed@6 C6=三営業日とする",
                "3:row_removed@7",
                "4:row_changed@5 C5=手入力もできる",
                "4:row_changed@6 C6=税込で表示する replaced from 2 now row_changed C6=両方を表示する of 3",
                "4:row_changed@6 C6=三営業日とする lost from 3",
            ],
            "{result:#}"
        );
        let versions = &result["versions"];
        assert_eq!(versions[0].get("made_from"), None);
        assert_eq!(versions[2]["made_from"], json!([1]));
        assert_eq!(versions[3]["made_from"], json!([2, 3]));
        assert_eq!(versions[3]["summary"], json!({"row_changed":1}));
        assert_eq!(
            versions[3]["merged"],
            json!({"common":1,"branches":[
                {"version":2,"taken":2,"replaced":1,"lost":0},
                {"version":3,"taken":2,"replaced":0,"lost":1},
            ]})
        );
        assert!(result.get("other_versions").is_none());
        let report = history_report(&result, By::Version).unwrap();
        for line in [
            "| 4 | 統合.xlsx | 2、3 |  |  | 1 |",
            "版4は、版2、3を合わせた版です。件数は、共通のもとの版（版1）からの変更です。",
            "| 2 | 2 | 1 | 0 |",
            "### 合わせた版の変更のうち、そのままでは入っていないもの\n\n#### S\n",
            "| 変更（版2の変更、別の内容になった） | C6 (旧 C5) | 金額 / 数値 / 税抜で表示する | 金額 | 税抜で表示する | 税込で表示する → 両方を表示する（版3の変更） |",
            "| 変更（版3の変更、入っていない） | C6 | 納期 / 日付 / 三営業日とする | 納期 | 翌営業日とする | 三営業日とする |",
        ] {
            assert!(report.contains(line), "{line}\n{report}");
        }
    }

    #[test]
    fn a_report_tells_a_sheet_once_of_what_a_merge_does_not_hold() {
        let of = |day: &'static str, note: &'static str| {
            let first = ["受注日", "日付", day];
            let second = ["備考", "文字", note];
            book(&sheet(&[(1, &[HEAD, ORDER, &first, CLIENT])])).and_sheet(
                "詳細",
                worksheet(&sheet(&[(1, &[HEAD, AMOUNT, &second, ORDER])])),
            )
        };
        let versions: Vec<(&str, &[&str], Package)> = vec![
            ("元.xlsx", &[], of("元の内容とする", "元のままとする")),
            ("甲.xlsx", &["元.xlsx"], of("甲の内容とする", "甲が書いた")),
            ("乙.xlsx", &["元.xlsx"], of("乙の内容とする", "乙が書いた")),
            (
                "統合.xlsx",
                &["甲.xlsx", "乙.xlsx"],
                of("元の内容とする", "元のままとする"),
            ),
        ];
        let result = descended(&versions, By::Version);
        let report = history_report(&result, By::Version).unwrap();
        assert_eq!(result["changes"].as_array().unwrap().len(), 8, "{result:#}");
        assert_eq!(report.matches("\n#### ").count(), 2, "{report}");
    }

    #[test]
    fn what_two_branches_did_to_a_row_is_one_history() {
        let result = descended(&branched(), By::Row);
        assert_eq!(
            read(&result),
            [
                "S!3 2:row_added",
                "S!4 2:row_changed",
                "S!5 4:row_changed",
                "S!6 2:row_changed 3:row_changed@5 4:row_changed",
                "S!7x 3:row_removed",
                "S!7 3:row_changed@6 4:row_changed@6",
            ],
            "{result:#}"
        );
        let report = history_report(&result, By::Row).unwrap();
        assert!(
            report.contains(
                "| 6行目 | 金額 / 数値 / 両方を表示する | 4 | 変更（版2の変更、別の内容になった） |"
            ),
            "{report}"
        );
    }

    #[test]
    fn a_row_both_branches_added_or_moved_is_taken_from_both() {
        const NEW: &[&str] = &["伝票区分", "コード", "新設した"];
        let of = |rows: &[&[&str]]| book(&sheet(&[(1, rows)]));
        let versions: Vec<(&str, &[&str], Package)> = vec![
            (
                "元.xlsx",
                &[],
                of(&[HEAD, ORDER, DAY, CLIENT, AMOUNT, NOTE]),
            ),
            (
                "甲.xlsx",
                &["元.xlsx"],
                of(&[HEAD, ORDER, NEW, DAY, CLIENT, AMOUNT, NOTE]),
            ),
            (
                "乙.xlsx",
                &["元.xlsx"],
                of(&[HEAD, NOTE, ORDER, DAY, CLIENT, AMOUNT, NEW]),
            ),
            (
                "統合.xlsx",
                &["甲.xlsx", "乙.xlsx"],
                of(&[HEAD, NOTE, ORDER, NEW, DAY, CLIENT, AMOUNT]),
            ),
        ];
        let result = descended(&versions, By::Version);
        assert_eq!(
            made(&result),
            ["2:row_added@3", "3:row_moved@2", "3:row_added@7"],
            "{result:#}"
        );
        assert_eq!(
            read(&descended(&versions, By::Row)),
            ["S!2 3:row_moved", "S!4 2:row_added@3 3:row_added@7"]
        );
    }

    /// Rows numbered anew around it, a row written in the place of another
    /// reads as that one removed and a new one added in one version, and as
    /// one changed in another: what the merge holds is the same.
    #[test]
    fn a_row_written_anew_in_a_branch_is_held_however_the_merge_tells_it() {
        const HEAD: &[&str] = &["No", "項目名", "型", "説明"];
        const ROWS: [[&str; 3]; 8] = [
            ["受注番号", "文字", "自動で採番する"],
            ["受注日", "日付", "当日を初期値とする"],
            ["得意先", "コード", "マスタから選ぶ"],
            ["金額", "数値", "税抜で表示する"],
            ["納期", "日付", "翌営業日とする"],
            ["担当者", "コード", "ログイン者とする"],
            ["備考", "文字", "改行できる"],
            ["倉庫", "コード", "既定の倉庫とする"],
        ];
        let numbers: Vec<String> = (1..=8).map(|n: u32| n.to_string()).collect();
        // Without the first row, and with the third written anew.
        let of = |first_gone: bool, third_new: bool| {
            let mut rows = ROWS.to_vec();
            if third_new {
                rows[2] = ["伝票区分", "記号", "新設した"];
            }
            rows.drain(..usize::from(first_gone));
            let rows = rows.iter().zip(&numbers);
            let rows: Vec<Vec<&str>> = rows
                .map(|([name, kind, note], number)| vec![number.as_str(), name, kind, note])
                .collect();
            let mut all = vec![HEAD];
            all.extend(rows.iter().map(Vec::as_slice));
            book(&sheet(&[(1, &all)]))
        };
        let merged = |first: Package, second: Package, merge: Package| {
            let versions: Vec<(&str, &[&str], Package)> = vec![
                ("元.xlsx", &[], of(false, false)),
                ("甲.xlsx", &["元.xlsx"], first),
                ("乙.xlsx", &["元.xlsx"], second),
                ("統合.xlsx", &["甲.xlsx", "乙.xlsx"], merge),
            ];
            descended(&versions, By::Version)
        };
        let result = merged(of(true, false), of(false, true), of(true, true));
        assert_eq!(
            made(&result),
            [
                "2:column_renumbered@null",
                "2:row_removed@2",
                "3:row_changed@4 B4=伝票区分 C4=記号 D4=新設した",
            ],
            "{result:#}"
        );
        assert_eq!(result["versions"][3]["summary"], json!({}));
        // The other way round, with the first row there again.
        let result = merged(of(true, true), of(false, false), of(false, true));
        let merge = &result["versions"][3];
        assert_eq!(merge["summary"], json!({}), "{result:#}");
        assert_eq!(
            merge["merged"]["branches"][0],
            json!({"version":2,"taken":2,"replaced":0,"lost":1}),
            "{result:#}"
        );
    }

    #[test]
    fn versions_of_no_common_one_are_told_against_the_first() {
        let mut versions = branched();
        versions.remove(0);
        versions[0].1 = &[];
        versions[1].1 = &[];
        let result = descended(&versions, By::Version);
        let merge = &result["versions"][2];
        assert_eq!(
            merge["merged"],
            json!({"branches":[{"version":2,"taken":2}]})
        );
        assert!(merge["detail"].as_str().unwrap().contains("--made"));
        assert_eq!(made(&result), ["3:row_changed@5 C5=手入力もできる"]);
    }

    #[test]
    fn a_branch_is_told_a_version_at_a_time_and_the_nearest_common_one_is_used() {
        let row = |text: &'static str| ["受注日", "日付", text];
        let of = |texts: [&'static str; 2]| {
            let (day, note) = (row(texts[0]), ["備考", "文字", texts[1]]);
            book(&sheet(&[(1, &[HEAD, ORDER, &day, CLIENT, AMOUNT, &note])]))
        };
        let versions: Vec<(&str, &[&str], Package)> = vec![
            ("0.xlsx", &[], of(["最初の内容とする", "残す"])),
            ("1.xlsx", &["0.xlsx"], of(["元の内容とする", "残す"])),
            ("a1.xlsx", &["1.xlsx"], of(["甲の一つ目とする", "残す"])),
            ("a2.xlsx", &["a1.xlsx"], of(["甲の二つ目とする", "残す"])),
            ("b.xlsx", &["1.xlsx"], of(["元の内容とする", "消してよい"])),
            (
                "c.xlsx",
                &["a2.xlsx", "b.xlsx"],
                of(["甲の二つ目とする", "消してよい"]),
            ),
        ];
        let result = descended(&versions, By::Version);
        let merged = &result["versions"][5]["merged"];
        assert_eq!(merged["common"], 2, "{result:#}");
        assert_eq!(merged["branches"][0]["taken"], 1);
        assert_eq!(result["versions"][5]["summary"], json!({}));
        assert_eq!(
            read(&descended(&versions, By::Row)),
            [
                "S!3 2:row_changed 3:row_changed 4:row_changed",
                "S!6 5:row_changed"
            ]
        );
    }

    #[test]
    fn a_version_tells_when_and_by_whom_office_saved_it() {
        let core = r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><cp:lastModifiedBy>設計担当</cp:lastModifiedBy><dcterms:modified xsi:type="dcterms:W3CDTF">2026-01-05T01:02:03Z</dcterms:modified></cp:coreProperties>"#;
        let content = sheet(&[(1, &[HEAD, ORDER])]);
        let result = history(
            &[
                ("一.xlsx", book(&content).part("docProps/core.xml", core)),
                ("二.xlsx", book(&content)),
                ("写し.xlsx", book(&content)),
            ],
            By::Version,
        );
        let versions = result["versions"].as_array().unwrap();
        assert_eq!(versions[0]["saved"], "2026-01-05T01:02:03Z");
        assert_eq!(versions[0]["saved_by"], "設計担当");
        assert!(versions[1].get("saved").is_none());
        // Nothing changed: why is told of each.
        assert!(
            versions[1]["detail"]
                .as_str()
                .unwrap()
                .contains("not in what compare reads")
        );
        assert!(
            versions[2]["detail"]
                .as_str()
                .unwrap()
                .contains("byte for byte")
        );
        assert_eq!(result["changes"], json!([]));
    }

    #[test]
    fn a_comment_of_a_row_removed_goes_with_it() {
        let versions: [&[&[&str]]; 2] = [
            &[HEAD, ORDER, DAY, CLIENT, AMOUNT],
            &[HEAD, ORDER, CLIENT, AMOUNT],
        ];
        let [old, new] = versions.map(|rows| sheet(&[(1, rows)]));
        let commented = |content: &str, address: &str, text: &str| {
            book(&format!("{content}<legacyDrawing r:id=\"v\"/>"))
                .part(
                    "xl/worksheets/_rels/sheet1.xml.rels",
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="c" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/></Relationships>"#,
                )
                .part(
                    "xl/comments1.xml",
                    format!(r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>a</author></authors><commentList><comment ref="{address}" authorId="0"><text><t>{text}</t></text></comment></commentList></comments>"#),
                )
        };
        let result = history(
            &[
                ("一.xlsx", commented(&old, "B3", "受注日の注記")),
                ("二.xlsx", commented(&new, "B3", "得意先の注記")),
            ],
            By::Row,
        );
        assert_eq!(
            read(&result),
            [
                "S!3x 2:row_removed 2:comment_removed",
                "S!3 2:comment_added",
            ],
            "{result:#}"
        );
    }
}
