//! The HTML page of `documents view`: the content of a document drawn as its
//! original lays it out. An Excel sheet is drawn on its grid of columns and
//! rows with their sizes, merges, fills, borders, alignment, fonts and
//! drawings; a Word document as paragraphs and tables on its paper; a
//! PowerPoint slide with each shape, picture, connector and table where the
//! slide places it; a PDF page with each string where the page shows it; a
//! text original as its lines or records. Each value is the content's, and
//! one the content changes is marked, with the original's value to compare.
//! The page needs nothing but itself: images are written into it.
mod drawings;
mod geometry;
mod overlay;
mod pdf;
mod sheet;
mod shell;
mod slides;
mod text;
mod web;
mod word;
mod word_extras;

use crate::{
    document_source::{BlockShapes, Source},
    extraction::Extraction,
};
use anyhow::Result;
use foldhash::HashMap;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write as _, path::Path, sync::Arc};

/// What a page is made from.
pub struct Document<'a> {
    pub id: &'a str,
    /// The original's path in the project.
    pub source: &'a str,
    pub proposal: bool,
    pub original: Original<'a>,
    pub extraction: &'a Extraction,
    pub content: &'a Content,
    /// The folder of the document's image assets.
    pub assets: &'a Path,
    /// The row, column, slide and shape operations not yet applied.
    pub operations: usize,
    /// How each sheet is read, by sheet name.
    pub structure: &'a BTreeMap<String, Structure>,
}

/// What a page reads of the original.
#[derive(Clone, Copy)]
pub enum Original<'a> {
    /// The original read as import reads it.
    Read(&'a Source),
    /// An HTML page: how browsers set off each of its blocks, by address,
    /// which is all a page reads of it.
    Web(&'a BlockShapes),
}

impl<'a> Document<'a> {
    /// The original read as import reads it; none for an HTML page.
    fn source(&self) -> Option<&'a Source> {
        match self.original {
            Original::Read(source) => Some(source),
            Original::Web(_) => None,
        }
    }
}

/// How a page of the document is read: the elements the structure
/// interpretation finds on it and how the body (content YAML) holds them,
/// for a person to check what a reader of the body takes from it.
#[derive(Debug, Default, serde::Serialize)]
pub struct Structure {
    pub tables: Vec<TableStructure>,
    /// The cells read as text elements, by address.
    pub texts: Vec<String>,
    pub diagrams: Vec<DiagramStructure>,
    pub checkboxes: Vec<CheckboxStructure>,
}

/// A table: its number on the page, its place among the elements of the
/// body, its title and how each of its cells is read.
#[derive(Debug, serde::Serialize)]
pub struct TableStructure {
    pub number: usize,
    pub element: Option<usize>,
    pub title: String,
    pub headings: usize,
    pub cells: Vec<CellStructure>,
}

/// A cell of a table: its role and the cells heading it, from the structure
/// interpretation, and where the body puts it: a heading, the value of a key
/// in a node under other nodes, a mark, a category's value, or nowhere.
/// Its texts and lists are held in the room they take, and its role and
/// description by their kind: a large sheet's view reads half a million
/// cells, which took 136 bytes each besides their texts.
#[derive(Debug, serde::Serialize)]
pub struct CellStructure {
    pub address: Box<str>,
    pub role: crate::document_structure::Role,
    pub headers: Box<[Box<str>]>,
    pub shown: bool,
    // What most cells are not is left out, the page reading it as false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub heading: bool,
    pub key: Option<Box<str>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mark: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub category: bool,
    /// `title` or `note` for a text the table holds as its title or a note.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "description_name"
    )]
    pub description: Option<crate::documents::Description>,
    pub nodes: Box<[Box<str>]>,
}

/// The name of the description of a cell, as the table metadata gives it.
fn description_name<S: serde::Serializer>(
    description: &Option<crate::documents::Description>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match description {
        Some(description) => serializer.serialize_str(description.name()),
        None => serializer.serialize_none(),
    }
}

/// Drawings joined by lines, read as one element: its lines as the body
/// writes them, and its shapes by their drawing.
#[derive(Debug, serde::Serialize)]
pub struct DiagramStructure {
    pub number: usize,
    pub element: usize,
    pub lines: Vec<String>,
    /// Each shape: its key in the body, the end of its drawing's ID
    /// (`#2`) and its text.
    pub shapes: Vec<(String, String, String)>,
}

/// A check box read as an element of its own.
#[derive(Debug, serde::Serialize)]
pub struct CheckboxStructure {
    pub element: usize,
    pub text: String,
    pub checked: Value,
    pub linked_cell: Option<String>,
    pub at: Option<String>,
}

/// The values the content gives the cells and shapes of the original, by
/// sheet name and cell or shape ID.
#[derive(Default)]
pub struct Content {
    pub cells: BTreeMap<String, SheetCells>,
    pub shapes: BTreeMap<(String, String), Shown>,
    /// Values of rows and columns operations insert, which the original has
    /// no place for yet.
    pub additions: Vec<Addition>,
}

impl Content {
    /// The value the content gives the cell `address` of `sheet`.
    pub fn cell(&self, sheet: &str, address: &str) -> Option<&Shown> {
        let (column, row) = crate::excel::cell_coordinate(address).ok()?;
        self.cells.get(sheet)?.get(column, row)
    }

    fn shape(&self, sheet: &str, id: &str) -> Option<&Shown> {
        self.shapes.get(&(sheet.to_owned(), id.to_owned()))
    }
}

/// The values the content gives the cells of a sheet, by row and column, in
/// order. A large sheet has a value for each of its cells: by sheet name and
/// address, they took several times the room of the values.
#[derive(Default)]
pub struct SheetCells(Vec<((u32, u32), Shown)>);

impl SheetCells {
    /// The values `cells` gives, each by the column and row of its cell; of
    /// those it gives one cell, the last.
    pub fn new(cells: Vec<((u32, u32), Shown)>) -> Self {
        // Held by row first, the order a sheet's cells are read in.
        let mut cells: Vec<_> = cells
            .into_iter()
            .map(|((column, row), shown)| ((row, column), shown))
            .collect();
        cells.sort_by_key(|(place, _)| *place);
        cells.dedup_by(|later, earlier| {
            let same = later.0 == earlier.0;
            if same {
                std::mem::swap(&mut later.1, &mut earlier.1);
            }
            same
        });
        cells.shrink_to_fit();
        Self(cells)
    }

    fn get(&self, column: u32, row: u32) -> Option<&Shown> {
        let at = self
            .0
            .binary_search_by_key(&(row, column), |(place, _)| *place);
        at.ok().map(|at| &self.0[at].1)
    }

    /// The values with the column and row of each cell, by row and column.
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32, &Shown)> {
        self.0
            .iter()
            .map(|((row, column), shown)| (*column, *row, shown))
    }
}

/// A value of the content.
pub struct Shown {
    pub value: Value,
    /// The original's value, when the content's differs from it. Boxed, as
    /// few values differ and each cell of a large sheet has one.
    pub original: Option<Box<Value>>,
    /// The value is a formula, written `=…`.
    pub formula: bool,
    /// The result the original holds is not that of the content: a cell it is
    /// calculated from has changed.
    pub unknown: bool,
    /// The font the content gives the value, as the original's font is
    /// written; none for the original's.
    pub font: Option<Arc<Value>>,
    pub font_changed: bool,
}

impl Shown {
    /// Whether the content changes the value or the font of the original.
    pub fn changed(&self) -> bool {
        self.original.is_some() || self.font_changed
    }
}

/// A value of a row or column an operation inserts.
pub struct Addition {
    pub sheet: String,
    pub operation: String,
    pub field: String,
    pub value: Value,
}

/// A page laid out, its parts drawn, to be written.
pub struct Page {
    layout: Layout,
    sections: Vec<Section>,
    out: Out,
}

impl Page {
    /// The number of differences the page marks.
    pub fn differences(&self) -> usize {
        self.out.differences.len()
    }

    /// Writes the page of `document` to `to`, letting each part go once it
    /// is written.
    pub fn write(mut self, document: &Document<'_>, to: &mut dyn std::io::Write) -> Result<()> {
        shell::shell(document, self.layout, &mut self.sections, &self.out, to)
    }
}

/// How the parts of a page are shown: as the program of the original shows
/// them in a browser.
#[derive(Clone, Copy, PartialEq)]
enum Layout {
    /// Excel: a sheet at a time, chosen by its tab, with a formula bar.
    Sheets,
    /// PowerPoint: a slide at a time, chosen from a rail of thumbnails, with
    /// its notes under it.
    Slides,
    /// Word: the document on its paper, its comments beside it.
    Paper,
    /// PDF: the pages one under another.
    Pages,
    /// HTML: the page as a browser shows it without its style sheets.
    Web,
    /// Text: the lines or records as a table.
    Records,
}

/// The page of `document`.
pub fn page(document: &Document<'_>) -> Result<Page> {
    let mut out = Out::default();
    let (layout, sections) = match document.original {
        Original::Web(shapes) => (Layout::Web, web::page(document, shapes, &mut out)?),
        Original::Read(Source::Excel(book)) => {
            (Layout::Sheets, sheet::sheets(document, book, &mut out)?)
        }
        Original::Read(original) if original.format() == "pdf" => {
            (Layout::Pages, pdf::pages(document, original, &mut out)?)
        }
        Original::Read(original) if original.office_part("ppt/presentation.xml").is_some() => {
            (Layout::Slides, slides::slides(document, &mut out)?)
        }
        Original::Read(original) if original.office_part("word/document.xml").is_some() => {
            (Layout::Paper, word::document(document, &mut out)?)
        }
        Original::Read(_) => (Layout::Records, text::sheets(document, &mut out)?),
    };
    Ok(Page {
        layout,
        sections,
        out,
    })
}

/// A part of the page: a sheet, slide or page of the original, or the whole
/// of a Word document.
struct Section {
    /// The name of the extraction's sheet it shows.
    sheet: String,
    title: String,
    body: String,
    /// The original hides it (a hidden sheet or slide).
    hidden: bool,
    /// A slide's notes.
    notes: String,
    /// The other pages of the body drawn in it, as a slide's notes or a Word
    /// document's header: the prefix of the places of their cells, the name
    /// of their sheet and what a reader calls them.
    parts: Vec<Part>,
    /// What stands beside the body, as a Word document's comments.
    aside: String,
}

impl Section {
    fn new(sheet: &str, body: String) -> Self {
        Self {
            sheet: sheet.to_owned(),
            title: sheet.to_owned(),
            body,
            hidden: false,
            notes: String::new(),
            parts: vec![],
            aside: String::new(),
        }
    }
}

/// Another page of the body drawn in a part of the page, its cells placed
/// as `<prefix><address>`, so that they are told from the part's own.
struct Part {
    prefix: String,
    sheet: String,
    label: &'static str,
}

impl Part {
    fn of(sheet: &str, label: &'static str) -> Self {
        Self {
            prefix: format!("{sheet}:"),
            sheet: sheet.to_owned(),
            label,
        }
    }
}

/// A difference the page marks: the anchor of its element, the part it is
/// on, where on it and what the content and the original say.
struct Difference {
    anchor: String,
    page: usize,
    place: String,
    value: String,
    note: String,
}

/// What the parts of a page collect as they are drawn.
#[derive(Default)]
struct Out {
    /// The number of the part being drawn.
    page: usize,
    differences: Vec<Difference>,
    /// The CSS of the classes `k<n>` cells share, by number.
    classes: Vec<String>,
    numbers: HashMap<String, usize>,
}

impl Out {
    /// The number of the class `k<n>` with the declarations `css`, which the
    /// page writes once for every element giving it.
    fn class(&mut self, css: String) -> usize {
        if let Some(number) = self.numbers.get(&css) {
            return *number;
        }
        self.classes.push(css.clone());
        self.numbers.insert(css, self.classes.len() - 1);
        self.classes.len() - 1
    }

    /// The attributes of an element showing `shown`, at `place` of `section`:
    /// a marked difference is given an anchor, a mark and the original's
    /// value as its title.
    fn mark(&mut self, shown: Option<&Shown>, section: &str, place: &str) -> String {
        let Some(shown) = shown.filter(|s| s.changed()) else {
            return String::new();
        };
        let anchor = format!("d{}", self.differences.len() + 1);
        let mut note = vec![];
        if let Some(original) = &shown.original {
            note.push(format!("原本: {}", plain(original)));
        }
        if shown.font_changed {
            note.push("フォントを変更".to_owned());
        }
        let note = note.join(" / ");
        self.differences.push(Difference {
            anchor: anchor.clone(),
            page: self.page,
            place: format!("{section} {place}"),
            value: plain(&shown.value),
            note: note.clone(),
        });
        format!(
            r#" id="{anchor}" data-changed="1" title="{}""#,
            escape(&note)
        )
    }
}

/// `value` as text: a string as it is, null as nothing.
fn plain(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// `text` with the characters HTML gives a meaning escaped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A CSS colour of `RRGGBB`; none for automatic, mixed or unresolved.
fn color(value: &Value) -> Option<String> {
    let rgb = value.as_str()?;
    (rgb.len() == 6 && rgb.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{rgb}"))
}

/// The CSS of a font as the extraction writes one (latin and East Asian
/// names, size in points, colour), with the emphasis a style or the font's
/// own marks give: what is unresolved is left to the page.
fn font_css(font: &Value, style: &Value) -> String {
    let mut css = String::new();
    let names: Vec<String> = [&font["latin"], &font["east_asian"]]
        .into_iter()
        .filter_map(Value::as_str)
        .filter(|name| *name != "mixed")
        .map(|name| {
            format!(
                "'{}'",
                name.replace(['\'', '\\', '<', '>', '"', '{', '}', ';'], "")
            )
        })
        .collect();
    if !names.is_empty() {
        let _ = write!(css, "font-family:{},sans-serif;", names.join(","));
    }
    if let Some(size) = font["size"].as_f64() {
        let _ = write!(css, "font-size:{size}pt;");
    }
    if let Some(rgb) = color(&font["color"]) {
        let _ = write!(css, "color:{rgb};");
    }
    let on = |key: &str| style[key] == true || font[key] == true;
    if on("bold") {
        css.push_str("font-weight:bold;");
    }
    if on("italic") {
        css.push_str("font-style:italic;");
    }
    match (on("underline"), on("strike")) {
        (true, true) => css.push_str("text-decoration:underline line-through;"),
        (true, false) => css.push_str("text-decoration:underline;"),
        (false, true) => css.push_str("text-decoration:line-through;"),
        (false, false) => {}
    }
    css
}

/// The font a cell of `sheet` shows: the content's when it gives one, else
/// the extraction's.
fn cell_font<'a>(
    sheet: &'a crate::extraction::Sheet,
    cell: Option<crate::extraction::Cell<'_>>,
    shown: Option<&'a Shown>,
) -> &'a Value {
    if let Some(font) = shown.and_then(|s| s.font.as_deref()) {
        return font;
    }
    cell.and_then(|c| crate::extraction::font(sheet, c).ok())
        .unwrap_or(&Value::Null)
}

/// The style a cell of `sheet` has in the extraction, null for none.
fn cell_style<'a>(
    sheet: &'a crate::extraction::Sheet,
    cell: Option<crate::extraction::Cell<'_>>,
) -> &'a Value {
    cell.and_then(|c| crate::extraction::style(sheet, c).ok())
        .unwrap_or(&Value::Null)
}

/// The text a value shows when it has no number format of its own.
fn text_of(shown: Option<&Shown>, cell: Option<crate::extraction::Cell<'_>>) -> String {
    match (shown, cell) {
        (Some(shown), _) => plain(&shown.value),
        (None, Some(cell)) => plain(&cell.value().to_json()),
        (None, None) => String::new(),
    }
}

/// An image asset of the document as a `data:` URL, none when it is not
/// kept or is not an image a page shows.
fn image_url(assets: &Path, name: &str) -> Option<String> {
    image_url_of(assets, name, false)
}

/// [`image_url`] of a picture a page turns itself, as a PDF page turns its
/// images by their matrix: a JPEG's EXIF orientation, which a browser would
/// turn it by again (an SVG image takes no CSS saying otherwise), is reset.
fn unturned_image_url(assets: &Path, name: &str) -> Option<String> {
    image_url_of(assets, name, true)
}

/// Resets the orientation the EXIF data of JPEG `bytes` names to none (1).
fn unturn_jpeg(bytes: &mut [u8]) {
    let word = |b: &[u8], at: usize, big: bool| {
        b.get(at..at + 2).map(|w| {
            if big {
                u16::from_be_bytes([w[0], w[1]])
            } else {
                u16::from_le_bytes([w[0], w[1]])
            }
        })
    };
    let mut at = 2;
    while at + 4 <= bytes.len() && bytes[at] == 0xff {
        let marker = bytes[at + 1];
        let Some(length) = word(bytes, at + 2, true).map(usize::from) else {
            return;
        };
        // The data starts at the start of scan: no EXIF data after it.
        if marker == 0xda {
            return;
        }
        if marker == 0xe1 && bytes.get(at + 4..at + 10) == Some(b"Exif\0\0") {
            let tiff = at + 10;
            let big = bytes.get(tiff..tiff + 2) == Some(b"MM");
            let Some(first) = bytes.get(tiff + 4..tiff + 8).map(|o| {
                let o = [o[0], o[1], o[2], o[3]];
                (if big {
                    u32::from_be_bytes(o)
                } else {
                    u32::from_le_bytes(o)
                }) as usize
            }) else {
                return;
            };
            let ifd = tiff + first;
            let count = word(bytes, ifd, big).map_or(0, usize::from);
            for entry in (0..count).map(|k| ifd + 2 + 12 * k) {
                if word(bytes, entry, big) == Some(0x0112)
                    && let Some(value) = bytes.get_mut(entry + 8..entry + 10)
                {
                    value.copy_from_slice(&if big {
                        1u16.to_be_bytes()
                    } else {
                        1u16.to_le_bytes()
                    });
                }
            }
            return;
        }
        at += 2 + length;
    }
}

fn image_url_of(assets: &Path, name: &str, unturned: bool) -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let kind = match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        _ => return None,
    };
    if name.contains(['/', '\\']) || name.starts_with('.') {
        return None;
    }
    let mut bytes = std::fs::read(assets.join(name)).ok()?;
    if unturned && kind == "image/jpeg" {
        unturn_jpeg(&mut bytes);
    }
    Some(format!("data:{kind};base64,{}", STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_of_a_table_writes_its_role_and_description_by_name_in_72_bytes() {
        let cell = CellStructure {
            address: "B2".into(),
            role: crate::document_structure::Role::ColumnHeader,
            headers: vec!["A1".into()].into_boxed_slice(),
            shown: true,
            heading: false,
            key: Some("名前".into()),
            mark: false,
            category: true,
            description: Some(crate::documents::Description::Title),
            nodes: vec!["行 1".into()].into_boxed_slice(),
        };
        assert_eq!(
            serde_json::to_value(&cell).unwrap(),
            serde_json::json!({"address":"B2","role":"column_header","headers":["A1"],
                "shown":true,"key":"名前","category":true,"description":"title","nodes":["行 1"]})
        );
        let plain = CellStructure {
            role: crate::document_structure::Role::Data,
            headers: Box::default(),
            key: None,
            category: false,
            description: None,
            nodes: Box::default(),
            ..cell
        };
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            serde_json::json!({"address":"B2","role":"data","headers":[],"shown":true,
                "key":null,"nodes":[]})
        );
        assert!(std::mem::size_of::<CellStructure>() <= 72);
    }

    #[test]
    fn a_jpeg_orientation_is_reset_for_a_page_that_turns_it_itself() {
        // SOI, APP1 with EXIF data holding one entry, orientation 6, then SOS.
        let jpeg = |big: bool| {
            let word = |v: u16| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let long = |v: u32| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let mut tiff = if big { b"MM".to_vec() } else { b"II".to_vec() };
            tiff.extend(word(42));
            tiff.extend(long(8));
            tiff.extend(word(1));
            tiff.extend(word(0x0112));
            tiff.extend(word(3));
            tiff.extend(long(1));
            tiff.extend(word(6));
            tiff.extend([0, 0]);
            tiff.extend(long(0));
            let mut bytes = vec![0xff, 0xd8, 0xff, 0xe1];
            bytes.extend(((tiff.len() + 8) as u16).to_be_bytes());
            bytes.extend(b"Exif\0\0");
            bytes.extend(&tiff);
            bytes.extend([0xff, 0xda, 0, 2]);
            (bytes, 4 + 2 + 6 + 8 + 2 + 8)
        };
        for big in [false, true] {
            let (mut bytes, value) = jpeg(big);
            assert_eq!(bytes[value + usize::from(big)], 6);
            unturn_jpeg(&mut bytes);
            assert_eq!(bytes[value + usize::from(big)], 1, "big-endian: {big}");
        }
    }

    #[test]
    fn text_is_escaped_and_fonts_written_as_css() {
        assert_eq!(
            escape(r#"<a href="x">&'"#),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
        let css = font_css(
            &serde_json::json!({"latin":"Calibri","east_asian":"游ゴシック","size":12,"color":"FF0000"}),
            &serde_json::json!({"bold":true,"strike":true}),
        );
        assert_eq!(
            css,
            "font-family:'Calibri','游ゴシック',sans-serif;font-size:12pt;color:#FF0000;font-weight:bold;text-decoration:line-through;"
        );
        assert_eq!(color(&serde_json::json!("auto")), None);
    }

    /// A sheet's values are found by the address of each cell, on rows past
    /// the ninth and past the last of a workbook; of two values given one
    /// cell, the later. They are listed by row, then column.
    #[test]
    fn the_values_of_a_sheet_are_found_by_address() {
        let shown = |value: &str| Shown {
            value: serde_json::json!(value),
            original: None,
            formula: false,
            unknown: false,
            font: None,
            font_changed: false,
        };
        let cells = SheetCells::new(vec![
            ((2, 10), shown("B10")),
            ((1, 2), shown("first")),
            ((3, 1), shown("C1")),
            ((1, 2), shown("A2")),
            ((1, 1_048_577), shown("far")),
        ]);
        let mut content = Content::default();
        content.cells.insert("S".to_owned(), cells);
        let value = |address: &str| content.cell("S", address).map(|s| s.value.clone());
        assert_eq!(value("A2"), Some(serde_json::json!("A2")));
        assert_eq!(value("B10"), Some(serde_json::json!("B10")));
        assert_eq!(value("A1048577"), Some(serde_json::json!("far")));
        assert_eq!(value("A1"), None);
        assert_eq!(value("a2"), None);
        assert!(content.cell("T", "A2").is_none());
        let listed: Vec<_> = content.cells["S"]
            .iter()
            .map(|(column, row, shown)| (column, row, shown.value.clone()))
            .collect();
        assert_eq!(
            listed,
            [
                (3, 1, serde_json::json!("C1")),
                (1, 2, serde_json::json!("A2")),
                (2, 10, serde_json::json!("B10")),
                (1, 1_048_577, serde_json::json!("far")),
            ]
        );
    }

    #[test]
    fn a_changed_value_is_marked_with_the_original() {
        let mut out = Out::default();
        let shown = Shown {
            value: serde_json::json!("新"),
            original: Some(Box::new(serde_json::json!("旧"))),
            formula: false,
            unknown: false,
            font: None,
            font_changed: false,
        };
        let same = Shown {
            original: None,
            ..Shown {
                value: serde_json::json!("同"),
                original: None,
                formula: false,
                unknown: false,
                font: None,
                font_changed: false,
            }
        };
        assert_eq!(out.mark(Some(&same), "S", "A1"), "");
        assert_eq!(
            out.mark(Some(&shown), "S", "A2"),
            r#" id="d1" data-changed="1" title="原本: 旧""#
        );
        let difference = &out.differences[0];
        assert_eq!(
            (
                difference.place.as_str(),
                difference.value.as_str(),
                difference.note.as_str()
            ),
            ("S A2", "新", "原本: 旧")
        );
    }
}
