use super::*;

/// The most empty cells between two numbers of a column for the numbers to
/// count as one run: a record laid out over several rows holds its number in
/// the first of them.
const GAP: u32 = 3;

/// A whole number a cell holds, and whether as a number or as text (with the
/// width of text padded with zeros, as `01`).
#[derive(Clone, Copy, PartialEq)]
struct Number {
    value: i64,
    text: bool,
    width: usize,
}

impl Number {
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => {
                let value = number.as_i64().or_else(|| {
                    number
                        .as_f64()
                        .filter(|float| float.fract() == 0.0 && float.abs() < 1e9)
                        .map(|float| float as i64)
                })?;
                Some(Self {
                    value,
                    text: false,
                    width: 0,
                })
            }
            Value::String(text) => {
                let digits = text.trim();
                if digits.is_empty()
                    || digits.len() > 6
                    || !digits.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return None;
                }
                Some(Self {
                    value: digits.parse().ok()?,
                    text: true,
                    width: if digits.starts_with('0') && digits.len() > 1 {
                        digits.len()
                    } else {
                        0
                    },
                })
            }
            _ => None,
        }
    }

    /// `value` written as this number is.
    fn write(self, value: i64) -> Value {
        if self.text {
            json!(format!("{value:0width$}", width = self.width))
        } else {
            json!(value)
        }
    }
}

impl Store {
    /// Warnings for the numbers a `rows insert` without `--renumber` wrote
    /// into the running numbers of a table: `inserted` is its reply. A
    /// column runs where the records above the new ones number up to `n`
    /// (the one before it `n - 1`, or `n` is 1); the first rows of the new
    /// records are to go on with `n + 1`, and the record below, when it
    /// numbers `n + 1` itself, is to move down. Each warning names the
    /// numbers expected and points to `--renumber`.
    pub fn numbering_warnings(
        &self,
        id: &str,
        proposal: bool,
        sheet: &str,
        inserted: &Value,
    ) -> Result<Vec<String>> {
        let row_of = |key: &str| -> Option<u32> { inserted["span"][key].as_str()?.parse().ok() };
        let (Some(first), Some(last), Some(written)) = (
            row_of("first"),
            row_of("last"),
            inserted["written"].as_object(),
        ) else {
            return Ok(vec![]);
        };
        let operation = inserted["operation"]["id"].as_str().unwrap_or_default();
        let group = inserted["operation"]["style_rows"]
            .as_u64()
            .map_or(1, |rows| rows.max(1) as u32);
        let reach = GAP.max(group);
        // The numbers the first row of each new record writes, by column.
        let mut numbers: BTreeMap<String, Vec<(u32, Number)>> = BTreeMap::new();
        for (key, values) in written {
            let Some(index) = key
                .strip_prefix(&format!("{operation}-"))
                .and_then(|n| n.parse::<u32>().ok())
                .filter(|n| *n >= 1)
            else {
                continue;
            };
            if (index - 1) % group != 0 {
                continue;
            }
            for (column, value) in values.as_object().into_iter().flatten() {
                if let Some(number) = Number::read(value) {
                    numbers
                        .entry(column.clone())
                        .or_default()
                        .push((first + index - 1, number));
                }
            }
        }
        if numbers.is_empty() {
            return Ok(vec![]);
        }
        let (reading, _) = self.extraction_view(id, proposal, &[sheet.to_owned()])?;
        let sheets: Vec<&Value> = match reading.get("sheets") {
            Some(Value::Array(sheets)) => sheets.iter().collect(),
            Some(Value::Object(sheets)) => sheets.values().collect(),
            _ => vec![],
        };
        let Some(shown) = sheets.into_iter().find(|shown| shown["name"] == sheet) else {
            return Ok(vec![]);
        };
        // Planned rows are not in the sheet yet: the rows below them are
        // still where the new ones go.
        let below_from = if inserted["state"] == "written" {
            last + 1
        } else {
            first
        };
        let mut warnings = vec![];
        for (letters, mut new) in numbers {
            new.sort_by_key(|(row, _)| *row);
            let Ok(column) = excel::column_number(&letters) else {
                continue;
            };
            let mut held: BTreeMap<u32, &Value> = BTreeMap::new();
            for cell in shown["cells"].as_array().into_iter().flatten() {
                if let Some((at, row)) = cell["address"]
                    .as_str()
                    .and_then(|address| excel::coordinate(address).ok())
                    && at == column
                    && !cell["value"].is_null()
                    && cell["value"] != ""
                {
                    held.insert(row, &cell["value"]);
                }
            }
            let nearest_above = |row: u32| {
                (row.saturating_sub(reach)..row)
                    .rev()
                    .find_map(|at| held.get(&at).map(|value| (at, *value)))
            };
            let Some((above_row, above)) = nearest_above(first) else {
                continue;
            };
            let Some(above) = Number::read(above) else {
                continue;
            };
            let runs = above.value == 1
                || nearest_above(above_row)
                    .and_then(|(_, value)| Number::read(value))
                    .is_some_and(|before| before.value == above.value - 1);
            if !runs {
                continue;
            }
            // Numbers that start again at 1 in each record (the order of the
            // columns of an index, say): the run above starts at 1 after
            // another number, and the new record starts at 1 too.
            let mut start = (above_row, above.value);
            while start.1 > 1 {
                match nearest_above(start.0)
                    .and_then(|(at, value)| Some((at, Number::read(value)?)))
                {
                    Some((at, before)) if before.value == start.1 - 1 => start = (at, before.value),
                    _ => break,
                }
            }
            let restarts = start.1 == 1
                && nearest_above(start.0).is_some_and(|(_, value)| Number::read(value).is_some());
            if restarts && new.first().is_some_and(|(_, number)| number.value == 1) {
                continue;
            }
            let expected: Vec<i64> = (1..=new.len() as i64).map(|k| above.value + k).collect();
            let wrong: Vec<String> = new
                .iter()
                .zip(&expected)
                .filter(|((_, number), expected)| number.value != **expected)
                .map(|((row, number), expected)| {
                    format!(
                        "{letters}{row} is written {} where the run goes on with {expected}",
                        number.value
                    )
                })
                .collect();
            let below = (below_from..=below_from + reach)
                .find_map(|at| held.get(&at).map(|value| (at, *value)))
                .and_then(|(at, value)| Some((at, Number::read(value)?)));
            let repeated = below.filter(|(_, number)| number.value == above.value + 1);
            if wrong.is_empty() && repeated.is_none() {
                continue;
            }
            let mut warning = format!(
                "column {letters} holds the running numbers of the table, up to {} in {letters}{above_row} above the new rows",
                above.value
            );
            if !wrong.is_empty() {
                warning.push_str(&format!(": {}", wrong.join(", ")));
            }
            if let Some((_, number)) = repeated {
                warning.push_str(&format!(
                    "{}the records below still number from {}, which the new ones repeat",
                    if wrong.is_empty() { ": " } else { "; " },
                    number.value
                ));
            }
            warning.push_str(&format!(
                ". Take this operation back (documents operations remove {id} {operation}) and insert again with --renumber {letters}, leaving the numbers out of --values: the new records take the numbers after the record above, and the records below move down"
            ));
            warnings.push(warning);
        }
        Ok(warnings)
    }

    /// Numbers the rows a `rows insert` added to `sheet` in the `column` of
    /// the running numbers of their table, and gives the records after them
    /// the numbers that follow: `inserted` is the reply of the insert, whose
    /// span and style rows say where the new records are. The new records
    /// take the numbers after the record above them (or, at the head of the
    /// table, the number of the record below), and each record below whose
    /// number continued the run is moved up by the number of new records,
    /// down to the first number that does not continue it; a few cells empty
    /// or holding text (the heading of a group of records) are passed. The values are
    /// written as one value edit; the reply names the cells numbered.
    pub fn renumber_inserted(
        &self,
        id: &str,
        proposal: bool,
        sheet: &str,
        column: &str,
        inserted: &Value,
        reason: &str,
    ) -> Result<Value> {
        let refuse = |message: String| -> anyhow::Error {
            Rejection(json!({"code":"invalid_renumber","message":message})).into()
        };
        let letters = column.trim().to_ascii_uppercase();
        let number = excel::column_number(&letters).map_err(|_| {
            refuse(format!(
                "--renumber takes the letters of the column holding the running numbers (A), not {column}"
            ))
        })?;
        let row_of = |key: &str| -> Result<u32> {
            inserted["span"][key]
                .as_str()
                .and_then(|row| row.parse().ok())
                .context("the insert names no rows")
        };
        let (first, last) = (row_of("first")?, row_of("last")?);
        let group = inserted["operation"]["style_rows"]
            .as_u64()
            .map_or(1, |rows| rows.max(1) as u32);
        let records = (last - first + 1).div_ceil(group);
        let reach = GAP.max(group);

        let (reading, _) = self.extraction_view(id, proposal, &[sheet.to_owned()])?;
        let sheets: Vec<&Value> = match reading.get("sheets") {
            Some(Value::Array(sheets)) => sheets.iter().collect(),
            Some(Value::Object(sheets)) => sheets.values().collect(),
            _ => vec![],
        };
        let shown = sheets
            .into_iter()
            .find(|shown| shown["name"] == sheet)
            .with_context(|| format!("no worksheet {sheet}"))?;
        // The cells of the column by row.
        let mut held: BTreeMap<u32, &Value> = BTreeMap::new();
        for cell in shown["cells"].as_array().into_iter().flatten() {
            if let Some((at, row)) = cell["address"]
                .as_str()
                .and_then(|address| excel::coordinate(address).ok())
                && at == number
                && !cell["value"].is_null()
                && cell["value"] != ""
            {
                held.insert(row, cell);
            }
        }
        // The nearest cell holding anything within reach above and below.
        let above = (first.saturating_sub(reach)..first)
            .rev()
            .find_map(|row| held.get(&row).copied());
        let below =
            (last + 1..=last + reach).find_map(|row| held.get(&row).map(|cell| (row, *cell)));
        let number_of = |cell: Option<&Value>| cell.and_then(|cell| Number::read(&cell["value"]));
        let (start, form) = match (number_of(above), number_of(below.map(|(_, cell)| cell))) {
            (Some(above), _) => (above.value + 1, above),
            (None, Some(below)) => (below.value, below),
            (None, None) => {
                return Err(refuse(format!(
                    "column {letters} holds no whole number in the records next to the inserted rows {first}-{last}: name the column of the running numbers of the table, or write the numbers with documents values"
                )));
            }
        };
        let formula = |cell: &Value| {
            cell.get("formula")
                .is_some_and(|formula| !formula.is_null())
        };
        if above.is_some_and(formula) || below.is_some_and(|(_, cell)| formula(cell)) {
            return Ok(json!({
                "column": letters,
                "state": "left_to_formulas",
                "detail": format!("the numbers of column {letters} are formulas, which count for themselves; give the inserted rows the formula of the record above with documents values (formula: true) when they hold none"),
            }));
        }
        let mut edits = vec![];
        let mut numbered = serde_json::Map::new();
        for record in 0..records {
            let row = first + record * group;
            let after = form.write(start + i64::from(record));
            let before = held
                .get(&row)
                .map_or(Value::Null, |cell| cell["value"].clone());
            numbered.insert(format!("{letters}{row}"), after.clone());
            if before != after {
                edits.push(json!({"sheet":sheet,"cell":format!("{letters}{row}"),"before":before,"after":after}));
            }
        }
        // The records below that continued the run.
        let mut expected = start;
        let mut following: Option<(u32, u32, u32)> = None;
        let mut empty = 0;
        let mut row = last + 1;
        while empty <= reach {
            let Some(cell) = held.get(&row) else {
                empty += 1;
                row += 1;
                continue;
            };
            // A line of text between the records (the heading of a group of
            // them) is passed like an empty cell; a number that does not
            // continue the run is another table's.
            let Some(now) = Number::read(&cell["value"]) else {
                empty += 1;
                row += 1;
                continue;
            };
            if now.value != expected || formula(cell) {
                break;
            }
            edits.push(json!({"sheet":sheet,"cell":format!("{letters}{row}"),
                "before":cell["value"],"after":now.write(now.value + i64::from(records))}));
            following = Some(match following {
                Some((from, _, count)) => (from, row, count + 1),
                None => (row, row, 1),
            });
            expected += 1;
            empty = 0;
            row += 1;
        }
        let mut reply = json!({"column": letters, "inserted": numbered});
        if let Some((from, to, count)) = following {
            reply["following"] = json!({
                "first": format!("{letters}{from}"),
                "last": format!("{letters}{to}"),
                "cells": count,
                "by": records,
                // The numbers the cells held: an agent took cells numbered
                // before for empty ones the renumbering wrote into.
                "was": format!("{}-{}", expected - i64::from(count), expected - 1),
                "now": format!("{}-{}", expected - i64::from(count) + i64::from(records), expected - 1 + i64::from(records)),
            });
        }
        if edits.is_empty() {
            return Ok(reply);
        }
        let (base, source) = self.edit_bases(id, proposal)?;
        let request = json!({"base":base,"source_sha256":source,"actor":"documents rows insert",
            "reason":reason,"edits":edits});
        let written = self.edit_values(id, proposal, &request, false)?;
        reply["content"] = written["content"].clone();
        Ok(reply)
    }
}
