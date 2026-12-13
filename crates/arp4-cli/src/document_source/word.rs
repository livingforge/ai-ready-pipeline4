//! Word text laid out on a grid. Paragraphs outside tables take one row each in
//! column A; a table keeps its rows and grid columns, reports merged cells as
//! merges and its range as an explicit table. A table nested in a cell takes
//! grid rows and columns of its own inside that cell, which grows to hold it,
//! and is reported as a table whose parent is the outer table. A block's text
//! joins the text of its paragraphs, and `segments` map that text back to the
//! `w:t` elements so that an edit changes only the runs it touches.
use super::*;
use crate::excel::{OperationKind, StructuralOperation, column_name};
use std::ops::Range;

/// The text of rows operations insert: (operation ID, offset, column) to text.
pub(super) type InsertedText = BTreeMap<(String, u32, String), String>;

/// A row after row operations: an original row, or one an operation inserted
/// that copies the paragraph or table row of the original row `template`.
pub(super) enum Placed {
    Original(usize),
    Inserted {
        operation: String,
        offset: u32,
        template: usize,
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

/// A paragraph like `template` (its properties, less a section break, and the
/// format of its first run) holding `text`.
fn new_paragraph(original: &str, template: Node<'_, '_>, text: &str) -> Result<String> {
    let raw = &original[template.range()];
    let (name, prefix) = element_names(raw)?;
    let mut xml = format!("{}>", fresh_opening(raw)?);
    if let Some(properties) = template.children().find(|n| word_element(*n, "pPr")) {
        let mut properties_xml = original[properties.range()].to_owned();
        if let Some(section) = properties.children().find(|n| word_element(*n, "sectPr")) {
            let base = properties.range().start;
            properties_xml
                .replace_range(section.range().start - base..section.range().end - base, "");
        }
        xml.push_str(&properties_xml);
    }
    if !text.is_empty() {
        let format = template
            .descendants()
            .find(|n| word_element(*n, "r") && nearest(*n, "p") == Some(template))
            .and_then(|run| run.children().find(|n| word_element(*n, "rPr")))
            .map_or("", |properties| &original[properties.range()]);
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
    text: impl Fn(&str) -> Option<String>,
) -> Result<String> {
    let raw = &original[template.range()];
    let (name, _) = element_names(raw)?;
    let mut xml = format!("{}>", fresh_opening(raw)?);
    for properties in template
        .children()
        .filter(|n| word_element(*n, "tblPrEx") || word_element(*n, "trPr"))
    {
        xml.push_str(&original[properties.range()]);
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
            xml.push_str(&original[properties.range()]);
        }
        let paragraph = cell
            .children()
            .find(|n| word_element(*n, "p"))
            .with_context(|| format!("a cell of row {row} has no paragraph to copy"))?;
        let letter = column_name(column as u32 + 1)?;
        xml.push_str(&new_paragraph(
            original,
            paragraph,
            &text(&letter).unwrap_or_default(),
        )?);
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
/// row above it.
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
                    None => match placed
                        .get(at.saturating_sub(2))
                        .context("the document has no row to copy")?
                    {
                        Placed::Original(row) => *row,
                        Placed::Inserted { template, .. } => *template,
                    },
                };
                ensure!(
                    copyable(template),
                    "row {template} has no paragraph or table row to copy"
                );
                placed.splice(
                    at - 1..at - 1,
                    (0..count).map(|offset| Placed::Inserted {
                        operation: operation.id.clone(),
                        offset: offset as u32,
                        template,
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
}

impl Layout<'_, '_> {
    /// Edits that insert and delete paragraphs and table rows as `operations`
    /// (the row insertions and deletions of this part, in order) do. A new row
    /// copies the paragraph or table row it takes its format from (the row
    /// above it, or `style_from`), with the text `values` gives it; a table
    /// whose rows are all deleted is deleted.
    pub(super) fn restructure(
        &self,
        original: &str,
        operations: &[&StructuralOperation],
        values: &InsertedText,
    ) -> Result<Vec<(Range<usize>, String)>> {
        if operations.is_empty() {
            return Ok(vec![]);
        }
        let placed = placed_rows(
            self.rows.last_key_value().map_or(0, |(row, _)| *row),
            |row| self.rows.contains_key(&row),
            operations,
            "Word",
        )?;
        let (before_rows, after_rows) = original_neighbors(&placed);
        let mut insertions: BTreeMap<usize, String> = BTreeMap::new();
        let mut nested = BTreeMap::new();
        for (index, entry) in placed.iter().enumerate() {
            let Placed::Inserted {
                operation,
                offset,
                template,
            } = entry
            else {
                continue;
            };
            let node = self.rows[template];
            ensure_row_editable(node, *template, &mut nested)?;
            let table_row = word_element(node, "tr");
            let text = |column: &str| {
                values
                    .get(&(operation.clone(), *offset, column.to_owned()))
                    .cloned()
            };
            let xml = if table_row {
                new_table_row(original, node, *template, text)?
            } else {
                new_paragraph(original, node, &text("A").unwrap_or_default())?
            };
            // Next to the nearest original row that can hold it: a paragraph goes
            // after a paragraph or a table, a table row next to a row of its table.
            let before = before_rows[index].map(|row| self.rows[&row]);
            let after = after_rows[index].map(|row| self.rows[&row]);
            let table = nearest(node, "tbl");
            let position = if table_row {
                before
                    .filter(|n| word_element(*n, "tr") && nearest(*n, "tbl") == table)
                    .map(|n| n.range().end)
                    .or_else(|| {
                        after
                            .filter(|n| word_element(*n, "tr") && nearest(*n, "tbl") == table)
                            .map(|n| n.range().start)
                    })
            } else {
                before
                    .map(|n| match nearest(n, "tbl").filter(|_| word_element(n, "tr")) {
                        Some(table) => table.range().end,
                        None => n.range().end,
                    })
                    .or_else(|| {
                        after
                            .filter(|n| word_element(*n, "p"))
                            .map(|n| n.range().start)
                    })
            }
            .with_context(|| {
                format!(
                    "a {} copied from row {template} has no place next to the rows around it; choose --style-from a row of the same kind",
                    if table_row { "table row" } else { "paragraph" }
                )
            })?;
            insertions.entry(position).or_default().push_str(&xml);
        }
        let kept: BTreeSet<usize> = placed
            .iter()
            .filter_map(|p| match p {
                Placed::Original(row) => Some(*row),
                Placed::Inserted { .. } => None,
            })
            .collect();
        let kept_tables: BTreeSet<usize> = kept
            .iter()
            .filter_map(|row| {
                let node = self.rows[row];
                word_element(node, "tr")
                    .then(|| nearest(node, "tbl").map(|table| table.range().start))
                    .flatten()
            })
            .collect();
        let mut edits: Vec<(Range<usize>, String)> = insertions
            .into_iter()
            .map(|(position, xml)| (position..position, xml))
            .collect();
        let mut removed_tables = BTreeSet::new();
        for (row, node) in &self.rows {
            if kept.contains(row) {
                continue;
            }
            ensure_row_editable(*node, *row, &mut nested)?;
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
        Ok(edits)
    }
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

/// Maps an edit of a block's text to new content for the elements it touches:
/// text, in which a line break or tab stands for a break or tab of the run. The
/// change between the old and new text must stay within one paragraph; when it
/// spans runs, the first run takes the new text as Word does when typing over
/// a selection.
pub(super) fn edit<'a, 'input>(
    block: &Block<'a, 'input>,
    after: &str,
) -> Result<Vec<(Node<'a, 'input>, String)>> {
    let before = block.text.as_str();
    let (start, end) = changed_range(before, after, true);
    let inserted = &after[start..after.len() - (before.len() - end)];
    if start == end && inserted.is_empty() {
        return Ok(vec![]);
    }
    let application = block.application;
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
    let touched = touched_segments(block, start, end);
    // Repeated text lets the same change sit further left, as when deleting the
    // first of "注意" + "注意事項"; when that would leave other text in the runs,
    // which runs the user meant, and so the formatting the result keeps, is unknown.
    let (left_start, left_end) = changed_range(before, after, false);
    let left_inserted = &after[left_start..after.len() - (before.len() - left_end)];
    ensure!(
        run_texts(block, start, end, inserted)
            == run_texts(block, left_start, left_end, left_inserted),
        "the edit in {} could apply to more than one run because the text around it repeats; include unrepeated text in the change, or edit it in {application}",
        block.address
    );
    ensure!(
        !touched.is_empty() && touched.iter().all(|s| s.node.is_some()),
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
    Ok(touched
        .iter()
        .zip(replaced(before, &touched, start, end, inserted))
        .map(|(s, new)| (s.node.unwrap(), new))
        .collect())
}

/// The new text of each touched segment when `start..end` of `before` becomes
/// `inserted`.
fn replaced(
    before: &str,
    touched: &[&Segment<'_, '_>],
    start: usize,
    end: usize,
    inserted: &str,
) -> Vec<String> {
    let last = touched.len().saturating_sub(1);
    touched
        .iter()
        .enumerate()
        .map(|(k, s)| {
            let text = &before[s.range.clone()];
            let mut new = String::new();
            if k == 0 {
                new.push_str(&text[..start.saturating_sub(s.range.start).min(text.len())]);
                new.push_str(inserted);
            }
            if k == last {
                new.push_str(&text[end.saturating_sub(s.range.start).min(text.len())..]);
            }
            new
        })
        .collect()
}

/// The text each run of the block holds after `start..end` becomes `inserted`,
/// keyed by the run's position in the part.
fn run_texts(
    block: &Block<'_, '_>,
    start: usize,
    end: usize,
    inserted: &str,
) -> Vec<(usize, String)> {
    let touched = touched_segments(block, start, end);
    let new = replaced(&block.text, &touched, start, end, inserted);
    let mut runs: Vec<(usize, String)> = vec![];
    let mut touched_index = 0;
    for segment in &block.segments {
        let changed = touched
            .get(touched_index)
            .is_some_and(|next| std::ptr::eq(*next, segment));
        if changed {
            touched_index += 1;
        }
        let Some(node) = segment.node else {
            continue;
        };
        let text = if changed {
            new[touched_index - 1].as_str()
        } else {
            &block.text[segment.range.clone()]
        };
        let run = node
            .parent()
            .map_or(node.range().start, |r| r.range().start);
        match runs.last_mut() {
            Some((last, joined)) if *last == run => joined.push_str(text),
            _ => runs.push((run, text.to_owned())),
        }
    }
    runs
}

/// The byte range of `before` that `after` replaces, found by matching the
/// longest common prefix first (`prefix_first`) or the longest common suffix first.
pub(super) fn changed_range(before: &str, after: &str, prefix_first: bool) -> (usize, usize) {
    let common_prefix = |a: &str, b: &str| -> usize {
        a.chars()
            .zip(b.chars())
            .take_while(|(x, y)| x == y)
            .map(|(x, _)| x.len_utf8())
            .sum()
    };
    let common_suffix = |a: &str, b: &str| -> usize {
        a.chars()
            .rev()
            .zip(b.chars().rev())
            .take_while(|(x, y)| x == y)
            .map(|(x, _)| x.len_utf8())
            .sum()
    };
    if prefix_first {
        let prefix = common_prefix(before, after);
        let suffix = common_suffix(&before[prefix..], &after[prefix..]);
        (prefix, before.len() - suffix)
    } else {
        let suffix = common_suffix(before, after);
        let prefix = common_prefix(
            &before[..before.len() - suffix],
            &after[..after.len() - suffix],
        );
        (prefix, before.len() - suffix)
    }
}

/// The segments an edit of `start..end` changes. An insertion joins the run
/// ending there, else the run starting there.
fn touched_segments<'b, 'a, 'input>(
    block: &'b Block<'a, 'input>,
    start: usize,
    end: usize,
) -> Vec<&'b Segment<'a, 'input>> {
    if start == end {
        let runs = || {
            block
                .segments
                .iter()
                .filter(|s| s.node.is_some() && s.range.start <= start && start <= s.range.end)
        };
        runs()
            .find(|s| s.range.end == start && !s.range.is_empty())
            .or_else(|| runs().next())
            .into_iter()
            .collect()
    } else {
        block
            .segments
            .iter()
            .filter(|s| s.range.start < end && start < s.range.end)
            .collect()
    }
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
        let edited = edit(&result.blocks[0], "replacement").unwrap();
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
        Ok(edit(&layout.blocks[0], after)?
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
        let edits = edit(&layout.blocks[3], "受注予定日").unwrap();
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
            merges: false,
            vba_unchanged: false,
            band: None,
        };
        let error = layout
            .restructure(&body, &[&delete], &InsertedText::new())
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
            merges: false,
            vba_unchanged: false,
            band: None,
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
                layout.restructure(&body, &operations, &values)?,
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
        let error = edit(&layout.blocks[2], "0312345\u{f0fc}\t右")
            .unwrap_err()
            .to_string();
        assert!(error.contains("draws itself"), "{error}");
        assert_eq!(
            extract_field_codes(&xml, "word/document.xml"),
            ["MERGEFIELD 性別", "IF  = \"男\" \"様\" \"殿\""]
                .map(|instruction| json!({"part":"word/document.xml","instruction":instruction}))
        );
        assert_eq!(
            edit(&layout.blocks[2], "03\u{2011}9999\u{f0fc}\t右")
                .unwrap()
                .into_iter()
                .map(|(node, new)| (node.text().unwrap().to_owned(), new))
                .collect::<Vec<_>>(),
            [("1234".to_owned(), "9999".to_owned())]
        );
    }
}
