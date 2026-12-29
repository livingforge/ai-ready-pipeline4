//! The form of an extraction, stored and in memory. An [`Extraction`] keeps
//! the cells of each [`Sheet`] typed ([`Cell`]), as a document has far more
//! cells than any other fact, and the rest of it as JSON. Each sheet keeps
//! its fonts and styles in tables that its cells refer to by index, and a
//! cell keeps no cached formula result, which is its value. A cell's font and
//! style are read through [`font`] and [`style`]; a cell is hashed or compared
//! as [`cell`] gives it, with its font, style and cache in place, so that cell
//! hashes do not depend on how the extraction stores them. [`write_reading`]
//! writes the extraction for reading, as `documents extraction-read` does: as
//! it is stored, with each font and style written out in place of its index.
//!
//! A sheet an extraction is built from, such as one of the sheets of an
//! original or a slide a slide operation adds, holds its fonts and styles in
//! its cells: [`Sheet::from_value`] puts them in tables.
//!
//! The stored encoding keeps each row of cells ([`rows`]), drawing, font,
//! style, print setting, table and grid run on one line ([`LINES`]), and the
//! merges of a sheet together on one, so that a changed cell or a moved shape
//! is one changed line of a Git diff. The reading form keeps each cell on a
//! line of its own.
//!
//! The document an extraction belongs to (`document_id`) and the original it
//! was made from (`source`, its path and hash) are recorded once, in the
//! `document.yml` beside it: the stored extraction and its hash leave them
//! out, so an original saved again without a change keeps its extraction. A
//! stored extraction also leaves out what follows from the rest
//! ([`stored_form`]): no assets, and the empty lists of an Excel sheet; the
//! text its note (finding R001) begins with, which the format of the original
//! fixes, and the note itself when nothing is added to that text; the print
//! settings once for the parts that have the same ones, without the element
//! name each begins with; in a drawing, the part its ID names and the members
//! without a value; in a cell, no formula, the type its value and formula
//! give, the number format and ID its original gives a cell by default, and
//! the font and style most cells of its sheet have, which the sheet names
//! once ([`Defaults`]). Reading a stored extraction puts all of it back in
//! place.
use crate::data::{self, array};
use anyhow::{Context, Result, bail, ensure};
use foldhash::HashMap;
use serde_json::{Map, Value, json};
use std::ops::{Index, IndexMut, Range};
use std::path::{Path, PathBuf};

mod cells;
use cells::CellsBuilder;
pub use cells::{Cell, CellNumber, CellValue, Cells, NewCell};
mod lists;
pub use lists::{LISTED, Lines, Lists};
mod rows;

/// The members whose items the stored encoding writes one per line: of a
/// sheet, and the runs of its grid (`columns`, `rows`). Written over several
/// lines, the links of a page of links were most of what it stored.
const LINES: &[&str] = &[
    "cells",
    CELL_HEADING_LISTS,
    CELL_COLUMN_LISTS,
    "links",
    "anchors",
    "drawings",
    "fonts",
    "styles",
    "tables",
    "columns",
    "rows",
    "print_settings",
];

/// The type of a cell's value, its `type`: `null` is a cell holding only a
/// format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    String,
    Number,
    Boolean,
    Null,
    Formula,
    Error,
}

impl CellKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Null => "null",
            Self::Formula => "formula",
            Self::Error => "error",
        }
    }

    pub fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "string" => Self::String,
            "number" => Self::Number,
            "boolean" => Self::Boolean,
            "null" => Self::Null,
            "formula" => Self::Formula,
            "error" => Self::Error,
            _ => bail!("unknown cell type {name}"),
        })
    }

    /// The type a cell with `formula` and `value` has unless it names
    /// another, as an error does: a formula's, or that of the value.
    fn of(formula: Option<&str>, value: &Value) -> Result<Self> {
        Ok(match (formula, value) {
            (Some(_), _) => Self::Formula,
            (None, Value::String(_)) => Self::String,
            (None, Value::Number(_)) => Self::Number,
            (None, Value::Bool(_)) => Self::Boolean,
            (None, Value::Null) => Self::Null,
            (None, _) => bail!("cell value must be a scalar"),
        })
    }
}

impl Cell<'_> {
    /// The cell as JSON, with its font and style as indexes.
    pub fn to_value(&self) -> Value {
        let mut value = json!({"id":self.id(),"address":self.address(),"type":self.kind().as_str(),
            "formula":self.formula(),"number_format":self.number_format()});
        value["value"] = self.value().to_json();
        if let Some(font) = self.font() {
            value["font"] = json!(font);
        }
        if let Some(style) = self.style() {
            value["style"] = json!(style);
        }
        if let Some(position) = self.position() {
            value["position"] = position.into_owned();
        }
        value
    }
}

/// A sheet of an extraction: its cells, the fonts and styles they refer to,
/// its links and anchors as lines ([`Lists`]), and its other members
/// (`fields`), such as its name, merges and drawings.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub fields: Value,
    pub cells: Cells,
    pub fonts: Vec<Value>,
    pub styles: Vec<Value>,
    pub lists: Lists,
}

impl Index<&str> for Sheet {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        debug_assert!(
            !matches!(key, "cells" | "fonts" | "styles") && !LISTED.contains(&key),
            "sheet {key} are typed"
        );
        &self.fields[key]
    }
}

impl IndexMut<&str> for Sheet {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(
            !matches!(key, "cells" | "fonts" | "styles") && !LISTED.contains(&key),
            "sheet {key} are typed"
        );
        &mut self.fields[key]
    }
}

/// The members of a sheet other than its cells, which code reading only its
/// name, merges, drawings and such sees alike in a sheet of an extraction and
/// in a sheet of an original given as JSON with its cells.
pub trait Fields: Clone {
    fn fields(&self) -> &Value;
    fn fields_mut(&mut self) -> &mut Value;
    /// The sheet with `fields` and the `cells` given as JSON with their fonts
    /// and styles in place, as a slide made from a layout starts.
    fn with_cells(fields: Value, cells: &Value) -> Result<Self>;
    /// A copy of the sheet whose cells are named for the page `page` of an
    /// Excel workbook (`c-<page>-<address>`, the page without `sheet-`) and
    /// hold the formulas `formula` makes of theirs.
    fn copied(&self, page: &str, formula: &dyn Fn(&str) -> Result<String>) -> Result<Self>;
    /// Its tables (`tables`), in order: none for a sheet without.
    fn tables(&self) -> Box<dyn Iterator<Item = std::borrow::Cow<'_, Value>> + '_>;
    /// Sets its tables.
    fn set_tables(&mut self, tables: Vec<Value>);
}

impl Fields for Value {
    fn fields(&self) -> &Value {
        self
    }
    fn fields_mut(&mut self) -> &mut Value {
        self
    }
    fn with_cells(mut fields: Value, cells: &Value) -> Result<Self> {
        fields["cells"] = cells.clone();
        Ok(fields)
    }
    fn copied(&self, page: &str, formula: &dyn Fn(&str) -> Result<String>) -> Result<Self> {
        let mut copy = self.clone();
        for cell in copy["cells"].as_array_mut().into_iter().flatten() {
            let address = cell["address"].as_str().context("cell without address")?;
            cell["id"] = json!(excel_page_cell_id(page, address));
            if let Some(text) = cell["formula"].as_str() {
                cell["formula"] = json!(formula(text)?);
            }
        }
        Ok(copy)
    }
    fn tables(&self) -> Box<dyn Iterator<Item = std::borrow::Cow<'_, Value>> + '_> {
        Box::new(
            self["tables"]
                .as_array()
                .into_iter()
                .flatten()
                .map(std::borrow::Cow::Borrowed),
        )
    }
    fn set_tables(&mut self, tables: Vec<Value>) {
        self["tables"] = Value::Array(tables);
    }
}

impl Fields for Sheet {
    fn fields(&self) -> &Value {
        &self.fields
    }
    fn fields_mut(&mut self) -> &mut Value {
        &mut self.fields
    }
    fn with_cells(fields: Value, cells: &Value) -> Result<Self> {
        Sheet::from_value(Value::with_cells(fields, cells)?, 0)
    }
    fn copied(&self, page: &str, formula: &dyn Fn(&str) -> Result<String>) -> Result<Self> {
        let mut builder = CellsBuilder::default();
        for cell in self.cells.iter() {
            let id = excel_page_cell_id(page, cell.address());
            let value = cell.value().to_json();
            let text = cell.formula().map(formula).transpose()?;
            builder.push(NewCell {
                id: &id,
                address: cell.address(),
                kind: cell.kind(),
                value: &value,
                formula: text.as_deref(),
                number_format: cell.number_format(),
                font: cell.font(),
                style: cell.style(),
                position: cell.position().map(std::borrow::Cow::into_owned),
            })?;
        }
        Ok(Sheet {
            fields: self.fields.clone(),
            cells: builder.finish(),
            fonts: self.fonts.clone(),
            styles: self.styles.clone(),
            lists: self.lists.clone(),
        })
    }
    fn tables(&self) -> Box<dyn Iterator<Item = std::borrow::Cow<'_, Value>> + '_> {
        Box::new(self.items("tables").map(std::borrow::Cow::Owned))
    }
    fn set_tables(&mut self, tables: Vec<Value>) {
        self.lists.set("tables", Some(Lines::of(&tables)));
    }
}

/// An extraction: its sheets and its other members (`fields`), such as its
/// parser, findings and original.
#[derive(Clone, Debug, PartialEq)]
pub struct Extraction {
    pub fields: Value,
    pub sheets: Vec<Sheet>,
}

impl Index<&str> for Extraction {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        debug_assert!(key != "sheets", "extraction sheets are typed");
        &self.fields[key]
    }
}

impl IndexMut<&str> for Extraction {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        debug_assert!(key != "sheets", "extraction sheets are typed");
        &mut self.fields[key]
    }
}

/// Values stored once, in order of first use, and referred to by index.
#[derive(Default)]
struct Table {
    list: Vec<Value>,
    index: HashMap<String, usize>,
}

impl Table {
    fn add(&mut self, value: Value) -> usize {
        let next = self.list.len();
        let index = *self
            .index
            .entry(serde_json::to_string(&value).unwrap())
            .or_insert(next);
        if index == next {
            self.list.push(value);
        }
        index
    }
}

/// The string member `key` of a cell given as JSON.
fn text<'a>(cell: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    cell.get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("cell {key} must be a string"))
}

/// The index into a font or style table that a cell given as JSON holds.
fn table_index(value: &Value) -> Result<usize> {
    value
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .context("table index must be a number")
}

/// The number format and ID a cell of the `sheet`th sheet takes when it names
/// none, as the format of its original gives them: in an Excel workbook
/// (`excel`) the General format and the ID [`excel_cell_id`] gives, in other
/// originals no format and the ID `text-<n>` of the `n`th cell of the page.
/// A stored cell naming no font or style takes the `font` and `style` of its
/// sheet's table that the sheet names ([`CELL_FONT`], [`CELL_STYLE`]).
#[derive(Clone)]
struct Defaults {
    sheet: usize,
    excel: bool,
    font: Option<usize>,
    style: Option<usize>,
    /// The kind of the place of a cell whose stored place names none
    /// ([`CELL_KIND`]).
    kind: Option<std::sync::Arc<str>>,
    lists: PlaceLists,
}

/// The lists of headings and of columns that the stored places of the cells
/// of a sheet name by their index ([`CELL_HEADING_LISTS`],
/// [`CELL_COLUMN_LISTS`]), and as the sheet is stored the indexes of each
/// cell's. Written out in every place, the headings of a document were
/// more than a third of what it stored.
#[derive(Clone, Default)]
struct PlaceLists {
    /// The lists of headings, then those of columns.
    lists: [std::sync::Arc<[Value]>; 2],
    /// By cell index, the indexes of its headings and its columns in
    /// `lists`, [`NO_LIST`] for none: made only as a sheet is stored, and
    /// empty for a sheet whose cells have no place.
    of_cells: std::sync::Arc<[[u32; 2]]>,
}

/// The index of no list of [`PlaceLists`].
const NO_LIST: u32 = u32::MAX;

/// The members of a place whose lists [`PlaceLists`] holds, and the members
/// of a stored sheet holding them.
const PLACE_LISTS: [(&str, &str); 2] = [
    ("headings", CELL_HEADING_LISTS),
    ("columns", CELL_COLUMN_LISTS),
];
const CELL_HEADING_LISTS: &str = "cell_heading_lists";
const CELL_COLUMN_LISTS: &str = "cell_column_lists";

impl PlaceLists {
    /// The lists of headings and of columns of the places of the cells of
    /// `sheet`, each once in order of first use, with the indexes of each
    /// cell's.
    fn of(sheet: &Sheet) -> Self {
        let mut lists: [Vec<Value>; 2] = Default::default();
        let mut known: [std::collections::HashMap<Vec<&str>, u32>; 2] = Default::default();
        // The places of cells one after another mostly share their lists.
        let mut last: [Option<(cells::PlaceList<'_>, u32)>; 2] = [None, None];
        let mut of_cells = Vec::new();
        for (cell, places) in sheet.cells.place_lists() {
            let mut indexes = [NO_LIST; 2];
            for (at, list) in places.into_iter().enumerate() {
                if list.is_empty() {
                    continue;
                }
                indexes[at] = match last[at] {
                    Some((previous, index)) if previous == list => index,
                    _ => {
                        let table = &mut lists[at];
                        let texts: Vec<&str> = list.texts().collect();
                        let index = *known[at].entry(texts).or_insert_with_key(|texts| {
                            table.push(json!(texts));
                            (table.len() - 1) as u32
                        });
                        last[at] = Some((list, index));
                        index
                    }
                };
            }
            if indexes != [NO_LIST; 2] {
                if of_cells.is_empty() {
                    of_cells = vec![[NO_LIST; 2]; sheet.cells.len()];
                }
                of_cells[cell] = indexes;
            }
        }
        Self {
            lists: lists.map(Into::into),
            of_cells: of_cells.into(),
        }
    }

    /// The indexes of the headings and the columns of the cell `cell`.
    fn of_cell(&self, cell: usize) -> [u32; 2] {
        self.of_cells.get(cell).copied().unwrap_or([NO_LIST; 2])
    }
}

/// The members of a stored sheet naming the font and the style of its tables
/// that its cells naming none have: the ones most of its cells have.
const CELL_FONT: &str = "cell_font";
const CELL_STYLE: &str = "cell_style";
/// The member of a stored sheet naming the kind of place most of its cells
/// have in a text original: a cell whose stored place names no kind has it.
const CELL_KIND: &str = "cell_kind";

impl Defaults {
    /// The defaults of the `sheet`th sheet of the extraction whose members
    /// besides its sheets are `fields`, with no font or style.
    fn of(fields: &Value, sheet: usize) -> Self {
        Self {
            sheet,
            excel: excel(fields),
            font: None,
            style: None,
            kind: None,
            lists: PlaceLists::default(),
        }
    }

    /// These defaults with the font, style, kind and lists of places that
    /// the members `fields` of a stored sheet name, which are taken out of
    /// them.
    fn with_formats(self, fields: &mut Map<String, Value>) -> Result<Self> {
        let index = |key: &str| fields.get(key).map(table_index).transpose();
        let (font, style) = (index(CELL_FONT)?, index(CELL_STYLE)?);
        let kind = match fields.remove(CELL_KIND) {
            None => None,
            Some(Value::String(kind)) => Some(kind.as_str().into()),
            Some(_) => bail!("sheet {CELL_KIND} must be a string"),
        };
        fields.remove(CELL_FONT);
        fields.remove(CELL_STYLE);
        let mut lists = PlaceLists::default();
        for (slot, (_, key)) in lists.lists.iter_mut().zip(PLACE_LISTS) {
            match fields.remove(key) {
                None => {}
                Some(Value::Array(items)) => *slot = items.into(),
                Some(_) => bail!("sheet {key} must be a list"),
            }
        }
        Ok(Self {
            font,
            style,
            kind,
            lists,
            ..self
        })
    }

    /// The ID of the cell at `address`, the `index`th of its sheet, whose
    /// place in a text original is `position`: a field of a delimited file
    /// is named by its record and column.
    fn id(&self, address: &str, index: usize, position: Option<&Value>) -> String {
        let field = position
            .filter(|position| position["kind"] == FIELD)
            .and_then(|position| {
                Some((position["record"].as_u64()?, position["column"].as_u64()?))
            });
        if let Some((record, column)) = field {
            format!("record-{record}-column-{column}")
        } else if self.excel {
            excel_cell_id(self.sheet, address)
        } else {
            format!("text-{}", index + 1)
        }
    }

    fn number_format(&self) -> &'static str {
        if self.excel { GENERAL } else { "" }
    }
}

impl Sheet {
    /// The `index`th sheet of an extraction given as JSON: with its fonts and
    /// styles in tables or, as a sheet an extraction is built from, in its
    /// cells with their cached results. A cell without a formula, type,
    /// number format or ID has none, the type of its value, the General
    /// format and the ID an Excel cell takes from its sheet and address.
    pub fn from_value(sheet: Value, index: usize) -> Result<Self> {
        Self::with_defaults(
            sheet,
            Defaults {
                sheet: index,
                excel: true,
                font: None,
                style: None,
                kind: None,
                lists: PlaceLists::default(),
            },
        )
    }

    /// [`Sheet::from_value`] with the number format and ID of a cell naming
    /// none from `defaults`.
    fn with_defaults(sheet: Value, defaults: Defaults) -> Result<Self> {
        let Value::Object(mut fields) = sheet else {
            bail!("sheet must be an object")
        };
        let Some(Value::Array(cells)) = fields.remove("cells") else {
            bail!("extraction cells missing")
        };
        let tabled = fields.contains_key("fonts");
        let mut fonts = Table::default();
        let mut styles = Table::default();
        let mut defaults = defaults;
        if tabled {
            for (key, table) in [("fonts", &mut fonts), ("styles", &mut styles)] {
                match fields.remove(key) {
                    Some(Value::Array(list)) => table.list = list,
                    _ => bail!("sheet {key} must be a list"),
                }
            }
            defaults = defaults.with_formats(&mut fields)?;
        }
        let mut built = CellsBuilder::default();
        for cell in cells {
            typed_cell(cell, &defaults, tabled, &mut built, &mut fonts, &mut styles)?;
        }
        let mut fields = Value::Object(fields);
        let lists = Lists::take(&mut fields);
        Ok(Self {
            fields,
            cells: built.finish(),
            fonts: fonts.list,
            styles: styles.list,
            lists,
        })
    }

    /// The items of its list `key` of [`LISTED`], none when it has none.
    pub fn items(&self, key: &str) -> impl Iterator<Item = Value> + '_ {
        self.lists.get(key).into_iter().flat_map(Lines::items)
    }

    /// A sheet with `fields` and no cells yet, to [`SheetBuilder::push`] them
    /// on.
    pub fn build(fields: Value) -> SheetBuilder {
        SheetBuilder {
            fields,
            cells: CellsBuilder::default(),
            fonts: Table::default(),
            styles: Table::default(),
        }
    }

    /// The sheet as JSON, with its fonts and styles in tables.
    pub fn to_value(&self) -> Value {
        let mut sheet = self.fields.clone();
        sheet["cells"] = Value::Array(self.cells.iter().map(|c| c.to_value()).collect());
        sheet["fonts"] = Value::Array(self.fonts.clone());
        sheet["styles"] = Value::Array(self.styles.clone());
        self.lists.put(&mut sheet);
        sheet
    }
}

/// Adds to `built` the cell `cell`, given as JSON as [`Sheet::from_value`]
/// reads it, with what it leaves out from `defaults`: with indexes into its
/// sheet's font and style tables when `tabled`, and otherwise with its font
/// and style, which go into `fonts` and `styles`.
fn typed_cell(
    mut cell: Value,
    defaults: &Defaults,
    tabled: bool,
    built: &mut CellsBuilder,
    fonts: &mut Table,
    styles: &mut Table,
) -> Result<()> {
    let Value::Object(cell) = &mut cell else {
        bail!("cell must be an object")
    };
    let address = text(cell, "address")?.to_owned();
    let address = address.as_str();
    let position = cell
        .remove("position")
        .map(|position| expand_position(position, address, defaults))
        .transpose()?;
    let derived;
    let id = match cell.get("id") {
        None => {
            derived = defaults.id(address, built.count(), position.as_ref());
            derived.as_str()
        }
        Some(_) => text(cell, "id")?,
    };
    let value = cell.get("value").context("cell value missing")?;
    let formula = match cell.get("formula") {
        None | Some(Value::Null) => None,
        Some(Value::String(formula)) => Some(formula.as_str()),
        Some(_) => bail!("cell formula must be a string"),
    };
    let kind = match cell.get("type") {
        None => CellKind::of(formula, value)?,
        Some(_) => CellKind::parse(text(cell, "type")?)?,
    };
    let number_format = match cell.get("number_format") {
        None => defaults.number_format(),
        Some(Value::String(format)) => format.as_str(),
        Some(_) => bail!("cell number format must be a string"),
    };
    let (font, style) = (cell.get("font"), cell.get("style"));
    let (font, style) = if tabled {
        // A cell naming none has its sheet's, and one naming null has none.
        let index = |member: Option<&Value>, default: Option<usize>| match member {
            None => Ok(default),
            Some(Value::Null) => Ok(None),
            Some(index) => table_index(index).map(Some),
        };
        (index(font, defaults.font)?, index(style, defaults.style)?)
    } else {
        // Dropped only when expanding gives it back exactly.
        let cached = cell.get("cached").unwrap_or(&Value::Null);
        let expected = if kind == CellKind::Formula {
            value
        } else {
            &Value::Null
        };
        ensure!(
            cached == expected,
            "cached result of {address} is not its value"
        );
        (
            font.map(|font| fonts.add(font.clone())),
            style.map(|style| styles.add(style.clone())),
        )
    };
    let known = |key: &str| {
        matches!(
            key,
            "id" | "address" | "type" | "value" | "formula" | "number_format" | "font" | "style"
        ) || (!tabled && key == "cached")
    };
    if let Some(key) = cell.keys().find(|key| !known(key)) {
        bail!("unknown member {key} of cell {address}");
    }
    built.push(NewCell {
        id,
        address,
        kind,
        value,
        formula,
        number_format,
        font,
        style,
        position,
    })
}

/// A sheet being built cell by cell from what an original holds, with its
/// fonts and styles put in tables in order of first use, as
/// [`Sheet::from_value`] puts those of a sheet given as JSON.
pub struct SheetBuilder {
    fields: Value,
    cells: CellsBuilder,
    fonts: Table,
    styles: Table,
}

impl SheetBuilder {
    /// Adds `cell` with its font and style, which go into the tables of the
    /// sheet in place of the indexes `cell` gives.
    pub fn push(
        &mut self,
        cell: NewCell<'_>,
        font: Option<Value>,
        style: Option<Value>,
    ) -> Result<()> {
        self.cells.push(NewCell {
            font: font.map(|font| self.fonts.add(font)),
            style: style.map(|style| self.styles.add(style)),
            ..cell
        })
    }

    pub fn finish(self) -> Sheet {
        let mut fields = self.fields;
        let lists = Lists::take(&mut fields);
        Sheet {
            fields,
            cells: self.cells.finish(),
            fonts: self.fonts.list,
            styles: self.styles.list,
            lists,
        }
    }
}

impl Extraction {
    /// The extraction given as JSON, each sheet as [`Sheet::from_value`]
    /// reads it.
    pub fn from_value(extraction: Value) -> Result<Self> {
        Self::with_defaults(extraction, |_, sheet| Defaults {
            sheet,
            excel: true,
            font: None,
            style: None,
            kind: None,
            lists: PlaceLists::default(),
        })
    }

    /// The extraction stored as JSON, whose cells take what they leave out
    /// from the format of its original ([`Defaults::of`]).
    fn from_stored(extraction: Value) -> Result<Self> {
        Self::with_defaults(extraction, Defaults::of)
    }

    fn with_defaults(
        extraction: Value,
        defaults: impl Fn(&Value, usize) -> Defaults,
    ) -> Result<Self> {
        let Value::Object(mut fields) = extraction else {
            bail!("extraction must be an object")
        };
        let sheets = fields.remove("sheets");
        let fields = Value::Object(fields);
        let sheets = match sheets {
            Some(Value::Array(sheets)) => sheets
                .into_iter()
                .enumerate()
                .map(|(index, sheet)| Sheet::with_defaults(sheet, defaults(&fields, index)))
                .collect::<Result<_>>()?,
            _ => bail!("extraction sheets missing"),
        };
        Ok(Self { fields, sheets })
    }

    /// The member at the JSON `pointer`, as [`Value::pointer`] finds it in
    /// [`Extraction::to_value`]; none in the cells of a sheet or their tables,
    /// which no pointer names.
    pub fn pointer(&self, pointer: &str) -> Option<&Value> {
        let Some(rest) = pointer.strip_prefix("/sheets/") else {
            return self.fields.pointer(pointer);
        };
        let (index, member) = rest.split_once('/')?;
        if matches!(member.split('/').next(), Some("cells" | "fonts" | "styles")) {
            return None;
        }
        self.sheets
            .get(index.parse::<usize>().ok()?)?
            .fields
            .pointer(&format!("/{member}"))
    }

    /// The extraction as JSON, each sheet as [`Sheet::to_value`] gives it.
    pub fn to_value(&self) -> Value {
        let mut extraction = self.fields.clone();
        extraction["sheets"] = Value::Array(self.sheets.iter().map(Sheet::to_value).collect());
        extraction
    }
}

/// The extraction a test gives as JSON, with what its sheets and cells leave
/// out made up: no cells, a null value, the type of the value, or of the
/// formula, it holds, and the cached result of a formula.
#[cfg(test)]
pub(crate) fn sample(mut extraction: Value) -> Extraction {
    for sheet in extraction["sheets"].as_array_mut().into_iter().flatten() {
        if sheet.get("cells").is_none() {
            sheet["cells"] = json!([]);
        }
        for cell in sheet["cells"].as_array_mut().unwrap() {
            if cell.get("value").is_none() {
                cell["value"] = Value::Null;
            }
            if cell.get("type").is_none() {
                cell["type"] = json!(if cell["formula"].is_string() {
                    "formula"
                } else {
                    match &cell["value"] {
                        Value::String(_) => "string",
                        Value::Number(_) => "number",
                        Value::Bool(_) => "boolean",
                        _ => "null",
                    }
                });
            }
            if cell["type"] == "formula" && cell.get("cached").is_none() {
                cell["cached"] = cell["value"].clone();
            }
        }
    }
    Extraction::from_value(extraction).unwrap()
}

/// The entry `index` of a font or style `table`, null for none.
fn lookup<'a>(table: &'a [Value], index: Option<usize>, key: &str) -> Result<&'a Value> {
    match index {
        None => Ok(&Value::Null),
        Some(index) => table
            .get(index)
            .with_context(|| format!("unknown {key} index {index}")),
    }
}

/// The font of a cell of `sheet`, null for none.
pub fn font<'a>(sheet: &'a Sheet, cell: Cell<'_>) -> Result<&'a Value> {
    lookup(&sheet.fonts, cell.font(), "font")
}

/// The style of a cell of `sheet`, null for none.
pub fn style<'a>(sheet: &'a Sheet, cell: Cell<'_>) -> Result<&'a Value> {
    lookup(&sheet.styles, cell.style(), "style")
}

/// A cell of `sheet` as JSON with its font, style and cached result in place.
pub fn cell(sheet: &Sheet, cell: Cell<'_>) -> Result<Value> {
    let mut expanded = cell.to_value();
    if cell.font().is_some() {
        expanded["font"] = font(sheet, cell)?.clone();
    }
    if cell.style().is_some() {
        expanded["style"] = style(sheet, cell)?.clone();
    }
    expanded["cached"] = cell.cached().to_json();
    Ok(expanded)
}

/// The cells of a sheet [`StoredForm::check`] checks together. Fewer in
/// the unit tests, which go over several parts.
const VIEW_PART: usize = if cfg!(test) { 256 } else { 4096 };

/// Empties the lists of the sheet `sheet` besides its cells once they are
/// checked with its first part of cells, so the later parts check the cells
/// alone: the links, merges and drawings of a large sheet were checked again
/// with each part. No list of a sheet is required to hold an item, and no
/// part of the contract relates the members of a sheet to each other.
fn checked_besides_cells(sheet: &mut Value) {
    for (key, value) in sheet.as_object_mut().into_iter().flatten() {
        if key != "cells"
            && let Value::Array(items) = value
        {
            items.clear();
        }
    }
}

/// The parts of at most [`VIEW_PART`] of `cells`, one empty part for none.
fn parts(cells: &Cells) -> Vec<Range<usize>> {
    (0..cells.len().div_ceil(VIEW_PART).max(1))
        .map(|at| at * VIEW_PART..((at + 1) * VIEW_PART).min(cells.len()))
        .collect()
}

/// The items of `lines` from the `at`th part of at most [`VIEW_PART`], read
/// again as JSON.
fn list_part(lines: &Lines, at: usize) -> Result<Value> {
    lines
        .range(at * VIEW_PART, (at + 1) * VIEW_PART)
        .map(|line| Ok(serde_json::from_str::<Value>(line)?))
        .collect()
}

/// A part [`check_parts`] checks after the first of each sheet: the cells of
/// a sheet, or the items of its `.0`th list of [`Lines`], from the `.1`th
/// part of at most [`VIEW_PART`].
enum Part {
    Cells(usize),
    List(usize, usize),
}

/// Checks the extraction with the members `top` and the sheets of
/// `extraction`, their members besides their cells and lists `sheets`, the
/// members of [`LISTED`] each holds as `lists` names them and the cells of
/// each of its `ranges` as the items `items` gives with the index of the
/// sheet, against the contract `name` a part at a time: without sheets, then with one sheet holding a part of its
/// cells or of a list, as no part of the contract relates the items of a
/// list. The first part of a sheet is checked with all its members, and the
/// later parts with its lists emptied ([`checked_besides_cells`]) on several
/// threads: the parts of a large sheet took seconds one after another.
fn check_parts(
    name: &str,
    mut top: Value,
    extraction: &Extraction,
    sheets: Vec<Value>,
    lists: &[Vec<&'static str>],
    ranges: &[Vec<Range<usize>>],
    items: impl Fn(usize, Range<usize>) -> Result<Vec<Value>> + Sync,
) -> Result<()> {
    let cells = |index: usize, at: usize| -> Result<Value> {
        Ok(Value::Array(items(index, ranges[index][at].clone())?))
    };
    let list = |index: usize, key: &str| {
        extraction.sheets[index]
            .lists
            .get(key)
            .expect("a list the sheet has")
    };
    top["sheets"] = json!([]);
    data::validate(name, &top)?;
    let mut bare = Vec::with_capacity(sheets.len());
    for (index, mut sheet) in sheets.into_iter().enumerate() {
        sheet["cells"] = cells(index, 0)?;
        for key in &lists[index] {
            sheet[*key] = list_part(list(index, key), 0)?;
        }
        top["sheets"] = Value::Array(vec![sheet]);
        data::validate(name, &top)?;
        let mut sheet = top["sheets"][0].take();
        checked_besides_cells(&mut sheet);
        bare.push(sheet);
    }
    let mut parts = vec![];
    for (index, ranges) in ranges.iter().enumerate() {
        parts.extend((1..ranges.len()).map(|at| (index, Part::Cells(at))));
        for (at_list, key) in lists[index].iter().enumerate() {
            let count = list(index, key).len().div_ceil(VIEW_PART);
            parts.extend((1..count).map(|at| (index, Part::List(at_list, at))));
        }
    }
    let checked = data::in_order_with(
        &parts,
        || top.clone(),
        |whole, (index, at)| {
            let mut sheet = bare[*index].clone();
            match *at {
                Part::Cells(at) => sheet["cells"] = cells(*index, at)?,
                Part::List(at_list, at) => {
                    let key = lists[*index][at_list];
                    sheet["cells"] = json!([]);
                    sheet[key] = list_part(list(*index, key), at)?;
                }
            }
            whole["sheets"] = Value::Array(vec![sheet]);
            data::validate(name, whole)
        },
    );
    checked.into_iter().collect()
}

/// The lists `keys` of `sheet`, its items as `whole` asks: each as the line
/// it is stored on, or read again as JSON, as the hash of a reading takes
/// them, which writes a list held by a member besides those of [`LINES`]
/// over several lines.
fn list_members<'a>(
    sheet: &'a Sheet,
    keys: &[&'static str],
    whole: bool,
) -> Vec<(&'static str, data::Lazy<'a>)> {
    keys.iter()
        .map(|&key| {
            let lines = sheet.lists.get(key).expect("a list the sheet has");
            let items: Box<dyn Iterator<Item = Result<data::Lazy<'a>>> + 'a> = if whole {
                Box::new(lines.items().map(|item| Ok(data::Lazy::Value(item))))
            } else {
                Box::new(
                    lines
                        .lines()
                        .map(|line| Ok(data::Lazy::Rendered(line.to_owned()))),
                )
            };
            (key, data::Lazy::Items(items))
        })
        .collect()
}

/// The parts of about [`VIEW_PART`] cells [`cell_lines`] writes together.
const LINES_AT_ONCE: usize = 16;

/// The lines `lines` writes of each of the `ranges` of the cells of a sheet:
/// of [`LINES_AT_ONCE`] at a time on several threads, as writing the cells
/// of a large sheet one after another took seconds.
fn cell_lines<'a>(
    ranges: Vec<Range<usize>>,
    lines: impl Fn(Range<usize>) -> Result<Vec<String>> + Sync + 'a,
) -> impl Iterator<Item = Result<data::Lazy<'a>>> + 'a {
    let batches: Vec<Vec<_>> = ranges.chunks(LINES_AT_ONCE).map(<[_]>::to_vec).collect();
    batches.into_iter().flat_map(move |batch| {
        data::in_order(&batch, |range| lines(range.clone()))
            .into_iter()
            .flat_map(|lines| match lines {
                Ok(lines) => lines.into_iter().map(Ok).collect(),
                Err(error) => vec![Err(error)],
            })
            .map(|line| line.map(data::Lazy::Rendered))
    })
}

/// `sheet` as JSON with every cell as [`cell`] gives it.
pub fn sheet_view(sheet: &Sheet) -> Result<Value> {
    let mut copy = sheet.fields.clone();
    sheet.lists.put(&mut copy);
    copy["cells"] = Value::Array(
        sheet
            .cells
            .iter()
            .map(|c| cell(sheet, c))
            .collect::<Result<_>>()?,
    );
    Ok(copy)
}

/// The members the stored extraction leaves to `document.yml`.
const SOURCE: &str = "source";
const DOCUMENT: &str = "document_id";

/// The images of the original, left out when there are none.
const ASSETS: &str = "assets";

/// The number format a stored cell leaves out.
const GENERAL: &str = "General";

/// The ID an Excel cell takes from its sheet, the `index`th, and its address.
fn excel_cell_id(index: usize, address: &str) -> String {
    format!("c-{}-{address}", index + 1)
}

/// The ID of the cell at `address` of a sheet the operation `page` adds.
fn excel_page_cell_id(page: &str, address: &str) -> String {
    format!("c-{page}-{address}")
}

/// The findings of an extraction, left out when they are the note alone.
const FINDINGS: &str = "findings";

/// The code of the finding every extraction has: the note on what it reads
/// and leaves out of its original.
const NOTE: &str = "R001";

/// The finding the stored findings stand for when left out: the note with
/// nothing added to the text of its format.
fn plain_note() -> Value {
    json!([{"code":NOTE,"level":"warning","message":""}])
}

/// The text the note of an extraction begins with, which the format of its
/// original fixes, or `None` for an extraction naming no original.
fn base_note(extraction: &Value) -> Option<&'static str> {
    let path = extraction[SOURCE]["path"].as_str()?;
    let format = Path::new(path).extension()?.to_str()?.to_lowercase();
    Some(crate::document_source::base_note(&format))
}

/// The findings as stored: the note without the text its format begins with
/// ([`base_note`]), and none at all when that leaves [`plain_note`].
fn stored_findings(extraction: &Value) -> Result<Option<Value>> {
    let Some(findings) = extraction.get(FINDINGS) else {
        return Ok(None);
    };
    let mut findings = findings.clone();
    if let Some(base) = base_note(extraction) {
        for finding in findings
            .as_array_mut()
            .context("extraction findings must be a list")?
            .iter_mut()
            .filter(|finding| finding["code"] == NOTE)
        {
            let message = data::string(&finding["message"])?;
            let added = message
                .strip_prefix(base)
                .context("the note of the extraction does not begin with the note of its format")?;
            finding["message"] = json!(added);
        }
    }
    Ok((findings != plain_note()).then_some(findings))
}

/// Puts back the findings [`stored_findings`] leaves out of the extraction
/// read, whose original it names.
fn expand_findings(extraction: &mut Value) -> Result<()> {
    if extraction.get(FINDINGS).is_none() {
        extraction[FINDINGS] = plain_note();
    }
    let base = base_note(extraction);
    for finding in extraction[FINDINGS]
        .as_array_mut()
        .context("extraction findings must be a list")?
        .iter_mut()
        .filter(|finding| finding["code"] == NOTE)
    {
        let base = base.context("the extraction names no original for its note")?;
        let added = data::string(&finding["message"])?;
        finding["message"] = json!(format!("{base}{added}"));
    }
    Ok(())
}

/// The print settings of an extraction, each Open XML element with its part
/// and its name (`component`), the parts in order of their names.
const PRINT_SETTINGS: &str = "print_settings";

/// The name of the element the Open XML fragment `xml` begins with, without
/// its prefix: the `component` of a print setting.
fn element_name(xml: &str) -> Option<&str> {
    let name = xml.strip_prefix('<')?;
    let name = &name[..name.find([' ', '/', '>']).unwrap_or(name.len())];
    let name = name.rsplit_once(':').map_or(name, |(_, local)| local);
    (!name.is_empty()).then_some(name)
}

/// The print `settings` as stored: the parts that have the same elements in
/// the same order as one group of their names (`parts`) and the XML of those
/// elements (`xml`), the groups in order of their first part.
fn stored_print_settings(settings: &Value) -> Result<Value> {
    let settings = array(settings)?;
    // Each part, in order, with the XML of its elements.
    let mut parts: Vec<(&Value, Vec<&Value>)> = vec![];
    for setting in settings {
        let (part, xml) = (&setting["part"], &setting["xml"]);
        match parts.last_mut() {
            Some((last, elements)) if *last == part => elements.push(xml),
            _ => parts.push((part, vec![xml])),
        }
    }
    let mut groups: Vec<(Vec<&Value>, Vec<&Value>)> = vec![];
    for (part, elements) in parts {
        match groups.iter_mut().find(|(_, other)| *other == elements) {
            Some((names, _)) => names.push(part),
            None => groups.push((vec![part], elements)),
        }
    }
    let stored = Value::Array(
        groups
            .into_iter()
            .map(|(parts, xml)| json!({"parts":parts,"xml":xml}))
            .collect(),
    );
    ensure!(
        expanded_print_settings(&stored)? == *settings,
        "print settings are not each part's elements together, the parts in order of their names, each setting named by its element"
    );
    Ok(stored)
}

/// The print settings [`stored_print_settings`] gives back: each part in
/// order of its name with its elements in the order stored.
fn expanded_print_settings(groups: &Value) -> Result<Vec<Value>> {
    let mut parts: Vec<(&str, &Value)> = vec![];
    for group in array(groups)? {
        for part in array(&group["parts"])? {
            parts.push((data::string(part)?, &group["xml"]));
        }
    }
    parts.sort_by_key(|(part, _)| *part);
    let mut settings = vec![];
    for (part, elements) in parts {
        for xml in array(elements)? {
            let xml = data::string(xml)?;
            let component = element_name(xml)
                .with_context(|| format!("a print setting of {part} is not an element"))?;
            settings.push(json!({"part":part,"component":component,"xml":xml}));
        }
    }
    Ok(settings)
}

/// The members every drawing has, left out with these values: what a
/// drawing without a macro, control, name, description, text, group,
/// transform, geometry, connection or image has.
fn drawing_defaults() -> [(&'static str, Value); 11] {
    [
        ("macro", Value::Null),
        ("control", Value::Null),
        ("name", json!("")),
        ("description", json!("")),
        ("text", json!("")),
        ("group", Value::Null),
        ("transform", Value::Null),
        ("geometry", Value::Null),
        ("connections", json!([])),
        ("image", Value::Null),
        ("linked_image", Value::Null),
    ]
}

/// The part a drawing ID `<part>#<id>` names.
fn drawing_part(id: &str) -> Option<&str> {
    id.rsplit_once('#').map(|(part, _)| part)
}

/// A drawing as stored: without the members [`drawing_defaults`] gives and
/// the part its ID names.
fn stored_drawing(drawing: &mut Map<String, Value>) {
    for (key, default) in drawing_defaults() {
        if drawing.get(key) == Some(&default) {
            drawing.remove(key);
        }
    }
    let derived = drawing
        .get("id")
        .and_then(Value::as_str)
        .and_then(drawing_part)
        .map(str::to_owned);
    if derived.is_some() && drawing.get("part").and_then(Value::as_str) == derived.as_deref() {
        drawing.remove("part");
    }
}

/// Puts back what [`stored_drawing`] leaves out of a drawing.
fn expand_drawing(drawing: &mut Map<String, Value>) -> Result<()> {
    for (key, default) in drawing_defaults() {
        drawing.entry(key).or_insert(default);
    }
    if !drawing.contains_key("part") {
        let id = drawing
            .get("id")
            .and_then(Value::as_str)
            .context("drawing ID missing")?;
        let part = drawing_part(id).with_context(|| format!("drawing {id} names no part"))?;
        drawing.insert("part".into(), json!(part));
    }
    Ok(())
}

/// The lists every sheet of an Excel extraction has, left out when empty.
const SHEET_LISTS: [&str; 9] = [
    "hidden_rows",
    "hidden_columns",
    "drawings",
    "tables",
    "comments",
    "links",
    "validations",
    "conditional_formats",
    "computed",
];

/// Whether the extraction with `fields` was read from an Excel workbook,
/// whose sheets have every list of [`SHEET_LISTS`].
fn excel(fields: &Value) -> bool {
    fields["parser"]
        .as_str()
        .is_some_and(|parser| parser.contains(";cells/"))
}

/// The kind of the place of a field of a delimited file.
const FIELD: &str = "field";

/// The record and column the address of a field of a delimited file gives:
/// its row and the number of its column.
fn field_place(address: &str) -> Option<(u64, u64)> {
    let (column, row) = crate::excel::coordinate(address).ok()?;
    Some((u64::from(row), u64::from(column)))
}

/// The members of a place besides its bytes and lines, in the order they
/// are written out.
const PLACE_MEMBERS: [&str; 5] = ["kind", "headings", "columns", "record", "column"];

/// The place of the cell at `address` in a text original as it is stored: a
/// list of its first and last byte and its first line, then its last line
/// when that is another, then an object of what the cell does not give: its
/// `kind` when it is not the one most cells of its sheet have (`defaults`), the
/// indexes `lists` of its `headings` and `columns` in the lists of its sheet
/// ([`PlaceLists`]) when it has any, and its `record` and `column` when it
/// is not a field of a delimited file whose address gives them. A text
/// document has a place for each cell, and written out with its members
/// named it was half of what a delimited file stored. A place that
/// [`expand_position`] would not give back is refused.
fn stored_position(
    position: &Value,
    address: &str,
    defaults: &Defaults,
    lists: [u32; 2],
) -> Result<Value> {
    let kind = defaults.kind.as_deref();
    let members = position
        .as_object()
        .context("cell position must be an object")?;
    let number = |key: &str| {
        members
            .get(key)
            .filter(|value| value.is_u64())
            .cloned()
            .with_context(|| format!("cell position {key} missing"))
    };
    let mut stored = vec![
        number("byte_start")?,
        number("byte_end")?,
        number("line_start")?,
    ];
    if members.get("line_end") != members.get("line_start") {
        stored.push(number("line_end")?);
    }
    let mut rest = Map::new();
    let own = members.get("kind").and_then(Value::as_str);
    if own != kind
        && let Some(own) = own
    {
        rest.insert("kind".into(), json!(own));
    }
    for ((key, _), index) in PLACE_LISTS.into_iter().zip(lists) {
        if let Some(list) = members.get(key)
            && !list.as_array().is_some_and(Vec::is_empty)
        {
            ensure!(
                index != NO_LIST,
                "the {key} of the place of cell {address} are in no list of its sheet"
            );
            rest.insert(key.into(), json!(index));
        }
    }
    let of = |key: &str| members.get(key).and_then(Value::as_u64);
    let given = own == Some(FIELD)
        && field_place(address).is_some_and(|(record, column)| {
            of("record") == Some(record) && of("column") == Some(column)
        });
    if !given {
        for key in ["record", "column"] {
            if let Some(value) = members.get(key) {
                rest.insert(key.into(), value.clone());
            }
        }
    }
    if !rest.is_empty() {
        stored.push(Value::Object(rest));
    }
    let stored = Value::Array(stored);
    ensure!(
        expand_position(stored.clone(), address, defaults)? == *position,
        "the place of cell {address} cannot be stored: it reads back as another"
    );
    Ok(stored)
}

/// The place [`stored_position`] stored as `position` for the cell at
/// `address` of a sheet with `defaults`: the kind most of its cells have,
/// and the lists its places name. A place given whole, as an object, is the
/// place.
fn expand_position(position: Value, address: &str, defaults: &Defaults) -> Result<Value> {
    let kind = defaults.kind.as_deref();
    let Value::Array(mut stored) = position else {
        ensure!(position.is_object(), "cell position must be a list");
        return Ok(position);
    };
    let rest = match stored.last() {
        Some(Value::Object(_)) => match stored.pop() {
            Some(Value::Object(rest)) => rest,
            _ => unreachable!("the last item is an object"),
        },
        _ => Map::new(),
    };
    ensure!(
        matches!(stored.len(), 3 | 4) && stored.iter().all(Value::is_u64),
        "the place of cell {address} must be its bytes and lines"
    );
    if let Some(key) = rest
        .keys()
        .find(|key| !PLACE_MEMBERS.contains(&key.as_str()))
    {
        bail!("unknown member {key} of the place of cell {address}");
    }
    let mut place = rest;
    if !place.contains_key("kind") {
        let kind = kind.with_context(|| format!("the place of cell {address} names no kind"))?;
        place.insert("kind".into(), json!(kind));
    }
    for ((key, _), lists) in PLACE_LISTS.into_iter().zip(&defaults.lists.lists) {
        let list = match place.get(key) {
            None => json!([]),
            Some(index) => index
                .as_u64()
                .and_then(|index| lists.get(usize::try_from(index).ok()?))
                .with_context(|| {
                    format!(
                        "the place of cell {address} names {key} {index}, which its sheet lists not"
                    )
                })?
                .clone(),
        };
        place.insert(key.into(), list);
    }
    if place["kind"] == FIELD
        && !place.contains_key("record")
        && !place.contains_key("column")
        && let Some((record, column)) = field_place(address)
    {
        place.insert("record".into(), json!(record));
        place.insert("column".into(), json!(column));
    }
    let mut numbers = stored.into_iter();
    for key in ["byte_start", "byte_end", "line_start"] {
        place.insert(key.into(), numbers.next().expect("three numbers"));
    }
    let line_end = numbers
        .next()
        .unwrap_or_else(|| place["line_start"].clone());
    place.insert("line_end".into(), line_end);
    Ok(Value::Object(place))
}

/// A cell as it is stored: without a null formula, the type its value and
/// formula give ([`CellKind::of`]), or the number format, ID, font and style
/// `defaults` give; with a null font or style when it has none of the one
/// `defaults` give, and its place as [`stored_position`] gives it.
fn stored_cell(cell: Cell<'_>, defaults: &Defaults) -> Result<Value> {
    let value = cell.value().to_json();
    let mut stored = json!({"address":cell.address()});
    if CellKind::of(cell.formula(), &value).ok() != Some(cell.kind()) {
        stored["type"] = json!(cell.kind().as_str());
    }
    stored["value"] = value;
    if let Some(formula) = cell.formula() {
        stored["formula"] = json!(formula);
    }
    if cell.number_format() != defaults.number_format() {
        stored["number_format"] = json!(cell.number_format());
    }
    let position = cell.position();
    if cell.id() != defaults.id(cell.address(), cell.index(), position.as_deref()) {
        stored["id"] = json!(cell.id());
    }
    for (key, index, default) in [
        ("font", cell.font(), defaults.font),
        ("style", cell.style(), defaults.style),
    ] {
        if index != default {
            stored[key] = json!(index);
        }
    }
    if let Some(position) = position {
        stored["position"] = stored_position(
            &position,
            cell.address(),
            defaults,
            defaults.lists.of_cell(cell.index()),
        )?;
    }
    Ok(stored)
}

/// A cell as [`write_reading`] writes it: as [`stored_cell`] gives it, with
/// the font and style it names written out in place of their indexes, and
/// its place in a text original written out whole.
fn reading_cell(sheet: &Sheet, cell: Cell<'_>, defaults: &Defaults) -> Result<Value> {
    let mut reading = stored_cell(cell, defaults)?;
    if let Some(position) = cell.position() {
        reading["position"] = position.into_owned();
    }
    for (key, table) in [("font", &sheet.fonts), ("style", &sheet.styles)] {
        if let Some(index) = reading.get(key).and_then(Value::as_u64) {
            reading[key] = lookup(table, Some(index as usize), key)?.clone();
        }
    }
    Ok(reading)
}

/// The font and style most of the cells of `sheet` have, none when most
/// have none: when as many have one as another, the earlier in its table.
fn most_used(sheet: &Sheet) -> (Option<usize>, Option<usize>) {
    let most = |of: &dyn Fn(Cell<'_>) -> Option<usize>| {
        let mut counts: HashMap<Option<usize>, usize> = HashMap::default();
        for c in sheet.cells.iter() {
            *counts.entry(of(c)).or_default() += 1;
        }
        counts
            .into_iter()
            .max_by_key(|&(index, count)| (count, std::cmp::Reverse(index)))
            .and_then(|(index, _)| index)
    };
    (most(&|c| c.font()), most(&|c| c.style()))
}

/// The kind of place most of the cells of `sheet` have in a text original,
/// none for a sheet whose cells have no place: when as many have one as
/// another, the first in order of their names.
fn most_used_kind(sheet: &Sheet) -> Option<std::sync::Arc<str>> {
    let mut counts: HashMap<&str, usize> = HashMap::default();
    for kind in sheet.cells.iter().filter_map(|cell| cell.position_kind()) {
        *counts.entry(kind).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by_key(|&(kind, count)| (count, std::cmp::Reverse(kind)))
        .map(|(kind, _)| kind.into())
}

/// The merges of a sheet, which the line encodings write on one line.
const MERGES: &str = "merges";

/// The members of the sheet `fields`, its merges on one line.
fn sheet_members(fields: &Value) -> Vec<(&str, data::Lazy<'_>)> {
    let mut members = data::Lazy::members(fields, &[MERGES]);
    if let Some(merges) = fields.get(MERGES) {
        members.push((MERGES, data::Lazy::Line(merges.clone())));
    }
    members
}

/// The extraction as it is stored: without its `document_id` and `source`,
/// empty assets or empty lists of an Excel sheet; with its findings as
/// [`stored_findings`] and its print settings as [`stored_print_settings`]
/// give them; each drawing as [`stored_drawing`] gives it, and each cell as
/// [`stored_cell`] gives it, in the rows of its sheet ([`rows`]), with what
/// its sheet's cells take when they name none ([`Defaults`]).
struct StoredForm {
    /// The members of the extraction besides its sheets.
    top: Map<String, Value>,
    /// The members of each sheet besides its cells, fonts, styles, the lists
    /// its places name, which its defaults hold, and its lists of [`LISTED`].
    sheets: Vec<Value>,
    defaults: Vec<Defaults>,
    /// The lists of [`LISTED`] stored of each sheet.
    lists: Vec<Vec<&'static str>>,
    /// The parts of the cells of each sheet, each of whole rows.
    rows: Vec<Vec<Range<usize>>>,
}

impl StoredForm {
    /// The rows of the cells `range` of the `index`th sheet of `extraction`.
    fn rows(
        &self,
        extraction: &Extraction,
        index: usize,
        range: Range<usize>,
    ) -> Result<Vec<Value>> {
        rows::of(
            extraction.sheets[index].cells.range(range.start, range.end),
            |c| stored_cell(c, &self.defaults[index]),
        )
    }

    /// The stored form of `extraction`, made a row at a time.
    fn lazy<'a>(&'a self, extraction: &'a Extraction) -> data::Lazy<'a> {
        use data::Lazy;
        let mut members: Vec<_> = self
            .top
            .iter()
            .map(|(key, value)| (key.as_str(), Lazy::Borrowed(value)))
            .collect();
        members.push((
            "sheets",
            Lazy::Items(Box::new(
                extraction.sheets.iter().zip(&self.sheets).enumerate().map(
                    move |(index, (sheet, fields))| {
                        let defaults = &self.defaults[index];
                        let mut members = sheet_members(fields);
                        members.push((
                            "cells",
                            Lazy::Items(Box::new(cell_lines(
                                self.rows[index].clone(),
                                move |range| {
                                    let rows = self.rows(extraction, index, range)?;
                                    Ok(rows.iter().map(rows::line).collect())
                                },
                            ))),
                        ));
                        members.push(("fonts", Lazy::Value(Value::Array(sheet.fonts.clone()))));
                        members.push(("styles", Lazy::Value(Value::Array(sheet.styles.clone()))));
                        members.extend(list_members(sheet, &self.lists[index], false));
                        for (list, (_, key)) in defaults.lists.lists.iter().zip(PLACE_LISTS) {
                            if !list.is_empty() {
                                members.push((
                                    key,
                                    Lazy::Items(Box::new(
                                        list.iter().map(|l| Ok(Lazy::Borrowed(l))),
                                    )),
                                ));
                            }
                        }
                        Ok(Lazy::Object(members))
                    },
                ),
            )),
        ));
        Lazy::Object(members)
    }

    /// Checks the stored form of `extraction` against its contract a part at
    /// a time: without sheets, then with one sheet holding the rows of about
    /// [`VIEW_PART`] of its cells, as no part of the contract relates the
    /// rows of a sheet.
    fn check(&self, extraction: &Extraction) -> Result<()> {
        let sheets: Vec<_> = extraction
            .sheets
            .iter()
            .zip(&self.sheets)
            .zip(&self.defaults)
            .map(|((sheet, fields), defaults)| {
                let mut copy = fields.clone();
                copy["fonts"] = Value::Array(sheet.fonts.clone());
                copy["styles"] = Value::Array(sheet.styles.clone());
                for (list, (_, key)) in defaults.lists.lists.iter().zip(PLACE_LISTS) {
                    if !list.is_empty() {
                        copy[key] = Value::Array(list.to_vec());
                    }
                }
                copy
            })
            .collect();
        check_parts(
            "extraction",
            Value::Object(self.top.clone()),
            extraction,
            sheets,
            &self.lists,
            &self.rows,
            |index, range| self.rows(extraction, index, range),
        )
    }

    /// The members of the reading form of `extraction` besides its sheets:
    /// those stored, with its document, its original, its findings in full
    /// and its assets.
    fn reading_top(&self, extraction: &Extraction) -> Value {
        let mut top = self.top.clone();
        for key in [DOCUMENT, SOURCE, FINDINGS, ASSETS] {
            if let Some(value) = extraction.fields.get(key) {
                top.insert(key.into(), value.clone());
            }
        }
        Value::Object(top)
    }

    /// The members of the `index`th sheet of the reading form besides its
    /// cells: those stored, with the font and style its cells naming none
    /// have written out in place of their indexes.
    fn reading_sheet(&self, extraction: &Extraction, index: usize) -> Result<Value> {
        let (sheet, defaults) = (&extraction.sheets[index], &self.defaults[index]);
        let mut fields = self.sheets[index].clone();
        // The reading form writes each place out whole, its kind with it.
        if let Some(fields) = fields.as_object_mut() {
            fields.remove(CELL_KIND);
        }
        for (key, table, default) in [
            (CELL_FONT, &sheet.fonts, defaults.font),
            (CELL_STYLE, &sheet.styles, defaults.style),
        ] {
            if default.is_some() {
                fields[key] = lookup(table, default, key)?.clone();
            }
        }
        Ok(fields)
    }

    /// The reading form of `extraction` from its members `top` and its
    /// sheets' `sheets`, made a cell at a time, the items of its lists of
    /// [`LISTED`] as [`list_members`] makes them as `whole` asks.
    fn reading<'a>(
        &'a self,
        extraction: &'a Extraction,
        top: &'a Value,
        sheets: &'a [Value],
        whole: bool,
    ) -> data::Lazy<'a> {
        use data::Lazy;
        let mut members = Lazy::members(top, &[]);
        members.push((
            "sheets",
            Lazy::Items(Box::new(
                extraction.sheets.iter().zip(sheets).enumerate().map(
                    move |(index, (sheet, fields))| {
                        let defaults = &self.defaults[index];
                        let mut members = sheet_members(fields);
                        members.push((
                            "cells",
                            Lazy::Items(Box::new(cell_lines(parts(&sheet.cells), move |range| {
                                sheet
                                    .cells
                                    .range(range.start, range.end)
                                    .map(|c| Ok(data::line(&reading_cell(sheet, c, defaults)?)))
                                    .collect()
                            }))),
                        ));
                        members.extend(list_members(sheet, &self.lists[index], whole));
                        Ok(Lazy::Object(members))
                    },
                ),
            )),
        ));
        Lazy::Object(members)
    }

    /// Checks the reading form of `extraction`, of `top` and `sheets`, against
    /// the extraction-view contract a part at a time, as [`StoredForm::check`]
    /// checks the stored form.
    fn check_reading(&self, extraction: &Extraction, top: &Value, sheets: &[Value]) -> Result<()> {
        let ranges: Vec<_> = extraction.sheets.iter().map(|s| parts(&s.cells)).collect();
        check_parts(
            "extraction-view",
            top.clone(),
            extraction,
            sheets.to_vec(),
            &self.lists,
            &ranges,
            |index, range| {
                let sheet = &extraction.sheets[index];
                sheet
                    .cells
                    .range(range.start, range.end)
                    .map(|c| reading_cell(sheet, c, &self.defaults[index]))
                    .collect()
            },
        )
    }
}

/// The members of the reading form of `extraction` besides the cells of its
/// sheets, and its stored form, which gives them.
fn reading_form(extraction: &Extraction) -> Result<(StoredForm, Value, Vec<Value>)> {
    let form = stored_form(extraction)?;
    let top = form.reading_top(extraction);
    let sheets = (0..extraction.sheets.len())
        .map(|index| form.reading_sheet(extraction, index))
        .collect::<Result<_>>()?;
    Ok((form, top, sheets))
}

/// Writes `extraction` to `out` for reading, as `documents extraction-read`
/// writes it (the extraction-view contract): as it is stored, with its
/// document, original, findings and assets, and each font and style written
/// out in place of its index, the ones most cells of a sheet have once for
/// the sheet (`cell_font`, `cell_style`). Checked a part at a time and made
/// as it is written.
pub fn write_reading(extraction: &Extraction, out: &Path) -> Result<()> {
    let (form, top, sheets) = reading_form(extraction)?;
    form.check_reading(extraction, &top, &sheets)?;
    data::write_lazy_lines(out, form.reading(extraction, &top, &sheets, false), LINES)
}

/// The reading form [`write_reading`] writes of `extraction`, as JSON.
pub fn reading(extraction: &Extraction) -> Result<Value> {
    let (form, top, sheets) = reading_form(extraction)?;
    form.reading(extraction, &top, &sheets, false).into_value()
}

/// The hash of the reading form of `extraction` without its members `skip`,
/// made a cell at a time.
pub fn reading_hash(extraction: &Extraction, skip: &[&str]) -> Result<String> {
    let (form, mut top, sheets) = reading_form(extraction)?;
    if let Some(top) = top.as_object_mut() {
        top.retain(|key, _| !skip.contains(&key.as_str()));
    }
    data::hash_encoded_lazy(form.reading(extraction, &top, &sheets, true))
}

/// The extraction its reading form `reading` gives back: each cell's font
/// and style in place, from its sheet when the cell names none, and each
/// formula's cached result, its value.
pub fn from_reading(mut reading: Value) -> Result<Extraction> {
    expand_members(&mut reading)?;
    let sheets = reading["sheets"]
        .as_array_mut()
        .context("extraction sheets missing")?;
    for sheet in sheets {
        let sheet = sheet.as_object_mut().context("sheet must be an object")?;
        let defaults = [
            ("font", sheet.remove(CELL_FONT)),
            ("style", sheet.remove(CELL_STYLE)),
        ];
        let cells = sheet
            .get_mut("cells")
            .and_then(Value::as_array_mut)
            .context("extraction cells missing")?;
        for cell in cells {
            let cell = cell.as_object_mut().context("cell must be an object")?;
            for (key, default) in &defaults {
                match cell.get(*key) {
                    Some(Value::Null) => {
                        cell.remove(*key);
                    }
                    Some(_) => {}
                    None => {
                        if let Some(default) = default {
                            cell.insert((*key).into(), default.clone());
                        }
                    }
                }
            }
            if cell.get("formula").is_some_and(Value::is_string) {
                let value = cell.get("value").cloned().unwrap_or(Value::Null);
                cell.insert("cached".into(), value);
            }
        }
    }
    Extraction::from_stored(reading)
}

/// The members [`StoredForm`] keeps of `extraction`.
fn stored_form(extraction: &Extraction) -> Result<StoredForm> {
    let fields = &extraction.fields;
    let excel = excel(fields);
    let mut form = Map::new();
    for (key, value) in fields.as_object().context("extraction must be an object")? {
        match key.as_str() {
            SOURCE | DOCUMENT => {}
            ASSETS if value.as_array().is_some_and(Vec::is_empty) => {}
            FINDINGS => {
                if let Some(findings) = stored_findings(fields)? {
                    form.insert(key.clone(), findings);
                }
            }
            PRINT_SETTINGS => {
                form.insert(key.clone(), stored_print_settings(value)?);
            }
            _ => {
                form.insert(key.clone(), value.clone());
            }
        }
    }
    let mut sheets = vec![];
    let mut defaults = vec![];
    let mut lists = vec![];
    for (index, sheet) in extraction.sheets.iter().enumerate() {
        lists.push(
            sheet
                .lists
                .iter()
                .filter(|(_, lines)| !(excel && lines.is_empty()))
                .map(|(key, _)| key)
                .collect(),
        );
        let mut stored = sheet.fields.clone();
        let members = stored.as_object_mut().context("sheet must be an object")?;
        let (font, style) = most_used(sheet);
        for (key, default) in [(CELL_FONT, font), (CELL_STYLE, style)] {
            if let Some(default) = default {
                members.insert(key.into(), json!(default));
            }
        }
        let kind = most_used_kind(sheet);
        if let Some(kind) = &kind {
            members.insert(CELL_KIND.into(), json!(&**kind));
        }
        // Held once, by the defaults, which the stored form writes them from.
        let lists = PlaceLists::of(sheet);
        defaults.push(Defaults {
            font,
            style,
            kind,
            lists,
            ..Defaults::of(fields, index)
        });
        if excel {
            members.retain(|key, value| {
                !(SHEET_LISTS.contains(&key.as_str())
                    && value.as_array().is_some_and(Vec::is_empty))
            });
        }
        if let Some(drawings) = members.get_mut("drawings").and_then(Value::as_array_mut) {
            for drawing in drawings {
                stored_drawing(
                    drawing
                        .as_object_mut()
                        .context("drawing must be an object")?,
                );
            }
        }
        sheets.push(stored);
    }
    let rows = extraction
        .sheets
        .iter()
        .map(|sheet| rows::parts(sheet.cells.iter(), VIEW_PART))
        .collect::<Result<_>>()?;
    Ok(StoredForm {
        top: form,
        sheets,
        defaults,
        lists,
        rows,
    })
}

/// Puts back in place what [`stored_form`] leaves out but the document, the
/// original and what it leaves out of each cell, which [`Defaults`] and
/// [`CellKind::of`] give back: the empty assets and lists, the findings and print settings,
/// and what it leaves out of each drawing. The original, which the note of
/// the findings depends on, is in place already.
fn expand(extraction: &mut Value) -> Result<()> {
    expand_findings(extraction)?;
    expand_members(extraction)
}

/// Puts back what [`expand`] puts back but the findings, which the reading
/// form keeps in full.
fn expand_members(extraction: &mut Value) -> Result<()> {
    if extraction.get(ASSETS).is_none() {
        extraction[ASSETS] = json!([]);
    }
    if let Some(settings) = extraction.get(PRINT_SETTINGS) {
        extraction[PRINT_SETTINGS] = Value::Array(expanded_print_settings(settings)?);
    }
    let excel = excel(extraction);
    let Some(sheets) = extraction["sheets"].as_array_mut() else {
        return Ok(());
    };
    for sheet in sheets {
        if excel {
            for list in SHEET_LISTS {
                if sheet.get(list).is_none() {
                    sheet[list] = json!([]);
                }
            }
        }
        if let Some(drawings) = sheet.get_mut("drawings").and_then(Value::as_array_mut) {
            for drawing in drawings {
                expand_drawing(
                    drawing
                        .as_object_mut()
                        .context("drawing must be an object")?,
                )?;
            }
        }
    }
    Ok(())
}

/// Validates `extraction` and returns the bytes stored for it.
pub fn stored(extraction: &Extraction) -> Result<Vec<u8>> {
    ensure!(
        extraction.fields.get(SOURCE).is_some(),
        "extraction source missing"
    );
    // Encoded a row at a time: the stored form of every cell of a large
    // sheet held several times the memory of the extraction.
    let form = stored_form(extraction)?;
    form.check(extraction)?;
    data::encoded_lazy_lines(form.lazy(extraction), LINES)
}

/// Validates `extraction` and writes the bytes stored for it to `path`,
/// returning their hash: [`stored`] written as it is encoded.
pub fn write_stored(extraction: &Extraction, path: &Path) -> Result<String> {
    ensure!(
        extraction.fields.get(SOURCE).is_some(),
        "extraction source missing"
    );
    let form = stored_form(extraction)?;
    form.check(extraction)?;
    data::write_hashed_lazy_lines(path, form.lazy(extraction), LINES)
}

/// Puts the stored extraction just written at `staged`, whose bytes hash to
/// `key`, in `store` under that key, and returns its file there. A file
/// already holding those bytes is kept as it is, with its time of change: the
/// documents sharing it are not read as changed.
pub fn share(staged: &Path, store: &Path, key: &str) -> Result<PathBuf> {
    let path = file_in(store, key)?;
    if path.is_file() && data::hash_file(&path, false)? == key {
        std::fs::remove_file(staged)?;
    } else {
        std::fs::create_dir_all(store)?;
        // Another original of the same content, imported beside this one, may
        // have put the same bytes there since.
        if let Err(error) = data::move_path(staged, &path, "store the extraction") {
            if !path.is_file() || data::hash_file(&path, false)? != key {
                return Err(error);
            }
            std::fs::remove_file(staged)?;
        }
    }
    Ok(path)
}

/// Removes from `store` every file but those of `kept`, the keys the
/// documents and proposals of the project record, and the store itself
/// when it holds none. Returns how many files it removed.
pub fn sweep(store: &Path, kept: &std::collections::BTreeSet<String>) -> Result<usize> {
    if !store.is_dir() {
        return Ok(0);
    }
    let mut removed = 0;
    for entry in std::fs::read_dir(store)? {
        let entry = entry?;
        let name = entry.file_name();
        let key = name.to_string_lossy();
        if key
            .strip_suffix(".json")
            .is_some_and(|key| kept.contains(key))
        {
            continue;
        }
        if entry.file_type()?.is_file() {
            std::fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    if let Some(project) = store.parent() {
        data::remove_empty_directories(store, project);
    }
    Ok(removed)
}

/// The hash of the bytes stored for `extraction`: the key a document records.
pub fn hash(extraction: &Extraction) -> Result<String> {
    let form = stored_form(extraction)?;
    data::hash_encoded_lazy_lines(form.lazy(extraction), LINES)
}

/// The extraction a stored one read as JSON gives, with its document and
/// original in place.
fn expanded(mut extraction: Value) -> Result<Extraction> {
    expand(&mut extraction)?;
    for sheet in extraction["sheets"].as_array_mut().into_iter().flatten() {
        let rows = sheet["cells"].take();
        let Value::Array(rows) = rows else {
            bail!("extraction cells missing")
        };
        let mut cells = vec![];
        for row in rows {
            cells.extend(rows::cells(row)?);
        }
        sheet["cells"] = Value::Array(cells);
    }
    Extraction::from_stored(extraction)
}

/// The folder of a project folder (`.arp`) that holds the stored extractions,
/// each in a file named by the hash of its bytes. The documents and the
/// proposals whose `document.yml` records that hash share the file: originals
/// with the same content, such as copies in several folders, store their
/// extraction once.
pub const STORE: &str = "extractions";

/// The areas of a project folder whose folders hold documents: the adopted
/// ones, the proposals and those being made.
const AREAS: [&str; 3] = ["documents", "changes", "work"];

/// The folder of the stored extractions of the project the document folder
/// `dir` is in: [`STORE`] of the nearest `.arp` folder above it that holds
/// it in one of its areas. A folder of the original's path named `.arp` is
/// not such a folder.
pub fn store_of(dir: &Path) -> Result<PathBuf> {
    let mut below = None;
    for folder in dir.ancestors() {
        if folder.file_name() == Some(".arp".as_ref())
            && below.is_some_and(|area: &std::ffi::OsStr| AREAS.iter().any(|a| area == *a))
        {
            return Ok(folder.join(STORE));
        }
        below = folder.file_name();
    }
    bail!(
        "{} is not the folder of a document or of a proposal in a project (.arp/documents/<ID> or .arp/changes/<ID>)",
        dir.display()
    )
}

/// The ID of the document or of the proposal whose folder, `.arp/documents/<ID>`
/// or `.arp/changes/<ID>` of a project, `dir` is. It need not exist.
pub fn document_of(dir: &Path) -> Option<String> {
    let dir = std::path::absolute(dir).ok()?;
    let area = dir.ancestors().find(|folder| {
        ["documents", "changes"]
            .iter()
            .any(|area| folder.file_name() == Some(area.as_ref()))
            && folder.parent().and_then(Path::file_name) == Some(".arp".as_ref())
    })?;
    let id = dir.strip_prefix(area).ok()?.to_string_lossy();
    (!id.is_empty()).then(|| id.replace('\\', "/"))
}

/// The file of `store` holding the extraction whose stored bytes hash to
/// `key`.
pub fn file_in(store: &Path, key: &str) -> Result<PathBuf> {
    ensure!(
        key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "extraction key is not a SHA-256 hash: {key}"
    );
    Ok(store.join(format!("{key}.json")))
}

/// The `document.yml` of the document folder `dir`, the store of its project
/// and the file there of the extraction that record names by its hash,
/// whether or not it is there.
fn named(dir: &Path) -> Result<(PathBuf, PathBuf, Value)> {
    let record = dir.join("document.yml");
    if !record.is_file() && dir.file_name() == Some("extraction.json".as_ref()) {
        bail!(
            "{} names a file: an extraction is named by the folder of its document, {}",
            dir.display(),
            dir.parent().unwrap_or(dir).display()
        );
    }
    let meta = data::read(&record, Some("document")).with_context(|| match record.is_file() {
        true => format!("read {}", record.display()),
        false => format!(
            "{} holds no document.yml; import its original first with documents import <original> --adopt",
            dir.display()
        ),
    })?;
    let key = meta["extraction"]
        .as_str()
        .with_context(|| format!("{} names no extraction", record.display()))?;
    // A folder a command names from elsewhere is found from the root.
    let store = match store_of(dir) {
        Ok(store) => store,
        Err(error) => match data::canonicalize(dir) {
            Ok(whole) if whole != dir => store_of(&whole)?,
            _ => return Err(error),
        },
    };
    let path = file_in(&store, key)?;
    // Told apart from an extraction gone missing.
    ensure!(
        path.is_file() || !dir.join("extraction.json").is_file(),
        "{} keeps its extraction in its own folder, as an earlier build stored it; run {}",
        dir.display(),
        crate::suggested::suggest("upgrade", &[], "--apply")
    );
    Ok((path, store, meta))
}

/// The file of the stored extraction the document folder `dir` names, which
/// may be gone, and the hash it names it by.
pub fn named_by(dir: &Path) -> Result<(PathBuf, String)> {
    let (path, _, meta) = named(dir)?;
    Ok((path, meta["extraction"].as_str().unwrap_or_default().into()))
}

/// The file holding the stored extraction of the document folder `dir`,
/// which is there, and its `document.yml`.
fn located(dir: &Path) -> Result<(PathBuf, Value)> {
    let (path, store, meta) = named(dir)?;
    if !path.is_file() {
        return Err(gone(&path, &store, &meta));
    }
    Ok((path, meta))
}

/// Why the stored extraction at `path` of `store`, which the document `meta`
/// names, cannot be read, and what puts it back: the import of the original
/// it was made from, or making the document anew where the original changed.
fn gone(path: &Path, store: &Path, meta: &Value) -> anyhow::Error {
    let (id, source) = (
        meta["document_id"].as_str().unwrap_or_default(),
        meta["source"]["path"].as_str().unwrap_or_default(),
    );
    let same = store
        .ancestors()
        .nth(2)
        .and_then(|root| data::hash_file(&root.join(source), false).ok())
        .is_some_and(|hash| meta["source"]["sha256"] == hash);
    let import = |options| crate::suggested::suggest("documents import", &[source], options);
    let (how, next) = match same {
        true => (
            "which extracts the original again as it was",
            import("--adopt"),
        ),
        false => (
            "which makes the document anew from the original as it is now, without what was edited or reviewed",
            import("--force --adopt"),
        ),
    };
    data::Rejection(json!({"code":"extraction_missing","message":format!(
        "{} is missing, the stored extraction of {id}: put .arp/extractions back from Git or a copy, or run `{next}`, {how}",
        path.display()),
        "next_actions":[next]}))
    .into()
}

/// The file holding the stored extraction of the document folder `dir`.
pub fn file_of(dir: &Path) -> Result<PathBuf> {
    Ok(located(dir)?.0)
}

/// A picture of the original, as an extraction names it.
#[derive(serde::Deserialize)]
pub struct Picture {
    /// Its name.
    pub path: String,
    /// The hash of its bytes.
    pub sha256: String,
}

/// The pictures the stored extraction `reader` reads names, and nothing else
/// of it. The encoding writes the members of an extraction in the order of
/// their names: `assets` is the first where there is any, and reading ends
/// after it.
pub fn pictures(reader: impl std::io::Read) -> Result<Vec<Picture>> {
    struct First<'a>(&'a mut Option<Vec<Picture>>);
    impl<'de> serde::de::Visitor<'de> for First<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a stored extraction")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            *self.0 = Some(match map.next_key::<String>()?.as_deref() {
                Some("assets") => map.next_value()?,
                _ => vec![],
            });
            // What follows is not read: the reader takes this for an error,
            // which is passed over once the pictures are here.
            Ok(())
        }
    }
    let mut read = None;
    let ended = serde::Deserializer::deserialize_map(
        &mut serde_json::Deserializer::from_reader(reader),
        First(&mut read),
    );
    match read {
        Some(pictures) => Ok(pictures),
        None => Err(ended.err().map_or_else(
            || anyhow::anyhow!("the stored extraction is no object"),
            Into::into,
        )),
    }
}

fn read_stored_file(path: &Path) -> Result<String> {
    std::fs::read_to_string(path)
        .with_context(|| format!("read the stored extraction {}", path.display()))
}

/// Reads and validates the stored extraction of the document folder `dir`,
/// with the document and the original its `document.yml` records.
pub fn read(dir: &Path) -> Result<Extraction> {
    let (path, meta) = located(dir)?;
    let mut extraction = read_text(&path, &read_stored_file(&path)?)?;
    attach(&mut extraction, &meta);
    expanded(extraction)
}

/// [`read`] for the record of a document, whose hash is the key the document
/// records: it must be in the stored encoding of this version. Its cells are
/// made typed as they are read, as [`read_known_record`] makes them: read as
/// JSON first, a large extraction took several times their memory. Its
/// contract is checked a part at a time on the stored form they give, and its
/// bytes against that form as it is encoded.
pub fn read_record(dir: &Path) -> Result<Extraction> {
    let (path, meta) = located(dir)?;
    let text = read_stored_file(&path)?;
    let extraction = typed_record(&path, &text, &meta)?;
    let form = stored_form(&extraction)?;
    form.check(&extraction)?;
    ensure!(
        data::is_encoded_lazy_lines(form.lazy(&extraction), LINES, text.as_bytes())?,
        "{} is not stored one row of cells per line, the format of this version; re-import the original with documents import --force",
        path.display()
    );
    Ok(extraction)
}

/// [`read_record`] for a stored extraction whose bytes an inspection of this
/// program found valid: its contract and form are not checked again, and its
/// cells are made typed as they are read rather than read as JSON first,
/// which took several times the memory of the typed cells.
pub fn read_known_record(dir: &Path) -> Result<Extraction> {
    let (path, meta) = located(dir)?;
    typed_record(&path, &read_stored_file(&path)?, &meta)
}

/// For a test: the folder of a document of a project in `root` whose stored
/// extraction is `bytes`, kept among the extractions of that project, and
/// whose `document.yml` records the `document_id` and `source` of `meta`.
#[cfg(test)]
pub(crate) fn document_folder(root: &Path, bytes: &[u8], meta: &Value) -> PathBuf {
    let key = data::hash(bytes);
    let store = root.join(".arp").join(STORE);
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(file_in(&store, &key).unwrap(), bytes).unwrap();
    let dir = root
        .join(".arp/documents")
        .join(meta["document_id"].as_str().unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    data::write(
        &dir.join("document.yml"),
        &json!({"schema_version":"1","document_id":meta["document_id"],"source":meta["source"],"extraction":key}),
    )
    .unwrap();
    dir
}

/// What a sheet stored before font tables lacks, as a message of [`known`].
const FONTS_IN_CELLS: &str = "keeps fonts in every cell, the format before font tables; re-import the original with documents import --force";

/// The stored extraction `text` of the record at `path`, its cells typed as
/// they are read, with its document and original in place.
fn typed_record(path: &Path, text: &str, meta: &Value) -> Result<Extraction> {
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let (mut fields, mut sheets) =
        serde::Deserializer::deserialize_map(&mut deserializer, known::Stored).map_err(
            |error| {
                if error.to_string().starts_with(FONTS_IN_CELLS) {
                    anyhow::anyhow!("{} {FONTS_IN_CELLS}", path.display())
                } else {
                    error.into()
                }
            },
        )?;
    deserializer.end()?;
    ensure_current(path, &fields["schema_version"])?;
    ensure!(
        fields.get(SOURCE).is_none() && fields.get(DOCUMENT).is_none(),
        "{} records its document or original, which document.yml records in this version; re-import the original with documents import --force",
        path.display()
    );
    // Expanded as a stored extraction read as JSON is, with its sheets
    // without their cells.
    fields["sheets"] = Value::Array(
        sheets
            .iter_mut()
            .map(|sheet| std::mem::take(&mut sheet.fields))
            .collect(),
    );
    attach(&mut fields, meta);
    expand(&mut fields)?;
    let Some(Value::Array(members)) = fields
        .as_object_mut()
        .context("extraction must be an object")?
        .remove("sheets")
    else {
        bail!("extraction sheets missing")
    };
    for (sheet, members) in sheets.iter_mut().zip(members) {
        sheet.fields = members;
        // The empty lists of an Excel sheet, which its record leaves out.
        sheet.lists.take_more(&mut sheet.fields);
    }
    Ok(Extraction { fields, sheets })
}

/// Reads a stored extraction, whose fonts and styles are in tables, with
/// its cells typed as each is read (see [`read_known_record`]).
mod known {
    use super::*;
    use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};

    /// The members of the extraction besides its sheets, and its sheets.
    pub(super) struct Stored;

    impl<'de> Visitor<'de> for Stored {
        type Value = (Value, Vec<Sheet>);
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a stored extraction")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut fields = Map::new();
            let mut sheets = None;
            while let Some(key) = access.next_key::<String>()? {
                if key == "sheets" {
                    // Stored in order of their names, the members read by
                    // now name the version and the parser, which the cells
                    // take what they leave out from. The sheets of another
                    // version are passed over: its version, not its form,
                    // refuses it ([`ensure_current`]).
                    if fields.get("schema_version") != Some(&json!(SCHEMA_VERSION)) {
                        access.next_value::<de::IgnoredAny>()?;
                        sheets = Some(vec![]);
                        continue;
                    }
                    let fields = Value::Object(fields.clone());
                    sheets = Some(access.next_value_seed(Sheets(&fields))?);
                } else {
                    fields.insert(key, access.next_value()?);
                }
            }
            let sheets = sheets.ok_or_else(|| de::Error::custom("extraction sheets missing"))?;
            Ok((Value::Object(fields), sheets))
        }
    }

    /// The sheets of the extraction whose members besides them are `.0`.
    struct Sheets<'a>(&'a Value);

    impl<'de> DeserializeSeed<'de> for Sheets<'_> {
        type Value = Vec<Sheet>;
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_seq(self)
        }
    }

    impl<'de> Visitor<'de> for Sheets<'_> {
        type Value = Vec<Sheet>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("the sheets of a stored extraction")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut sheets = vec![];
            while let Some(sheet) =
                access.next_element_seed(SheetSeed(Defaults::of(self.0, sheets.len())))?
            {
                sheets.push(sheet);
            }
            Ok(sheets)
        }
    }

    /// A sheet whose cells take what they leave out from `.0`.
    struct SheetSeed(Defaults);

    impl<'de> DeserializeSeed<'de> for SheetSeed {
        type Value = Sheet;
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_map(self)
        }
    }

    impl<'de> Visitor<'de> for SheetSeed {
        type Value = Sheet;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a sheet of a stored extraction")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut fields = Map::new();
            let mut cells = None;
            let mut lists = Lists::default();
            while let Some(key) = access.next_key::<String>()? {
                if let Some(listed) = LISTED.into_iter().find(|listed| *listed == key) {
                    lists.set(listed, Some(access.next_value_seed(ListLines)?));
                } else if key == "cells" {
                    // Stored in order of their names, the members naming the
                    // font and style its cells take are read by now.
                    let defaults = self
                        .0
                        .clone()
                        .with_formats(&mut fields)
                        .map_err(de::Error::custom)?;
                    cells = Some(access.next_value_seed(Cells(defaults))?);
                } else {
                    fields.insert(key, access.next_value()?);
                }
            }
            let cells = cells.ok_or_else(|| de::Error::custom("extraction cells missing"))?;
            if !fields.contains_key("fonts") {
                return Err(de::Error::custom(FONTS_IN_CELLS));
            }
            let mut list = |key: &str| match fields.remove(key) {
                Some(Value::Array(list)) => Ok(list),
                _ => Err(de::Error::custom(format!("sheet {key} must be a list"))),
            };
            let (fonts, styles) = (list("fonts")?, list("styles")?);
            Ok(Sheet {
                fields: Value::Object(fields),
                cells,
                fonts,
                styles,
                lists,
            })
        }
    }

    /// A list of [`LISTED`], each item held as the line it is written on as
    /// it is read.
    struct ListLines;

    impl<'de> DeserializeSeed<'de> for ListLines {
        type Value = Lines;
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_seq(self)
        }
    }

    impl<'de> Visitor<'de> for ListLines {
        type Value = Lines;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of a sheet")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut lines = Lines::default();
            while let Some(item) = access.next_element::<Value>()? {
                lines.push(&item);
            }
            Ok(lines.finished())
        }
    }

    /// The cells of a sheet, which take what they leave out from `.0`.
    struct Cells(Defaults);

    impl<'de> DeserializeSeed<'de> for Cells {
        type Value = super::Cells;
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_seq(self)
        }
    }

    impl<'de> Visitor<'de> for Cells {
        type Value = super::Cells;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("the cells of a sheet")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            // A stored sheet keeps its fonts and styles in its tables.
            let (mut fonts, mut styles) = (Table::default(), Table::default());
            let mut built = CellsBuilder::default();
            let failed = |error: anyhow::Error| de::Error::custom(format!("{error:#}"));
            while let Some(row) = access.next_element::<Value>()? {
                for cell in rows::cells(row).map_err(failed)? {
                    typed_cell(cell, &self.0, true, &mut built, &mut fonts, &mut styles)
                        .map_err(failed)?;
                }
            }
            Ok(built.finish())
        }
    }
}

/// [`read`] for the `text` of a stored extraction and the `document.yml`
/// (`meta`) it was stored with, such as an earlier version of both.
pub fn parse(text: &str, meta: &Value) -> Result<Extraction> {
    let mut extraction = read_text(Path::new("extraction.json"), text)?;
    attach(&mut extraction, meta);
    expanded(extraction)
}

/// Puts in place the document and the original that `meta`, a
/// `document.yml`, records.
fn attach(extraction: &mut Value, meta: &Value) {
    extraction[DOCUMENT] = meta[DOCUMENT].clone();
    extraction[SOURCE] = meta[SOURCE].clone();
}

/// The version of the stored extraction this program writes and reads.
pub(crate) const SCHEMA_VERSION: &str = "8";

/// Refuses an extraction another version of ARP4 stored before anything is
/// read of its form: it is made anew from its original, never read in a
/// former form.
fn ensure_current(path: &Path, version: &Value) -> Result<()> {
    ensure!(
        version.as_str() == Some(SCHEMA_VERSION),
        "{} is stored as extraction schema {}, not {SCHEMA_VERSION}, the schema of this version; re-import the original with documents import --force",
        path.display(),
        version.as_str().unwrap_or("(none)")
    );
    Ok(())
}

fn read_text(path: &Path, text: &str) -> Result<Value> {
    let extraction = data::parse(text, true)?;
    ensure_current(path, &extraction["schema_version"])?;
    ensure!(
        extraction.get(SOURCE).is_none() && extraction.get(DOCUMENT).is_none(),
        "{} records its document or original, which document.yml records in this version; re-import the original with documents import --force",
        path.display()
    );
    ensure!(
        extraction["sheets"]
            .as_array()
            .is_none_or(|sheets| sheets.iter().all(|sheet| sheet.get("fonts").is_some())),
        "{} keeps fonts in every cell, the format before font tables; re-import the original with documents import --force",
        path.display()
    );
    data::validate("extraction", &extraction)?;
    Ok(extraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_of_a_sheet_are_valid_empty_and_unrelated_to_its_cells() {
        // What checked_besides_cells relies on: emptied once checked, the
        // lists of a sheet leave the check of its later cells as it was.
        for contract in ["extraction", "extraction-view"] {
            let schema = crate::schema(contract).unwrap();
            let sheet = &schema["properties"]["sheets"]["items"];
            for key in sheet.as_object().unwrap().keys() {
                assert!(
                    [
                        "type",
                        "description",
                        "required",
                        "properties",
                        "additionalProperties"
                    ]
                    .contains(&key.as_str()),
                    "{contract}: a sheet's {key} may relate its members"
                );
            }
            // The sheets alone, of a sheet holding what it must.
            let mut whole = schema.clone();
            whole["required"] = json!([]);
            whole["properties"] = json!({"sheets":schema["properties"]["sheets"]});
            let mut base = json!({"name":"s","part":"p","state":"visible"});
            for key in sheet["required"].as_array().unwrap() {
                let key = key.as_str().unwrap();
                if base.get(key).is_none() {
                    base[key] = json!([]);
                }
            }
            assert!(
                jsonschema::is_valid(&whole, &json!({"sheets":[base]})),
                "{contract}"
            );
            for (name, member) in sheet["properties"].as_object().unwrap() {
                if member["type"] == "array" || member.get("items").is_some() {
                    let mut part = base.clone();
                    part[name] = json!([]);
                    assert!(
                        jsonschema::is_valid(&whole, &json!({"sheets":[part]})),
                        "{contract}: an empty {name} is not valid"
                    );
                }
            }
        }
    }

    #[test]
    fn print_settings_are_stored_once_for_the_parts_that_have_the_same() {
        let setting = |part: &str, xml: &str| json!({"part":part,"component":element_name(xml).unwrap(),"xml":xml});
        let (margins, setup) = (
            r#"<pageMargins left="0.7"/>"#,
            r#"<pageSetup orientation="landscape"/>"#,
        );
        let settings = json!([
            setting(
                "word/document.xml",
                r#"<w:sectPr><w:pgSz w:w="11906"/></w:sectPr>"#
            ),
            setting("xl/worksheets/sheet1.xml", margins),
            setting("xl/worksheets/sheet1.xml", setup),
            setting("xl/worksheets/sheet10.xml", margins),
            setting("xl/worksheets/sheet2.xml", margins),
            setting("xl/worksheets/sheet2.xml", setup),
        ]);
        let stored = stored_print_settings(&settings).unwrap();
        assert_eq!(
            stored,
            json!([
                {"parts":["word/document.xml"],"xml":[r#"<w:sectPr><w:pgSz w:w="11906"/></w:sectPr>"#]},
                {"parts":["xl/worksheets/sheet1.xml","xl/worksheets/sheet2.xml"],"xml":[margins,setup]},
                {"parts":["xl/worksheets/sheet10.xml"],"xml":[margins]},
            ])
        );
        assert_eq!(
            expanded_print_settings(&stored).unwrap(),
            array(&settings).unwrap()[..]
        );
        assert_eq!(settings[0]["component"], "sectPr");
        // Settings that the parts in order of their names cannot give back,
        // or named otherwise than by their element, are refused.
        let unordered = json!([setting("b.xml", margins), setting("a.xml", margins)]);
        assert!(stored_print_settings(&unordered).is_err());
        let renamed = json!([{"part":"a.xml","component":"margins","xml":margins}]);
        assert!(stored_print_settings(&renamed).is_err());
    }

    /// The stored bytes of `extraction`, after checking that every way of
    /// reading them back gives it.
    fn stored_and_read_back(extraction: &Extraction) -> String {
        let bytes = stored(extraction).unwrap();
        assert_eq!(hash(extraction).unwrap(), data::hash(&bytes));
        let dir = tempfile::tempdir().unwrap();
        let path = document_folder(
            dir.path(),
            &bytes,
            &json!({"document_id":extraction["document_id"],"source":extraction["source"]}),
        );
        assert_eq!(&read_record(&path).unwrap(), extraction);
        assert_eq!(&read_known_record(&path).unwrap(), extraction);
        assert_eq!(&read(&path).unwrap(), extraction);
        // The reading form is checked as it is written, and gives the
        // extraction back.
        let out = dir.path().join("reading.json");
        write_reading(extraction, &out).unwrap();
        let written = data::read(&out, Some("extraction-view")).unwrap();
        assert_eq!(written, reading(extraction).unwrap());
        assert_eq!(&from_reading(written).unwrap(), extraction);
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn the_cells_of_a_large_sheet_are_written_in_order_and_each_part_is_checked() {
        // More cells than cell_lines writes at once, in more parts than
        // threads check them.
        let rows = LINES_AT_ONCE * VIEW_PART / 2 + 3;
        let csv: String = (0..rows).map(|row| format!("{row},x{row}\n")).collect();
        let sheet = crate::native_text::delimited(&csv, b',').unwrap().0;
        let source = json!({"path":"data.csv","sha256":"c".repeat(64)});
        let extraction = Extraction::from_value(json!({"schema_version":"8","document_id":"data.csv",
            "source":source,"parser":"arp4-rust/test;native-text/1",
            "findings":[{"level":"warning","code":"R001","message":crate::document_source::base_note("csv")}],
            "assets":[],"sheets":[sheet.to_value()]}))
        .unwrap();
        assert!(extraction.sheets[0].cells.len() > LINES_AT_ONCE * VIEW_PART);
        let text = stored_and_read_back(&extraction);
        let written: Vec<String> = text
            .lines()
            .filter(|line| line.contains("\"x"))
            .map(|line| {
                let row: Value = serde_json::from_str(line.trim().trim_end_matches(',')).unwrap();
                row["values"]["B"].as_str().unwrap().to_owned()
            })
            .collect();
        let expected: Vec<String> = (0..rows).map(|row| format!("x{row}")).collect();
        assert_eq!(written, expected);
        // A row the contract refuses in the last part is found, whichever
        // thread checks it.
        let form = stored_form(&extraction).unwrap();
        let mut fields = form.sheets[0].clone();
        fields["fonts"] = Value::Array(extraction.sheets[0].fonts.clone());
        fields["styles"] = Value::Array(extraction.sheets[0].styles.clone());
        let last = json!(format!("x{}", rows - 1));
        let error = check_parts(
            "extraction",
            Value::Object(form.top.clone()),
            &extraction,
            vec![fields],
            &form.lists,
            &form.rows,
            |index, range| {
                let mut rows = form.rows(&extraction, index, range)?;
                for row in &mut rows {
                    if row["values"]["B"] == last {
                        row["unknown"] = json!(1);
                    }
                }
                Ok(rows)
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("unknown"), "{error}");
    }

    #[test]
    fn the_links_of_a_sheet_are_held_as_lines_and_each_part_is_checked() {
        let sheet = crate::native_text::delimited("1,x\n", b',').unwrap().0;
        let source = json!({"path":"data.csv","sha256":"c".repeat(64)});
        let mut extraction = Extraction::from_value(json!({"schema_version":"8","document_id":"data.csv",
            "source":source,"parser":"arp4-rust/test;native-text/1",
            "findings":[{"level":"warning","code":"R001","message":crate::document_source::base_note("csv")}],
            "assets":[],"sheets":[sheet.to_value()]}))
        .unwrap();
        // More links than one part holds, and anchors kept though empty, as
        // only an Excel sheet leaves its empty lists out.
        let links: Vec<Value> = (0..2 * VIEW_PART + 1)
            .map(|at| json!({"range":"A1","url":format!("https://example.com/{at}"),"text":"リンク"}))
            .collect();
        extraction.sheets[0]
            .lists
            .set("links", Some(Lines::of(&links)));
        extraction.sheets[0]
            .lists
            .set("anchors", Some(Lines::default()));
        let text = stored_and_read_back(&extraction);
        assert!(text.contains("\"anchors\": []"), "{text:.300}");
        let last = format!(
            r#"{{"range": "A1", "text": "リンク", "url": "https://example.com/{}"}}"#,
            2 * VIEW_PART
        );
        assert!(text.contains(&last), "{last}");
        assert_eq!(
            extraction.sheets[0].items("links").collect::<Vec<_>>(),
            links
        );
        let view = sheet_view(&extraction.sheets[0]).unwrap();
        assert_eq!(view["links"], Value::Array(links.clone()));
        // A link the contract refuses in the last part is found.
        let mut refused = links;
        refused[2 * VIEW_PART]["unknown"] = json!(1);
        extraction.sheets[0]
            .lists
            .set("links", Some(Lines::of(&refused)));
        let error = stored(&extraction).unwrap_err();
        assert!(format!("{error:#}").contains("unknown"), "{error:#}");
    }

    /// A cell given as JSON with its cached result, as an original gives it.
    fn cell(
        id: &str,
        address: &str,
        kind: &str,
        value: Value,
        formula: Value,
        format: &str,
    ) -> Value {
        json!({"id":id,"address":address,"type":kind,"value":value,"cached":if formula.is_null(){Value::Null}else{value.clone()},"formula":formula,"number_format":format})
    }

    #[test]
    fn stored_cells_leave_out_what_reading_puts_back() {
        let source = json!({"path":"book.xlsx","sha256":"a".repeat(64)});
        let note = format!("{}added", crate::document_source::base_note("xlsx"));
        let setting = |part: &str, xml: &str| json!({"part":part,"component":element_name(xml).unwrap(),"xml":xml});
        let drawing = json!({"id":"xl/drawings/drawing1.xml#2","part":"xl/drawings/drawing1.xml","kind":"shape",
            "macro":null,"control":null,"name":"","description":"","text":"","anchor":{"kind":"twoCellAnchor"},
            "group":null,"transform":null,"geometry":"rect","connections":[],"image":null,"linked_image":null});
        let extraction = json!({"schema_version":"8","document_id":"book.xlsx","source":source,"parser":"arp4-rust/test;cells/1",
            "findings":[{"level":"warning","code":"R001","message":note}],"assets":[],
            "print_settings":[setting("xl/worksheets/sheet1.xml","<a/>"),setting("xl/worksheets/sheet1.xml","<b/>"),
                setting("xl/worksheets/sheet2.xml","<a/>"),setting("xl/worksheets/sheet2.xml","<b/>")],
            "sheets":[
                {"name":"A","part":"xl/worksheets/sheet1.xml","state":"visible","merges":[],"drawings":[drawing],"cells":[cell("c-1-A1","A1","string",json!("x"),Value::Null,"General")]},
                {"name":"B","part":"xl/worksheets/sheet2.xml","state":"visible","merges":[],"cells":[
                    cell("c-2-B2","B2","formula",json!(3),json!("1+2"),"0.00"),
                    cell("text-2","A1","string",json!("y"),Value::Null,""),
                    cell("c-1-C3","C3","string",json!("z"),Value::Null,"General"),
                    cell("c-2-D4","D4","error",json!("#DIV/0!"),Value::Null,"General")]}]});
        let mut extraction = extraction;
        // A cell with a font, a style and a place in a text original.
        let mut placed = cell("text-5", "A2", "number", json!(4.5), Value::Null, "0.0");
        placed["font"] = json!({"latin":"Calibri","east_asian":"Calibri","size":11,"color":"auto"});
        placed["style"] = json!({"bold":true,"fill":0,"border":1,"strike":false});
        placed["position"] = json!({"kind":"paragraph","headings":["1. 概要"],"line_start":3,
            "line_end":3,"byte_start":10,"byte_end":20,"columns":[]});
        extraction["sheets"][1]["cells"]
            .as_array_mut()
            .unwrap()
            .push(placed);
        for sheet in extraction["sheets"].as_array_mut().unwrap() {
            for list in SHEET_LISTS {
                if sheet.get(list).is_none() {
                    sheet[list] = json!([]);
                }
            }
        }
        let extraction = Extraction::from_value(extraction).unwrap();
        let text = stored_and_read_back(&extraction);
        assert!(!text.contains("\"source\"") && !text.contains("General"));
        // An Excel cell keeps no ID its sheet and address give, and no type
        // its value or formula gives: an error keeps its type.
        assert!(!text.contains("c-1-A1") && !text.contains("c-2-B2"));
        assert!(text.contains("text-2") && text.contains("c-1-C3") && text.contains("1+2"));
        assert_eq!(text.matches("\"types\"").count(), 1);
        assert!(
            text.contains(r##"{"row": 4, "types": {"D": "error"}, "values": {"D": "#DIV/0!"}}"##)
        );
        // The note keeps only what the original adds to the text of its
        // format, the print settings of both sheets are stored once and a
        // drawing keeps no part or empty member.
        assert!(
            !text.contains(crate::document_source::base_note("xlsx")) && text.contains("added")
        );
        assert_eq!(text.matches("<a/>").count(), 1);
        assert!(!text.contains("\"component\""));
        assert!(!text.contains("\"xl/drawings/drawing1.xml\"") && !text.contains("linked_image"));
        // A font, a style and a print setting are each one line.
        assert!(text.contains(
            r#"{"color": "auto", "east_asian": "Calibri", "latin": "Calibri", "size": 11}"#
        ));
        assert!(text.contains(r#"{"parts": ["xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"], "xml": ["<a/>", "<b/>"]}"#));
    }

    #[test]
    fn stored_cells_of_other_originals_leave_out_the_ids_of_their_places() {
        let source = json!({"path":"spec.docx","sha256":"b".repeat(64)});
        let note = crate::document_source::base_note("docx");
        let extraction = json!({"schema_version":"8","document_id":"spec.docx","source":source,
            "parser":"arp4-rust/test;word-blocks/1","findings":[{"level":"warning","code":"R001","message":note}],"assets":[],
            "sheets":[
                {"name":"document","part":"word/document.xml","state":"visible","merges":[],"cells":[
                    cell("text-1","A1","string",json!("概要"),Value::Null,""),
                    cell("text-2","A2","string",json!("本文"),Value::Null,""),
                    cell("text-9","A3","string",json!("移した段落"),Value::Null,""),
                    cell("text-4","A4","number",json!(4),Value::Null,"General")]},
                {"name":"header-1","part":"word/header1.xml","state":"visible","merges":[],"cells":[
                    cell("text-1","A1","string",json!("見出し"),Value::Null,"")]}]});
        let extraction = Extraction::from_value(extraction).unwrap();
        let text = stored_and_read_back(&extraction);
        // The nth cell of a page keeps no ID text-<n> and no empty number
        // format: a cell whose ID its place does not give keeps it, and
        // General is a number format of its own.
        assert_eq!(text.matches("\"ids\"").count(), 1);
        assert!(text.contains(r#""ids": {"A": "text-9"}"#));
        assert_eq!(text.matches("\"number_formats\"").count(), 1);
        assert!(text.contains(r#""number_formats": {"General": "A"}"#));
        assert!(!text.contains("\"types\""));
    }

    #[test]
    fn stored_places_of_text_cells_leave_out_what_the_cell_gives() {
        let text_extraction = |name: &str, sheet: Sheet| {
            let source = json!({"path":name,"sha256":"c".repeat(64)});
            let note = crate::document_source::base_note(name.rsplit('.').next().unwrap());
            Extraction::from_value(json!({"schema_version":"8","document_id":name,"source":source,
                "parser":"arp4-rust/test;native-text/1","findings":[{"level":"warning","code":"R001","message":note}],
                "assets":[],"sheets":[sheet.to_value()]}))
            .unwrap()
        };
        // A field is named by its record and column, which its address
        // gives, and its place is its bytes and its line: its last line too
        // when its quotes hold a line break. The kind all have is the
        // sheet's.
        let fields = crate::native_text::delimited(
            "a,b
1,\"x
y\"
",
            b',',
        )
        .unwrap()
        .0;
        let text = stored_and_read_back(&text_extraction("data.csv", fields));
        for left_out in [
            "\"ids\"",
            "\"record\"",
            "\"column\"",
            "\"headings\"",
            "\"columns\"",
            "\"kind\"",
        ] {
            assert!(!text.contains(left_out), "{left_out} in {text}");
        }
        assert!(text.contains("\"cell_kind\": \"field\""), "{text}");
        assert!(
            text.contains(r#"{"positions": {"A": [0, 1, 1], "B": [2, 3, 1]}, "row": 1, "values": {"A": "a", "B": "b"}}"#),
            "{text}"
        );
        assert!(text.contains(r#""B": [6, 11, 2, 3]"#), "{text}");
        // The headings a block lies under are kept as the index of their
        // list in the sheet's, each list once however many blocks lie under
        // it, with the kind of a block that is not the one most have, and no
        // empty list.
        let blocks = crate::native_text::markdown(
            "# 題

本文

続き

| 列 |
|---|
| 値 |
",
        )
        .unwrap();
        let text = stored_and_read_back(&text_extraction("spec.md", blocks));
        assert!(text.contains("\"cell_kind\": \"paragraph\""), "{text}");
        assert!(
            text.contains("\"cell_heading_lists\": [\n        [\"題\"]\n      ],"),
            "{text}"
        );
        assert_eq!(text.matches("[\"題\"]").count(), 1, "{text}");
        assert!(text.contains("{\"headings\": 0}]"), "{text}");
        assert!(text.contains("\"kind\": \"heading\""), "{text}");
        assert!(
            text.contains("\"cell_column_lists\": [\n        [\"列\"]\n      ],"),
            "{text}"
        );
        assert!(!text.contains("\"headings\": []") && !text.contains("\"columns\": []"));
        // A record or column the address does not give is kept, and a field
        // without them, which would read back with those of its address, is
        // refused, as is a place of no kind in a sheet that names none.
        let place = |record: Value| {
            let mut place = json!({"kind":"field","headings":[],"columns":[],"line_start":1,"line_end":1,
                "byte_start":0,"byte_end":1});
            if !record.is_null() {
                place["record"] = record;
                place["column"] = json!(1);
            }
            place
        };
        let defaults = |kind: Option<&str>| Defaults {
            kind: kind.map(Into::into),
            ..Defaults::of(&json!({}), 0)
        };
        let (field, none) = (defaults(Some("field")), [NO_LIST; 2]);
        assert_eq!(
            stored_position(&place(json!(1)), "A1", &field, none).unwrap(),
            json!([0, 1, 1])
        );
        assert_eq!(
            stored_position(&place(json!(1)), "A1", &defaults(Some("line")), none).unwrap(),
            json!([0, 1, 1, {"kind":"field"}])
        );
        assert_eq!(
            stored_position(&place(json!(5)), "A1", &field, none).unwrap(),
            json!([0, 1, 1, {"record":5,"column":1}])
        );
        assert!(stored_position(&place(Value::Null), "A1", &field, none).is_err());
        assert!(expand_position(json!([0, 1, 1]), "A1", &defaults(None)).is_err());
        assert!(expand_position(json!([0, 1, 1, {"line":2}]), "A1", &field).is_err());
        // Headings are named by the index of their list in the sheet's: a
        // place whose headings its sheet lists not is refused, stored or
        // read, and one naming a list is read with it.
        let mut headed = place(json!(1));
        headed["headings"] = json!(["題"]);
        assert!(stored_position(&headed, "A1", &field, none).is_err());
        assert!(expand_position(json!([0, 1, 1, {"headings":0}]), "A1", &field).is_err());
        let listed = Defaults {
            lists: PlaceLists {
                lists: [vec![json!(["題"])].into(), Default::default()],
                ..PlaceLists::default()
            },
            ..defaults(Some("field"))
        };
        assert_eq!(
            stored_position(&headed, "A1", &listed, [0, NO_LIST]).unwrap(),
            json!([0, 1, 1, {"headings":0}])
        );
        assert_eq!(
            expand_position(json!([0, 1, 1, {"headings":0}]), "A1", &listed).unwrap(),
            headed
        );
        assert!(expand_position(json!([0, 1, 1, {"headings":1}]), "A1", &listed).is_err());
        assert!(expand_position(json!([0, 1, 1, {"headings":["題"]}]), "A1", &listed).is_err());
    }

    #[test]
    fn stored_cells_leave_out_the_font_and_style_most_of_their_sheet_have() {
        let source = json!({"path":"book.xlsx","sha256":"c".repeat(64)});
        let note = crate::document_source::base_note("xlsx");
        let (small, large) = (
            json!({"latin":"Meiryo","east_asian":"Meiryo","size":9,"color":"auto"}),
            json!({"latin":"Meiryo","east_asian":"Meiryo","size":14,"color":"auto"}),
        );
        let (plain, bold) = (
            json!({"bold":false,"fill":0,"border":1,"strike":false}),
            json!({"bold":true,"fill":2,"border":1,"strike":false}),
        );
        let formatted = |address: &str, value: &str, font: &Value, style: &Value| {
            let mut c = cell(
                &format!("c-1-{address}"),
                address,
                "string",
                json!(value),
                Value::Null,
                "General",
            );
            c["font"] = font.clone();
            c["style"] = style.clone();
            c
        };
        let mut sheet = json!({"name":"S","part":"xl/worksheets/sheet1.xml","state":"visible",
            "merges":["A1:C1","B4:C4"],"cells":[
                formatted("A1", "見出し", &large, &bold),
                formatted("A2", "1", &small, &plain),
                formatted("B2", "2", &small, &plain),
                formatted("A3", "3", &small, &plain),
                cell("c-1-B3", "B3", "string", json!("書式なし"), Value::Null, "General")]});
        for list in SHEET_LISTS {
            sheet[list] = json!([]);
        }
        let extraction = Extraction::from_value(json!({"schema_version":"8","document_id":"book.xlsx",
            "source":source,"parser":"arp4-rust/test;cells/1",
            "findings":[{"level":"warning","code":"R001","message":note}],"assets":[],"sheets":[sheet]}))
        .unwrap();
        let text = stored_and_read_back(&extraction);
        // The sheet names the font and style most of its cells have, which
        // those cells leave out; a cell without any has null.
        assert!(text.contains(r#""cell_font": 1,"#) && text.contains(r#""cell_style": 1,"#));
        assert!(text.contains(r#"{"row": 2, "values": {"A": "1", "B": "2"}}"#));
        assert!(text.contains(
            r#"{"fonts": {"0": "A"}, "row": 1, "styles": {"0": "A"}, "values": {"A": "見出し"}}"#
        ));
        assert!(text.contains(r#"{"fonts": {"none": "B"}, "row": 3, "styles": {"none": "B"}, "values": {"A": "3", "B": "書式なし"}}"#));
        // The merges of a sheet are one line.
        assert!(text.contains(r#""merges": ["A1:C1", "B4:C4"]"#));
        // The reading form writes them out in place of their indexes.
        let reading = reading(&extraction).unwrap();
        let sheet = &reading["sheets"][0];
        assert_eq!(sheet["cell_font"], small);
        assert_eq!(sheet["cell_style"], plain);
        assert_eq!(sheet["cells"][0]["font"], large);
        assert!(sheet["cells"][1].get("font").is_none() && sheet["cells"][1].get("id").is_none());
        assert!(sheet["cells"][4]["style"].is_null());
        assert!(sheet.get("fonts").is_none() && reading["findings"][0]["message"] == note);
    }

    #[test]
    fn an_extraction_an_earlier_version_stored_is_refused_with_how_to_make_it_anew() {
        // Schema 2 kept each print setting's XML as one string, which this
        // version's form reads as a list: its version, not its form, refuses it.
        let dir = tempfile::tempdir().unwrap();
        let stored = json!({"parser":"arp4-rust/1.0.0-alpha.1;word-blocks/1;ocr=auto-images","schema_version":"2",
            "print_settings":[{"component":"sectPr","parts":["word/document.xml"],"xml":"<w:sectPr/>"}],
            "sheets":[{"name":"document","part":"word/document.xml","state":"visible","merges":[],"tables":[],
                "fonts":[{"latin":"A","size":10}],"styles":[{"bold":false,"border":0,"fill":0}],
                "cells":[{"address":"A1","font":0,"id":"text-1","number_format":"","style":0,"type":"string","value":"題"}]}]});
        let bytes = serde_json::to_vec_pretty(&stored).unwrap();
        let path = document_folder(
            dir.path(),
            &bytes,
            &json!({"document_id":"spec.docx","source":{"path":"docs/spec.docx","sha256":"0".repeat(64)}}),
        );
        for error in [read_record(&path).unwrap_err(), read(&path).unwrap_err()] {
            let message = error.to_string();
            assert!(message.contains("extraction schema 2, not 8"), "{message}");
            assert!(message.contains("documents import --force"), "{message}");
        }
    }

    #[test]
    fn the_pictures_of_a_stored_extraction_are_read_without_the_rest() {
        let named = |text: &str| -> Vec<(String, String)> {
            pictures(text.as_bytes())
                .unwrap()
                .into_iter()
                .map(|picture| (picture.path, picture.sha256))
                .collect()
        };
        // What follows the pictures is not read, whole or not.
        assert_eq!(
            named(
                r#"{"assets": [{"ocr": {}, "path": "image-001.emf", "sha256": "0a"}], "sheets": ["#
            ),
            [("image-001.emf".to_owned(), "0a".to_owned())]
        );
        assert!(named(r#"{"parser": "p", "sheets": []}"#).is_empty());
        assert!(named("{}").is_empty());
        assert!(pictures(&b"[]"[..]).is_err());
        assert!(pictures(&br#"{"assets": [{"path": 1}]}"#[..]).is_err());
    }
}
