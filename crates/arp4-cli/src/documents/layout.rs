//! A layout in memory. A large sheet has a table cell of element metadata
//! for each cell, and a cell held as a JSON object took several times its
//! members; the cells are typed, their common members in members of their
//! own, as are the common members of each record, table and text element,
//! and the rest of each of them, of each other element, sheet and layout
//! stays JSON.
//! Each reads and writes as the JSON it stands for.
use super::elements::{Description, Name};
use anyhow::{Context, Result, bail};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::{Index, IndexMut};

static NULL: Value = Value::Null;

/// Defines a struct holding the members `$key` of a JSON object in members
/// of their own and its other members as JSON, read and written by member
/// name as the object is: a JSON object of a few members took the memory of
/// a dozen.
macro_rules! slotted {
    ($(#[$doc:meta])* $name:ident ($what:literal) { $($slot:ident: $key:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Debug, Default, PartialEq)]
        pub(crate) struct $name {
            $($slot: Option<Value>,)+
            members: Map<String, Value>,
        }

        // Not every slotted kind reads every accessor.
        #[allow(dead_code)]
        impl $name {
            fn slot(&self, key: &str) -> Option<&Option<Value>> {
                Some(match key {
                    $($key => &self.$slot,)+
                    _ => return None,
                })
            }

            fn slot_mut(&mut self, key: &str) -> Option<&mut Option<Value>> {
                Some(match key {
                    $($key => &mut self.$slot,)+
                    _ => return None,
                })
            }

            pub(crate) fn get(&self, key: &str) -> Option<&Value> {
                match self.slot(key) {
                    Some(slot) => slot.as_ref(),
                    None => self.members.get(key),
                }
            }

            pub(crate) fn insert(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
                let key = key.into();
                match self.slot_mut(&key) {
                    Some(slot) => slot.replace(value),
                    None => self.members.insert(key, value),
                }
            }

            pub(crate) fn remove(&mut self, key: &str) -> Option<Value> {
                match self.slot_mut(key) {
                    Some(slot) => slot.take(),
                    None => self.members.remove(key),
                }
            }

            pub(crate) fn contains_key(&self, key: &str) -> bool {
                self.get(key).is_some()
            }

            /// The members, in the order of their names.
            pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
                let mut members: Vec<(&str, &Value)> = [$(($key, &self.$slot)),+]
                    .into_iter()
                    .filter_map(|(key, slot)| Some((key, slot.as_ref()?)))
                    .chain(self.members.iter().map(|(k, v)| (k.as_str(), v)))
                    .collect();
                members.sort_by(|a, b| a.0.cmp(b.0));
                members.into_iter()
            }

            pub(crate) fn is_empty(&self) -> bool {
                $(self.$slot.is_none() &&)+ self.members.is_empty()
            }

            pub(crate) fn from_map(map: Map<String, Value>) -> Self {
                let mut item = Self::default();
                for (key, value) in map {
                    item.insert(key, value);
                }
                item
            }

            pub(crate) fn from_value(value: Value) -> Result<Self> {
                let Value::Object(map) = value else {
                    bail!(concat!($what, " must be an object"));
                };
                Ok(Self::from_map(map))
            }

            pub(crate) fn into_map(self) -> Map<String, Value> {
                let mut map = self.members;
                $(if let Some(value) = self.$slot {
                    map.insert($key.into(), value);
                })+
                map
            }

            pub(crate) fn to_value(&self) -> Value {
                Value::Object(self.clone().into_map())
            }
        }

        impl Index<&str> for $name {
            type Output = Value;
            fn index(&self, key: &str) -> &Value {
                self.get(key).unwrap_or(&NULL)
            }
        }

        impl IndexMut<&str> for $name {
            /// The member `key`, null when there was none, as a JSON object gives it.
            fn index_mut(&mut self, key: &str) -> &mut Value {
                if self.slot(key).is_some() {
                    return self.slot_mut(key).unwrap().get_or_insert(Value::Null);
                }
                self.members.entry(key).or_insert(Value::Null)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let members: Vec<_> = self.iter().collect();
                let mut map = serializer.serialize_map(Some(members.len()))?;
                for (key, value) in members {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    };
}

/// A table cell of element metadata: its ID and logical column as texts, its
/// font by its index, as nearly every cell's is, and, while a page is
/// encoded, its value in members of their own, and its other members
/// (`label`, `category`, `mark`, `formula`, spans, roles, headers and a font
/// given otherwise), which few cells have, as JSON. A large sheet has one for
/// each cell: its ID is held in it, and its column shared one pointer wide.
/// The ID, the column and the font are read by their own methods; every
/// member is written by name, and the others read by name, as the object is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MetaCell {
    id: Option<Short>,
    /// Shared by the cells of a logical column.
    column: Option<Name>,
    /// The index of its font in its sheet's fonts.
    font: Option<u32>,
    value: Option<Box<Value>>,
    members: Option<Box<Map<String, Value>>>,
}

/// A text held in itself when it is as short as nearly every ID of a table
/// cell, row or column is, rather than in room of its own: a large sheet has
/// one for each of its cells, rows and columns.
#[derive(Clone)]
pub(crate) enum Short {
    Inline { len: u8, bytes: [u8; SHORT_TEXT] },
    Long(Box<str>),
}

/// The longest text a [`Short`] holds in itself.
const SHORT_TEXT: usize = 22;

impl Short {
    pub(crate) fn new(text: &str) -> Self {
        if text.len() <= SHORT_TEXT {
            let mut bytes = [0; SHORT_TEXT];
            bytes[..text.len()].copy_from_slice(text.as_bytes());
            Self::Inline {
                len: text.len() as u8,
                bytes,
            }
        } else {
            Self::Long(text.into())
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Inline { len, bytes } => std::str::from_utf8(&bytes[..usize::from(*len)])
                .expect("a short text is the text it was made from"),
            Self::Long(text) => text,
        }
    }
}

impl std::ops::Deref for Short {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for Short {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for Short {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Short {}

impl PartialOrd for Short {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Short {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl std::hash::Hash for Short {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialEq<str> for Short {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Short {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for Short {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl From<&str> for Short {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for Short {
    fn from(text: String) -> Self {
        Self::new(&text)
    }
}

impl From<&String> for Short {
    fn from(text: &String) -> Self {
        Self::new(text)
    }
}

impl std::fmt::Display for Short {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Debug for Short {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl Serialize for Short {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// The members of a [`MetaCell`] its own methods read.
const CELL_TYPED: [&str; 3] = ["column", "font", "id"];

impl MetaCell {
    /// The cell with the ID `id` and no other member.
    pub(crate) fn with_id(id: impl AsRef<str>) -> Self {
        Self {
            id: Some(Short::new(id.as_ref())),
            ..Self::default()
        }
    }

    pub(crate) fn id(&self) -> Result<&str> {
        self.id
            .as_ref()
            .map(Short::as_str)
            .context("table cell ID missing")
    }

    pub(crate) fn set_id(&mut self, id: impl AsRef<str>) {
        self.id = Some(Short::new(id.as_ref()));
    }

    /// The logical column.
    pub(crate) fn column(&self) -> Result<&str> {
        self.column.as_deref().context("table cell column missing")
    }

    pub(crate) fn set_column(&mut self, column: Name) {
        self.column = Some(column);
    }

    /// The font, as JSON.
    pub(crate) fn font(&self) -> Option<Cow<'_, Value>> {
        match self.font {
            Some(index) => Some(Cow::Owned(json!(index))),
            None => self.members.as_ref()?.get("font").map(Cow::Borrowed),
        }
    }

    /// The member `key`, which is neither the ID, the column nor the font:
    /// those are read by [`MetaCell::id`], [`MetaCell::column`] and
    /// [`MetaCell::font`].
    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        debug_assert!(!CELL_TYPED.contains(&key), "table cell {key} is typed");
        match key {
            "value" => self.value.as_deref(),
            _ => self.members.as_ref()?.get(key),
        }
    }

    /// Sets the member `key`; the ID and the column take a text.
    pub(crate) fn insert(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
        let key = key.into();
        if let Some(text) = self.text_mut(&key) {
            let Value::String(new) = value else {
                debug_assert!(false, "table cell {key} must be a text");
                return None;
            };
            return text.replace(new).map(Value::String);
        }
        match key.as_str() {
            "font" => {
                let old = self.remove("font");
                match value.as_u64().and_then(|index| u32::try_from(index).ok()) {
                    Some(index) => self.font = Some(index),
                    None => {
                        self.members.get_or_insert_default().insert(key, value);
                    }
                }
                old
            }
            "value" => self.value.replace(Box::new(value)).map(|old| *old),
            _ => self.members.get_or_insert_default().insert(key, value),
        }
    }

    pub(crate) fn remove(&mut self, key: &str) -> Option<Value> {
        if let Some(text) = self.text_mut(key) {
            return text.take().map(Value::String);
        }
        match key {
            "font" if self.font.is_some() => self.font.take().map(|index| json!(index)),
            "value" => self.value.take().map(|old| *old),
            _ => {
                let members = self.members.as_mut()?;
                let removed = members.remove(key);
                if members.is_empty() {
                    self.members = None;
                }
                removed
            }
        }
    }

    /// The ID or the column, as an owned text, for [`MetaCell::insert`] and
    /// [`MetaCell::remove`].
    fn text_mut(&mut self, key: &str) -> Option<TextSlot<'_>> {
        match key {
            "id" => Some(TextSlot::Id(&mut self.id)),
            "column" => Some(TextSlot::Column(&mut self.column)),
            _ => None,
        }
    }

    pub(crate) fn contains_key(&self, key: &str) -> bool {
        match key {
            "font" => self.font().is_some(),
            _ => self.get(key).is_some(),
        }
    }

    /// Whether the cell has no member, its ID and column too.
    pub(crate) fn is_empty(&self) -> bool {
        self.id.is_none()
            && self.column.is_none()
            && self.font.is_none()
            && self.value.is_none()
            && self.members.is_none()
    }

    /// The members, in the order of their names.
    fn entries(&self) -> Vec<(&str, Member<'_>)> {
        let texts = [
            ("column", self.column.as_deref()),
            ("id", self.id.as_ref().map(Short::as_str)),
        ];
        let font = self.font.map(|index| ("font", Member::Index(index)));
        let value = self
            .value
            .as_deref()
            .map(|value| ("value", Member::Json(value)));
        let mut members: Vec<(&str, Member<'_>)> = texts
            .into_iter()
            .filter_map(|(key, text)| Some((key, Member::Text(text?))))
            .chain(font)
            .chain(value)
            .chain(
                self.members
                    .iter()
                    .flat_map(|members| members.iter())
                    .map(|(key, value)| (key.as_str(), Member::Json(value))),
            )
            .collect();
        members.sort_by(|a, b| a.0.cmp(b.0));
        members
    }

    pub(crate) fn from_map(map: Map<String, Value>) -> Result<Self> {
        let mut cell = Self::default();
        for (key, value) in map {
            match key.as_str() {
                "id" => cell.id = Some(Short::new(&text_of(value, "table cell ID")?)),
                "column" => cell.column = Some(text_of(value, "table cell column")?.into()),
                _ => {
                    cell.insert(key, value);
                }
            }
        }
        Ok(cell)
    }

    pub(crate) fn from_value(value: Value) -> Result<Self> {
        let Value::Object(map) = value else {
            bail!("table cell must be an object");
        };
        Self::from_map(map)
    }

    pub(crate) fn into_map(self) -> Map<String, Value> {
        let mut map = self.members.map(|members| *members).unwrap_or_default();
        if let Some(id) = self.id {
            map.insert("id".into(), json!(id.as_str()));
        }
        if let Some(column) = self.column {
            map.insert("column".into(), json!(&*column));
        }
        if let Some(font) = self.font {
            map.insert("font".into(), json!(font));
        }
        if let Some(value) = self.value {
            map.insert("value".into(), *value);
        }
        map
    }

    pub(crate) fn to_value(&self) -> Value {
        Value::Object(self.clone().into_map())
    }
}

/// The ID or the column of a [`MetaCell`], set and taken as a text.
enum TextSlot<'a> {
    Id(&'a mut Option<Short>),
    Column(&'a mut Option<Name>),
}

impl TextSlot<'_> {
    fn replace(self, text: String) -> Option<String> {
        match self {
            Self::Id(id) => id
                .replace(Short::new(&text))
                .map(|old| old.as_str().to_owned()),
            Self::Column(column) => column.replace(text.into()).map(|old| old.to_string()),
        }
    }

    fn take(self) -> Option<String> {
        match self {
            Self::Id(id) => id.take().map(|old| old.as_str().to_owned()),
            Self::Column(column) => column.take().map(|old| old.to_string()),
        }
    }
}

/// A member of a [`MetaCell`] as it is written: a text of its own or JSON.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum Member<'a> {
    Text(&'a str),
    Index(u32),
    Json(&'a Value),
}

/// The text `value` holds, which a `what` must be.
fn text_of(value: Value, what: &str) -> Result<String> {
    match value {
        Value::String(text) => Ok(text),
        _ => bail!("{what} must be a string"),
    }
}

impl Index<&str> for MetaCell {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}

impl IndexMut<&str> for MetaCell {
    /// The member `key`, null when there was none, as a JSON object gives it.
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(!CELL_TYPED.contains(&key), "table cell {key} is typed");
        if key == "value" {
            return self.value.get_or_insert_with(|| Box::new(Value::Null));
        }
        self.members
            .get_or_insert_default()
            .entry(key)
            .or_insert(Value::Null)
    }
}

impl Serialize for MetaCell {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let members = self.entries();
        let mut map = serializer.serialize_map(Some(members.len()))?;
        for (key, value) in members {
            map.serialize_entry(key, &value)?;
        }
        map.end()
    }
}

/// A text or formula element of element metadata: its ID and font in members
/// of their own, its type, `text` or `formula`, by which it is, its text,
/// while a page is encoded, apart, and its other members (a formula, a
/// visual), which few have, as JSON. A page of a Word document has one for
/// each paragraph, and an element held as members of its own of each took
/// several times their size. Read and written by member name as the object
/// is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MetaText {
    id: Option<Value>,
    font: Option<Value>,
    kind: Option<TextKind>,
    text: Option<Box<Value>>,
    members: Option<Box<Map<String, Value>>>,
}

/// The type of a [`MetaText`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum TextKind {
    Text,
    Formula,
}

static TEXT_KIND: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| json!("text"));
static FORMULA_KIND: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| json!("formula"));

impl TextKind {
    /// The type `value` names, none for another.
    fn of(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "text" => Some(Self::Text),
            "formula" => Some(Self::Formula),
            _ => None,
        }
    }

    fn value(self) -> &'static Value {
        match self {
            Self::Text => &TEXT_KIND,
            Self::Formula => &FORMULA_KIND,
        }
    }
}

impl MetaText {
    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        match key {
            "id" => self.id.as_ref(),
            "font" => self.font.as_ref(),
            "text" => self.text.as_deref(),
            "type" if self.kind.is_some() => self.kind.map(TextKind::value),
            _ => self.members.as_ref()?.get(key),
        }
    }

    pub(crate) fn insert(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
        let key = key.into();
        match key.as_str() {
            "id" => self.id.replace(value),
            "font" => self.font.replace(value),
            "text" => self.text.replace(Box::new(value)).map(|old| *old),
            "type" => {
                let old = self.remove("type");
                match TextKind::of(&value) {
                    Some(kind) => self.kind = Some(kind),
                    None => {
                        self.members.get_or_insert_default().insert(key, value);
                    }
                }
                old
            }
            _ => self.members.get_or_insert_default().insert(key, value),
        }
    }

    pub(crate) fn remove(&mut self, key: &str) -> Option<Value> {
        match key {
            "id" => self.id.take(),
            "font" => self.font.take(),
            "text" => self.text.take().map(|old| *old),
            "type" if self.kind.is_some() => self.kind.take().map(|kind| kind.value().clone()),
            _ => {
                let members = self.members.as_mut()?;
                let removed = members.remove(key);
                if members.is_empty() {
                    self.members = None;
                }
                removed
            }
        }
    }

    /// The members, in the order of their names.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        let own = [
            ("font", self.font.as_ref()),
            ("id", self.id.as_ref()),
            ("text", self.text.as_deref()),
            ("type", self.kind.map(TextKind::value)),
        ];
        let mut members: Vec<(&str, &Value)> = own
            .into_iter()
            .filter_map(|(key, value)| Some((key, value?)))
            .chain(
                self.members
                    .iter()
                    .flat_map(|members| members.iter())
                    .map(|(key, value)| (key.as_str(), value)),
            )
            .collect();
        members.sort_by(|a, b| a.0.cmp(b.0));
        members.into_iter()
    }

    pub(crate) fn from_map(map: Map<String, Value>) -> Self {
        let mut element = Self::default();
        for (key, value) in map {
            element.insert(key, value);
        }
        element
    }

    pub(crate) fn from_value(value: Value) -> Result<Self> {
        let Value::Object(map) = value else {
            bail!("element must be an object");
        };
        Ok(Self::from_map(map))
    }

    pub(crate) fn into_map(self) -> Map<String, Value> {
        let mut map = self.members.map(|members| *members).unwrap_or_default();
        for (key, value) in [
            ("id", self.id),
            ("font", self.font),
            ("text", self.text.map(|text| *text)),
            ("type", self.kind.map(|kind| kind.value().clone())),
        ] {
            if let Some(value) = value {
                map.insert(key.into(), value);
            }
        }
        map
    }

    pub(crate) fn to_value(&self) -> Value {
        Value::Object(self.clone().into_map())
    }
}

impl Index<&str> for MetaText {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}

impl IndexMut<&str> for MetaText {
    /// The member `key`, null when there was none, as a JSON object gives it.
    fn index_mut(&mut self, key: &str) -> &mut Value {
        match key {
            "id" => self.id.get_or_insert(Value::Null),
            "font" => self.font.get_or_insert(Value::Null),
            "text" => self.text.get_or_insert_with(|| Box::new(Value::Null)),
            _ => {
                // The type, written as JSON, is held as JSON.
                let kind = if key == "type" {
                    self.kind.take()
                } else {
                    None
                };
                let members = self.members.get_or_insert_default();
                if let Some(kind) = kind {
                    members.insert(key.into(), kind.value().clone());
                }
                members.entry(key).or_insert(Value::Null)
            }
        }
    }
}

impl Serialize for MetaText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let members: Vec<_> = self.iter().collect();
        let mut map = serializer.serialize_map(Some(members.len()))?;
        for (key, value) in members {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

/// The members of a record of a table besides its cells: its ID and parent,
/// each in itself ([`Short`]), and what it is to the table, for a title or a
/// note, typed, and any other, which few have, as JSON. A large table has a
/// record for each row, and a JSON object of them took several times their
/// size. The three are read by the record's own methods ([`MetaRow::id`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MetaRowFields {
    id: Option<Short>,
    parent: Option<Short>,
    description: Option<Description>,
    members: Option<Box<Map<String, Value>>>,
}

impl MetaRowFields {
    /// Sets the member `key`: the ID and parent are held in themselves when
    /// they are texts, and the description typed when it is a title or a
    /// note.
    pub(crate) fn insert(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
        let key = key.into();
        let old = self.remove(&key);
        let typed = match (key.as_str(), &value) {
            ("id", Value::String(id)) => {
                self.id = Some(Short::new(id));
                true
            }
            ("parent", Value::String(parent)) => {
                self.parent = Some(Short::new(parent));
                true
            }
            ("description", value) => match value.as_str().and_then(Description::named) {
                Some(description) => {
                    self.description = Some(description);
                    true
                }
                None => false,
            },
            _ => false,
        };
        if !typed {
            self.members.get_or_insert_default().insert(key, value);
        }
        old
    }

    pub(crate) fn remove(&mut self, key: &str) -> Option<Value> {
        let typed = match key {
            "id" => self.id.take().map(|id| json!(id.as_str())),
            "parent" => self.parent.take().map(|parent| json!(parent.as_str())),
            "description" => self
                .description
                .take()
                .map(|description| json!(description.name())),
            _ => None,
        };
        if typed.is_some() {
            return typed;
        }
        let members = self.members.as_mut()?;
        let removed = members.remove(key);
        if members.is_empty() {
            self.members = None;
        }
        removed
    }

    /// The members, in the order of their names.
    fn entries(&self) -> Vec<(&str, Member<'_>)> {
        let texts = [
            ("description", self.description.map(Description::name)),
            ("id", self.id.as_deref()),
            ("parent", self.parent.as_deref()),
        ];
        let mut members: Vec<(&str, Member<'_>)> = texts
            .into_iter()
            .filter_map(|(key, text)| Some((key, Member::Text(text?))))
            .chain(
                self.members
                    .iter()
                    .flat_map(|members| members.iter())
                    .map(|(key, value)| (key.as_str(), Member::Json(value))),
            )
            .collect();
        members.sort_by(|a, b| a.0.cmp(b.0));
        members
    }

    pub(crate) fn from_map(map: Map<String, Value>) -> Self {
        let mut fields = Self::default();
        for (key, value) in map {
            fields.insert(key, value);
        }
        fields
    }

    pub(crate) fn into_map(self) -> Map<String, Value> {
        let mut map = Map::new();
        for (key, member) in self.entries() {
            let value = match member {
                Member::Text(text) => json!(text),
                Member::Index(index) => json!(index),
                Member::Json(value) => value.clone(),
            };
            map.insert(key.into(), value);
        }
        map
    }
}

slotted! {
    /// The members of a table of element metadata held as JSON: its ID,
    /// type, headings and categories in members of their own, and any other
    /// as JSON.
    TableSlots ("table") {
        categories: "categories",
        headings: "headings",
        id: "id",
        kind: "type",
    }
}

/// The members of a table of element metadata besides its records: its
/// labels and its columns typed, as a page of a large document has a table
/// for every few of its texts, and a JSON object of them took several times
/// their size, and the others ([`TableSlots`]). Read and written by member
/// name as the object is, but the labels, read by [`MetaTableFields::label`]
/// and [`MetaTableFields::labels`], and the columns, read by
/// [`MetaTableFields::columns`].
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MetaTableFields {
    slots: TableSlots,
    /// The heading cell of each logical column, in the order of the columns'
    /// IDs.
    labels: Option<Labels>,
    /// The IDs of its logical columns, in their order.
    columns: Option<Box<[Name]>>,
}

/// The heading cell of each logical column of a table, by the column's ID,
/// in the order of the IDs.
type Labels = Box<[(Box<str>, Box<str>)]>;

/// The members of a table [`MetaTableFields`] holds typed.
const TABLE_TYPED: [&str; 2] = ["columns", "labels"];

/// A member of a [`MetaTableFields`] as it is written.
enum TableMember<'a> {
    Json(&'a Value),
    Labels(&'a [(Box<str>, Box<str>)]),
    Columns(&'a [Name]),
}

impl Serialize for TableMember<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Json(value) => value.serialize(serializer),
            Self::Labels(labels) => {
                let mut map = serializer.serialize_map(Some(labels.len()))?;
                for (column, label) in labels.iter() {
                    map.serialize_entry(&**column, &**label)?;
                }
                map.end()
            }
            Self::Columns(columns) => {
                use serde::ser::SerializeSeq;
                let mut seq = serializer.serialize_seq(Some(columns.len()))?;
                for column in columns.iter() {
                    seq.serialize_element(&ColumnEntry(column))?;
                }
                seq.end()
            }
        }
    }
}

/// A logical column of a table as it is written: `{"id": ...}`.
struct ColumnEntry<'a>(&'a str);

impl Serialize for ColumnEntry<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("id", self.0)?;
        map.end()
    }
}

impl TableMember<'_> {
    fn to_value(&self) -> Value {
        match self {
            Self::Json(value) => (*value).clone(),
            Self::Labels(labels) => Value::Object(
                labels
                    .iter()
                    .map(|(column, label)| (column.to_string(), json!(&**label)))
                    .collect(),
            ),
            Self::Columns(columns) => Value::Array(
                columns
                    .iter()
                    .map(|column| json!({"id": &**column}))
                    .collect(),
            ),
        }
    }
}

impl MetaTableFields {
    /// The member `key`, which is neither the labels nor the columns: those
    /// are read by [`MetaTableFields::labels`] and
    /// [`MetaTableFields::columns`].
    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        debug_assert!(!TABLE_TYPED.contains(&key), "table {key} are typed");
        self.slots.get(key)
    }

    pub(crate) fn insert(&mut self, key: impl Into<String>, value: Value) -> Result<()> {
        let key = key.into();
        match key.as_str() {
            "labels" => self.labels = Some(labels_of(value)?),
            "columns" => self.columns = Some(columns_of(value)?),
            _ => {
                self.slots.insert(key, value);
            }
        }
        Ok(())
    }

    /// Removes the member `key`, which is neither the labels nor the
    /// columns.
    pub(crate) fn remove(&mut self, key: &str) -> Option<Value> {
        debug_assert!(!TABLE_TYPED.contains(&key), "table {key} are typed");
        self.slots.remove(key)
    }

    /// The heading cell the labels give the logical column `column`.
    pub(crate) fn label(&self, column: &str) -> Option<&str> {
        let labels = self.labels.as_deref()?;
        let at = labels
            .binary_search_by(|(key, _)| (**key).cmp(column))
            .ok()?;
        Some(&labels[at].1)
    }

    /// The logical columns with a heading cell and their heading cells, in
    /// the order of the columns' IDs.
    pub(crate) fn labels(&self) -> impl Iterator<Item = (&str, &str)> {
        self.labels
            .as_deref()
            .into_iter()
            .flatten()
            .map(|(column, label)| (&**column, &**label))
    }

    /// Sets the heading cell of each logical column.
    pub(crate) fn set_labels(&mut self, labels: BTreeMap<String, String>) {
        self.labels = Some(
            labels
                .into_iter()
                .map(|(column, label)| (column.into(), label.into()))
                .collect(),
        );
    }

    /// The IDs of the logical columns, in their order.
    pub(crate) fn columns(&self) -> Option<&[Name]> {
        self.columns.as_deref()
    }

    pub(crate) fn set_columns(&mut self, columns: Vec<Name>) {
        self.columns = Some(columns.into());
    }

    /// Removes the logical columns.
    pub(crate) fn remove_columns(&mut self) {
        self.columns = None;
    }

    /// The members, in the order of their names.
    fn members(&self) -> Vec<(&str, TableMember<'_>)> {
        let mut members: Vec<_> = self
            .slots
            .iter()
            .map(|(key, value)| (key, TableMember::Json(value)))
            .collect();
        if let Some(labels) = &self.labels {
            members.push(("labels", TableMember::Labels(labels)));
        }
        if let Some(columns) = &self.columns {
            members.push(("columns", TableMember::Columns(columns)));
        }
        members.sort_by(|a, b| a.0.cmp(b.0));
        members
    }

    /// The members as [`crate::data::Lazy`] members.
    pub(crate) fn lazy_members(&self) -> Vec<(&str, crate::data::Lazy<'_>)> {
        self.members()
            .into_iter()
            .map(|(key, member)| {
                let member = match member {
                    TableMember::Json(value) => crate::data::Lazy::Borrowed(value),
                    typed => crate::data::Lazy::Value(typed.to_value()),
                };
                (key, member)
            })
            .collect()
    }

    pub(crate) fn from_map(map: Map<String, Value>) -> Result<Self> {
        let mut fields = Self::default();
        for (key, value) in map {
            fields.insert(key, value)?;
        }
        Ok(fields)
    }

    pub(crate) fn into_map(self) -> Map<String, Value> {
        let mut map = Map::new();
        for (key, member) in self.members() {
            map.insert(key.into(), member.to_value());
        }
        map
    }
}

/// The labels of a table given as JSON: a map of strings.
fn labels_of(value: Value) -> Result<Labels> {
    let Value::Object(labels) = value else {
        bail!("table labels must be a map");
    };
    labels
        .into_iter()
        .map(|(column, label)| Ok((column.into(), text_of(label, "table label")?.into())))
        .collect()
}

/// The columns of a table given as JSON: objects of their IDs.
fn columns_of(value: Value) -> Result<Box<[Name]>> {
    let Value::Array(columns) = value else {
        bail!("table columns must be a list");
    };
    columns
        .into_iter()
        .map(|column| match column {
            Value::Object(mut column) if column.len() == 1 => Ok(text_of(
                column.remove("id").context("table column ID missing")?,
                "table column ID",
            )?
            .into()),
            _ => bail!("table column must be an object of its ID alone"),
        })
        .collect()
}

impl Index<&str> for MetaTableFields {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}

impl IndexMut<&str> for MetaTableFields {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(!TABLE_TYPED.contains(&key), "table {key} are typed");
        &mut self.slots[key]
    }
}

/// A record of a table of element metadata: its cells, and its other members
/// (`id`, `parent`, `description`), read by [`MetaRow::id`],
/// [`MetaRow::parent`] and [`MetaRow::description`].
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MetaRow {
    pub(crate) fields: MetaRowFields,
    pub(crate) cells: Vec<MetaCell>,
}

impl MetaRow {
    /// The record of `cells`, held in as much room as they take
    /// ([`crate::data::exact`]): a record's cells are added one at a time,
    /// and a list grown by doubling held up to twice their room.
    pub(crate) fn new(cells: Vec<MetaCell>) -> Self {
        Self {
            fields: MetaRowFields::default(),
            cells: crate::data::exact(cells),
        }
    }

    /// The ID, none when it is none or no text.
    pub(crate) fn id(&self) -> Option<&str> {
        self.fields.id.as_deref()
    }

    pub(crate) fn set_id(&mut self, id: impl AsRef<str>) {
        self.fields.insert("id", json!(id.as_ref()));
    }

    /// The parent, a record's ID or a category's key, none when it is none
    /// or no text.
    pub(crate) fn parent(&self) -> Option<&str> {
        self.fields.parent.as_deref()
    }

    /// Sets the parent, as JSON.
    pub(crate) fn set_parent(&mut self, parent: Value) {
        self.fields.insert("parent", parent);
    }

    /// What the record holds as text written against the table, none for a
    /// record of the table's own.
    pub(crate) fn description(&self) -> Option<Description> {
        self.fields.description
    }

    pub(crate) fn set_description(&mut self, description: Description) {
        self.fields.description = Some(description);
        if let Some(members) = &mut self.fields.members {
            members.remove("description");
        }
    }

    pub(crate) fn from_value(value: Value) -> Result<Self> {
        let Value::Object(mut fields) = value else {
            bail!("table record must be an object");
        };
        let Some(Value::Array(cells)) = fields.remove("cells") else {
            bail!("table cells missing");
        };
        Ok(Self {
            fields: MetaRowFields::from_map(fields),
            cells: cells
                .into_iter()
                .map(MetaCell::from_value)
                .collect::<Result<_>>()?,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut row = self.fields.clone().into_map();
        row.insert(
            "cells".into(),
            Value::Array(self.cells.iter().map(MetaCell::to_value).collect()),
        );
        Value::Object(row)
    }
}

impl Serialize for MetaRow {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_with(
            serializer,
            self.fields.entries().into_iter(),
            "cells",
            &self.cells,
        )
    }
}

/// An element of the element metadata of a page: a table, with its records
/// typed, a text or formula element, typed, or another element as JSON.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Meta {
    Table {
        fields: Box<MetaTableFields>,
        rows: Vec<MetaRow>,
    },
    Text(MetaText),
    Other(Value),
}

impl Meta {
    /// The table of `fields`, an object without records, and `rows`.
    pub(crate) fn table(fields: Value, rows: Vec<MetaRow>) -> Result<Self> {
        let Value::Object(fields) = fields else {
            bail!("table must be an object");
        };
        debug_assert!(!fields.contains_key("rows"), "table records are typed");
        Ok(Self::Table {
            fields: Box::new(MetaTableFields::from_map(fields)?),
            rows,
        })
    }

    /// The members of a table besides its records; none for another
    /// element.
    pub(crate) fn table_fields(&self) -> Option<&MetaTableFields> {
        match self {
            Self::Table { fields, .. } => Some(fields),
            Self::Text(_) | Self::Other(_) => None,
        }
    }

    pub(crate) fn is_table(&self) -> bool {
        matches!(self, Self::Table { .. })
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        debug_assert!(key != "rows" || !self.is_table(), "table records are typed");
        match self {
            Self::Table { fields, .. } => fields.get(key),
            Self::Other(fields) => fields.get(key),
            Self::Text(text) => text.get(key),
        }
    }

    /// Removes the member `key`, which a table's records are not.
    pub(crate) fn remove(&mut self, key: &str) -> Option<Value> {
        debug_assert!(key != "rows" || !self.is_table(), "table records are typed");
        match self {
            Self::Table { fields, .. } => fields.remove(key),
            Self::Other(fields) => fields.as_object_mut()?.remove(key),
            Self::Text(text) => text.remove(key),
        }
    }

    /// The records of a table, none for another element.
    pub(crate) fn records(&self) -> Option<&[MetaRow]> {
        match self {
            Self::Table { rows, .. } => Some(rows),
            Self::Text(_) | Self::Other(_) => None,
        }
    }

    pub(crate) fn records_mut(&mut self) -> Option<&mut Vec<MetaRow>> {
        match self {
            Self::Table { rows, .. } => Some(rows),
            Self::Text(_) | Self::Other(_) => None,
        }
    }

    /// The records of a table.
    pub(crate) fn rows(&self) -> Result<&[MetaRow]> {
        self.records().context("table rows missing")
    }

    pub(crate) fn rows_mut(&mut self) -> Result<&mut Vec<MetaRow>> {
        self.records_mut().context("table rows missing")
    }

    /// The element given as JSON: a table with its records typed, and a text
    /// or formula element typed.
    pub(crate) fn from_value(mut value: Value) -> Result<Self> {
        match value["type"].as_str() {
            Some("table") => {}
            Some("text" | "formula") => return Ok(Self::Text(MetaText::from_value(value)?)),
            _ => return Ok(Self::Other(value)),
        }
        let fields = value.as_object_mut().context("element must be an object")?;
        let Some(Value::Array(rows)) = fields.remove("rows") else {
            bail!("table rows missing");
        };
        let rows = rows
            .into_iter()
            .map(MetaRow::from_value)
            .collect::<Result<_>>()?;
        Self::table(value, rows)
    }

    pub(crate) fn to_value(&self) -> Value {
        match self {
            Self::Table { fields, rows } => {
                let mut table = fields.clone().into_map();
                table.insert(
                    "rows".into(),
                    Value::Array(rows.iter().map(MetaRow::to_value).collect()),
                );
                Value::Object(table)
            }
            Self::Text(text) => text.to_value(),
            Self::Other(value) => value.clone(),
        }
    }

    /// [`Meta::to_value`] of an element moved out.
    pub(crate) fn into_value(self) -> Value {
        match self {
            Self::Text(text) => Value::Object(text.into_map()),
            Self::Other(value) => value,
            table @ Self::Table { .. } => table.to_value(),
        }
    }
}

impl Index<&str> for Meta {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        debug_assert!(key != "rows" || !self.is_table(), "table records are typed");
        match self {
            Self::Table { fields, .. } => &fields[key],
            Self::Other(fields) => &fields[key],
            Self::Text(text) => &text[key],
        }
    }
}

impl IndexMut<&str> for Meta {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(key != "rows" || !self.is_table(), "table records are typed");
        match self {
            Self::Table { fields, .. } => &mut (**fields)[key],
            Self::Other(fields) => &mut fields[key],
            Self::Text(text) => &mut text[key],
        }
    }
}

impl Serialize for Meta {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Table { fields, rows } => {
                serialize_with(serializer, fields.members().into_iter(), "rows", rows)
            }
            Self::Text(text) => text.serialize(serializer),
            Self::Other(value) => value.serialize(serializer),
        }
    }
}

/// The element metadata of a page given as JSON.
pub(crate) fn metadata_from(value: Value) -> Result<Vec<Meta>> {
    let Value::Array(elements) = value else {
        bail!("element metadata missing");
    };
    elements.into_iter().map(Meta::from_value).collect()
}

/// The element metadata of a page as JSON.
pub(crate) fn metadata_value(metadata: &[Meta]) -> Value {
    Value::Array(metadata.iter().map(Meta::to_value).collect())
}

/// A row or column of a layout sheet: the key it has in the extraction, as
/// `r12` or `C`, or the operation key of an insertion not yet applied, and its
/// position on the sheet as the pending operations leave it, once placed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    pub(crate) key: Short,
    pub(crate) position: Option<u64>,
}

/// The rows or the columns of a layout sheet by identity, in the order of
/// their identities. Held typed, each identity and key in itself
/// ([`Short`]): a sheet has one for each row, and a JSON object of each took
/// several times its key, and a text of its own some room of its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Lines(BTreeMap<Short, Line>);

impl Lines {
    pub(crate) fn get(&self, id: &str) -> Option<&Line> {
        self.0.get(id)
    }

    /// The position of the row or column `id`, none for one not placed.
    pub(crate) fn position(&self, id: &str) -> Option<u64> {
        self.0.get(id)?.position
    }

    /// The key of the row or column `id`.
    pub(crate) fn key(&self, id: &str) -> Option<&str> {
        self.0.get(id).map(|entry| entry.key.as_str())
    }

    pub(crate) fn contains_key(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Short, &Line)> {
        self.0.iter()
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut Line> {
        self.0.values_mut()
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &Short> {
        self.0.keys()
    }

    pub(crate) fn insert(&mut self, id: impl Into<Short>, entry: Line) -> Option<Line> {
        self.0.insert(id.into(), entry)
    }

    /// The rows or columns `entries`, which name each identity once, made
    /// at once: a map made an entry at a time left its nodes partly empty.
    pub(crate) fn of(mut entries: Vec<(Short, Line)>) -> Result<Self> {
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if let Some(pair) = entries.windows(2).find(|pair| pair[0].0 == pair[1].0) {
            bail!("duplicate layout identity {}", pair[0].0);
        }
        Ok(Self(entries.into_iter().collect()))
    }

    pub(crate) fn remove(&mut self, id: &str) -> Option<Line> {
        self.0.remove(id)
    }

    pub(crate) fn retain(&mut self, keep: impl FnMut(&Short, &mut Line) -> bool) {
        self.0.retain(keep)
    }

    /// The axis given as JSON, an object of `{key, position}` by identity.
    pub(crate) fn from_value(value: &Value) -> Result<Self> {
        let entries = value.as_object().context("layout axis missing")?;
        let mut axis = Vec::with_capacity(entries.len());
        for (id, entry) in entries {
            let key = entry["key"]
                .as_str()
                .with_context(|| format!("layout key of {id} missing"))?;
            let position = match &entry["position"] {
                Value::Null => None,
                position => Some(position.as_u64().context("layout position missing")?),
            };
            axis.push((
                Short::new(id),
                Line {
                    key: Short::new(key),
                    position,
                },
            ));
        }
        Self::of(axis)
    }

    pub(crate) fn to_value(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .map(|(id, entry)| {
                    let mut value = serde_json::json!({"key": entry.key.as_str()});
                    if let Some(position) = entry.position {
                        value["position"] = serde_json::json!(position);
                    }
                    (id.to_string(), value)
                })
                .collect(),
        )
    }
}

/// A sheet of a layout: its element metadata, its rows and columns, and its
/// other members (`name`, `formulas`, `fonts`, `visuals` and such) as JSON.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayoutSheet {
    pub(crate) fields: Value,
    pub(crate) metadata: Vec<Meta>,
    pub(crate) rows: Lines,
    pub(crate) columns: Lines,
    /// Not stored: the diagrams the page's drawings make, by the IDs of their
    /// drawings and texts, which the extraction gives as the layout is placed.
    pub(crate) diagrams: std::sync::Arc<Vec<crate::document_body::Diagram<String>>>,
    /// Not stored: what is read of the page's visuals, which the extraction
    /// and the structure interpretation give as the layout is placed.
    pub(crate) readings: std::sync::Arc<super::visual_readings::PageReadings>,
}

impl LayoutSheet {
    /// The sheet of `fields` and no metadata, rows or columns.
    pub(crate) fn new(fields: Value) -> Self {
        Self {
            fields,
            metadata: vec![],
            rows: Lines::default(),
            columns: Lines::default(),
            diagrams: Default::default(),
            readings: Default::default(),
        }
    }

    /// The rows (`axis` "rows") or the columns.
    pub(crate) fn axis(&self, axis: &str) -> &Lines {
        match axis {
            "rows" => &self.rows,
            _ => &self.columns,
        }
    }

    pub(crate) fn axis_mut(&mut self, axis: &str) -> &mut Lines {
        match axis {
            "rows" => &mut self.rows,
            _ => &mut self.columns,
        }
    }

    pub(crate) fn from_value(mut value: Value) -> Result<Self> {
        let fields = value
            .as_object_mut()
            .context("layout sheet must be an object")?;
        let metadata = metadata_from(
            fields
                .remove("element_metadata")
                .context("element metadata missing")?,
        )?;
        let mut axis = |name: &str| -> Result<Lines> {
            Lines::from_value(&fields.remove(name).context("layout axis missing")?)
        };
        let (rows, columns) = (axis("rows")?, axis("columns")?);
        Ok(Self {
            fields: value,
            metadata,
            rows,
            columns,
            diagrams: Default::default(),
            readings: Default::default(),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut sheet = self.fields.clone();
        sheet["element_metadata"] = metadata_value(&self.metadata);
        sheet["rows"] = self.rows.to_value();
        sheet["columns"] = self.columns.to_value();
        sheet
    }
}

impl Index<&str> for LayoutSheet {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        debug_assert!(
            !matches!(key, "element_metadata" | "rows" | "columns"),
            "layout sheet {key} are typed"
        );
        &self.fields[key]
    }
}

impl IndexMut<&str> for LayoutSheet {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(
            !matches!(key, "element_metadata" | "rows" | "columns"),
            "layout sheet {key} are typed"
        );
        &mut self.fields[key]
    }
}

/// A layout: its sheets by page ID, and its other members (`schema_version`,
/// `history`, `structure_sha256`) as JSON.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Layout {
    pub(crate) fields: Value,
    pub(crate) sheets: BTreeMap<String, LayoutSheet>,
    /// Not stored: the pending row and column operations its rows and
    /// columns are placed under, which tell where a cell shifted within a
    /// band is shown.
    pub(crate) operations: std::sync::Arc<Vec<crate::excel::StructuralOperation>>,
    /// Not stored: the pending placements of drawings, which with the
    /// operations tell which drawings a deletion takes.
    pub(crate) placements: std::sync::Arc<Vec<crate::excel::PlaceOperation>>,
    /// Not stored: the pending operations on pictures, which tell the
    /// pictures taken away and the images the others show.
    pub(crate) pictures: std::sync::Arc<Vec<crate::excel::PictureOperation>>,
    /// Not stored: what is read of the document's visuals under its
    /// structure interpretation, which its pages write.
    pub(crate) readings: std::sync::Arc<super::visual_readings::Readings>,
}

impl Layout {
    /// The sheet of the page `page`.
    pub(crate) fn sheet(&self, page: &str) -> Result<&LayoutSheet> {
        self.sheets
            .get(page)
            .with_context(|| format!("layout page {page} missing"))
    }

    /// The layout of the page `page` alone, taken out of this one until it is
    /// put back with [`Self::rejoin`]: a page is written by its own sheet of
    /// the layout, beside the others.
    pub(crate) fn part(&mut self, page: &str) -> Result<Self> {
        let sheet = self
            .sheets
            .remove(page)
            .with_context(|| format!("layout page {page} missing"))?;
        Ok(Self {
            fields: self.fields.clone(),
            sheets: BTreeMap::from([(page.to_owned(), sheet)]),
            operations: self.operations.clone(),
            placements: self.placements.clone(),
            pictures: self.pictures.clone(),
            readings: self.readings.clone(),
        })
    }

    /// Puts back the page of `part`, which [`Self::part`] took out.
    pub(crate) fn rejoin(&mut self, part: Self) {
        self.sheets.extend(part.sheets);
    }

    pub(crate) fn sheet_mut(&mut self, page: &str) -> Result<&mut LayoutSheet> {
        self.sheets
            .get_mut(page)
            .with_context(|| format!("layout page {page} missing"))
    }

    pub(crate) fn from_value(mut value: Value) -> Result<Self> {
        let fields = value.as_object_mut().context("layout must be an object")?;
        let Some(Value::Object(sheets)) = fields.remove("sheets") else {
            bail!("layout sheets missing");
        };
        Ok(Self {
            sheets: sheets
                .into_iter()
                .map(|(page, sheet)| Ok((page, LayoutSheet::from_value(sheet)?)))
                .collect::<Result<_>>()?,
            fields: value,
            operations: Default::default(),
            placements: Default::default(),
            pictures: Default::default(),
            readings: Default::default(),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut layout = self.fields.clone();
        layout["sheets"] = Value::Object(
            self.sheets
                .iter()
                .map(|(page, sheet)| (page.clone(), sheet.to_value()))
                .collect(),
        );
        layout
    }
}

impl Index<&str> for Layout {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        debug_assert!(key != "sheets", "layout sheets are typed");
        &self.fields[key]
    }
}

impl IndexMut<&str> for Layout {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(key != "sheets", "layout sheets are typed");
        &mut self.fields[key]
    }
}

/// `fields` with the member `key` holding `items`, serialized with its
/// members in order, as JSON objects are.
fn serialize_with<'a, S: Serializer, T: Serialize, V: Serialize>(
    serializer: S,
    fields: impl Iterator<Item = (&'a str, V)>,
    key: &str,
    items: &[T],
) -> Result<S::Ok, S::Error> {
    let fields: Vec<_> = fields.collect();
    let mut map = serializer.serialize_map(Some(fields.len() + 1))?;
    let mut placed = false;
    for (name, value) in fields {
        if !placed && name > key {
            map.serialize_entry(key, items)?;
            placed = true;
        }
        map.serialize_entry(name, &value)?;
    }
    if !placed {
        map.serialize_entry(key, items)?;
    }
    map.end()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A text element reads and writes as the object it stands for, its type
    /// typed while it is a text or a formula.
    #[test]
    fn a_text_element_reads_and_writes_as_its_object() {
        let given = json!({"id":"cell_r1_A","type":"formula","font":0,"visual":"v"});
        let mut text = MetaText::from_value(given.clone()).unwrap();
        assert!(text.members.as_ref().is_some_and(|m| m.len() == 1));
        assert_eq!(text["type"], "formula");
        assert_eq!(serde_json::to_value(&text).unwrap(), given);
        // Another member written by name leaves the type as it is.
        text["formula"] = json!("=1");
        text["text"] = json!("1");
        assert_eq!(text["type"], "formula");
        assert_eq!(text.remove("text"), Some(json!("1")));
        // A type written as JSON is held as JSON, and read as the object is.
        text["type"] = json!("other");
        assert_eq!(text["type"], "other");
        assert_eq!(text.insert("type", json!("text")), Some(json!("other")));
        assert_eq!(text.get("type"), Some(&json!("text")));
        let mut expected = given;
        expected["type"] = json!("text");
        expected["formula"] = json!("=1");
        assert_eq!(text.to_value(), expected);
        assert_eq!(serde_json::to_value(&text).unwrap(), expected);
        assert_eq!(text.remove("type"), Some(json!("text")));
        assert!(text.get("type").is_none());
    }

    /// The ID, parent and description of a record are typed when they are
    /// texts, a title or a note, and held as JSON otherwise.
    #[test]
    fn a_record_holds_its_id_parent_and_description_typed() {
        let given = json!({"id":"title_cell_r1_A","description":"title","parent":null,
            "cells":[{"id":"cell_r1_A"}]});
        let mut row = MetaRow::from_value(given.clone()).unwrap();
        assert_eq!(row.id(), Some("title_cell_r1_A"));
        assert_eq!(row.description(), Some(Description::Title));
        assert_eq!(row.parent(), None);
        assert_eq!(row.to_value(), given);
        assert_eq!(serde_json::to_value(&row).unwrap(), given);
        row.set_parent(json!("record_r2"));
        assert_eq!(row.parent(), Some("record_r2"));
        assert!(row.fields.members.is_none());
        let odd = json!({"description":"other","cells":[{"id":"cell_r1_A"}]});
        let row = MetaRow::from_value(odd.clone()).unwrap();
        assert_eq!(row.description(), None);
        assert_eq!(row.to_value(), odd);
    }

    /// A large sheet has a table cell for each of its cells: one holds no
    /// more than its ID, column and font index, and room for the rest; an
    /// element and a record are small too.
    #[test]
    fn a_table_cell_is_small() {
        assert!(std::mem::size_of::<MetaCell>() <= 56);
        assert!(std::mem::size_of::<MetaRow>() <= 88);
        assert!(std::mem::size_of::<Meta>() <= 96);
    }

    /// A short text, held in itself or apart, compares, orders and is found
    /// as the text it holds; rows and columns made at once are those made
    /// one at a time, and name each identity once.
    #[test]
    fn a_short_text_reads_as_its_text() {
        let long = "ins-".to_owned() + &"x".repeat(40);
        let texts = ["r10", "r2", "", long.as_str(), "C"];
        let mut shorts: Vec<Short> = texts.iter().map(|text| Short::new(text)).collect();
        for (short, text) in shorts.iter().zip(texts) {
            assert_eq!(short.as_str(), text);
            assert_eq!(*short, *text);
        }
        assert!(matches!(shorts[0], Short::Inline { .. }));
        assert!(matches!(shorts[3], Short::Long(_)));
        shorts.sort();
        let mut sorted = texts.to_vec();
        sorted.sort();
        assert_eq!(
            shorts.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            sorted
        );
        let line = |key: &str| Line {
            key: Short::new(key),
            position: None,
        };
        let mut one_at_a_time = Lines::default();
        for text in texts {
            one_at_a_time.insert(text, line(text));
        }
        let entries = texts.iter().map(|text| (Short::new(text), line(text)));
        let at_once = Lines::of(entries.collect()).unwrap();
        assert_eq!(at_once, one_at_a_time);
        assert_eq!(at_once.key(&long), Some(long.as_str()));
        assert!(
            Lines::of(vec![
                (Short::new("r1"), line("r1")),
                (Short::new("r1"), line("r2"))
            ])
            .is_err()
        );
    }

    /// A cell holds a short ID in itself and a long one apart, and a font
    /// given as JSON among its other members, and reads them back as given.
    #[test]
    fn a_table_cell_keeps_its_id_and_font_however_held() {
        let long = "cell_".to_owned() + &"r".repeat(40) + "_A";
        for id in ["cell_r2_A", long.as_str(), ""] {
            let mut cell = MetaCell::with_id(id);
            assert_eq!(cell.id().unwrap(), id);
            assert_eq!(cell.insert("id", json!("cell_r3_B")), Some(json!(id)));
            assert_eq!(cell.id().unwrap(), "cell_r3_B");
        }
        let mut cell = MetaCell::with_id("cell_r2_A");
        assert_eq!(cell.insert("font", json!({"latin":"A"})), None);
        assert_eq!(cell.font().as_deref(), Some(&json!({"latin":"A"})));
        assert!(cell.contains_key("font"));
        assert_eq!(cell.insert("font", json!(2)), Some(json!({"latin":"A"})));
        assert_eq!(cell.to_value(), json!({"id":"cell_r2_A","font":2}));
        assert_eq!(cell.remove("font"), Some(json!(2)));
        assert!(!cell.contains_key("font"));
        let given = json!({"id":"cell_r2_A","font":{"latin":"A"},"label":"x"});
        let cell = MetaCell::from_value(given.clone()).unwrap();
        assert_eq!(cell.to_value(), given);
        assert_eq!(serde_json::to_value(&cell).unwrap(), given);
    }

    /// A table holds its labels and columns typed, and reads and writes them
    /// as the JSON they stand for; a title or a note holds its description
    /// in a member of its own.
    #[test]
    fn a_table_keeps_its_labels_and_columns_typed() {
        let given = json!({"id":"table_cell%5Fr1%5FA","type":"table","headings":1,"other":[1],
            "labels":{"column_A":"cell_r1_A","column_B":"cell_r1_B"},
            "columns":[{"id":"column_A"},{"id":"column_B"}],
            "rows":[{"id":"record_r1","cells":[{"id":"cell_r1_A"},{"id":"cell_r1_B"}]},
                {"id":"title_cell%5Fr0%5FA","description":"title","cells":[{"id":"cell_r0_A"}]}]});
        let table = Meta::from_value(given.clone()).unwrap();
        let fields = table.table_fields().unwrap();
        assert_eq!(fields.label("column_B"), Some("cell_r1_B"));
        assert_eq!(fields.label("column_C"), None);
        assert_eq!(
            fields.labels().collect::<Vec<_>>(),
            [("column_A", "cell_r1_A"), ("column_B", "cell_r1_B")]
        );
        let columns: Vec<&str> = fields.columns().unwrap().iter().map(|c| &**c).collect();
        assert_eq!(columns, ["column_A", "column_B"]);
        assert_eq!(table["headings"], 1);
        assert!(table.rows().unwrap()[1].fields.description.is_some());
        assert!(table.rows().unwrap()[1].fields.members.is_none());
        assert_eq!(table.to_value(), given);
        assert_eq!(serde_json::to_value(&table).unwrap(), given);
        let lazy = crate::data::Lazy::Object(fields.lazy_members());
        let mut members = given.clone();
        members.as_object_mut().unwrap().remove("rows");
        assert_eq!(lazy.into_value().unwrap(), members);
        for wrong in [
            json!({"columns":[{"id":"column_A","width":2}]}),
            json!({"columns":["column_A"]}),
            json!({"labels":{"column_A":1}}),
        ] {
            let mut table = given.clone();
            for (key, value) in wrong.as_object().unwrap() {
                table[key] = value.clone();
            }
            assert!(Meta::from_value(table).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_layout_reads_and_writes_as_its_json() {
        let value = json!({"schema_version":"14","history":[],"sheets":{"sheet-1":{
            "name":"S","rows":{"r1":{"key":"r1","position":1}},"columns":{},"fonts":[{"latin":"A"}],
            "element_metadata":[
                {"id":"cell_r1_A","type":"text","font":0},
                {"id":"table_cell%5Fr2%5FA","type":"table","headings":1,"rows":[
                    {"id":"record_r2","cells":[
                        {"id":"cell_r2_A","column":"column_A","font":0},
                        {"id":"cell_r2_B","column":"column_B","label":"cell_r1_B","value":null}]},
                    {"cells":[{"id":"cell_r3_A","formula":null,"column":"column_A","mark":true}],
                     "parent":"record_r2"}]},
                {"type":"blank","id":"gap_x"}]}}});
        let layout = Layout::from_value(value.clone()).unwrap();
        assert_eq!(layout.to_value(), value);
        let sheet = &layout.sheets["sheet-1"];
        let rows = sheet.metadata[1].rows().unwrap();
        assert_eq!(rows[0].cells[1]["label"], "cell_r1_B");
        assert_eq!(rows[0].cells[1].get("value"), Some(&Value::Null));
        assert_eq!(rows[0].cells[0].get("value"), None);
        assert_eq!(rows[1].parent(), Some("record_r2"));
        assert_eq!(
            serde_json::to_value(&sheet.metadata).unwrap(),
            value["sheets"]["sheet-1"]["element_metadata"]
        );
        let mut cell = rows[0].cells[0].clone();
        cell["category"] = json!("k");
        cell.insert("font", json!(1));
        assert_eq!(cell.remove("column"), Some(json!("column_A")));
        assert_eq!(
            cell.to_value(),
            json!({"id":"cell_r2_A","font":1,"category":"k"})
        );
    }
}
