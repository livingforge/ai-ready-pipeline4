//! The rows a stored sheet keeps its cells in. Written an object to a cell,
//! the names of its members and its address were most of what a sheet
//! stored; a row names itself once, each of its columns once, and a format
//! once for the cells that have it:
//!
//! ```json
//! {"number_formats": {"@": "B..C E"}, "row": 7, "values": {"B": "010", "C": "00437", "E": "◎"}}
//! ```
//!
//! `values` has every cell of the row by its column. `types`, `formulas`,
//! `ids` and `positions` have those members of the cells that store them,
//! by column too. `number_formats`, `fonts` and `styles` have the columns of
//! the cells that store each: runs of columns next to each other in the row
//! ([`runs`]), under the format, or the index of the font or the style,
//! [`NONE`] for null.
//!
//! The cells keep their order, which their pointers count by: a row is the
//! cells one after another in it whose columns rise, so a cell out of that
//! order begins another line of its row.
use super::Cell;
use crate::{
    data,
    excel::{cell_coordinate, column_name},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::ops::Range;

/// The members of a stored cell a row has by column, and its own of them.
const BY_COLUMN: [(&str, &str); 5] = [
    ("value", VALUES),
    ("type", "types"),
    ("formula", "formulas"),
    ("id", "ids"),
    ("position", "positions"),
];
/// The members of a stored cell a row has the columns of, and its own of
/// them.
const GROUPED: [(&str, &str); 3] = [
    ("number_format", "number_formats"),
    ("font", "fonts"),
    ("style", "styles"),
];
const ROW: &str = "row";
const VALUES: &str = "values";
/// The name of a null font or style.
const NONE: &str = "none";

/// Whether the cell at `next` goes on the line of the cell at `last`, each a
/// column and a row.
fn follows(last: (u32, u32), next: (u32, u32)) -> bool {
    next.1 == last.1 && next.0 > last.0
}

/// The ranges of `cells` of about `size` each that hold whole rows, one
/// empty range for none.
pub(super) fn parts<'a>(
    cells: impl Iterator<Item = Cell<'a>>,
    size: usize,
) -> Result<Vec<Range<usize>>> {
    let mut parts = vec![];
    let (mut start, mut end) = (0, 0);
    let mut last = None;
    for cell in cells {
        let place = cell_coordinate(cell.address())?;
        if end - start >= size && !last.is_some_and(|last| follows(last, place)) {
            parts.push(start..end);
            start = end;
        }
        last = Some(place);
        end += 1;
    }
    if start < end || parts.is_empty() {
        parts.push(start..end);
    }
    Ok(parts)
}

/// The rows of `cells`, each as it is stored: of the cells one after another
/// in it, as `stored` gives them.
pub(super) fn of<'a>(
    cells: impl Iterator<Item = Cell<'a>>,
    stored: impl Fn(Cell<'a>) -> Result<Value>,
) -> Result<Vec<Value>> {
    let mut rows = vec![];
    let mut row: Vec<(u32, Value)> = vec![];
    let mut last = None;
    for cell in cells {
        let place = cell_coordinate(cell.address())?;
        if let Some(last) = last
            && !follows(last, place)
        {
            rows.push(pack(last.1, std::mem::take(&mut row))?);
        }
        last = Some(place);
        row.push((place.0, stored(cell)?));
    }
    if let Some((_, number)) = last {
        rows.push(pack(number, row)?);
    }
    Ok(rows)
}

/// The row `number` of the stored cells `cells`, each with its column.
fn pack(number: u32, cells: Vec<(u32, Value)>) -> Result<Value> {
    let columns: Vec<u32> = cells.iter().map(|(column, _)| *column).collect();
    let mut by_column: [Map<String, Value>; BY_COLUMN.len()] = Default::default();
    // By the name each group is stored under, the places in the row of its
    // cells.
    let mut grouped: [Vec<(String, Vec<usize>)>; GROUPED.len()] = Default::default();
    for (at, (column, mut cell)) in cells.into_iter().enumerate() {
        let name = column_name(column)?;
        ensure_typed(&cell).with_context(|| format!("cell {name}{number}"))?;
        let members = cell.as_object_mut().context("cell must be an object")?;
        for ((key, _), own) in BY_COLUMN.iter().zip(&mut by_column) {
            if let Some(value) = members.remove(*key) {
                own.insert(name.clone(), value);
            }
        }
        for ((key, _), groups) in GROUPED.iter().zip(&mut grouped) {
            let group = match members.remove(*key) {
                None => continue,
                Some(Value::Null) => NONE.to_owned(),
                Some(Value::String(format)) => format,
                Some(index) => index.to_string(),
            };
            match groups.iter_mut().find(|(known, _)| *known == group) {
                Some((_, places)) => places.push(at),
                None => groups.push((group, vec![at])),
            }
        }
        members.remove("address");
        if let Some(key) = members.keys().next() {
            bail!("cell {name}{number} stores {key}, which its row has no place for");
        }
    }
    let mut row = Map::new();
    row.insert(ROW.into(), json!(number));
    for ((_, own), values) in BY_COLUMN.iter().zip(by_column) {
        if !values.is_empty() {
            row.insert((*own).into(), Value::Object(values));
        }
    }
    for ((_, own), groups) in GROUPED.iter().zip(grouped) {
        if !groups.is_empty() {
            let groups = groups
                .into_iter()
                .map(|(group, places)| Ok((group, json!(runs(&columns, &places)?))))
                .collect::<Result<Map<_, _>>>()?;
            row.insert((*own).into(), Value::Object(groups));
        }
    }
    Ok(Value::Object(row))
}

/// The columns at `places`, in order, of the `columns` of a row, those next
/// to each other in the row as one run: `B..D F`. A run takes in the cells
/// of the row between its ends, whichever columns the row has none in.
fn runs(columns: &[u32], places: &[usize]) -> Result<String> {
    let mut out = String::new();
    let mut rest = places;
    while let Some(&first) = rest.first() {
        let length = rest
            .iter()
            .enumerate()
            .take_while(|&(at, &place)| place == first + at)
            .count();
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&column_name(columns[first])?);
        if length > 1 {
            out.push_str("..");
            out.push_str(&column_name(columns[first + length - 1])?);
        }
        rest = &rest[length..];
    }
    Ok(out)
}

/// The places in the row of `columns` that [`runs`] wrote as `text`.
fn places(columns: &[u32], text: &str) -> Result<Vec<usize>> {
    let place = |name: &str| {
        let (column, _) = cell_coordinate(&format!("{name}1"))?;
        columns
            .binary_search(&column)
            .ok()
            .with_context(|| format!("the row has no cell in column {name}"))
    };
    let mut places = vec![];
    for run in text.split(' ') {
        let (first, last) = run.split_once("..").unwrap_or((run, run));
        places.extend(place(first)?..=place(last)?);
    }
    Ok(places)
}

/// The cells of the stored row `row`, each as `stored` of [`of`] gave it.
pub(super) fn cells(row: Value) -> Result<Vec<Value>> {
    let Value::Object(mut row) = row else {
        bail!("a row of cells must be an object")
    };
    let number = row
        .remove(ROW)
        .and_then(|number| number.as_u64())
        .context("a row of cells names no row")?;
    let mut unpack = || -> Result<Vec<Value>> {
        let Some(Value::Object(values)) = row.remove(VALUES) else {
            bail!("no values")
        };
        // Read in order of the names of the columns, AA before B.
        let mut cells = Vec::with_capacity(values.len());
        for (name, value) in values {
            let address = format!("{name}{number}");
            let (column, _) = cell_coordinate(&address)?;
            let mut cell = Map::new();
            cell.insert("address".into(), Value::String(address));
            cell.insert("value".into(), value);
            cells.push((column, cell));
        }
        cells.sort_unstable_by_key(|(column, _)| *column);
        let (columns, mut cells): (Vec<u32>, Vec<Map<String, Value>>) = cells.into_iter().unzip();
        for (key, own) in &BY_COLUMN[1..] {
            let Some(members) = row.remove(*own) else {
                continue;
            };
            let Value::Object(members) = members else {
                bail!("{own} must be an object")
            };
            for (name, value) in members {
                let [at] = places(&columns, &name)?[..] else {
                    bail!("{own} names {name}, which is no column")
                };
                cells[at].insert((*key).into(), value);
            }
        }
        for (key, own) in GROUPED {
            let Some(groups) = row.remove(own) else {
                continue;
            };
            let Value::Object(groups) = groups else {
                bail!("{own} must be an object")
            };
            for (group, runs) in groups {
                let value = match group.as_str() {
                    _ if key == "number_format" => json!(group),
                    NONE => Value::Null,
                    index => json!(
                        index
                            .parse::<u32>()
                            .with_context(|| format!("{own} names {index}, no index"))?
                    ),
                };
                let runs = runs.as_str().context("columns must be a string")?;
                for at in places(&columns, runs)? {
                    ensure!(
                        cells[at].insert(key.into(), value.clone()).is_none(),
                        "{own} names a column twice"
                    );
                }
            }
        }
        if let Some(key) = row.keys().next() {
            bail!("unknown member {key}");
        }
        cells
            .into_iter()
            .map(|cell| {
                let cell = Value::Object(cell);
                ensure_typed(&cell)?;
                Ok(cell)
            })
            .collect()
    };
    unpack().with_context(|| format!("row {number} of the cells"))
}

/// Refuses a stored cell whose type, when it names one, is not that of its
/// value and formula, which the contract cannot tell of a row: only a
/// formula cell has a formula, and an error is a text.
fn ensure_typed(cell: &Value) -> Result<()> {
    let Some(kind) = cell.get("type") else {
        return Ok(());
    };
    let value = &cell["value"];
    let holds = match kind.as_str() {
        Some("string" | "error") => value.is_string(),
        Some("number") => value.is_number(),
        Some("boolean") => value.is_boolean(),
        Some("null") => value.is_null(),
        Some("formula") => true,
        _ => false,
    };
    ensure!(
        holds && cell["formula"].is_string() == (kind == "formula"),
        "type {kind} is not that of its value"
    );
    Ok(())
}

/// The stored `row` on one line, as [`data::line`] writes it but with its
/// cells in order of their columns: `Z` before `AA`.
pub(super) fn line(row: &Value) -> String {
    let wide = |members: &Map<String, Value>| members.keys().any(|name| name.len() > 1);
    let Some(members) = row
        .as_object()
        .filter(|row| row[VALUES].as_object().is_some_and(wide))
    else {
        return data::line(row);
    };
    let mut out = String::from("{");
    for (at, (key, value)) in members.iter().enumerate() {
        if at > 0 {
            out.push_str(", ");
        }
        out.push_str(&data::line(&json!(key)));
        out.push_str(": ");
        match value.as_object() {
            Some(columns) if BY_COLUMN.iter().any(|(_, own)| own == key) => {
                let mut columns: Vec<_> = columns.iter().collect();
                columns.sort_by_key(|(name, _)| (name.len(), name.as_str()));
                out.push('{');
                for (at, (name, value)) in columns.into_iter().enumerate() {
                    if at > 0 {
                        out.push_str(", ");
                    }
                    out.push('"');
                    out.push_str(name);
                    out.push_str("\": ");
                    out.push_str(&data::line(value));
                }
                out.push('}');
            }
            _ => out.push_str(&data::line(value)),
        }
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extraction::Sheet;

    /// The cells of a sheet given as JSON.
    fn sheet(cells: Value) -> Sheet {
        Sheet::from_value(json!({"name":"S","cells":cells}), 0).unwrap()
    }

    /// The rows of `sheet`, whose cells store their address, value and what
    /// `also` gives of each.
    fn rows(sheet: &Sheet, also: impl Fn(&str) -> Value) -> Vec<Value> {
        of(sheet.cells.iter(), |cell| {
            let mut stored = json!({"address":cell.address(),"value":cell.value().to_json()});
            for (key, value) in also(cell.address()).as_object().into_iter().flatten() {
                stored[key] = value.clone();
            }
            Ok(stored)
        })
        .unwrap()
    }

    /// The addresses of the cells `rows` give back.
    fn addresses(rows: &[Value]) -> Vec<String> {
        rows.iter()
            .flat_map(|row| cells(row.clone()).unwrap())
            .map(|cell| cell["address"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_row_has_each_of_its_columns_and_formats_once() {
        let columns = ["B", "C", "E", "F", "Z", "AA", "AB"];
        let sheet = sheet(
            columns
                .iter()
                .map(|column| json!({"address":format!("{column}7"),"value":*column}))
                .collect(),
        );
        let rows = rows(&sheet, |address| match address {
            "B7" => json!({"number_format":"@","style":2}),
            "C7" | "E7" => json!({"number_format":"@"}),
            "F7" => json!({"font":null,"type":"error"}),
            "AA7" => json!({"number_format":"@","style":2,"formula":"1+2"}),
            _ => json!({}),
        });
        assert_eq!(rows.len(), 1);
        // A run takes in the cells of the row between its ends: the row has
        // none in D.
        assert_eq!(rows[0]["number_formats"], json!({"@":"B..E AA"}));
        assert_eq!(rows[0]["styles"], json!({"2":"B AA"}));
        assert_eq!(rows[0]["fonts"], json!({"none":"F"}));
        // Z is written before AA, which a map of names puts first.
        assert_eq!(
            line(&rows[0]),
            r#"{"fonts": {"none": "F"}, "formulas": {"AA": "1+2"}, "number_formats": {"@": "B..E AA"}, "row": 7, "styles": {"2": "B AA"}, "types": {"F": "error"}, "values": {"B": "B", "C": "C", "E": "E", "F": "F", "Z": "Z", "AA": "AA", "AB": "AB"}}"#
        );
        let back = cells(serde_json::from_str(&line(&rows[0])).unwrap()).unwrap();
        assert_eq!(
            back[5],
            json!({"address":"AA7","value":"AA","number_format":"@","style":2,"formula":"1+2"})
        );
        assert_eq!(
            back[3],
            json!({"address":"F7","value":"F","font":null,"type":"error"})
        );
    }

    #[test]
    fn cells_out_of_the_order_of_their_row_keep_their_places() {
        let given = ["B1", "A1", "C1", "A2", "A2", "B1"];
        let sheet = sheet(
            given
                .iter()
                .map(|address| json!({"address":*address,"value":1}))
                .collect(),
        );
        let rows = rows(&sheet, |_| json!({}));
        let numbers: Vec<_> = rows.iter().map(|row| row["row"].clone()).collect();
        assert_eq!(numbers, [1, 1, 2, 2, 1].map(|number| json!(number)));
        assert_eq!(addresses(&rows), given);
        // A part holds whole rows, however small it is asked to be.
        let parts = parts(sheet.cells.iter(), 1).unwrap();
        assert_eq!(parts, [0..1, 1..3, 3..4, 4..5, 5..6]);
        assert_eq!(
            super::parts(sheet.cells.iter(), 2).unwrap(),
            [0..3, 3..5, 5..6]
        );
        let none = Range { start: 0, end: 0 };
        assert_eq!(super::parts(std::iter::empty(), 2).unwrap(), [none]);
    }

    #[test]
    fn a_row_that_is_not_of_its_cells_is_refused() {
        let error = |row: Value| format!("{:#}", cells(row).unwrap_err());
        let row = |key: &str, value: Value| {
            let mut row = json!({"row":3,"values":{"A":"x","C":1}});
            row[key] = value;
            row
        };
        assert!(cells(row("types", json!({"A":"string"}))).is_ok());
        for (refused, told) in [
            (row("types", json!({"C":"error"})), "type"),
            (row("types", json!({"A":"formula"})), "type"),
            (
                json!({"row":3,"values":{"A":"x"},"types":{"A":"string"},"formulas":{"A":"1"}}),
                "type",
            ),
            (row("formulas", json!({"B":"1"})), "no cell in column B"),
            (row("styles", json!({"1":"A..B"})), "no cell in column B"),
            (row("styles", json!({"1":"A","2":"A..C"})), "twice"),
            (row("styles", json!({"x":"A"})), "no index"),
            (row("cells", json!({})), "unknown member cells"),
            (json!({"row":3}), "no values"),
            (json!({"values":{"A":1}}), "names no row"),
        ] {
            let message = error(refused.clone());
            assert!(message.contains(told), "{refused}: {message}");
        }
    }
}
