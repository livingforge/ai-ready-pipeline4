//! Fonts of Word text as Word shows them: run properties resolved through the
//! document defaults, the table style, the paragraph and character styles and
//! the theme, and font edits written to the runs.
use super::word::Block;
use super::*;
use crate::fonts::{AUTO, Color, ElementEmphasis, Emphasis, FontEdit, RunFont, TextRun, Theme};

/// A style of `word/styles.xml`.
struct Style {
    based_on: Option<String>,
    /// The run properties the style sets (`rPr`).
    run: RunFont,
    /// Table styles: the run properties of their conditional formats
    /// (`tblStylePr`) by type (`firstRow`, `lastCol`, …).
    conditional: BTreeMap<String, RunFont>,
}

/// The styles, defaults and theme fonts of a Word document.
pub(super) struct WordStyles {
    theme: Option<Theme>,
    defaults: RunFont,
    styles: BTreeMap<String, Style>,
    default_paragraph: Option<String>,
    default_character: Option<String>,
    default_table: Option<String>,
}

/// The theme slot a Word `themeColor` names.
fn theme_slot(name: &str) -> Option<&'static str> {
    Some(match name {
        "dark1" | "text1" => "dk1",
        "light1" | "background1" => "lt1",
        "dark2" | "text2" => "dk2",
        "light2" | "background2" => "lt2",
        "accent1" => "accent1",
        "accent2" => "accent2",
        "accent3" => "accent3",
        "accent4" => "accent4",
        "accent5" => "accent5",
        "accent6" => "accent6",
        "hyperlink" => "hlink",
        "followedHyperlink" => "folHlink",
        _ => return None,
    })
}

fn word_child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|n| n.has_tag_name((WORD, name)))
}

/// The properties `name` of a paragraph or table, looked for before its content,
/// where they stand: each run asks for them, and one without them would have
/// all its runs or rows gone over each time.
fn properties_of<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .take_while(|n| {
            !["r", "hyperlink", "ins", "del", "sdt", "tr"]
                .iter()
                .any(|content| n.has_tag_name((WORD, *content)))
        })
        .find(|n| n.has_tag_name((WORD, name)))
}

fn word_value<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute((WORD, "val"))
}

impl WordStyles {
    pub(super) fn new(parts: &BTreeMap<String, Vec<u8>>) -> Result<Self> {
        let theme = parts
            .iter()
            .find(|(name, _)| name.starts_with("word/theme/") && name.ends_with(".xml"))
            .map(|(_, bytes)| Theme::parse(&part_text(bytes)?.0))
            .transpose()?;
        let mut out = Self {
            theme,
            defaults: RunFont::default(),
            styles: BTreeMap::new(),
            default_paragraph: None,
            default_character: None,
            default_table: None,
        };
        let Some(bytes) = parts.get("word/styles.xml") else {
            return Ok(out);
        };
        let (text, _) = part_text(bytes)?;
        let doc = Document::parse(&text)?;
        let root = doc.root_element();
        if let Some(defaults) = word_child(root, "docDefaults")
            .and_then(|d| word_child(d, "rPrDefault"))
            .and_then(|d| word_child(d, "rPr"))
        {
            out.defaults = out.run_properties(defaults);
        }
        for style in root.children().filter(|n| n.has_tag_name((WORD, "style"))) {
            let Some(id) = style.attribute((WORD, "styleId")) else {
                continue;
            };
            let kind = style.attribute((WORD, "type")).unwrap_or("paragraph");
            if matches!(
                style.attribute((WORD, "default")),
                Some("1" | "true" | "on")
            ) {
                let slot = match kind {
                    "paragraph" => &mut out.default_paragraph,
                    "character" => &mut out.default_character,
                    "table" => &mut out.default_table,
                    _ => continue,
                };
                slot.get_or_insert_with(|| id.to_owned());
            }
            let conditional = style
                .children()
                .filter(|n| n.has_tag_name((WORD, "tblStylePr")))
                .filter_map(|p| {
                    Some((
                        p.attribute((WORD, "type"))?.to_owned(),
                        word_child(p, "rPr")
                            .map(|r| out.run_properties(r))
                            .unwrap_or_default(),
                    ))
                })
                .collect();
            let parsed = Style {
                based_on: word_child(style, "basedOn")
                    .and_then(word_value)
                    .map(str::to_owned),
                run: word_child(style, "rPr")
                    .map(|r| out.run_properties(r))
                    .unwrap_or_default(),
                conditional,
            };
            out.styles.insert(id.to_owned(), parsed);
        }
        Ok(out)
    }

    /// The properties run properties (`rPr`) set themselves. A theme font or
    /// colour wins over the explicit one beside it, as in Word.
    fn run_properties(&self, properties: Node<'_, '_>) -> RunFont {
        let fonts = word_child(properties, "rFonts");
        let face = |theme_attribute: &str, attribute: &str| -> Option<String> {
            let fonts = fonts?;
            if let Some(reference) = fonts.attribute((WORD, theme_attribute)) {
                let major = reference.starts_with("major");
                let east = reference.ends_with("EastAsia");
                let font = self.theme.as_ref()?.font(major);
                return if east { font.east_asian } else { font.latin };
            }
            fonts
                .attribute((WORD, attribute))
                .filter(|f| !f.is_empty())
                .map(str::to_owned)
        };
        let color = word_child(properties, "color").and_then(|c| {
            if let (Some(slot), Some(theme)) = (
                c.attribute((WORD, "themeColor")).and_then(theme_slot),
                self.theme.as_ref(),
            ) && let Some(rgb) = theme.color(slot)
            {
                return Some(Color::Rgb {
                    rgb: crate::fonts::word_theme_color(
                        rgb,
                        c.attribute((WORD, "themeTint")),
                        c.attribute((WORD, "themeShade")),
                    ),
                    theme: Some(slot.to_owned()),
                });
            }
            match word_value(c)? {
                "auto" => Some(Color::Auto),
                rgb if rgb.len() == 6 && rgb.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    Some(Color::rgb(rgb.to_ascii_uppercase()))
                }
                _ => None,
            }
        });
        // ST_OnOff: `false` and `off` turn a property off as `0` does.
        let toggle = |name: &str| {
            word_child(properties, name)
                .map(|n| !matches!(word_value(n), Some("0" | "false" | "off")))
        };
        let unless_none =
            |name: &str| word_child(properties, name).map(|n| word_value(n) != Some("none"));
        RunFont {
            latin: face("asciiTheme", "ascii"),
            east_asian: face("eastAsiaTheme", "eastAsia"),
            size: word_child(properties, "sz")
                .and_then(word_value)
                .and_then(|v| v.parse::<f64>().ok())
                .map(|half| half / 2.0),
            color,
            emphasis: Emphasis {
                italic: toggle("i"),
                underline: unless_none("u"),
                // A single or a double line.
                strike: match (toggle("strike"), toggle("dstrike")) {
                    (None, None) => None,
                    (single, double) => Some(single == Some(true) || double == Some(true)),
                },
                highlight: unless_none("highlight"),
            },
        }
    }

    /// The run properties of style `id` with those of the styles it is based on.
    fn style(&self, id: Option<&str>) -> RunFont {
        let mut font = RunFont::default();
        let mut next = id;
        // Styles may name each other in a loop; Word stops following them.
        for _ in 0..32 {
            let Some(style) = next.and_then(|id| self.styles.get(id)) else {
                break;
            };
            font = font.or(&style.run);
            next = style.based_on.as_deref();
        }
        font
    }

    /// The conditional formats of table style `id` (and its bases) of `kind`.
    fn conditional(&self, id: Option<&str>, kind: &str) -> RunFont {
        let mut font = RunFont::default();
        let mut next = id;
        for _ in 0..32 {
            let Some(style) = next.and_then(|id| self.styles.get(id)) else {
                break;
            };
            if let Some(own) = style.conditional.get(kind) {
                font = font.or(own);
            }
            next = style.based_on.as_deref();
        }
        font
    }

    /// The font of `run` (`w:r`) as Word shows it.
    fn run(&self, run: Node<'_, '_>, place: Option<&TablePlace>) -> RunFont {
        let direct = word_child(run, "rPr")
            .map(|p| self.run_properties(p))
            .unwrap_or_default();
        let character = self.style(
            word_child(run, "rPr")
                .and_then(|p| word_child(p, "rStyle"))
                .and_then(word_value)
                .or(self.default_character.as_deref()),
        );
        let paragraph_node = run.ancestors().find(|n| n.has_tag_name((WORD, "p")));
        let paragraph = self.style(
            paragraph_node
                .and_then(|p| properties_of(p, "pPr"))
                .and_then(|p| word_child(p, "pStyle"))
                .and_then(word_value)
                .or(self.default_paragraph.as_deref()),
        );
        let table = match (
            place,
            run.ancestors().find(|n| n.has_tag_name((WORD, "tbl"))),
        ) {
            (Some(place), Some(table)) => self.table(table, place),
            _ => RunFont::default(),
        };
        direct
            .or(&character)
            .or(&paragraph)
            .or(&table)
            .or(&self.defaults)
            // Text without a colour is automatic. A font or size the document
            // leaves unset is Word's own choice, which differs by installation.
            .or(&RunFont {
                color: Some(Color::Auto),
                ..RunFont::default()
            })
    }

    /// What the style of `table` gives a cell at `place`: the conditional
    /// formats its look (`tblLook`) turns on, rows over columns, then the
    /// whole table.
    fn table(&self, table: Node<'_, '_>, place: &TablePlace) -> RunFont {
        let properties = properties_of(table, "tblPr");
        let id = properties
            .and_then(|p| word_child(p, "tblStyle"))
            .and_then(word_value)
            .or(self.default_table.as_deref());
        let look = properties.and_then(|p| word_child(p, "tblLook"));
        let flag = |name: &str, bit: u32, default: bool| -> bool {
            let Some(look) = look else {
                return default;
            };
            if let Some(value) = look.attribute((WORD, name)) {
                return matches!(value, "1" | "true" | "on");
            }
            word_value(look)
                .and_then(|v| u32::from_str_radix(v, 16).ok())
                .map_or(default, |mask| mask & bit != 0)
        };
        let mut font = RunFont::default();
        for (kind, applies) in [
            (
                "firstRow",
                place.first_row && flag("firstRow", 0x0020, true),
            ),
            ("lastRow", place.last_row && flag("lastRow", 0x0040, false)),
            (
                "firstCol",
                place.first_column && flag("firstColumn", 0x0080, true),
            ),
            (
                "lastCol",
                place.last_column && flag("lastColumn", 0x0100, false),
            ),
        ] {
            if applies {
                font = font.or(&self.conditional(id, kind));
            }
        }
        font.or(&self.style(id))
    }

    /// The font and emphasis of a block of Word text from the runs that show it.
    pub(super) fn block_font(&self, block: &Block<'_, '_>) -> (Value, ElementEmphasis) {
        let mut runs: Vec<TextRun> = vec![];
        let mut last = None;
        for (run, bold, chars) in block.placed_runs() {
            // A run showing text in several places has one font.
            let font = match runs.last() {
                Some(previous) if last == Some(run) => previous.font.clone(),
                _ => self.run(run, block.place.as_ref()),
            };
            last = Some(run);
            runs.push(TextRun { font, bold, chars });
        }
        (
            crate::fonts::element_font(&runs, &RunFont::default()),
            crate::fonts::element_emphasis(&runs, &RunFont::default()),
        )
    }
}

/// Where a table cell sits, for the conditional formats of the table style.
#[derive(Clone, Debug, Default)]
pub(super) struct TablePlace {
    pub first_row: bool,
    pub last_row: bool,
    pub first_column: bool,
    pub last_column: bool,
}

/// The children of Word run properties in schema order (CT_RPr, with the
/// change marks a paragraph mark's properties start with).
const WORD_RUN_ORDER: [&str; 44] = [
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "rStyle",
    "rFonts",
    "b",
    "bCs",
    "i",
    "iCs",
    "caps",
    "smallCaps",
    "strike",
    "dstrike",
    "outline",
    "shadow",
    "emboss",
    "imprint",
    "noProof",
    "snapToGrid",
    "vanish",
    "webHidden",
    "color",
    "spacing",
    "w",
    "kern",
    "position",
    "sz",
    "szCs",
    "highlight",
    "u",
    "effect",
    "bdr",
    "shd",
    "fitText",
    "vertAlign",
    "rtl",
    "cs",
    "em",
    "lang",
    "eastAsianLayout",
    "specVanish",
    "oMath",
    "rPrChange",
];

/// Word run properties (`w:rPr`) with `edit` applied, or new ones (in the
/// namespace prefix `prefix`) for a run that has none.
fn edited_run_properties(
    source: &str,
    element: Option<Node<'_, '_>>,
    prefix: &str,
    edit: &FontEdit,
) -> Result<String> {
    let (opening, mut children, name) = match element {
        Some(element) => (
            crate::fonts::opening_tag(source, element)?.to_owned(),
            crate::fonts::children_of(source, element),
            crate::fonts::qualified_name(source, element).to_owned(),
        ),
        None => (format!("<{prefix}rPr"), vec![], format!("{prefix}rPr")),
    };
    let prefix = crate::fonts::prefix_of(&name).to_owned();
    let attribute = |key: &str| format!("{prefix}{key}");
    if edit.latin.is_some() || edit.east_asian.is_some() {
        let existing = children.iter().position(|(child, _)| child == "rFonts");
        let mut fonts = match existing {
            Some(index) => {
                let xml = children.remove(index).1;
                xml.trim_end_matches('>')
                    .trim_end_matches('/')
                    .trim_end()
                    .to_owned()
            }
            None => format!("<{prefix}rFonts"),
        };
        for (value, faces, theme) in [
            (
                &edit.latin,
                ["ascii", "hAnsi"].as_slice(),
                ["asciiTheme", "hAnsiTheme"].as_slice(),
            ),
            (
                &edit.east_asian,
                ["eastAsia"].as_slice(),
                ["eastAsiaTheme"].as_slice(),
            ),
        ] {
            let Some(face) = value else {
                continue;
            };
            for key in theme.iter().chain(faces) {
                fonts = crate::fonts::without_attribute(&fonts, &attribute(key))?;
            }
            for key in faces {
                fonts.push_str(&format!(
                    " {}=\"{}\"",
                    attribute(key),
                    crate::fonts::attribute_text(face)
                ));
            }
        }
        crate::fonts::insert_ordered(
            &mut children,
            ("rFonts".into(), format!("{fonts}/>")),
            &WORD_RUN_ORDER,
        );
    }
    if let Some(color) = &edit.color {
        children.retain(|(child, _)| child != "color");
        let value = if color == AUTO { "auto" } else { color };
        crate::fonts::insert_ordered(
            &mut children,
            (
                "color".into(),
                format!("<{prefix}color {}=\"{value}\"/>", attribute("val")),
            ),
            &WORD_RUN_ORDER,
        );
    }
    // A mark taken away is written off, over what the style gives the run.
    for (mark, tags) in [
        (edit.bold, ["b", "bCs"].as_slice()),
        (edit.italic, ["i", "iCs"].as_slice()),
        (edit.strike, ["strike"].as_slice()),
    ] {
        let Some(set) = mark else {
            continue;
        };
        for tag in tags {
            children.retain(|(child, _)| child != tag);
            let element = if set {
                format!("<{prefix}{tag}/>")
            } else {
                format!("<{prefix}{tag} {}=\"0\"/>", attribute("val"))
            };
            crate::fonts::insert_ordered(&mut children, ((*tag).into(), element), &WORD_RUN_ORDER);
        }
    }
    if let Some(set) = edit.underline {
        children.retain(|(child, _)| child != "u");
        crate::fonts::insert_ordered(
            &mut children,
            (
                "u".into(),
                format!(
                    "<{prefix}u {}=\"{}\"/>",
                    attribute("val"),
                    if set { "single" } else { "none" }
                ),
            ),
            &WORD_RUN_ORDER,
        );
    }
    if let Some(size) = edit.size {
        let half = (size * 2.0).round() as i64;
        children.retain(|(child, _)| child != "sz" && child != "szCs");
        for key in ["sz", "szCs"] {
            crate::fonts::insert_ordered(
                &mut children,
                (
                    key.into(),
                    format!("<{prefix}{key} {}=\"{half}\"/>", attribute("val")),
                ),
                &WORD_RUN_ORDER,
            );
        }
    }
    if children.is_empty() {
        return Ok(format!("{opening}/>"));
    }
    let content: String = children.into_iter().map(|(_, xml)| xml).collect();
    Ok(format!("{opening}>{content}</{name}>"))
}

/// Checks a font edit Word can write: sizes in half points up to 1638.
pub(super) fn ensure_word_edit(edit: &FontEdit) -> Result<()> {
    if let Some(size) = edit.size {
        ensure!(
            size <= 1638.0 && (size * 2.0).fract() == 0.0,
            "Word font size must be 1 to 1638 points in steps of 0.5"
        );
    }
    Ok(())
}

/// The edits giving the ranges of `ranges` of the text of `block` their
/// fonts: a run a range takes whole gets the properties, and one it parts
/// is written as a run for each part, with the tabs and line breaks of that
/// part. A run holding anything else, or written again for older readers, is
/// not parted.
pub(super) fn ranged_run_edits<'a, 'input>(
    source: &str,
    block: &Block<'a, 'input>,
    ranges: &[crate::fonts::RangeEdit],
    format: &str,
    cache: &mut BTreeMap<(usize, bool), BranchTexts<'a, 'input>>,
) -> Result<Vec<(std::ops::Range<usize>, String)>> {
    let placed: Vec<(Node<'a, 'input>, std::ops::Range<usize>)> = block
        .placed_runs()
        .into_iter()
        .filter(|(_, _, chars)| !chars.is_empty())
        .map(|(run, _, chars)| (run, chars))
        .collect();
    let length = block.text.chars().count();
    ensure!(
        ranges.iter().all(|range| range.chars.end <= length),
        "a font range ends past the text"
    );
    // The texts, tabs and line breaks of each run, with their characters.
    let mut pieces: BTreeMap<usize, Vec<(Node<'a, 'input>, std::ops::Range<usize>)>> =
        BTreeMap::new();
    let mut at = 0;
    for segment in &block.segments {
        let start = at;
        at += block.text[segment.range.clone()].chars().count();
        if let Some(node) = segment.node
            && let Some(run) = node.parent()
        {
            pieces
                .entry(run.range().start)
                .or_default()
                .push((node, start..at));
        }
    }
    let mut seen = BTreeSet::new();
    let mut edits = vec![];
    for (run, chars) in &placed {
        let parts = crate::fonts::stretches(chars, ranges);
        if parts.iter().all(|(_, taking)| taking.is_empty()) {
            continue;
        }
        ensure!(
            seen.insert(run.range().start)
                && placed
                    .iter()
                    .filter(|(other, _)| other.range() == run.range())
                    .count()
                    == 1,
            "a run of the text shows it in more than one place; set the font of a range of it in Word"
        );
        let pieces = pieces
            .get(&run.range().start)
            .map_or(&[][..], Vec::as_slice);
        for (piece, _) in pieces {
            ensure!(
                hidden_copies(*piece, format, cache)?.is_empty(),
                "the text is written again for older readers; set the font of a range of it in Word"
            );
        }
        let name = crate::fonts::qualified_name(source, *run).to_owned();
        let prefix = crate::fonts::prefix_of(&name).to_owned();
        let declaration = crate::fonts::declarations(*run);
        let properties = word_child(*run, "rPr");
        let written = properties.map(|p| &source[p.range()]);
        let apply = |wrapped: &str, element: Option<Node<'_, '_>>, edit: &FontEdit| {
            edited_run_properties(wrapped, element, &prefix, edit)
        };
        if let [(_, taking)] = parts.as_slice() {
            let edited = crate::fonts::folded_properties(written, &declaration, taking, &apply)?
                .context("run properties")?;
            match properties {
                Some(properties) => edits.push((properties.range(), edited)),
                None => {
                    let raw = &source[run.range()];
                    let at = run.range().start + raw.find('>').context("invalid run")? + 1;
                    edits.push((at..at, edited));
                }
            }
            continue;
        }
        // Word marks where a page began when it last laid the text out, and
        // does again.
        let held = run.children().filter(|n| {
            n.is_element()
                && Some(*n) != properties
                && !n.has_tag_name((WORD, "lastRenderedPageBreak"))
        });
        ensure!(
            run.has_tag_name((WORD, "r")) && held.eq(pieces.iter().map(|(piece, _)| *piece)),
            "a range ends inside a run holding more than text, tabs and line breaks (a field, a picture or a page break); give a range of whole runs, or set the font in Word"
        );
        let opening = crate::fonts::opening_tag(source, *run)?;
        let mut rebuilt = String::new();
        for (stretch, taking) in &parts {
            rebuilt.push_str(&format!(
                "{opening}>{}",
                crate::fonts::folded_properties(written, &declaration, taking, &apply)?
                    .unwrap_or_default()
            ));
            for (piece, chars) in pieces {
                let (start, end) = (chars.start.max(stretch.start), chars.end.min(stretch.end));
                if start >= end {
                    continue;
                }
                if !piece.has_tag_name((WORD, "t")) {
                    rebuilt.push_str(&source[piece.range()]);
                    continue;
                }
                let text_name = crate::fonts::qualified_name(source, *piece);
                rebuilt.push_str(&format!(
                    "<{text_name} xml:space=\"preserve\">{}</{text_name}>",
                    crate::fonts::element_text(&crate::fonts::characters(
                        piece.text().unwrap_or_default(),
                        &(start - chars.start..end - chars.start)
                    ))
                ));
            }
            rebuilt.push_str(&format!("</{name}>"));
        }
        edits.push((run.range(), rebuilt));
    }
    Ok(edits)
}

/// The edits giving the runs of `block` (and their copies for older readers)
/// the font of `edit`, with the marks of the paragraphs they belong to.
pub(super) fn run_edits<'a, 'input>(
    source: &str,
    block: &Block<'a, 'input>,
    edit: &FontEdit,
    format: &str,
    cache: &mut BTreeMap<(usize, bool), BranchTexts<'a, 'input>>,
) -> Result<Vec<(std::ops::Range<usize>, String)>> {
    let mut runs: Vec<Node<'a, 'input>> = block.runs.clone();
    for run in &block.runs {
        if let Some(text) = run.children().find(|n| n.has_tag_name((WORD, "t"))) {
            for copy in hidden_copies(text, format, cache)? {
                runs.extend(copy.parent());
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut edits = vec![];
    let mut paragraphs = BTreeSet::new();
    for run in runs {
        if !seen.insert(run.range().start) {
            continue;
        }
        let prefix = crate::fonts::prefix_of(crate::fonts::qualified_name(source, run)).to_owned();
        match word_child(run, "rPr") {
            Some(properties) => edits.push((
                properties.range(),
                edited_run_properties(source, Some(properties), &prefix, edit)?,
            )),
            None => {
                let raw = &source[run.range()];
                let at = run.range().start + raw.find('>').context("invalid run")? + 1;
                edits.push((at..at, edited_run_properties(source, None, &prefix, edit)?));
            }
        }
        if let Some(paragraph) = run.ancestors().find(|n| n.has_tag_name((WORD, "p")))
            && paragraphs.insert(paragraph.range().start)
        {
            edits.push(mark_edit(source, paragraph, edit)?);
        }
    }
    Ok(edits)
}

/// The edit giving the mark of `paragraph` the font of `edit`. A paragraph
/// without mark properties gets them, so that the mark (which sets the height
/// of an empty last line and the look of the paragraph's number) follows its
/// text.
fn mark_edit(
    source: &str,
    paragraph: Node<'_, '_>,
    edit: &FontEdit,
) -> Result<(std::ops::Range<usize>, String)> {
    let Some(properties) = word_child(paragraph, "pPr") else {
        // `pPr` is the first child of a paragraph.
        let prefix = crate::fonts::prefix_of(crate::fonts::qualified_name(source, paragraph));
        let raw = &source[paragraph.range()];
        let at = paragraph.range().start + raw.find('>').context("invalid paragraph")? + 1;
        let mark = edited_run_properties(source, None, prefix, edit)?;
        return Ok((at..at, format!("<{prefix}pPr>{mark}</{prefix}pPr>")));
    };
    let prefix = crate::fonts::prefix_of(crate::fonts::qualified_name(source, properties));
    if let Some(mark) = word_child(properties, "rPr") {
        let prefix = crate::fonts::prefix_of(crate::fonts::qualified_name(source, mark));
        return Ok((
            mark.range(),
            edited_run_properties(source, Some(mark), prefix, edit)?,
        ));
    }
    let mark = edited_run_properties(source, None, prefix, edit)?;
    // Only the section and the tracked change of the properties follow `rPr`.
    if let Some(next) = properties
        .children()
        .find(|n| n.has_tag_name((WORD, "sectPr")) || n.has_tag_name((WORD, "pPrChange")))
    {
        let at = next.range().start;
        return Ok((at..at, mark));
    }
    let raw = &source[properties.range()];
    if raw.ends_with("/>") {
        let opening = crate::fonts::opening_tag(source, properties)?;
        let name = crate::fonts::qualified_name(source, properties);
        return Ok((properties.range(), format!("{opening}>{mark}</{name}>")));
    }
    let at = properties.range().start + raw.rfind("</").context("invalid pPr")?;
    Ok((at..at, mark))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A theme whose minor East Asian typeface is left empty, so that the
    /// Japanese script font stands in for it.
    const THEME: &str = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:clrScheme name="t"><a:dk1><a:sysClr val="windowText" lastClr="111111"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent1><a:srgbClr val="4472c4"/></a:accent1></a:clrScheme><a:fontScheme name="t"><a:majorFont><a:latin typeface="Major Latin"/><a:ea typeface="Major EA"/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Minor Latin"/><a:ea typeface=""/><a:cs typeface=""/><a:font script="Jpan" typeface="Minor Jpan"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;

    fn styles_xml(defaults: &str, styles: &str) -> String {
        format!(
            r#"<w:styles xmlns:w="{WORD}"><w:docDefaults><w:rPrDefault><w:rPr>{defaults}</w:rPr></w:rPrDefault></w:docDefaults>{styles}</w:styles>"#
        )
    }

    fn word_styles(styles: Option<&str>, theme: bool) -> WordStyles {
        let mut parts = BTreeMap::new();
        if let Some(styles) = styles {
            parts.insert("word/styles.xml".to_owned(), styles.as_bytes().to_vec());
        }
        if theme {
            parts.insert(
                "word/theme/theme1.xml".to_owned(),
                THEME.as_bytes().to_vec(),
            );
        }
        WordStyles::new(&parts).unwrap()
    }

    /// The font of the run showing `text` in the document body `body`.
    fn font_of(styles: &WordStyles, body: &str, text: &str, place: Option<&TablePlace>) -> RunFont {
        let xml = format!(r#"<w:document xmlns:w="{WORD}"><w:body>{body}</w:body></w:document>"#);
        let doc = Document::parse(&xml).unwrap();
        let run = doc
            .descendants()
            .find(|n| {
                n.has_tag_name((WORD, "r"))
                    && word_child(*n, "t").and_then(|t| t.text()) == Some(text)
            })
            .unwrap();
        styles.run(run, place)
    }

    fn faces(font: &RunFont) -> (Option<&str>, Option<&str>) {
        (font.latin.as_deref(), font.east_asian.as_deref())
    }

    #[test]
    fn a_plain_run_takes_the_document_defaults_through_the_minor_theme_fonts() {
        let styles = word_styles(
            Some(&styles_xml(
                r#"<w:rFonts w:asciiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia"/><w:sz w:val="21"/>"#,
                "",
            )),
            true,
        );
        let font = font_of(
            &styles,
            "<w:p><w:r><w:t>plain</w:t></w:r></w:p>",
            "plain",
            None,
        );
        assert_eq!(faces(&font), (Some("Minor Latin"), Some("Minor Jpan")));
        assert_eq!(font.size, Some(10.5));
        assert_eq!(font.color, Some(Color::Auto));
    }

    #[test]
    fn a_paragraph_style_overrides_the_defaults_and_its_base_fills_what_it_leaves_unset() {
        let styles = word_styles(
            Some(&styles_xml(
                r#"<w:rFonts w:ascii="Default Latin" w:eastAsia="Default EA"/><w:sz w:val="21"/>"#,
                r#"<w:style w:type="paragraph" w:styleId="Base"><w:rPr><w:color w:val="00ff00"/><w:sz w:val="24"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:basedOn w:val="Base"/><w:rPr><w:rFonts w:asciiTheme="majorHAnsi" w:eastAsiaTheme="majorEastAsia"/><w:sz w:val="32"/></w:rPr></w:style>"#,
            )),
            true,
        );
        let font = font_of(
            &styles,
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>heading</w:t></w:r></w:p>"#,
            "heading",
            None,
        );
        assert_eq!(faces(&font), (Some("Major Latin"), Some("Major EA")));
        assert_eq!(font.size, Some(16.0));
        assert_eq!(font.color, Some(Color::rgb("00FF00")));
    }

    #[test]
    fn direct_formatting_overrides_the_character_style_which_overrides_the_paragraph_style() {
        let styles = word_styles(
            Some(&styles_xml(
                "",
                r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Normal Latin" w:eastAsia="Normal EA"/><w:sz w:val="20"/><w:color w:val="000080"/></w:rPr></w:style><w:style w:type="character" w:styleId="Emph"><w:rPr><w:rFonts w:ascii="Emph Latin"/><w:i/><w:sz w:val="28"/></w:rPr></w:style>"#,
            )),
            false,
        );
        let font = font_of(
            &styles,
            r#"<w:p><w:r><w:rPr><w:rStyle w:val="Emph"/><w:sz w:val="40"/></w:rPr><w:t>both</w:t></w:r><w:r><w:rPr><w:rStyle w:val="Emph"/></w:rPr><w:t>styled</w:t></w:r><w:r><w:t>normal</w:t></w:r></w:p>"#,
            "both",
            None,
        );
        assert_eq!(faces(&font), (Some("Emph Latin"), Some("Normal EA")));
        assert_eq!(font.size, Some(20.0));
        assert_eq!(font.emphasis.italic, Some(true));
        assert_eq!(font.color, Some(Color::rgb("000080")));

        let styled = font_of(
            &styles,
            r#"<w:p><w:r><w:rPr><w:rStyle w:val="Emph"/></w:rPr><w:t>styled</w:t></w:r></w:p>"#,
            "styled",
            None,
        );
        assert_eq!(styled.size, Some(14.0));

        // The default paragraph style applies to a paragraph naming none.
        let normal = font_of(
            &styles,
            "<w:p><w:r><w:t>normal</w:t></w:r></w:p>",
            "normal",
            None,
        );
        assert_eq!(faces(&normal), (Some("Normal Latin"), Some("Normal EA")));
        assert_eq!(normal.size, Some(10.0));
        assert_eq!(normal.emphasis.italic, None);
    }

    #[test]
    fn a_theme_font_wins_over_the_explicit_face_beside_it() {
        let styles = word_styles(None, true);
        let font = font_of(
            &styles,
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Arial" w:asciiTheme="majorHAnsi" w:eastAsia="MS Mincho" w:eastAsiaTheme="minorEastAsia"/></w:rPr><w:t>x</w:t></w:r></w:p>"#,
            "x",
            None,
        );
        assert_eq!(faces(&font), (Some("Major Latin"), Some("Minor Jpan")));
    }

    #[test]
    fn an_empty_explicit_face_is_left_to_the_level_below() {
        let styles = word_styles(
            Some(&styles_xml(r#"<w:rFonts w:ascii="Default Latin"/>"#, "")),
            false,
        );
        let font = font_of(
            &styles,
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii=""/></w:rPr><w:t>x</w:t></w:r></w:p>"#,
            "x",
            None,
        );
        assert_eq!(font.latin.as_deref(), Some("Default Latin"));
    }

    #[test]
    fn a_document_without_styles_gives_only_the_direct_formatting_and_automatic_colour() {
        let styles = word_styles(None, false);
        let font = font_of(
            &styles,
            r#"<w:p><w:r><w:rPr><w:rFonts w:eastAsia="Yu Gothic"/></w:rPr><w:t>x</w:t></w:r></w:p>"#,
            "x",
            None,
        );
        assert_eq!(
            font,
            RunFont {
                east_asian: Some("Yu Gothic".into()),
                color: Some(Color::Auto),
                ..RunFont::default()
            }
        );
    }

    /// Word stops following `basedOn` when styles name each other in a loop.
    #[test]
    fn styles_based_on_each_other_in_a_loop_still_resolve() {
        let styles = word_styles(
            Some(&styles_xml(
                "",
                r#"<w:style w:type="paragraph" w:styleId="A"><w:basedOn w:val="B"/><w:rPr><w:sz w:val="30"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="B"><w:basedOn w:val="A"/><w:rPr><w:rFonts w:ascii="From B"/><w:sz w:val="10"/></w:rPr></w:style>"#,
            )),
            false,
        );
        let font = font_of(
            &styles,
            r#"<w:p><w:pPr><w:pStyle w:val="A"/></w:pPr><w:r><w:t>x</w:t></w:r></w:p>"#,
            "x",
            None,
        );
        assert_eq!(font.size, Some(15.0));
        assert_eq!(font.latin.as_deref(), Some("From B"));
    }

    #[test]
    fn theme_colours_resolve_through_the_word_slot_names_and_explicit_ones_are_checked() {
        let styles = word_styles(None, true);
        let color = |element: &str| {
            font_of(
                &styles,
                &format!("<w:p><w:r><w:rPr>{element}</w:rPr><w:t>x</w:t></w:r></w:p>"),
                "x",
                None,
            )
            .color
        };
        // `text1` is the slot `dk1`, and the theme colour wins over the value.
        assert_eq!(
            color(r#"<w:color w:val="FF0000" w:themeColor="text1"/>"#),
            Some(Color::Rgb {
                rgb: "111111".into(),
                theme: Some("dk1".into()),
            })
        );
        assert_eq!(
            color(r#"<w:color w:val="FF0000" w:themeColor="accent1"/>"#),
            Some(Color::Rgb {
                rgb: "4472C4".into(),
                theme: Some("accent1".into()),
            })
        );
        assert_eq!(
            color(r#"<w:color w:val="abcdef"/>"#),
            Some(Color::rgb("ABCDEF"))
        );
        // A value that is no colour leaves the run automatic.
        assert_eq!(color(r#"<w:color w:val="red"/>"#), Some(Color::Auto));
    }

    #[test]
    fn off_values_turn_a_mark_of_the_style_off() {
        let styles = word_styles(
            Some(&styles_xml(
                "",
                r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:i/><w:u w:val="single"/><w:strike/><w:highlight w:val="yellow"/></w:rPr></w:style>"#,
            )),
            false,
        );
        let inherited = font_of(&styles, "<w:p><w:r><w:t>x</w:t></w:r></w:p>", "x", None);
        assert_eq!(
            inherited.emphasis,
            Emphasis {
                italic: Some(true),
                underline: Some(true),
                strike: Some(true),
                highlight: Some(true),
            }
        );
        let off = font_of(
            &styles,
            r#"<w:p><w:r><w:rPr><w:i w:val="false"/><w:strike w:val="off"/><w:u w:val="none"/><w:highlight w:val="none"/></w:rPr><w:t>x</w:t></w:r></w:p>"#,
            "x",
            None,
        );
        assert_eq!(
            off.emphasis,
            Emphasis {
                italic: Some(false),
                underline: Some(false),
                strike: Some(false),
                highlight: Some(false),
            }
        );
        // A double line strikes the text through even with the single one off.
        let double = font_of(
            &styles,
            r#"<w:p><w:r><w:rPr><w:strike w:val="0"/><w:dstrike/></w:rPr><w:t>x</w:t></w:r></w:p>"#,
            "x",
            None,
        );
        assert_eq!(double.emphasis.strike, Some(true));
    }

    fn table_styles() -> WordStyles {
        word_styles(
            Some(&styles_xml(
                r#"<w:sz w:val="20"/>"#,
                r#"<w:style w:type="table" w:default="1" w:styleId="Plain"><w:rPr><w:rFonts w:ascii="Plain Latin"/></w:rPr></w:style><w:style w:type="table" w:styleId="Grid"><w:rPr><w:rFonts w:ascii="Grid Latin"/><w:sz w:val="18"/></w:rPr><w:tblStylePr w:type="firstRow"><w:rPr><w:color w:val="FF0000"/><w:sz w:val="24"/></w:rPr></w:tblStylePr><w:tblStylePr w:type="firstCol"><w:rPr><w:color w:val="0000FF"/><w:i/></w:rPr></w:tblStylePr><w:tblStylePr w:type="lastRow"><w:rPr><w:sz w:val="16"/></w:rPr></w:tblStylePr></w:style><w:style w:type="paragraph" w:styleId="Big"><w:rPr><w:sz w:val="40"/></w:rPr></w:style>"#,
            )),
            false,
        )
    }

    fn table(properties: &str, paragraph: &str) -> String {
        format!(
            r#"<w:tbl><w:tblPr>{properties}</w:tblPr><w:tr><w:tc><w:p>{paragraph}<w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#
        )
    }

    #[test]
    fn a_table_style_gives_its_first_row_format_over_the_whole_table_and_rows_over_columns() {
        let styles = table_styles();
        let body = table(r#"<w:tblStyle w:val="Grid"/>"#, "");
        let corner = TablePlace {
            first_row: true,
            first_column: true,
            ..TablePlace::default()
        };
        let font = font_of(&styles, &body, "cell", Some(&corner));
        assert_eq!(font.latin.as_deref(), Some("Grid Latin"));
        assert_eq!(font.size, Some(12.0));
        assert_eq!(font.color, Some(Color::rgb("FF0000")));
        assert_eq!(font.emphasis.italic, Some(true));

        let inside = font_of(&styles, &body, "cell", Some(&TablePlace::default()));
        assert_eq!(inside.size, Some(9.0));
        assert_eq!(inside.color, Some(Color::Auto));

        // A last row format applies only where the look turns it on.
        let last = TablePlace {
            last_row: true,
            ..TablePlace::default()
        };
        assert_eq!(font_of(&styles, &body, "cell", Some(&last)).size, Some(9.0));
        let on = table(
            r#"<w:tblStyle w:val="Grid"/><w:tblLook w:lastRow="1"/>"#,
            "",
        );
        assert_eq!(font_of(&styles, &on, "cell", Some(&last)).size, Some(8.0));
    }

    #[test]
    fn the_table_look_turns_conditional_formats_off_by_attribute_or_by_its_bit_mask() {
        let styles = table_styles();
        let first_row = TablePlace {
            first_row: true,
            ..TablePlace::default()
        };
        for look in [
            r#"<w:tblLook w:firstRow="0"/>"#,
            r#"<w:tblLook w:val="0000"/>"#,
        ] {
            let body = table(&format!(r#"<w:tblStyle w:val="Grid"/>{look}"#), "");
            let font = font_of(&styles, &body, "cell", Some(&first_row));
            assert_eq!(font.size, Some(9.0), "{look}");
        }
        let body = table(r#"<w:tblStyle w:val="Grid"/><w:tblLook w:val="0020"/>"#, "");
        assert_eq!(
            font_of(&styles, &body, "cell", Some(&first_row)).size,
            Some(12.0)
        );
    }

    #[test]
    fn a_paragraph_style_overrides_the_table_style_and_a_table_naming_none_takes_the_default() {
        let styles = table_styles();
        let body = table(
            r#"<w:tblStyle w:val="Grid"/>"#,
            r#"<w:pPr><w:pStyle w:val="Big"/></w:pPr>"#,
        );
        let font = font_of(&styles, &body, "cell", Some(&TablePlace::default()));
        assert_eq!(font.size, Some(20.0));
        assert_eq!(font.latin.as_deref(), Some("Grid Latin"));

        let plain = table("", "");
        let font = font_of(&styles, &plain, "cell", Some(&TablePlace::default()));
        assert_eq!(font.latin.as_deref(), Some("Plain Latin"));
        assert_eq!(font.size, Some(10.0));
    }

    #[test]
    fn properties_are_found_before_the_content_and_past_a_bookmark() {
        let text = format!(
            r#"<w:body xmlns:w="{WORD}"><w:tbl><w:bookmarkStart w:id="0" w:name="b"/><w:tblPr/><w:tblGrid/><w:tr/></w:tbl><w:tbl><w:tr/><w:tr/></w:tbl><w:p><w:pPr/><w:r/></w:p><w:p><w:r/></w:p></w:body>"#
        );
        let xml = Document::parse(&text).unwrap();
        let found: Vec<bool> = xml
            .root_element()
            .children()
            .map(|n| {
                properties_of(n, "tblPr")
                    .or(properties_of(n, "pPr"))
                    .is_some()
            })
            .collect();
        assert_eq!(found, [true, false, true, false]);
    }

    #[test]
    fn word_font_sizes_are_whole_or_half_points_up_to_1638() {
        let edit = |size: f64| FontEdit {
            size: Some(size),
            ..FontEdit::default()
        };
        assert!(ensure_word_edit(&edit(10.5)).is_ok());
        assert!(ensure_word_edit(&edit(1638.0)).is_ok());
        assert!(ensure_word_edit(&edit(10.25)).is_err());
        assert!(ensure_word_edit(&edit(1638.5)).is_err());
        assert!(ensure_word_edit(&FontEdit::default()).is_ok());
    }

    #[test]
    fn a_font_edit_replaces_theme_faces_and_keeps_the_schema_order() {
        let source = format!(
            r#"<w:r xmlns:w="{WORD}"><w:rPr><w:rStyle w:val="Emph"/><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi" w:eastAsia="MS Mincho"/><w:color w:val="FF0000"/><w:sz w:val="20"/></w:rPr><w:t>x</w:t></w:r>"#
        );
        let doc = Document::parse(&source).unwrap();
        let properties = doc
            .descendants()
            .find(|n| n.has_tag_name((WORD, "rPr")))
            .unwrap();
        let edit = FontEdit {
            latin: Some("Arial".into()),
            size: Some(11.0),
            italic: Some(false),
            ..FontEdit::default()
        };
        let edited = edited_run_properties(&source, Some(properties), "w:", &edit).unwrap();
        assert_eq!(
            edited,
            r#"<w:rPr><w:rStyle w:val="Emph"/><w:rFonts w:eastAsia="MS Mincho" w:ascii="Arial" w:hAnsi="Arial"/><w:i w:val="0"/><w:iCs w:val="0"/><w:color w:val="FF0000"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr>"#
        );

        let created = edited_run_properties(
            &source,
            None,
            "w:",
            &FontEdit {
                color: Some(AUTO.into()),
                underline: Some(false),
                ..FontEdit::default()
            },
        )
        .unwrap();
        assert_eq!(
            created,
            r#"<w:rPr><w:color w:val="auto"/><w:u w:val="none"/></w:rPr>"#
        );
    }
}
