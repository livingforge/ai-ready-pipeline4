//! The content of a document as a reader goes through it, whatever format
//! its original has: its pages in order, each the elements its content page
//! (the content contract) holds, a table laid out as rows under the keys of
//! its records. Markdown is written from it (`documents view --format md`),
//! and a new Word, Excel or PowerPoint file (`documents transform`): what
//! the content says and how it is arranged, not how the original looks.
mod markdown;
mod package;
mod sheet;
mod slides;
mod word;

use crate::document_body::{BodyElement, Content};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

pub use markdown::{Change, Options, markdown};

/// The formats a document is transformed to, as lowercase extensions.
pub const FORMATS: &[&str] = &["md", "docx", "xlsx", "pptx"];

/// A document as its content pages give it.
pub struct Document {
    pub id: String,
    /// The original's path in the project.
    pub source: String,
    pub pages: Vec<Page>,
    /// The original counts its dates from 1904.
    pub date1904: bool,
}

/// A page of the content: a sheet, a slide and its notes, a part of a Word
/// document, a page of a PDF.
pub struct Page {
    /// What a reader calls it: the sheet's name, `スライド 3`, `脚注`.
    pub label: String,
    /// The original hides it (a hidden sheet or slide).
    pub hidden: bool,
    pub blocks: Vec<Block>,
}

/// An element of a page.
pub enum Block {
    Text(Held),
    Formula(Held),
    Table(Table),
    Picture(Box<Picture>),
    Diagram(Diagram),
    Checkbox(Checkbox),
    /// A chart or a drawing, of which the content holds no value.
    Object(&'static str),
    Blank,
}

/// A value of the content, with what the content page alone does not tell of
/// it: whether it is a formula, and how its number format shows it.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Held {
    pub value: Value,
    pub formula: bool,
    /// The number format of its cell, but for the general one.
    pub format: Option<String>,
    /// The value as that format shows it, where a reader is told that.
    shown: Option<String>,
}

impl Held {
    /// The value as a content page gives it: a value alone, or one told by
    /// [`Held::mark`].
    pub(crate) fn of(value: &Value) -> Self {
        let Some(marked) = value.as_object() else {
            return Self {
                value: value.clone(),
                ..Self::default()
            };
        };
        let text = |key: &str| marked.get(key).and_then(Value::as_str).map(str::to_owned);
        Self {
            value: marked.get("value").cloned().unwrap_or_default(),
            formula: marked
                .get("formula")
                .is_some_and(|formula| *formula == true),
            format: text("format"),
            shown: text("shown"),
        }
    }

    /// The text `text`, of no format.
    pub(crate) fn string(text: impl Into<String>) -> Self {
        Self {
            value: Value::String(text.into()),
            ..Self::default()
        }
    }

    /// `value` with what is known of it, in the place a content page holds a
    /// value alone; no value of a page is an object.
    pub(crate) fn mark(
        value: Value,
        formula: bool,
        shown: Option<&(String, Option<String>)>,
    ) -> Value {
        if !formula && shown.is_none() {
            return value;
        }
        let (format, shown) = shown.map_or((None, None), |(f, s)| (Some(f), s.as_ref()));
        serde_json::json!({"value":value,"formula":formula,"format":format,"shown":shown})
    }

    /// What a reader is told: the value as its cell shows it, or else as
    /// text.
    pub fn text(&self) -> String {
        self.shown.clone().unwrap_or_else(|| plain(&self.value))
    }

    /// There is a text to tell.
    fn told(&self) -> bool {
        !self.text().is_empty()
    }
}

/// A heading over a column of a table.
pub struct Header {
    pub text: String,
    /// The heading itself, where nothing was added to it.
    pub own: Option<Held>,
}

/// A table: its title and notes, and its records as rows under `columns`.
pub struct Table {
    pub title: Option<Held>,
    pub notes: Vec<Held>,
    /// The heading records as the content writes them, upper first: each
    /// heading by its key, the name of the column it stands in or of the
    /// first and the last of those it is over (`B:C`), in the order of the
    /// columns.
    pub headings: Vec<Vec<(String, Held)>>,
    /// The name of each column, the key the records give its values, or
    /// nothing over the marks of a record.
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
}

/// A record of a table.
pub struct Row {
    /// How many records it is under: a record whose names head others is
    /// followed by them, one deeper.
    pub depth: usize,
    pub cells: Vec<Cell>,
}

/// A cell of a row.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Cell {
    pub held: Held,
    /// The value is a category's, written once over the records it heads
    /// and repeated here for a record after the first.
    pub repeated: bool,
}

/// What is read of a picture, or recorded of a group of drawings.
#[derive(Default)]
pub struct Picture {
    /// The image file, from the folder of the document's records.
    pub asset: Option<String>,
    pub kind: Option<String>,
    pub description: Option<String>,
    pub text: String,
    pub tables: Vec<Vec<Vec<String>>>,
    pub lines: Vec<Line>,
    /// A shape around others, with the shapes in it.
    pub contains: Vec<(String, Vec<String>)>,
    /// Nodes no line joins.
    pub nodes: Vec<String>,
    pub marks: Vec<String>,
    pub struck: Vec<String>,
    pub chart: Option<Chart>,
    /// Why no text was read of it.
    pub unread: Option<String>,
}

/// The values read of a chart.
pub struct Chart {
    pub kind: String,
    pub categories: Vec<String>,
    /// Each series: its name and its value in each category.
    pub series: Vec<(String, Vec<Value>)>,
}

/// A line as the content writes it (`A → B`), with the text on it.
pub struct Line {
    pub line: String,
    pub text: Option<String>,
}

/// Drawings joined by lines, grouped or enclosed by a shape.
pub struct Diagram {
    pub at: Option<String>,
    pub shapes: Vec<Shape>,
    pub lines: Vec<Line>,
}

pub struct Shape {
    pub key: String,
    /// The name of its geometry.
    pub kind: String,
    pub at: Option<String>,
    /// The key of the shape around it.
    pub inside: Option<String>,
    pub text: String,
}

pub struct Checkbox {
    pub text: String,
    /// Whether it is checked; none for one neither on nor off.
    pub checked: Option<bool>,
    pub linked_cell: Option<String>,
}

/// A value as text: a string as it is, null as nothing.
pub fn plain(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The text of a shape or label: a value, or its paragraphs, one a line.
fn paragraphs(value: &Value) -> String {
    match value {
        Value::Array(items) => items.iter().map(plain).collect::<Vec<_>>().join("\n"),
        other => plain(other),
    }
}

/// What a reader calls the page named `name` of an original of `format`.
pub fn page_label(format: &str, name: &str) -> String {
    use crate::document_source::{EXCEL_FORMATS, POWERPOINT_FORMATS, WORD_FORMATS};
    let numbered = |prefix: &str| name.strip_prefix(prefix).filter(|n| !n.is_empty());
    if EXCEL_FORMATS.contains(&format) {
        return name.to_owned();
    }
    if POWERPOINT_FORMATS.contains(&format) {
        if let Some(n) = numbered("slide-") {
            return format!("スライド {n}");
        }
        if let Some(n) = numbered("notes-") {
            return format!("スライド {n} のノート");
        }
    }
    if WORD_FORMATS.contains(&format) {
        if name == "document" {
            return "本文".to_owned();
        }
        for (prefix, label) in [
            ("header-", "ヘッダー"),
            ("footer-", "フッター"),
            ("footnotes-", "脚注"),
            ("endnotes-", "文末脚注"),
            ("comments-", "コメント"),
        ] {
            if numbered(prefix).is_some() {
                return label.to_owned();
            }
        }
    }
    if format == "pdf"
        && let Some(n) = numbered("page-")
    {
        return format!("ページ {n}");
    }
    name.to_owned()
}

/// The order a reader goes through the pages named `names` of an original
/// of `format` in, as places in `names`: the notes of a slide after it, and
/// the text of a Word document before its header, footer and notes.
pub fn page_order(format: &str, names: &[&str]) -> Vec<usize> {
    use crate::document_source::{POWERPOINT_FORMATS, WORD_FORMATS};
    let mut order: Vec<usize> = (0..names.len()).collect();
    if POWERPOINT_FORMATS.contains(&format) {
        let slide = |name: &str| -> Option<(u64, u8)> {
            if let Some(n) = name.strip_prefix("slide-") {
                return Some((n.parse().ok()?, 0));
            }
            Some((name.strip_prefix("notes-")?.parse().ok()?, 1))
        };
        // The slides in the order of the show, each followed by its notes.
        let shown: Vec<u64> = names
            .iter()
            .filter_map(|name| slide(name).filter(|(_, notes)| *notes == 0))
            .map(|(n, _)| n)
            .collect();
        let place = |n: u64| shown.iter().position(|s| *s == n).unwrap_or(usize::MAX);
        order.sort_by_key(|&i| match slide(names[i]) {
            Some((n, notes)) => (place(n), notes, i),
            None => (usize::MAX, 2, i),
        });
    } else if WORD_FORMATS.contains(&format) {
        order.sort_by_key(|&i| (names[i] != "document", i));
    }
    order
}

/// The page a content page gives: its elements as blocks, and after them
/// what it reads of the pictures no element is written for.
pub(crate) fn page(label: String, hidden: bool, content: Content) -> Result<Page> {
    let mut blocks = Vec::with_capacity(content.elements.len());
    for element in content.elements {
        blocks.push(block(element)?);
    }
    for visual in content
        .fields
        .get("visuals")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(read) = visual.get("image").or(visual.get("diagram")) {
            blocks.push(Block::Picture(Box::new(picture(read))));
        }
    }
    Ok(Page {
        label,
        hidden,
        blocks,
    })
}

fn block(element: BodyElement) -> Result<Block> {
    let value = element.value;
    Ok(match element.kind {
        "text" => Block::Text(Held::of(&value)),
        "formula" => Block::Formula(Held::of(&value)),
        "table" => Block::Table(table(value)?),
        "blank" => Block::Blank,
        "image" if value.is_object() => Block::Picture(Box::new(picture(&value))),
        "image" => Block::Object("image"),
        "chart" => Block::Object("chart"),
        "drawing" => Block::Object("drawing"),
        "diagram" => Block::Diagram(Diagram {
            at: value["at"].as_str().map(str::to_owned),
            shapes: value["shapes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|shape| Shape {
                    key: plain(&shape["id"]),
                    kind: plain(&shape["shape"]),
                    at: shape["at"].as_str().map(str::to_owned),
                    inside: shape["in"].as_str().map(str::to_owned),
                    text: paragraphs(&shape["text"]),
                })
                .collect(),
            lines: lines(&value["lines"]),
        }),
        "checkbox" => Block::Checkbox(Checkbox {
            text: paragraphs(&value["text"]),
            checked: value["checked"].as_bool(),
            linked_cell: value["linked_cell"].as_str().map(str::to_owned),
        }),
        other => bail!("unknown element type: {other}"),
    })
}

fn lines(value: &Value) -> Vec<Line> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|line| match line.as_str() {
            Some(text) => Line {
                line: text.to_owned(),
                text: None,
            },
            None => Line {
                line: plain(&line["line"]),
                text: Some(paragraphs(&line["text"])).filter(|text| !text.is_empty()),
            },
        })
        .collect()
}

/// What the content writes of a picture, or of a group of drawings.
fn picture(read: &Value) -> Picture {
    let strings = |value: &Value| -> Vec<String> {
        value.as_array().into_iter().flatten().map(plain).collect()
    };
    // The relations the structure interpretation recorded stand for the
    // lines read by machine.
    let graph = &read["graph"];
    let mut joined = lines(&graph["edges"]);
    if joined.is_empty() {
        joined = lines(&read["lines"]);
    }
    Picture {
        asset: read["asset"].as_str().map(str::to_owned),
        kind: read["kind"].as_str().map(str::to_owned),
        description: read["description"].as_str().map(str::to_owned),
        text: plain(&read["text"]),
        tables: read["tables"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|table| {
                table
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(&strings)
                    .collect()
            })
            .collect(),
        lines: joined,
        contains: read["contains"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|held| (plain(&held["in"]), strings(&held["shapes"])))
            .collect(),
        nodes: strings(&graph["nodes"]),
        marks: strings(&read["marks"]),
        struck: strings(&read["struck"]),
        chart: read["chart"].as_object().map(|chart| Chart {
            kind: plain(&chart["type"]),
            categories: strings(&chart["categories"]),
            series: chart["series"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|series| {
                    (
                        plain(&series["name"]),
                        series["values"].as_array().cloned().unwrap_or_default(),
                    )
                })
                .collect(),
        }),
        unread: read["unread"].as_str().map(str::to_owned),
    }
}

/// A node of a table's tree.
struct Node {
    values: Vec<(String, Held)>,
    marks: Vec<Held>,
    children: Vec<Node>,
}

/// The nodes of the list `list` of a table body, in which each record is
/// written out ([`crate::document_body::retold`]).
fn nodes(list: &Value) -> Result<Vec<Node>> {
    list.as_array()
        .context("table rows must be a list")?
        .iter()
        .map(|written| {
            let mut node = Node {
                values: vec![],
                marks: vec![],
                children: vec![],
            };
            for (key, value) in written.as_object().context("table node must be a map")? {
                match key.as_str() {
                    "marks" => {
                        node.marks = value
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(Held::of)
                            .collect()
                    }
                    "children" => node.children = nodes(value)?,
                    "fill_down" | "blank_records" => {
                        bail!("records written together must be written out")
                    }
                    _ => node
                        .values
                        .push((column_of(key).to_owned(), Held::of(value))),
                }
            }
            Ok(node)
        })
        .collect()
}

/// Whether `name` is the name of a column of a sheet: `A`, `AB`.
fn column_named(name: &str) -> bool {
    !name.is_empty() && name.len() <= 3 && name.bytes().all(|b| b.is_ascii_uppercase())
}

/// The column a key of a record names: the key, or the name of the column
/// before the heading of a value stacked under another in it (`C(物理名)`).
fn column_of(key: &str) -> &str {
    key.strip_suffix(')')
        .and_then(|rest| rest.split_once('('))
        .map(|(column, _)| column)
        .filter(|column| column_named(column))
        .unwrap_or(key)
}

/// Names the columns the keys of the table body `table` are of by `letters`,
/// which has the letters of each whose key is not where it stands now: a
/// table keeps the key of a column wherever the operations move it.
pub(crate) fn name_columns(table: &mut Value, letters: &foldhash::HashMap<&str, String>) {
    let named = |key: &str| {
        // The column of a value stacked under another in it is told before
        // the heading (`C(物理名)`), a heading over several by both its ends.
        let (columns, stacked) = key.split_at(key.find('(').unwrap_or(key.len()));
        let columns: Vec<&str> = columns
            .split(':')
            .map(|column| letters.get(column).map_or(column, String::as_str))
            .collect();
        format!("{}{stacked}", columns.join(":"))
    };
    fn rename(node: &mut Value, named: &impl Fn(&str) -> String) {
        if let Some(members) = node.as_object_mut() {
            *members = std::mem::take(members)
                .into_iter()
                .map(|(key, value)| match key.as_str() {
                    "marks" | "children" => (key, value),
                    _ => (named(&key), value),
                })
                .collect();
            if let Some(Value::Array(children)) = members.get_mut("children") {
                children.iter_mut().for_each(|node| rename(node, named));
            }
        }
    }
    match table.get_mut("columns") {
        Some(Value::Array(records)) => records.iter_mut().for_each(|node| rename(node, &named)),
        Some(record) => rename(record, &named),
        None => {}
    }
    if let Some(Value::Array(rows)) = table.get_mut("rows") {
        rows.iter_mut().for_each(|node| rename(node, &named));
    }
}

/// The order of the names of columns: `B` before `AA`.
fn by_column(a: &str, b: &str) -> std::cmp::Ordering {
    (a.len(), a).cmp(&(b.len(), b))
}

/// The first and the last column the key of a heading names: `B:C`, or `B`
/// for a heading over its own column alone.
fn heading_span(key: &str) -> (&str, &str) {
    key.split_once(':').unwrap_or((key, key))
}

/// Whether the heading of `key` is over the column named `column`.
fn heading_over(key: &str, column: &str) -> bool {
    let (first, last) = heading_span(key);
    by_column(first, column).is_le() && by_column(column, last).is_le()
}

/// The table the table body `body` gives: its tree laid out as rows, each
/// value under the key its record gives it. A node holding none of the keys
/// of the nodes under it is a category, and its values are repeated in the
/// rows of those nodes; any other node with nodes under it is a row of its
/// own, followed by theirs, each of which repeats the values it holds
/// before the first of their own, as a name merged down the records it
/// heads.
fn table(body: Value) -> Result<Table> {
    let record = |heading: &serde_json::Map<String, Value>| {
        let mut heading: Vec<(String, Held)> = heading
            .iter()
            .map(|(key, value)| (key.clone(), Held::of(value)))
            .collect();
        heading.sort_by(|a, b| by_column(heading_span(&a.0).0, heading_span(&b.0).0));
        heading
    };
    let headings: Vec<Vec<(String, Held)>> = match body.get("columns") {
        Some(Value::Object(heading)) => vec![record(heading)],
        Some(Value::Array(records)) => records
            .iter()
            .filter_map(Value::as_object)
            .map(record)
            .collect(),
        _ => vec![],
    };
    let tree = nodes(&body["rows"])?;
    let mut used = std::collections::BTreeSet::new();
    fn collect<'a>(list: &'a [Node], used: &mut std::collections::BTreeSet<&'a str>) {
        for node in list {
            used.extend(node.values.iter().map(|(key, _)| key.as_str()));
            collect(&node.children, used);
        }
    }
    collect(&tree, &mut used);
    // The columns: those the records give values, and the column of each
    // heading of the last heading record over none of them, which keeps its
    // place; in the order of their names, any other key after them.
    let mut keys: Vec<String> = used.iter().map(|key| (*key).to_owned()).collect();
    for (key, _) in headings.last().into_iter().flatten() {
        if !used.iter().any(|column| heading_over(key, column)) {
            keys.push(heading_span(key).0.to_owned());
        }
    }
    keys.sort_by(|a, b| match (column_named(a), column_named(b)) {
        (true, true) => by_column(a, b),
        (a_named, b_named) => b_named.cmp(&a_named).then(a.cmp(b)),
    });
    keys.dedup();
    let marks = {
        fn most(list: &[Node]) -> usize {
            list.iter()
                .map(|node| node.marks.len().max(most(&node.children)))
                .max()
                .unwrap_or(0)
        }
        most(&tree)
    };
    let width = keys.len() + marks;
    fn holds(list: &[Node], key: &str) -> bool {
        list.iter()
            .any(|node| node.values.iter().any(|(k, _)| k == key) || holds(&node.children, key))
    }
    /// A value the rows under a node take from over them: its column, the
    /// node it is of, and whether it is the value of a record, which a
    /// record under it takes only before its own first value, as the cell
    /// of a name merged down the records it heads.
    #[derive(Clone)]
    struct Over {
        at: usize,
        value: Held,
        origin: usize,
        leading: bool,
    }
    struct Laid<'a> {
        keys: &'a [String],
        width: usize,
        rows: Vec<Row>,
        /// The node each cell of each row takes its value from over it.
        origins: Vec<Vec<Option<usize>>>,
        nodes: usize,
    }
    fn lay(list: Vec<Node>, depth: usize, over: &[Over], laid: &mut Laid<'_>) {
        for node in list {
            let category = !node.children.is_empty()
                && node.marks.is_empty()
                && !node
                    .values
                    .iter()
                    .any(|(key, _)| holds(&node.children, key));
            let placed: Vec<(usize, Held)> = node
                .values
                .iter()
                .filter_map(|(key, value)| {
                    Some((laid.keys.iter().position(|k| k == key)?, value.clone()))
                })
                .collect();
            laid.nodes += 1;
            let origin = laid.nodes;
            // What the nodes under this one take from over them: what this
            // one takes, but for the columns it holds itself.
            let mut under: Vec<Over> = over
                .iter()
                .filter(|o| !placed.iter().any(|(at, _)| *at == o.at))
                .cloned()
                .collect();
            under.extend(placed.iter().map(|(at, value)| Over {
                at: *at,
                value: value.clone(),
                origin,
                leading: !category,
            }));
            if category {
                lay(node.children, depth, &under, laid);
                continue;
            }
            let first = placed.iter().map(|(at, _)| *at).min().unwrap_or(0);
            let mut cells = vec![Cell::default(); laid.width];
            let mut origins = vec![None; laid.width];
            let mut headed = false;
            for o in over.iter().filter(|o| !o.leading || o.at < first) {
                cells[o.at].held = o.value.clone();
                origins[o.at] = Some(o.origin);
                headed |= o.leading;
            }
            for (at, value) in placed {
                cells[at].held = value;
                origins[at] = (!node.children.is_empty()).then_some(origin);
            }
            for (n, mark) in node.marks.into_iter().enumerate() {
                cells[laid.keys.len() + n].held = mark;
            }
            // A record told by the name over it stands beside the record
            // of that name, not under it.
            let depth = if headed {
                depth.saturating_sub(1)
            } else {
                depth
            };
            laid.rows.push(Row { depth, cells });
            laid.origins.push(origins);
            lay(node.children, depth + 1, &under, laid);
        }
    }
    let mut laid = Laid {
        keys: &keys,
        width,
        rows: vec![],
        origins: vec![],
        nodes: 0,
    };
    lay(tree, 0, &[], &mut laid);
    let Laid {
        mut rows, origins, ..
    } = laid;
    // A value taken from over a row repeats the cell above it where that
    // cell holds the value of the same node.
    for (n, taken) in origins.windows(2).enumerate() {
        for (cell, (above, own)) in rows[n + 1]
            .cells
            .iter_mut()
            .zip(taken[0].iter().zip(&taken[1]))
        {
            cell.repeated = own.is_some() && above == own;
        }
    }
    let mut columns = keys;
    columns.resize(width, String::new());
    ensure!(
        rows.iter().all(|row| row.cells.len() == columns.len()),
        "table rows must be as wide as the columns"
    );
    Ok(Table {
        title: body.get("title").map(Held::of).filter(Held::told),
        notes: body["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(Held::of)
            .filter(Held::told)
            .collect(),
        headings,
        columns,
        rows,
    })
}

impl Table {
    /// The headings over the columns, none for a table of no heading
    /// record, whose columns only their names tell.
    pub fn headed(&self) -> Option<Vec<Header>> {
        (!self.headings.is_empty()).then(|| self.headers())
    }

    /// The text over each column: the heading over it in the lowest heading
    /// record with one, followed by the name of the column where several
    /// columns have that text (`備考(B)`), after the upper headings over it
    /// in a table of several heading records (`4月 / 売上`); an upper heading
    /// over none is the one before it, as a heading merged over columns is
    /// written once. A column no heading is over is named by its name.
    pub fn headers(&self) -> Vec<Header> {
        let over_column = |record: &[(String, Held)], column: &str| -> Option<Held> {
            record
                .iter()
                .find(|(key, _)| heading_over(key, column))
                .map(|(_, held)| held.clone())
                .filter(Held::told)
        };
        // The heading of each column and the heading record it is in.
        let own: Vec<Option<(usize, Held)>> = self
            .columns
            .iter()
            .map(|column| {
                if column.is_empty() {
                    return None;
                }
                (0..self.headings.len())
                    .rev()
                    .find_map(|at| Some((at, over_column(&self.headings[at], column)?)))
            })
            .collect();
        // How many columns have each text over them.
        let mut shared: std::collections::HashMap<String, usize> = Default::default();
        for (_, held) in own.iter().flatten() {
            *shared.entry(held.text()).or_default() += 1;
        }
        self.columns
            .iter()
            .zip(&own)
            .map(|(column, own_heading)| {
                let Some((at, held)) = own_heading else {
                    return Header {
                        text: column.clone(),
                        own: None,
                    };
                };
                let text = held.text();
                let mut parts: Vec<String> = vec![];
                for record in &self.headings[..*at] {
                    let over = over_column(record, column)
                        .map(|held| held.text())
                        .or_else(|| {
                            record
                                .iter()
                                .rev()
                                .find(|(key, _)| by_column(heading_span(key).0, column).is_le())
                                .map(|(_, held)| held.text())
                                .filter(|text| !text.is_empty())
                        });
                    if let Some(over) = over
                        && parts.last() != Some(&over)
                        && over != text
                    {
                        parts.push(over);
                    }
                }
                if shared[&text] > 1 {
                    parts.push(format!("{text}({column})"));
                } else if parts.is_empty() {
                    return Header {
                        text,
                        own: Some(held.clone()),
                    };
                } else {
                    parts.push(text);
                }
                Header {
                    text: parts.join(" / "),
                    own: None,
                }
            })
            .collect()
    }

    /// The formulas of the table, each of which a new file holds as text: a
    /// value repeated down the records it heads counts once.
    fn formulas(&self) -> usize {
        let described = self.title.iter().chain(&self.notes);
        let headings = self.headings.iter().flatten().map(|(_, held)| held);
        let cells = self.rows.iter().flat_map(|row| &row.cells);
        described
            .chain(headings)
            .chain(cells.filter(|cell| !cell.repeated).map(|cell| &cell.held))
            .filter(|held| held.formula)
            .count()
    }
}

/// What a transformation to a format leaves out or writes otherwise than
/// the content holds it, each named once with how often.
#[derive(Default)]
pub struct Losses(Vec<(&'static str, &'static str, usize)>);

impl Losses {
    fn add(&mut self, code: &'static str, message: &'static str) {
        self.add_many(code, message, 1);
    }

    fn add_many(&mut self, code: &'static str, message: &'static str, count: usize) {
        match self.0.iter_mut().find(|(c, _, _)| *c == code) {
            _ if count == 0 => {}
            Some(found) => found.2 += count,
            None => self.0.push((code, message, count)),
        }
    }

    /// What every format leaves out of `block`, or holds otherwise. Markdown
    /// (`markdown`) writes a formula as code, as the content holds it, and
    /// names a picture; the others tell the pictures they place themselves.
    fn add_block(&mut self, block: &Block, markdown: bool) {
        let formulas = match block {
            Block::Formula(_) => 1,
            Block::Table(table) => table.formulas(),
            _ => 0,
        };
        if !markdown {
            self.add_many(
                "formula_as_text",
                "a formula is written as its text: the cells it names are not where the original has them",
                formulas,
            );
        }
        match block {
            Block::Picture(picture) if markdown && picture.asset.is_some() => self.add(
                "picture_left_out",
                "a picture is named and not held in the Markdown; what is read of it is written",
            ),
            Block::Diagram(_) => self.add(
                "diagram_as_text",
                "the shapes of a diagram are written as a list of their texts and the lines joining them, not drawn",
            ),
            Block::Object("drawing") => {
                self.add("drawing_left_out", "a drawing holding no text is left out")
            }
            Block::Object(_) => self.add(
                "object_left_out",
                "a chart or a picture the content reads nothing of is left out",
            ),
            _ => {}
        }
    }

    pub fn to_value(&self) -> Value {
        self.0
            .iter()
            .map(|(code, message, count)| {
                serde_json::json!({"code":code,"count":count,"message":message})
            })
            .collect()
    }
}

/// A document written in another format, with what the format left out.
pub struct Written {
    pub bytes: Vec<u8>,
    pub losses: Losses,
}

/// `document` written as a file of `format`, one of [`FORMATS`]; the
/// images it names are read from `assets`, the folder of its records.
pub fn write(document: &Document, format: &str, assets: &std::path::Path) -> Result<Written> {
    let mut losses = Losses::default();
    let bytes = match format {
        "md" => markdown(document, None).into_bytes(),
        "docx" => word::write(document, assets, &mut losses)?,
        "xlsx" => sheet::write(document, &mut losses)?,
        "pptx" => slides::write(document, assets, &mut losses)?,
        other => bail!(
            "a document is not transformed to {other}; the formats are {}",
            FORMATS.join(", ")
        ),
    };
    for block in document.pages.iter().flat_map(|page| &page.blocks) {
        losses.add_block(block, format == "md");
    }
    Ok(Written { bytes, losses })
}

/// The lines of the text of a picture as cells: a tab parts the cells of
/// a line.
fn picture_rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .map(|line| line.split('\t').collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn table_of(body: Value) -> Table {
        table(body).unwrap()
    }

    fn texts(table: &Table) -> Vec<Vec<String>> {
        table
            .rows
            .iter()
            .map(|row| row.cells.iter().map(|cell| cell.held.text()).collect())
            .collect()
    }

    fn heads(table: &Table) -> Vec<String> {
        table.headers().into_iter().map(|head| head.text).collect()
    }

    /// The columns the operations move are named by the letters they have
    /// then, in their order, whatever holds their keys.
    #[test]
    fn a_table_names_its_columns_where_the_operations_leave_them() {
        // D is moved before B, and a column is inserted at the end.
        let letters = [("D", "B"), ("B", "C"), ("C", "D"), ("add-1", "E")]
            .map(|(key, letter)| (key, letter.to_owned()));
        let mut body = json!({"columns":[{"A":"品","B:C":"数"},{"B":"今","C":"次"}],
        "rows":[{"A":"甲","marks":["△"],"children":[
            {"B":1,"C(物理名)":"next","D":3,"add-1":"新"}]}]});
        name_columns(&mut body, &letters.into_iter().collect());
        assert_eq!(
            body,
            json!({"columns":[{"A":"品","C:D":"数"},{"C":"今","D":"次"}],
            "rows":[{"A":"甲","marks":["△"],"children":[
                {"C":1,"D(物理名)":"next","B":3,"E":"新"}]}]})
        );
        let mut single = json!({"columns":{"A":"品","B":"数"},"rows":[{"A":"甲","B":1,"D":2}]});
        name_columns(
            &mut single,
            &[("D", "B".to_owned()), ("B", "C".to_owned())]
                .into_iter()
                .collect(),
        );
        let table = table_of(single);
        assert_eq!(heads(&table), ["品", "B", "数"]);
        assert_eq!(texts(&table), [["甲", "2", "1"]]);
    }

    #[test]
    fn a_category_is_repeated_over_the_records_it_heads() {
        let table = table_of(json!({"columns":{"A":"区分","B":"項目名","C":"型"},"rows":[
            {"A":"ヘッダ","children":[{"B":"得意先コード","C":"CHAR(5)"},{"B":"得意先名"}]},
            {"A":"明細","children":[{"B":"数量","C":"NUMBER(7)"}]}]}));
        assert_eq!(table.columns, ["A", "B", "C"]);
        assert_eq!(heads(&table), ["区分", "項目名", "型"]);
        assert_eq!(
            texts(&table),
            [
                ["ヘッダ", "得意先コード", "CHAR(5)"],
                ["ヘッダ", "得意先名", ""],
                ["明細", "数量", "NUMBER(7)"]
            ]
        );
        let repeated: Vec<bool> = table.rows.iter().map(|row| row.cells[0].repeated).collect();
        assert_eq!(repeated, [false, true, false]);
    }

    #[test]
    fn a_record_under_a_name_merged_down_repeats_it() {
        let table = table_of(
            json!({"columns":{"A":"ID","B":"相手先","C":"方向","D":"周期"},"rows":[
            {"A":"IF001","B":"EDI","C":"受信","D":"15分","children":[{"C":"送信"}]},
            {"A":"IF002","B":"物流","C":"送信","D":"日次"}]}),
        );
        assert_eq!(
            texts(&table),
            [
                ["IF001", "EDI", "受信", "15分"],
                ["IF001", "EDI", "送信", ""],
                ["IF002", "物流", "送信", "日次"]
            ]
        );
        let repeated: Vec<Vec<bool>> = table
            .rows
            .iter()
            .map(|row| row.cells.iter().map(|cell| cell.repeated).collect())
            .collect();
        assert_eq!(repeated[1], [true, true, false, false]);
        assert!(repeated[0].iter().chain(&repeated[2]).all(|r| !r));
        assert!(table.rows.iter().all(|row| row.depth == 0));
    }

    #[test]
    fn a_record_heading_others_is_a_row_followed_by_theirs() {
        let table = table_of(json!({"columns":{"A":"作業","B":"工数"},"rows":[
            {"A":"設計","B":10,"children":[{"A":"基本設計","B":4,"marks":["+"]}]}]}));
        assert_eq!(table.columns, ["A", "B", ""]);
        assert_eq!(heads(&table), ["作業", "工数", ""]);
        assert_eq!(texts(&table), [["設計", "10", ""], ["基本設計", "4", "+"]]);
        assert_eq!(
            table.rows.iter().map(|row| row.depth).collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn columns_stand_in_the_order_of_their_names_under_the_headings_over_them() {
        // Two columns headed 備考, D headed by nothing, E by a heading no
        // record gives a value, AA by none.
        let table = table_of(
            json!({"columns":{"A":"備考","B":"名前","C":"備考","D":null,"E":"空"},
            "rows":[{"AA":"z","A":"a","B":"n","C":"c","D":"d"}]}),
        );
        assert_eq!(table.columns, ["A", "B", "C", "D", "E", "AA"]);
        assert_eq!(
            heads(&table),
            ["備考(A)", "名前", "備考(C)", "D", "空", "AA"]
        );
        assert_eq!(texts(&table), [["a", "n", "c", "d", "", "z"]]);
        // A heading over two columns heads each.
        let merged = table_of(json!({"columns":{"B:C":"データ項目ID","D":"データ項目"},
            "rows":[{"B":"003","C":"00001","D":"市区町村コード"}]}));
        assert_eq!(
            heads(&merged),
            ["データ項目ID(B)", "データ項目ID(C)", "データ項目"]
        );
        // An upper heading is over the columns it spans, or else over those
        // after it up to the next.
        let upper = table_of(
            json!({"columns":[{"A:B":"4月","C":"5月"},{"A":"売上","B":"原価","C":"計"}],
            "rows":[{"A":1,"B":2,"C":3}]}),
        );
        assert_eq!(heads(&upper), ["4月 / 売上", "4月 / 原価", "5月 / 計"]);
        let unspanned = table_of(
            json!({"columns":[{"A":"4月","C":"5月"},{"A":"売上","B":"原価","C":"計"}],
            "rows":[{"A":1,"B":2,"C":3}]}),
        );
        assert_eq!(heads(&unspanned), heads(&upper));
        // A value under a heading stacked in its column is of that column,
        // which the lower heading heads; a column headed only above is
        // headed by that.
        let stacked = table_of(json!({"columns":[{"B":"No","C":"論理名"},{"C":"物理名"}],
            "rows":[{"B":1,"C":"受注番号"},{"C(物理名)":"ORDER_NO"}]}));
        assert_eq!(stacked.columns, ["B", "C"]);
        assert_eq!(texts(&stacked), [["1", "受注番号"], ["", "ORDER_NO"]]);
        assert_eq!(heads(&stacked), ["No", "論理名 / 物理名"]);
    }

    #[test]
    fn the_pages_of_a_deck_are_read_slide_by_slide_with_their_notes() {
        let names = ["slide-1", "slide-2", "notes-1", "slide-10", "notes-10"];
        let order: Vec<&str> = page_order("pptx", &names)
            .into_iter()
            .map(|i| names[i])
            .collect();
        assert_eq!(
            order,
            ["slide-1", "notes-1", "slide-2", "slide-10", "notes-10"]
        );
        assert_eq!(page_label("pptx", "notes-10"), "スライド 10 のノート");
        assert_eq!(page_label("xlsx", "notes-10"), "notes-10");
        let names = ["header-1", "document", "footnotes-2"];
        assert_eq!(page_order("docx", &names), [1, 0, 2]);
        assert_eq!(page_label("docx", "document"), "本文");
    }

    use std::io::Read as _;

    /// A page holding a picture of everything read of one, and a diagram.
    fn pictured(asset: &str) -> Document {
        let read = picture(&json!({
            "asset":asset,"kind":"diagram","description":"受注の流れ",
            "text":"項目\t値\n数量\t5",
            "lines":["読み取り → 線"],
            "graph":{"edges":["検品 → 出荷",{"line":"受付 → 検品","text":["承認","後"]}],"nodes":["倉庫"]},
            "contains":[{"in":"本社","shapes":["受付","検品"]}],
            "marks":["○"],"struck":["旧版"],
            "chart":{"type":"bar","categories":["4月","5月"],"series":[{"name":"売上","values":[10]}]},
            "unread":"小さすぎる"}));
        let shape = |key: &str, text: &str, inside: Option<&str>| Shape {
            key: key.to_owned(),
            kind: "rect".to_owned(),
            at: None,
            inside: inside.map(str::to_owned),
            text: text.to_owned(),
        };
        let diagram = Diagram {
            at: Some("B2".to_owned()),
            shapes: vec![
                shape("s1", "申請\n受付", Some("s3")),
                shape("s2", "", Some("lost")),
                shape("s3", "窓口", None),
            ],
            lines: vec![Line {
                line: "申請受付 → s2".to_owned(),
                text: None,
            }],
        };
        Document {
            id: "D-1".to_owned(),
            source: "docs/流れ.xlsx".to_owned(),
            pages: vec![Page {
                label: "図".to_owned(),
                hidden: false,
                blocks: vec![Block::Picture(Box::new(read)), Block::Diagram(diagram)],
            }],
            date1904: false,
        }
    }

    /// A folder of records keeping the picture `a.png`, 200 by 100.
    fn records() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(200u32.to_be_bytes());
        png.extend(100u32.to_be_bytes());
        std::fs::write(folder.path().join("a.png"), png).unwrap();
        folder
    }

    fn part(written: &Written, name: &str) -> String {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(written.bytes.as_slice())).unwrap();
        let mut text = String::new();
        zip.by_name(name)
            .unwrap_or_else(|error| panic!("{name}: {error}"))
            .read_to_string(&mut text)
            .unwrap();
        text
    }

    fn codes(written: &Written) -> Vec<String> {
        let losses = written.losses.to_value();
        losses
            .as_array()
            .unwrap()
            .iter()
            .map(|loss| plain(&loss["code"]))
            .collect()
    }

    fn named(node: roxmltree::Node<'_, '_>, name: &str) -> bool {
        node.tag_name().name() == name
    }

    /// The text of the `t` elements under `node`.
    fn text_under(node: roxmltree::Node<'_, '_>) -> String {
        node.descendants()
            .filter(|n| named(*n, "t"))
            .filter_map(|n| n.text())
            .collect()
    }

    /// The paragraphs of `xml` outside its tables, an empty one left out.
    fn paragraphs_of(xml: &str) -> Vec<String> {
        let doc = roxmltree::Document::parse(xml).unwrap();
        doc.descendants()
            .filter(|n| named(*n, "p") && !n.ancestors().any(|a| named(a, "tbl")))
            .map(text_under)
            .filter(|text| !text.is_empty())
            .collect()
    }

    /// The cells of each table of `xml`, row by row.
    fn tables_of(xml: &str) -> Vec<Vec<Vec<String>>> {
        let doc = roxmltree::Document::parse(xml).unwrap();
        let cells = |row: roxmltree::Node<'_, '_>| -> Vec<String> {
            row.children()
                .filter(|n| named(*n, "tc"))
                .map(text_under)
                .collect()
        };
        doc.descendants()
            .filter(|n| named(*n, "tbl"))
            .map(|table| {
                table
                    .children()
                    .filter(|n| named(*n, "tr"))
                    .map(cells)
                    .collect()
            })
            .collect()
    }

    /// What a deck and a Word document write of the picture and the diagram
    /// beside their tables.
    const LISTED: [&str; 17] = [
        "受注の流れ",
        "・検品 → 出荷",
        "・受付 → 検品: 承認 後",
        "・倉庫",
        "・本社",
        "・受付",
        "・検品",
        "印:",
        "・○",
        "取り消し線:",
        "・旧版",
        "図形のまとまり",
        "・（rect s2）",
        "・窓口（rect）",
        "・申請 受付（rect）",
        "つながり:",
        "・申請受付 → s2",
    ];

    #[test]
    fn a_word_document_holds_the_picture_and_what_is_read_of_it() {
        let folder = records();
        let written = write(&pictured("a.png"), "docx", folder.path()).unwrap();
        let body = part(&written, "word/document.xml");
        let mut expected = vec!["流れ.xlsx"];
        expected.extend(LISTED);
        assert_eq!(paragraphs_of(&body), expected);
        assert_eq!(
            tables_of(&body),
            [
                vec![vec!["項目", "値"], vec!["数量", "5"]],
                vec![vec!["系列", "4月", "5月"], vec!["売上", "10", ""]],
            ]
        );
        // 200 by 100 pixels of 9525 units.
        assert!(body.contains(r#"<wp:extent cx="1905000" cy="952500"/>"#));
        assert!(part(&written, "word/_rels/document.xml.rels").contains("media/image1.png"));
        assert!(part(&written, "[Content_Types].xml").contains(r#"Extension="png""#));
        assert_eq!(codes(&written), ["diagram_as_text"]);
        // A picture not kept is told, with what is read of it still written.
        let lost = write(&pictured("lost.png"), "docx", folder.path()).unwrap();
        assert_eq!(codes(&lost), ["picture_left_out", "diagram_as_text"]);
        assert_eq!(paragraphs_of(&part(&lost, "word/document.xml")), expected);
    }

    #[test]
    fn a_deck_holds_the_picture_and_what_is_read_of_it() {
        let folder = records();
        let written = write(&pictured("a.png"), "pptx", folder.path()).unwrap();
        let count = zip::ZipArchive::new(std::io::Cursor::new(written.bytes.as_slice()))
            .unwrap()
            .file_names()
            .filter(|name| name.as_ref().unwrap().starts_with("ppt/slides/slide"))
            .count();
        // The first slide is the title of the deck, and each starts with
        // the title of its page.
        let slides: Vec<String> = (2..=count)
            .map(|n| part(&written, &format!("ppt/slides/slide{n}.xml")))
            .collect();
        let texts: Vec<String> = slides
            .iter()
            .flat_map(|slide| paragraphs_of(slide).split_off(1))
            .collect();
        assert_eq!(texts, LISTED);
        let tables: Vec<_> = slides.iter().flat_map(|slide| tables_of(slide)).collect();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0], [["項目", "値"], ["数量", "5"]]);
        assert_eq!(tables[1], [["系列", "4月", "5月"], ["売上", "10", ""]]);
        assert!(slides[0].contains(r#"descr="受注の流れ""#));
        assert!(slides[0].contains(r#"<a:ext cx="1905000" cy="952500"/>"#));
        assert!(part(&written, "ppt/slides/_rels/slide2.xml.rels").contains("image1.png"));
        assert_eq!(codes(&written), ["diagram_as_text"]);
        let lost = write(&pictured("lost.png"), "pptx", folder.path()).unwrap();
        assert_eq!(codes(&lost), ["picture_left_out", "diagram_as_text"]);
    }

    /// The rows of a worksheet: a number as a number, in its own cell.
    #[test]
    fn a_worksheet_holds_what_is_read_of_a_picture_in_rows() {
        let folder = records();
        let written = write(&pictured("a.png"), "xlsx", folder.path()).unwrap();
        let sheet = part(&written, "xl/worksheets/sheet1.xml");
        let doc = roxmltree::Document::parse(&sheet).unwrap();
        let content = |cell: roxmltree::Node<'_, '_>| -> String {
            cell.descendants()
                .filter(roxmltree::Node::is_text)
                .filter_map(|n| n.text())
                .collect()
        };
        let rows: Vec<Vec<String>> = doc
            .descendants()
            .filter(|n| named(*n, "row"))
            .map(|row| row.children().map(content).collect())
            .collect();
        let expected: &[&[&str]] = &[
            &["受注の流れ"],
            &["項目", "値"],
            &["数量", "5"],
            &["系列", "4月", "5月"],
            &["売上", "10", ""],
            &["検品 → 出荷"],
            &["受付 → 検品", "承認\n後"],
            &["倉庫"],
            &["本社", "受付"],
            &["本社", "検品"],
            &["印", "○"],
            &["取り消し線", "旧版"],
            &["図形", "種類", "囲む図形"],
            &["申請\n受付", "rect", "窓口"],
            &["s2", "rect", "lost"],
            &["窓口", "rect", ""],
            &["つながり"],
            &["申請受付 → s2"],
        ];
        assert_eq!(rows, expected);
        assert!(sheet.contains("<v>10</v>"));
        assert_eq!(codes(&written), ["picture_left_out", "diagram_as_text"]);
    }

    #[test]
    fn markdown_links_the_picture_and_writes_what_is_read_of_it() {
        let document = pictured("a.png");
        let options = Options {
            records: Some("records/"),
            changes: &[],
        };
        let linked = markdown(&document, Some(&options));
        for expected in [
            "# 流れ.xlsx\n\n![図](records/a.png)\n\n受注の流れ\n",
            "| 系列 | 4月 | 5月 |\n|---|---|---|\n| 売上 | 10 |  |\n",
            "- 本社\n  - 受付\n  - 検品\n",
            "印:\n\n- ○\n",
            "取り消し線:\n\n- 旧版\n",
            "*（文字は読み取っていません: 小さすぎる）*\n",
            "**図形のまとまり**（B2）\n",
        ] {
            assert!(
                linked.contains(expected),
                "{expected:?} is not in\n{linked}"
            );
        }
        // What Markdown holds otherwise is told as of the other formats.
        let mut left = pictured("a.png");
        left.pages[0]
            .blocks
            .extend([Block::Object("drawing"), Block::Object("chart")]);
        let written = write(&left, "md", std::path::Path::new("")).unwrap();
        assert_eq!(
            codes(&written),
            [
                "picture_left_out",
                "diagram_as_text",
                "drawing_left_out",
                "object_left_out"
            ]
        );
        // Without the folder a picture is named and not linked.
        let unlinked = markdown(&document, None);
        assert!(unlinked.contains("*（図: a.png）*\n"), "{unlinked}");
        assert!(!unlinked.contains("!["), "{unlinked}");
    }

    /// The lines read by machine stand only where no relation is recorded,
    /// and the tables read are written as tables.
    #[test]
    fn a_picture_without_relations_keeps_the_lines_read() {
        let read = picture(&json!({"lines":["A → B"],"tables":[[["a","b"],["c"]]]}));
        assert_eq!(read.lines[0].line, "A → B");
        assert_eq!(read.tables, [vec![vec!["a", "b"], vec!["c"]]]);
        let mut document = pictured("a.png");
        document.pages[0].blocks = vec![Block::Picture(Box::new(read))];
        let written = markdown(&document, None);
        assert!(
            written.contains("| a | b |\n|---|---|\n| c |  |\n"),
            "{written}"
        );
        let folder = records();
        for (format, name) in [
            ("docx", "word/document.xml"),
            ("pptx", "ppt/slides/slide2.xml"),
        ] {
            let body = part(&write(&document, format, folder.path()).unwrap(), name);
            assert_eq!(tables_of(&body), [[["a", "b"], ["c", ""]]], "{format}");
        }
        assert!(write(&document, "csv", folder.path()).is_err());
    }
}
