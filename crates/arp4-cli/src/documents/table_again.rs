//! A table or records given again under the ID they were recorded with: the
//! same ones change nothing, and others are refused. What the operations
//! recorded say of the place and the values the cells hold now tell which.
use super::sheet_edit::Moment;
use super::table_add::{Model, Span, range_of, span_of};
use super::*;

/// The cells of a worksheet holding something, by row and column.
pub(super) type HeldCells<'a> = BTreeMap<(u32, u32), &'a Value>;

/// The operations a table command recorded under one ID.
pub(super) struct Laid<'a> {
    /// Each with its place among all the operations recorded.
    own: Vec<(usize, &'a Value)>,
    values: &'a [Value],
    structural: Vec<excel::StructuralOperation>,
}

/// Whether `id` is one a table command makes of the ID `base`: `<base>-rows`,
/// `<base>-like-2-3` and the like, and no other ID beginning with it.
fn made_of(id: &str, base: &str) -> bool {
    let Some(rest) = id
        .strip_prefix(base)
        .and_then(|rest| rest.strip_prefix('-'))
    else {
        return false;
    };
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    matches!(
        rest,
        "rows"
            | "borders"
            | "header"
            | "clear-links"
            | "clear-notes"
            | "clear-validations"
            | "clear-conditional-formats"
    ) || rest.strip_prefix("borders-").is_some_and(number)
        || rest
            .strip_prefix("like-")
            .is_some_and(|like| match like.split_once('-') {
                Some((row, part)) => number(row) && number(part),
                None => number(like),
            })
}

/// A table given under an ID recorded before.
pub(super) struct TableAgain<'a> {
    pub(super) sheet: &'a str,
    pub(super) reason: &'a str,
    pub(super) at: (u32, u32),
    pub(super) columns: &'a [String],
    pub(super) rows: &'a [Vec<Value>],
    pub(super) like: Option<&'a str>,
    pub(super) make_room: bool,
}

/// Records given under an ID recorded before.
pub(super) struct RecordsAgain<'a> {
    pub(super) sheet: &'a str,
    pub(super) reason: &'a str,
    pub(super) records: &'a [serde_json::Map<String, Value>],
    /// The headings of the table with their columns, and the first and last
    /// row of its records now.
    pub(super) columns: &'a BTreeMap<String, u32>,
    pub(super) rows: (u32, u32),
}

impl<'a> Laid<'a> {
    /// The operations of `values`, recorded on the worksheets `sheets`, that
    /// were made of the ID `base`; none where there is none.
    pub(super) fn under(
        values: &'a [Value],
        sheets: &[impl crate::extraction::Fields],
        base: &str,
    ) -> Result<Option<Self>> {
        let own: Vec<(usize, &Value)> = values
            .iter()
            .enumerate()
            .filter(|(_, operation)| operation["id"].as_str().is_some_and(|id| made_of(id, base)))
            .collect();
        if own.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self {
            own,
            values,
            structural: excel::parse_operations(values, sheets)?,
        }))
    }

    /// The refusal of others given under the ID `base` of these.
    pub(super) fn conflict(&self, base: &str) -> anyhow::Error {
        let recorded: Vec<&Value> = self
            .own
            .iter()
            .take(3)
            .map(|(_, operation)| *operation)
            .collect();
        Rejection(json!({"code":"operation_id_conflict","message":format!(
            "operations of the ID {base} are recorded with other settings or values, or the cells were changed since; choose another --id, or omit --id to have one generated"
        ),"recorded":recorded}))
        .into()
    }

    /// The IDs, in the order recorded.
    pub(super) fn ids(&self) -> Vec<&'a Value> {
        self.own.iter().map(|(_, o)| &o["id"]).collect()
    }

    fn part(&self, base: &str, suffix: &str) -> Option<(usize, &'a Value)> {
        self.own
            .iter()
            .find(|(_, operation)| {
                operation["id"]
                    .as_str()
                    .and_then(|id| id.strip_prefix(base))
                    .and_then(|rest| rest.strip_prefix('-'))
                    == Some(suffix)
            })
            .copied()
    }

    /// The operations recorded after the one at `index` that move cells.
    fn later(&self, index: usize) -> &[excel::StructuralOperation] {
        let before = self.values[..=index]
            .iter()
            .filter(|value| excel::is_structural(value))
            .count();
        &self.structural[before..]
    }

    /// Whether the table recorded is `given`, the cells and the merges of its
    /// sheet now `held` and `merges`.
    pub(super) fn is_table(
        &self,
        base: &str,
        given: &TableAgain<'_>,
        (held, merges): (&HeldCells<'_>, &[Span]),
        date1904: bool,
    ) -> Result<bool> {
        if self
            .own
            .iter()
            .any(|(_, o)| o["sheet"] != given.sheet || o["reason"] != given.reason)
            || self.part(base, "rows").is_some() && !given.make_room
        {
            return Ok(false);
        }
        let height = u32::try_from(given.rows.len() + 1)?;
        // The cells the table was laid on, as its formats name them.
        let place = |operation: &Value, key: &str| operation[key].as_str().and_then(span_of);
        let (index, over): (usize, Span) =
            if let Some((index, borders)) = self.part(base, "borders") {
                let Some(over) = place(borders, "range").filter(|_| given.like.is_none()) else {
                    return Ok(false);
                };
                (index, over)
            } else if let Some((index, first)) = self.part(base, "like-1") {
                let (Some(source), Some(to), Some(like)) = (
                    place(first, "range"),
                    place(first, "to"),
                    given.like.and_then(span_of),
                ) else {
                    return Ok(false);
                };
                // The table named, where the rows inserted for this one left it.
                let shift = match self.part(base, "rows") {
                    Some((_, rows)) if source.1.0 >= to.1.0 => {
                        u32::try_from(rows["count"].as_u64().unwrap_or(0))?
                    }
                    _ => 0,
                };
                let like = range_of((like.0, (like.1.0 + shift, like.1.1 + shift)))?;
                let Ok(model) = Model::read(&like, merges) else {
                    return Ok(false);
                };
                let shared = given.columns.len().min(model.fields.len());
                let (last, width) = model.field(shared - 1);
                if source
                    != (
                        (model.field(0).0, last + width - 1),
                        (model.rows[0], model.rows[0]),
                    )
                {
                    return Ok(false);
                }
                let mut right = to.0.0 + source.0.1 - source.0.0;
                let mut rows = 0;
                for (_, operation) in &self.own {
                    let id = operation["id"].as_str().unwrap_or_default();
                    let Some(like) = id.strip_prefix(&format!("{base}-like-")) else {
                        continue;
                    };
                    rows += u32::from(!like.contains('-'));
                    if like.starts_with("1-")
                        && let (Some(source), Some(to)) =
                            (place(operation, "range"), place(operation, "to"))
                    {
                        right = right.max(to.0.0 + source.0.1 - source.0.0);
                    }
                }
                (index, ((to.0.0, right), (to.1.0, to.1.0 + rows - 1)))
            } else {
                return Ok(false);
            };
        let ((left, right), (top, bottom)) = over;
        if (left, top) != given.at || bottom - top + 1 != height {
            return Ok(false);
        }
        let later = excel::CoordinateMap::new(self.later(index));
        let now = |column: u32, row: u32| -> Result<Option<&Value>> {
            let cell = format!("{}{row}", excel::column_name(column)?);
            Ok(later
                .map_point(given.sheet, &cell)?
                .and_then(|(column, row)| held.get(&(row, column)).copied()))
        };
        // A heading merged over several columns is in the first of them.
        let mut columns = vec![];
        for column in left..=right {
            if let Some(cell) = now(column, top)? {
                columns.push((column, cell));
            }
        }
        let headed = columns.len() == given.columns.len()
            && columns
                .iter()
                .zip(given.columns)
                .all(|((_, cell), name)| holds(Some(cell), &json!(name), date1904));
        if !headed {
            return Ok(false);
        }
        for (row, values) in (top + 1..).zip(given.rows) {
            for ((column, _), value) in columns.iter().zip(values) {
                if !holds(now(*column, row)?, value, date1904) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Whether the records recorded are `given`, the cells of their sheet now
    /// `held`.
    pub(super) fn are_records(
        &self,
        base: &str,
        given: &RecordsAgain<'_>,
        held: &HeldCells<'_>,
        date1904: bool,
    ) -> Result<bool> {
        let RecordsAgain {
            sheet,
            reason,
            records,
            columns,
            rows,
        } = *given;
        let Some((index, inserted)) = self.part(base, "rows") else {
            return Ok(false);
        };
        if inserted["kind"] != "insert_rows"
            || self
                .own
                .iter()
                .any(|(_, o)| o["sheet"] != sheet || o["reason"] != reason)
        {
            return Ok(false);
        }
        let (Some(at), Some(count)) = (inserted["at"].as_u64(), inserted["count"].as_u64()) else {
            return Ok(false);
        };
        let (at, count) = (u32::try_from(at)?, u32::try_from(count)?);
        let number = u32::try_from(records.len())?;
        if number == 0 || count % number != 0 {
            return Ok(false);
        }
        let size = count / number;
        let later = self.later(index);
        let now = |row: u32| excel::line_position(sheet, row, later, true);
        // The first row of each record, and the rows left empty under it.
        let mut firsts = BTreeSet::new();
        for (index, record) in (0..number).zip(records) {
            let row = now(at + index * size);
            let Some(row) = row.filter(|row| rows.0 <= *row && *row <= rows.1) else {
                return Ok(false);
            };
            firsts.insert(row);
            for (heading, column) in columns {
                let given = record
                    .iter()
                    .find(|(key, _)| key.trim() == heading)
                    .map_or(&Value::Null, |(_, value)| value);
                let cell = held.get(&(row, *column)).copied();
                // The formulas of the record above came with the row.
                let formula = given.is_null() && cell.is_some_and(|c| !c["formula"].is_null());
                if !formula && !holds(cell, given, date1904) {
                    return Ok(false);
                }
            }
        }
        // One value in each record where the records take several rows.
        for offset in 0..count {
            let Some(row) = now(at + offset) else {
                return Ok(false);
            };
            if !firsts.contains(&row)
                && columns.values().any(|column| {
                    held.get(&(row, *column))
                        .is_some_and(|cell| cell["formula"].is_null())
                })
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Whether `cell` holds the value `given`, which is written with the type of
/// its column: a date as its number, a number in a column of texts as text.
fn holds(cell: Option<&Value>, given: &Value, date1904: bool) -> bool {
    let value = cell.map_or(&Value::Null, |cell| &cell["value"]);
    if cell.is_some_and(|cell| !cell["formula"].is_null()) {
        return false;
    }
    let same = |number: &serde_json::Number, other: Option<f64>| {
        number
            .as_f64()
            .zip(other)
            .is_some_and(|(a, b)| (a - b).abs() < 1e-9 * a.abs().max(1.0))
    };
    match (value, given) {
        (Value::Null, Value::String(text)) => text.is_empty(),
        (Value::Number(held), Value::Number(given)) => same(held, given.as_f64()),
        (Value::Number(held), Value::String(text)) => {
            let serial = Moment::of(text).and_then(|moment| moment.serial(date1904));
            same(held, serial.and_then(|serial| serial.as_f64()))
                || same(held, text.trim().parse().ok())
        }
        (Value::String(held), Value::Number(given)) => *held == given.to_string(),
        (Value::Bool(held), Value::String(text)) => {
            text.trim().eq_ignore_ascii_case(&held.to_string())
        }
        (Value::String(held), Value::String(given)) => {
            held.replace("\r\n", "\n") == given.replace("\r\n", "\n")
        }
        (held, given) => held == given,
    }
}

#[cfg(test)]
mod tests {
    use super::made_of;

    #[test]
    fn only_the_ids_made_of_an_id_are_its_own() {
        for id in [
            "t-rows",
            "t-borders",
            "t-like-1",
            "t-like-12-3",
            "t-clear-notes",
        ] {
            assert!(made_of(id, "t"), "{id}");
        }
        for id in [
            "t",
            "t-x-rows",
            "t-like-",
            "t-like-1-2-3",
            "t2-rows",
            "t-like-a",
        ] {
            assert!(!made_of(id, "t"), "{id}");
        }
    }
}
