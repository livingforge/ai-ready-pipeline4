//! The lists of a sheet that hold an item for much of what a page shows,
//! held as the lines the stored encoding writes their items on: the links and
//! anchors of an HTML page and the tables of a sheet. As JSON, each item of a few short members took
//! some 700 bytes, several times the line it is written on, and the links of
//! a page of links were most of the memory its extraction took.
use crate::data;
use serde_json::Value;

/// The members of a sheet held as [`Lines`] rather than in its fields.
pub const LISTED: [&str; 3] = ["links", "anchors", "tables"];

/// The items of a list, each as [`data::line`] writes it, one after another
/// in one text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lines {
    text: String,
    /// Where each item ends in `text`.
    ends: Vec<usize>,
}

impl Lines {
    /// The lines of `items`.
    pub fn of(items: &[Value]) -> Self {
        let mut lines = Self::default();
        for item in items {
            lines.push(item);
        }
        lines.finished()
    }

    /// Adds `item` at the end.
    pub fn push(&mut self, item: &Value) {
        self.text.push_str(&data::line(item));
        self.ends.push(self.text.len());
    }

    /// The lines with no room kept for more.
    pub fn finished(self) -> Self {
        Self {
            text: data::exact_text(self.text),
            ends: data::exact(self.ends),
        }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Each item as the line it is written on.
    pub fn lines(&self) -> impl Iterator<Item = &str> + '_ {
        self.range(0, self.len())
    }

    /// The items from `start` up to `end`, as lines.
    pub fn range(&self, start: usize, end: usize) -> impl Iterator<Item = &str> + '_ {
        let end = end.min(self.len());
        (start.min(end)..end).map(|at| {
            let from = if at == 0 { 0 } else { self.ends[at - 1] };
            &self.text[from..self.ends[at]]
        })
    }

    /// Each item, read again from its line.
    pub fn items(&self) -> impl Iterator<Item = Value> + '_ {
        self.lines().map(|line| {
            serde_json::from_str(line).expect("a line written of a JSON value reads back")
        })
    }

    /// The list as a JSON array.
    pub fn to_value(&self) -> Value {
        Value::Array(self.items().collect())
    }
}

/// The lists of [`LISTED`] a sheet has, each none when the sheet has no such
/// member.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lists([Option<Lines>; LISTED.len()]);

impl Lists {
    /// The lists `fields`, the members of a sheet, hold, taken out of them.
    /// A member that is no list stays, for the contract to refuse.
    pub fn take(fields: &mut Value) -> Self {
        let mut lists = Self::default();
        lists.take_more(fields);
        lists
    }

    /// Takes the lists `fields` holds out of them, as [`Lists::take`] does,
    /// for those of [`LISTED`] these lists have not.
    pub fn take_more(&mut self, fields: &mut Value) {
        let Some(fields) = fields.as_object_mut() else {
            return;
        };
        for (slot, key) in self.0.iter_mut().zip(LISTED) {
            if let Some(Value::Array(items)) = fields.get(key) {
                if slot.is_none() {
                    *slot = Some(Lines::of(items));
                }
                fields.remove(key);
            }
        }
    }

    /// The list `key` of [`LISTED`], if the sheet has it.
    pub fn get(&self, key: &str) -> Option<&Lines> {
        let at = LISTED.iter().position(|listed| *listed == key)?;
        self.0[at].as_ref()
    }

    /// Sets the list `key` of [`LISTED`].
    pub fn set(&mut self, key: &str, lines: Option<Lines>) {
        let at = LISTED
            .iter()
            .position(|listed| *listed == key)
            .expect("a listed member");
        self.0[at] = lines;
    }

    /// The lists the sheet has, with the members they are.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &Lines)> + '_ {
        LISTED
            .into_iter()
            .zip(&self.0)
            .filter_map(|(key, lines)| Some((key, lines.as_ref()?)))
    }

    /// `fields` with the lists put back in as JSON.
    pub fn put(&self, fields: &mut Value) {
        for (key, lines) in self.iter() {
            fields[key] = lines.to_value();
        }
    }
}
