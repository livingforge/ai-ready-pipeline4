//! Fonts of PowerPoint text as PowerPoint shows them: run properties resolved
//! through the shape's list style, the placeholders of the layout and master,
//! the master's text styles, the shape style, table styles, the presentation's
//! default text style and the theme, and font edits written to the runs.
use super::word::Block;
use super::word_fonts::TablePlace;
use super::*;
use crate::fonts::{Color, ColorContext, ElementEmphasis, FontEdit, RunFont, TextRun, Theme};
use std::cell::OnceCell;
use std::ops::Range;

/// The sizes PowerPoint gives text whose master defines no text styles:
/// titles 44 points, body text by level, notes 12 and other text 18 points.
const TITLE_POINTS: f64 = 44.0;
const BODY_POINTS: [f64; 9] = [32.0, 28.0, 24.0, 20.0, 20.0, 20.0, 20.0, 20.0, 20.0];
const NOTES_POINTS: f64 = 12.0;
const OTHER_POINTS: f64 = 18.0;
const LEVELS: usize = 9;

/// The run properties of the nine paragraph levels of a list style.
type Levels = Vec<RunFont>;

/// A placeholder of a layout or master: its type, index and list style.
struct Placeholder {
    kind: String,
    index: Option<String>,
    levels: Levels,
}

/// What the text of one slide or notes page inherits.
pub(super) struct SlideFonts {
    theme: Option<Theme>,
    colors: BTreeMap<String, String>,
    layout: Vec<Placeholder>,
    master: Vec<Placeholder>,
    title: Levels,
    body: Levels,
    other: Levels,
    defaults: Levels,
    /// Table style text by style ID and part (`wholeTbl`, `firstRow`, …).
    tables: BTreeMap<String, BTreeMap<String, RunFont>>,
    default_table: Option<String>,
    notes: bool,
}

/// The texts of the parts the text of every slide inherits from: the
/// presentation (`ppt/presentation.xml`) and its table styles, each read when
/// a slide first needs it.
pub(super) struct PresentationTexts<'p> {
    parts: &'p BTreeMap<String, Vec<u8>>,
    presentation: OnceCell<Option<String>>,
    table_styles: OnceCell<Option<String>>,
}

impl<'p> PresentationTexts<'p> {
    pub(super) fn new(parts: &'p BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            parts,
            presentation: OnceCell::new(),
            table_styles: OnceCell::new(),
        }
    }

    fn text<'s>(
        &'s self,
        cell: &'s OnceCell<Option<String>>,
        part: &str,
    ) -> Result<Option<&'s str>> {
        if cell.get().is_none() {
            let text = self
                .parts
                .get(part)
                .map(|bytes| part_text(bytes).map(|(text, _)| text.into_owned()))
                .transpose()?;
            let _ = cell.set(text);
        }
        Ok(cell.get().and_then(Option::as_deref))
    }
}

/// Those parts parsed, each once, when a slide first needs it.
pub(super) struct PresentationParts<'t> {
    texts: &'t PresentationTexts<'t>,
    presentation: OnceCell<Option<Document<'t>>>,
    table_styles: OnceCell<Option<Document<'t>>>,
}

impl<'t> PresentationParts<'t> {
    pub(super) fn new(texts: &'t PresentationTexts<'t>) -> Self {
        Self {
            texts,
            presentation: OnceCell::new(),
            table_styles: OnceCell::new(),
        }
    }

    fn presentation(&self) -> Result<Option<&Document<'t>>> {
        if self.presentation.get().is_none() {
            let text = self
                .texts
                .text(&self.texts.presentation, "ppt/presentation.xml")?;
            let _ = self
                .presentation
                .set(text.map(Document::parse).transpose()?);
        }
        Ok(self.presentation.get().and_then(Option::as_ref))
    }

    fn table_styles(&self) -> Result<Option<&Document<'t>>> {
        if self.table_styles.get().is_none() {
            let text = self
                .texts
                .text(&self.texts.table_styles, "ppt/tableStyles.xml")?;
            let _ = self
                .table_styles
                .set(text.map(Document::parse).transpose()?);
        }
        Ok(self.table_styles.get().and_then(Option::as_ref))
    }
}

fn presentation_child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|n| n.has_tag_name((PRESENTATION, name)))
}

fn drawing_child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|n| n.has_tag_name((DRAWING, name)))
}

/// The part `part` relates to by a relationship whose type ends with `kind`.
fn related(parts: &BTreeMap<String, Vec<u8>>, part: &str, kind: &str) -> Result<Option<String>> {
    let (directory, filename) = part.rsplit_once('/').unwrap_or(("", part));
    let rels = format!("{directory}/_rels/{filename}.rels");
    let Some(bytes) = parts.get(&rels) else {
        return Ok(None);
    };
    let (text, _) = part_text(bytes)?;
    let xml = Document::parse(&text)?;
    let Some(rel) = xml.descendants().find(|n| {
        n.has_tag_name((PACKAGE_REL, "Relationship"))
            && n.attribute("Type").is_some_and(|t| t.ends_with(kind))
            && n.attribute("TargetMode") != Some("External")
    }) else {
        return Ok(None);
    };
    Ok(Some(relationship_target(parts, part, rel)?).filter(|target| parts.contains_key(target)))
}

/// The colour map override of a layout or slide.
fn color_override<'a, 'input>(doc: &'a Document<'input>) -> Option<Node<'a, 'input>> {
    presentation_child(doc.root_element(), "clrMapOvr")
        .and_then(|o| drawing_child(o, "overrideClrMapping"))
}

/// The placeholder (`p:ph`) of a shape, as (type, index). A placeholder
/// without a type holds content (`obj`).
fn placeholder(shape: Node<'_, '_>) -> Option<(String, Option<String>)> {
    let ph = shape
        .children()
        .find(|n| n.tag_name().name().starts_with("nv"))?
        .children()
        .find(|n| n.has_tag_name((PRESENTATION, "nvPr")))?
        .children()
        .find(|n| n.has_tag_name((PRESENTATION, "ph")))?;
    Some((
        ph.attribute("type").unwrap_or("obj").to_owned(),
        ph.attribute("idx").map(str::to_owned),
    ))
}

/// The colour map of a master (`p:clrMap`) with a layout's or slide's
/// override (`p:clrMapOvr/a:overrideClrMapping`) applied.
fn color_map(
    base: &BTreeMap<String, String>,
    node: Option<Node<'_, '_>>,
) -> BTreeMap<String, String> {
    let mut map = base.clone();
    if let Some(node) = node {
        for attribute in node.attributes() {
            map.insert(attribute.name().to_owned(), attribute.value().to_owned());
        }
    }
    map
}

fn levels(list: Option<Node<'_, '_>>, context: &ColorContext<'_>) -> Levels {
    (1..=LEVELS)
        .map(|level| crate::fonts::list_level(list, level, context))
        .collect()
}

/// The placeholders of a layout or master with their list styles.
fn placeholders(doc: &Document<'_>, context: &ColorContext<'_>) -> Vec<Placeholder> {
    doc.descendants()
        .filter(|n| n.has_tag_name((PRESENTATION, "sp")))
        .filter_map(|shape| {
            let (kind, index) = placeholder(shape)?;
            let list =
                presentation_child(shape, "txBody").and_then(|b| drawing_child(b, "lstStyle"));
            Some(Placeholder {
                kind,
                index,
                levels: levels(list, context),
            })
        })
        .collect()
}

/// The master placeholder type a layout or slide placeholder takes its
/// formatting from.
fn master_kind(kind: &str) -> &str {
    match kind {
        "title" | "ctrTitle" => "title",
        "dt" | "ftr" | "sldNum" | "hdr" => kind,
        _ => "body",
    }
}

fn find<'p>(list: &'p [Placeholder], kind: &str, index: Option<&str>) -> Option<&'p Placeholder> {
    index
        .and_then(|index| list.iter().find(|p| p.index.as_deref() == Some(index)))
        .or_else(|| list.iter().find(|p| p.kind == kind))
        .or_else(|| {
            list.iter()
                .find(|p| master_kind(&p.kind) == master_kind(kind))
        })
}

impl SlideFonts {
    /// What the text of `part`, a slide or notes page, inherits in `parts`.
    pub(super) fn new(
        parts: &BTreeMap<String, Vec<u8>>,
        part: &str,
        xml: &Document<'_>,
        presentation: &PresentationParts<'_>,
    ) -> Result<Self> {
        let notes = xml.root_element().has_tag_name((PRESENTATION, "notes"));
        let layout_part = if notes {
            None
        } else {
            related(parts, part, "/slideLayout")?
        };
        Self::with_layout(parts, part, layout_part, xml, presentation)
    }

    /// What the text of a slide made from `layout` inherits.
    pub(super) fn for_layout(
        parts: &BTreeMap<String, Vec<u8>>,
        layout: &str,
        xml: &Document<'_>,
        presentation: &PresentationParts<'_>,
    ) -> Result<Self> {
        Self::with_layout(parts, layout, Some(layout.to_owned()), xml, presentation)
    }

    fn with_layout(
        parts: &BTreeMap<String, Vec<u8>>,
        part: &str,
        layout_part: Option<String>,
        xml: &Document<'_>,
        presentation: &PresentationParts<'_>,
    ) -> Result<Self> {
        let notes = xml.root_element().has_tag_name((PRESENTATION, "notes"));
        let master_part = match &layout_part {
            Some(layout) => related(parts, layout, "/slideMaster")?,
            None if notes => related(parts, part, "/notesMaster")?,
            None => None,
        };
        let theme = master_part
            .as_ref()
            .map(|master| related(parts, master, "/theme"))
            .transpose()?
            .flatten()
            .map(|theme| Theme::parse(&xml_part(parts, &theme)?))
            .transpose()?;
        let master_text = master_part
            .as_ref()
            .map(|m| xml_part(parts, m))
            .transpose()?;
        let master_doc = master_text.as_deref().map(Document::parse).transpose()?;
        let layout_text = layout_part
            .as_ref()
            .map(|l| xml_part(parts, l))
            .transpose()?;
        let layout_doc = layout_text.as_deref().map(Document::parse).transpose()?;
        let mut colors = crate::fonts::default_color_map();
        if let Some(map) = master_doc
            .as_ref()
            .and_then(|doc| presentation_child(doc.root_element(), "clrMap"))
        {
            colors = color_map(&colors, Some(map));
        }
        if let Some(layout) = &layout_doc {
            colors = color_map(&colors, color_override(layout));
        }
        colors = color_map(&colors, color_override(xml));
        let context = ColorContext {
            theme: theme.as_ref(),
            map: &colors,
            placeholder: None,
        };
        let styles = master_doc
            .as_ref()
            .and_then(|doc| presentation_child(doc.root_element(), "txStyles"));
        let style = |name: &str| levels(styles.and_then(|s| presentation_child(s, name)), &context);
        let (title, body, other) = if notes {
            let notes_style = master_doc
                .as_ref()
                .and_then(|doc| presentation_child(doc.root_element(), "notesStyle"));
            (
                levels(None, &context),
                levels(notes_style, &context),
                levels(None, &context),
            )
        } else {
            (style("titleStyle"), style("bodyStyle"), style("otherStyle"))
        };
        let defaults = levels(
            presentation
                .presentation()?
                .and_then(|doc| presentation_child(doc.root_element(), "defaultTextStyle")),
            &context,
        );
        let mut tables = BTreeMap::new();
        let mut default_table = None;
        if let Some(doc) = presentation.table_styles()? {
            default_table = doc.root_element().attribute("def").map(str::to_owned);
            for style in doc
                .root_element()
                .children()
                .filter(|n| n.has_tag_name((DRAWING, "tblStyle")))
            {
                let Some(id) = style.attribute("styleId") else {
                    continue;
                };
                let mut by_part = BTreeMap::new();
                for part in style.children().filter(Node::is_element) {
                    let Some(text_style) = drawing_child(part, "tcTxStyle") else {
                        continue;
                    };
                    let (mut font, _) = crate::fonts::style_font(text_style, &context);
                    if let Some(color) = text_style
                        .children()
                        .filter(Node::is_element)
                        .find(|n| n.tag_name().name() != "fontRef" && n.tag_name().name() != "font")
                        .and_then(|c| crate::fonts::drawing_color(c, &context))
                    {
                        font.color = Some(color);
                    }
                    // `def` leaves the text style's italic to the table's text.
                    font.emphasis.italic = match text_style.attribute("i") {
                        Some("on") => Some(true),
                        Some("off") => Some(false),
                        _ => None,
                    };
                    by_part.insert(part.tag_name().name().to_owned(), font);
                }
                tables.insert(id.to_owned(), by_part);
            }
        }
        Ok(Self {
            layout: layout_doc
                .as_ref()
                .map(|doc| placeholders(doc, &context))
                .unwrap_or_default(),
            master: master_doc
                .as_ref()
                .map(|doc| placeholders(doc, &context))
                .unwrap_or_default(),
            theme,
            colors,
            title,
            body,
            other,
            defaults,
            tables,
            default_table,
            notes,
        })
    }

    /// How colours of the slide resolve: its theme and colour map.
    pub(super) fn color_context(&self) -> ColorContext<'_> {
        self.context()
    }

    fn context(&self) -> ColorContext<'_> {
        ColorContext {
            theme: self.theme.as_ref(),
            map: &self.colors,
            placeholder: None,
        }
    }

    /// The last resort, PowerPoint's own text: titles in the theme's heading
    /// font and other text in its body font, in the text colour, at the size
    /// PowerPoint gives text of the role (`title`, `body` or other) and level.
    fn application(&self, role: &str, level: usize) -> RunFont {
        let title = role == "title";
        let mut font = self
            .theme
            .as_ref()
            .map(|t| t.font(title))
            .unwrap_or_default();
        font.size = Some(match role {
            "title" => TITLE_POINTS,
            "body" if self.notes => NOTES_POINTS,
            "body" => BODY_POINTS[(level - 1).min(BODY_POINTS.len() - 1)],
            _ => OTHER_POINTS,
        });
        let slot = self.colors.get("tx1").map_or("dk1", String::as_str);
        font.color = self
            .theme
            .as_ref()
            .and_then(|t| t.color(slot))
            .map(|rgb| Color::Rgb {
                rgb: rgb.to_owned(),
                theme: Some(slot.to_owned()),
            });
        font
    }

    /// What a run in a paragraph of `level` (1–9) inherits from outside its
    /// own shape's list style.
    fn inherited(
        &self,
        shape: Option<Node<'_, '_>>,
        cell: Option<(Node<'_, '_>, &TablePlace)>,
        level: usize,
    ) -> RunFont {
        let at = |levels: &Levels| levels.get(level - 1).cloned().unwrap_or_default();
        let mut font = RunFont::default();
        if let Some((table, place)) = cell {
            let properties = drawing_child(table, "tblPr");
            let id = properties
                .and_then(|p| drawing_child(p, "tableStyleId"))
                .and_then(|n| n.text())
                .map(str::trim)
                .or(self.default_table.as_deref());
            if let Some(style) = id.and_then(|id| self.tables.get(id)) {
                let flag = |name: &str| {
                    properties.is_some_and(|p| matches!(p.attribute(name), Some("1" | "true")))
                };
                for (part, applies) in [
                    ("firstRow", place.first_row && flag("firstRow")),
                    ("lastRow", place.last_row && flag("lastRow")),
                    ("firstCol", place.first_column && flag("firstCol")),
                    ("lastCol", place.last_column && flag("lastCol")),
                    ("wholeTbl", true),
                ] {
                    if applies && let Some(own) = style.get(part) {
                        font = font.or(own);
                    }
                }
            }
            return font
                .or(&at(&self.defaults))
                .or(&self.application("other", level));
        }
        match shape.and_then(placeholder) {
            Some((kind, index)) => {
                if let Some(own) = find(&self.layout, &kind, index.as_deref()) {
                    font = font.or(&at(&own.levels));
                }
                if let Some(own) = find(&self.master, master_kind(&kind), None) {
                    font = font.or(&at(&own.levels));
                }
                let style = match master_kind(&kind) {
                    "title" => &self.title,
                    "body" => &self.body,
                    _ => &self.other,
                };
                font.or(&at(style))
                    .or(&self.application(master_kind(&kind), level))
            }
            None => {
                let context = self.context();
                let (style, _) = shape
                    .and_then(|s| presentation_child(s, "style"))
                    .map(|s| crate::fonts::style_font(s, &context))
                    .unwrap_or_default();
                font.or(&style)
                    .or(&at(&self.defaults))
                    .or(&self.application("other", level))
            }
        }
    }

    /// Whether the style of `table` is one the file defines, or none.
    fn table_style_known(&self, table: Node<'_, '_>) -> bool {
        drawing_child(table, "tblPr")
            .and_then(|p| drawing_child(p, "tableStyleId"))
            .and_then(|n| n.text())
            .map(str::trim)
            .or(self.default_table.as_deref())
            .is_none_or(|id| self.tables.contains_key(id))
    }

    /// The font and emphasis of a block of slide text from the runs that show
    /// it; an empty placeholder shows the font of its paragraph end.
    pub(super) fn block_font(&self, block: &Block<'_, '_>) -> (Value, ElementEmphasis) {
        self.runs_font(&block.placed_runs(), block.place.as_ref(), block.empty)
    }

    /// The font and emphasis of `runs`, each with whether it is written bold
    /// and the characters it shows, in a table cell at `place`, or of the
    /// empty placeholder paragraph `empty`.
    pub(super) fn runs_font(
        &self,
        runs: &[(Node<'_, '_>, bool, Range<usize>)],
        place: Option<&TablePlace>,
        empty: Option<Node<'_, '_>>,
    ) -> (Value, ElementEmphasis) {
        let context = self.context();
        let ends: Vec<(Node<'_, '_>, bool, Range<usize>)> = empty
            .into_iter()
            .map(|paragraph| {
                let end = drawing_child(paragraph, "endParaRPr").unwrap_or(paragraph);
                (end, false, 0..0)
            })
            .collect();
        let runs: Vec<_> = runs
            .iter()
            .chain(&ends)
            .map(|(run, bold, chars)| {
                let paragraph = run.ancestors().find(|n| n.has_tag_name((DRAWING, "p")));
                let level = paragraph.map_or(1, crate::fonts::paragraph_level);
                let body = paragraph.and_then(|p| p.parent());
                let own_list = body
                    .and_then(|b| drawing_child(b, "lstStyle"))
                    .map(|list| crate::fonts::list_level(Some(list), level, &context))
                    .unwrap_or_default();
                let cell = run.ancestors().find(|n| n.has_tag_name((DRAWING, "tc")));
                let table = cell
                    .and_then(|c| c.ancestors().find(|n| n.has_tag_name((DRAWING, "tbl"))))
                    .zip(place);
                let shape = run
                    .ancestors()
                    .find(|n| n.has_tag_name((PRESENTATION, "sp")));
                let mut inherited = self.inherited(shape, table, level);
                // A built-in table style the file does not define colours its
                // text in a way only PowerPoint knows.
                if table.is_some_and(|(table, _)| !self.table_style_known(table)) {
                    inherited.color = None;
                }
                let own = if run.has_tag_name((DRAWING, "endParaRPr")) {
                    Some(*run)
                } else {
                    drawing_child(*run, "rPr")
                };
                let font = own
                    .map(|p| crate::fonts::drawing_run(p, &context))
                    .unwrap_or_default()
                    .or(&own_list)
                    .or(&inherited);
                TextRun {
                    font,
                    bold: *bold,
                    chars: chars.clone(),
                }
            })
            .collect();
        (
            crate::fonts::element_font(&runs, &RunFont::default()),
            crate::fonts::element_emphasis(&runs, &RunFont::default()),
        )
    }
}

/// The edits giving the ranges of `ranges` of the text of `block` their
/// fonts, its runs parted where a range ends inside one. A run written
/// again for older readers is not parted.
pub(super) fn ranged_run_edits<'a, 'input>(
    source: &str,
    block: &Block<'a, 'input>,
    ranges: &[crate::fonts::RangeEdit],
    cache: &mut BTreeMap<(usize, bool), BranchTexts<'a, 'input>>,
) -> Result<Vec<(std::ops::Range<usize>, String)>> {
    let placed: Vec<(Node<'a, 'input>, std::ops::Range<usize>)> = block
        .placed_runs()
        .into_iter()
        .filter(|(_, _, chars)| !chars.is_empty())
        .map(|(run, _, chars)| (run, chars))
        .collect();
    let length = placed.iter().map(|(_, chars)| chars.end).max().unwrap_or(0);
    anyhow::ensure!(
        ranges.iter().all(|range| range.chars.end <= length),
        "a font range ends past the text"
    );
    let mut seen = BTreeSet::new();
    for (run, chars) in &placed {
        if !ranges
            .iter()
            .any(|range| range.chars.start < chars.end && chars.start < range.chars.end)
        {
            continue;
        }
        anyhow::ensure!(
            seen.insert(run.range().start),
            "a run of the text shows it in more than one place; set the font of a range of it in PowerPoint"
        );
        if let Some(text) = drawing_child(*run, "t") {
            anyhow::ensure!(
                hidden_copies(text, "pptx", cache)?.is_empty(),
                "the text is written again for older readers; set the font of a range of it in PowerPoint"
            );
        }
    }
    let mut edits = vec![];
    crate::fonts::ranged_drawing_runs(source, &placed, ranges, &mut edits)?;
    Ok(edits)
}

/// The edits giving the runs of `block` (and their copies for older readers)
/// the font of `edit`, with the ends of the paragraphs they belong to.
pub(super) fn run_edits<'a, 'input>(
    source: &str,
    block: &Block<'a, 'input>,
    edit: &FontEdit,
    cache: &mut BTreeMap<(usize, bool), BranchTexts<'a, 'input>>,
) -> Result<Vec<(std::ops::Range<usize>, String)>> {
    let mut runs: Vec<Node<'a, 'input>> = block.runs.clone();
    for run in &block.runs {
        if let Some(text) = drawing_child(*run, "t") {
            for copy in hidden_copies(text, "pptx", cache)? {
                runs.extend(copy.parent());
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut paragraphs = BTreeSet::new();
    let mut edits = vec![];
    // An empty placeholder keeps its font in the paragraph end, which the
    // text written into it takes.
    if let Some(paragraph) = block.empty {
        let raw = &source[paragraph.range()];
        let (name, prefix) = {
            let name = crate::fonts::qualified_name(source, paragraph);
            (name.to_owned(), crate::fonts::prefix_of(name).to_owned())
        };
        match drawing_child(paragraph, "endParaRPr") {
            Some(end) => edits.push((
                end.range(),
                crate::fonts::edited_drawing_run(source, Some(end), "endParaRPr", &prefix, edit)?,
            )),
            None => {
                let end =
                    crate::fonts::edited_drawing_run(source, None, "endParaRPr", &prefix, edit)?;
                if let Some(opening) = raw.strip_suffix("/>") {
                    edits.push((
                        paragraph.range(),
                        format!("{}>{end}</{name}>", opening.trim_end()),
                    ));
                } else {
                    let at =
                        paragraph.range().start + raw.rfind("</").context("invalid paragraph")?;
                    edits.push((at..at, end));
                }
            }
        }
    }
    for run in runs {
        if !seen.insert(run.range().start) {
            continue;
        }
        let prefix = crate::fonts::prefix_of(crate::fonts::qualified_name(source, run)).to_owned();
        match drawing_child(run, "rPr") {
            Some(properties) => edits.push((
                properties.range(),
                crate::fonts::edited_drawing_run(source, Some(properties), "rPr", &prefix, edit)?,
            )),
            None => {
                // Run properties come first in a run.
                let raw = &source[run.range()];
                let at = run.range().start + raw.find('>').context("invalid run")? + 1;
                edits.push((
                    at..at,
                    crate::fonts::edited_drawing_run(source, None, "rPr", &prefix, edit)?,
                ));
            }
        }
        let Some(paragraph) = run.ancestors().find(|n| n.has_tag_name((DRAWING, "p"))) else {
            continue;
        };
        if !paragraphs.insert(paragraph.range().start) {
            continue;
        }
        // Line breaks carry a font of their own, which PowerPoint counts.
        for line_break in paragraph
            .children()
            .filter(|n| n.has_tag_name((DRAWING, "br")))
        {
            let prefix = crate::fonts::prefix_of(crate::fonts::qualified_name(source, line_break))
                .to_owned();
            match drawing_child(line_break, "rPr") {
                Some(properties) => edits.push((
                    properties.range(),
                    crate::fonts::edited_drawing_run(
                        source,
                        Some(properties),
                        "rPr",
                        &prefix,
                        edit,
                    )?,
                )),
                None => {
                    let raw = &source[line_break.range()];
                    let opening = raw.find('>').context("invalid line break")?;
                    let created =
                        crate::fonts::edited_drawing_run(source, None, "rPr", &prefix, edit)?;
                    if raw[..opening].ends_with('/') {
                        let name = crate::fonts::qualified_name(source, line_break);
                        edits.push((
                            line_break.range(),
                            format!(
                                "{}>{created}</{name}>",
                                raw[..opening].trim_end_matches('/')
                            ),
                        ));
                    } else {
                        let at = line_break.range().start + opening + 1;
                        edits.push((at..at, created));
                    }
                }
            }
        }
        if let Some(end) = drawing_child(paragraph, "endParaRPr") {
            let prefix =
                crate::fonts::prefix_of(crate::fonts::qualified_name(source, end)).to_owned();
            edits.push((
                end.range(),
                crate::fonts::edited_drawing_run(source, Some(end), "endParaRPr", &prefix, edit)?,
            ));
        }
    }
    Ok(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const RELATIONSHIPS: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    const THEME: &str = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:clrScheme name="t"><a:dk1><a:srgbClr val="111111"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="222222"/></a:dk2><a:lt2><a:srgbClr val="EEEEEE"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme><a:fontScheme name="t"><a:majorFont><a:latin typeface="Major Latin"/><a:ea typeface="Major EA"/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Minor Latin"/><a:ea typeface=""/><a:cs typeface=""/><a:font script="Jpan" typeface="Minor Jpan"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;

    fn rels(kind: &str, target: &str) -> Vec<u8> {
        format!(
            r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="rId1" Type="{RELATIONSHIPS}/{kind}" Target="{target}"/></Relationships>"#
        )
        .into_bytes()
    }

    fn placeholder_shape(ph: &str, list: &str, paragraphs: &str) -> String {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="s"/><p:cNvSpPr/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/>{list}{paragraphs}</p:txBody></p:sp>"#
        )
    }

    fn part(root: &str, inner: &str) -> String {
        format!(r#"<p:{root} xmlns:p="{PRESENTATION}" xmlns:a="{DRAWING}">{inner}</p:{root}>"#)
    }

    fn tree(shapes: &str) -> String {
        format!("<p:cSld><p:spTree>{shapes}</p:spTree></p:cSld>")
    }

    /// A deck whose master maps the text colour to `dk2`, styles titles in
    /// the theme's heading fonts and body text in its body fonts, and whose
    /// layout sizes the first level of its body placeholder.
    fn deck() -> BTreeMap<String, Vec<u8>> {
        let master = part(
            "sldMaster",
            &format!(
                r#"{}<p:clrMap bg1="lt1" tx1="dk2" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:txStyles><p:titleStyle><a:lvl1pPr><a:defRPr sz="4000"><a:latin typeface="+mj-lt"/><a:ea typeface="+mj-ea"/></a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr><a:defRPr sz="3200"><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/></a:defRPr></a:lvl1pPr><a:lvl2pPr><a:defRPr sz="2800"/></a:lvl2pPr></p:bodyStyle><p:otherStyle><a:lvl1pPr><a:defRPr sz="1800"/></a:lvl1pPr></p:otherStyle></p:txStyles>"#,
                tree(&format!(
                    "{}{}",
                    placeholder_shape(r#"<p:ph type="title"/>"#, "", "<a:p/>"),
                    placeholder_shape(
                        r#"<p:ph type="body" idx="1"/>"#,
                        r#"<a:lstStyle><a:lvl2pPr><a:defRPr><a:latin typeface="Master Body"/></a:defRPr></a:lvl2pPr></a:lstStyle>"#,
                        "<a:p/>"
                    ),
                ))
            ),
        );
        let layout = part(
            "sldLayout",
            &tree(&format!(
                "{}{}",
                placeholder_shape(r#"<p:ph type="title"/>"#, "", "<a:p/>"),
                placeholder_shape(
                    r#"<p:ph idx="1"/>"#,
                    r#"<a:lstStyle><a:lvl1pPr><a:defRPr sz="2000"/></a:lvl1pPr></a:lstStyle>"#,
                    "<a:p/>"
                ),
            )),
        );
        let presentation = part(
            "presentation",
            r#"<p:defaultTextStyle><a:lvl1pPr><a:defRPr sz="1400"><a:latin typeface="Default Latin"/></a:defRPr></a:lvl1pPr></p:defaultTextStyle>"#,
        );
        let table_styles = format!(
            r#"<a:tblStyleLst xmlns:a="{DRAWING}" def="{{STYLE-A}}"><a:tblStyle styleId="{{STYLE-A}}" styleName="Plain"><a:wholeTbl><a:tcTxStyle><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="dk1"/></a:tcTxStyle></a:wholeTbl><a:firstRow><a:tcTxStyle b="on" i="on"><a:fontRef idx="major"/><a:srgbClr val="FF0000"/></a:tcTxStyle></a:firstRow></a:tblStyle></a:tblStyleLst>"#
        );
        [
            (
                "ppt/slides/_rels/slide1.xml.rels",
                rels("slideLayout", "../slideLayouts/slideLayout1.xml"),
            ),
            ("ppt/slideLayouts/slideLayout1.xml", layout.into_bytes()),
            (
                "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
                rels("slideMaster", "../slideMasters/slideMaster1.xml"),
            ),
            ("ppt/slideMasters/slideMaster1.xml", master.into_bytes()),
            (
                "ppt/slideMasters/_rels/slideMaster1.xml.rels",
                rels("theme", "../theme/theme1.xml"),
            ),
            ("ppt/theme/theme1.xml", THEME.as_bytes().to_vec()),
            ("ppt/presentation.xml", presentation.into_bytes()),
            ("ppt/tableStyles.xml", table_styles.into_bytes()),
        ]
        .into_iter()
        .map(|(name, bytes)| (name.to_owned(), bytes))
        .collect()
    }

    /// The font of the run showing `text` on the slide `part` of `parts`
    /// whose XML is `xml`, in a table cell at `place`.
    fn font_of(
        parts: &BTreeMap<String, Vec<u8>>,
        part_name: &str,
        xml: &str,
        text: &str,
        place: Option<&TablePlace>,
    ) -> Value {
        resolved(parts, part_name, xml, text, place).0
    }

    /// The font and emphasis of the run showing `text`, as `font_of`.
    fn resolved(
        parts: &BTreeMap<String, Vec<u8>>,
        part_name: &str,
        xml: &str,
        text: &str,
        place: Option<&TablePlace>,
    ) -> (Value, ElementEmphasis) {
        let doc = Document::parse(xml).unwrap();
        let texts = PresentationTexts::new(parts);
        let presentation = PresentationParts::new(&texts);
        let fonts = SlideFonts::new(parts, part_name, &doc, &presentation).unwrap();
        let run = doc
            .descendants()
            .find(|n| {
                n.has_tag_name((DRAWING, "r"))
                    && drawing_child(*n, "t").and_then(|t| t.text()) == Some(text)
            })
            .unwrap();
        fonts.runs_font(&[(run, false, 0..text.chars().count())], place, None)
    }

    fn slide(shapes: &str) -> String {
        part("sld", &tree(shapes))
    }

    fn run(text: &str) -> String {
        format!("<a:r><a:t>{text}</a:t></a:r>")
    }

    fn faces(font: &Value) -> (&Value, &Value) {
        (&font["latin"], &font["east_asian"])
    }

    #[test]
    fn a_title_takes_the_heading_fonts_of_the_theme_through_the_title_style() {
        let parts = deck();
        let xml = slide(&placeholder_shape(
            r#"<p:ph type="ctrTitle"/>"#,
            "",
            &format!("<a:p>{}</a:p>", run("Title")),
        ));
        let font = font_of(&parts, "ppt/slides/slide1.xml", &xml, "Title", None);
        assert_eq!(faces(&font), (&json!("Major Latin"), &json!("Major EA")));
        assert_eq!(font["size"], json!(40));
        // The master maps the text colour to `dk2`.
        assert_eq!(font["color"], json!("222222"));
        assert_eq!(font["color_theme"], json!("dk2"));
    }

    #[test]
    fn a_layout_placeholder_found_by_index_overrides_the_master_body_style_per_level() {
        let parts = deck();
        let xml = slide(&placeholder_shape(
            r#"<p:ph idx="1"/>"#,
            "",
            &format!(
                r#"<a:p>{}</a:p><a:p><a:pPr lvl="1"/>{}</a:p>"#,
                run("first"),
                run("second")
            ),
        ));
        let first = font_of(&parts, "ppt/slides/slide1.xml", &xml, "first", None);
        assert_eq!(first["size"], json!(20));
        // An empty East Asian theme font is the theme's Japanese one.
        assert_eq!(faces(&first), (&json!("Minor Latin"), &json!("Minor Jpan")));

        // The layout sizes only the first level; the second falls through to
        // the master placeholder's face and the body style's size.
        let second = font_of(&parts, "ppt/slides/slide1.xml", &xml, "second", None);
        assert_eq!(second["size"], json!(28));
        assert_eq!(
            faces(&second),
            (&json!("Master Body"), &json!("Minor Jpan"))
        );
    }

    #[test]
    fn the_run_properties_override_the_shape_list_style_which_overrides_the_layout() {
        let parts = deck();
        let xml = slide(&placeholder_shape(
            r#"<p:ph idx="1"/>"#,
            r#"<a:lstStyle><a:lvl1pPr><a:defRPr sz="1600"><a:latin typeface="Own List"/></a:defRPr></a:lvl1pPr></a:lstStyle>"#,
            r#"<a:p><a:r><a:rPr sz="1200" i="1"><a:ea typeface="+mj-ea"/></a:rPr><a:t>own</a:t></a:r><a:r><a:t>listed</a:t></a:r></a:p>"#,
        ));
        let (own, emphasis) = resolved(&parts, "ppt/slides/slide1.xml", &xml, "own", None);
        assert_eq!(own["size"], json!(12));
        assert_eq!(faces(&own), (&json!("Own List"), &json!("Major EA")));
        assert_eq!(emphasis.every.italic, Some(true));
        let listed = font_of(&parts, "ppt/slides/slide1.xml", &xml, "listed", None);
        assert_eq!(listed["size"], json!(16));
        assert_eq!(faces(&listed), (&json!("Own List"), &json!("Minor Jpan")));
    }

    #[test]
    fn a_text_box_takes_its_shape_style_then_the_presentation_default_text_style() {
        let parts = deck();
        let plain = r#"<p:sp><p:nvSpPr><p:cNvPr id="3" name="box"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>box</a:t></a:r></a:p></p:txBody></p:sp>"#;
        let styled = r#"<p:sp><p:nvSpPr><p:cNvPr id="4" name="shape"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:style><a:lnRef idx="0"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="0"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="major"><a:schemeClr val="accent1"/></a:fontRef></p:style><p:txBody><a:bodyPr/><a:p><a:r><a:t>styled</a:t></a:r></a:p></p:txBody></p:sp>"#;
        let xml = slide(&format!("{plain}{styled}"));

        let box_font = font_of(&parts, "ppt/slides/slide1.xml", &xml, "box", None);
        assert_eq!(box_font["size"], json!(14));
        assert_eq!(
            faces(&box_font),
            (&json!("Default Latin"), &json!("Minor Jpan"))
        );
        assert_eq!(box_font["color"], json!("222222"));

        let styled_font = font_of(&parts, "ppt/slides/slide1.xml", &xml, "styled", None);
        assert_eq!(
            faces(&styled_font),
            (&json!("Major Latin"), &json!("Major EA"))
        );
        assert_eq!(styled_font["size"], json!(14));
        assert_eq!(styled_font["color"], json!("4472C4"));
        assert_eq!(styled_font["color_theme"], json!("accent1"));
    }

    #[test]
    fn a_slide_colour_map_override_changes_the_text_colour() {
        let parts = deck();
        let xml = part(
            "sld",
            &format!(
                r#"{}<p:clrMapOvr><a:overrideClrMapping tx1="lt1"/></p:clrMapOvr>"#,
                tree(&placeholder_shape(
                    r#"<p:ph type="title"/>"#,
                    "",
                    &format!("<a:p>{}</a:p>", run("Light"))
                ))
            ),
        );
        let font = font_of(&parts, "ppt/slides/slide1.xml", &xml, "Light", None);
        assert_eq!(font["color"], json!("FFFFFF"));
        assert_eq!(font["color_theme"], json!("lt1"));
    }

    /// Without a layout, master or theme, PowerPoint sizes text by its role
    /// and level and the typeface is its own choice.
    #[test]
    fn a_slide_without_master_takes_the_sizes_powerpoint_gives_each_role() {
        let parts = BTreeMap::new();
        let xml = slide(&format!(
            "{}{}",
            placeholder_shape(
                r#"<p:ph type="title"/>"#,
                "",
                &format!("<a:p>{}</a:p>", run("Title"))
            ),
            placeholder_shape(
                r#"<p:ph type="body" idx="1"/>"#,
                "",
                &format!(
                    r#"<a:p>{}</a:p><a:p><a:pPr lvl="2"/>{}</a:p><a:p><a:pPr lvl="8"/>{}</a:p>"#,
                    run("one"),
                    run("three"),
                    run("nine")
                )
            ),
        ));
        let font = |text: &str| font_of(&parts, "ppt/slides/slide1.xml", &xml, text, None);
        assert_eq!(font("Title")["size"], json!(44));
        assert_eq!(font("Title")["latin"], Value::Null);
        assert_eq!(font("Title")["color"], Value::Null);
        assert_eq!(font("one")["size"], json!(32));
        assert_eq!(font("three")["size"], json!(24));
        assert_eq!(font("nine")["size"], json!(20));
    }

    #[test]
    fn notes_body_text_is_twelve_points_in_the_notes_master_theme() {
        let mut parts = BTreeMap::new();
        parts.insert(
            "ppt/notesSlides/_rels/notesSlide1.xml.rels".to_owned(),
            rels("notesMaster", "../notesMasters/notesMaster1.xml"),
        );
        parts.insert(
            "ppt/notesMasters/notesMaster1.xml".to_owned(),
            part("notesMaster", &tree("")).into_bytes(),
        );
        parts.insert(
            "ppt/notesMasters/_rels/notesMaster1.xml.rels".to_owned(),
            rels("theme", "../theme/theme2.xml"),
        );
        parts.insert("ppt/theme/theme2.xml".to_owned(), THEME.as_bytes().to_vec());
        let xml = part(
            "notes",
            &tree(&placeholder_shape(
                r#"<p:ph type="body" idx="1"/>"#,
                "",
                &format!("<a:p>{}</a:p>", run("note")),
            )),
        );
        let font = font_of(
            &parts,
            "ppt/notesSlides/notesSlide1.xml",
            &xml,
            "note",
            None,
        );
        assert_eq!(font["size"], json!(12));
        assert_eq!(faces(&font), (&json!("Minor Latin"), &json!("Minor Jpan")));
        assert_eq!(font["color"], json!("111111"));
    }

    fn table_slide(properties: &str) -> String {
        let cell = |text: &str| {
            format!(
                "<a:tc><a:txBody><a:bodyPr/><a:p>{}</a:p></a:txBody><a:tcPr/></a:tc>",
                run(text)
            )
        };
        slide(&format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="5" name="Table"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><a:graphic><a:graphicData><a:tbl><a:tblPr {properties}</a:tblPr><a:tblGrid><a:gridCol/></a:tblGrid><a:tr h="100">{}</a:tr><a:tr h="100">{}</a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
            cell("head"),
            cell("body")
        ))
    }

    #[test]
    fn a_table_cell_takes_the_first_row_part_of_the_table_style_where_the_table_turns_it_on() {
        let parts = deck();
        let first = TablePlace {
            first_row: true,
            ..TablePlace::default()
        };
        let xml = table_slide(r#"firstRow="1">"#);
        let (head, emphasis) =
            resolved(&parts, "ppt/slides/slide1.xml", &xml, "head", Some(&first));
        assert_eq!(faces(&head), (&json!("Major Latin"), &json!("Major EA")));
        assert_eq!(head["color"], json!("FF0000"));
        assert_eq!(emphasis.every.italic, Some(true));
        // The size comes from the presentation's default text style.
        assert_eq!(head["size"], json!(14));

        let body = font_of(
            &parts,
            "ppt/slides/slide1.xml",
            &xml,
            "body",
            Some(&TablePlace::default()),
        );
        assert_eq!(faces(&body), (&json!("Minor Latin"), &json!("Minor Jpan")));
        assert_eq!(body["color"], json!("111111"));
        assert_eq!(body["color_theme"], json!("dk1"));

        let off = table_slide(">");
        let head = font_of(&parts, "ppt/slides/slide1.xml", &off, "head", Some(&first));
        assert_eq!(head["latin"], json!("Minor Latin"));
        assert_eq!(head["color"], json!("111111"));
    }

    /// A built-in table style the file does not define colours its text in a
    /// way only PowerPoint knows, so the colour is left unknown.
    #[test]
    fn a_table_style_the_file_does_not_define_leaves_the_colour_unknown() {
        let parts = deck();
        let xml = table_slide(
            r#"firstRow="1"><a:tableStyleId>{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}</a:tableStyleId>"#,
        );
        let font = font_of(
            &parts,
            "ppt/slides/slide1.xml",
            &xml,
            "body",
            Some(&TablePlace::default()),
        );
        assert_eq!(font["color"], Value::Null);
        assert_eq!(font["size"], json!(14));
    }

    #[test]
    fn an_empty_placeholder_shows_the_font_of_its_paragraph_end() {
        let parts = deck();
        let xml = slide(&placeholder_shape(
            r#"<p:ph idx="1"/>"#,
            "",
            r#"<a:p><a:endParaRPr sz="2400"><a:latin typeface="Ending"/></a:endParaRPr></a:p>"#,
        ));
        let doc = Document::parse(&xml).unwrap();
        let texts = PresentationTexts::new(&parts);
        let presentation = PresentationParts::new(&texts);
        let fonts = SlideFonts::new(&parts, "ppt/slides/slide1.xml", &doc, &presentation).unwrap();
        let paragraph = doc
            .descendants()
            .find(|n| n.has_tag_name((DRAWING, "p")))
            .unwrap();
        let (font, _) = fonts.runs_font(&[], None, Some(paragraph));
        assert_eq!(font["size"], json!(24));
        assert_eq!(faces(&font), (&json!("Ending"), &json!("Minor Jpan")));
    }

    #[test]
    fn a_placeholder_matches_by_index_then_type_then_the_master_type_it_takes_after() {
        let list = |kind: &str, index: Option<&str>| Placeholder {
            kind: kind.to_owned(),
            index: index.map(str::to_owned),
            levels: vec![],
        };
        let placeholders = [
            list("title", None),
            list("body", Some("1")),
            list("pic", Some("2")),
        ];
        let found = |kind: &str, index: Option<&str>| {
            find(&placeholders, kind, index).map(|p| (p.kind.as_str(), p.index.as_deref()))
        };
        assert_eq!(found("obj", Some("2")), Some(("pic", Some("2"))));
        assert_eq!(found("ctrTitle", None), Some(("title", None)));
        assert_eq!(found("subTitle", Some("9")), Some(("body", Some("1"))));
        assert_eq!(found("ftr", None), None);
    }
}
