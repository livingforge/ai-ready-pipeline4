//! Word text laid out on a grid. Paragraphs outside tables take one row each in
//! column A; a table keeps its rows and grid columns, reports merged cells as
//! merges and its range as an explicit table. A table nested in a cell takes
//! grid rows and columns of its own inside that cell, which grows to hold it,
//! and is reported as a table whose parent is the outer table. A block's text
//! joins the text of its paragraphs, and `segments` map that text back to the
//! `w:t` elements so that an edit changes only the runs it touches.
use super::*;
use crate::excel::{OperationKind, StructuralOperation, column_name};
use std::cell::RefCell;
use std::ops::Range;

/// The text of rows operations insert: (operation ID, offset, column) to text.
pub type InsertedText = BTreeMap<(String, u32, String), String>;

/// A value given for a new row in a column the row has no cell for.
#[derive(Debug)]
pub struct NoCell(String);

impl std::fmt::Display for NoCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoCell {}

/// The rows as they were before their characters took fonts of their own, for
/// the operations inserting rows like them that were recorded before that.
pub(super) struct PlainRows<'r, 'a, 'input> {
    /// The text the rows are in.
    pub(super) text: &'r str,
    pub(super) rows: &'r BTreeMap<usize, Node<'a, 'input>>,
    /// The operations recorded after, whose rows take those fonts.
    pub(super) after: &'r BTreeSet<&'r str>,
}

impl<'a, 'input> PlainRows<'_, 'a, 'input> {
    /// The text and the element the rows of `operation` like `row` copy, none
    /// where they copy the row as it is.
    pub(super) fn of(&self, operation: &str, row: usize) -> Option<(&str, Node<'a, 'input>)> {
        let node = self.rows.get(&row)?;
        (!self.after.contains(operation)).then_some((self.text, *node))
    }
}

/// The text of the rows operations insert as the rows are written, to tell a
/// text no cell of its row takes.
pub(super) struct RowTexts<'a> {
    values: &'a InsertedText,
    /// The cells each new row has, by its operation and offset.
    cells: RefCell<BTreeMap<(String, u32), BTreeSet<String>>>,
}

impl<'a> RowTexts<'a> {
    pub(super) fn new(values: &'a InsertedText) -> Self {
        Self {
            values,
            cells: RefCell::default(),
        }
    }

    /// The text of the cell in `column` of the row `offset` of `operation`.
    pub(super) fn of(&self, operation: &str, offset: u32, column: &str) -> String {
        self.cells
            .borrow_mut()
            .entry((operation.to_owned(), offset))
            .or_default()
            .insert(column.to_owned());
        self.values
            .get(&(operation.to_owned(), offset, column.to_owned()))
            .cloned()
            .unwrap_or_default()
    }

    /// Refuses a text for a cell none of the rows written has.
    pub(super) fn ensure_written(&self) -> Result<()> {
        let cells = self.cells.borrow();
        for ((operation, offset, column), text) in self.values {
            // A row deleted since has none.
            let Some(own) = cells.get(&(operation.clone(), *offset)) else {
                continue;
            };
            if !text.is_empty() && !own.contains(column) {
                let own: Vec<&str> = own.iter().map(String::as_str).collect();
                return Err(NoCell(format!(
                    "{operation}-{}/{column}: the new row has no cell in column {column}, as the row it copies has cells in {} only; give its values under {}, or choose --style-from a row that has the cells",
                    offset + 1,
                    own.join(", "),
                    if own.len() == 1 { "that key" } else { "those keys" }
                ))
                .into());
            }
        }
        Ok(())
    }
}

/// A row after row operations: an original row, or one an operation inserted
/// that copies the paragraph or table row of the original row `template`, and
/// was put below the original row `beside` (at the very top, above it), which
/// may be deleted since.
pub(super) enum Placed {
    Original(usize),
    Inserted {
        operation: String,
        offset: u32,
        template: usize,
        beside: usize,
    },
}

/// Attributes a copied element must not repeat: paragraph IDs are unique and
/// revision IDs name the editing session.
fn fresh_opening(raw: &str) -> Result<String> {
    static IDENTITY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"\s+(?:w14:paraId|w14:textId|w:rsid\w*)\s*=\s*"[^"]*""#).unwrap()
    });
    let end = raw.find('>').context("invalid element")?;
    Ok(IDENTITY
        .replace_all(raw[..end].trim_end_matches('/'), "")
        .into_owned())
}

/// The qualified name of an element and its namespace prefix with the colon.
fn element_names(raw: &str) -> Result<(&str, String)> {
    let name = raw[1..]
        .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .next()
        .context("invalid element")?;
    Ok((name, super::element_prefix(name)))
}

/// Elements of the properties of a paragraph, run, row or cell that a copy
/// leaves out: a section break, and the marks of tracked changes, which say
/// who inserted, deleted, moved or formatted the original.
const NOT_COPIED: [&str; 15] = [
    "sectPr",
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "cellIns",
    "cellDel",
    "cellMerge",
    "numberingChange",
    "pPrChange",
    "rPrChange",
    "tblPrChange",
    "tblPrExChange",
    "trPrChange",
    "tcPrChange",
];

/// The markup of `properties` for a copy, less what is [`NOT_COPIED`].
fn copied_properties(original: &str, properties: Node<'_, '_>) -> String {
    let mut xml = String::new();
    let mut at = properties.range().start;
    for left in properties.descendants().filter(|n| {
        n.tag_name().namespace() == Some(WORD) && NOT_COPIED.contains(&n.tag_name().name())
    }) {
        let range = left.range();
        // One inside another went with it.
        if range.start >= at {
            xml.push_str(&original[at..range.start]);
            at = range.end;
        }
    }
    xml.push_str(&original[at..properties.range().end]);
    xml
}

/// A paragraph like `template` (its properties and the format of its first
/// run, else that of its mark, which text typed there takes, less what is
/// [`NOT_COPIED`]) holding `text`.
fn new_paragraph(original: &str, template: Node<'_, '_>, text: &str) -> Result<String> {
    let raw = &original[template.range()];
    let (name, prefix) = element_names(raw)?;
    let mut xml = format!("{}>", fresh_opening(raw)?);
    if let Some(properties) = template.children().find(|n| word_element(*n, "pPr")) {
        xml.push_str(&copied_properties(original, properties));
    }
    if !text.is_empty() {
        let deleted = |run: Node<'_, '_>| {
            run.ancestors()
                .take_while(|n| *n != template)
                .any(|n| word_element(n, "del") || word_element(n, "moveFrom"))
        };
        let format = template
            .descendants()
            .find(|n| word_element(*n, "r") && nearest(*n, "p") == Some(template) && !deleted(*n))
            .map_or_else(
                || property(template, "pPr", "rPr"),
                |run| run.children().find(|n| word_element(*n, "rPr")),
            )
            .map(|properties| copied_properties(original, properties))
            .unwrap_or_default();
        let content = super::word_run_content(
            text,
            &format!("<{prefix}t xml:space=\"preserve\""),
            &format!("{prefix}t"),
            &prefix,
        )?;
        xml.push_str(&format!("<{prefix}r>{format}{content}</{prefix}r>"));
    }
    xml.push_str(&format!("</{name}>"));
    Ok(xml)
}

/// A table row like `template` (its row and cell properties, and the format
/// of each cell's first paragraph) whose cells hold `text` by grid column.
fn new_table_row(
    original: &str,
    template: Node<'_, '_>,
    row: usize,
    text: impl Fn(&str) -> String,
) -> Result<String> {
    let raw = &original[template.range()];
    let (name, _) = element_names(raw)?;
    let mut xml = format!("{}>", fresh_opening(raw)?);
    for properties in template
        .children()
        .filter(|n| word_element(*n, "tblPrEx") || word_element(*n, "trPr"))
    {
        xml.push_str(&copied_properties(original, properties));
    }
    let mut column = number(property(template, "trPr", "gridBefore"), 0)?;
    for cell in template
        .descendants()
        .filter(|n| word_element(*n, "tc") && nearest(*n, "tr") == Some(template))
    {
        ensure!(
            property(cell, "tcPr", "vMerge").is_none(),
            "row {row} is part of a vertically merged cell, so it cannot be copied; insert the row in Word"
        );
        let cell_raw = &original[cell.range()];
        let (cell_name, _) = element_names(cell_raw)?;
        xml.push_str(&format!("{}>", fresh_opening(cell_raw)?));
        if let Some(properties) = cell.children().find(|n| word_element(*n, "tcPr")) {
            xml.push_str(&copied_properties(original, properties));
        }
        let paragraph = cell
            .children()
            .find(|n| word_element(*n, "p"))
            .with_context(|| format!("a cell of row {row} has no paragraph to copy"))?;
        let letter = column_name(column as u32 + 1)?;
        xml.push_str(&new_paragraph(original, paragraph, &text(&letter))?);
        xml.push_str(&format!("</{cell_name}>"));
        column += number(property(cell, "tcPr", "gridSpan"), 1)?.max(1);
    }
    xml.push_str(&format!("</{name}>"));
    Ok(xml)
}

/// Whether row operations can change `node`: text box paragraphs have a copy
/// for older readers, a section break ends a section, and a table holding
/// tables in its cells spreads a row over several grid rows. `nested` holds,
/// by start, the tables already looked into and whether they hold tables.
fn ensure_row_editable(
    node: Node<'_, '_>,
    row: usize,
    nested: &mut BTreeMap<usize, bool>,
) -> Result<()> {
    ensure!(
        !node
            .ancestors()
            .any(|a| word_element(a, "txbxContent") || alternate_branch(a)),
        "row {row} is in a text box; insert or delete its paragraphs in Word"
    );
    ensure!(
        !word_element(node, "tr")
            || !nearest(node, "tbl").is_some_and(|table| {
                *nested.entry(table.range().start).or_insert_with(|| {
                    table
                        .descendants()
                        .any(|n| word_element(n, "tbl") && n != table)
                })
            }),
        "row {row} is in a table that holds other tables in its cells; insert or delete its rows in Word"
    );
    Ok(())
}

/// The rows after `operations` (row insertions and deletions, in order) of a
/// document whose rows run to `last`, those that `copyable` holds having a
/// paragraph or table row to copy. A new row copies `style_from`, else the
/// row above it, else, where none is left, the last row there was: of a page
/// that never had any the row 0, where `copyable` holds the paragraph without
/// text such a page has.
pub(super) fn placed_rows(
    last: usize,
    copyable: impl Fn(usize) -> bool,
    operations: &[&StructuralOperation],
    application: &str,
) -> Result<Vec<Placed>> {
    let mut placed: Vec<Placed> = (1..=last).map(Placed::Original).collect();
    for operation in operations {
        let (at, count) = (operation.at as usize, operation.count as usize);
        match operation.kind {
            OperationKind::InsertRows => {
                ensure!(
                    (1..=placed.len() + 1).contains(&at),
                    "row {at} is past the end of the document"
                );
                let template = match operation.style_from {
                    Some(row) => row as usize,
                    None => match placed.get(at.saturating_sub(2)) {
                        Some(Placed::Original(row)) => *row,
                        Some(Placed::Inserted { template, .. }) => *template,
                        None if copyable(last) => last,
                        None => bail!(
                            "the document has no row to copy; add its first text in {application}"
                        ),
                    },
                };
                ensure!(
                    copyable(template),
                    "row {template} has no paragraph or table row to copy"
                );
                let beside = match placed.get(at.saturating_sub(2)) {
                    Some(Placed::Original(row)) => *row,
                    Some(Placed::Inserted { beside, .. }) => *beside,
                    None => template,
                };
                placed.splice(
                    at - 1..at - 1,
                    (0..count).map(|offset| Placed::Inserted {
                        operation: operation.id.clone(),
                        offset: offset as u32,
                        template,
                        beside,
                    }),
                );
            }
            OperationKind::DeleteRows => {
                ensure!(
                    at >= 1 && at - 1 + count <= placed.len(),
                    "rows {at} to {} are past the end of the document",
                    at + count - 1
                );
                placed.drain(at - 1..at - 1 + count);
            }
            _ => bail!(
                "{application} documents take row insertions and deletions only; table columns are laid out by {application}, so change them in {application}"
            ),
        }
    }
    Ok(placed)
}

/// The closest original row on either side of each placed row. Inserted rows
/// do not become anchors for later inserted rows.
pub(super) fn original_neighbors(placed: &[Placed]) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
    let mut before = Vec::with_capacity(placed.len());
    let mut previous = None;
    for entry in placed {
        before.push(previous);
        if let Placed::Original(row) = entry {
            previous = Some(*row);
        }
    }
    let mut after = vec![None; placed.len()];
    let mut next = None;
    for (index, entry) in placed.iter().enumerate().rev() {
        after[index] = next;
        if let Placed::Original(row) = entry {
            next = Some(*row);
        }
    }
    (before, after)
}

impl<'a, 'input> Layout<'a, 'input> {
    /// The element of each row: a paragraph or a table row.
    pub(super) fn rows(&self) -> &BTreeMap<usize, Node<'a, 'input>> {
        &self.rows
    }

    /// Makes the elements of `rows` the rows, by these numbers.
    pub(super) fn number_rows(&mut self, rows: BTreeMap<usize, Node<'a, 'input>>) {
        self.rows = rows;
    }
}

impl Layout<'_, '_> {
    /// Edits that insert and delete paragraphs and table rows as `operations`
    /// (the row insertions and deletions of this part, in order) do. A new row
    /// copies the paragraph or table row it takes its format from (the row
    /// above it, or `style_from`), with the text `values` gives it, and stays
    /// in the header, footer, note or comment it was put in, or in the table
    /// it is a row of, when the rows around it are deleted. A table whose rows
    /// are all deleted is deleted. Rows inserted before characters of the row
    /// they copy took a font copy it as `plain` has it.
    pub(super) fn restructure(
        &self,
        original: &str,
        operations: &[&StructuralOperation],
        values: &InsertedText,
        plain: Option<&PlainRows<'_, '_, '_>>,
    ) -> Result<Vec<(Range<usize>, String)>> {
        if operations.is_empty() {
            return Ok(vec![]);
        }
        // The paragraph without text of a page that has no other stands as
        // the row 0: the first text of the page takes its place.
        let blank;
        let rows = match self.blank {
            Some(paragraph) => {
                blank = BTreeMap::from([(0, paragraph)]);
                &blank
            }
            None => &self.rows,
        };
        let placed = placed_rows(
            rows.last_key_value().map_or(0, |(row, _)| *row),
            |row| rows.contains_key(&row),
            operations,
            "Word",
        )?;
        let (before_rows, after_rows) = original_neighbors(&placed);
        let kept: BTreeSet<usize> = placed
            .iter()
            .filter_map(|p| match p {
                Placed::Original(row) => Some(*row),
                Placed::Inserted { .. } => None,
            })
            .collect();
        let mut kept_tables: BTreeSet<usize> = kept
            .iter()
            .filter_map(|row| {
                let node = rows[row];
                word_element(node, "tr")
                    .then(|| nearest(node, "tbl").map(|table| table.range().start))
                    .flatten()
            })
            .collect();
        let mut insertions: BTreeMap<usize, String> = BTreeMap::new();
        let mut nested = BTreeMap::new();
        let texts = RowTexts::new(values);
        // Where the element of each row starts: a text box has rows of its
        // own inside the paragraph that holds it.
        let mut starts: Vec<(usize, usize)> = rows
            .iter()
            .map(|(row, node)| (node.range().start, *row))
            .collect();
        starts.sort_unstable();
        for (index, entry) in placed.iter().enumerate() {
            let Placed::Inserted {
                operation,
                offset,
                template,
                beside: put,
            } = entry
            else {
                continue;
            };
            let node = rows[template];
            ensure_row_editable(node, *template, &mut nested)?;
            let table_row = word_element(node, "tr");
            let text = |column: &str| texts.of(operation, *offset, column);
            let (source, copied) = plain
                .and_then(|plain| plain.of(operation, *template))
                .unwrap_or((original, node));
            let xml = if table_row {
                new_table_row(source, copied, *template, text)?
            } else {
                new_paragraph(source, copied, &text("A"))?
            };
            // Next to the nearest original row that can hold it: a paragraph goes
            // after a paragraph or a table, a table row next to a row of its
            // table. A row of a text box stands for the paragraph or table row
            // that holds the box. It stays in the note it was put in.
            let table = nearest(node, "tbl");
            let home = story(rows[put]);
            let beside = |row: Option<usize>| {
                let row = rows[&row?];
                if story(row) != home {
                    return None;
                }
                let mut around = row.ancestors();
                if table_row {
                    around.find(|n| word_element(*n, "tr") && nearest(*n, "tbl") == table)
                } else {
                    around
                        .filter(|n| word_element(*n, "p") || word_element(*n, "tbl"))
                        .last()
                }
            };
            let position = beside(before_rows[index])
                .map(|n| n.range().end)
                .or_else(|| {
                    beside(after_rows[index])
                        .filter(|n| !word_element(*n, "tbl"))
                        .map(|n| n.range().start)
                })
                // Where the row it was put beside was, all around it deleted.
                .or_else(|| {
                    beside(Some(*put).filter(|row| !kept.contains(row)))
                        .map(|n| n.range().end)
                })
            .with_context(|| {
                format!(
                    "a {} copied from row {template} has no place next to the rows around it; choose --style-from a row of the same kind",
                    if table_row { "table row" } else { "paragraph" }
                )
            })?;
            // A row that starts before that place would be shown above the new
            // one, not below it as asked.
            let above = starts[..starts.partition_point(|(start, _)| *start < position)]
                .last()
                .map(|(_, row)| *row);
            if let (Some(next), Some(last)) = (after_rows[index], above) {
                ensure!(
                    rows[&next].range().start >= position,
                    "a {} copied from row {template} cannot go between rows {} and {next} of the original, which are in one {}; insert it with --after r{last} --style-from r{template}{}",
                    if table_row { "table row" } else { "paragraph" },
                    next - 1,
                    if nearest(rows[&next], "txbxContent").is_some() {
                        "paragraph and the text box it holds"
                    } else {
                        "table"
                    },
                    if word_element(rows[&next], "tr") && !table_row {
                        ", or choose --style-from a row of the table to insert a table row"
                    } else {
                        ""
                    }
                );
            }
            if let Some(table) = table.filter(|_| table_row) {
                kept_tables.insert(table.range().start);
            }
            insertions.entry(position).or_default().push_str(&xml);
        }
        texts.ensure_written()?;
        let filled = !insertions.is_empty();
        let mut edits: Vec<(Range<usize>, String)> = insertions
            .into_iter()
            .map(|(position, xml)| (position..position, xml))
            .collect();
        let mut removed_tables = BTreeSet::new();
        for (row, node) in rows {
            // The paragraph without text stays where no text takes its place,
            // or where it holds something else, as a picture or a field.
            let stays = *row == 0 && (!filled || !bare(*node));
            if kept.contains(row) || stays {
                continue;
            }
            ensure_row_editable(*node, *row, &mut nested)?;
            // The rows inside, which go with it unasked.
            let range = node.range();
            let held = starts.partition_point(|(start, _)| *start <= range.start);
            if let Some((_, inner)) = starts.get(held).filter(|(start, _)| *start < range.end) {
                bail!(
                    "row {row} holds a text box with the text of row {inner}, which would go with it; delete it in Word"
                );
            }
            if word_element(*node, "tr") {
                ensure!(
                    node.descendants()
                        .filter(|n| word_element(*n, "tc") && nearest(*n, "tr") == Some(*node))
                        .all(|cell| property(cell, "tcPr", "vMerge").is_none()),
                    "row {row} is part of a vertically merged cell; delete it in Word"
                );
                let table = nearest(*node, "tbl").context("table row outside a table")?;
                let whole = !kept_tables.contains(&table.range().start);
                if whole {
                    if removed_tables.insert(table.range().start) {
                        edits.push((table.range(), String::new()));
                    }
                    continue;
                }
            } else {
                ensure!(
                    property(*node, "pPr", "sectPr").is_none(),
                    "row {row} ends a section of the document; delete it in Word"
                );
            }
            edits.push((node.range(), String::new()));
        }
        keep_a_paragraph(original, rows, &mut edits)?;
        Ok(edits)
    }
}

/// Whether the paragraph holds nothing but its properties and the mark of
/// where Word was last edited.
fn bare(paragraph: Node<'_, '_>) -> bool {
    let id = |n: Node<'_, '_>| n.attribute((WORD, "id")).map(str::to_owned);
    let last_edited = paragraph
        .children()
        .find(|n| n.attribute((WORD, "name")) == Some("_GoBack"))
        .and_then(id);
    paragraph.children().filter(Node::is_element).all(|n| {
        word_element(n, "pPr")
            || word_element(n, "proofErr")
            || (last_edited.is_some()
                && (word_element(n, "bookmarkStart") || word_element(n, "bookmarkEnd"))
                && id(n) == last_edited)
    })
}

/// Whether the paragraph stands in a body, header or footer itself, or in a
/// content control there that takes text: no cell or text box holds it, and
/// no control that shows a prompt or the data it is bound to.
fn takes_first_text(paragraph: Node<'_, '_>) -> bool {
    let open = |n: &Node<'_, '_>| {
        word_element(*n, "sdtContent")
            || (word_element(*n, "sdt")
                && ["showingPlcHdr", "dataBinding"]
                    .iter()
                    .all(|name| property(*n, "sdtPr", name).is_none()))
    };
    property(paragraph, "pPr", "sectPr").is_none()
        && paragraph
            .ancestors()
            .skip(1)
            .find(|n| !open(n))
            .is_some_and(|holder| {
                ["body", "hdr", "ftr"]
                    .iter()
                    .any(|name| word_element(holder, name))
            })
}

/// The body, header, footer, note or comment holding `node`.
fn story(node: Node<'_, '_>) -> Option<roxmltree::NodeId> {
    const STORIES: [&str; 6] = ["body", "hdr", "ftr", "footnote", "endnote", "comment"];
    node.ancestors()
        .skip(1)
        .find(|n| STORIES.iter().any(|name| word_element(*n, name)))
        .map(|n| n.id())
}

/// Leaves an empty paragraph where `edits` delete every paragraph and table
/// of the body, a header, footer, note or comment, as Word does: all but the
/// body must hold one, and a new first text is written like it.
/// It keeps the paragraph properties of the last one deleted.
fn keep_a_paragraph(
    original: &str,
    rows: &BTreeMap<usize, Node<'_, '_>>,
    edits: &mut [(Range<usize>, String)],
) -> Result<()> {
    let deleted: BTreeMap<usize, usize> = edits
        .iter()
        .enumerate()
        .filter(|(_, (range, _))| !range.is_empty())
        .map(|(index, (range, _))| (range.start, index))
        .collect();
    let inserted: BTreeSet<usize> = edits
        .iter()
        .filter(|(range, _)| range.is_empty())
        .map(|(range, _)| range.start)
        .collect();
    let mut seen = foldhash::HashSet::default();
    for node in rows.values() {
        let Some(holder) = story(*node).filter(|holder| seen.insert(*holder)) else {
            continue;
        };
        let holder = node
            .document()
            .get_node(holder)
            .context("text without its part")?;
        let mut blocks = holder.descendants().filter(|n| {
            (word_element(*n, "p") || word_element(*n, "tbl")) && story(*n) == Some(holder.id())
        });
        // A deleted table holds paragraphs that go with it.
        let mut last: Option<Node<'_, '_>> = None;
        let whole = blocks.all(|block| {
            if last.is_some_and(|last| block.range().start < last.range().end) {
                return true;
            }
            last = Some(block);
            deleted.contains_key(&block.range().start)
        });
        let range = holder.range();
        let Some(last) = last.filter(|_| whole && inserted.range(range).next().is_none()) else {
            continue;
        };
        let raw = &original[last.range()];
        let name = raw[1..]
            .split([' ', '\t', '\r', '\n', '/', '>'])
            .next()
            .context("invalid XML element")?;
        let prefix = name
            .rsplit_once(':')
            .map(|(prefix, _)| format!("{prefix}:"));
        let prefix = prefix.as_deref().unwrap_or_default();
        let properties = last
            .children()
            .find(|n| word_element(*n, "pPr"))
            .map_or("", |n| &original[n.range()]);
        edits[deleted[&last.range().start]].1 = format!("<{prefix}p>{properties}</{prefix}p>");
    }
    Ok(())
}

pub(super) struct Segment<'a, 'input> {
    /// The text element or the line break or tab of a run ([`text_break`]),
    /// or None for a paragraph break or a character Word draws itself.
    pub node: Option<Node<'a, 'input>>,
    pub range: Range<usize>,
}

pub(super) struct Block<'a, 'input> {
    pub address: String,
    pub text: String,
    pub segments: Vec<Segment<'a, 'input>>,
    /// The application that lays the text out, named in messages.
    application: &'static str,
    /// Whether an edit can write new line breaks, as Word and PowerPoint
    /// paragraphs hold them.
    breaks: bool,
    /// The runs written bold, as authors set text apart.
    bold: crate::fonts::Share,
    fill: bool,
    in_table: bool,
    /// The runs that show the text, whose fonts are the block's font.
    pub runs: Vec<Node<'a, 'input>>,
    /// Where a table cell sits in its table, for the table style's formats.
    pub place: Option<super::word_fonts::TablePlace>,
    /// The paragraph of an empty slide placeholder, which text is written into.
    pub empty: Option<Node<'a, 'input>>,
}

impl<'a, 'input> Block<'a, 'input> {
    /// Text laid out by `application` outside Word, such as an Excel shape's.
    /// Its line and paragraph breaks are segments without an element, so an
    /// edit cannot add or remove them.
    pub(super) fn plain(
        address: String,
        text: String,
        segments: Vec<Segment<'a, 'input>>,
        application: &'static str,
    ) -> Self {
        Self {
            address,
            text,
            segments,
            application,
            breaks: false,
            bold: crate::fonts::Share::None,
            fill: false,
            in_table: false,
            runs: vec![],
            place: None,
            empty: None,
        }
    }

    /// The runs that show the text, in order, each with whether it is
    /// written bold and the characters of the text it shows: a run once for
    /// each place it shows text in, and with none when no character it
    /// shows is placed, such as one Word draws itself.
    pub(super) fn placed_runs(&self) -> Vec<(Node<'a, 'input>, bool, Range<usize>)> {
        let mut places: foldhash::HashMap<roxmltree::NodeId, Vec<Range<usize>>> =
            self.runs.iter().map(|run| (run.id(), vec![])).collect();
        let mut at = 0;
        for segment in &self.segments {
            let length = self.text[segment.range.clone()].chars().count();
            if let Some(ranges) = segment
                .node
                .and_then(|node| node.parent())
                .and_then(|run| places.get_mut(&run.id()))
            {
                match ranges.last_mut() {
                    Some(last) if last.end == at => last.end += length,
                    _ => ranges.push(at..at + length),
                }
            }
            at += length;
        }
        let mut placed = vec![];
        for run in &self.runs {
            let bold = written_bold(*run);
            match places.remove(&run.id()) {
                Some(ranges) if !ranges.is_empty() => {
                    placed.extend(ranges.into_iter().map(|chars| (*run, bold, chars)));
                }
                _ => placed.push((*run, bold, 0..0)),
            }
        }
        placed
    }

    /// Where the paragraphs of the text begin, those a run shows text, a tab
    /// or a line break of.
    pub(super) fn paragraphs(&self) -> impl Iterator<Item = usize> + use<'_, 'a, 'input> {
        let shown = self.segments.iter().filter_map(|segment| segment.node);
        shown.chain(self.empty).filter_map(|node| {
            node.ancestors()
                .find(|n| word_element(*n, "p") || n.has_tag_name((DRAWING, "p")))
                .map(|paragraph| paragraph.range().start)
        })
    }

    /// PowerPoint text: a paragraph, or the paragraphs of a table cell, whose
    /// line breaks and tabs an edit can change.
    pub(super) fn slide(
        address: String,
        text: String,
        segments: Vec<Segment<'a, 'input>>,
        bold: crate::fonts::Share,
        runs: Vec<Node<'a, 'input>>,
        place: Option<super::word_fonts::TablePlace>,
    ) -> Self {
        Self {
            address,
            text,
            segments,
            application: "PowerPoint",
            breaks: true,
            bold,
            fill: false,
            in_table: place.is_some(),
            runs,
            place,
            empty: None,
        }
    }
}

/// The extraction sheet of text laid out as `blocks`, each with its font
/// and the emphasis its style marks from `font`.
pub(super) fn blocks_sheet(
    name: &str,
    part: &str,
    blocks: &[Block<'_, '_>],
    merges: &[String],
    tables: &[Value],
    font: &dyn Fn(&Block<'_, '_>) -> (Value, crate::fonts::ElementEmphasis),
) -> Result<crate::extraction::Sheet> {
    let mut cells = BlockCells::new();
    for block in blocks {
        cells.push(block, block.text.clone(), font(block));
    }
    cells.finish(name, part, merges, tables)
}

/// The cells of an extraction sheet of text, one per block, made as the
/// blocks are laid out. Built typed: a cell as JSON, with its font and style
/// in place, took eight times the memory.
struct BlockCells {
    sheet: crate::extraction::SheetBuilder,
    count: usize,
    /// The first cell that could not be added, which [`BlockCells::finish`] gives.
    error: Option<anyhow::Error>,
}

impl BlockCells {
    fn new() -> Self {
        Self {
            sheet: crate::extraction::Sheet::build(json!({})),
            count: 0,
            error: None,
        }
    }

    /// Adds the cell of `block`, showing its `text`, with its font and the
    /// emphasis its style marks.
    fn push(
        &mut self,
        block: &Block<'_, '_>,
        text: String,
        (font, emphasis): (Value, crate::fonts::ElementEmphasis),
    ) {
        self.count += 1;
        let mut style = json!({"bold":block.bold == crate::fonts::Share::Every,
            "fill":u8::from(block.fill),"border":u8::from(block.in_table)});
        emphasis.mark(&mut style);
        let cell = crate::extraction::NewCell {
            id: &format!("text-{}", self.count),
            address: &block.address,
            kind: crate::extraction::CellKind::String,
            value: &Value::String(text),
            formula: None,
            number_format: "",
            font: None,
            style: None,
            position: None,
        };
        if let Err(error) = self.sheet.push(cell, Some(font), Some(style))
            && self.error.is_none()
        {
            self.error = Some(error);
        }
    }

    fn finish(
        self,
        name: &str,
        part: &str,
        merges: &[String],
        tables: &[Value],
    ) -> Result<crate::extraction::Sheet> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let mut sheet = self.sheet.finish();
        sheet.fields = json!({"name":name,"part":part,"state":"visible","merges":merges});
        sheet
            .lists
            .set("tables", Some(crate::extraction::Lines::of(tables)));
        Ok(sheet)
    }
}

pub(super) struct Layout<'a, 'input> {
    pub blocks: Vec<Block<'a, 'input>>,
    merges: Vec<String>,
    tables: Vec<Value>,
    /// The names of the tables `tables` defines so far.
    table_names: BTreeSet<String>,
    /// The element of each row: a paragraph or a table row.
    rows: BTreeMap<usize, Node<'a, 'input>>,
    /// The last paragraph of a body, header or footer that has no row.
    blank: Option<Node<'a, 'input>>,
}

/// The extraction sheet `name` of the Word part `part`, whose document is
/// `xml`: the sheet of its [`layout`], each block made a cell as it is laid
/// out. A long document's blocks, held until the sheet was made, took more
/// memory than its cells.
pub(super) fn sheet(
    xml: &Document<'_>,
    name: &str,
    part: &str,
    styles: &super::word_fonts::WordStyles,
    drawn: &BTreeMap<String, String>,
) -> Result<crate::extraction::Sheet> {
    let mut cells = BlockCells::new();
    let layout = laid_out(xml, drawn, &mut |mut block| {
        let font = styles.block_font(&block);
        let text = std::mem::take(&mut block.text);
        cells.push(&block, text, font);
    })?;
    cells.finish(name, part, &layout.merges, &layout.tables)
}

const DIAGRAM_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

fn word_element(node: Node<'_, '_>, name: &str) -> bool {
    node.has_tag_name((WORD, name))
}

fn nearest<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.ancestors().skip(1).find(|n| word_element(*n, name))
}

fn property<'a, 'input>(
    node: Node<'a, 'input>,
    properties: &str,
    name: &str,
) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|n| word_element(*n, properties))?
        .children()
        .find(|n| word_element(*n, name))
}

fn value<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute((WORD, "val"))
}

/// Whether Word shows `node` as text of its paragraph. The reading of ruby
/// (furigana) sits above its base text, text deleted or moved away under
/// tracked changes is gone from the document, hidden text is not shown, and a
/// content control showing its placeholder ("click or tap here to enter text")
/// holds a prompt rather than content.
fn shown(node: Node<'_, '_>) -> bool {
    !node.ancestors().any(|a| {
        word_element(a, "rt")
            || word_element(a, "del")
            || word_element(a, "moveFrom")
            || (word_element(a, "sdt") && property(a, "sdtPr", "showingPlcHdr").is_some())
    }) && !node
        .ancestors()
        .find(|a| word_element(*a, "r"))
        .is_some_and(|run| on(property(run, "rPr", "vanish")))
}

/// Elements inside a field's instructions, such as the result of the inner
/// field in `{ IF { MERGEFIELD 性別 } = "男" ... }`: Word shows only the outer
/// field's result. Keyed by their start in the part.
fn field_instructions(xml: &Document<'_>, hidden: &HiddenBranches) -> BTreeSet<usize> {
    let mut open: Vec<bool> = vec![];
    let mut inside = BTreeSet::new();
    for node in xml.descendants().filter(|n| !hidden.contains(*n)) {
        if word_element(node, "fldChar") {
            match node.attribute((WORD, "fldCharType")) {
                Some("begin") => open.push(false),
                Some("separate") => {
                    if let Some(separated) = open.last_mut() {
                        *separated = true;
                    }
                }
                Some("end") => {
                    open.pop();
                }
                _ => {}
            }
        } else if node.is_element() && open.iter().any(|separated| !separated) {
            inside.insert(node.range().start);
        }
    }
    inside
}

/// Field codes are recorded for inspection, never treated as body text or
/// edited through the document content mapping.
pub(super) fn extract_field_codes(xml: &Document<'_>, part: &str) -> Vec<Value> {
    let hidden = HiddenBranches::new(xml, "docx");
    let mut result = Vec::new();
    let mut open: Vec<(String, bool)> = Vec::new();
    for node in xml.descendants().filter(|n| !hidden.contains(*n)) {
        if word_element(node, "fldSimple") {
            if let Some(instruction) = node.attribute((WORD, "instr")) {
                result.push(json!({"part":part,"instruction":instruction}));
            }
        } else if word_element(node, "fldChar") {
            match node.attribute((WORD, "fldCharType")) {
                Some("begin") => open.push((String::new(), false)),
                Some("separate") => {
                    if let Some((_, separated)) = open.last_mut() {
                        *separated = true;
                    }
                }
                Some("end") => {
                    if let Some((instruction, _)) = open.pop()
                        && !instruction.trim().is_empty()
                    {
                        result.push(json!({"part":part,"instruction":instruction}));
                    }
                }
                _ => {}
            }
        } else if word_element(node, "instrText")
            && let Some((instruction, false)) = open.last_mut()
        {
            instruction.push_str(node.text().unwrap_or(""));
        }
    }
    result
}

/// The content control bound to XML data (a cover page's title or author, for
/// example) that shows `node`; Word refills it from that data on opening.
pub(super) fn bound_control<'a, 'input>(node: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    node.ancestors()
        .filter(|a| word_element(*a, "sdt"))
        .find(|sdt| property(*sdt, "sdtPr", "dataBinding").is_some())
}

/// The store item and XPath of the data a content control is bound to.
pub(super) fn binding_key(sdt: Node<'_, '_>) -> Option<(String, String)> {
    let binding = property(sdt, "sdtPr", "dataBinding")?;
    Some((
        binding
            .attribute((WORD, "storeItemID"))
            .unwrap_or("")
            .to_ascii_uppercase(),
        binding.attribute((WORD, "xpath"))?.to_owned(),
    ))
}

/// Where a content control's data lives: the store item (a custom XML part or
/// the document properties), the XPath of its element and the namespace
/// prefixes the XPath uses.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Binding {
    pub store: String,
    pub xpath: String,
    pub prefixes: String,
    pub multiline: bool,
}

/// The binding of a plain text content control. Date, list and picture
/// controls show their data converted or chosen from a list, so an edit to
/// the text they show cannot be written back to the data.
pub(super) fn binding(sdt: Node<'_, '_>, place: &str) -> Result<Binding> {
    let binding =
        property(sdt, "sdtPr", "dataBinding").context("content control without binding")?;
    let text = property(sdt, "sdtPr", "text").with_context(|| {
        format!("{place} is a date, list, picture or other content control bound to document data, whose shown text differs from the data; edit it in Word")
    })?;
    Ok(Binding {
        store: binding
            .attribute((WORD, "storeItemID"))
            .unwrap_or("")
            .to_ascii_uppercase(),
        xpath: binding
            .attribute((WORD, "xpath"))
            .context("content control binding without xpath")?
            .to_owned(),
        prefixes: binding
            .attribute((WORD, "prefixMappings"))
            .unwrap_or("")
            .to_owned(),
        multiline: matches!(
            text.attribute((WORD, "multiLine")),
            Some("1" | "true" | "on")
        ),
    })
}

/// The text elements, tabs and line breaks a content control shows.
pub(super) fn control_nodes<'a, 'input>(sdt: Node<'a, 'input>) -> Vec<Node<'a, 'input>> {
    let Some(content) = sdt.children().find(|n| word_element(*n, "sdtContent")) else {
        return vec![];
    };
    content
        .descendants()
        .filter(|n| {
            (word_element(*n, "t") || text_break(*n)) && shown(*n) && !hidden_copy(*n, "docx")
        })
        .collect()
}

/// The text a content control shows once `edits` are made.
pub(super) fn control_text(sdt: Node<'_, '_>, edited: &BTreeMap<usize, &str>) -> String {
    control_nodes(sdt)
        .into_iter()
        .map(|node| match edited.get(&node.range().start) {
            Some(new) => (*new).to_owned(),
            None if word_element(node, "t") => node.text().unwrap_or("").to_owned(),
            None if word_element(node, "tab") => "\t".to_owned(),
            None => "\n".to_owned(),
        })
        .collect()
}

/// Edits that make a content control show `value`: its first text element
/// takes it and the other text, tabs and breaks are cleared.
pub(super) fn fill_control<'a, 'input>(
    sdt: Node<'a, 'input>,
    value: &str,
    place: &str,
) -> Result<Vec<(Node<'a, 'input>, String)>> {
    let nodes = control_nodes(sdt);
    let first = nodes
        .iter()
        .position(|n| word_element(*n, "t"))
        .with_context(|| {
            format!(
                "{place} shows the same document data but has no text to replace; edit it in Word"
            )
        })?;
    Ok(nodes
        .into_iter()
        .enumerate()
        .map(|(i, node)| {
            (
                node,
                if i == first {
                    value.to_owned()
                } else {
                    String::new()
                },
            )
        })
        .collect())
}

/// A tab or line break of a run, which an edit can remove or replace. Page and
/// column breaks lay out pages; they are not text.
pub(super) fn text_break(node: Node<'_, '_>) -> bool {
    node.parent().is_some_and(|p| word_element(p, "r"))
        && (word_element(node, "tab")
            || word_element(node, "cr")
            || word_element(node, "br")
                && !matches!(node.attribute((WORD, "type")), Some("page" | "column")))
}

/// On/off properties are on unless their value says otherwise.
fn on(node: Option<Node<'_, '_>>) -> bool {
    node.is_some_and(|n| !matches!(value(n), Some("0" | "false" | "off")))
}

/// Whether `run` is written bold, as authors set text apart: a Word run by
/// its own properties, a DrawingML run (`a:r`, `a:fld`) by the `b` of its
/// `a:rPr`.
fn written_bold(run: Node<'_, '_>) -> bool {
    if word_element(run, "r") {
        return on(property(run, "rPr", "b"));
    }
    run.children()
        .find(|n| n.has_tag_name((DRAWING, "rPr")))
        .is_some_and(|properties| matches!(properties.attribute("b"), Some("1" | "true")))
}

/// A count of grid columns: Word's tables have 63 at most, and the columns
/// are named as a sheet's, which has 16,384. A value beyond is not one.
fn number(node: Option<Node<'_, '_>>, default: usize) -> Result<usize> {
    let number = node
        .and_then(value)
        .map(|v| v.parse::<usize>().context("invalid Word table grid value"))
        .transpose()?
        .unwrap_or(default);
    ensure!(number <= 16_384, "invalid Word table grid value");
    Ok(number)
}

struct Text<'a, 'input, 'f> {
    text: String,
    /// The text the SmartArt graphics and charts of the part show, by the
    /// relationship naming each.
    drawn: &'f BTreeMap<String, String>,
    segments: Vec<Segment<'a, 'input>>,
    runs: usize,
    bold_runs: usize,
    /// The runs whose text or characters the text shows.
    run_nodes: Vec<Node<'a, 'input>>,
    /// See [`field_instructions`].
    instructions: &'f BTreeSet<usize>,
    hidden: &'f HiddenBranches,
}

impl<'a, 'input, 'f> Text<'a, 'input, 'f> {
    fn new(
        instructions: &'f BTreeSet<usize>,
        hidden: &'f HiddenBranches,
        drawn: &'f BTreeMap<String, String>,
    ) -> Self {
        Self {
            text: String::new(),
            drawn,
            segments: vec![],
            runs: 0,
            bold_runs: 0,
            run_nodes: vec![],
            instructions,
            hidden,
        }
    }

    fn push(&mut self, node: Option<Node<'a, 'input>>, text: &str) {
        let start = self.text.len();
        self.text.push_str(text);
        self.segments.push(Segment {
            node,
            range: start..self.text.len(),
        });
    }

    /// Appends the visible text of one paragraph; nested paragraphs (text boxes)
    /// are blocks of their own.
    fn paragraph(&mut self, paragraph: Node<'a, 'input>) {
        let mark = (self.text.len(), self.segments.len());
        if !self.text.is_empty() {
            self.push(None, "\n");
        }
        let before = self.text.len();
        for node in paragraph.descendants().filter(|n| {
            nearest(*n, "p") == Some(paragraph)
                && !self.hidden.contains(*n)
                && shown(*n)
                && !self.instructions.contains(&n.range().start)
        }) {
            let in_run = node.parent().is_some_and(|p| word_element(p, "r"));
            let shows_text = word_element(node, "t") && node.text().is_some_and(|t| !t.is_empty())
                || word_element(node, "noBreakHyphen")
                || word_element(node, "sym")
                || word_element(node, "ptab");
            if in_run
                && shows_text
                && let Some(run) = node.parent()
                && self.run_nodes.last() != Some(&run)
            {
                self.run_nodes.push(run);
            }
            // The text of a SmartArt graphic or a chart in the paragraph,
            // which Word draws, shown on a line of its own.
            let graphic = if node.has_tag_name((DIAGRAM_NS, "relIds")) {
                node.attribute((REL, "dm"))
            } else if node.has_tag_name((CHART_NS, "chart")) {
                node.attribute((REL, "id"))
            } else {
                None
            };
            if let Some(text) = graphic.and_then(|id| self.drawn.get(id)) {
                if self.text.len() > before {
                    self.push(None, "\n");
                }
                self.push(None, text);
                continue;
            }
            // Characters Word draws itself are shown but cannot be edited as text.
            if in_run && word_element(node, "noBreakHyphen") {
                self.push(None, "\u{2011}");
            } else if in_run && word_element(node, "sym") {
                if let Some(symbol) = node
                    .attribute((WORD, "char"))
                    .and_then(|code| u32::from_str_radix(code, 16).ok())
                    .and_then(char::from_u32)
                {
                    self.push(None, &symbol.to_string());
                }
            } else if in_run && word_element(node, "ptab") {
                self.push(None, "\t");
            } else if node.has_tag_name((MATH, "t")) {
                self.push(None, node.text().unwrap_or(""));
            } else if word_element(node, "t") {
                let text = node.text().unwrap_or("");
                if !text.is_empty() {
                    self.runs += 1;
                    if on(node.parent().and_then(|r| property(r, "rPr", "b"))) {
                        self.bold_runs += 1;
                    }
                }
                self.push(Some(node), text);
            } else if text_break(node) {
                self.push(
                    Some(node),
                    if word_element(node, "tab") {
                        "\t"
                    } else {
                        "\n"
                    },
                );
            }
        }
        if self.text.len() == before {
            // An empty paragraph adds no line.
            self.text.truncate(mark.0);
            self.segments.truncate(mark.1);
        }
    }

    fn block(
        self,
        address: String,
        fill: bool,
        place: Option<super::word_fonts::TablePlace>,
    ) -> Block<'a, 'input> {
        Block {
            address,
            application: "Word",
            breaks: true,
            bold: crate::fonts::Share::of(self.bold_runs, self.runs),
            text: self.text,
            segments: self.segments,
            fill,
            in_table: place.is_some(),
            runs: self.run_nodes,
            place,
            empty: None,
        }
    }
}

/// What a table cell shows, in order: the text of consecutive paragraphs as one
/// block, or a table nested in the cell.
enum Content<'a, 'input> {
    Text(Block<'a, 'input>),
    Table(Measured<'a, 'input>),
}

struct GridCell<'a, 'input> {
    node: Node<'a, 'input>,
    row: usize,
    column: usize,
    span: usize,
    /// The last row of a vertically merged cell, else the cell's own row.
    bottom: usize,
    continued: bool,
    fill: bool,
    content: Vec<Content<'a, 'input>>,
}

impl GridCell<'_, '_> {
    /// Grid columns and rows the content needs: a nested table its own, a block one.
    fn size(&self) -> (usize, usize) {
        let mut width = 1;
        let mut height = 0;
        for content in &self.content {
            match content {
                Content::Text(_) => height += 1,
                Content::Table(table) => {
                    width = width.max(table.width());
                    height += table.height();
                }
            }
        }
        (width, height.max(1))
    }
}

/// A table measured for the grid. A cell holding a table takes as many grid
/// columns and rows as that table needs, so its table row and Word grid column
/// may take several.
struct Measured<'a, 'input> {
    node: Node<'a, 'input>,
    rows: Vec<Node<'a, 'input>>,
    cells: Vec<GridCell<'a, 'input>>,
    /// Grid columns of each Word grid column.
    columns: Vec<usize>,
    /// Grid rows of each table row.
    heights: Vec<usize>,
}

impl Measured<'_, '_> {
    fn width(&self) -> usize {
        self.columns.iter().sum()
    }
    fn height(&self) -> usize {
        self.heights.iter().sum()
    }
}

/// Adds the text of `paragraphs`, when they show any, as a block of the cell.
fn push_text<'a, 'input>(
    content: &mut Vec<Content<'a, 'input>>,
    paragraphs: Option<Text<'a, 'input, '_>>,
    fill: bool,
    place: &super::word_fonts::TablePlace,
) {
    if let Some(text) = paragraphs
        && !text.text.is_empty()
    {
        content.push(Content::Text(text.block(
            String::new(),
            fill,
            Some(place.clone()),
        )));
    }
}

/// How deep tables may lie one within another.
const MAX_TABLE_DEPTH: usize = 32;

fn measure<'a, 'input>(
    table: Node<'a, 'input>,
    instructions: &BTreeSet<usize>,
    hidden: &HiddenBranches,
    drawn: &BTreeMap<String, String>,
) -> Result<Measured<'a, 'input>> {
    // Each table is read with all it holds, the tables within it again for
    // themselves: tables one within another far deeper than documents nest
    // them would be read over and over.
    ensure!(
        table
            .ancestors()
            .skip(1)
            .filter(|n| word_element(*n, "tbl"))
            .take(MAX_TABLE_DEPTH)
            .count()
            < MAX_TABLE_DEPTH,
        "Word tables are nested deeper than {MAX_TABLE_DEPTH}"
    );
    let rows: Vec<_> = table
        .descendants()
        .filter(|n| word_element(*n, "tr") && nearest(*n, "tbl") == Some(table))
        .collect();
    let mut cells = vec![];
    for (r, tr) in rows.iter().enumerate() {
        let mut column = number(property(*tr, "trPr", "gridBefore"), 0)?;
        for tc in tr
            .descendants()
            .filter(|n| word_element(*n, "tc") && nearest(*n, "tr") == Some(*tr))
        {
            let span = number(property(tc, "tcPr", "gridSpan"), 1)?.max(1);
            let merge = property(tc, "tcPr", "vMerge");
            cells.push((
                GridCell {
                    node: tc,
                    row: r,
                    column,
                    span,
                    bottom: r,
                    continued: merge.is_some_and(|m| value(m).is_none_or(|v| v == "continue")),
                    fill: property(tc, "tcPr", "shd")
                        .and_then(|s| s.attribute((WORD, "fill")))
                        .is_some_and(|f| {
                            !f.eq_ignore_ascii_case("auto") && !f.eq_ignore_ascii_case("FFFFFF")
                        }),
                    content: vec![],
                },
                merge.is_some_and(|m| value(m) == Some("restart")),
            ));
            column += span;
        }
    }
    let grid = cells
        .iter()
        .map(|(c, _)| c.column + c.span)
        .max()
        .unwrap_or(1)
        .max(1);
    let continued: BTreeSet<(usize, usize)> = cells
        .iter()
        .filter(|(cell, _)| cell.continued)
        .map(|(cell, _)| (cell.row, cell.column))
        .collect();
    let mut measured = vec![];
    for (mut cell, restart) in cells {
        if restart {
            while continued.contains(&(cell.bottom + 1, cell.column)) {
                cell.bottom += 1;
            }
        }
        let place = super::word_fonts::TablePlace {
            first_row: cell.row == 0,
            last_row: cell.bottom + 1 == rows.len(),
            first_column: cell.column == 0,
            last_column: cell.column + cell.span == grid,
        };
        // The cell's own paragraphs, text boxes included, and the tables in it;
        // those tables' paragraphs are their cells'. A continued part of a
        // vertically merged cell keeps all its text in one block.
        let mut content = vec![];
        let mut paragraphs: Option<Text<'a, 'input, '_>> = None;
        for node in cell.node.descendants().filter(|n| {
            !hidden.contains(*n)
                && (cell.continued
                    || nearest(*n, "tc") == Some(cell.node)
                    || !word_element(*n, "p"))
        }) {
            if word_element(node, "p") {
                paragraphs
                    .get_or_insert_with(|| Text::new(instructions, hidden, drawn))
                    .paragraph(node);
            } else if word_element(node, "tbl")
                && !cell.continued
                && nearest(node, "tc") == Some(cell.node)
            {
                let nested = measure(node, instructions, hidden, drawn)?;
                if !nested.rows.is_empty() {
                    push_text(&mut content, paragraphs.take(), cell.fill, &place);
                    content.push(Content::Table(nested));
                }
            }
        }
        push_text(&mut content, paragraphs, cell.fill, &place);
        cell.content = content;
        measured.push(cell);
    }
    let mut columns = vec![1; grid];
    let mut heights = vec![1; rows.len()];
    let mut sizing: Vec<_> = measured.iter().filter(|c| !c.continued).collect();
    sizing.sort_by_key(|c| c.span);
    for cell in &sizing {
        let (width, _) = cell.size();
        let have: usize = columns[cell.column..cell.column + cell.span].iter().sum();
        if have < width {
            columns[cell.column + cell.span - 1] += width - have;
        }
    }
    sizing.sort_by_key(|c| c.bottom - c.row);
    for cell in &sizing {
        let (_, height) = cell.size();
        let have: usize = heights[cell.row..=cell.bottom].iter().sum();
        if have < height {
            heights[cell.bottom] += height - have;
        }
    }
    Ok(Measured {
        node: table,
        rows,
        cells: measured,
        columns,
        heights,
    })
}

/// Whether `table` draws no borders: its own and its cells' borders are none,
/// and no table style can draw them.
fn borderless(table: Node<'_, '_>) -> bool {
    let none = |borders: Node<'_, '_>| {
        borders
            .children()
            .filter(|n| n.is_element())
            .all(|side| matches!(value(side), Some("nil" | "none")))
    };
    let own = match property(table, "tblPr", "tblBorders") {
        Some(borders) => none(borders),
        None => property(table, "tblPr", "tblStyle").is_none(),
    };
    own && table
        .descendants()
        .filter(|n| word_element(*n, "tc") && nearest(*n, "tbl") == Some(table))
        .all(|tc| property(tc, "tcPr", "tcBorders").is_none_or(none))
}

/// Places a measured table with its top left cell at grid row `top` and grid
/// column `left` (from 0), at least `width` grid columns wide: its last column
/// takes the rest of the cell it is nested in. Only the rows of an outermost
/// table are rows of the document; a nested table's rows are in its parent's.
fn place<'a, 'input>(
    table: Measured<'a, 'input>,
    (top, left): (usize, usize),
    width: usize,
    parent: Option<&str>,
    nested: bool,
    output: &mut Layout<'a, 'input>,
    laid: &mut dyn FnMut(Block<'a, 'input>),
) -> Result<()> {
    let mut columns = table.columns.clone();
    let total = table.width();
    if width > total {
        *columns.last_mut().unwrap() += width - total;
    }
    let mut x = vec![left];
    for c in &columns {
        x.push(x.last().unwrap() + c);
    }
    let mut y = vec![top];
    for h in &table.heights {
        y.push(y.last().unwrap() + h);
    }
    let address = |row: usize, column: usize| -> Result<String> {
        Ok(format!("{}{}", column_name(column as u32 + 1)?, row))
    };
    let range =
        |(row, column): (usize, usize), (bottom, right): (usize, usize)| -> Result<String> {
            Ok(format!(
                "{}:{}",
                address(row, column)?,
                address(bottom, right)?
            ))
        };
    // A table drawn without borders whose every filled cell holds a table lays
    // those tables out side by side; it is no table of its own, and they are
    // its parent's.
    let frame = borderless(table.node)
        && table.cells.iter().any(|c| !c.content.is_empty())
        && table.cells.iter().all(|c| {
            c.content.is_empty() || c.content.iter().any(|c| matches!(c, Content::Table(_)))
        });
    let caption = property(table.node, "tblPr", "tblCaption")
        .and_then(value)
        .filter(|caption| !output.table_names.contains(*caption));
    let name = caption.map_or_else(
        || format!("table-{}", output.tables.len() + 1),
        str::to_owned,
    );
    let index = output.tables.len();
    if !frame {
        output.tables.push(Value::Null);
    }
    let inner = if frame {
        parent.map(str::to_owned)
    } else {
        Some(name.clone())
    };
    if !nested {
        for (r, tr) in table.rows.iter().enumerate() {
            for row in y[r]..y[r + 1] {
                output.rows.insert(row, *tr);
            }
        }
    }
    let mut emphasis = vec![];
    for cell in table.cells {
        let (left, right) = (x[cell.column], x[cell.column + cell.span] - 1);
        let top = y[cell.row];
        let bottom = if cell.continued {
            top
        } else {
            y[cell.bottom + 1] - 1
        };
        if cell.content.is_empty() && cell.fill {
            emphasis.push((cell.row, true));
        }
        if cell.content.is_empty() && (right > left || bottom > top) {
            output.merges.push(range((top, left), (bottom, right))?);
        }
        let count = cell.content.len();
        let mut row = top;
        for (k, content) in cell.content.into_iter().enumerate() {
            match content {
                Content::Text(mut block) => {
                    let last = if k + 1 == count { bottom } else { row };
                    block.address = address(row, left)?;
                    emphasis.push((
                        cell.row,
                        block.bold == crate::fonts::Share::Every || cell.fill,
                    ));
                    if right > left || last > row {
                        output.merges.push(range((row, left), (last, right))?);
                    }
                    laid(block);
                    row = last + 1;
                }
                Content::Table(nested) => {
                    let height = nested.height();
                    place(
                        nested,
                        (row, left),
                        right - left + 1,
                        inner.as_deref(),
                        true,
                        output,
                        laid,
                    )?;
                    row += height;
                }
            }
        }
    }
    if frame {
        return Ok(());
    }
    let mut definition = json!({"name":name,
        "range":range((top, left), (y[table.rows.len()] - 1, x[columns.len()] - 1))?,
        "totals_rows":0});
    if let Some(header_rows) = header_rows(&table.rows, &emphasis) {
        definition["header_rows"] = json!(table.heights[..header_rows].iter().sum::<usize>());
    }
    if table.heights.iter().any(|height| *height > 1) {
        definition["row_heights"] = json!(table.heights);
    }
    if let Some(parent) = parent {
        definition["parent"] = json!(parent);
    }
    output.table_names.insert(name);
    output.tables[index] = definition;
    Ok(())
}

/// `drawn` gives the text of the part's SmartArt graphics and charts, by
/// relationship ([`super::word_drawn_texts`]).
pub(super) fn layout<'a, 'input>(
    xml: &'a Document<'input>,
    drawn: &BTreeMap<String, String>,
) -> Result<Layout<'a, 'input>> {
    let mut blocks = vec![];
    let mut layout = laid_out(xml, drawn, &mut |block| blocks.push(block))?;
    layout.blocks = blocks;
    Ok(layout)
}

/// The [`layout`] of `xml` without its blocks: what [`Layout::restructure`]
/// reads of it. A long document's blocks took twice the memory of its rows.
pub(super) fn rows_layout<'a, 'input>(
    xml: &'a Document<'input>,
    drawn: &BTreeMap<String, String>,
) -> Result<Layout<'a, 'input>> {
    laid_out(xml, drawn, &mut |_| {})
}

/// The [`layout`] of `xml`, whose blocks are handed to `laid` in their order
/// rather than kept.
fn laid_out<'a, 'input>(
    xml: &'a Document<'input>,
    drawn: &BTreeMap<String, String>,
    laid: &mut dyn FnMut(Block<'a, 'input>),
) -> Result<Layout<'a, 'input>> {
    let mut output = Layout {
        blocks: vec![],
        merges: vec![],
        tables: vec![],
        table_names: BTreeSet::new(),
        rows: BTreeMap::new(),
        blank: None,
    };
    let hidden = HiddenBranches::new(xml, "docx");
    let instructions = field_instructions(xml, &hidden);
    let mut row = 1;
    for node in xml.descendants().filter(|n| !hidden.contains(*n)) {
        if word_element(node, "tbl") && nearest(node, "tbl").is_none() {
            let table = measure(node, &instructions, &hidden, drawn)?;
            if !table.rows.is_empty() {
                let height = table.height();
                place(table, (row, 0), 0, None, false, &mut output, laid)?;
                row += height;
            }
        } else if word_element(node, "p") && nearest(node, "tc").is_none() {
            let mut text = Text::new(&instructions, &hidden, drawn);
            text.paragraph(node);
            if !text.text.is_empty() {
                laid(text.block(format!("A{row}"), false, None));
                output.rows.insert(row, node);
                row += 1;
            }
        }
    }
    if output.rows.is_empty() {
        output.blank = xml
            .descendants()
            .rfind(|n| word_element(*n, "p") && takes_first_text(*n));
    }
    Ok(output)
}

/// The header rows the table tells: rows Word repeats as a header; otherwise
/// leading rows that are entirely bold or shaded. `None` when it tells none,
/// and structure inference reads them from the table's cells.
fn header_rows(rows: &[Node<'_, '_>], emphasis: &[(usize, bool)]) -> Option<usize> {
    let repeated = rows
        .iter()
        .take_while(|tr| on(property(**tr, "trPr", "tblHeader")))
        .count();
    if repeated > 0 {
        return Some(repeated);
    }
    let mut row_emphasis = vec![(0usize, true); rows.len()];
    for &(row, emphasized) in emphasis {
        row_emphasis[row].0 += 1;
        row_emphasis[row].1 &= emphasized;
    }
    let emphasized = row_emphasis
        .iter()
        .take_while(|(count, all)| *count > 0 && *all)
        .count();
    (emphasized > 0 && emphasized < rows.len()).then_some(emphasized)
}

/// What an edit of a block writes.
pub(super) struct Edited<'a, 'input> {
    /// The new content of each element the edit changes: text, in which a
    /// line break or tab stands for a break or tab of the run.
    pub nodes: Vec<(Node<'a, 'input>, String)>,
    /// The text replaced that was written in another format than the new
    /// text takes, that of the first run replaced.
    pub merged: Vec<String>,
}

/// Maps an edit of a block's text to new content for the elements it touches.
/// Each place that changes must stay within one paragraph; when it spans
/// runs, the first run takes the new text as Word does when typing over a
/// selection. Text in a format of its own between two places that change keeps
/// it (see [`crate::text_changes`]), as does text `fixed` tells an application
/// fills in, such as a field.
pub(super) fn edit<'a, 'input>(
    block: &Block<'a, 'input>,
    after: &str,
    fixed: &dyn Fn(Node<'a, 'input>) -> bool,
) -> Result<Edited<'a, 'input>> {
    let before = block.text.as_str();
    let mut out = Edited {
        nodes: vec![],
        merged: vec![],
    };
    if before == after {
        return Ok(out);
    }
    let application = block.application;
    // The format of each segment, that of its run, which is read once; none
    // for a break or a character the application draws itself.
    let mut looks: Vec<Option<Look>> = Vec::with_capacity(block.segments.len());
    let mut run = None;
    for segment in &block.segments {
        let parent = segment
            .node
            .and_then(|node| node.parent())
            .map(|run| run.id());
        looks.push(match segment.node {
            None => None,
            Some(_) if parent.is_some() && run == parent => looks.last().cloned().flatten(),
            Some(node) => Some(Look::of(node, fixed(node))),
        });
        run = parent;
    }
    let mut units: Vec<Range<usize>> = vec![];
    for (index, segment) in block.segments.iter().enumerate() {
        match units.last_mut() {
            Some(unit)
                if index > 0 && looks[index].is_some() && looks[index - 1] == looks[index] =>
            {
                unit.end = segment.range.end;
            }
            _ => units.push(segment.range.clone()),
        }
    }
    // What each segment touched takes in place of parts of its text.
    let mut parts: BTreeMap<usize, Vec<(Range<usize>, &str)>> = BTreeMap::new();
    for change in crate::text_changes::changes(before, after, &units) {
        let inserted = &after[change.new.clone()];
        ensure!(
            !inserted.contains('\r'),
            "{application} text replacement cannot contain a carriage return in {}; write a line break as \\n",
            block.address
        );
        ensure!(
            block.breaks || !inserted.contains('\n'),
            "{application} text in {} cannot take new line breaks; edit the lines in {application}",
            block.address
        );
        let editable =
            |segment: &Segment<'a, 'input>| segment.node.is_some_and(|node| !fixed(node));
        let touched = touched_segments(block, &change.old, &editable);
        // Repeated text lets the same change sit further left, as when deleting the
        // first of "注意" + "注意事項"; when that would leave other text in the runs,
        // which runs the user meant, and so the formatting the result keeps, is unknown.
        if let Some((left, left_new)) = &change.left {
            let left_touched = touched_segments(block, left, &editable);
            let region = touched
                .first()
                .min(left_touched.first())
                .copied()
                .unwrap_or(0)
                ..touched
                    .last()
                    .max(left_touched.last())
                    .map_or(0, |last| last + 1);
            ensure!(
                run_texts(
                    block,
                    region.clone(),
                    &replaced(block, &touched, &change.old, inserted)
                ) == run_texts(
                    block,
                    region,
                    &replaced(block, &left_touched, left, &after[left_new.clone()])
                ),
                "the edit in {} could apply to more than one run because the text around it repeats; include unrepeated text in the change, or edit it in {application}",
                block.address
            );
        }
        ensure!(
            !touched.is_empty() && touched.iter().all(|&k| block.segments[k].node.is_some()),
            "{}",
            if application == "Word" {
                format!(
                    "the edit crosses a paragraph boundary or a character Word draws itself (non-breaking hyphen, symbol, equation, the text of a SmartArt graphic or chart) in {}; line breaks and tabs can be edited within a paragraph, but paragraphs cannot be split or joined",
                    block.address
                )
            } else if block.breaks {
                format!(
                    "the edit crosses a paragraph boundary in {}; line breaks and tabs can be edited within a paragraph, but paragraphs cannot be split or joined (add or delete paragraphs with documents rows)",
                    block.address
                )
            } else {
                format!(
                    "the edit crosses a line or paragraph break in {}; edit each line separately",
                    block.address
                )
            }
        );
        if !inserted.is_empty() {
            let mut merged = String::new();
            for &k in &touched[1..] {
                if looks[k] != looks[touched[0]] {
                    merged.push_str(&before[taken(&block.segments[k].range, &change.old)]);
                }
            }
            if !merged.trim().is_empty() {
                out.merged.push(merged);
            }
        }
        for (k, range, new) in replaced(block, &touched, &change.old, inserted) {
            parts.entry(k).or_default().push((range, new));
        }
    }
    for (k, parts) in parts {
        let segment = &block.segments[k];
        out.nodes.push((
            segment.node.context("a segment without its element")?,
            with_parts(block, k, &parts),
        ));
    }
    Ok(out)
}

/// How the run of a text element looks, and what holds it: text of two runs
/// that agree stays as it looks when the one takes the text of the other.
#[derive(Clone, PartialEq)]
struct Look {
    properties: String,
    holder: Option<roxmltree::NodeId>,
    fixed: bool,
}

impl Look {
    fn of(node: Node<'_, '_>, fixed: bool) -> Self {
        let source = node.document().input_text();
        let run = node.parent();
        let mut properties = String::new();
        if let Some(element) = run.and_then(|run| {
            run.children()
                .find(|n| word_element(*n, "rPr") || n.has_tag_name((DRAWING, "rPr")))
        }) {
            // The language and the marks of the spelling check do not show.
            for attribute in element.attributes() {
                if !["lang", "altLang", "dirty", "err", "smtClean", "noProof"]
                    .contains(&attribute.name())
                {
                    properties.push_str(&format!("{}={} ", attribute.name(), attribute.value()));
                }
            }
            for child in element.children().filter(Node::is_element) {
                match child.tag_name().name() {
                    "lang" | "noProof" | "rPrChange" => {}
                    // Which face a character takes, not a face.
                    "rFonts" if child.attributes().all(|a| a.name() == "hint") => {}
                    _ => properties.push_str(&source[child.range()]),
                }
            }
        }
        Self {
            properties,
            holder: run.and_then(|run| run.parent()).map(|holder| holder.id()),
            fixed,
        }
    }
}

/// The part of `segment` that `change` takes.
fn taken(segment: &Range<usize>, change: &Range<usize>) -> Range<usize> {
    let start = change.start.clamp(segment.start, segment.end);
    start..change.end.clamp(start, segment.end)
}

/// What each of the segments `touched` takes for the part of it in `old` when
/// that becomes `inserted`: the first the new text, the others nothing.
fn replaced<'t>(
    block: &Block<'_, '_>,
    touched: &[usize],
    old: &Range<usize>,
    inserted: &'t str,
) -> Vec<(usize, Range<usize>, &'t str)> {
    touched
        .iter()
        .enumerate()
        .map(|(position, &k)| {
            (
                k,
                taken(&block.segments[k].range, old),
                if position == 0 { inserted } else { "" },
            )
        })
        .collect()
}

/// The text of the segment `k` with `parts` of it, in order, replaced.
fn with_parts(block: &Block<'_, '_>, k: usize, parts: &[(Range<usize>, &str)]) -> String {
    let range = &block.segments[k].range;
    let mut text = String::new();
    let mut at = range.start;
    for (part, new) in parts {
        text.push_str(&block.text[at..part.start]);
        text.push_str(new);
        at = part.end;
    }
    text.push_str(&block.text[at..range.end]);
    text
}

/// The text each run of the segments `region` of the block holds after
/// `replaced`, keyed by the run's position in the part.
fn run_texts(
    block: &Block<'_, '_>,
    region: Range<usize>,
    replaced: &[(usize, Range<usize>, &str)],
) -> Vec<(usize, String)> {
    let mut runs: Vec<(usize, String)> = vec![];
    let mut next = replaced.iter().peekable();
    for k in region {
        let part = next.next_if(|(touched, ..)| *touched == k);
        let segment = &block.segments[k];
        let Some(node) = segment.node else {
            continue;
        };
        let parts: Vec<(Range<usize>, &str)> = part
            .iter()
            .map(|(_, range, new)| (range.clone(), *new))
            .collect();
        let text = with_parts(block, k, &parts);
        let run = node
            .parent()
            .map_or(node.range().start, |r| r.range().start);
        match runs.last_mut() {
            Some((last, joined)) if *last == run => joined.push_str(&text),
            _ => runs.push((run, text)),
        }
    }
    runs
}

/// The segments an edit of `old` changes, by their places in the block. An
/// insertion joins the run ending there, else the run starting there, and one
/// that is `editable` before one that is not.
fn touched_segments<'a, 'input>(
    block: &Block<'a, 'input>,
    old: &Range<usize>,
    editable: &dyn Fn(&Segment<'a, 'input>) -> bool,
) -> Vec<usize> {
    let (start, end) = (old.start, old.end);
    let segments = &block.segments;
    if start < end {
        let first = segments.partition_point(|s| s.range.end <= start);
        return (first..segments.len())
            .take_while(|&k| segments[k].range.start < end)
            .filter(|&k| start < segments[k].range.end)
            .collect();
    }
    let first = segments.partition_point(|s| s.range.end < start);
    let beside = || {
        (first..segments.len())
            .take_while(|&k| segments[k].range.start <= start)
            .filter(|&k| segments[k].node.is_some())
    };
    let ending = |k: &usize| {
        let range = &segments[*k].range;
        range.end == start && !range.is_empty()
    };
    beside()
        .filter(|&k| editable(&segments[k]))
        .find(ending)
        .or_else(|| beside().find(|&k| editable(&segments[k])))
        .or_else(|| beside().find(ending))
        .or_else(|| beside().next())
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "manual performance measurement"]
    fn bench_word_efficiency() {
        use std::time::Instant;
        let rows = 1200;
        let row =
            "<w:tr><w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>x</w:t></w:r></w:p></w:tc></w:tr>";
        let xml = document(&format!("<w:tbl>{}</w:tbl>", row.repeat(rows)));
        let parsed = Document::parse(&xml).unwrap();
        let start = Instant::now();
        let result = layout(&parsed, &BTreeMap::new()).unwrap();
        eprintln!(
            "table_ms={} rows={}",
            start.elapsed().as_millis(),
            result.rows.len()
        );

        let choice = "<w:p><w:r><w:drawing/></w:r></w:p>".repeat(1200);
        let fallback = "<w:p><w:r><w:t>x</w:t></w:r></w:p>".repeat(1200);
        let xml = document(&format!(
            "<mc:AlternateContent><mc:Choice Requires=\"w\">{choice}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"
        ));
        let parsed = Document::parse(&xml).unwrap();
        let start = Instant::now();
        let result = layout(&parsed, &BTreeMap::new()).unwrap();
        eprintln!(
            "alternate_ms={} blocks={}",
            start.elapsed().as_millis(),
            result.blocks.len()
        );

        let xml = document(&format!(
            "<w:p>{}</w:p>",
            "<w:r><w:t>x</w:t></w:r>".repeat(1200)
        ));
        let parsed = Document::parse(&xml).unwrap();
        let result = layout(&parsed, &BTreeMap::new()).unwrap();
        let start = Instant::now();
        let edited = edit(&result.blocks[0], "replacement", &|_| false)
            .unwrap()
            .nodes;
        eprintln!(
            "edit_ms={} runs={}",
            start.elapsed().as_millis(),
            edited.len()
        );
    }

    #[test]
    fn cached_hidden_branches_match_direct_scan() {
        let xml = document(
            "<mc:AlternateContent><mc:Choice Requires=\"w\"><w:p><w:r><w:t>first</w:t></w:r></w:p></mc:Choice><mc:Fallback><w:p><w:r><w:t>copy</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent><mc:AlternateContent><mc:Choice Requires=\"w\"><w:p><w:r><w:drawing/></w:r></w:p></mc:Choice><mc:Fallback><w:p><w:r><w:t>visible</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent>",
        );
        let parsed = Document::parse(&xml).unwrap();
        let hidden = HiddenBranches::new(&parsed, "docx");
        for node in parsed.descendants() {
            assert_eq!(hidden.contains(node), hidden_copy(node, "docx"));
        }
    }

    fn document(body: &str) -> String {
        format!(
            r#"<w:document xmlns:w="{WORD}" xmlns:mc="{MARKUP_COMPATIBILITY}"><w:body>{body}</w:body></w:document>"#
        )
    }
    fn p(text: &str) -> String {
        format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
    }
    fn tc(properties: &str, content: &str) -> String {
        format!("<w:tc><w:tcPr>{properties}</w:tcPr>{content}</w:tc>")
    }
    fn cells(layout: &Layout<'_, '_>) -> Vec<(String, String)> {
        layout
            .blocks
            .iter()
            .map(|b| (b.address.clone(), b.text.clone()))
            .collect()
    }

    #[test]
    fn tables_keep_rows_columns_and_merges() {
        let nested = format!(
            "<w:tbl><w:tr>{}{}</w:tr></w:tbl>",
            tc("", &p("内1")),
            tc("", &p("内2"))
        );
        let body = document(&format!(
            "{}<w:tbl><w:tr>{}{}{}</w:tr><w:tr>{}{}{}</w:tr><w:tr>{}{}{}</w:tr><w:tr><w:trPr><w:gridBefore w:val=\"1\"/></w:trPr>{}</w:tr></w:tbl>{}",
            p("受注一覧"),
            tc(r#"<w:gridSpan w:val="2"/>"#, &p("見出し")),
            tc("", &p("型")),
            tc("", ""),
            tc(r#"<w:vMerge w:val="restart"/>"#, &p("ヘッダ")),
            tc(
                "",
                "<w:p><w:r><w:t>受注</w:t></w:r><w:proofErr/><w:r><w:rPr><w:b/></w:rPr><w:t>番号</w:t></w:r></w:p><w:p/>"
            ),
            tc("", &(nested + &p("後"))),
            tc("<w:vMerge/>", "<w:p/>"),
            tc("", &p("数量")),
            tc("", ""),
            tc(r#"<w:gridSpan w:val="2"/>"#, &p("備考")),
            p("本文")
        ));
        let xml = Document::parse(&body).unwrap();
        let layout = layout(&xml, &BTreeMap::new()).unwrap();
        assert_eq!(
            cells(&layout),
            [
                ("A1", "受注一覧"),
                ("A2", "見出し"),
                ("C2", "型"),
                ("A3", "ヘッダ"),
                ("B3", "受注番号"),
                // The nested 1x2 table widens the third column to C:D and its
                // row to two grid rows; the text after it takes the row below.
                ("C3", "内1"),
                ("D3", "内2"),
                ("C4", "後"),
                ("B5", "数量"),
                ("B6", "備考"),
                ("A7", "本文"),
            ]
            .map(|(a, t)| (a.to_owned(), t.to_owned()))
        );
        assert_eq!(
            layout.merges,
            [
                "A2:B2", "C2:D2", "A3:A5", "B3:B4", "C4:D4", "C5:D5", "B6:D6"
            ]
        );
        assert_eq!(
            layout.tables,
            [
                json!({"name":"table-1","range":"A2:E6","totals_rows":0,"row_heights":[1,2,1,1]}),
                json!({"name":"table-2","range":"C3:D3","totals_rows":0,"parent":"table-1"})
            ]
        );
        let styles = super::super::word_fonts::WordStyles::new(&BTreeMap::new()).unwrap();
        let sheet = crate::extraction::sheet_view(
            &sheet(
                &xml,
                "document",
                "word/document.xml",
                &styles,
                &BTreeMap::new(),
            )
            .unwrap(),
        )
        .unwrap();
        // Made as the blocks are laid out, it is the sheet of the layout.
        assert_eq!(
            sheet,
            crate::extraction::sheet_view(
                &blocks_sheet(
                    "document",
                    "word/document.xml",
                    &layout.blocks,
                    &layout.merges,
                    &layout.tables,
                    &|block| styles.block_font(block),
                )
                .unwrap()
            )
            .unwrap()
        );
        // Text bold in part is not a bold cell, and is bold where it is:
        // 番号 of 受注番号.
        assert_eq!(
            sheet["cells"][4]["style"],
            json!({"bold":false,"fill":0,"border":1,"partial":{"bold":[[2,4]]}})
        );
        assert_eq!(sheet["cells"][0]["style"]["border"], 0);
    }

    #[test]
    fn header_rows_follow_repeat_marks_or_emphasis_and_are_left_out_otherwise() {
        let row = |header: &str, cells: &[&str]| {
            format!(
                "<w:tr><w:trPr>{header}</w:trPr>{}</w:tr>",
                cells.iter().map(|c| tc("", c)).collect::<String>()
            )
        };
        let bold = "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>項目</w:t></w:r></w:p>";
        let shaded = tc(r#"<w:shd w:val="clear" w:fill="D9D9D9"/>"#, &p("値"));
        let cases = [
            (
                format!(
                    "{}{}{}",
                    row("<w:tblHeader/>", &[&p("a"), &p("b")]),
                    row("<w:tblHeader/>", &[&p("c"), &p("d")]),
                    row("", &[&p("e"), &p("f")])
                ),
                json!(2),
            ),
            (
                format!(
                    "<w:tr>{}{shaded}</w:tr>{}",
                    tc("", bold),
                    row("", &[&p("x"), &p("y")])
                ),
                json!(1),
            ),
            (
                format!(
                    "{}{}",
                    row("", &[&p("項目"), &p("値")]),
                    row("", &[&p("x"), &p("y")])
                ),
                Value::Null,
            ),
            (
                format!(
                    "{}{}",
                    row("", &[&p("a"), &p("b"), &p("c")]),
                    row("", &[&p("x"), &p("y"), &p("z")])
                ),
                Value::Null,
            ),
        ];
        for (rows, expected) in cases {
            let body = document(&format!("<w:tbl>{rows}</w:tbl>"));
            let xml = Document::parse(&body).unwrap();
            assert_eq!(
                layout(&xml, &BTreeMap::new()).unwrap().tables[0]["header_rows"],
                expected,
                "{rows}"
            );
        }
    }

    #[test]
    fn text_box_in_a_cell_joins_the_cell_and_breaks_and_tabs_are_kept() {
        let text_box = format!(
            "<w:p><w:r><w:t>画面</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires=\"wps\"><w:txbxContent>{}</w:txbxContent></mc:Choice><mc:Fallback><w:txbxContent>{}</w:txbxContent></mc:Fallback></mc:AlternateContent></w:r></w:p>",
            p("注記"),
            p("注記")
        );
        let body = document(&format!(
            "<w:tbl><w:tr>{}</w:tr></w:tbl><w:p><w:r><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br/><w:t>c</w:t></w:r><w:pPr><w:tabs><w:tab w:val=\"left\" w:pos=\"100\"/></w:tabs></w:pPr></w:p>",
            tc("", &text_box)
        ));
        let xml = Document::parse(&body).unwrap();
        assert_eq!(
            cells(&layout(&xml, &BTreeMap::new()).unwrap()),
            [("A1", "画面\n注記"), ("A2", "a\tb\nc")].map(|(a, t)| (a.to_owned(), t.to_owned()))
        );
    }

    /// Edits the block of a one-cell table holding `cell`.
    fn edits(cell: &str, after: &str) -> Result<Vec<(String, String)>> {
        let body = document(&format!("<w:tbl><w:tr><w:tc>{cell}</w:tc></w:tr></w:tbl>"));
        let xml = Document::parse(&body).unwrap();
        let layout = layout(&xml, &BTreeMap::new()).unwrap();
        Ok(edit(&layout.blocks[0], after, &|_| false)?
            .nodes
            .into_iter()
            .map(|(node, new)| (element(node), new))
            .collect())
    }

    /// The text of a text element, or `<name>` for a tab or break.
    fn element(node: Node<'_, '_>) -> String {
        if word_element(node, "t") {
            node.text().unwrap_or("").to_owned()
        } else {
            format!("<{}>", node.tag_name().name())
        }
    }

    #[test]
    fn edits_touch_only_the_runs_that_change() {
        let split = "<w:p><w:r><w:t>受注</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>番</w:t></w:r><w:r><w:t>号</w:t></w:r></w:p><w:p><w:r><w:t>二行目</w:t></w:r></w:p>";
        let pairs = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect()
        };
        assert_eq!(edits(split, "受注番号\n二行目").unwrap(), []);
        assert_eq!(
            edits(split, "受注NO\n二行目").unwrap(),
            pairs(&[("番", "NO"), ("号", "")])
        );
        assert_eq!(
            edits(split, "受注番号\n三行目").unwrap(),
            pairs(&[("二行目", "三行目")])
        );
        assert_eq!(
            edits(split, "発注番号\n二行目").unwrap(),
            pairs(&[("受注", "発注")])
        );
        // Insertion at a run boundary joins the run before it.
        assert_eq!(
            edits(split, "受注の番号\n二行目").unwrap(),
            pairs(&[("受注", "受注の")])
        );
        // Clearing text inside one paragraph keeps the first run as the target.
        assert_eq!(
            edits(split, "\n二行目").unwrap(),
            pairs(&[("受注", ""), ("番", ""), ("号", "")])
        );
        // Paragraphs are neither joined nor split.
        let error = edits(split, "受注番号二行目").unwrap_err().to_string();
        assert!(error.contains("crosses"), "{error}");
        let error = edits(split, "受注番号\r\n二行目").unwrap_err().to_string();
        assert!(error.contains("carriage return"), "{error}");
    }

    /// A line break or tab in new text becomes a break or tab of the run it
    /// joins; existing ones can be removed or replaced within the paragraph.
    #[test]
    fn line_breaks_and_tabs_are_edited_within_a_paragraph() {
        let split = "<w:p><w:r><w:t>受注</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>番</w:t></w:r><w:r><w:t>号</w:t></w:r></w:p><w:p><w:r><w:t>二行目</w:t></w:r></w:p>";
        let pairs = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect()
        };
        assert_eq!(
            edits(split, "受注番号\n二行目\n三行目").unwrap(),
            pairs(&[("二行目", "二行目\n三行目")])
        );
        assert_eq!(
            edits(split, "受注\t番号\n二行目").unwrap(),
            pairs(&[("受注", "受注\t")])
        );
        let broken =
            "<w:p><w:r><w:t>項目</w:t><w:tab/><w:t>値</w:t><w:br/><w:t>注</w:t></w:r></w:p>";
        assert_eq!(
            edits(broken, "項目値\n注").unwrap(),
            pairs(&[("<tab>", "")])
        );
        assert_eq!(
            edits(broken, "項目：値\n注").unwrap(),
            pairs(&[("<tab>", "：")])
        );
        assert_eq!(edits(broken, "項目\t値注").unwrap(), pairs(&[("<br>", "")]));
        assert_eq!(
            edits(broken, "項目\t値\n\n注").unwrap(),
            pairs(&[("<br>", "\n\n")])
        );
        assert_eq!(
            edits(broken, "項目\t\t値\n注").unwrap(),
            pairs(&[("<tab>", "\t\t")])
        );
        assert_eq!(
            edits(broken, "項目 X 値\n注").unwrap(),
            pairs(&[("<tab>", " X ")])
        );
        // A page break is not text, so a line break added beside it joins the text.
        let page = "<w:p><w:r><w:t>前</w:t><w:br w:type=\"page\"/><w:t>後</w:t></w:r></w:p>";
        assert_eq!(edits(page, "前\n後").unwrap(), pairs(&[("前", "前\n")]));
    }

    /// Ruby readings, tracked deletions and moves, and hidden text are not
    /// part of what Word shows in the paragraph.
    #[test]
    fn readings_tracked_deletions_and_hidden_text_are_not_extracted() {
        let body = document(concat!(
            "<w:p><w:ruby><w:rt><w:r><w:t>かん</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase></w:ruby><w:r><w:t>字</w:t></w:r></w:p>",
            "<w:p><w:r><w:t>残</w:t></w:r><w:del><w:r><w:tab/><w:delText>消</w:delText></w:r></w:del><w:moveFrom><w:r><w:t>移動元</w:t></w:r></w:moveFrom><w:moveTo><w:r><w:t>移動先</w:t></w:r></w:moveTo></w:p>",
            "<w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>隠し</w:t></w:r><w:r><w:rPr><w:vanish w:val=\"0\"/></w:rPr><w:t>表示</w:t></w:r></w:p>",
        ));
        let xml = Document::parse(&body).unwrap();
        assert_eq!(
            cells(&layout(&xml, &BTreeMap::new()).unwrap()),
            [("A1", "漢字"), ("A2", "残移動先"), ("A3", "表示")]
                .map(|(a, t)| (a.to_owned(), t.to_owned()))
        );
    }

    /// With repeated text the change could fall in different runs, so the
    /// formatting the result keeps is unknown and the edit is refused.
    #[test]
    fn edits_that_repeated_text_makes_ambiguous_are_refused() {
        let repeated = "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>注意</w:t></w:r><w:r><w:t>注意事項</w:t></w:r></w:p>";
        let error = edits(repeated, "注意事項").unwrap_err().to_string();
        assert!(error.contains("more than one run"), "{error}");
        assert_eq!(
            edits(repeated, "注意注意事項一覧").unwrap(),
            [("注意事項".to_owned(), "注意事項一覧".to_owned())]
        );
        // Repeats inside one run change that run either way.
        assert_eq!(
            edits("<w:p><w:r><w:t>ああい</w:t></w:r></w:p>", "あい").unwrap(),
            [("ああい".to_owned(), "あい".to_owned())]
        );
    }

    #[test]
    fn content_controls_bound_to_data_are_recognized() {
        let body = document(concat!(
            "<w:sdt><w:sdtPr><w:dataBinding w:xpath=\"/ns0:coreProperties[1]/ns1:title[1]\"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>表題</w:t></w:r></w:p></w:sdtContent></w:sdt>",
            "<w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>自由</w:t></w:r></w:p></w:sdtContent></w:sdt>",
        ));
        let xml = Document::parse(&body).unwrap();
        let bound: Vec<_> = xml
            .descendants()
            .filter(|n| word_element(*n, "t"))
            .map(|n| bound_control(n).is_some())
            .collect();
        assert_eq!(bound, [true, false]);
    }

    /// A new row goes next to a row of its kind, and a table whose rows all
    /// go is deleted.
    #[test]
    fn tables_in_a_frame_stand_alone_and_rows_of_nesting_tables_stay_in_word() {
        let nested = |head: &str, value: &str| {
            format!(
                "<w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
                tc("", &p(head)),
                tc("", &p("型")),
                tc("", &p(value)),
                tc("", &p("日付"))
            )
        };
        let none = r#"<w:tblPr><w:tblBorders><w:top w:val="nil"/><w:left w:val="nil"/><w:bottom w:val="nil"/><w:right w:val="nil"/><w:insideH w:val="nil"/><w:insideV w:val="nil"/></w:tblBorders></w:tblPr>"#;
        let body = document(&format!(
            "<w:tbl>{none}<w:tr>{}{}</w:tr></w:tbl>{}",
            tc("", &(p("入力") + &nested("入力項目", "受注日") + "<w:p/>")),
            tc("", &(p("出力") + &nested("出力項目", "出荷日") + "<w:p/>")),
            p("後")
        ));
        let xml = Document::parse(&body).unwrap();
        let layout = layout(&xml, &BTreeMap::new()).unwrap();
        assert_eq!(
            cells(&layout),
            [
                ("A1", "入力"),
                ("A2", "入力項目"),
                ("B2", "型"),
                ("A3", "受注日"),
                ("B3", "日付"),
                ("C1", "出力"),
                ("C2", "出力項目"),
                ("D2", "型"),
                ("C3", "出荷日"),
                ("D3", "日付"),
                ("A4", "後"),
            ]
            .map(|(a, t)| (a.to_owned(), t.to_owned()))
        );
        // The borderless frame is no table; the tables in it have no parent.
        assert_eq!(
            layout.tables,
            [
                json!({"name":"table-1","range":"A2:B3","totals_rows":0}),
                json!({"name":"table-2","range":"C2:D3","totals_rows":0})
            ]
        );
        assert_eq!(layout.merges, ["A1:B1", "C1:D1"]);
        // A nested cell is a block of its own, edited apart from its frame.
        let edits = edit(&layout.blocks[3], "受注予定日", &|_| false)
            .unwrap()
            .nodes;
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].1, "受注予定日");
        let delete = StructuralOperation {
            id: "op".into(),
            sheet: "document".into(),
            kind: OperationKind::DeleteRows,
            at: 2,
            count: 1,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        let error = layout
            .restructure(&body, &[&delete], &InsertedText::new(), None)
            .err()
            .unwrap();
        assert!(error.to_string().contains("holds other tables"), "{error}");
    }

    #[test]
    fn a_caption_names_its_table_unless_a_table_defined_before_has_the_name() {
        let table = |caption: &str, cells: &str| {
            format!(
                r#"<w:tbl><w:tblPr><w:tblCaption w:val="{caption}"/></w:tblPr><w:tr>{cells}</w:tr></w:tbl>{}"#,
                p("")
            )
        };
        let cell = |text: &str| tc("", &p(text));
        let body = document(&format!(
            "{}{}{}{}",
            table("表A", &cell("a")),
            table("表A", &cell("b")),
            table("table-2", &cell("c")),
            table(
                "外",
                &format!(
                    "{}{}",
                    cell("d"),
                    tc("", &format!("{}{}", p("e"), table("外", &cell("f"))))
                )
            ),
        ));
        let xml = Document::parse(&body).unwrap();
        let names: Vec<_> = layout(&xml, &BTreeMap::new())
            .unwrap()
            .tables
            .iter()
            .map(|t| t["name"].clone())
            .collect();
        // A table holding a table is defined after it, so both take the caption.
        assert_eq!(names, ["表A", "table-2", "table-3", "外", "外"]);
    }

    #[test]
    fn restructured_rows_follow_their_kind_and_whole_tables_go() {
        let operation = |kind, at, style_from| StructuralOperation {
            id: "op".into(),
            sheet: "document".into(),
            kind,
            at,
            count: 1,
            style_from,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        let body = document(&format!(
            "{}<w:tbl><w:tr>{}</w:tr><w:tr>{}</w:tr></w:tbl>{}",
            p("前"),
            tc("", &p("a")),
            tc("", &p("b")),
            p("後")
        ));
        let xml = Document::parse(&body).unwrap();
        let layout = layout(&xml, &BTreeMap::new()).unwrap();
        let apply = |operations: &[StructuralOperation]| -> Result<String> {
            let operations: Vec<_> = operations.iter().collect();
            let values = InsertedText::from([(("op".into(), 0, "A".into()), "新".into())]);
            splice(
                &body,
                layout.restructure(&body, &operations, &values, None)?,
                "test",
            )
        };
        // A paragraph copied from the one above a table's end goes after the table.
        let inserted = apply(&[operation(OperationKind::InsertRows, 4, Some(1))]).unwrap();
        assert!(
            inserted.contains("</w:tbl><w:p><w:r><w:t xml:space=\"preserve\">新</w:t></w:r></w:p><w:p><w:r><w:t>後</w:t>"),
            "{inserted}"
        );
        // Deleting both rows deletes the table.
        let deleted = apply(&[
            operation(OperationKind::DeleteRows, 2, None),
            operation(OperationKind::DeleteRows, 2, None),
        ])
        .unwrap();
        assert!(
            !deleted.contains("w:tbl") && deleted.contains("後"),
            "{deleted}"
        );
        // A table row goes at the top of its table, but has no place after the
        // last paragraph.
        let top = apply(&[operation(OperationKind::InsertRows, 2, Some(2))]).unwrap();
        assert!(
            top.contains(
                "<w:tbl><w:tr><w:tc><w:tcPr></w:tcPr><w:p><w:r><w:t xml:space=\"preserve\">新"
            ),
            "{top}"
        );
        let error = apply(&[operation(OperationKind::InsertRows, 5, Some(2))])
            .unwrap_err()
            .to_string();
        assert!(error.contains("no place"), "{error}");
    }

    /// Placeholder prompts, the inner results in a field's instructions and
    /// page breaks are not text; characters Word draws itself are kept.
    #[test]
    fn prompts_field_instructions_and_page_breaks_are_not_text() {
        let body = document(concat!(
            "<w:sdt><w:sdtPr><w:showingPlcHdr/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>クリックまたはタップしてテキストを入力してください。</w:t></w:r></w:p></w:sdtContent></w:sdt>",
            "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText>IF </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText>MERGEFIELD 性別</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>男</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r><w:r><w:instrText> = \"男\" \"様\" \"殿\"</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>様</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>",
            "<w:p><w:r><w:br w:type=\"page\"/></w:r><w:r><w:t>第2章</w:t></w:r></w:p>",
            "<w:p><w:r><w:t>03</w:t><w:noBreakHyphen/><w:t>1234</w:t><w:sym w:font=\"Wingdings\" w:char=\"F0FC\"/><w:ptab w:relativeTo=\"margin\" w:alignment=\"right\" w:leader=\"none\"/><w:t>右</w:t></w:r></w:p>",
            "<w:p xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\"><w:r><w:t>式 </w:t></w:r><m:oMath><m:r><m:t>x=1</m:t></m:r></m:oMath></w:p>",
        ));
        let xml = Document::parse(&body).unwrap();
        let layout = layout(&xml, &BTreeMap::new()).unwrap();
        assert_eq!(
            cells(&layout),
            [
                ("A1", "様"),
                ("A2", "第2章"),
                ("A3", "03\u{2011}1234\u{f0fc}\t右"),
                ("A4", "式 x=1"),
            ]
            .map(|(a, t)| (a.to_owned(), t.to_owned()))
        );
        // Characters Word draws itself cannot be replaced as text.
        let error = edit(&layout.blocks[2], "0312345\u{f0fc}\t右", &|_| false)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("draws itself"), "{error}");
        assert_eq!(
            extract_field_codes(&xml, "word/document.xml"),
            ["MERGEFIELD 性別", "IF  = \"男\" \"様\" \"殿\""]
                .map(|instruction| json!({"part":"word/document.xml","instruction":instruction}))
        );
        assert_eq!(
            edit(&layout.blocks[2], "03\u{2011}9999\u{f0fc}\t右", &|_| false)
                .unwrap()
                .nodes
                .into_iter()
                .map(|(node, new)| (node.text().unwrap().to_owned(), new))
                .collect::<Vec<_>>(),
            [("1234".to_owned(), "9999".to_owned())]
        );
    }

    /// Two changes around text in another format, or around the result of a
    /// field, each change their own run.
    #[test]
    fn text_between_two_changes_keeps_its_runs() {
        let body = document(concat!(
            "<w:p><w:r><w:t>通常の申請は</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>三営業日以内</w:t></w:r><w:r><w:t>に確認し、担当へ回す。</w:t></w:r></w:p>",
            "<w:p><w:r><w:t>第</w:t></w:r><w:r><w:t>12</w:t></w:r><w:r><w:t>版を参照</w:t></w:r></w:p>",
        ));
        let xml = Document::parse(&body).unwrap();
        let layout = layout(&xml, &BTreeMap::new()).unwrap();
        let field = |node: Node<'_, '_>| node.text() == Some("12");
        let edited = |block: usize, after: &str| {
            let edited = edit(&layout.blocks[block], after, &field).unwrap();
            let nodes: Vec<_> = edited
                .nodes
                .into_iter()
                .map(|(node, new)| (element(node), new))
                .collect();
            (nodes, edited.merged)
        };
        let pairs = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect()
        };
        assert_eq!(
            edited(0, "至急の申請は三営業日以内に承認し、担当へ回す。"),
            (
                pairs(&[
                    ("通常の申請は", "至急の申請は"),
                    ("に確認し、担当へ回す。", "に承認し、担当へ回す。")
                ]),
                vec![]
            )
        );
        assert_eq!(
            edited(1, "頁12版を見る"),
            (pairs(&[("第", "頁"), ("版を参照", "版を見る")]), vec![])
        );
        // The bold text itself replaced takes the format before it, told.
        let (_, merged) = edited(0, "至急の申請は即日に承認し、担当へ回す。");
        assert_eq!(merged, ["三営業日以内"]);
    }

    /// The document `body` after row `kind` at row `at`.
    fn row_edited(body: &str, kind: OperationKind, at: u32) -> Result<String> {
        rows_edited(body, &[(kind, at, None)])
    }

    /// `body` after row operations: the kind, the row and the row to copy.
    fn rows_edited(body: &str, edits: &[(OperationKind, u32, Option<u32>)]) -> Result<String> {
        let xml = Document::parse(body)?;
        let layout = layout(&xml, &BTreeMap::new())?;
        let operations: Vec<StructuralOperation> = edits
            .iter()
            .enumerate()
            .map(|(index, (kind, at, style_from))| StructuralOperation {
                id: format!("op{index}"),
                sheet: "document".into(),
                kind: kind.clone(),
                at: *at,
                count: 1,
                style_from: *style_from,
                style_rows: 1,
                style_above: false,
                merges: false,
                vba_unchanged: false,
                band: None,
                unmerged: vec![],
            })
            .collect();
        let values: InsertedText = operations
            .iter()
            .filter(|operation| operation.kind == OperationKind::InsertRows)
            .map(|operation| ((operation.id.clone(), 0, "A".into()), "新".into()))
            .collect();
        splice(
            body,
            layout.restructure(body, &operations.iter().collect::<Vec<_>>(), &values, None)?,
            "test",
        )
    }

    /// A new paragraph or row is not one another author inserted, deleted or
    /// moved, and takes the format of text that is shown.
    #[test]
    fn copied_rows_leave_the_marks_of_tracked_changes() {
        const MARK: &str = "w:id=\"1\" w:author=\"鈴木\"";
        let body = document(&format!(
            "<w:p><w:pPr><w:jc w:val=\"center\"/><w:rPr><w:ins {MARK}/><w:b/><w:rPrChange {MARK}><w:rPr/></w:rPrChange></w:rPr><w:pPrChange {MARK}><w:pPr/></w:pPrChange></w:pPr><w:del {MARK}><w:r><w:rPr><w:strike/></w:rPr><w:delText>旧</w:delText></w:r></w:del><w:ins {MARK}><w:r><w:rPr><w:i/><w:rPrChange {MARK}><w:rPr/></w:rPrChange></w:rPr><w:t>文</w:t></w:r></w:ins></w:p><w:tbl><w:tr><w:trPr><w:cantSplit/><w:del {MARK}/><w:trPrChange {MARK}><w:trPr/></w:trPrChange></w:trPr><w:tc><w:tcPr><w:tcW w:w=\"9\"/><w:cellDel {MARK}/></w:tcPr>{}</w:tc></w:tr></w:tbl>",
            p("行")
        ));
        let inserted = row_edited(&body, OperationKind::InsertRows, 2).unwrap();
        assert!(
            inserted.contains("<w:p><w:pPr><w:jc w:val=\"center\"/><w:rPr><w:b/></w:rPr></w:pPr><w:r><w:rPr><w:i/></w:rPr><w:t xml:space=\"preserve\">新</w:t></w:r></w:p>"),
            "{inserted}"
        );
        let inserted = row_edited(&body, OperationKind::InsertRows, 3).unwrap();
        assert!(
            inserted.contains("<w:tr><w:trPr><w:cantSplit/></w:trPr><w:tc><w:tcPr><w:tcW w:w=\"9\"/></w:tcPr><w:p><w:r><w:t xml:space=\"preserve\">新</w:t></w:r></w:p></w:tc></w:tr>"),
            "{inserted}"
        );
        assert_eq!(
            inserted.matches("w:author").count(),
            body.matches("w:author").count()
        );
    }

    /// A header, footer, note or comment holds a paragraph at least: one is
    /// left empty where all are deleted, with the format of the last.
    #[test]
    fn a_story_whose_text_is_all_deleted_keeps_an_empty_paragraph() {
        let formatted = "<w:p><w:pPr><w:jc w:val=\"right\"/></w:pPr><w:r><w:t>秘</w:t></w:r></w:p>";
        let table = format!("<w:tbl><w:tr>{}</w:tr></w:tbl>", tc("", &p("表")));
        let deleted = |story: &str, blocks: &str, rows: u32| -> String {
            let body = format!(r#"<w:{story} xmlns:w="{WORD}">{blocks}</w:{story}>"#);
            let mut text = body.clone();
            for _ in 0..rows {
                text = row_edited(&text, OperationKind::DeleteRows, 1).unwrap();
            }
            text.strip_prefix(&format!(r#"<w:{story} xmlns:w="{WORD}">"#))
                .unwrap()
                .strip_suffix(&format!("</w:{story}>"))
                .unwrap()
                .to_owned()
        };
        let empty = "<w:p><w:pPr><w:jc w:val=\"right\"/></w:pPr></w:p>";
        for story in ["hdr", "ftr", "footnote", "endnote", "comment"] {
            assert_eq!(deleted(story, formatted, 1), empty, "{story}");
        }
        assert_eq!(deleted("ftr", &table, 1), "<w:p></w:p>");
        assert_eq!(
            deleted("ftr", &format!("{}{formatted}", p("前")), 1),
            formatted
        );
        // An empty paragraph of its own is enough.
        assert_eq!(deleted("ftr", &format!("{formatted}<w:p/>"), 1), "<w:p/>");
        let bare = row_edited(&document(&p("一")), OperationKind::DeleteRows, 1).unwrap();
        assert_eq!(bare, document("<w:p></w:p>"));
    }

    /// The first text of a page without any takes the place of its empty
    /// paragraph, with its format: that of an emptied header or body, which
    /// could be filled in Word alone. One holding a picture stays.
    #[test]
    fn the_first_text_of_an_empty_page_takes_the_place_of_its_paragraph() {
        use OperationKind::{DeleteRows, InsertRows};
        let page = |story: &str, blocks: &str| {
            format!(r#"<w:{story} xmlns:w="{WORD}">{blocks}</w:{story}>"#)
        };
        let format = r#"<w:pPr><w:jc w:val="right"/></w:pPr>"#;
        let empty = format!("<w:p>{format}</w:p>");
        let new = r#"<w:r><w:t xml:space="preserve">新</w:t></w:r>"#;
        let filled = format!("<w:p>{format}{new}</w:p>");
        for story in ["hdr", "ftr"] {
            let body = page(story, &empty);
            let two = rows_edited(&body, &[(InsertRows, 1, None), (InsertRows, 2, None)]);
            assert_eq!(two.unwrap(), page(story, &filled.repeat(2)));
            // Taken out again, it is as it was.
            let none = rows_edited(&body, &[(InsertRows, 1, None), (DeleteRows, 1, None)]);
            assert_eq!(none.unwrap(), body);
        }
        let first = |body: &str| row_edited(body, InsertRows, 1);
        assert_eq!(first(&document(&empty)).unwrap(), document(&filled));
        let picture = "<w:p><w:r><w:drawing/></w:r></w:p>";
        assert_eq!(
            first(&page("hdr", picture)).unwrap(),
            page("hdr", &format!("{picture}<w:p>{new}</w:p>"))
        );
        // So does one holding a field without a result; a field code is not
        // told as text.
        let field = r#"<w:p><w:fldSimple w:instr=" PAGE "/></w:p>"#;
        assert_eq!(
            first(&page("ftr", field)).unwrap(),
            page("ftr", &format!("{field}<w:p>{new}</w:p>"))
        );
        let edited_here =
            r#"<w:p><w:bookmarkStart w:id="1" w:name="_GoBack"/><w:bookmarkEnd w:id="1"/></w:p>"#;
        let bare = page("hdr", &format!("<w:p>{new}</w:p>"));
        assert_eq!(first(&page("hdr", edited_here)).unwrap(), bare);
        let named = edited_here.replace("_GoBack", "章");
        assert_eq!(
            first(&page("hdr", &named)).unwrap(),
            page("hdr", &format!("{named}<w:p>{new}</w:p>"))
        );
        // The mark tells the font of the text, as where Word types it, and a
        // content control, as those of page numbers, takes text too.
        let small = r#"<w:rPr><w:sz w:val="14"/></w:rPr>"#;
        let control = |inner: &str| {
            let gallery = "<w:sdtPr><w:docPartObj/></w:sdtPr>";
            page(
                "ftr",
                &format!("<w:sdt>{gallery}<w:sdtContent>{inner}</w:sdtContent></w:sdt>"),
            )
        };
        assert_eq!(
            first(&control(&format!("<w:p><w:pPr>{small}</w:pPr></w:p>"))).unwrap(),
            control(&format!(
                "<w:p><w:pPr>{small}</w:pPr>{}</w:p>",
                new.replace("<w:r>", &format!("<w:r>{small}"))
            ))
        );
        let prompt = control("<w:p/>").replace("docPartObj", "showingPlcHdr");
        assert!(first(&prompt).is_err());
        // Which note a text goes into is not told by its place alone.
        let notes = page("footnotes", &format!("<w:footnote>{empty}</w:footnote>"));
        let refused = first(&notes).unwrap_err().to_string();
        assert!(refused.contains("add its first text in Word"), "{refused}");
    }

    /// A row put beside one deleted since stays where it was put: in its note,
    /// not in the next one, in its table and in a story left with no other.
    #[test]
    fn a_new_row_replaces_the_one_it_was_put_beside() {
        use OperationKind::{DeleteRows, InsertRows};
        let replaced = |body: &str, row: u32| {
            rows_edited(
                body,
                &[(InsertRows, row + 1, None), (DeleteRows, row, None)],
            )
            .unwrap()
        };
        let note =
            |id: u32, blocks: &str| format!(r#"<w:footnote w:id="{id}">{blocks}</w:footnote>"#);
        let notes = |blocks: [&str; 2]| {
            format!(
                r#"<w:footnotes xmlns:w="{WORD}">{}{}</w:footnotes>"#,
                note(1, blocks[0]),
                note(2, blocks[1])
            )
        };
        let new = r#"<w:p><w:r><w:t xml:space="preserve">新</w:t></w:r></w:p>"#;
        let (one, two) = (p("一"), p("二"));
        let body = notes([&one, &two]);
        assert_eq!(replaced(&body, 1), notes([new, &two]));
        assert_eq!(replaced(&body, 2), notes([&one, new]));
        // A paragraph like one of another note goes where it is put.
        assert_eq!(
            rows_edited(&body, &[(InsertRows, 2, Some(2)), (DeleteRows, 1, None)]).unwrap(),
            notes([new, &two])
        );
        assert_eq!(replaced(&document(&one), 1), document(new));
        let table = |cell: &str| {
            document(&format!(
                "{one}<w:tbl><w:tr>{}</w:tr></w:tbl>{two}",
                tc("", cell)
            ))
        };
        assert_eq!(replaced(&table(&p("表")), 2), table(new));
    }

    /// The text of a text box has rows of its own below the paragraph that
    /// holds the box: no row goes between them, and the paragraph is not
    /// deleted from under them.
    #[test]
    fn a_paragraph_holding_a_text_box_keeps_its_rows() {
        let body = document(&format!(
            "{}<w:p><w:r><w:t>二</w:t></w:r><w:r><w:pict><w:txbxContent>{}</w:txbxContent></w:pict></w:r></w:p>{}",
            p("一"),
            p("箱"),
            p("四")
        ));
        let refused = |kind, at| row_edited(&body, kind, at).unwrap_err().to_string();
        let error = refused(OperationKind::DeleteRows, 2);
        assert!(
            error.contains("row 2 holds a text box with the text of row 3"),
            "{error}"
        );
        let error = refused(OperationKind::InsertRows, 3);
        assert!(
            error.contains("insert it with --after r3 --style-from r2"),
            "{error}"
        );
        let inserted = row_edited(&body, OperationKind::InsertRows, 2).unwrap();
        assert!(
            inserted.contains("一</w:t></w:r></w:p><w:p><w:r><w:t xml:space=\"preserve\">新"),
            "{inserted}"
        );
        assert!(
            !row_edited(&body, OperationKind::DeleteRows, 1)
                .unwrap()
                .contains('一')
        );
    }
}
