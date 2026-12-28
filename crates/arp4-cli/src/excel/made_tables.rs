//! Tables made of ranges of cells (`make_table`). What the workbook's tables
//! are named, where those of a sheet are and what its cells hold are read
//! once for all the tables made.
use super::carried::{Carried, Placed};
use super::cell_objects::{Writing, bounds};
use super::*;
use foldhash::{HashMap, HashSet};

pub(super) const TABLE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/table";
/// The look of a table made without a style.
const TABLE_STYLE: &str = "TableStyleMedium2";

/// What a table is made on: the cells of a sheet and the tables it has.
struct TableSheet<'a> {
    cells: HashMap<&'a str, &'a Cell>,
    merges: Vec<&'a str>,
    merged: Placed,
    /// Its tables: their names and cells.
    tables: Vec<(String, String)>,
    placed: Placed,
}

/// The tables of the workbook while operations make more.
pub(super) struct Tables<'a> {
    /// The names in use, in lower case.
    names: HashSet<String>,
    last_id: u32,
    /// The numbers from which a free `Table<n>` and a free part are looked for.
    next_name: u32,
    next_part: u32,
    /// The tables of each table part, by the part: their names and cells.
    read: BTreeMap<String, (String, Option<String>)>,
    sheets: BTreeMap<String, TableSheet<'a>>,
    made: Vec<String>,
}

/// The filter of a worksheet, which its cells made a table take along.
pub(super) struct SheetFilter {
    pub(super) element: std::ops::Range<usize>,
    reference: String,
    /// The conditions, each with the column of the filter it is of.
    columns: Vec<(u32, String)>,
    /// How it sorts, which a table holds beside its filter.
    sort: String,
    /// It holds something of a later Excel, which a table is not given.
    extended: bool,
}

impl SheetFilter {
    pub(super) fn read(node: Node<'_, '_>) -> Result<Self> {
        let mut filter = Self {
            element: node.range(),
            reference: node.attribute("ref").unwrap_or_default().to_owned(),
            columns: vec![],
            sort: String::new(),
            extended: node
                .descendants()
                .any(|n| n.is_element() && n.tag_name().namespace() != Some(NS)),
        };
        for member in node.children().filter(Node::is_element) {
            if member.has_tag_name((NS, "filterColumn")) {
                let column = member
                    .attribute("colId")
                    .context("filterColumn without colId")?;
                filter.columns.push((column.parse()?, plain(member)));
            } else if member.has_tag_name((NS, "sortState")) {
                filter.sort = plain(member);
            }
        }
        Ok(filter)
    }

    /// The filter as that of a table over `area`: its conditions by the
    /// columns of the table, and how it sorts. None for one that lies apart
    /// from the table, and a refusal for one that reaches past it.
    fn within(&self, area: Area, range: &str) -> Result<Option<(String, &str)>> {
        let Ok(own) = Area::parse(&self.reference) else {
            return Ok(None);
        };
        if !super::cell_objects::meets(own, area) {
            return Ok(None);
        }
        let ((c0, c1, r0, r1), (f0, f1, h0, h1)) = (bounds(area), bounds(own));
        ensure!(
            r0 == h0 && h1 <= r1 && c0 <= f0 && f1 <= c1,
            "{range} meets the filter of the sheet over {0}, and a cell has one filter; make the table over the cells of the filter ({0}), or take the filter off in Excel and re-import",
            self.reference
        );
        ensure!(
            !self.extended,
            "the filter of the sheet over {} holds conditions of a later Excel, which a table made is not given; clear them in Excel and re-import",
            self.reference
        );
        let mut columns = String::new();
        for (column, text) in &self.columns {
            columns.push_str(&set_first(text, "colId", column + f0 - c0)?);
        }
        Ok(Some((columns, &self.sort)))
    }
}

/// `text` with the number `value` as the attribute `name` of its element.
fn set_first(text: &str, name: &str, value: u32) -> Result<String> {
    let end = text.find('>').context("invalid XML element")?;
    let (opening, rest) = text.split_at(end + 1);
    Ok(set_xml_attribute(opening, name, &value.to_string())? + rest)
}

/// The element `node` and those in it by their own names and attributes,
/// without the prefixes and extensions the part declares.
fn plain(node: Node<'_, '_>) -> String {
    let name = node.tag_name().name();
    let mut text = format!("<{name}");
    for attribute in node.attributes().filter(|a| a.namespace().is_none()) {
        text.push_str(&format!(
            r#" {}="{}""#,
            attribute.name(),
            xml_attr(attribute.value())
        ));
    }
    text.push('>');
    for member in node.children().filter(Node::is_element) {
        text.push_str(&plain(member));
    }
    text.push_str(&format!("</{name}>"));
    text
}

impl<'a> Tables<'a> {
    fn read(writing: &Writing<'a>) -> Result<Self> {
        // A table is named as no other table and no name of the workbook is.
        let mut names = HashSet::default();
        if let Some(workbook) = writing.text("xl/workbook.xml")? {
            let doc = xml(workbook.as_bytes())?;
            names.extend(
                child(doc.root_element(), "definedNames")
                    .into_iter()
                    .flat_map(|list| list.children())
                    .filter_map(|name| Some(name.attribute("name")?.to_lowercase())),
            );
        }
        let mut tables = Self {
            names,
            last_id: 0,
            next_name: 1,
            next_part: 1,
            read: BTreeMap::new(),
            sheets: BTreeMap::new(),
            made: vec![],
        };
        let parts: BTreeSet<&String> = writing
            .book
            .parts
            .keys()
            .chain(writing.patched.keys())
            .filter(|name| name.starts_with("xl/tables/") && name.ends_with(".xml"))
            .collect();
        for part in parts {
            let Some(text) = writing.text(part)? else {
                continue;
            };
            let doc = xml(text.as_bytes())?;
            let root = doc.root_element();
            for key in ["name", "displayName"] {
                tables
                    .names
                    .extend(root.attribute(key).map(str::to_lowercase));
            }
            tables.last_id = tables.last_id.max(
                root.attribute("id")
                    .and_then(|id| id.parse().ok())
                    .unwrap_or(0),
            );
            tables.read.insert(
                part.clone(),
                (
                    root.attribute("displayName").unwrap_or_default().to_owned(),
                    root.attribute("ref").map(str::to_owned),
                ),
            );
        }
        Ok(tables)
    }

    /// The sheet `part`, read when the first table is made on it.
    fn sheet(&mut self, writing: &Writing<'a>, part: &str) -> Result<&mut TableSheet<'a>> {
        if !self.sheets.contains_key(part) {
            let book = writing.book;
            let index = book
                .sheets
                .iter()
                .position(|sheet| sheet["part"] == part)
                .context("table sheet missing")?;
            let mut sheet = TableSheet {
                cells: book.cells[index]
                    .iter()
                    .map(|cell| (&*cell.address, cell))
                    .collect(),
                merges: vec![],
                merged: Placed::default(),
                tables: vec![],
                placed: Placed::default(),
            };
            for merge in book.sheets[index]["merges"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                sheet.merged.add(sheet.merges.len(), Area::parse(merge)?);
                sheet.merges.push(merge);
            }
            if let Some(rels) = writing.text(&relationships_part(part)?)? {
                let own: BTreeSet<String> = xml(rels.as_bytes())?
                    .root_element()
                    .children()
                    .filter(|n| n.attribute("Type") == Some(TABLE))
                    .filter_map(|n| relationship_target(part, n.attribute("Target")?).ok())
                    .collect();
                for table in &own {
                    if let Some((name, Some(cells))) = self.read.get(table) {
                        sheet.add(name, cells)?;
                    }
                }
            }
            self.sheets.insert(part.to_owned(), sheet);
        }
        self.sheets.get_mut(part).context("table sheet missing")
    }

    /// Declares the parts of the tables made.
    pub(super) fn write(self, writing: &mut Writing<'_>) -> Result<()> {
        if self.made.is_empty() {
            return Ok(());
        }
        const TYPES: &str = "[Content_Types].xml";
        let types = writing
            .text(TYPES)?
            .context("package without content types")?;
        // A part that is gone may still be declared.
        let doc = xml(types.as_bytes())?;
        let declared: HashSet<&str> = doc
            .root_element()
            .children()
            .filter_map(|n| n.attribute("PartName")?.strip_prefix('/'))
            .collect();
        let made: String = self
            .made
            .iter()
            .filter(|part| !declared.contains(part.as_str()))
            .map(|part| {
                format!(
                    r#"<Override PartName="/{part}" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/>"#
                )
            })
            .collect();
        writing.set(TYPES, append_xml_child(&types, &made)?);
        Ok(())
    }
}

impl TableSheet<'_> {
    fn add(&mut self, name: &str, cells: &str) -> Result<()> {
        self.placed.add(self.tables.len(), Area::parse(cells)?);
        self.tables.push((name.to_owned(), cells.to_owned()));
        Ok(())
    }

    /// The headings the row `row` gives the columns `c0` to `c1` of a table.
    fn headings(&self, (c0, c1): (u32, u32), row: u32) -> Result<Vec<&str>> {
        let mut headings = vec![];
        let mut known = HashSet::default();
        for column in c0..=c1 {
            let address = format!("{}{row}", column_name(column)?);
            let heading = self
                .cells
                .get(address.as_str())
                .filter(|cell| cell.formula.is_none())
                .and_then(|cell| cell.value.as_str())
                .filter(|text| !text.trim().is_empty() && !text.contains(['\n', '\r']));
            let Some(heading) = heading else {
                bail!(
                    "{address} is in the heading row of the table and holds no text of one line; give every column a heading first (documents values)"
                );
            };
            ensure!(
                known.insert(heading.to_lowercase()),
                "the heading {heading} is given to two columns of the table; headings differ"
            );
            headings.push(heading);
        }
        Ok(headings)
    }
}

impl Carried<'_, '_> {
    /// Where the rows and columns inserted and deleted after it (`later`)
    /// leave the cells `range` recorded as a table of the sheet `part`: with
    /// the rows written right under it, as the tables of the original take
    /// them in.
    pub(super) fn table_cells(
        &mut self,
        part: &str,
        range: &str,
        later: &[&StructuralOperation],
    ) -> Result<String> {
        let area = Area::parse(range)?;
        if later.is_empty() {
            return Ok(range.to_owned());
        }
        let tables = match &mut self.tables {
            Some(tables) => tables,
            none => none.insert(Tables::read(self.writing)?),
        };
        let sheet = tables.sheet(self.writing, part)?;
        let holds = |row: u32, (first, last): (u32, u32)| {
            (first..=last).any(|column| {
                column_name(column).is_ok_and(|column| {
                    sheet
                        .cells
                        .get(format!("{column}{row}").as_str())
                        .is_some_and(|cell| !cell.value.is_null() || cell.formula.is_some())
                })
            })
        };
        let what = "the table made of";
        TableMoves::new(area, later, what, false, holds)?
            .through(area)?
            .with_context(|| {
                format!(
                    "the rows or columns of the table made of {range} are deleted; take back the operation that makes the table or the one that deletes them (documents operations remove)"
                )
            })?
            .render()
    }

    /// Takes the name Excel keeps for the filter of the sheet `part` out of
    /// the workbook: a table's filter has none.
    fn forget_filter_name(&mut self, part: &str) -> Result<()> {
        const WORKBOOK: &str = "xl/workbook.xml";
        let book = self.writing.book;
        let sheet = book.sheets.iter().find(|sheet| sheet["part"] == part);
        let sheet = sheet.context("table sheet missing")?["name"].as_str();
        let text = self.writing.text(WORKBOOK)?.context("workbook missing")?;
        let doc = xml(text.as_bytes())?;
        let root = doc.root_element();
        let index = child(root, "sheets").and_then(|sheets| {
            sheets
                .children()
                .filter(Node::is_element)
                .position(|node| node.attribute("name") == sheet)
        });
        let Some((index, list)) = index.zip(child(root, "definedNames")) else {
            return Ok(());
        };
        let names: Vec<_> = list.children().filter(Node::is_element).collect();
        let own = names.iter().find(|name| {
            name.attribute("name") == Some("_xlnm._FilterDatabase")
                && name.attribute("localSheetId") == Some(index.to_string().as_str())
        });
        if let Some(own) = own {
            let gone = if names.len() == 1 { list } else { *own };
            let mut updated = text.clone();
            updated.replace_range(gone.range(), "");
            self.writing.set(WORKBOOK, updated);
        }
        Ok(())
    }

    /// Makes the cells `range` of the sheet `part` an Excel table: its first
    /// row gives the headings, which are texts that differ, and the rows
    /// under it its values. The table has a filter and the style `style`
    /// (Excel's medium style 2 when none is named, no style for `none`), and
    /// the name `name`, or the first `Table<n>` the workbook does not use. A
    /// filter the sheet has over those cells becomes the table's.
    pub(super) fn make_table(
        &mut self,
        part: &str,
        range: &str,
        name: Option<&str>,
        style: Option<&str>,
    ) -> Result<()> {
        let area = Area::parse(range)?;
        ensure!(
            area.columns.is_some() && area.rows.is_some() && !range.contains(' '),
            "a table is made of one range of cells, such as B3:E9"
        );
        let (c0, c1, r0, r1) = bounds(area);
        ensure!(
            r1 > r0,
            "a table has a row of headings and a row of values at least; {range} is one row"
        );
        let filter = match &self.sheet(part)?.filter {
            Some(filter) => filter
                .within(area, range)?
                .map(|(conditions, sort)| (conditions, sort.to_owned())),
            None => None,
        };
        let tables = match &mut self.tables {
            Some(tables) => tables,
            none => none.insert(Tables::read(self.writing)?),
        };
        let sheet = tables.sheet(self.writing, part)?;
        if let Some(merge) = sheet.merged.meeting(area).first() {
            bail!(
                "{range} holds the merged cells {}, which a table cannot hold; take the merge apart first (documents format --unmerge)",
                sheet.merges[*merge]
            );
        }
        let headings = sheet.headings((c0, c1), r0)?;
        if let Some(table) = sheet.placed.meeting(area).first() {
            let (name, cells) = &sheet.tables[*table];
            bail!("{range} meets the table {name} over {cells}; a cell is in one table");
        }
        let columns: String = headings
            .iter()
            .enumerate()
            .map(|(at, heading)| {
                format!(
                    r#"<tableColumn id="{}" name="{}"/>"#,
                    at + 1,
                    xml_attr(heading)
                )
            })
            .collect();
        let count = headings.len();
        let name = match name {
            Some(name) => {
                ensure!(
                    !tables.names.contains(&name.to_lowercase()),
                    "the workbook has a table or a defined name {name}; give another name"
                );
                name.to_owned()
            }
            None => loop {
                let name = format!("Table{}", tables.next_name);
                tables.next_name += 1;
                if !tables.names.contains(&name.to_lowercase()) {
                    break name;
                }
            },
        };
        let new = loop {
            let new = format!("xl/tables/table{}.xml", tables.next_part);
            tables.next_part += 1;
            if !self.writing.exists(&new) {
                break new;
            }
        };
        let look = match style {
            Some("none") => String::new(),
            style => format!(
                r#"<tableStyleInfo name="{}" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/>"#,
                style.unwrap_or(TABLE_STYLE)
            ),
        };
        let cells = format!("{}{r0}:{}{r1}", column_name(c0)?, column_name(c1)?);
        let (conditions, sort) = filter.clone().unwrap_or_default();
        let filtered = if conditions.is_empty() {
            format!(r#"<autoFilter ref="{cells}"/>{sort}"#)
        } else {
            format!(r#"<autoFilter ref="{cells}">{conditions}</autoFilter>{sort}"#)
        };
        tables.last_id += 1;
        self.writing.set(
            &new,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><table xmlns="{NS}" id="{}" name="{name}" displayName="{name}" ref="{cells}" totalsRowShown="0">{filtered}<tableColumns count="{count}">{columns}</tableColumns>{look}</table>"#,
                tables.last_id,
                name = xml_attr(&name)
            ),
        );
        tables.names.insert(name.to_lowercase());
        tables.sheet(self.writing, part)?.add(&name, &cells)?;
        tables.made.push(new.clone());
        if filter.is_some() {
            self.sheet(part)?.filter_moved = true;
            self.forget_filter_name(part)?;
        }
        let target = relative_target(part, &new)?;
        let relationship = self.relations(part)?.add(TABLE, &target, false)?;
        self.sheet(part)?.add_table_part(&relationship)
    }
}
