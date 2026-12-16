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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};

    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

    /// A workbook of one sheet 表 holding `cells`: a value starting with `=`
    /// is a formula (whose result is the rest after `|`), with `'` a text,
    /// and any other a number when it reads as one.
    fn workbook(cells: &[(&str, &str)]) -> Vec<u8> {
        let mut rows: BTreeMap<u32, String> = BTreeMap::new();
        for (address, value) in cells {
            let (_, row) = excel::coordinate(address).unwrap();
            let cell = if let Some(formula) = value.strip_prefix('=') {
                let (formula, result) = formula.split_once('|').unwrap();
                format!(r#"<c r="{address}"><f>{formula}</f><v>{result}</v></c>"#)
            } else if let Some(text) = value.strip_prefix('\'') {
                format!(r#"<c r="{address}" t="inlineStr"><is><t>{text}</t></is></c>"#)
            } else if value.parse::<f64>().is_ok() {
                format!(r#"<c r="{address}"><v>{value}</v></c>"#)
            } else {
                format!(r#"<c r="{address}" t="inlineStr"><is><t>{value}</t></is></c>"#)
            };
            rows.entry(row).or_default().push_str(&cell);
        }
        let data: String = rows
            .iter()
            .map(|(row, cells)| format!(r#"<row r="{row}">{cells}</row>"#))
            .collect();
        let parts = [
            (
                "[Content_Types].xml",
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#.to_owned(),
            ),
            (
                "_rels/.rels",
                format!(
                    r#"<Relationships xmlns="{PKG}"><Relationship Id="r1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
                ),
            ),
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="表" sheetId="1" r:id="s1"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    r#"<Relationships xmlns="{PKG}"><Relationship Id="s1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="st" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#
                ),
            ),
            (
                "xl/styles.xml",
                format!(
                    r#"<styleSheet xmlns="{MAIN}"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="1"><xf xfId="0"/></cellXfs></styleSheet>"#
                ),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(r#"<worksheet xmlns="{MAIN}"><sheetData>{data}</sheetData></worksheet>"#),
            ),
        ];
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, content) in parts {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// A project holding the proposal of `table.xlsx` with `cells`.
    fn project(cells: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::init(temp.path(), "docs").unwrap();
        let path = temp.path().join("docs/table.xlsx");
        fs::write(&path, workbook(cells)).unwrap();
        store.import(&path).unwrap();
        (temp, store)
    }

    /// A store no test reads from: the paths that return before reading the
    /// document are the ones tried with it.
    fn nowhere() -> Store {
        Store {
            root: PathBuf::from("no-project"),
            arp: PathBuf::from("no-project/.arp"),
        }
    }

    /// The reply of a `rows insert` of operation `op` over rows `first` to
    /// `last`, writing `written` by row key.
    fn inserted(first: u32, last: u32, state: &str, written: Value) -> Value {
        json!({"span":{"first":first.to_string(),"last":last.to_string()},
            "operation":{"id":"op"},"state":state,"written":written})
    }

    /// A column of running numbers with a heading: No, then 1 to `count`.
    fn numbered(count: u32) -> Vec<(String, String)> {
        std::iter::once(("A1".to_owned(), "No".to_owned()))
            .chain((1..=count).map(|n| (format!("A{}", n + 1), n.to_string())))
            .collect()
    }

    fn cells(owned: &[(String, String)]) -> Vec<(&str, &str)> {
        owned
            .iter()
            .map(|(address, value)| (address.as_str(), value.as_str()))
            .collect()
    }

    /// The values of sheet 表 of the proposal as it reads now, by address.
    fn shown(store: &Store) -> BTreeMap<String, Value> {
        let (reading, _) = store
            .extraction_view("table.xlsx", true, &["表".to_owned()])
            .unwrap();
        let sheets: Vec<&Value> = match &reading["sheets"] {
            Value::Array(sheets) => sheets.iter().collect(),
            Value::Object(sheets) => sheets.values().collect(),
            other => panic!("no sheets: {other}"),
        };
        sheets
            .iter()
            .flat_map(|sheet| sheet["cells"].as_array().into_iter().flatten())
            .map(|cell| {
                (
                    cell["address"].as_str().unwrap().to_owned(),
                    cell["value"].clone(),
                )
            })
            .collect()
    }

    fn code(error: &anyhow::Error) -> Value {
        crate::data::rejection(error)
            .unwrap_or_else(|| panic!("not a rejection: {error:#}"))["code"]
            .clone()
    }

    #[test]
    fn a_whole_number_is_read_from_a_number_or_from_digits() {
        let read = |value: Value| Number::read(&value).map(|n| (n.value, n.text, n.width));
        assert_eq!(read(json!(12)), Some((12, false, 0)));
        assert_eq!(read(json!(-3)), Some((-3, false, 0)));
        assert_eq!(read(json!(4.0)), Some((4, false, 0)));
        assert_eq!(read(json!(" 12 ")), Some((12, true, 0)));
        // Leading zeros give the width the number is written in.
        assert_eq!(read(json!("007")), Some((7, true, 3)));
        assert_eq!(read(json!("0")), Some((0, true, 0)));
        for none in [
            json!(4.5),
            json!(2e9),
            json!(""),
            json!("1234567"),
            json!("-1"),
            json!("1.0"),
            json!("１２"),
            json!("No"),
            json!(true),
            Value::Null,
        ] {
            assert!(Number::read(&none).is_none(), "{none}");
        }
    }

    #[test]
    fn a_number_is_written_in_the_form_it_was_read_in() {
        let form = |value: Value| Number::read(&value).unwrap();
        assert_eq!(form(json!(3)).write(4), json!(4));
        assert_eq!(form(json!("3")).write(4), json!("4"));
        assert_eq!(form(json!("03")).write(4), json!("04"));
        // A number wider than the zeros keeps all its digits.
        assert_eq!(form(json!("09")).write(100), json!("100"));
    }

    /// An insert that names no rows, writes no numbers, or writes them in
    /// the later rows of a record laid out over several, is not checked:
    /// the document is not read.
    #[test]
    fn an_insert_writing_no_numbers_in_the_first_rows_of_its_records_is_not_checked() {
        let store = nowhere();
        let warnings = |inserted: Value| store.numbering_warnings("t.xlsx", true, "表", &inserted);
        for reply in [
            json!({}),
            json!({"span":{"first":"4","last":"4"},"operation":{"id":"op"}}),
            inserted(4, 4, "written", json!({"op-1":{"B":"名前"}})),
            inserted(4, 4, "written", json!({"other-1":{"A":3}})),
            inserted(4, 4, "written", json!({"op-0":{"A":3}})),
            json!({"span":{"first":"4","last":"5"},"operation":{"id":"op","style_rows":2},
                "state":"written","written":{"op-2":{"A":3}}}),
        ] {
            assert!(warnings(reply.clone()).unwrap().is_empty(), "{reply}");
        }
    }

    #[test]
    fn renumber_refuses_what_is_no_column_and_an_insert_without_rows() {
        let store = nowhere();
        let reply = inserted(4, 4, "written", json!({}));
        for column in ["1", "", "列", "ZZZZ"] {
            let error = store
                .renumber_inserted("t.xlsx", true, "表", column, &reply, "r")
                .unwrap_err();
            assert_eq!(code(&error), "invalid_renumber", "{column}");
        }
        let error = store
            .renumber_inserted("t.xlsx", true, "表", "A", &json!({}), "r")
            .unwrap_err();
        assert!(format!("{error:#}").contains("the insert names no rows"));
    }

    /// Rows planned are not in the sheet yet: the row they go before still
    /// holds the number that comes next.
    #[test]
    fn a_number_that_does_not_go_on_from_the_record_above_is_warned_of() {
        let (_temp, store) = project(&cells(&numbered(4)));
        let warnings = |first: u32, state: &str, number: Value| {
            store
                .numbering_warnings(
                    "table.xlsx",
                    true,
                    "表",
                    &inserted(first, first, state, json!({"op-1":{"A":number}})),
                )
                .unwrap()
        };
        // After the last record, 5 goes on and 4 repeats.
        assert!(warnings(6, "planned", json!(5)).is_empty());
        let wrong = warnings(6, "planned", json!(4));
        assert_eq!(wrong.len(), 1, "{wrong:?}");
        assert!(
            wrong[0].starts_with(
                "column A holds the running numbers of the table, up to 4 in A5 above the new rows: A6 is written 4 where the run goes on with 5. "
            ) && wrong[0].contains("documents operations remove table.xlsx op")
                && wrong[0].contains("--renumber A"),
            "{wrong:?}"
        );
        // Inside the table the record below holds the number written.
        let repeated = warnings(3, "planned", json!(2));
        assert_eq!(repeated.len(), 1, "{repeated:?}");
        assert!(
            repeated[0].contains(
                "up to 1 in A2 above the new rows: the records below still number from 2, which the new ones repeat"
            ),
            "{repeated:?}"
        );
        // Written as text, the number counts the same.
        assert!(
            warnings(6, "planned", json!("4"))[0]
                .contains("A6 is written 4 where the run goes on with 5")
        );
    }

    /// Once written, the rows below the new ones are the records that were
    /// there: their numbers are compared from the row after the insert.
    #[test]
    fn written_rows_are_compared_with_the_records_below_them() {
        // Row 4 stands for the row inserted after the second record.
        let (_temp, store) = project(&[("A1", "No"), ("A2", "1"), ("A3", "2"), ("A5", "3")]);
        let reply = |number: i64| inserted(4, 4, "written", json!({"op-1":{"A":number}}));
        let both = store
            .numbering_warnings("table.xlsx", true, "表", &reply(9))
            .unwrap();
        assert_eq!(both.len(), 1, "{both:?}");
        assert!(
            both[0].contains(
                ": A4 is written 9 where the run goes on with 3; the records below still number from 3"
            ),
            "{both:?}"
        );
    }

    /// Numbers that are no run (a code beside the records, or one number
    /// alone that is not 1) are no running numbers to warn of.
    #[test]
    fn a_column_without_a_run_above_the_new_rows_is_not_warned_of() {
        for column in [
            vec![("A1", "No"), ("A2", "7"), ("A3", "3")],
            vec![("A1", "No"), ("A2", "x"), ("A3", "5")],
            vec![("A1", "No"), ("A2", "1"), ("A3", "2"), ("A4", "'合計")],
        ] {
            let (_temp, store) = project(&column);
            let reply = inserted(5, 5, "planned", json!({"op-1":{"A":99}}));
            assert!(
                store
                    .numbering_warnings("table.xlsx", true, "表", &reply)
                    .unwrap()
                    .is_empty(),
                "{column:?}"
            );
        }
    }

    /// The numbers of the columns of an index start again at 1 in each
    /// index: a new index starting at 1 is no break of a run.
    #[test]
    fn numbers_that_start_again_in_each_record_are_not_warned_of() {
        let (_temp, store) = project(&[
            ("A1", "No"),
            ("A2", "1"),
            ("A3", "2"),
            ("A4", "1"),
            ("A5", "2"),
        ]);
        let reply = inserted(6, 7, "planned", json!({"op-1":{"A":1},"op-2":{"A":2}}));
        assert!(
            store
                .numbering_warnings("table.xlsx", true, "表", &reply)
                .unwrap()
                .is_empty()
        );
    }

    /// The new record takes the number after the one above; the records
    /// below that went on with the run move down, up to the next table's
    /// numbers, which start again. A heading between them is passed.
    #[test]
    fn renumber_numbers_the_new_records_and_moves_the_run_below() {
        let (_temp, store) = project(&[
            ("A1", "No"),
            ("A2", "1"),
            ("A3", "2"),
            ("A5", "3"),
            ("A6", "'第二部"),
            ("A7", "4"),
            ("A9", "No"),
            ("A10", "1"),
        ]);
        let reply = store
            .renumber_inserted(
                "table.xlsx",
                true,
                "表",
                " a ",
                &inserted(4, 4, "written", json!({})),
                "番号を振る",
            )
            .unwrap();
        assert_eq!(reply["column"], "A");
        assert_eq!(reply["inserted"], json!({"A4":3}));
        assert_eq!(
            reply["following"],
            json!({"first":"A5","last":"A7","cells":2,"by":1,"was":"3-4","now":"4-5"})
        );
        assert!(reply.get("content").is_some(), "{reply}");
        let shown = shown(&store);
        for (address, value) in [("A4", 3), ("A5", 4), ("A6", 0), ("A7", 5), ("A10", 1)] {
            let expected = if value == 0 {
                json!("第二部")
            } else {
                json!(value)
            };
            assert_eq!(
                shown.get(address),
                Some(&expected),
                "{address} in {shown:?}"
            );
        }
    }

    /// At the head of a table the new records take the number of the
    /// record below, in its form: text padded with zeros stays so.
    #[test]
    fn renumber_at_the_head_of_a_table_starts_from_the_record_below_in_its_form() {
        let (_temp, store) = project(&[("A1", "No"), ("A4", "'01"), ("A5", "'02")]);
        let reply = store
            .renumber_inserted(
                "table.xlsx",
                true,
                "表",
                "A",
                &inserted(2, 3, "written", json!({})),
                "番号を振る",
            )
            .unwrap();
        assert_eq!(reply["inserted"], json!({"A2":"01","A3":"02"}));
        assert_eq!(
            reply["following"],
            json!({"first":"A4","last":"A5","cells":2,"by":2,"was":"1-2","now":"3-4"})
        );
        let shown = shown(&store);
        for (address, value) in [("A2", "01"), ("A3", "02"), ("A4", "03"), ("A5", "04")] {
            assert_eq!(shown.get(address), Some(&json!(value)), "{shown:?}");
        }
    }

    /// A record laid out over two rows takes one number, in its first row.
    #[test]
    fn renumber_gives_a_record_of_several_rows_one_number() {
        let (_temp, store) = project(&[("A1", "No"), ("A2", "1"), ("A4", "2")]);
        let reply = store
            .renumber_inserted(
                "table.xlsx",
                true,
                "表",
                "A",
                &json!({"span":{"first":"6","last":"9"},"operation":{"id":"op","style_rows":2}}),
                "番号を振る",
            )
            .unwrap();
        assert_eq!(reply["inserted"], json!({"A6":3,"A8":4}));
        assert!(reply.get("following").is_none(), "{reply}");
    }

    /// Numbers more than a few rows away are another table's: with none
    /// near, the column holds no run.
    #[test]
    fn renumber_refuses_a_column_with_no_number_near_the_new_rows() {
        let (_temp, store) = project(&[("A1", "No"), ("A2", "1"), ("A3", "2"), ("B6", "x")]);
        let error = store
            .renumber_inserted(
                "table.xlsx",
                true,
                "表",
                "A",
                &inserted(7, 7, "written", json!({})),
                "r",
            )
            .unwrap_err();
        assert_eq!(code(&error), "invalid_renumber");
        let error = store
            .renumber_inserted(
                "table.xlsx",
                true,
                "表",
                "B",
                &inserted(7, 7, "written", json!({})),
                "r",
            )
            .unwrap_err();
        assert_eq!(code(&error), "invalid_renumber");
    }

    /// Numbers that are formulas count for themselves and are left alone.
    #[test]
    fn renumber_leaves_numbers_that_are_formulas() {
        let (_temp, store) = project(&[("A1", "No"), ("A2", "1"), ("A3", "=A2+1|2")]);
        let reply = store
            .renumber_inserted(
                "table.xlsx",
                true,
                "表",
                "A",
                &inserted(4, 4, "written", json!({})),
                "r",
            )
            .unwrap();
        assert_eq!(reply["state"], "left_to_formulas", "{reply}");
        assert!(reply.get("content").is_none(), "{reply}");
    }
}
