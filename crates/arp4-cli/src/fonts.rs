//! Font name, size, colour and emphasis of document text as readers see them:
//! every property is resolved through the styles and themes it inherits from.
//! An element holds runs; a property its runs disagree on is `mixed`, with
//! the value each run shows on its characters in `runs`, and one that cannot
//! be resolved is null. An emphasis mark holds for an element when every run
//! shows it, and is `partial`, on the characters of the runs that show it,
//! when only some do. Characters are counted from the start of the element's
//! text, as Unicode scalar values.
use crate::data::string;
use anyhow::{Context, Result, bail, ensure};
use roxmltree::{Document, Node};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::ops::Range;

/// The editable font properties, in the order of the `font` contract.
pub const PROPERTIES: [&str; 4] = ["latin", "east_asian", "size", "color"];
/// The emphasis marks an edit of a range of characters sets, beside the
/// properties: an edit of a whole element sets none of them.
pub const MARKS: [&str; 4] = ["bold", "italic", "underline", "strike"];
/// A property whose runs differ.
pub const MIXED: &str = "mixed";
/// The automatic text colour, which the application chooses.
pub const AUTO: &str = "auto";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

#[derive(Clone, Debug, PartialEq)]
pub enum Color {
    Auto,
    /// `RRGGBB`, with the theme slot (`dk1`, `accent1`, …) it was derived from.
    Rgb {
        rgb: String,
        theme: Option<String>,
    },
}

impl Color {
    pub fn rgb(rgb: impl Into<String>) -> Self {
        Self::Rgb {
            rgb: rgb.into(),
            theme: None,
        }
    }
    fn json(&self) -> Value {
        match self {
            Self::Auto => json!(AUTO),
            Self::Rgb { rgb, .. } => json!(rgb),
        }
    }
    fn theme(&self) -> Option<&str> {
        match self {
            Self::Rgb { theme, .. } => theme.as_deref(),
            Self::Auto => None,
        }
    }
}

/// The font of one run; `None` where it is not set at this level or cannot be
/// resolved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunFont {
    pub latin: Option<String>,
    pub east_asian: Option<String>,
    pub size: Option<f64>,
    pub color: Option<Color>,
    pub emphasis: Emphasis,
}

impl RunFont {
    /// This font with what it leaves unset taken from `inherited`.
    pub fn or(self, inherited: &RunFont) -> RunFont {
        RunFont {
            latin: self.latin.or_else(|| inherited.latin.clone()),
            east_asian: self.east_asian.or_else(|| inherited.east_asian.clone()),
            size: self.size.or(inherited.size),
            color: self.color.or_else(|| inherited.color.clone()),
            emphasis: self.emphasis.or(&inherited.emphasis),
        }
    }
}

/// A run of an element's text: its font, whether it is written bold, and the
/// characters of the element's text it shows, none when they cannot be
/// placed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextRun {
    pub font: RunFont,
    pub bold: bool,
    pub chars: Range<usize>,
}

/// The fonts of `runs`, or `empty` when there are none.
fn fonts_of<'a>(
    runs: &'a [TextRun],
    empty: &'a RunFont,
) -> impl Iterator<Item = &'a RunFont> + Clone {
    runs.iter()
        .map(|run| &run.font)
        .chain(runs.is_empty().then_some(empty))
}

/// `ranges` in order with those that touch joined; none empty.
fn joined(ranges: impl Iterator<Item = Range<usize>>) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = vec![];
    for range in ranges.filter(|range| !range.is_empty()) {
        match out.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => out.push(range),
        }
    }
    out
}

/// The `runs` of a font: each set of values on the characters it is shown
/// on, those next to each other with the same values joined.
fn placed(entries: impl Iterator<Item = (Range<usize>, Map<String, Value>)>) -> Vec<Value> {
    let mut out: Vec<(Range<usize>, Map<String, Value>)> = vec![];
    for (range, values) in entries.filter(|(range, values)| !range.is_empty() && !values.is_empty())
    {
        match out.last_mut() {
            Some((last, seen)) if last.end == range.start && *seen == values => {
                last.end = range.end;
            }
            _ => out.push((range, values)),
        }
    }
    out.into_iter()
        .map(|(range, mut values)| {
            values.insert("start".into(), json!(range.start));
            values.insert("end".into(), json!(range.end));
            Value::Object(values)
        })
        .collect()
}

/// The emphasis marks of one run: italic, underlined (in any line), struck
/// through (once or twice) and highlighted. `Some(false)` turns a mark off at
/// this level, `None` leaves it to what the run inherits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Emphasis {
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub highlight: Option<bool>,
}

impl Emphasis {
    /// This emphasis with the marks it leaves unset taken from `inherited`.
    pub fn or(self, inherited: &Emphasis) -> Emphasis {
        Emphasis {
            italic: self.italic.or(inherited.italic),
            underline: self.underline.or(inherited.underline),
            strike: self.strike.or(inherited.strike),
            highlight: self.highlight.or(inherited.highlight),
        }
    }

    /// The marks by their `style` keys, in the order of the contract.
    fn marks(&self) -> [(&'static str, Option<bool>); 4] {
        [
            ("italic", self.italic),
            ("underline", self.underline),
            ("strike", self.strike),
            ("highlight", self.highlight),
        ]
    }

    /// Sets the `style` key of each mark this emphasis shows to true. A mark
    /// it does not show is left out, as style records only what text has.
    pub fn mark(&self, style: &mut Value) {
        for (key, shown) in self.marks() {
            if shown == Some(true) {
                style[key] = json!(true);
            }
        }
    }
}

/// How many of the runs of an element show a mark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Share {
    #[default]
    None,
    Some,
    Every,
}

impl Share {
    /// The share of `runs` that `shown` of them make.
    pub fn of(shown: usize, runs: usize) -> Self {
        match shown {
            0 => Self::None,
            shown if shown == runs => Self::Every,
            _ => Self::Some,
        }
    }
}

/// The emphasis of an element: the marks every run shows, and where those
/// only some of them show are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElementEmphasis {
    pub every: Emphasis,
    /// Every run is written bold.
    pub bold: bool,
    /// Each mark only some runs show, bold first and the others in the order
    /// of the contract, with the characters of the runs that show it.
    pub partial: Vec<(&'static str, Vec<Range<usize>>)>,
}

impl ElementEmphasis {
    /// Records the marks in `style`: bold when every run is, each mark every
    /// run shows as true, and in `partial` the characters each mark only some
    /// show is on. A cell bold by its format stays bold in `style` though only
    /// some of its text is, which `partial` tells.
    pub fn mark(&self, style: &mut Value) {
        if self.bold {
            style["bold"] = json!(true);
        }
        self.mark_but(style, false);
    }

    /// Records the marks in `style` as [`ElementEmphasis::mark`] does, bold
    /// in part only unless `bold`.
    fn mark_but(&self, style: &mut Value, bold: bool) {
        self.every.mark(style);
        let partial: Map<String, Value> = self
            .partial
            .iter()
            .filter(|(mark, _)| !(bold && *mark == "bold"))
            .map(|(mark, ranges)| {
                let ranges: Vec<[usize; 2]> = ranges.iter().map(|r| [r.start, r.end]).collect();
                ((*mark).to_owned(), json!(ranges))
            })
            .collect();
        if !partial.is_empty() {
            style["partial"] = Value::Object(partial);
        }
    }

    /// The marks but bold as a `style` object, as a shape's text records
    /// them; `None` for none.
    pub fn style(&self) -> Option<Value> {
        let mut style = json!({});
        self.mark_but(&mut style, true);
        style
            .as_object()
            .is_some_and(|marks| !marks.is_empty())
            .then_some(style)
    }
}

/// The emphasis of an element from its runs. With no runs, the element shows
/// `empty`.
pub fn element_emphasis(runs: &[TextRun], empty: &RunFont) -> ElementEmphasis {
    // A font and whether its run is bold show a mark.
    type Shows = fn(&RunFont, bool) -> bool;
    let marks: [(&str, Shows); 5] = [
        ("bold", |_, bold| bold),
        ("italic", |font, _| font.emphasis.italic == Some(true)),
        ("underline", |font, _| font.emphasis.underline == Some(true)),
        ("strike", |font, _| font.emphasis.strike == Some(true)),
        ("highlight", |font, _| font.emphasis.highlight == Some(true)),
    ];
    let mut emphasis = ElementEmphasis::default();
    for (key, mark) in marks {
        let shows = |run: &&TextRun| mark(&run.font, run.bold);
        let share = if runs.is_empty() {
            Share::of(usize::from(mark(empty, false)), 1)
        } else {
            Share::of(runs.iter().filter(shows).count(), runs.len())
        };
        match share {
            Share::Every => match key {
                "bold" => emphasis.bold = true,
                "italic" => emphasis.every.italic = Some(true),
                "underline" => emphasis.every.underline = Some(true),
                "strike" => emphasis.every.strike = Some(true),
                _ => emphasis.every.highlight = Some(true),
            },
            Share::Some => {
                let ranges = joined(runs.iter().filter(shows).map(|run| run.chars.clone()));
                if !ranges.is_empty() {
                    emphasis.partial.push((key, ranges));
                }
            }
            Share::None => {}
        }
    }
    emphasis
}

/// A size in points as JSON: whole sizes as integers, so that `11` written by
/// hand and `11` read from a file compare equal.
pub fn size_value(points: f64) -> Value {
    let rounded = (points * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 && rounded.abs() < 1e15 {
        json!(rounded as i64)
    } else {
        json!(rounded)
    }
}

/// The font of an element from its runs. With no runs, the element shows
/// `empty` (such as a cell's own font). A property the runs disagree on is
/// `mixed`, and `runs` gives the value of it each run shows on its
/// characters, and with the colours the theme slots they come from.
pub fn element_font(text_runs: &[TextRun], empty: &RunFont) -> Value {
    let runs = fonts_of(text_runs, empty);
    fn agreed<T: PartialEq + Clone>(values: impl Iterator<Item = Option<T>>) -> Agreement<T> {
        let mut first = None;
        for value in values {
            match &first {
                None => first = Some(value),
                Some(seen) if *seen != value => return Agreement::Mixed,
                Some(_) => {}
            }
        }
        match first.flatten() {
            Some(value) => Agreement::Same(value),
            None => Agreement::Unknown,
        }
    }
    let text = |agreement: Agreement<String>| match agreement {
        Agreement::Same(value) => json!(value),
        Agreement::Mixed => json!(MIXED),
        Agreement::Unknown => Value::Null,
    };
    let mut font = Map::new();
    font.insert(
        "latin".into(),
        text(agreed(runs.clone().map(|r| r.latin.clone()))),
    );
    font.insert(
        "east_asian".into(),
        text(agreed(runs.clone().map(|r| r.east_asian.clone()))),
    );
    font.insert(
        "size".into(),
        match agreed(
            runs.clone()
                .map(|r| r.size.map(|s| (s * 100.0).round() as i64)),
        ) {
            Agreement::Same(hundredths) => size_value(hundredths as f64 / 100.0),
            Agreement::Mixed => json!(MIXED),
            Agreement::Unknown => Value::Null,
        },
    );
    match agreed(runs.clone().map(|r| r.color.clone())) {
        Agreement::Same(color) => {
            font.insert("color".into(), color.json());
            if let Some(theme) = color.theme() {
                font.insert("color_theme".into(), json!(theme));
            }
        }
        Agreement::Mixed => {
            font.insert("color".into(), json!(MIXED));
        }
        Agreement::Unknown => {
            font.insert("color".into(), Value::Null);
        }
    }
    // Only mixed properties have values of their runs, which most elements,
    // in one run or in runs that agree, do not: each run gives the value it
    // shows of each where its characters are.
    type Of = fn(&RunFont) -> Option<Value>;
    let of_runs: [(&str, Of); 5] = [
        ("latin", |r| r.latin.clone().map(Value::from)),
        ("east_asian", |r| r.east_asian.clone().map(Value::from)),
        ("size", |r| r.size.map(size_value)),
        ("color", |r| r.color.as_ref().map(Color::json)),
        ("color_theme", |r| {
            r.color.as_ref().and_then(Color::theme).map(Value::from)
        }),
    ];
    let mixed: Vec<(&str, Of)> = of_runs
        .into_iter()
        .filter(|(key, _)| font[key.strip_suffix("_theme").unwrap_or(key)] == MIXED)
        .collect();
    if !mixed.is_empty() {
        let shown = placed(text_runs.iter().map(|run| {
            let values = mixed
                .iter()
                .filter_map(|(key, of)| Some(((*key).to_owned(), of(&run.font)?)))
                .collect();
            (run.chars.clone(), values)
        }));
        if !shown.is_empty() {
            font.insert("runs".into(), Value::Array(shown));
        }
    }
    Value::Object(font)
}

enum Agreement<T> {
    Same(T),
    Mixed,
    Unknown,
}

/// A requested font change: the properties to set, each to one value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontEdit {
    pub latin: Option<String>,
    pub east_asian: Option<String>,
    pub size: Option<f64>,
    /// `RRGGBB` or `auto`.
    pub color: Option<String>,
    /// The emphasis marks set or taken away, of a range of characters only.
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
}

/// A font edit of some characters of an element's text: the characters,
/// counted from the start of the text as Unicode scalar values, and what
/// they take.
#[derive(Clone, Debug, PartialEq)]
pub struct RangeEdit {
    pub chars: Range<usize>,
    pub edit: FontEdit,
}

impl RangeEdit {
    /// Reads a range of an element font's `ranges`, or of a font change:
    /// its `start` and `end` with the properties and marks it sets.
    pub fn parse(range: &Value) -> Result<Self> {
        let mut values = range
            .as_object()
            .context("font range must be an object")?
            .clone();
        let mut bound = |key: &str| -> Result<usize> {
            Ok(usize::try_from(
                values
                    .remove(key)
                    .and_then(|value| value.as_u64())
                    .with_context(|| format!("font range {key} must be a character position"))?,
            )?)
        };
        let (start, end) = (bound("start")?, bound("end")?);
        ensure!(start < end, "font range must hold a character");
        Ok(Self {
            chars: start..end,
            edit: FontEdit::parse_ranged(&Value::Object(values))?,
        })
    }

    /// The range as an element font's `ranges` hold it.
    pub fn json(&self) -> Value {
        let mut out = self.edit.json();
        out["start"] = json!(self.chars.start);
        out["end"] = json!(self.chars.end);
        out
    }
}

/// The parts of a run showing the characters `run` of a text that an edit of
/// the characters `target` parts it into, each with whether the edit takes
/// it: one part for a run wholly inside or outside the target.
pub fn parted(run: &Range<usize>, target: &Range<usize>) -> Vec<(Range<usize>, bool)> {
    let (start, end) = (target.start.max(run.start), target.end.min(run.end));
    if start >= end {
        return vec![(run.clone(), false)];
    }
    [
        (run.start..start, false),
        (start..end, true),
        (end..run.end, false),
    ]
    .into_iter()
    .filter(|(part, _)| !part.is_empty())
    .collect()
}

/// The stretches of a run showing the characters `run` of a text that the
/// edits `edits` part it into, each with the edits that take it, in the
/// order given: one stretch for a run no edit parts.
pub fn stretches<'e>(
    run: &Range<usize>,
    edits: &'e [RangeEdit],
) -> Vec<(Range<usize>, Vec<&'e FontEdit>)> {
    let mut cuts = vec![run.start, run.end];
    for edit in edits {
        for at in [edit.chars.start, edit.chars.end] {
            if run.start < at && at < run.end {
                cuts.push(at);
            }
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|pair| {
            let stretch = pair[0]..pair[1];
            let taking = edits
                .iter()
                .filter(|edit| edit.chars.start <= stretch.start && stretch.end <= edit.chars.end)
                .map(|edit| &edit.edit)
                .collect();
            (stretch, taking)
        })
        .filter(|(stretch, _)| !stretch.is_empty())
        .collect()
}

/// The text of an XML element, `&`, `<` and `>` escaped.
pub fn element_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The declarations of the namespaces in scope at `node`, as attributes.
pub fn declarations(node: Node<'_, '_>) -> String {
    node.namespaces()
        .filter(|ns| ns.name() != Some("xml"))
        .map(|ns| match ns.name() {
            Some(name) => format!(" xmlns:{name}=\"{}\"", attribute_text(ns.uri())),
            None => format!(" xmlns=\"{}\"", attribute_text(ns.uri())),
        })
        .collect()
}

/// Applies a font edit to run properties, given parsed in the document
/// that holds them, or to none for a run without.
pub type ApplyEdit<'f> = &'f dyn Fn(&str, Option<Node<'_, '_>>, &FontEdit) -> Result<String>;

/// Run properties written as `properties` (none for a run without) with
/// `edits` applied one after the other by `apply`, which is given the
/// properties parsed in a document with the namespace declarations
/// `declaration`.
pub fn folded_properties(
    properties: Option<&str>,
    declaration: &str,
    edits: &[&FontEdit],
    apply: ApplyEdit<'_>,
) -> Result<Option<String>> {
    let mut current = properties.map(str::to_owned);
    for edit in edits {
        current = Some(match &current {
            Some(xml) => {
                let wrapped = format!("<wrap {declaration}>{xml}</wrap>");
                let doc = Document::parse(&wrapped)?;
                let element = doc
                    .root_element()
                    .first_element_child()
                    .context("run properties")?;
                apply(&wrapped, Some(element), edit)?
            }
            None => apply("", None, edit)?,
        });
    }
    Ok(current)
}

/// The edits of the DrawingML text whose runs `runs` show the characters
/// given of it, giving the ranges of `edits` their fonts: a run a range
/// takes whole gets the properties, and one it parts is written as a run
/// for each part. A field, or a run holding more than its text, is not
/// parted.
pub fn ranged_drawing_runs(
    source: &str,
    runs: &[(Node<'_, '_>, Range<usize>)],
    edits: &[RangeEdit],
    splices: &mut Vec<(Range<usize>, String)>,
) -> Result<()> {
    for (run, chars) in runs {
        let parts = stretches(chars, edits);
        if parts.iter().all(|(_, taking)| taking.is_empty()) {
            continue;
        }
        let name = qualified_name(source, *run).to_owned();
        let prefix = prefix_of(&name).to_owned();
        let declaration = declarations(*run);
        let properties = run.children().find(|n| n.has_tag_name((DRAWING, "rPr")));
        let written = properties.map(|p| &source[p.range()]);
        let apply = |wrapped: &str, element: Option<Node<'_, '_>>, edit: &FontEdit| {
            edited_drawing_run(wrapped, element, "rPr", &prefix, edit)
        };
        if let [(_, taking)] = parts.as_slice() {
            let edited = folded_properties(written, &declaration, taking, &apply)?
                .context("run properties")?;
            match properties {
                Some(properties) => splices.push((properties.range(), edited)),
                None => {
                    // Run properties come first in a run.
                    let raw = &source[run.range()];
                    let at = run.range().start + raw.find('>').context("invalid run")? + 1;
                    splices.push((at..at, edited));
                }
            }
            continue;
        }
        let text = run.children().find(|n| n.has_tag_name((DRAWING, "t")));
        let plain = run.has_tag_name((DRAWING, "r"))
            && run
                .children()
                .filter(Node::is_element)
                .all(|n| Some(n) == properties || Some(n) == text);
        let (true, Some(text)) = (plain, text) else {
            bail!(
                "a range ends inside a field or a run holding more than text; give a range of whole runs, or set the font in Office"
            );
        };
        let opening = opening_tag(source, *run)?;
        let text_name = qualified_name(source, text);
        let shown = text.text().unwrap_or_default();
        let mut rebuilt = String::new();
        for (stretch, taking) in &parts {
            let part = stretch.start - chars.start..stretch.end - chars.start;
            rebuilt.push_str(&format!(
                "{opening}>{}<{text_name}>{}</{text_name}></{name}>",
                folded_properties(written, &declaration, taking, &apply)?.unwrap_or_default(),
                element_text(&characters(shown, &part))
            ));
        }
        splices.push((run.range(), rebuilt));
    }
    Ok(())
}

/// The characters `chars` of `text`, counted as Unicode scalar values.
pub fn characters(text: &str, chars: &Range<usize>) -> String {
    text.chars()
        .skip(chars.start)
        .take(chars.end - chars.start)
        .collect()
}

/// Where `text` holds `wanted`, by the character each starts at, those that
/// overlap too. Reads the text once.
pub fn occurrences(text: &str, wanted: &str) -> Vec<usize> {
    if wanted.is_empty() {
        return vec![];
    }
    text.char_indices()
        .enumerate()
        .filter(|(_, (byte, _))| text[*byte..].starts_with(wanted))
        .map(|(at, _)| at)
        .collect()
}

impl FontEdit {
    /// Reads the `after` of a font edit of a whole element, which names
    /// only what changes; emphasis marks are set on a range of characters.
    pub fn parse(after: &Value) -> Result<Self> {
        if let Some(mark) = MARKS.iter().find(|mark| after.get(**mark).is_some()) {
            bail!(
                "font {mark} is set on a range of characters (font.range); the emphasis of a whole cell is set with documents format"
            );
        }
        Self::parse_ranged(after)
    }

    /// Reads the `after` of a font edit of a range of characters, which may
    /// set emphasis marks too.
    pub fn parse_ranged(after: &Value) -> Result<Self> {
        let object = after.as_object().context("font after must be an object")?;
        ensure!(!object.is_empty(), "font edit changes no property");
        let name = |key: &str| -> Result<Option<String>> {
            object
                .get(key)
                .map(|value| {
                    let name =
                        string(value).with_context(|| format!("font {key} must be a font name"))?;
                    ensure!(
                        !name.trim().is_empty() && name != MIXED && name.len() <= 255,
                        "font {key} must be one nonempty font name"
                    );
                    ensure!(
                        !name.chars().any(char::is_control),
                        "font {key} must not contain control characters"
                    );
                    Ok(name.to_owned())
                })
                .transpose()
        };
        let size = object
            .get("size")
            .map(|value| {
                let size = value
                    .as_f64()
                    .context("font size must be a number of points")?;
                ensure!(
                    (1.0..=4000.0).contains(&size) && (size * 100.0).fract().abs() < 1e-9,
                    "font size must be 1 to 4000 points in steps of 0.01"
                );
                Ok(size)
            })
            .transpose()?;
        let color = object
            .get("color")
            .map(|value| {
                let color = string(value).context("font color must be RRGGBB or auto")?;
                ensure!(
                    color == AUTO
                        || (color.len() == 6
                            && color
                                .bytes()
                                .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))),
                    "font color must be six uppercase hexadecimal digits (RRGGBB) or auto"
                );
                Ok(color.to_owned())
            })
            .transpose()?;
        if let Some(key) = object
            .keys()
            .find(|key| !PROPERTIES.contains(&key.as_str()) && !MARKS.contains(&key.as_str()))
        {
            bail!(
                "font {key} cannot be edited; edit latin, east_asian, size or color, and on a range of characters bold, italic, underline or strike"
            );
        }
        let mark = |key: &str| -> Result<Option<bool>> {
            object
                .get(key)
                .map(|value| {
                    value
                        .as_bool()
                        .with_context(|| format!("font {key} must be true or false"))
                })
                .transpose()
        };
        Ok(Self {
            latin: name("latin")?,
            east_asian: name("east_asian")?,
            size,
            color,
            bold: mark("bold")?,
            italic: mark("italic")?,
            underline: mark("underline")?,
            strike: mark("strike")?,
        })
    }

    /// `font` (an element's font) with this edit applied: what it sets every
    /// run shows.
    pub fn applied(&self, font: &Value) -> Value {
        let mut out = font.clone();
        let mut set = vec![];
        if let Some(latin) = &self.latin {
            out["latin"] = json!(latin);
            set.push("latin");
        }
        if let Some(east_asian) = &self.east_asian {
            out["east_asian"] = json!(east_asian);
            set.push("east_asian");
        }
        if let Some(size) = self.size {
            out["size"] = size_value(size);
            set.push("size");
        }
        if let Some(color) = &self.color {
            out["color"] = json!(color);
            set.extend(["color", "color_theme"]);
            if let Some(object) = out.as_object_mut() {
                object.remove("color_theme");
            }
        }
        if let Some(object) = out.as_object_mut()
            && let Some(Value::Array(runs)) = object.remove("runs")
        {
            let kept = placed(runs.into_iter().filter_map(|run| {
                let mut values = match run {
                    Value::Object(values) => values,
                    _ => return None,
                };
                let start = values.remove("start")?.as_u64()? as usize;
                let end = values.remove("end")?.as_u64()? as usize;
                values.retain(|key, _| !set.contains(&key.as_str()));
                Some((start..end, values))
            }));
            if !kept.is_empty() {
                object.insert("runs".into(), Value::Array(kept));
            }
        }
        out
    }

    /// The edit from `before` to `after`, two element fonts: the properties
    /// `after` sets to one value that `before` does not have.
    pub fn between(before: &Value, after: &Value) -> Result<Self> {
        let mut changed = Map::new();
        for key in PROPERTIES {
            if !same(&before[key], &after[key]) && !after[key].is_null() && after[key] != MIXED {
                changed.insert(key.to_owned(), after[key].clone());
            }
        }
        if changed.is_empty() {
            return Ok(Self::default());
        }
        Self::parse(&Value::Object(changed))
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The changed properties as JSON, as a font change reports them.
    pub fn json(&self) -> Value {
        let mut out = Map::new();
        if let Some(latin) = &self.latin {
            out.insert("latin".into(), json!(latin));
        }
        if let Some(east_asian) = &self.east_asian {
            out.insert("east_asian".into(), json!(east_asian));
        }
        if let Some(size) = self.size {
            out.insert("size".into(), size_value(size));
        }
        if let Some(color) = &self.color {
            out.insert("color".into(), json!(color));
        }
        for (key, mark) in self.marks() {
            if let Some(set) = mark {
                out.insert(key.into(), json!(set));
            }
        }
        Value::Object(out)
    }

    /// The emphasis marks the edit sets or takes away, by their keys.
    pub fn marks(&self) -> [(&'static str, Option<bool>); 4] {
        [
            ("bold", self.bold),
            ("italic", self.italic),
            ("underline", self.underline),
            ("strike", self.strike),
        ]
    }
}

/// Whether two font property values are equal, numbers by value.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 0.005,
        _ => a == b,
    }
}

/// Checks that `cell`, an element read with its `font` and `style`, shows
/// what `edits` give characters of its text, a later one over an earlier one.
pub fn ensure_shown(cell: &Value, edits: &[RangeEdit]) -> Result<()> {
    let (font, style) = (&cell["font"], &cell["style"]);
    let length = edits.iter().map(|edit| edit.chars.end).max().unwrap_or(0);
    let mut parts = stretches(&(0..length), edits);
    if length == 0 {
        // Text cleared, or a placeholder without any, still has a font.
        parts.push((0..0, edits.iter().map(|edit| &edit.edit).collect()));
    }
    let overlap = |range: &Range<usize>, start: &Value, end: &Value| {
        start
            .as_u64()
            .is_some_and(|start| (start as usize) < range.end)
            && end.as_u64().is_some_and(|end| range.start < end as usize)
    };
    // A line break shows no font.
    let text = cell["value"].as_str().or(cell["text"].as_str());
    let breaks: Vec<bool> = text.unwrap_or("").chars().map(|c| c == '\n').collect();
    for (range, taking) in &parts {
        let own = breaks.get(range.clone()).unwrap_or(&[]);
        if !own.is_empty() && own.iter().all(|is_break| *is_break) {
            continue;
        }
        let mut wanted = Map::new();
        for edit in taking {
            if let Value::Object(values) = edit.json() {
                wanted.extend(values);
            }
        }
        for (key, wanted) in &wanted {
            let shown = if let Some(set) = wanted.as_bool() {
                // A cell bold by its format has the characters that are in
                // `partial` all the same.
                let shown = match style["partial"][key.as_str()].as_array() {
                    Some(on) => on.iter().any(|at| overlap(range, &at[0], &at[1])),
                    None => style[key.as_str()] == true,
                };
                shown == set
            } else if font[key.as_str()] == MIXED {
                font["runs"].as_array().is_some_and(|runs| {
                    runs.iter()
                        .filter(|run| overlap(range, &run["start"], &run["end"]))
                        .all(|run| same(&run[key.as_str()], wanted))
                })
            } else {
                same(&font[key.as_str()], wanted)
            };
            ensure!(
                shown,
                "characters {} to {} are to show {key} {wanted}; the font read back is {font}, the style {style}",
                range.start,
                range.end
            );
        }
    }
    Ok(())
}

/// Whether two element fonts agree on every editable property.
pub fn same_font(a: &Value, b: &Value) -> bool {
    PROPERTIES.iter().all(|key| same(&a[*key], &b[*key]))
}

/// The colours and fonts of a document theme (`a:theme`).
#[derive(Clone, Debug, Default)]
pub struct Theme {
    colors: BTreeMap<String, String>,
    /// Latin and East Asian typefaces of the major (headings) and minor (body) fonts.
    major: (Option<String>, Option<String>),
    minor: (Option<String>, Option<String>),
}

impl Theme {
    pub fn parse(xml: &str) -> Result<Self> {
        let doc = Document::parse(xml)?;
        let mut theme = Self::default();
        if let Some(scheme) = doc
            .descendants()
            .find(|n| n.has_tag_name((DRAWING, "clrScheme")))
        {
            for slot in scheme.children().filter(Node::is_element) {
                let color = slot.children().find(Node::is_element).and_then(|c| {
                    match c.tag_name().name() {
                        "srgbClr" => c.attribute("val"),
                        "sysClr" => c.attribute("lastClr"),
                        _ => None,
                    }
                });
                if let Some(color) = color.and_then(hex_rgb) {
                    theme
                        .colors
                        .insert(slot.tag_name().name().to_owned(), color);
                }
            }
        }
        let typefaces = |name: &str| -> (Option<String>, Option<String>) {
            let Some(font) = doc.descendants().find(|n| n.has_tag_name((DRAWING, name))) else {
                return (None, None);
            };
            let face = |tag: &str| {
                font.children()
                    .find(|n| n.has_tag_name((DRAWING, tag)))
                    .and_then(|n| n.attribute("typeface"))
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
            };
            // An empty East Asian typeface leaves the choice to the script; the
            // documents ARP reads are Japanese.
            let east_asian = face("ea").or_else(|| {
                font.children()
                    .find(|n| {
                        n.has_tag_name((DRAWING, "font")) && n.attribute("script") == Some("Jpan")
                    })
                    .and_then(|n| n.attribute("typeface"))
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
            });
            (face("latin"), east_asian)
        };
        theme.major = typefaces("majorFont");
        theme.minor = typefaces("minorFont");
        Ok(theme)
    }

    /// The colour of a theme slot (`dk1`, `lt1`, …, `accent6`, `hlink`, `folHlink`).
    pub fn color(&self, slot: &str) -> Option<&str> {
        self.colors.get(slot).map(String::as_str)
    }

    /// A typeface, resolving the theme references `+mj-lt`, `+mn-ea` and so on.
    pub fn typeface(&self, face: &str) -> Option<String> {
        let (scheme, script) = match face {
            "+mj-lt" => (&self.major, false),
            "+mj-ea" => (&self.major, true),
            "+mn-lt" => (&self.minor, false),
            "+mn-ea" => (&self.minor, true),
            "+mj-cs" | "+mn-cs" => return None,
            "" => return None,
            face => return Some(face.to_owned()),
        };
        if script {
            scheme.1.clone()
        } else {
            scheme.0.clone()
        }
    }

    /// The major (`true`) or minor theme font for a run.
    pub fn font(&self, major: bool) -> RunFont {
        let scheme = if major { &self.major } else { &self.minor };
        RunFont {
            latin: scheme.0.clone(),
            east_asian: scheme.1.clone(),
            ..RunFont::default()
        }
    }
}

/// `text` as a colour of `RRGGBB` in capitals; none unless it is six
/// hexadecimal digits. Colours are written into pages and compared as they
/// are, so what a document names as one is taken only in this form.
pub fn hex_rgb(text: &str) -> Option<String> {
    (text.len() == 6 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_uppercase())
}

/// The colour of an `AARRGGBB` or `RRGGBB` value: its last six digits.
pub fn argb_rgb(argb: &str) -> Option<String> {
    hex_rgb(argb.get(argb.len().checked_sub(6)?..)?)
}

fn rgb_components(rgb: &str) -> Option<[f64; 3]> {
    if rgb.len() != 6 {
        return None;
    }
    let channel = |i: usize| {
        u8::from_str_radix(&rgb[i..i + 2], 16)
            .ok()
            .map(|v| f64::from(v) / 255.0)
    };
    Some([channel(0)?, channel(2)?, channel(4)?])
}

fn rgb_hex([r, g, b]: [f64; 3]) -> String {
    let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("{:02X}{:02X}{:02X}", channel(r), channel(g), channel(b))
}

fn to_hsl([r, g, b]: [f64; 3]) -> [f64; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f64::EPSILON {
        return [0.0, 0.0, l];
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    [h, s, l]
}

fn from_hsl([h, s, l]: [f64; 3]) -> [f64; 3] {
    if s == 0.0 {
        return [l, l, l];
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0)]
}

/// An Excel or Word theme colour with a tint (`tint`, -1 to 1) applied to
/// its luminance, as Office does.
pub fn tinted(rgb: &str, tint: f64) -> String {
    let Some(components) = rgb_components(rgb) else {
        return rgb.to_owned();
    };
    if tint == 0.0 {
        return rgb.to_ascii_uppercase();
    }
    let [h, s, l] = to_hsl(components);
    let l = if tint < 0.0 {
        l * (1.0 + tint)
    } else {
        l * (1.0 - tint) + tint
    };
    rgb_hex(from_hsl([h, s, l.clamp(0.0, 1.0)]))
}

/// Word's `themeShade` and `themeTint` (hexadecimal 00–FF): a shade darkens
/// and a tint lightens the theme colour's luminance.
pub fn word_theme_color(rgb: &str, tint: Option<&str>, shade: Option<&str>) -> String {
    let ratio = |value: Option<&str>| {
        value
            .and_then(|v| u8::from_str_radix(v, 16).ok())
            .map(|v| f64::from(v) / 255.0)
    };
    match (ratio(tint), ratio(shade)) {
        (_, Some(shade)) => tinted(rgb, shade - 1.0),
        (Some(tint), None) => tinted(rgb, 1.0 - tint),
        (None, None) => rgb.to_ascii_uppercase(),
    }
}

fn linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn gamma(c: f64) -> f64 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// How DrawingML colours resolve in a part: the theme, the colour map from
/// the scheme names text uses (`tx1`, `bg1`, …) to theme slots, and the
/// colour a shape style supplies for `phClr`.
pub struct ColorContext<'a> {
    pub theme: Option<&'a Theme>,
    pub map: &'a BTreeMap<String, String>,
    pub placeholder: Option<&'a Color>,
}

/// The default colour map (`p:clrMap`) of Office documents.
pub fn default_color_map() -> BTreeMap<String, String> {
    [
        ("bg1", "lt1"),
        ("tx1", "dk1"),
        ("bg2", "lt2"),
        ("tx2", "dk2"),
    ]
    .into_iter()
    .chain(
        [
            "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink",
        ]
        .map(|slot| (slot, slot)),
    )
    .map(|(name, slot)| (name.to_owned(), slot.to_owned()))
    .collect()
}

/// The colour of a DrawingML colour element (`a:srgbClr`, `a:schemeClr`, …)
/// with its modifiers (`lumMod`, `lumOff`, `tint`, `shade`, …) applied.
pub fn drawing_color(node: Node<'_, '_>, context: &ColorContext<'_>) -> Option<Color> {
    let val = node.attribute("val");
    let (rgb, theme) = match node.tag_name().name() {
        "srgbClr" => (hex_rgb(val?)?, None),
        "sysClr" => (hex_rgb(node.attribute("lastClr")?)?, None),
        "schemeClr" if val == Some("phClr") => match context.placeholder? {
            Color::Rgb { rgb, theme } => (rgb.clone(), theme.clone()),
            Color::Auto => return Some(Color::Auto),
        },
        "schemeClr" => {
            let name = val?;
            let slot = context.map.get(name).map_or(name, String::as_str);
            (
                context.theme?.color(slot)?.to_owned(),
                Some(slot.to_owned()),
            )
        }
        "prstClr" => (
            match val? {
                "black" => "000000",
                "white" => "FFFFFF",
                "red" => "FF0000",
                "green" => "008000",
                "blue" => "0000FF",
                "yellow" => "FFFF00",
                "gray" => "808080",
                _ => return None,
            }
            .to_owned(),
            None,
        ),
        "scrgbClr" => {
            let percent = |name: &str| -> Option<f64> {
                Some(node.attribute(name)?.parse::<f64>().ok()? / 100_000.0)
            };
            (
                rgb_hex([
                    gamma(percent("r")?),
                    gamma(percent("g")?),
                    gamma(percent("b")?),
                ]),
                None,
            )
        }
        _ => return None,
    };
    let mut components = rgb_components(&rgb)?;
    for modifier in node.children().filter(Node::is_element) {
        let Some(amount) = modifier
            .attribute("val")
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| v / 100_000.0)
        else {
            continue;
        };
        match modifier.tag_name().name() {
            "lumMod" | "lumOff" | "satMod" | "satOff" => {
                let mut hsl = to_hsl(components);
                match modifier.tag_name().name() {
                    "lumMod" => hsl[2] *= amount,
                    "lumOff" => hsl[2] += amount,
                    "satMod" => hsl[1] *= amount,
                    _ => hsl[1] += amount,
                }
                hsl[1] = hsl[1].clamp(0.0, 1.0);
                hsl[2] = hsl[2].clamp(0.0, 1.0);
                components = from_hsl(hsl);
            }
            "shade" => components = components.map(|c| gamma(linear(c) * amount)),
            "tint" => components = components.map(|c| gamma(1.0 - (1.0 - linear(c)) * amount)),
            _ => {}
        }
    }
    Some(Color::Rgb {
        rgb: rgb_hex(components),
        theme,
    })
}

/// The font a DrawingML run property element (`a:rPr`, `a:defRPr`,
/// `a:endParaRPr`) sets.
pub fn drawing_run(properties: Node<'_, '_>, context: &ColorContext<'_>) -> RunFont {
    let face = |tag: &str| {
        properties
            .children()
            .find(|n| n.has_tag_name((DRAWING, tag)))
            .and_then(|n| n.attribute("typeface"))
            .map(|face| match context.theme {
                Some(theme) => theme.typeface(face),
                None => (!face.starts_with('+') && !face.is_empty()).then(|| face.to_owned()),
            })
    };
    let color = properties
        .children()
        .find(|n| n.has_tag_name((DRAWING, "solidFill")))
        .and_then(|fill| fill.children().find(Node::is_element))
        .and_then(|color| drawing_color(color, context));
    RunFont {
        latin: face("latin").flatten(),
        east_asian: face("ea").flatten(),
        size: properties
            .attribute("sz")
            .and_then(|sz| sz.parse::<f64>().ok())
            .map(|sz| sz / 100.0),
        color,
        emphasis: Emphasis {
            italic: properties
                .attribute("i")
                .map(|i| matches!(i, "1" | "true" | "on")),
            underline: properties.attribute("u").map(|u| u != "none"),
            strike: properties.attribute("strike").map(|s| s != "noStrike"),
            // A highlight cannot be turned off below where it is set.
            highlight: properties
                .children()
                .any(|n| n.has_tag_name((DRAWING, "highlight")))
                .then_some(true),
        },
    }
}

/// The font a shape style (`p:style` / `xdr:style`) gives its text through
/// `a:fontRef`: a theme font and a colour.
pub fn style_font(style: Node<'_, '_>, context: &ColorContext<'_>) -> (RunFont, Option<Color>) {
    let Some(reference) = style
        .children()
        .find(|n| n.has_tag_name((DRAWING, "fontRef")))
    else {
        return (RunFont::default(), None);
    };
    let mut font = match (context.theme, reference.attribute("idx")) {
        (Some(theme), Some("major")) => theme.font(true),
        (Some(theme), Some("minor")) => theme.font(false),
        _ => RunFont::default(),
    };
    let color = reference
        .children()
        .find(Node::is_element)
        .and_then(|c| drawing_color(c, context));
    font.color = color.clone();
    (font, color)
}

/// The run properties a DrawingML list style (`a:lstStyle`, `p:titleStyle`, …)
/// gives paragraphs of `level` (1–9) through `a:lvlNpPr/a:defRPr`.
pub fn list_level(list: Option<Node<'_, '_>>, level: usize, context: &ColorContext<'_>) -> RunFont {
    list.and_then(|list| {
        list.children()
            .find(|n| n.has_tag_name((DRAWING, format!("lvl{level}pPr").as_str())))
    })
    .and_then(|level| {
        level
            .children()
            .find(|n| n.has_tag_name((DRAWING, "defRPr")))
    })
    .map(|properties| drawing_run(properties, context))
    .unwrap_or_default()
}

/// The level (1–9) of a DrawingML paragraph, from `a:pPr@lvl` (0–8).
pub fn paragraph_level(paragraph: Node<'_, '_>) -> usize {
    paragraph
        .children()
        .find(|n| n.has_tag_name((DRAWING, "pPr")))
        .and_then(|p| p.attribute("lvl"))
        .and_then(|l| l.parse::<usize>().ok())
        .map_or(1, |l| l.clamp(0, 8) + 1)
}

/// The runs with text of a DrawingML paragraph (`a:r`, `a:fld`), each with
/// the characters it shows of the paragraph's text, which its runs and line
/// breaks (`a:br`, one character) show, counted from `start`; and where that
/// text ends.
pub fn placed_runs<'a, 'input>(
    paragraph: Node<'a, 'input>,
    start: usize,
) -> (Vec<(Node<'a, 'input>, Range<usize>)>, usize) {
    let mut runs = vec![];
    let mut at = start;
    for node in paragraph.descendants() {
        if node.has_tag_name((DRAWING, "t")) {
            let length = node.text().map_or(0, |t| t.chars().count());
            if length > 0
                && let Some(run) = node.parent().filter(|run| {
                    run.has_tag_name((DRAWING, "r")) || run.has_tag_name((DRAWING, "fld"))
                })
            {
                runs.push((run, at..at + length));
            }
            at += length;
        } else if node.has_tag_name((DRAWING, "br")) {
            at += 1;
        }
    }
    (runs, at)
}

/// The runs with text of a DrawingML text body, placed as [`placed_runs`]
/// places them in the text of its paragraphs, a line each.
pub fn body_runs<'a, 'input>(body: Node<'a, 'input>) -> Vec<(Node<'a, 'input>, Range<usize>)> {
    let mut runs = vec![];
    let mut at = 0;
    for (i, paragraph) in body
        .children()
        .filter(|n| n.has_tag_name((DRAWING, "p")))
        .enumerate()
    {
        let (own, end) = placed_runs(paragraph, at + usize::from(i > 0));
        runs.extend(own);
        at = end;
    }
    runs
}

/// The runs with text of a DrawingML paragraph, placed from `start` as
/// [`placed_runs`] places them, with what a run leaves unset from
/// `inherited` for the paragraph's level; the font of its end
/// (`a:endParaRPr`), which an empty paragraph shows; and where its text ends.
pub fn paragraph_runs(
    paragraph: Node<'_, '_>,
    start: usize,
    inherited: &dyn Fn(usize) -> RunFont,
    context: &ColorContext<'_>,
) -> (Vec<TextRun>, RunFont, usize) {
    let base = inherited(paragraph_level(paragraph));
    let (placed, end_at) = placed_runs(paragraph, start);
    let runs = placed
        .into_iter()
        .map(|(run, chars)| TextRun {
            font: run
                .children()
                .find(|n| n.has_tag_name((DRAWING, "rPr")))
                .map(|p| drawing_run(p, context))
                .unwrap_or_default()
                .or(&base),
            bold: false,
            chars,
        })
        .collect();
    let end = paragraph
        .children()
        .find(|n| n.has_tag_name((DRAWING, "endParaRPr")))
        .map(|p| drawing_run(p, context).or(&base))
        .unwrap_or_else(|| base.clone());
    (runs, end, end_at)
}

/// The DrawingML children of run properties in schema order (CT_TextCharacterProperties).
const DRAWING_RUN_ORDER: [&str; 19] = [
    "ln",
    "noFill",
    "solidFill",
    "gradFill",
    "blipFill",
    "pattFill",
    "grpFill",
    "effectLst",
    "effectDag",
    "highlight",
    "uLnTx",
    "uLn",
    "uFillTx",
    "uFill",
    "latin",
    "ea",
    "cs",
    "sym",
    "hlinkClick",
];
const DRAWING_FILLS: [&str; 6] = [
    "noFill",
    "solidFill",
    "gradFill",
    "blipFill",
    "pattFill",
    "grpFill",
];

/// One child element of a property element: its local name and XML.
pub(crate) type Child = (String, String);

/// Inserts `child` before the first child that the schema `order` places after it.
pub(crate) fn insert_ordered(children: &mut Vec<Child>, child: Child, order: &[&str]) {
    let rank = |name: &str| order.iter().position(|n| *n == name).unwrap_or(order.len());
    let own = rank(&child.0);
    let at = children
        .iter()
        .position(|(name, _)| rank(name) > own)
        .unwrap_or(children.len());
    children.insert(at, child);
}

/// The children of `element` in `source` with their names.
pub(crate) fn children_of(source: &str, element: Node<'_, '_>) -> Vec<Child> {
    element
        .children()
        .filter(Node::is_element)
        .map(|c| (c.tag_name().name().to_owned(), source[c.range()].to_owned()))
        .collect()
}

/// The qualified tag name of an element in `source`, such as `a:rPr`.
pub fn qualified_name<'a>(source: &'a str, element: Node<'_, '_>) -> &'a str {
    source[element.range()][1..]
        .split([' ', '\t', '\r', '\n', '/', '>'])
        .next()
        .unwrap_or("")
}

/// The namespace prefix of a qualified name with its colon (`a:`), or nothing.
pub fn prefix_of(name: &str) -> &str {
    name.rfind(':').map_or("", |at| &name[..=at])
}

/// Escapes text for an XML attribute value; line breaks and tabs go by their
/// numbers, as a reader takes them for spaces when they stand as they are.
pub fn attribute_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
        .replace('\t', "&#9;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
}

/// The opening tag of `element` without its closing `>` or `/>`.
pub(crate) fn opening_tag<'a>(source: &'a str, element: Node<'_, '_>) -> Result<&'a str> {
    let raw = &source[element.range()];
    let end = raw.find('>').context("invalid XML element")?;
    Ok(raw[..end].trim_end_matches('/').trim_end())
}

/// `opening` (an opening tag without its end) with attribute `name` removed.
pub(crate) fn without_attribute(opening: &str, name: &str) -> Result<String> {
    let pattern = regex::Regex::new(&format!(
        r#"\s+{}\s*=\s*(?:"[^"]*"|'[^']*')"#,
        regex::escape(name)
    ))?;
    Ok(pattern.replace(opening, "").into_owned())
}

/// DrawingML run properties (`a:rPr`, `a:endParaRPr`, `a:defRPr`) with `edit`
/// applied. `element` is the existing properties, or `None` to create `tag`
/// (in the namespace prefix `prefix`) for a run that has none.
pub fn edited_drawing_run(
    source: &str,
    element: Option<Node<'_, '_>>,
    tag: &str,
    prefix: &str,
    edit: &FontEdit,
) -> Result<String> {
    let (mut opening, mut children, name) = match element {
        Some(element) => (
            opening_tag(source, element)?.to_owned(),
            children_of(source, element),
            qualified_name(source, element).to_owned(),
        ),
        None => (format!("<{prefix}{tag}"), vec![], format!("{prefix}{tag}")),
    };
    if let Some(size) = edit.size {
        opening = format!(
            "{} sz=\"{}\"",
            without_attribute(&opening, "sz")?,
            (size * 100.0).round() as i64
        );
    }
    for (attribute, mark, on, off) in [
        ("b", edit.bold, "1", "0"),
        ("i", edit.italic, "1", "0"),
        ("u", edit.underline, "sng", "none"),
        ("strike", edit.strike, "sngStrike", "noStrike"),
    ] {
        if let Some(set) = mark {
            opening = format!(
                "{} {attribute}=\"{}\"",
                without_attribute(&opening, attribute)?,
                if set { on } else { off }
            );
        }
    }
    let prefix = prefix_of(&name).to_owned();
    if let Some(color) = &edit.color {
        ensure!(
            color != AUTO,
            "shape and slide text has no automatic color; give the color as RRGGBB"
        );
        children.retain(|(child, _)| !DRAWING_FILLS.contains(&child.as_str()));
        let fill =
            format!("<{prefix}solidFill><{prefix}srgbClr val=\"{color}\"/></{prefix}solidFill>");
        insert_ordered(
            &mut children,
            ("solidFill".into(), fill),
            &DRAWING_RUN_ORDER,
        );
    }
    for (key, value) in [("latin", &edit.latin), ("ea", &edit.east_asian)] {
        if let Some(face) = value {
            children.retain(|(child, _)| child != key);
            insert_ordered(
                &mut children,
                (
                    key.into(),
                    format!("<{prefix}{key} typeface=\"{}\"/>", attribute_text(face)),
                ),
                &DRAWING_RUN_ORDER,
            );
        }
    }
    if children.is_empty() {
        return Ok(format!("{opening}/>"));
    }
    let content: String = children.into_iter().map(|(_, xml)| xml).collect();
    Ok(format!("{opening}>{content}</{name}>"))
}

/// Excel font properties (`font` in styles, `rPr` of rich text) with `edit`
/// applied. Their children may come in any order; Excel has one font name
/// (`name_tag`: `name` or `rFont`), so `latin` and `east_asian` must agree.
pub fn edited_excel_font(
    source: &str,
    element: Node<'_, '_>,
    name_tag: &str,
    edit: &FontEdit,
) -> Result<String> {
    let name = qualified_name(source, element).to_owned();
    let prefix = prefix_of(&name).to_owned();
    let opening = opening_tag(source, element)?;
    let mut children = children_of(source, element);
    if let Some(face) = excel_name(edit)? {
        children.retain(|(child, _)| child != name_tag && child != "scheme");
        children.push((
            name_tag.into(),
            format!("<{prefix}{name_tag} val=\"{}\"/>", attribute_text(&face)),
        ));
    }
    if let Some(size) = edit.size {
        children.retain(|(child, _)| child != "sz");
        children.push((
            "sz".into(),
            format!("<{prefix}sz val=\"{}\"/>", size_value(size)),
        ));
    }
    if let Some(color) = &edit.color {
        children.retain(|(child, _)| child != "color");
        if color != AUTO {
            children.push((
                "color".into(),
                format!("<{prefix}color rgb=\"FF{color}\"/>"),
            ));
        }
    }
    for (tag, mark) in [
        ("b", edit.bold),
        ("i", edit.italic),
        ("u", edit.underline),
        ("strike", edit.strike),
    ] {
        if let Some(set) = mark {
            children.retain(|(child, _)| child != tag);
            if set {
                children.push((tag.into(), format!("<{prefix}{tag}/>")));
            }
        }
    }
    if children.is_empty() {
        return Ok(format!("{opening}/>"));
    }
    let content: String = children.into_iter().map(|(_, xml)| xml).collect();
    Ok(format!("{opening}>{content}</{name}>"))
}

/// The one font name an Excel font takes from `edit`.
pub fn excel_name(edit: &FontEdit) -> Result<Option<String>> {
    match (&edit.latin, &edit.east_asian) {
        (None, None) => Ok(None),
        (Some(latin), Some(east_asian)) if latin == east_asian => Ok(Some(latin.clone())),
        _ => {
            bail!("Excel has one font name for all text; set latin and east_asian to the same name")
        }
    }
}

/// Refuses a size larger than Excel gives text.
pub fn ensure_excel_size(edit: &FontEdit) -> Result<()> {
    ensure!(
        edit.size.is_none_or(|size| size <= 409.0),
        "Excel font size must be 1 to 409 points"
    );
    Ok(())
}

/// The CSS families of a PDF font's names, each also as a viewer names the
/// font: PDF writes `MS-PGothic` and `Arial,Bold` for what a system calls
/// `MS PGothic` and `Arial`.
pub fn pdf_css_families(font: &Value) -> String {
    let mut names: Vec<String> = vec![];
    for name in [&font["latin"], &font["east_asian"]]
        .into_iter()
        .filter_map(Value::as_str)
    {
        let base = name.split(',').next().unwrap_or(name);
        for candidate in [base.to_owned(), base.replace('-', " ")] {
            // A name is written into a style: what would end the name, the
            // declaration or the attribute is left out.
            let candidate: String = candidate
                .chars()
                .filter(|c| !c.is_control() && !"'\\<>\";{}".contains(*c))
                .collect();
            if !names.contains(&candidate) {
                names.push(candidate);
            }
        }
    }
    if names.is_empty() {
        return String::new();
    }
    let quoted: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
    format!("font-family:{},sans-serif;", quoted.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_font_names_are_also_given_as_systems_name_them() {
        assert_eq!(
            pdf_css_families(&json!({"latin":"MS-PGothic","east_asian":"Arial,Bold"})),
            "font-family:'MS-PGothic','MS PGothic','Arial',sans-serif;"
        );
        // What would end the name or the declaration is left out of a name.
        assert_eq!(
            pdf_css_families(&json!({"latin":"A';\ncursor:url(//x){}\"<b>"})),
            "font-family:'Acursor:url(//x)b',sans-serif;"
        );
    }

    #[test]
    fn colours_are_six_hexadecimal_digits() {
        assert_eq!(hex_rgb("a1b2c3").as_deref(), Some("A1B2C3"));
        assert_eq!(argb_rgb("FFa1b2c3").as_deref(), Some("A1B2C3"));
        for text in ["", "A1B2C", "A1B2C3D", "\"><!--", "ééé", "ééééa", "GGGGGG"] {
            assert_eq!(hex_rgb(text), None, "{text}");
        }
        // The last six of a longer value are taken, where they are digits.
        for text in ["", "A1B2C", "FF\"><!--", "ééé", "ééééa", "FFGGGGGG"] {
            assert_eq!(argb_rgb(text), None, "{text}");
        }
    }

    /// Runs of `fonts`, each showing as many characters as it says, after
    /// one another.
    fn placed(fonts: &[(RunFont, usize)]) -> Vec<TextRun> {
        let mut at = 0;
        fonts
            .iter()
            .map(|(font, length)| {
                at += length;
                TextRun {
                    font: font.clone(),
                    bold: false,
                    chars: at - length..at,
                }
            })
            .collect()
    }

    #[test]
    fn element_fonts_report_disagreeing_runs_as_mixed() {
        let run = |latin: &str, size: f64, color: &str| RunFont {
            latin: Some(latin.into()),
            east_asian: Some("游ゴシック".into()),
            size: Some(size),
            color: Some(Color::rgb(color)),
            ..RunFont::default()
        };
        let font = element_font(
            &placed(&[
                (run("Arial", 11.0, "FF0000"), 2),
                (run("Arial", 12.0, "FF0000"), 3),
            ]),
            &RunFont::default(),
        );
        assert_eq!(
            font,
            json!({"latin":"Arial","east_asian":"游ゴシック","size":"mixed","color":"FF0000",
                "runs":[{"start":0,"end":2,"size":11},{"start":2,"end":5,"size":12}]})
        );
        // A run whose colour cannot be resolved gives none; theme slots go
        // with the colours, and runs next to each other showing the same
        // values are one.
        let themed = RunFont {
            color: Some(Color::Rgb {
                rgb: "4472C4".into(),
                theme: Some("accent1".into()),
            }),
            ..RunFont::default()
        };
        let font = element_font(
            &placed(&[
                (themed.clone(), 1),
                (themed.clone(), 1),
                (RunFont::default(), 1),
                (run("Arial", 11.0, "FF0000"), 2),
                (themed, 1),
            ]),
            &RunFont::default(),
        );
        assert_eq!(font["color"], MIXED);
        assert_eq!(
            font["runs"],
            json!([
                {"start":0,"end":2,"color":"4472C4","color_theme":"accent1"},
                {"start":3,"end":5,"latin":"Arial","east_asian":"游ゴシック","size":11,
                    "color":"FF0000"},
                {"start":5,"end":6,"color":"4472C4","color_theme":"accent1"}
            ])
        );
        // What an edit sets every run shows.
        let edited = FontEdit::parse(&json!({"color":"auto","size":12}))
            .unwrap()
            .applied(&font);
        assert_eq!(
            edited["runs"],
            json!([{"start":3,"end":5,"latin":"Arial","east_asian":"游ゴシック"}])
        );
        let edited = FontEdit::parse(&json!({"latin":"A","east_asian":"A"}))
            .unwrap()
            .applied(&edited);
        assert!(edited.get("runs").is_none());
        let empty = element_font(&[], &run("Calibri", 10.5, "000000"));
        assert_eq!(empty["size"], 10.5);
        assert_eq!(
            element_font(&placed(&[(RunFont::default(), 1)]), &RunFont::default())["latin"],
            Value::Null
        );
        // A run whose characters are not placed counts toward what the
        // runs agree on, but shows its values nowhere.
        let unplaced = element_font(
            &[
                TextRun {
                    font: run("Arial", 11.0, "FF0000"),
                    ..TextRun::default()
                },
                placed(&[(run("Arial", 12.0, "FF0000"), 2)]).remove(0),
            ],
            &RunFont::default(),
        );
        assert_eq!(unplaced["size"], MIXED);
        assert_eq!(unplaced["runs"], json!([{"start":0,"end":2,"size":12}]));
    }

    #[test]
    fn marks_only_some_runs_show_are_partial_where_they_show() {
        let marked = |italic: bool, strike: bool| RunFont {
            emphasis: Emphasis {
                italic: Some(italic),
                strike: Some(strike),
                ..Emphasis::default()
            },
            ..RunFont::default()
        };
        let mut runs = placed(&[
            (marked(true, false), 1),
            (marked(true, true), 2),
            (marked(true, false), 1),
            (marked(true, true), 1),
        ]);
        runs[0].bold = true;
        runs[1].bold = true;
        let emphasis = element_emphasis(&runs, &RunFont::default());
        let mut style = json!({"bold":false});
        emphasis.mark(&mut style);
        assert_eq!(
            style,
            json!({"bold":false,"italic":true,
                "partial":{"bold":[[0,3]],"strike":[[1,3],[4,5]]}})
        );
        // A shape's text records no bold; a cell bold by its format stays so
        // and names the characters that are.
        assert_eq!(
            emphasis.style(),
            Some(json!({"italic":true,"partial":{"strike":[[1,3],[4,5]]}}))
        );
        let mut bold = json!({"bold":true});
        emphasis.mark(&mut bold);
        assert_eq!(
            bold,
            json!({"bold":true,"italic":true,
                "partial":{"bold":[[0,3]],"strike":[[1,3],[4,5]]}})
        );
        // Runs all written bold make the text bold.
        for run in &mut runs {
            run.bold = true;
        }
        let mut style = json!({"bold":false});
        element_emphasis(&runs, &RunFont::default()).mark(&mut style);
        assert_eq!(style["bold"], true);
        assert!(style["partial"].get("bold").is_none());
        assert_eq!(element_emphasis(&[], &RunFont::default()).style(), None);
        assert_eq!(
            element_emphasis(&[], &marked(true, false)).style(),
            Some(json!({"italic":true}))
        );
        assert_eq!(
            [
                Share::of(0, 3),
                Share::of(2, 3),
                Share::of(3, 3),
                Share::of(0, 0)
            ],
            [Share::None, Share::Some, Share::Every, Share::None]
        );
    }

    #[test]
    fn theme_colors_resolve_tints_and_drawing_modifiers() {
        assert_eq!(tinted("4472C4", 0.0), "4472C4");
        assert_eq!(tinted("000000", 0.5), "808080");
        assert_eq!(tinted("FFFFFF", -0.5), "808080");
        let theme = Theme::parse(&format!(
            r#"<a:theme xmlns:a="{DRAWING}"><a:themeElements><a:clrScheme name="x"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme><a:fontScheme name="x"><a:majorFont><a:latin typeface="Aptos Display"/><a:ea typeface=""/><a:font script="Jpan" typeface="游ゴシック Light"/></a:majorFont><a:minorFont><a:latin typeface="Aptos"/><a:ea typeface="游明朝"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#
        ))
        .unwrap();
        assert_eq!(
            theme.typeface("+mj-ea").as_deref(),
            Some("游ゴシック Light")
        );
        assert_eq!(theme.typeface("+mn-ea").as_deref(), Some("游明朝"));
        let map = default_color_map();
        let context = ColorContext {
            theme: Some(&theme),
            map: &map,
            placeholder: None,
        };
        let xml = format!(
            r#"<a:rPr xmlns:a="{DRAWING}" sz="1050"><a:solidFill><a:schemeClr val="tx1"><a:lumMod val="50000"/><a:lumOff val="50000"/></a:schemeClr></a:solidFill><a:latin typeface="+mn-lt"/></a:rPr>"#
        );
        let doc = Document::parse(&xml).unwrap();
        let font = drawing_run(doc.root_element(), &context);
        assert_eq!(font.size, Some(10.5));
        assert_eq!(font.latin.as_deref(), Some("Aptos"));
        assert_eq!(
            font.color,
            Some(Color::Rgb {
                rgb: "808080".into(),
                theme: Some("dk1".into())
            })
        );
    }

    #[test]
    fn drawing_run_edits_keep_schema_order_and_other_properties() {
        let xml = format!(
            r#"<a:p xmlns:a="{DRAWING}"><a:rPr lang="ja-JP" sz="1100" b="1"><a:ln w="1"/><a:solidFill><a:schemeClr val="lt1"/></a:solidFill><a:ea typeface="游ゴシック"/><a:hlinkClick r:id="x" xmlns:r="r"/></a:rPr></a:p>"#
        );
        let doc = Document::parse(&xml).unwrap();
        let rpr = doc.root_element().first_element_child().unwrap();
        let edit = FontEdit {
            latin: Some("Arial".into()),
            size: Some(14.0),
            color: Some("FF0000".into()),
            ..FontEdit::default()
        };
        let edited = edited_drawing_run(&xml, Some(rpr), "rPr", "a:", &edit).unwrap();
        assert_eq!(
            edited,
            r#"<a:rPr lang="ja-JP" b="1" sz="1400"><a:ln w="1"/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:latin typeface="Arial"/><a:ea typeface="游ゴシック"/><a:hlinkClick r:id="x" xmlns:r="r"/></a:rPr>"#
        );
        let created = edited_drawing_run(
            "",
            None,
            "rPr",
            "a:",
            &FontEdit {
                size: Some(9.5),
                ..FontEdit::default()
            },
        )
        .unwrap();
        assert_eq!(created, r#"<a:rPr sz="950"/>"#);
    }

    #[test]
    fn excel_font_edits_replace_name_size_and_color() {
        let xml = r#"<font><b/><sz val="11"/><color theme="1"/><name val="游ゴシック"/><family val="3"/><charset val="128"/><scheme val="minor"/></font>"#;
        let doc = Document::parse(xml).unwrap();
        let edit = FontEdit {
            latin: Some("Arial".into()),
            east_asian: Some("Arial".into()),
            size: Some(10.5),
            color: Some("1F3864".into()),
            ..FontEdit::default()
        };
        assert_eq!(
            edited_excel_font(xml, doc.root_element(), "name", &edit).unwrap(),
            r#"<font><b/><family val="3"/><charset val="128"/><name val="Arial"/><sz val="10.5"/><color rgb="FF1F3864"/></font>"#
        );
        assert!(
            excel_name(&FontEdit {
                latin: Some("Arial".into()),
                ..FontEdit::default()
            })
            .is_err()
        );
    }

    #[test]
    fn font_edits_parse_only_editable_single_values() {
        assert!(FontEdit::parse(&json!({})).is_err());
        assert!(FontEdit::parse(&json!({"size":"mixed"})).is_err());
        assert!(FontEdit::parse(&json!({"color":"ff0000"})).is_err());
        assert!(FontEdit::parse(&json!({"color_theme":"accent1"})).is_err());
        let edit = FontEdit::parse(&json!({"size":12,"color":"auto"})).unwrap();
        assert_eq!(edit.json(), json!({"size":12,"color":"auto"}));
        let font = json!({"latin":"A","east_asian":"B","size":11,"color":"4472C4","color_theme":"accent1"});
        assert_eq!(
            edit.applied(&font),
            json!({"latin":"A","east_asian":"B","size":12,"color":"auto"})
        );
        let between = FontEdit::between(
            &font,
            &json!({"latin":"A","east_asian":"B","size":11.0,"color":"FF0000"}),
        )
        .unwrap();
        assert_eq!(between.json(), json!({"color":"FF0000"}));
    }
}
