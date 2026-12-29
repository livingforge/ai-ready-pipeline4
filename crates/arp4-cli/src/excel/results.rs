//! The results of formulas a pending edit leaves as they are.
//!
//! Writing an edit takes the result of every formula away, as ARP calculates
//! none. A formula whose text and cells are those of the original still has
//! the result the original holds: the cells the two workbooks hold otherwise
//! are followed through the formulas that read them, and the formulas not
//! reached keep their results. What a formula reads that its text does not
//! tell (a defined name, `INDIRECT`) is taken to be any cell.
use super::formula_syntax::reads_only_named;
use super::references::{referenced, structured_columns};
use super::*;
use std::collections::{HashMap, HashSet};

/// A cell by its sheet, column and row.
type Place = (usize, u32, u32);

/// Cells a formula reads: a sheet, its first and last column, and its first
/// and last row.
type Reach = (usize, (u32, u32), (u32, u32));

/// The formulas by the cells they read. Each area is held once for each of
/// its columns, in the nodes of a tree over the rows that cover its rows, so
/// that a cell finds the areas holding it on the way from its row to the
/// root. An area found is dropped: it is asked for once.
#[derive(Default)]
struct Readers {
    areas: Vec<Vec<usize>>,
    numbers: HashMap<Reach, usize>,
    nodes: HashMap<(usize, u32, u32), Vec<usize>>,
}

/// The leaves of the tree over the rows, one for each row of a sheet.
const LEAVES: u32 = 1 << 20;

impl Readers {
    fn add(&mut self, reach: Reach, formula: usize) {
        let next = self.areas.len();
        let number = *self.numbers.entry(reach).or_insert(next);
        if number < next {
            self.areas[number].push(formula);
            return;
        }
        self.areas.push(vec![formula]);
        let (sheet, columns, rows) = reach;
        for column in columns.0..=columns.1 {
            let (mut low, mut high) = (rows.0 - 1 + LEAVES, rows.1 + LEAVES);
            while low < high {
                if low & 1 == 1 {
                    self.nodes
                        .entry((sheet, column, low))
                        .or_default()
                        .push(number);
                    low += 1;
                }
                if high & 1 == 1 {
                    high -= 1;
                    self.nodes
                        .entry((sheet, column, high))
                        .or_default()
                        .push(number);
                }
                low >>= 1;
                high >>= 1;
            }
        }
    }

    /// The formulas reading the cell at `place` that no cell asked for
    /// before is read by.
    fn take(&mut self, (sheet, column, row): Place) -> Vec<usize> {
        let mut found = vec![];
        let mut node = row - 1 + LEAVES;
        while node > 0 {
            for area in self
                .nodes
                .remove(&(sheet, column, node))
                .unwrap_or_default()
            {
                found.append(&mut self.areas[area]);
            }
            node >>= 1;
        }
        found
    }
}

/// A table of the workbook: its sheet, cells and columns by heading.
struct TablePlace {
    sheet: usize,
    area: ((u32, u32), (u32, u32)),
    columns: HashMap<String, u32>,
}

/// Where the names in formulas are.
struct Names {
    /// The sheets by their names in lower case.
    sheets: HashMap<String, usize>,
    /// Those the original has where they are; a formula naming another may
    /// read any cell.
    tables: HashMap<String, TablePlace>,
    /// The last column used on each sheet: past it there is no cell.
    widths: Vec<u32>,
}

impl Names {
    /// The cells the formula `text` in the row `row` of `sheet` reads; none
    /// when its text does not tell them.
    fn reach(&self, text: &str, sheet: usize, row: u32) -> Option<Vec<Reach>> {
        // A data table has no text: what it reads its attributes tell.
        if text.is_empty() {
            return None;
        }
        let mut found: Vec<Reach> = reads_only_named(text)?
            .into_iter()
            .map(|reference| self.structured(reference, sheet, row))
            .collect::<Option<_>>()?;
        for area in referenced(text).ok()? {
            let sheet = match area.sheet {
                None => sheet,
                Some(name) => *self.sheets.get(&name.to_lowercase())?,
            };
            let columns = area.columns.unwrap_or((1, u32::MAX));
            let rows = area.rows.unwrap_or((1, LEAVES));
            found.push((sheet, (columns.0, columns.1.min(self.widths[sheet])), rows));
        }
        Some(found)
    }

    /// The cells a structured reference such as `Items[[#This Row],[数量]]`
    /// names: all rows of the columns, or with `#This Row` the one.
    fn structured(&self, text: &str, sheet: usize, row: u32) -> Option<Reach> {
        let (name, _) = text.split_once('[')?;
        let body = &text[name.len()..];
        let table = self.tables.get(&name.to_lowercase())?;
        let (columns, rows) = table.area;
        let named: Option<Vec<u32>> = structured_columns(body)
            .iter()
            .map(|column| table.columns.get(column).copied())
            .collect();
        let columns = match named {
            Some(named) if !named.is_empty() => (
                named.iter().copied().min().unwrap(),
                named.iter().copied().max().unwrap(),
            ),
            _ => columns,
        };
        let this_row = body.contains('@') || body.to_lowercase().contains("#this row");
        let inside = table.sheet == sheet && (rows.0..=rows.1).contains(&row);
        let rows = if this_row && inside { (row, row) } else { rows };
        Some((table.sheet, columns, rows))
    }
}

/// The first and last column, and the first and last row, of `range`.
fn corners(range: &Value) -> Result<((u32, u32), (u32, u32))> {
    let area = Area::parse(string(range)?)?;
    let columns = area.columns.context("a range names its columns")?;
    Ok((columns, area.rows.context("a range names its rows")?))
}

/// The cells of a sheet by their places, as (row, column).
fn placed<'a>(cells: impl IntoIterator<Item = &'a Cell>) -> Result<HashMap<(u32, u32), usize>> {
    cells
        .into_iter()
        .enumerate()
        .map(|(index, cell)| {
            let (column, row) = coordinate(&cell.address)?;
            Ok(((row, column), index))
        })
        .collect()
}

/// The cells of `sheet` that array formulas and data tables fill beside the
/// ones holding the formulas, which hold their results, each with the formula
/// and the range it fills. `places` are those of its `cells`.
fn filled<'a>(
    sheet: &'a Value,
    cells: &[&'a Cell],
    places: &HashMap<(u32, u32), usize>,
) -> Result<HashMap<usize, (&'a str, &'a Value)>> {
    let mut filled = HashMap::new();
    for range in sheet["computed"].as_array().into_iter().flatten() {
        if range["kind"] == "pivot" {
            continue;
        }
        let (columns, rows) = corners(&range["range"])?;
        let formula = places
            .get(&(rows.0, columns.0))
            .and_then(|&index| cells[index].formula.as_deref())
            .unwrap_or_default();
        let mut fill = |index: usize| {
            if cells[index].formula.is_none() {
                filled.insert(index, (formula, &range["range"]));
            }
        };
        let size = u64::from(rows.1 - rows.0 + 1) * u64::from(columns.1 - columns.0 + 1);
        if size > cells.len() as u64 {
            for (&(row, column), &index) in places {
                if (rows.0..=rows.1).contains(&row) && (columns.0..=columns.1).contains(&column) {
                    fill(index);
                }
            }
            continue;
        }
        for row in rows.0..=rows.1 {
            for column in columns.0..=columns.1 {
                if let Some(&index) = places.get(&(row, column)) {
                    fill(index);
                }
            }
        }
    }
    Ok(filled)
}

impl Workbook {
    /// Counts every cell array formulas and data tables fill among the
    /// cells, as calculated, whether it has its result or not.
    pub fn hold_filled(&mut self) -> Result<()> {
        self.hold_unfilled();
        for (sheet, cells) in self.sheets.iter().zip(&mut self.cells) {
            let ranges = FilledRanges::new(sheet, &[])?;
            if ranges.is_empty() {
                continue;
            }
            for cell in cells {
                if ranges.at(coordinate(&cell.address)?).is_some() {
                    cell.kind = crate::extraction::CellKind::Formula;
                }
            }
        }
        Ok(())
    }

    /// Counts the cells array formulas and data tables fill that show nothing
    /// among the cells, each at its place in the order of the rows.
    pub fn hold_unfilled(&mut self) {
        for (cells, unfilled) in self.cells.iter_mut().zip(&mut self.unfilled) {
            if unfilled.is_empty() {
                continue;
            }
            cells.append(unfilled);
            cells.sort_by_cached_key(|cell| {
                let place = coordinate(&cell.address);
                place.ok().map(|(column, row)| (row, column))
            });
        }
    }

    /// Gives the formulas of this workbook, written from `original`, the
    /// results they have in `original` where no cell they are calculated
    /// from differs, and takes away those of the others and of the cells
    /// their arrays fill. A cell moved is another cell. Returns the cells left
    /// without a result, by sheet and place in [`Workbook::cells`], those the
    /// arrays fill among them.
    pub fn keep_results(&mut self, original: &Workbook) -> Result<Vec<BTreeSet<usize>>> {
        self.hold_unfilled();
        let mut unknown = vec![BTreeSet::new(); self.cells.len()];
        let name = |sheet: &Value| sheet["name"].as_str().unwrap_or_default().to_lowercase();
        // A sheet renamed keeps its part.
        let parts: HashMap<&str, usize> = original
            .sheets
            .iter()
            .enumerate()
            .filter_map(|(index, sheet)| Some((sheet["part"].as_str()?, index)))
            .collect();
        let was: Vec<Option<usize>> = self
            .sheets
            .iter()
            .map(|sheet| parts.get(sheet["part"].as_str()?).copied())
            .collect();
        let uncalculated = |cell: &Cell| cell.formula.is_some() && cell.value.is_null();
        if !self.cells.iter().flatten().any(uncalculated) {
            return Ok(unknown);
        }
        let places: Vec<_> = self.cells.iter().map(placed).collect::<Result<_>>()?;

        // The cells the two hold otherwise, and the formulas, each with its
        // result in the original.
        let mut changed: Vec<Place> = vec![];
        // Whether anything a formula reads without naming it may differ, as
        // where a sheet is deleted.
        let mut others = was.iter().flatten().count() < original.sheets.len();
        // The tables that are not the original's: a formula may read how many
        // rows one has, which no cell of it tells.
        let mut reshaped = HashSet::new();
        let mut formulas: Vec<(Place, usize, &str, Value)> = vec![];
        let mut dirty: Vec<bool> = vec![];
        let mut widths = vec![];
        for (sheet, cells) in self.cells.iter().enumerate() {
            let held = was[sheet];
            others |= held.is_none_or(|b| {
                let was = &original.sheets[b];
                let now = &self.sheets[sheet];
                was["name"] != now["name"] || was["hidden_rows"] != now["hidden_rows"]
            });
            let tables = held.map(|index| &original.sheets[index]["tables"]);
            let tables = tables.and_then(Value::as_array).into_iter().flatten();
            let areas: HashMap<String, &Value> =
                tables.map(|table| (name(table), &table["range"])).collect();
            for table in self.sheets[sheet]["tables"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if areas.get(&name(table)) != Some(&&table["range"]) {
                    reshaped.insert(name(table));
                }
            }
            // Those a formula fills that show nothing among them, as here.
            let was: Vec<&Cell> = held.map_or(vec![], |index| {
                (original.cells[index].iter())
                    .chain(&original.unfilled[index])
                    .collect()
            });
            let mut was_at = placed(was.iter().copied())?;
            let was_filled = held.map_or(Ok(HashMap::new()), |index| {
                filled(&original.sheets[index], &was, &was_at)
            })?;
            let now: Vec<&Cell> = cells.iter().collect();
            let filled = filled(&self.sheets[sheet], &now, &places[sheet])?;
            let mut width = 1;
            for (index, cell) in cells.iter().enumerate() {
                let (column, row) = coordinate(&cell.address)?;
                width = width.max(column);
                let old = was_at.remove(&(row, column));
                let fills = filled.get(&index).copied();
                let same = old.is_some_and(|old| {
                    if fills.is_some() || was_filled.contains_key(&old) {
                        // Told apart by what fills them, and from where: neither
                        // is a value, and an array moved gives a cell the result
                        // of another.
                        return fills == was_filled.get(&old).copied();
                    }
                    let old = was[old];
                    match (&cell.formula, &old.formula) {
                        (Some(now), Some(old)) => now == old,
                        (None, None) => cell.kind == old.kind && cell.value == old.value,
                        _ => false,
                    }
                });
                let old = old.map(|index| was[index]);
                let place = (sheet, column, row);
                if let Some(text) = cell.formula.as_deref().or(fills.map(|(text, _)| text)) {
                    let result = old.map_or(Value::Null, |old| old.value.clone());
                    formulas.push((place, index, text, result));
                    dirty.push(!same);
                }
                if !same {
                    changed.push(place);
                }
            }
            for &(row, column) in was_at.keys() {
                width = width.max(column);
                changed.push((sheet, column, row));
            }
            widths.push(width);
        }

        let mut names = Names {
            sheets: self
                .sheets
                .iter()
                .enumerate()
                .map(|(index, sheet)| (name(sheet), index))
                .collect(),
            tables: HashMap::new(),
            widths,
        };
        for (sheet, fields) in self.sheets.iter().enumerate() {
            for table in fields["tables"].as_array().into_iter().flatten() {
                if reshaped.contains(&name(table)) {
                    continue;
                }
                let area = corners(&table["range"])?;
                let headed = table["header_rows"] != 0;
                let columns = (area.0.0..=area.0.1.min(names.widths[sheet]))
                    .filter(|_| headed)
                    .filter_map(|column| {
                        let cell = &self.cells[sheet][*places[sheet].get(&(area.1.0, column))?];
                        Some((cell.value.as_str()?.to_lowercase(), column))
                    })
                    .collect();
                let place = TablePlace {
                    sheet,
                    area,
                    columns,
                };
                names.tables.insert(name(table), place);
            }
        }

        others |= !changed.is_empty() || !reshaped.is_empty();
        let mut readers = Readers::default();
        for (number, ((sheet, _, row), _, text, _)) in formulas.iter().enumerate() {
            match names.reach(text, *sheet, *row) {
                Some(reaches) => {
                    for reach in reaches {
                        readers.add(reach, number);
                    }
                }
                None if others && !dirty[number] => {
                    dirty[number] = true;
                    changed.push(formulas[number].0);
                }
                None => {}
            }
        }
        while let Some(place) = changed.pop() {
            for number in readers.take(place) {
                if !std::mem::replace(&mut dirty[number], true) {
                    changed.push(formulas[number].0);
                }
            }
        }

        let kept: Vec<(usize, usize, Value)> = formulas
            .into_iter()
            .zip(dirty)
            .map(|(((sheet, _, _), index, _, result), dirty)| {
                let result = if dirty { Value::Null } else { result };
                (sheet, index, result)
            })
            .collect();
        for (sheet, index, result) in kept {
            if result.is_null() {
                unknown[sheet].insert(index);
            }
            let cell = &mut self.cells[sheet][index];
            // One filled with an empty text holds nothing, as import reads it.
            let nothing = cell.formula.is_none() && result == "";
            cell.value = if nothing { Value::Null } else { result };
        }
        Ok(unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_workbook::Package;
    use super::*;

    /// A worksheet of `cells`, each `<address>=<value>`, `<address>:<formula>`
    /// or `<address>:<formula>=><result>`.
    fn sheet(cells: &str) -> String {
        let mut rows: BTreeMap<u32, String> = BTreeMap::new();
        for cell in cells.split(' ') {
            let (address, held) = cell.split_at(cell.find([':', '=']).unwrap());
            let (formula, value) = match held.strip_prefix(':') {
                Some(held) => match held.split_once("=>") {
                    Some((formula, value)) => (Some(formula), Some(value)),
                    None => (Some(held), None),
                },
                None => (None, held.strip_prefix('=')),
            };
            let formula = formula.map_or(String::new(), |f| {
                format!("<f>{}</f>", f.replace('<', "&lt;"))
            });
            let value = value.map_or(String::new(), |v| format!("<v>{v}</v>"));
            let row = coordinate(address).unwrap().1;
            rows.entry(row)
                .or_default()
                .push_str(&format!(r#"<c r="{address}">{formula}{value}</c>"#));
        }
        let rows: String = rows
            .iter()
            .map(|(row, cells)| format!(r#"<row r="{row}">{cells}</row>"#))
            .collect();
        format!(r#"<worksheet xmlns="{NS}"><sheetData>{rows}</sheetData></worksheet>"#)
    }

    fn book(first: &str, second: &str) -> Workbook {
        let package = Package::sheet(sheet(first)).and_sheet("税率", sheet(second));
        Workbook::from_bytes(package.bytes()).unwrap()
    }

    /// `cells` as a write leaves them, without the results of the formulas.
    fn written(cells: &str) -> String {
        cells
            .split(' ')
            .map(|cell| cell.split("=>").next().unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The results the formulas of S keep, as `<address>=<result>`, when the
    /// workbook of `before` and a sheet of rates is written as `after`.
    fn kept(before: (&str, &str), after: (&str, &str)) -> String {
        let original = book(before.0, before.1);
        let mut now = book(&written(after.0), &written(after.1));
        let unknown = now.keep_results(&original).unwrap();
        now.cells[0]
            .iter()
            .enumerate()
            .filter(|(index, cell)| cell.formula.is_some() && !unknown[0].contains(index))
            .map(|(_, cell)| format!("{}={}", cell.address, cell.value))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_formula_keeps_its_result_until_a_cell_it_is_calculated_from_changes() {
        let rates = "A1=8 A2=10";
        // A chain, a range, a running total, another sheet, whole columns and
        // a cell that was empty.
        let cells = "A1=1 A2=2 A3=3 B1:A1*2=>2 B2:A2*2=>4 B3:A3*2=>6 C1:SUM(B$1:B1)=>2 C2:SUM(B$1:B2)=>6 C3:SUM(B$1:B3)=>12 D1:'税率'!$A$2=>10 E1:SUM(A:A)=>6 F1:A9+A1=>1 G1:1+1=>2";
        let edited = |from: &str, to: &str| kept((cells, rates), (&cells.replace(from, to), rates));
        let all = "B1=2 C1=2 D1=10 E1=6 F1=1 G1=2 B2=4 C2=6 B3=6 C3=12";
        assert_eq!(edited("x", "x"), all);
        assert_eq!(
            edited("A2=2", "A2=5"),
            "B1=2 C1=2 D1=10 F1=1 G1=2 B3=6",
            "the row edited and what adds it up"
        );
        assert_eq!(
            edited(" A2=2", ""),
            "B1=2 C1=2 D1=10 F1=1 G1=2 B3=6",
            "a cell cleared"
        );
        assert_eq!(edited("A3=3", "A3=3 A9=4"), all.replace("E1=6 F1=1 ", ""));
        assert_eq!(
            edited("B3:A3*2", "B3:A3*3"),
            "B1=2 C1=2 D1=10 E1=6 F1=1 G1=2 B2=4 C2=6",
            "a formula edited"
        );
        assert_eq!(
            kept((cells, rates), (cells, "A1=8 A2=12")),
            all.replace("D1=10 ", "")
        );
        // The original had no result to keep.
        assert_eq!(kept(("A1=1 B1:A1", rates), ("A1=1 B1:A1", rates)), "");
    }

    #[test]
    fn a_formula_that_may_read_any_cell_keeps_its_result_while_none_changes() {
        for formula in [
            "INDIRECT(\"A1\")",
            "消費税*2",
            "SUM(A1:INDEX(A1:A2,2))",
            "SUM((A1):A2)",
            "SUBTOTAL(9,A1:A1)",
            "SUM(S:税率!A1)",
            "無い!A1",
            "Items[数量]",
        ] {
            let cells = format!("A1=1 A2=2 B1:{formula}=>7");
            let rates = "A1=8";
            let same = kept((&cells, rates), (&cells, rates));
            assert_eq!(same, "B1=7", "{formula}");
            assert_eq!(kept((&cells, rates), (&cells, "A1=9")), "", "{formula}");
        }
    }

    /// A sheet deleted takes the results of the formulas that read it, by
    /// name or without one, and one renamed is the sheet it was.
    #[test]
    fn a_sheet_deleted_takes_the_results_read_from_it() {
        let cells = "A1=1 B1:A1*2=>2 C1:'税率'!A1=>8 D1:消費税=>8";
        let original = book(cells, "A1=8");
        let lost = |cells: &str, other: Option<&str>| {
            let mut package = Package::sheet(sheet(cells));
            if let Some(name) = other {
                package = package.and_sheet(name, sheet("A1=8"));
            }
            let mut now = Workbook::from_bytes(package.bytes()).unwrap();
            let unknown = now.keep_results(&original).unwrap();
            let lost: Vec<&str> = unknown[0]
                .iter()
                .map(|&index| &*now.cells[0][index].address)
                .collect();
            lost.join(" ")
        };
        assert_eq!(lost(cells, Some("税率")), "");
        let deleted = written(cells).replace("'税率'!A1", "#REF!");
        assert_eq!(lost(&deleted, None), "C1 D1");
        // Another edit once the sheet is renamed.
        let elsewhere = "A1=1 B1:A1*2 C1:'率'!A1 D1:消費税 Z9=1";
        assert_eq!(lost(elsewhere, Some("率")), "C1 D1");
    }

    /// No result an edit may make another is written, whichever sheet holds
    /// the formula: a workbook read again would take it for the one it has.
    #[test]
    fn stale_results_are_written_on_no_sheet() {
        let first = "A1=1 A2=2 B1:A1*2=>2 C1:SUM(S:税率!A1)=>9 D1=4";
        let second = "A1=8 B1:SUM(S!A1:A3)=>3 C1:A1*2=>16";
        let original = book(first, second);
        let folder = tempfile::tempdir().unwrap();
        let results = |operations: Value, changes: Value| {
            let path = folder.path().join("written.xlsx");
            let list = |value: &Value| value.as_array().unwrap().clone();
            let report = original
                .patch_with_fonts(
                    &path,
                    &list(&operations),
                    &list(&changes),
                    &[],
                    &[],
                    &BTreeMap::new(),
                )
                .unwrap_or_else(|error| panic!("{operations}: {error:#}"));
            let now = Workbook::open(&path).unwrap();
            fs::remove_file(&path).unwrap();
            let held = (now.cells.iter().flatten())
                .filter(|cell| cell.formula.is_some() && !cell.value.is_null())
                .count();
            let calculates = now.parts["xl/workbook.xml"]
                .windows(18)
                .any(|text| text == b"fullCalcOnLoad=\"1\"");
            assert_eq!(report["requires_excel_recalculation"], calculates);
            (held, calculates)
        };
        let operation = |mut operation: Value| {
            operation["id"] = json!("op");
            operation["reason"] = json!("r");
            json!([operation])
        };
        for operations in [
            operation(json!({"kind":"delete_rows","sheet":"S","at":2,"count":1})),
            operation(json!({"kind":"move_columns","sheet":"S","at":4,"to":1,"count":1})),
            operation(json!({"kind":"delete_sheet","sheet":"税率"})),
            // Among the sheets a 3-D reference spans.
            operation(json!({"kind":"copy_sheet","from":"S","name":"T","after":"S"})),
        ] {
            assert_eq!(
                results(operations.clone(), json!([])),
                (0, true),
                "{operations}"
            );
        }
        let value = json!([{"sheet":"S","cell":"A3","before":null,"after":5}]);
        assert_eq!(results(json!([]), value), (0, true));
        // A sheet by another name holds what it held.
        let renamed = operation(json!({"kind":"rename_sheet","sheet":"税率","name":"率"}));
        assert_eq!(results(renamed, json!([])), (4, false));
    }

    /// Structured references read the columns they name, in the row of the
    /// formula where they say so; the cells an array formula fills are its
    /// results.
    #[test]
    fn tables_and_arrays_are_followed() {
        let sheet = |a2: &str, d3: &str, results: bool| {
            let v = |value: &str| {
                if results {
                    format!("<v>{value}</v>")
                } else {
                    String::new()
                }
            };
            let text = |address: &str, text: &str| {
                format!(r#"<c r="{address}" t="inlineStr"><is><t>{text}</t></is></c>"#)
            };
            format!(
                r#"<worksheet xmlns="{NS}" xmlns:r="{REL}"><sheetData><row r="1">{}{}{}</row><row r="2"><c r="A2"><v>{a2}</v></c><c r="C2"><f>Items[[#This Row],[数量]]*2</f>{}</c><c r="E2"><f>SUM(Items[数量])</f>{}</c><c r="F2"><f t="array" ref="F2:F3">D2:D3*2</f>{}</c></row><row r="3"><c r="A3"><v>3</v></c><c r="C3"><f>Items[[#This Row],[数量]]*2</f>{}</c><c r="D3"><v>{d3}</v></c><c r="F3">{}</c></row></sheetData><tableParts count="1"><tablePart r:id="t"/></tableParts></worksheet>"#,
                text("A1", "数量"),
                text("B1", "備考"),
                text("C1", "金額"),
                v("2"),
                v("4"),
                v("0"),
                v("6"),
                v("8"),
            )
        };
        let open = |sheet: String, area: &str| {
            let table = format!(
                r#"<table xmlns="{NS}" id="1" name="Items" displayName="Items" ref="{area}"><tableColumns count="3"><tableColumn id="1" name="数量"/><tableColumn id="2" name="備考"/><tableColumn id="3" name="金額"/></tableColumns></table>"#
            );
            let rels = format!(
                r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="t" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#
            );
            let package = Package::sheet(sheet)
                .part("xl/tables/table1.xml", table)
                .part("xl/worksheets/_rels/sheet1.xml.rels", rels);
            Workbook::from_bytes(package.bytes()).unwrap()
        };
        let original = open(sheet("1", "4", true), "A1:C3");
        let left = |a2: &str, d3: &str, area: &str| {
            let mut now = open(sheet(a2, d3, false), area);
            let unknown = now.keep_results(&original).unwrap();
            let lost: Vec<&str> = unknown[0]
                .iter()
                .map(|&i| &*now.cells[0][i].address)
                .collect();
            lost.join(" ")
        };
        let kept = |a2: &str, d3: &str| left(a2, d3, "A1:C3");
        assert_eq!(kept("1", "4"), "");
        // A table of one more row, empty but counted by `ROWS`.
        assert_eq!(left("1", "4", "A1:C4"), "C2 E2 C3");
        assert_eq!(kept("9", "4"), "C2 E2");
        assert_eq!(kept("1", "5"), "F2 F3");
    }

    /// The cells an array formula or a data table fills hold results as the
    /// one with the formula does: an edit takes them all away, and each comes
    /// back where nothing it is calculated from differs.
    #[test]
    fn the_cells_a_formula_fills_lose_their_results_with_it() {
        let array = r#"<c r="C1" t="str"><f t="array" ref="C1:C2">A1:A2&amp;"x"</f><v>1x</v></c>"#;
        let table =
            r#"<c r="E1"><f t="dataTable" ref="E1:E2" dt2D="0" dtr="0" r1="A9"/><v>7</v></c>"#;
        // Its text is the same wherever the array is.
        let list = r#"<c r="G1"><f t="array" ref="G1:G3">{4;5;6}</f><v>4</v></c>"#;
        let content = format!(
            r#"<sheetData><row r="1"><c r="A1"><v>1</v></c>{array}{table}{list}</row><row r="2"><c r="A2"><v>2</v></c><c r="C2" t="str"><v>2x</v></c><c r="E2"><v>8</v></c><c r="G2"><v>5</v></c></row><row r="3"><c r="A3"><v>3</v></c><c r="G3"><v>6</v></c></row></sheetData>"#
        );
        let original = Package::content(&content).workbook();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("written.xlsx");
        let shown = |operations: Value, cell: &str| {
            let list = |value: &Value| value.as_array().unwrap().clone();
            let before = if cell == "D3" { Value::Null } else { json!(3) };
            let changes = json!([{"sheet":"S","cell":cell,"before":before,"after":5}]);
            original
                .patch_with_operations(&path, &list(&operations), &list(&changes))
                .unwrap_or_else(|error| panic!("{operations} {cell}: {error:#}"));
            let mut now = Workbook::open(&path).unwrap();
            fs::remove_file(&path).unwrap();
            let held: Vec<String> = (now.cells[0].iter())
                .filter(|cell| !cell.address.starts_with(['A', 'D']) && !cell.value.is_null())
                .map(|cell| cell.address.to_string())
                .collect();
            assert!(held.is_empty(), "{operations} {cell}: {held:?}");
            now.keep_results(&original).unwrap();
            let places = (now.cells[0].iter()).map(|cell| {
                let (column, row) = coordinate(&cell.address).unwrap();
                (row, column)
            });
            assert!(places.is_sorted(), "{operations} {cell}");
            let mut kept: Vec<String> = (now.cells[0].iter())
                .filter(|cell| !cell.address.starts_with(['A', 'D']) && !cell.value.is_null())
                .map(|cell| format!("{}={}", cell.address, cell.value))
                .collect();
            kept.sort();
            kept.join(" ")
        };
        // What a data table reads its text does not tell.
        let array = r#"C1="1x" C2="2x" G1=4 G2=5 G3=6"#;
        assert_eq!(shown(json!([]), "A3"), array);
        assert_eq!(shown(json!([]), "D3"), array);
        let row =
            json!([{"id":"op","kind":"insert_rows","sheet":"S","at":4,"count":1,"reason":"r"}]);
        assert_eq!(shown(row, "A3"), array);
        let above =
            json!([{"id":"op","kind":"insert_rows","sheet":"S","at":1,"count":1,"reason":"r"}]);
        assert_eq!(shown(above, "A4"), "");
    }

    /// An empty text is a result a formula gives the cells it fills like any
    /// other: a cell nothing changed does not count as changed for it.
    #[test]
    fn a_cell_filled_with_an_empty_text_is_as_it_was() {
        let content = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c><c r="C1" t="str"><f t="array" ref="C1:C2">IF(A1:A2=1,"x","")</f><v>x</v></c><c r="D1"><f>COUNTIF(C1:C2,"x")</f><v>1</v></c></row><row r="2"><c r="A2"><v>2</v></c><c r="C2" t="str"><v></v></c></row><row r="3"><c r="A3"><v>3</v></c></row></sheetData>"#;
        let original = Package::content(content).workbook();
        let folder = tempfile::tempdir().unwrap();
        let unknown = |cell: &str, before: u32| {
            let path = folder.path().join("written.xlsx");
            let changes = [json!({"sheet":"S","cell":cell,"before":before,"after":5})];
            original
                .patch_with_operations(&path, &[], &changes)
                .unwrap();
            let mut now = Workbook::open(&path).unwrap();
            fs::remove_file(&path).unwrap();
            let unknown = now.keep_results(&original).unwrap();
            let unknown = unknown[0].iter().map(|&at| &*now.cells[0][at].address);
            unknown.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(unknown("A3", 3), "");
        assert_eq!(unknown("A2", 2), "C1 D1 C2");
    }
}
