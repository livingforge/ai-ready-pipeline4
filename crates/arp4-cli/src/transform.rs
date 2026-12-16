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
    Text(String),
    Formula(String),
    Table(Table),
    Picture(Picture),
    Diagram(Diagram),
    Checkbox(Checkbox),
    /// A chart or a drawing, of which the content holds no value.
    Object(&'static str),
    Blank,
}

/// A table: its title and notes, and its records as rows under `columns`.
pub struct Table {
    pub title: Option<String>,
    pub notes: Vec<String>,
    /// The heading records as the content writes them, upper first: the
    /// columns of a table of one heading record are named by it.
    pub headings: Vec<Vec<Value>>,
    /// What heads each column: the key the records give its values, or
    /// nothing over the marks of a record.
    pub columns: Vec<String>,
    /// Where the heading of each column stands in the heading records;
    /// none for a column no heading is over.
    pub heading_of: Vec<Option<usize>>,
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
    pub value: Value,
    /// The value is a category's, written once over the records it heads
    /// and repeated here for a record after the first.
    pub repeated: bool,
}

impl Cell {
    /// The value is a formula, written `=…`.
    pub fn formula(&self) -> bool {
        self.value
            .as_str()
            .is_some_and(|text| text.starts_with('='))
    }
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
            blocks.push(Block::Picture(picture(read)));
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
        "text" => Block::Text(plain(&value)),
        "formula" => Block::Formula(plain(&value)),
        "table" => Block::Table(table(value)?),
        "blank" => Block::Blank,
        "image" if value.is_object() => Block::Picture(picture(&value)),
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

/// The members a node of a table has of its own, which name no column.
const RESERVED: [&str; 4] = ["marks", "children", "fill_down", "blank_records"];

/// A node of a table's tree with what its list gives it: each node of
/// `blank_records` as the empty nodes it stands for, and the formulas
/// filled down over a node in their places.
struct Node {
    values: Vec<(String, Value)>,
    marks: Vec<Value>,
    children: Vec<Node>,
}

/// The nodes of the list `list` of a table body.
fn nodes(list: &Value) -> Result<Vec<Node>> {
    let mut read = vec![];
    // The formulas being filled down: the key, the formula of the node it
    // starts at, and the nodes it has still to fill.
    let mut fills: Vec<(String, String, usize, usize)> = vec![];
    for written in list.as_array().context("table rows must be a list")? {
        let members = written.as_object().context("table node must be a map")?;
        let blank = match members.get("blank_records") {
            Some(count) => usize::try_from(count.as_u64().context("blank_records must count")?)?,
            None => 0,
        };
        for _ in 0..blank.max(1) {
            let mut node = Node {
                values: vec![],
                marks: vec![],
                children: vec![],
            };
            if blank == 0 {
                for (key, value) in members {
                    match key.as_str() {
                        "marks" => node.marks = value.as_array().cloned().unwrap_or_default(),
                        "children" => node.children = nodes(value)?,
                        "fill_down" | "blank_records" => {}
                        _ => node.values.push((key.clone(), value.clone())),
                    }
                }
            }
            for (key, formula, distance, _) in &fills {
                let filled = crate::excel::shift_relative(
                    formula.trim_start_matches('='),
                    i64::try_from(*distance)?,
                    0,
                )?;
                node.values
                    .push((key.clone(), Value::String(format!("={filled}"))));
            }
            if blank == 0
                && let Some(started) = members.get("fill_down").and_then(Value::as_object)
            {
                for (key, count) in started {
                    let formula = members
                        .get(key)
                        .and_then(Value::as_str)
                        .with_context(|| format!("fill_down names no formula: {key}"))?;
                    let count = usize::try_from(count.as_u64().context("fill_down must count")?)?;
                    fills.push((key.clone(), formula.to_owned(), 0, count));
                }
            }
            for fill in &mut fills {
                fill.2 += 1;
            }
            fills.retain(|fill| fill.2 < fill.3);
            read.push(node);
        }
    }
    Ok(read)
}

/// Whether `name` is the name of a column of a sheet: `A`, `AB`.
fn column_named(name: &str) -> bool {
    !name.is_empty() && name.len() <= 3 && name.bytes().all(|b| b.is_ascii_uppercase())
}

/// The keys of a table in the order of its columns, each with the place of
/// its heading in `lowest`, the texts of the last heading record. A node
/// holds its keys in no order, so the order is that of the headings: a key
/// is the text of its heading, that text followed by the name of its column
/// (`備考(L)`) where columns share a heading, or the name of a column whose
/// heading is empty, and keys told by the names of columns stand in the
/// order of those. A heading no record gives a value keeps its column, and
/// a key no heading accounts for follows the others.
fn column_keys(
    lowest: &[String],
    used: &std::collections::BTreeSet<&str>,
) -> (Vec<String>, Vec<Option<usize>>) {
    let by_column = |a: &&str, b: &&str| (a.len(), *a).cmp(&(b.len(), *b));
    let mut slots: Vec<Option<String>> = vec![None; lowest.len()];
    let mut placed: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for (at, text) in lowest.iter().enumerate() {
        if text.is_empty() || slots[at].is_some() || lowest[..at].contains(text) {
            continue;
        }
        let places: Vec<usize> = (at..lowest.len()).filter(|i| lowest[*i] == *text).collect();
        // The keys of the heading: its text, then the text with the names
        // of the columns sharing it, in their order.
        let mut named: Vec<&str> = used
            .iter()
            .copied()
            .filter(|key| {
                key.strip_prefix(text.as_str())
                    .and_then(|rest| rest.strip_prefix('('))
                    .and_then(|rest| rest.strip_suffix(')'))
                    .is_some_and(column_named)
            })
            .filter(|key| !lowest.iter().any(|other| other == key))
            .collect();
        named.sort_by(|a, b| {
            by_column(
                &&a[text.len() + 1..a.len() - 1],
                &&b[text.len() + 1..b.len() - 1],
            )
        });
        let mut keys: Vec<&str> = vec![];
        if used.contains(text.as_str()) || named.is_empty() {
            keys.push(text.as_str());
        }
        keys.extend(named);
        for (place, key) in places.into_iter().zip(keys) {
            slots[place] = Some(key.to_owned());
            placed.insert(used.get(key).copied().unwrap_or(""));
        }
    }
    // The columns named by themselves under the headings left empty.
    let mut unnamed: Vec<&str> = used
        .iter()
        .copied()
        .filter(|key| !placed.contains(key) && column_named(key))
        .collect();
    unnamed.sort_by(by_column);
    let empty: Vec<usize> = (0..lowest.len())
        .filter(|at| lowest[*at].is_empty() && slots[*at].is_none())
        .collect();
    for (place, key) in empty.into_iter().zip(&unnamed) {
        slots[place] = Some((*key).to_owned());
        placed.insert(key);
    }
    let mut keys = vec![];
    let mut heading_of = vec![];
    for (at, slot) in slots.into_iter().enumerate() {
        if let Some(key) = slot.filter(|key| !RESERVED.contains(&key.as_str())) {
            keys.push(key);
            heading_of.push(Some(at));
        }
    }
    let mut others: Vec<&str> = used
        .iter()
        .copied()
        .filter(|key| !placed.contains(key))
        .collect();
    others.sort_by(|a, b| match (column_named(a), column_named(b)) {
        (true, true) => by_column(a, b),
        (a_named, b_named) => b_named.cmp(&a_named).then(a.cmp(b)),
    });
    for key in others {
        keys.push(key.to_owned());
        heading_of.push(None);
    }
    (keys, heading_of)
}

/// The table the table body `body` gives: its tree laid out as rows, each
/// value under the key its record gives it. A node holding none of the keys
/// of the nodes under it is a category, and its values are repeated in the
/// rows of those nodes; any other node with nodes under it is a row of its
/// own, followed by theirs, each of which repeats the values it holds
/// before the first of their own, as a name merged down the records it
/// heads.
fn table(body: Value) -> Result<Table> {
    let headings: Vec<Vec<Value>> = match body.get("columns") {
        Some(Value::Array(columns))
            if columns.iter().all(Value::is_array) && !columns.is_empty() =>
        {
            columns
                .iter()
                .map(|record| record.as_array().cloned().unwrap_or_default())
                .collect()
        }
        Some(Value::Array(columns)) => vec![columns.clone()],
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
    let lowest: Vec<String> = headings.last().into_iter().flatten().map(plain).collect();
    let (keys, heading_of) = column_keys(&lowest, &used);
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
        value: Value,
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
            let placed: Vec<(usize, Value)> = node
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
                cells[o.at].value = o.value.clone();
                origins[o.at] = Some(o.origin);
                headed |= o.leading;
            }
            for (at, value) in placed {
                cells[at].value = value;
                origins[at] = (!node.children.is_empty()).then_some(origin);
            }
            for (n, mark) in node.marks.into_iter().enumerate() {
                cells[laid.keys.len() + n].value = mark;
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
    let mut heading_of = heading_of;
    heading_of.resize(width, None);
    ensure!(
        rows.iter().all(|row| row.cells.len() == columns.len()),
        "table rows must be as wide as the columns"
    );
    Ok(Table {
        title: body.get("title").map(plain).filter(|t| !t.is_empty()),
        notes: body["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(plain)
            .filter(|note| !note.is_empty())
            .collect(),
        headings,
        columns,
        heading_of,
        rows,
    })
}

impl Table {
    /// The headings over the columns, none for a table of no heading
    /// record, whose columns only their names tell.
    pub fn headed(&self) -> Option<Vec<String>> {
        (!self.headings.is_empty()).then(|| self.headers())
    }

    /// The text over each column: the key of its values, after the upper
    /// headings over it in a table of several heading records
    /// (`4月 / 売上`); an upper heading left empty is the one before it, as
    /// a heading merged over columns is written once.
    pub fn headers(&self) -> Vec<String> {
        let upper = &self.headings[..self.headings.len().saturating_sub(1)];
        self.columns
            .iter()
            .zip(&self.heading_of)
            .map(|(column, at)| {
                let Some(at) = *at else {
                    return column.clone();
                };
                let mut parts: Vec<String> = vec![];
                for record in upper {
                    let text = (0..=at.min(record.len().saturating_sub(1)))
                        .rev()
                        .filter_map(|i| record.get(i))
                        .map(plain)
                        .find(|text| !text.is_empty())
                        .unwrap_or_default();
                    if !text.is_empty() && parts.last() != Some(&text) && text != *column {
                        parts.push(text);
                    }
                }
                parts.push(column.clone());
                parts.join(" / ")
            })
            .collect()
    }
}

/// What a transformation to a format leaves out or writes otherwise than
/// the content holds it, each named once with how often.
#[derive(Default)]
pub struct Losses(Vec<(&'static str, &'static str, usize)>);

impl Losses {
    fn add(&mut self, code: &'static str, message: &'static str) {
        match self.0.iter_mut().find(|(c, _, _)| *c == code) {
            Some(found) => found.2 += 1,
            None => self.0.push((code, message, 1)),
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
            .map(|row| row.cells.iter().map(|cell| plain(&cell.value)).collect())
            .collect()
    }

    #[test]
    fn a_category_is_repeated_over_the_records_it_heads() {
        let table = table_of(json!({"columns":["区分","項目名","型"],"rows":[
            {"区分":"ヘッダ","children":[{"項目名":"得意先コード","型":"CHAR(5)"},{"項目名":"得意先名"}]},
            {"区分":"明細","children":[{"項目名":"数量","型":"NUMBER(7)"}]}]}));
        assert_eq!(table.columns, ["区分", "項目名", "型"]);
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
        let table = table_of(json!({"columns":["ID","相手先","方向","周期"],"rows":[
            {"ID":"IF001","相手先":"EDI","方向":"受信","周期":"15分","children":[{"方向":"送信"}]},
            {"ID":"IF002","相手先":"物流","方向":"送信","周期":"日次"}]}));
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
        let table = table_of(json!({"columns":["作業","工数"],"rows":[
            {"作業":"設計","工数":10,"children":[{"作業":"基本設計","工数":4,"marks":["+"]}]}]}));
        assert_eq!(table.columns, ["作業", "工数", ""]);
        assert_eq!(texts(&table), [["設計", "10", ""], ["基本設計", "4", "+"]]);
        assert_eq!(
            table.rows.iter().map(|row| row.depth).collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn formulas_filled_down_and_blank_records_are_written_out() {
        let table = table_of(json!({"columns":["数量","金額"],"rows":[
            {"数量":1,"金額":"=A2*$B$1","fill_down":{"金額":4}},
            {"数量":2},
            {"blank_records":2}]}));
        assert_eq!(
            texts(&table),
            [
                ["1", "=A2*$B$1"],
                ["2", "=A3*$B$1"],
                ["", "=A4*$B$1"],
                ["", "=A5*$B$1"]
            ]
        );
        assert!(table.rows[3].cells[1].formula());
    }

    #[test]
    fn keys_no_heading_names_stand_beside_the_key_before_them() {
        let table = table_of(json!({"columns":["備考","名前","備考",null,"空"],"rows":[
            {"備考(A)":"a","名前":"n","備考(C)":"c","D":"d","AA":"z","その他":"o"}]}));
        assert_eq!(
            table.columns,
            ["備考(A)", "名前", "備考(C)", "D", "空", "AA", "その他"]
        );
        assert_eq!(texts(&table), [["a", "n", "c", "d", "", "z", "o"]]);
        let upper = table_of(
            json!({"columns":[["4月",null,"5月"],["売上","原価","計"]],"rows":[
            {"売上":1,"原価":2,"計":3}]}),
        );
        assert_eq!(upper.headers(), ["4月 / 売上", "4月 / 原価", "5月 / 計"]);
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
                blocks: vec![Block::Picture(read), Block::Diagram(diagram)],
            }],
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
        document.pages[0].blocks = vec![Block::Picture(read)];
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
