//! The structure a tagged PDF gives its pages: which strings are one
//! paragraph, heading, list item or table cell, and the rows and cells of its
//! tables.
//!
//! A tagged PDF marks the content of its pages with numbers (MCIDs) and
//! names, in its structure tree, the element each belongs to. What a page
//! draws for one paragraph is then known however many lines and strings it
//! takes, and a table's rows and cells are known without rulings. The tree
//! is read for that alone: where the elements stand on the page is still
//! read from the page.
//!
//! A table is taken from the tree when no table is nested in it. A
//! workbook's sheet, which Excel tags as one table of all its cells, and a
//! table holding another are left to the rulings of the page, which show
//! the tables as they are drawn; their cells' paragraphs are still known
//! from the tree.
use super::page_layout::{Marked, MarkedCell};
use lopdf::{Dictionary, Document as Pdf, Object, ObjectId};
use std::collections::{BTreeMap, BTreeSet};

/// How deep the structure tree is read.
const MAX_DEPTH: usize = 128;
/// The most elements and content items of a structure tree that are read.
const MAX_NODES: usize = 4_000_000;

/// What the structure tree says of a page.
#[derive(Default)]
pub(super) struct PageTags {
    /// The unit (paragraph, heading, list item, cell content) of the
    /// content each MCID of the page marks.
    pub units: BTreeMap<i64, usize>,
    /// The tables of the page, their cells naming units.
    pub tables: Vec<Marked>,
    /// The units made so far.
    count: usize,
}

/// What the structure tree says of each page of a document.
#[derive(Default)]
pub(super) struct Tags {
    pages: BTreeMap<ObjectId, PageTags>,
}

impl Tags {
    pub fn page(&self, id: ObjectId) -> Option<&PageTags> {
        self.pages.get(&id)
    }
}

/// How an element takes part in the units of a page.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Part of the text of the element it is in: a span, a link, the label
    /// and body of a list item.
    Inline,
    /// A unit of its own: a paragraph, a heading, anything else.
    Block,
    /// A part of the document that holds units and is none itself: the
    /// document, a section, a division.
    Group,
    Item,
    Table,
    /// The head, body or foot of a table.
    Rows,
    Row,
    Cell,
}

/// How many of the kids of an element are looked at to tell what an
/// element without a role is.
const MAX_COLUMNS_SEEN: usize = 64;

fn kind(role: &[u8]) -> Kind {
    match role {
        b"Span" | b"Quote" | b"Reference" | b"BibEntry" | b"Code" | b"Link" | b"Annot"
        | b"Ruby" | b"RB" | b"RT" | b"RP" | b"Warichu" | b"WT" | b"WP" | b"Em" | b"Strong"
        | b"Sub" | b"Lbl" | b"LBody" | b"NonStruct" => Kind::Inline,
        b"Document" | b"Part" | b"Art" | b"Sect" | b"Div" => Kind::Group,
        b"LI" => Kind::Item,
        b"Table" => Kind::Table,
        b"THead" | b"TBody" | b"TFoot" => Kind::Rows,
        b"TR" => Kind::Row,
        b"TH" | b"TD" => Kind::Cell,
        _ => Kind::Block,
    }
}

/// The unit that content met in an element is of: the element that owns it
/// (by its place in memory), and whether it is a list item, whose paragraphs
/// are its own text. Content `loose` in the document or a part of it, in no
/// paragraph or other unit (as Typst marks a line set by itself, in a span
/// alone), is of no unit: what it is one text with is read from the page.
#[derive(Clone, Copy)]
struct Owner {
    element: usize,
    item: bool,
    loose: bool,
}

/// A cell of a table being read: the units of its content by page, and the
/// columns and rows it spans.
struct Cell {
    units: Vec<(ObjectId, usize)>,
    columns: usize,
    rows: usize,
    heading: bool,
}

/// A row of a table being read: its cells, and whether it is of the
/// table's head.
type Row = (Vec<Cell>, bool);

/// A table being read: its rows, and whether it can be taken from the
/// tree.
struct Table {
    rows: Vec<Row>,
    usable: bool,
}

struct Reader<'a> {
    doc: &'a Pdf,
    roles: Option<&'a Dictionary>,
    tags: Tags,
    /// The unit of each element on each page.
    units: BTreeMap<(usize, ObjectId), usize>,
    /// The tables being read, the innermost last.
    open: Vec<Table>,
    /// The elements being read, which may not hold themselves.
    path: BTreeSet<ObjectId>,
    nodes: usize,
}

/// The structure of the pages of `doc`: none of a document that is not
/// tagged, or whose tags its writer marks as doubtful.
pub(super) fn read(doc: &Pdf) -> Tags {
    fn dictionary<'a>(doc: &'a Pdf, object: &'a Object) -> Option<&'a Dictionary> {
        match object {
            Object::Reference(id) => doc.get_dictionary(*id).ok(),
            object => object.as_dict().ok(),
        }
    }
    let dictionary = |object| dictionary(doc, object);
    let Ok(catalog) = doc.catalog() else {
        return Tags::default();
    };
    let flag = |key: &[u8]| {
        catalog
            .get(b"MarkInfo")
            .ok()
            .and_then(dictionary)
            .and_then(|info| info.get(key).ok())
            .and_then(|flag| flag.as_bool().ok())
            .unwrap_or(false)
    };
    let Some(root) = catalog.get(b"StructTreeRoot").ok().and_then(dictionary) else {
        return Tags::default();
    };
    if !flag(b"Marked") || flag(b"Suspects") {
        return Tags::default();
    }
    let mut reader = Reader {
        doc,
        roles: root.get(b"RoleMap").ok().and_then(dictionary),
        tags: Tags::default(),
        units: BTreeMap::new(),
        open: vec![],
        path: BTreeSet::new(),
        nodes: 0,
    };
    if let Ok(kids) = root.get(b"K") {
        let top = Owner {
            element: 0,
            item: false,
            loose: true,
        };
        reader.kids(kids, None, top, false, false, 0);
    }
    reader.tags
}

impl<'a> Reader<'a> {
    /// The standard type an element of type `name` is, as the role map
    /// says.
    fn role(&self, name: &'a [u8]) -> &'a [u8] {
        let mut name = name;
        for _ in 0..8 {
            match self
                .roles
                .and_then(|roles| roles.get(name).ok())
                .and_then(|mapped| mapped.as_name().ok())
            {
                Some(mapped) if mapped != name => name = mapped,
                _ => break,
            }
        }
        name
    }

    /// The content `mcid` of `page` is of the unit of `owner`.
    fn content(&mut self, mcid: i64, page: Option<ObjectId>, owner: Owner) {
        let Some(page) = page else { return };
        if owner.loose {
            return;
        }
        let tags = self.tags.pages.entry(page).or_default();
        let unit = *self.units.entry((owner.element, page)).or_insert_with(|| {
            tags.count += 1;
            tags.count - 1
        });
        tags.units.entry(mcid).or_insert(unit);
        if let Some(cell) = self
            .open
            .last_mut()
            .and_then(|table| table.rows.last_mut())
            .and_then(|(cells, _)| cells.last_mut())
            && !cell.units.contains(&(page, unit))
        {
            cell.units.push((page, unit));
        }
    }

    /// Reads the kids `object` of an element on `page`: content of `owner`,
    /// and elements. `sheet` says they are in a workbook's sheet, `head` in
    /// the head of a table.
    fn kids(
        &mut self,
        object: &'a Object,
        page: Option<ObjectId>,
        owner: Owner,
        sheet: bool,
        head: bool,
        depth: usize,
    ) {
        self.nodes += 1;
        if depth > MAX_DEPTH || self.nodes > MAX_NODES {
            return;
        }
        let (id, object) = match object {
            Object::Reference(id) => match self.doc.get_object(*id) {
                Ok(object) => (Some(*id), object),
                Err(_) => return,
            },
            object => (None, object),
        };
        match object {
            Object::Array(kids) => {
                for kid in kids {
                    self.kids(kid, page, owner, sheet, head, depth + 1);
                }
            }
            Object::Integer(mcid) => self.content(*mcid, page, owner),
            Object::Dictionary(element) => {
                if let Some(id) = id
                    && !self.path.insert(id)
                {
                    return;
                }
                self.element(element, page, owner, sheet, head, depth);
                if let Some(id) = id {
                    self.path.remove(&id);
                }
            }
            _ => {}
        }
    }

    fn element(
        &mut self,
        element: &'a Dictionary,
        page: Option<ObjectId>,
        owner: Owner,
        sheet: bool,
        head: bool,
        depth: usize,
    ) {
        let page = element
            .get(b"Pg")
            .ok()
            .and_then(|page| page.as_reference().ok())
            .or(page);
        let named = |key: &[u8]| element.get(key).ok().and_then(|name| name.as_name().ok());
        match named(b"Type") {
            // Content of a page; that of a form drawn on it is not read.
            Some(b"MCR") => {
                if element.get(b"Stm").is_err()
                    && let Some(mcid) = element.get(b"MCID").ok().and_then(|n| n.as_i64().ok())
                {
                    self.content(mcid, page, owner);
                }
                return;
            }
            Some(b"OBJR") => return,
            _ => {}
        }
        let Some(name) = named(b"S") else { return };
        let Ok(kids) = element.get(b"K") else { return };
        let own = Owner {
            element: std::ptr::from_ref(element) as usize,
            item: false,
            loose: false,
        };
        let sheet = sheet || name == b"Worksheet";
        match self.kind_of(element, name) {
            Kind::Inline => self.kids(kids, page, owner, sheet, head, depth + 1),
            // What a part of the document holds outside its units stays
            // loose; a division of a unit (of a cell, a list item) is of it.
            Kind::Group => self.kids(kids, page, owner, sheet, head, depth + 1),
            // The paragraphs of a list item are its text.
            Kind::Block if owner.item && self.role(name) == b"P" => {
                self.kids(kids, page, owner, sheet, head, depth + 1);
            }
            Kind::Block => self.kids(kids, page, own, sheet, head, depth + 1),
            Kind::Item => {
                let item = Owner { item: true, ..own };
                self.kids(kids, page, item, sheet, head, depth + 1);
            }
            Kind::Rows => {
                let head = head || self.role(name) == b"THead";
                self.kids(kids, page, own, sheet, head, depth + 1);
            }
            Kind::Row => {
                if let Some(table) = self.open.last_mut() {
                    table.rows.push((vec![], head));
                }
                self.kids(kids, page, own, sheet, head, depth + 1);
            }
            Kind::Cell => {
                let span = |key: &[u8]| {
                    self.attribute(element, key)
                        .filter(|n| (1..=10_000).contains(n))
                        .unwrap_or(1) as usize
                };
                let cell = Cell {
                    units: vec![],
                    columns: span(b"ColSpan"),
                    rows: span(b"RowSpan"),
                    heading: self.role(name) == b"TH",
                };
                if let Some((cells, _)) =
                    self.open.last_mut().and_then(|table| table.rows.last_mut())
                {
                    cells.push(cell);
                }
                self.kids(kids, page, own, sheet, head, depth + 1);
            }
            Kind::Table => {
                // A table in a table: neither is taken from the tree.
                let nested = !self.open.is_empty();
                for table in &mut self.open {
                    table.usable = false;
                }
                self.open.push(Table {
                    rows: vec![],
                    usable: !sheet && !nested,
                });
                self.kids(kids, page, own, sheet, false, depth + 1);
                let table = self.open.pop().expect("the table opened");
                if table.usable {
                    self.table(table);
                }
            }
        }
    }

    /// How `element`, named `name`, takes part. A table whose rows hold no
    /// heading cell is written by Chromium as elements without a role of
    /// their own (`NonStruct`) whose cells still carry the attributes of a
    /// cell of a table: such an element is a cell, one that holds cells a
    /// row, and one that holds rows a table.
    fn kind_of(&self, element: &'a Dictionary, name: &'a [u8]) -> Kind {
        let role = self.role(name);
        if role != b"NonStruct" {
            return kind(role);
        }
        if self.cell_like(element) {
            Kind::Cell
        } else if self.holds(element, &|kid| self.cell_like(kid)) {
            Kind::Row
        } else if self.holds(element, &|kid| {
            self.holds(kid, &|cell| self.cell_like(cell))
        }) {
            Kind::Table
        } else {
            Kind::Inline
        }
    }

    /// Whether an element without a role carries the attributes of a cell
    /// of a table.
    fn cell_like(&self, element: &'a Dictionary) -> bool {
        let named = |key: &[u8]| element.get(key).ok().and_then(|name| name.as_name().ok());
        named(b"S").is_some_and(|name| self.role(name) == b"NonStruct")
            && self.owned(element, b"Table")
    }

    /// Whether any of the elements `element` holds, itself without a role,
    /// is as `like` tells.
    fn holds(&self, element: &'a Dictionary, like: &dyn Fn(&'a Dictionary) -> bool) -> bool {
        let named = |key: &[u8]| element.get(key).ok().and_then(|name| name.as_name().ok());
        if !named(b"S").is_some_and(|name| self.role(name) == b"NonStruct") {
            return false;
        }
        let resolved = |object: &'a Object| match object {
            Object::Reference(id) => self.doc.get_object(*id).ok(),
            object => Some(object),
        };
        let kid = |object: &'a Object| match resolved(object) {
            Some(Object::Dictionary(kid)) => like(kid),
            _ => false,
        };
        match element.get(b"K").ok().and_then(resolved) {
            Some(Object::Array(kids)) => kids.iter().take(MAX_COLUMNS_SEEN).any(kid),
            Some(Object::Dictionary(one)) => like(one),
            _ => false,
        }
    }

    /// Whether an attribute object of `element` is of the owner `owner`.
    fn owned(&self, element: &'a Dictionary, owner: &[u8]) -> bool {
        let resolved = |object: &'a Object| match object {
            Object::Reference(id) => self.doc.get_object(*id).ok(),
            object => Some(object),
        };
        let of = |object: &'a Object| {
            let dictionary = match resolved(object) {
                Some(Object::Dictionary(dictionary)) => dictionary,
                Some(Object::Stream(stream)) => &stream.dict,
                _ => return false,
            };
            dictionary
                .get(b"O")
                .ok()
                .and_then(|name| name.as_name().ok())
                .is_some_and(|name| name == owner)
        };
        match element.get(b"A").ok().and_then(resolved) {
            Some(Object::Array(list)) => list.iter().any(of),
            Some(attributes) => of(attributes),
            None => false,
        }
    }

    /// The whole number an attribute `key` of `element` gives, in any of
    /// its attribute objects.
    fn attribute(&self, element: &'a Dictionary, key: &[u8]) -> Option<i64> {
        let resolved = |object: &'a Object| match object {
            Object::Reference(id) => self.doc.get_object(*id).ok(),
            object => Some(object),
        };
        let of = |object: &'a Object| {
            let dictionary = match resolved(object)? {
                Object::Dictionary(dictionary) => dictionary,
                Object::Stream(stream) => &stream.dict,
                _ => return None,
            };
            let value = resolved(dictionary.get(key).ok()?)?;
            value
                .as_i64()
                .ok()
                .or_else(|| value.as_float().ok().map(|n| n as i64))
        };
        match resolved(element.get(b"A").ok()?)? {
            Object::Array(list) => list.iter().find_map(of),
            attributes => of(attributes),
        }
    }

    /// Records a table read from the tree on each page its rows are on. A
    /// row is of the page its first content is on, a row without content of
    /// the page of the row before it.
    fn table(&mut self, table: Table) {
        let mut by_page: Vec<(ObjectId, Vec<Row>)> = vec![];
        for (cells, head) in table.rows {
            let page = cells
                .iter()
                .find_map(|cell| cell.units.first().map(|(page, _)| *page))
                .or(by_page.last().map(|(page, _)| *page));
            let Some(page) = page else { continue };
            match by_page.last_mut() {
                Some((last, rows)) if *last == page => rows.push((cells, head)),
                _ => by_page.push((page, vec![(cells, head)])),
            }
        }
        for (page, rows) in by_page {
            let width = rows
                .iter()
                .map(|(cells, _)| cells.iter().map(|cell| cell.columns).sum::<usize>())
                .max()
                .unwrap_or(0);
            if width == 0 || (width < 2 && rows.len() < 2) {
                continue;
            }
            let leading = |of: &dyn Fn(&Row) -> bool| {
                let count = rows.iter().take_while(|row| of(row)).count();
                (count < rows.len())
                    .then_some(count)
                    .filter(|count| *count > 0)
            };
            let header_rows = leading(&|(_, head)| *head)
                .or_else(|| {
                    leading(&|(cells, _)| !cells.is_empty() && cells.iter().all(|c| c.heading))
                })
                .unwrap_or(0);
            let rows = rows
                .into_iter()
                .map(|(cells, _)| {
                    cells
                        .into_iter()
                        .map(|cell| MarkedCell {
                            units: cell
                                .units
                                .into_iter()
                                .filter(|(of, _)| *of == page)
                                .map(|(_, unit)| unit)
                                .collect(),
                            columns: cell.columns,
                            rows: cell.rows,
                        })
                        .collect()
                })
                .collect();
            self.tags
                .pages
                .entry(page)
                .or_default()
                .tables
                .push(Marked { rows, header_rows });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    const FIRST: ObjectId = (901, 0);
    const SECOND: ObjectId = (902, 0);

    /// An element `role` of `kids` on the page it is put in.
    fn element(role: &str, kids: Vec<Object>) -> Object {
        dictionary! { "S" => role, "K" => kids }.into()
    }

    fn with(element: Object, key: &str, value: impl Into<Object>) -> Object {
        let Object::Dictionary(mut dictionary) = element else {
            panic!("no element")
        };
        dictionary.set(key, value);
        dictionary.into()
    }

    /// A tagged document whose structure tree holds `kids`, on the first
    /// page where they name none.
    fn document(kids: Vec<Object>) -> Pdf {
        let mut doc = Pdf::with_version("1.7");
        let top = with(element("Document", kids), "Pg", FIRST);
        let roles = dictionary! { "Heading9" => "Midashi", "Midashi" => "H1" };
        let root = doc.add_object(dictionary! { "K" => top, "RoleMap" => roles });
        let catalog = doc.add_object(dictionary! {
            "MarkInfo" => dictionary! { "Marked" => true }, "StructTreeRoot" => root,
        });
        doc.trailer.set("Root", catalog);
        doc
    }

    /// `doc` with `kids` as the whole of its structure tree.
    fn rooted(mut doc: Pdf, kids: Vec<Object>) -> Pdf {
        let root = doc.add_object(dictionary! { "K" => kids });
        doc.catalog_mut().unwrap().set("StructTreeRoot", root);
        doc
    }

    /// The unit of each MCID of the first page of a document of `kids`.
    fn units(kids: Vec<Object>) -> Vec<(i64, usize)> {
        let tags = read(&document(kids));
        tags.page(FIRST)
            .map(|page| page.units.iter().map(|(a, b)| (*a, *b)).collect())
            .unwrap_or_default()
    }

    /// The tables of a page as text: the units of the cells of a row parted
    /// by `|`, the rows by ` / `, `*` before a header row, and after `:` the
    /// columns and rows of a cell that spans others.
    fn shown(page: Option<&PageTags>) -> Vec<String> {
        let cell = |cell: &MarkedCell| {
            let units: Vec<String> = cell.units.iter().map(ToString::to_string).collect();
            let span = match (cell.columns, cell.rows) {
                (1, 1) => String::new(),
                (columns, rows) => format!(":{columns}x{rows}"),
            };
            format!("{}{span}", units.join(","))
        };
        let table = |table: &Marked| {
            let rows: Vec<String> = table
                .rows
                .iter()
                .enumerate()
                .map(|(n, row)| {
                    let head = if n < table.header_rows { "*" } else { "" };
                    let cells: Vec<String> = row.iter().map(cell).collect();
                    format!("{head}{}", cells.join("|"))
                })
                .collect();
            rows.join(" / ")
        };
        page.into_iter()
            .flat_map(|page| &page.tables)
            .map(table)
            .collect()
    }

    fn tables(kids: Vec<Object>) -> Vec<String> {
        shown(read(&document(kids)).page(FIRST))
    }

    fn cell(role: &str, mcid: i64) -> Object {
        element(role, vec![element("P", vec![mcid.into()])])
    }

    /// A row of two cells marked `from` and the next.
    fn row(from: i64) -> Object {
        element("TR", vec![cell("TD", from), cell("TD", from + 1)])
    }

    #[test]
    fn what_a_paragraph_marks_is_one_unit() {
        let span = element("Span", vec![1.into()]);
        let headings = vec![
            element("H1", vec![3.into()]),
            element("Heading9", vec![4.into()]),
        ];
        assert_eq!(
            units(vec![
                element("P", vec![0.into(), span, 2.into()]),
                element("Sect", headings),
            ]),
            [(0, 0), (1, 0), (2, 0), (3, 1), (4, 2)]
        );
    }

    /// Content in no paragraph is of no unit, and neither is that of a form
    /// drawn on the page or an object such as an annotation.
    #[test]
    fn loose_content_and_content_of_forms_has_no_unit() {
        let marked =
            |mcid: i64| -> Object { dictionary! { "Type" => "MCR", "MCID" => mcid }.into() };
        let object = dictionary! { "Type" => "OBJR", "MCID" => 9 };
        let paragraph = vec![
            marked(1),
            with(marked(8), "Stm", Object::Reference((7, 0))),
            object.into(),
        ];
        assert_eq!(
            units(vec![
                element("Span", vec![0.into()]),
                element("P", paragraph),
            ]),
            [(1, 0)]
        );
    }

    #[test]
    fn the_paragraphs_of_a_list_item_are_its_text() {
        let item = |from: i64| {
            let body = vec![
                element("P", vec![(from + 1).into()]),
                element("P", vec![(from + 2).into()]),
            ];
            let label = element("Lbl", vec![from.into()]);
            element("LI", vec![label, element("LBody", body)])
        };
        assert_eq!(
            units(vec![element("L", vec![item(0), item(3)])]),
            [(0, 0), (1, 0), (2, 0), (3, 1), (4, 1), (5, 1)]
        );
    }

    #[test]
    fn a_table_is_read_with_its_head_and_spans() {
        let attributes: Vec<Object> = vec![
            dictionary! { "O" => "Layout", "Width" => 5 }.into(),
            dictionary! { "O" => "Table", "ColSpan" => 2.0, "RowSpan" => 3 }.into(),
        ];
        let wide = with(cell("TD", 2), "A", attributes);
        let body = vec![
            element("TR", vec![wide]),
            element("TR", vec![cell("TD", 3), element("TD", vec![])]),
        ];
        let parts = vec![element("THead", vec![row(0)]), element("TBody", body)];
        assert_eq!(tables(vec![element("Table", parts)]), ["*0|1 / 2:2x3 / 3|"]);
    }

    /// Without a head, the leading rows of heading cells alone are it; a
    /// table of nothing else has none.
    #[test]
    fn rows_of_heading_cells_head_a_table() {
        let heads = element("TR", vec![cell("TH", 0), cell("TH", 1)]);
        let mixed = element("TR", vec![cell("TH", 2), cell("TD", 3)]);
        assert_eq!(
            tables(vec![element("Table", vec![heads.clone(), mixed])]),
            ["*0|1 / 2|3"]
        );
        assert_eq!(tables(vec![element("Table", vec![heads])]), ["0|1"]);
        // One cell is no table.
        let one = element("TR", vec![cell("TD", 0)]);
        assert!(tables(vec![element("Table", vec![one])]).is_empty());
    }

    #[test]
    fn a_table_is_taken_on_each_page_its_rows_are_on() {
        let empty = element("TR", vec![element("TD", vec![]), element("TD", vec![])]);
        let rows = vec![row(0), with(row(0), "Pg", SECOND), empty];
        let tags = read(&document(vec![element("Table", rows)]));
        assert_eq!(shown(tags.page(FIRST)), ["0|1"]);
        assert_eq!(shown(tags.page(SECOND)), ["0|1 / |"]);
    }

    /// Nested tables and the sheets of a workbook are left to the rulings of
    /// the page; the text of their cells is still known.
    #[test]
    fn nested_tables_and_worksheets_are_left_to_the_page() {
        let holding = element("TD", vec![element("Table", vec![row(2)])]);
        let nested = vec![element("Table", vec![row(0), element("TR", vec![holding])])];
        assert!(tables(nested.clone()).is_empty());
        assert_eq!(units(nested).len(), 4);
        let sheet = vec![element(
            "Worksheet",
            vec![element("Table", vec![row(0), row(2)])],
        )];
        assert!(tables(sheet.clone()).is_empty());
        assert_eq!(units(sheet).len(), 4);
    }

    /// A cell as Chromium writes one of a table without a heading cell: no
    /// role, but the attributes of a cell.
    fn unnamed_cell(mcid: i64) -> Object {
        with(
            element("NonStruct", vec![element("P", vec![mcid.into()])]),
            "A",
            dictionary! { "O" => "Table", "ColSpan" => 1 },
        )
    }

    #[test]
    fn a_table_of_elements_without_a_role_is_told_by_its_cells() {
        let row = |from: i64| {
            element(
                "NonStruct",
                vec![unnamed_cell(from), unnamed_cell(from + 1)],
            )
        };
        assert_eq!(
            tables(vec![element("NonStruct", vec![row(0), row(2)])]),
            ["0|1 / 2|3"]
        );
        // Without the attributes it is text of the element around it.
        let plain = element("NonStruct", vec![0.into()]);
        assert_eq!(
            units(vec![element("P", vec![plain, 1.into()])]),
            [(0, 0), (1, 0)]
        );
    }

    /// An element of one kid names it alone, not in a list, and may refer to
    /// it.
    #[test]
    fn an_only_kid_is_told_as_one_of_a_list_is() {
        let mut doc = document(vec![]);
        let held = doc.add_object(unnamed_cell(0));
        let only =
            |kid: Object| -> Object { dictionary! { "S" => "NonStruct", "K" => kid }.into() };
        let table = element("NonStruct", vec![only(held.into()), only(unnamed_cell(1))]);
        let doc = rooted(doc, vec![with(table, "Pg", FIRST)]);
        assert_eq!(shown(read(&doc).page(FIRST)), ["0 / 1"]);
    }

    #[test]
    fn a_document_untagged_or_doubtful_has_no_tags() {
        let paragraph = || vec![element("P", vec![0.into()])];
        assert_eq!(units(paragraph()), [(0, 0)]);
        for info in [
            dictionary! {},
            dictionary! { "Marked" => false },
            dictionary! { "Marked" => true, "Suspects" => true },
        ] {
            let mut doc = document(paragraph());
            doc.catalog_mut().unwrap().set("MarkInfo", info);
            assert!(read(&doc).page(FIRST).is_none());
        }
        assert!(read(&Pdf::with_version("1.7")).page(FIRST).is_none());
    }

    /// A tree whose element holds itself, and one nested past the depth
    /// read, end.
    #[test]
    fn a_tree_without_an_end_is_read_once() {
        let mut doc = document(vec![]);
        let id = doc.new_object_id();
        let kids: Vec<Object> = vec![0.into(), id.into(), 1.into()];
        doc.set_object(id, dictionary! { "S" => "P", "Pg" => FIRST, "K" => kids });
        let tags = read(&rooted(doc, vec![id.into()]));
        assert_eq!(tags.page(FIRST).unwrap().units.len(), 2);
        let mut deep = element("P", vec![0.into()]);
        for _ in 0..MAX_DEPTH {
            deep = element("Sect", vec![deep]);
        }
        assert!(units(vec![deep]).is_empty());
    }
}
