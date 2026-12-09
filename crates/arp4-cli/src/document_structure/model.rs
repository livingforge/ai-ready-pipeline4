//! The structure interpretation in memory. A large sheet gives a table cell
//! per extraction cell, and a cell held as JSON took several times its text;
//! its cells are typed, the members of each element each in a member of its
//! own ([`ElementFields`]), and the rest of the interpretation stays JSON. It
//! reads and writes as the JSON the contract gives it.
use crate::data::Lazy;
use anyhow::{Context, Result, bail, ensure};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::fmt;
use std::ops::{Index, IndexMut};
use std::sync::Arc;

static NULL: Value = Value::Null;

/// The role of a cell in its element.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Unassigned,
    Text,
    Data,
    RowHeader,
    ColumnHeader,
    Note,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unassigned => "unassigned",
            Self::Text => "text",
            Self::Data => "data",
            Self::RowHeader => "row_header",
            Self::ColumnHeader => "column_header",
            Self::Note => "note",
        }
    }

    pub fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "unassigned" => Self::Unassigned,
            "text" => Self::Text,
            "data" => Self::Data,
            "row_header" => Self::RowHeader,
            "column_header" => Self::ColumnHeader,
            "note" => Self::Note,
            _ => bail!("unknown cell role {name}"),
        })
    }

    /// Whether the cell heads others: a row or column header.
    pub fn heads(self) -> bool {
        matches!(self, Self::RowHeader | Self::ColumnHeader)
    }
}

/// Whether a cell's text was read, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextState {
    Read,
    Empty,
    Unreadable,
    NotExamined,
}

impl TextState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Empty => "empty",
            Self::Unreadable => "unreadable",
            Self::NotExamined => "not_examined",
        }
    }

    pub fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "read" => Self::Read,
            "empty" => Self::Empty,
            "unreadable" => Self::Unreadable,
            "not_examined" => Self::NotExamined,
            _ => bail!("unknown text state {name}"),
        })
    }
}

/// A cell of an element: its ID, address, role, the IDs of its headers and
/// whether its text was read. Its members are those of the contract's `cell`,
/// in the order the canonical encoding writes them.
///
/// Its ID and address are held in one text: the ID, and the address after it
/// unless the ID ends with it, as an inferred cell's ID (`s1-A6`) does. Held
/// apart, with its headers in a list that could grow, a cell of a large
/// sheet took 64 bytes and a block for its address besides its texts.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "CellMembers")]
pub struct ElementCell {
    text: Box<str>,
    /// Where the ID ends in `text`.
    id_end: u32,
    /// Where the address starts in `text`.
    address_start: u32,
    pub headers: Box<[Box<str>]>,
    pub role: Role,
    pub text_state: TextState,
}

/// The members of a cell as the contract gives them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CellMembers {
    address: String,
    #[serde(deserialize_with = "fitted")]
    headers: Vec<Box<str>>,
    id: String,
    role: Role,
    text_state: TextState,
}

impl TryFrom<CellMembers> for ElementCell {
    type Error = &'static str;
    fn try_from(cell: CellMembers) -> Result<Self, Self::Error> {
        if cell.id.len() + cell.address.len() > u32::MAX as usize {
            return Err("the ID and address of a cell take more than 4 GiB");
        }
        Ok(ElementCell::new(
            &cell.id,
            &cell.address,
            cell.headers,
            cell.role,
            cell.text_state,
        ))
    }
}

impl fmt::Debug for ElementCell {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("ElementCell")
            .field("address", &self.address())
            .field("headers", &self.headers)
            .field("id", &self.id())
            .field("role", &self.role)
            .field("text_state", &self.text_state)
            .finish()
    }
}

impl Serialize for ElementCell {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(5))?;
        map.serialize_entry("address", self.address())?;
        map.serialize_entry("headers", &self.headers)?;
        map.serialize_entry("id", self.id())?;
        map.serialize_entry("role", self.role.as_str())?;
        map.serialize_entry("text_state", self.text_state.as_str())?;
        map.end()
    }
}

impl ElementCell {
    /// The cell `id` at `address`, headed by the cells `headers` names. Its
    /// ID and address take less than 4 GiB together: those read are checked
    /// as they are read, and those inferred are made from the addresses of
    /// the extraction.
    pub fn new(
        id: &str,
        address: &str,
        headers: impl Into<Box<[Box<str>]>>,
        role: Role,
        text_state: TextState,
    ) -> Self {
        let (text, address_start) = if id.ends_with(address) {
            (Box::from(id), id.len() - address.len())
        } else {
            ([id, address].concat().into_boxed_str(), id.len())
        };
        let offset =
            |at: usize| u32::try_from(at).expect("a cell's ID and address take less than 4 GiB");
        Self {
            id_end: offset(id.len()),
            address_start: offset(address_start),
            text,
            headers: headers.into(),
            role,
            text_state,
        }
    }

    /// The ID of the cell.
    pub fn id(&self) -> &str {
        &self.text[..self.id_end as usize]
    }

    /// The address of the cell.
    pub fn address(&self) -> &str {
        &self.text[self.address_start as usize..]
    }

    /// Keeps the headers `keep` takes.
    pub fn retain_headers(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let mut headers = std::mem::take(&mut self.headers).into_vec();
        headers.retain(|header| keep(header));
        self.headers = headers.into_boxed_slice();
    }

    pub fn from_value(cell: Value) -> Result<Self> {
        serde_json::from_value(cell).context("invalid element cell")
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("an element cell is JSON")
    }

    /// The cell as the contract checks it beyond its members' types: its ID,
    /// address and headers are texts, its headers once each.
    fn check(&self) -> Result<()> {
        let text = |name: &str, value: &str| {
            ensure!(
                !value.is_empty()
                    && !value.starts_with(char::is_whitespace)
                    && !value.ends_with(char::is_whitespace),
                "invalid document structure: cell {name} {value:?} is not a text"
            );
            Ok(())
        };
        text("id", self.id())?;
        text("address", self.address())?;
        for (index, header) in self.headers.iter().enumerate() {
            text("header", header)?;
            ensure!(
                !self.headers[..index].contains(header),
                "invalid document structure: cell {} names header {header} twice",
                self.id()
            );
        }
        Ok(())
    }
}

/// The members of the contract's `element` an element shares with one made
/// shortly before it on the same thread when it has the same ([`shared`]):
/// its evidence, kind, reading and sheet, which nearly every element of a
/// document has one of a few of (its evidence mostly none).
const SHARED: [&str; 4] = ["evidence", "kind", "reading", "sheet"];

/// The values of each member of [`SHARED`] [`shared`] remembers: the
/// paragraphs and tables of a document come one after another, each kind
/// with a reading of its own.
const REMEMBERED: usize = 4;

thread_local! {
    /// The values of each member of [`SHARED`] the elements made last on this
    /// thread have, the latest first.
    static LAST: RefCell<[Vec<Arc<Value>>; 4]> = const { RefCell::new([Vec::new(), Vec::new(), Vec::new(), Vec::new()]) };
}

/// `value`, the `at`th member of [`SHARED`] of an element being made, shared
/// with an element made shortly before it on this thread that has the same.
fn shared(at: usize, value: Value) -> Arc<Value> {
    LAST.with_borrow_mut(|last| {
        let last = &mut last[at];
        let held = match last.iter().position(|held| **held == value) {
            Some(found) => last.remove(found),
            None => {
                last.truncate(REMEMBERED - 1);
                Arc::new(value)
            }
        };
        last.insert(0, Arc::clone(&held));
        held
    })
}

/// The members of an element besides its cells, each of the contract's in a
/// member of its own and any other as JSON. As a JSON object they took some
/// 1.8 KB an element, more than its cells for a document with an element per
/// paragraph; the members of [`SHARED`] are held once for the elements that
/// have the same ([`shared`]), and the parent and the members outside the
/// contract, which most elements do not have, apart ([`Rare`]). Each is read
/// and written by name, as the object is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElementFields {
    descriptions: Option<Value>,
    id: Option<Value>,
    evidence: Option<Arc<Value>>,
    kind: Option<Arc<Value>>,
    reading: Option<Arc<Value>>,
    sheet: Option<Arc<Value>>,
    /// None when the element has neither: held in the element, they took a
    /// quarter of the 200 bytes of each of a large sheet's elements.
    rare: Option<Box<Rare>>,
}

/// The members of an element few elements have: its parent and those
/// outside the contract.
#[derive(Clone, Debug, Default, PartialEq)]
struct Rare {
    parent: Option<Value>,
    others: Map<String, Value>,
}

impl ElementFields {
    fn shared_slot(&self, key: &str) -> Option<&Option<Arc<Value>>> {
        Some(match key {
            "evidence" => &self.evidence,
            "kind" => &self.kind,
            "reading" => &self.reading,
            "sheet" => &self.sheet,
            _ => return None,
        })
    }

    fn shared_slot_mut(&mut self, key: &str) -> Option<&mut Option<Arc<Value>>> {
        Some(match key {
            "evidence" => &mut self.evidence,
            "kind" => &mut self.kind,
            "reading" => &mut self.reading,
            "sheet" => &mut self.sheet,
            _ => return None,
        })
    }

    fn slot_mut(&mut self, key: &str) -> Option<&mut Option<Value>> {
        Some(match key {
            "descriptions" => &mut self.descriptions,
            "id" => &mut self.id,
            _ => return None,
        })
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        match key {
            "descriptions" => self.descriptions.as_ref(),
            "id" => self.id.as_ref(),
            "parent" => self.rare.as_ref()?.parent.as_ref(),
            _ => match self.shared_slot(key) {
                Some(slot) => slot.as_deref(),
                None => self.rare.as_ref()?.others.get(key),
            },
        }
    }

    /// The member `key`, a shared one made the element's own.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        match key {
            "descriptions" => self.descriptions.as_mut(),
            "id" => self.id.as_mut(),
            "parent" => self.rare.as_mut()?.parent.as_mut(),
            _ if SHARED.contains(&key) => self.shared_slot_mut(key)?.as_mut().map(Arc::make_mut),
            _ => self.rare.as_mut()?.others.get_mut(key),
        }
    }

    pub fn insert(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
        let key = key.into();
        if let Some(at) = SHARED.iter().position(|shared| **shared == key) {
            let slot = self.shared_slot_mut(&key)?;
            slot.replace(shared(at, value)).map(Arc::unwrap_or_clone)
        } else if let Some(slot) = self.slot_mut(&key) {
            slot.replace(value)
        } else {
            let rare = self.rare.get_or_insert_default();
            if key == "parent" {
                rare.parent.replace(value)
            } else {
                rare.others.insert(key, value)
            }
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        if let Some(slot) = self.shared_slot_mut(key) {
            slot.take().map(Arc::unwrap_or_clone)
        } else if let Some(slot) = self.slot_mut(key) {
            slot.take()
        } else {
            let rare = self.rare.as_mut()?;
            let removed = if key == "parent" {
                rare.parent.take()
            } else {
                rare.others.remove(key)
            };
            // An element left with neither is held as one that never had
            // them, and compares equal to it.
            if rare.parent.is_none() && rare.others.is_empty() {
                self.rare = None;
            }
            removed
        }
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// The members, in the order of their names.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        let own = [
            ("descriptions", self.descriptions.as_ref()),
            ("evidence", self.evidence.as_deref()),
            ("id", self.id.as_ref()),
            ("kind", self.kind.as_deref()),
            (
                "parent",
                self.rare.as_ref().and_then(|rare| rare.parent.as_ref()),
            ),
            ("reading", self.reading.as_deref()),
            ("sheet", self.sheet.as_deref()),
        ];
        let mut members: Vec<(&str, &Value)> = own
            .into_iter()
            .filter_map(|(key, value)| Some((key, value?)))
            .chain(
                self.rare
                    .iter()
                    .flat_map(|rare| &rare.others)
                    .map(|(key, value)| (key.as_str(), value)),
            )
            .collect();
        members.sort_by(|a, b| a.0.cmp(b.0));
        members.into_iter()
    }

    pub fn len(&self) -> usize {
        self.iter().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn from_map(map: Map<String, Value>) -> Self {
        let mut fields = Self::default();
        for (key, mut value) in map {
            if let Value::Array(items) = &mut value {
                fit(items);
            }
            fields.insert(key, value);
        }
        fields
    }

    /// The members as a JSON object.
    pub fn to_map(&self) -> Map<String, Value> {
        self.iter()
            .map(|(key, value)| (key.to_owned(), value.clone()))
            .collect()
    }

    pub fn to_value(&self) -> Value {
        Value::Object(self.to_map())
    }
}

impl Index<&str> for ElementFields {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}

impl IndexMut<&str> for ElementFields {
    /// The member `key`, null when there was none, as a JSON object gives it.
    fn index_mut(&mut self, key: &str) -> &mut Value {
        if !self.contains_key(key) {
            self.insert(key, Value::Null);
        }
        self.get_mut(key).expect("a member just put in")
    }
}

/// An element of the interpretation: its cells, and its other members
/// (`fields`), such as its ID, kind, sheet, reading and parent.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub fields: ElementFields,
    pub cells: Vec<ElementCell>,
}

impl Index<&str> for Element {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        debug_assert!(key != "cells", "element cells are typed");
        &self.fields[key]
    }
}

impl IndexMut<&str> for Element {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(key != "cells", "element cells are typed");
        &mut self.fields[key]
    }
}

impl Element {
    /// The element of `fields`, an object without cells, and `cells`.
    pub fn new(fields: Value, cells: Vec<ElementCell>) -> Self {
        debug_assert!(fields.get("cells").is_none(), "element cells are typed");
        let Value::Object(fields) = fields else {
            panic!("the members of an element are an object");
        };
        Self {
            fields: ElementFields::from_map(fields),
            cells,
        }
    }

    pub fn from_value(element: Value) -> Result<Self> {
        let Value::Object(mut fields) = element else {
            bail!("element must be an object");
        };
        let Some(Value::Array(cells)) = fields.remove("cells") else {
            bail!("element cells must be an array");
        };
        Ok(Self {
            cells: cells
                .into_iter()
                .map(ElementCell::from_value)
                .collect::<Result<_>>()?,
            fields: ElementFields::from_map(fields),
        })
    }

    pub fn to_value(&self) -> Value {
        let mut element = self.fields.to_map();
        element.insert(
            "cells".into(),
            Value::Array(self.cells.iter().map(ElementCell::to_value).collect()),
        );
        Value::Object(element)
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        debug_assert!(key != "cells", "element cells are typed");
        self.fields.get(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        debug_assert!(key != "cells", "element cells are typed");
        self.fields.get_mut(key)
    }

    /// The ID of the element.
    pub fn id(&self) -> Result<&str> {
        crate::data::string(&self.fields["id"])
    }

    /// The name of the sheet of the element.
    pub fn sheet(&self) -> Result<&str> {
        crate::data::string(&self.fields["sheet"])
    }

    /// The element as [`crate::data::hash_encoded_lazy`] encodes it, a cell at
    /// a time.
    pub fn lazy(&self) -> Lazy<'_> {
        let mut members: Vec<_> = self
            .fields
            .iter()
            .map(|(key, value)| (key, Lazy::Borrowed(value)))
            .collect();
        members.push((
            "cells",
            Lazy::Items(Box::new(
                self.cells
                    .iter()
                    .map(|cell| Ok(Lazy::Value(cell.to_value()))),
            )),
        ));
        Lazy::Object(members)
    }
}

impl Serialize for Element {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_with(serializer, self.fields.iter(), "cells", &self.cells)
    }
}

impl<'de> Deserialize<'de> for Element {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (fields, cells) = deserializer.deserialize_map(Members::<ElementCell>::new("cells"))?;
        Ok(Self {
            fields: ElementFields::from_map(fields),
            cells,
        })
    }
}

/// The most elements [`Structure::check`] checks against the schema at once.
const STRUCTURE_PART: usize = 2048;

/// A structure interpretation: its elements, and its other members
/// (`fields`), such as its document, original, regions, visuals and review.
#[derive(Clone, Debug, PartialEq)]
pub struct Structure {
    pub fields: Value,
    pub elements: Vec<Element>,
}

impl Index<&str> for Structure {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        debug_assert!(key != "elements", "structure elements are typed");
        &self.fields[key]
    }
}

impl IndexMut<&str> for Structure {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(key != "elements", "structure elements are typed");
        &mut self.fields[key]
    }
}

impl Structure {
    /// The structure of `fields`, an object without elements, and `elements`.
    pub fn new(fields: Value, elements: Vec<Element>) -> Self {
        debug_assert!(
            fields.get("elements").is_none(),
            "structure elements are typed"
        );
        Self { fields, elements }
    }

    /// The structure `value` gives, which the caller has checked against the
    /// contract.
    pub fn from_value(mut value: Value) -> Result<Self> {
        let fields = value
            .as_object_mut()
            .context("structure must be an object")?;
        let Some(Value::Array(elements)) = fields.remove("elements") else {
            bail!("structure elements must be an array");
        };
        Ok(Self {
            elements: elements
                .into_iter()
                .map(Element::from_value)
                .collect::<Result<_>>()?,
            fields: value,
        })
    }

    pub fn to_value(&self) -> Value {
        let mut value = self.fields.clone();
        value["elements"] = Value::Array(self.elements.iter().map(Element::to_value).collect());
        value
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        debug_assert!(key != "elements", "structure elements are typed");
        self.fields.get(key)
    }

    /// The structure as [`crate::data::hash_encoded_lazy`] encodes it, without
    /// its member `skip`.
    pub fn lazy(&self, skip: Option<&str>) -> Lazy<'_> {
        let mut members = Lazy::members(&self.fields, skip.as_slice());
        members.push((
            "elements",
            Lazy::Items(Box::new(self.elements.iter().map(|e| Ok(e.lazy())))),
        ));
        Lazy::Object(members)
    }

    /// The contract checks of `self` that typed cells do not already hold:
    /// the structure with the first cell of each element against the schema,
    /// and the texts of every cell. The schema relates no two elements, so it
    /// checks at most [`STRUCTURE_PART`] of them at a time: the skeleton of a
    /// document with an element per paragraph took as much memory as the
    /// structure. A structure failing a part is checked whole, to name each
    /// error.
    pub(super) fn check(&self, schema: impl Fn(&Value) -> Result<()>) -> Result<()> {
        let skeleton = |elements: &[Element]| {
            let mut skeleton = self.fields.clone();
            skeleton["elements"] = Value::Array(
                elements
                    .iter()
                    .map(|element| {
                        let mut element_value = element.fields.to_value();
                        element_value["cells"] = Value::Array(
                            element
                                .cells
                                .first()
                                .map(ElementCell::to_value)
                                .into_iter()
                                .collect(),
                        );
                        element_value
                    })
                    .collect(),
            );
            skeleton
        };
        let mut parts: Vec<&[Element]> = self.elements.chunks(STRUCTURE_PART).collect();
        if parts.is_empty() {
            parts.push(&[]);
        }
        if parts
            .into_iter()
            .any(|part| schema(&skeleton(part)).is_err())
        {
            schema(&skeleton(&self.elements))?;
        }
        for element in &self.elements {
            for cell in &element.cells {
                cell.check()?;
            }
        }
        Ok(())
    }
}

impl Serialize for Structure {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let fields = self.fields.as_object().into_iter().flatten();
        serialize_with(
            serializer,
            fields.map(|(key, value)| (key.as_str(), value)),
            "elements",
            &self.elements,
        )
    }
}

impl<'de> Deserialize<'de> for Structure {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (fields, elements) =
            deserializer.deserialize_map(Members::<Element>::new("elements"))?;
        Ok(Self {
            fields: Value::Object(fields),
            elements,
        })
    }
}

/// The members `fields`, in the order of their names, with the member `key`
/// holding `items`, serialized in order, as JSON objects are.
fn serialize_with<'a, S: Serializer, T: Serialize>(
    serializer: S,
    fields: impl Iterator<Item = (&'a str, &'a Value)>,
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
        map.serialize_entry(name, value)?;
    }
    if !placed {
        map.serialize_entry(key, items)?;
    }
    map.end()
}

/// Reads an object whose member `key` is a list of `T`, and the rest as a
/// JSON object.
struct Members<T> {
    key: &'static str,
    marker: std::marker::PhantomData<T>,
}

impl<T> Members<T> {
    fn new(key: &'static str) -> Self {
        Self {
            key,
            marker: std::marker::PhantomData,
        }
    }
}

impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Members<T> {
    type Value = (Map<String, Value>, Vec<T>);

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "an object with {}", self.key)
    }

    fn visit_map<A: de::MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
        let mut fields = Map::new();
        let mut items = None;
        while let Some(name) = access.next_key::<String>()? {
            if name == self.key {
                if items.is_some() {
                    return Err(de::Error::duplicate_field(self.key));
                }
                items = Some(access.next_value::<Vec<T>>()?);
                if let Some(items) = &mut items {
                    fit(items);
                }
            } else if fields.insert(name.clone(), access.next_value()?).is_some() {
                return Err(de::Error::custom(format!("duplicate member {name}")));
            }
        }
        let items = items.ok_or_else(|| de::Error::missing_field(self.key))?;
        Ok((fields, items))
    }
}

/// The most room a list read from JSON is copied into its own size from.
const FITTED: usize = 1 << 16;

/// `items` in the room they take, if it is small. A list read from JSON
/// grows to room for four items and then doubles: the cells of a large
/// sheet's elements, mostly one each, and their headers and descriptions took
/// a quarter of its interpretation beyond their items. A larger list keeps
/// its room, which is less than twice what it takes, rather than be copied.
fn fit<T>(items: &mut Vec<T>) {
    if items.capacity() > items.len() && items.len() * std::mem::size_of::<T>() <= FITTED {
        // An allocator may keep a block that shrinks to half or more of
        // itself: the items are moved to a block of their size.
        let mut exact = Vec::with_capacity(items.len());
        exact.append(items);
        *items = exact;
    }
}

/// A list read from JSON, [`fit`] to its items.
fn fitted<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    let mut items = Vec::deserialize(deserializer)?;
    fit(&mut items);
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{encoded, hash, hash_encoded_lazy, hash_encoded_without};
    use serde_json::json;

    fn sample() -> Value {
        json!({"schema_version":1,"document":"d.xlsx","source":{"path":"d.xlsx","sha256":"a"},
            "extraction_hash":"b","regions":[],"visuals":[{"id":"v"}],"review":{"status":"pending"},
            "elements":[
                {"id":"t","kind":"table","sheet":"S","evidence":[],"reading":{"method":"parser"},
                 "parent":{"element":"p","context":["s1-A1"]},
                 "cells":[
                    {"id":"s1-A1","address":"A1","role":"column_header","headers":[],"text_state":"read"},
                    {"id":"s1-A2","address":"A2","role":"data","headers":["s1-A1"],"text_state":"empty"}]},
                {"id":"x","kind":"text","sheet":"S","evidence":[],"reading":{},
                 "cells":[{"id":"s1-C9","address":"C9","role":"unassigned","headers":[],"text_state":"not_examined"}]}]})
    }

    #[test]
    fn a_structure_reads_and_writes_as_its_json() {
        let value = sample();
        let structure = Structure::from_value(value.clone()).unwrap();
        assert_eq!(structure.to_value(), value);
        assert_eq!(
            hash_encoded_lazy(structure.lazy(None)).unwrap(),
            hash(&encoded(&value))
        );
        assert_eq!(
            hash_encoded_lazy(structure.lazy(Some("review"))).unwrap(),
            hash_encoded_without(&value, "review")
        );
        let json = serde_json::to_vec(&structure).unwrap();
        assert_eq!(json, serde_json::to_vec(&value).unwrap());
        assert_eq!(
            serde_json::from_slice::<Structure>(&json).unwrap(),
            structure
        );
        assert_eq!(
            serde_saphyr::to_string(&structure).unwrap(),
            serde_saphyr::to_string(&value).unwrap()
        );
        let dir = tempfile::tempdir().unwrap();
        for name in ["s.json", "s.yml"] {
            let path = dir.path().join(name);
            crate::data::write_lazy(&path, structure.lazy(None)).unwrap();
            assert_eq!(
                std::fs::read(&path).unwrap(),
                crate::data::serialized(&path, &value).unwrap()
            );
        }
    }

    #[test]
    fn the_lists_of_a_structure_read_from_json_take_the_room_of_their_items() {
        let mut value = sample();
        value["elements"][0]["descriptions"] = json!(["x", "y"]);
        let json = serde_json::to_vec(&value).unwrap();
        let structure = serde_json::from_slice::<Structure>(&json).unwrap();
        for element in &structure.elements {
            assert_eq!(element.cells.capacity(), element.cells.len());
        }
        let Some(Value::Array(descriptions)) = structure.elements[0].get("descriptions") else {
            panic!("descriptions read");
        };
        assert_eq!(descriptions.capacity(), 2);
        assert_eq!(structure.to_value(), value);
    }

    #[test]
    fn elements_share_the_evidence_kind_reading_and_sheet_they_have_the_same_of() {
        let value = sample();
        let mut structure = Structure::from_value(value.clone()).unwrap();
        let mut same = structure.elements[1].to_value();
        same["id"] = json!("y");
        same["note"] = json!("a member outside the contract");
        structure
            .elements
            .push(Element::from_value(same.clone()).unwrap());
        let [_, x, y] = &structure.elements[..] else {
            panic!("three elements")
        };
        for key in ["evidence", "reading", "sheet", "kind"] {
            let shared = |e: &Element| e.fields.shared_slot(key).unwrap().clone().unwrap();
            assert!(Arc::ptr_eq(&shared(x), &shared(y)), "{key}");
        }
        assert_eq!(y.to_value(), same);
        assert_eq!(serde_json::to_value(y).unwrap(), same);
        assert_eq!(y.fields.len(), 6);
        // Changed, a shared member is the element's own.
        structure.elements[2]["reading"]["method"] = json!("vision");
        assert_eq!(structure.elements[1]["reading"], json!({}));
        assert_eq!(structure.elements[2]["reading"], json!({"method":"vision"}));
        assert_eq!(
            structure.elements[2].fields.remove("note"),
            Some(json!("a member outside the contract"))
        );
        assert!(structure.elements[2].get("note").is_none());
        // Without its parent and the members outside the contract, an
        // element holds no room for them.
        assert!(structure.elements[2].fields.rare.is_none());
        let element = &mut structure.elements[0];
        assert!(element.fields.rare.is_some());
        let parent = element.fields.remove("parent");
        assert_eq!(parent, Some(value["elements"][0]["parent"].clone()));
        assert!(element.fields.rare.is_none());
        element["parent"]["element"] = json!("q");
        assert_eq!(element["parent"], json!({"element":"q"}));
        assert_eq!(element.fields.len(), 6);
        // An element of a large sheet's interpretation is held in no more
        // than 128 bytes besides its cells and their texts.
        assert!(std::mem::size_of::<Element>() <= 128);
    }

    #[test]
    fn a_cell_holds_its_id_and_address_in_one_text() {
        let inferred = ElementCell::new("s1-A6", "A6", Vec::new(), Role::Text, TextState::Read);
        assert_eq!((inferred.id(), inferred.address()), ("s1-A6", "A6"));
        assert_eq!(&*inferred.text, "s1-A6");
        let named = ElementCell::new(
            "total",
            "B12",
            vec![Box::from("s1-A6")],
            Role::Data,
            TextState::Empty,
        );
        assert_eq!((named.id(), named.address()), ("total", "B12"));
        assert_eq!(&*named.text, "totalB12");
        // An ID that is its address holds it once.
        let same = ElementCell::new("A1", "A1", Vec::new(), Role::Data, TextState::Read);
        assert_eq!((same.id(), same.address(), &*same.text), ("A1", "A1", "A1"));
        for cell in [inferred, named, same] {
            let value = cell.to_value();
            assert_eq!(value["id"], json!(cell.id()));
            assert_eq!(value["address"], json!(cell.address()));
            assert_eq!(ElementCell::from_value(value).unwrap(), cell);
        }
        let mut cell = ElementCell::new(
            "c",
            "C3",
            vec![Box::from("a"), Box::from("b")],
            Role::Data,
            TextState::Read,
        );
        cell.retain_headers(|header| header != "a");
        assert_eq!(&*cell.headers, [Box::from("b")]);
        // A cell of a large sheet's interpretation is held in no more than 48
        // bytes besides its texts.
        assert!(std::mem::size_of::<ElementCell>() <= 48);
    }

    #[test]
    fn cells_outside_the_contract_do_not_read() {
        for cell in [
            json!({"id":"a","address":"A1","role":"boss","headers":[],"text_state":"read"}),
            json!({"id":"a","address":"A1","role":"data","headers":[],"text_state":"read","x":1}),
            json!({"id":"a","address":"A1","role":"data","headers":[]}),
        ] {
            assert!(ElementCell::from_value(cell).is_err());
        }
        let mut value = sample();
        value["elements"][0]["cells"][1]["headers"] = json!(["s1-A1", "s1-A1"]);
        let structure = Structure::from_value(value).unwrap();
        assert!(structure.check(|_| Ok(())).is_err());
    }
}
