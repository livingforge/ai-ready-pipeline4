//! What the cells of the worksheets carry (links, notes, data validations,
//! conditional formats and tables) while operations change it, one after another. A
//! worksheet and the parts of its notes are read once: each operation finds
//! what meets its range by an index and changes what is held here, and the
//! parts are written once, when all are applied or something else needs them.
//! A script gives hundreds of operations to one sheet, so nothing here goes
//! over the whole sheet for each.
use super::cell_objects::{
    Writing, bounds, insert_member, meets, member_place, prefix_of, subtract, xml_text,
};
use super::made_tables::{SheetFilter, Tables};
use super::rules::{formula_places, from_corner};
use super::*;
use foldhash::{HashMap, HashSet};
use std::ops::Range;

pub(super) const HYPERLINK: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
const COMMENTS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
const VML_DRAWING: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/vmlDrawing";
const STYLES: &str = "xl/styles.xml";

/// The edits of a text: what each range becomes.
type Edits = Vec<(Range<usize>, String)>;

/// `text` with `edits`; one adding at a place goes before one replacing what
/// starts there.
fn edited(text: &str, mut edits: Edits, what: &str) -> Result<String> {
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    splice(text, edits, what)
}

// ---------------------------------------------------------------- places

/// Ranges by their first rows, so that those meeting a range are found
/// without going over all. They are apart by height: those of class `k` reach
/// less than 2^k rows below their first, so one whole column among single
/// cells does not have the search start at the top of the sheet.
#[derive(Default)]
pub(super) struct Placed {
    classes: BTreeMap<u32, BTreeMap<(u32, usize), Area>>,
}

impl Placed {
    fn class(area: Area) -> u32 {
        let (_, _, first, last) = bounds(area);
        u32::BITS - last.saturating_sub(first).leading_zeros()
    }

    /// Adds `area` under `id`, which no other range has.
    pub(super) fn add(&mut self, id: usize, area: Area) {
        self.classes
            .entry(Self::class(area))
            .or_default()
            .insert((bounds(area).2, id), area);
    }

    pub(super) fn remove(&mut self, id: usize, area: Area) {
        if let Some(ranges) = self.classes.get_mut(&Self::class(area)) {
            ranges.remove(&(bounds(area).2, id));
        }
    }

    fn around(&self, area: Area) -> impl Iterator<Item = usize> + '_ {
        let (_, _, first, last) = bounds(area);
        self.classes
            .iter()
            .flat_map(move |(class, ranges)| {
                let reach = (1u32 << class) - 1;
                ranges.range((first.saturating_sub(reach), 0)..=(last, usize::MAX))
            })
            .filter(move |(_, other)| meets(**other, area))
            .map(|((_, id), _)| *id)
    }

    /// The ranges sharing a cell with `area`, in the order of their IDs.
    pub(super) fn meeting(&self, area: Area) -> Vec<usize> {
        let mut found: Vec<usize> = self.around(area).collect();
        found.sort_unstable();
        found
    }

    /// Whether a range shares a cell with `area`.
    pub(super) fn meets(&self, area: Area) -> bool {
        self.around(area).next().is_some()
    }
}

/// The error of the first range that could not be read, which refuses what
/// clears cells.
fn ensure_readable(unreadable: Option<&String>) -> Result<()> {
    unreadable.map_or(Ok(()), |text| Area::parse(text).map(drop))
}

/// The cells `area` shares with `other`, which it meets.
fn shared(area: Area, other: Area) -> Area {
    let ((a0, a1, a2, a3), (b0, b1, b2, b3)) = (bounds(area), bounds(other));
    Area {
        columns: Some((a0.max(b0), a1.min(b1))),
        rows: Some((a2.max(b2), a3.min(b3))),
    }
}

/// The cells `area` shares with the cells `source`, where a copy of those put
/// at the top left of `target` has them.
pub(super) fn pasted(area: Area, source: Area, target: Area) -> Result<Area> {
    let (down, right) = away(source, target);
    shifted(shared(area, source), down, right)
}

/// How many rows down and columns right of `source` `target` starts.
fn away(source: Area, target: Area) -> (i64, i64) {
    (
        i64::from(target.first_row()) - i64::from(source.first_row()),
        i64::from(target.first_column()) - i64::from(source.first_column()),
    )
}

/// The cells of `area` `down` rows and `right` columns away.
fn shifted(area: Area, down: i64, right: i64) -> Result<Area> {
    let (c0, c1, r0, r1) = bounds(area);
    let shift = |value: u32, by: i64| -> Result<u32> {
        u32::try_from(i64::from(value) + by).context("copied place outside the sheet")
    };
    Ok(Area {
        columns: Some((shift(c0, right)?, shift(c1, right)?)),
        rows: Some((shift(r0, down)?, shift(r1, down)?)),
    })
}

// ---------------------------------------------------------------- lists

/// An element listing others.
struct List {
    range: Range<usize>,
    /// Where its next member goes; none when it is written closed (`<a/>`).
    end: Option<usize>,
}

impl List {
    fn read(text: &str, node: Node<'_, '_>) -> Result<Self> {
        let range = node.range();
        let raw = &text[range.clone()];
        let end = if raw.trim_end().ends_with("/>") {
            None
        } else {
            let close = raw
                .rfind("</")
                .with_context(|| format!("invalid {}", node.tag_name().name()))?;
            Some(range.start + close)
        };
        Ok(Self { range, end })
    }
}

/// The edit adding `members` to `list`, or a new list, which `whole` makes of
/// them, in the place of a closed one or at `place`.
fn add_members(
    list: Option<&List>,
    place: usize,
    members: String,
    whole: impl FnOnce(&str) -> String,
) -> Option<(Range<usize>, String)> {
    if members.is_empty() {
        return None;
    }
    Some(match list {
        Some(List { end: Some(end), .. }) => (*end..*end, members),
        Some(List { range, end: None }) => (range.clone(), whole(&members)),
        None => (place..place, whole(&members)),
    })
}

// ---------------------------------------------------------------- relationships

/// An element of a part, by where it is.
enum Held {
    Read(Range<usize>),
    /// Its place among those added.
    Added(usize),
}

/// The relationships of a worksheet while links and tables take and leave
/// them.
pub(super) struct Relations {
    part: String,
    text: String,
    by_id: HashMap<String, Held>,
    /// What each ID leads to, as the relationship writes it.
    targets: HashMap<String, String>,
    /// Whether one has no ID, so that none can be added.
    unnamed: bool,
    /// The numbers of the IDs `rId<n>` below `next` that are free again.
    freed: BTreeSet<u32>,
    next: u32,
    edits: Edits,
    added: Vec<Option<String>>,
}

impl Relations {
    fn read(writing: &Writing<'_>, part: &str) -> Result<Self> {
        let part = relationships_part(part)?;
        let text = writing
            .text(&part)?
            .unwrap_or_else(|| format!(r#"<Relationships xmlns="{PKG_REL}"></Relationships>"#));
        let mut by_id = HashMap::default();
        let mut targets = HashMap::default();
        let mut unnamed = false;
        let doc = xml(text.as_bytes())?;
        ensure!(
            doc.root_element().has_tag_name((PKG_REL, "Relationships")),
            "invalid relationships part"
        );
        for node in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
        {
            let Some(id) = node.attribute("Id") else {
                unnamed = true;
                continue;
            };
            if !by_id.contains_key(id) {
                by_id.insert(id.to_owned(), Held::Read(node.range()));
                if let Some(target) = node.attribute("Target") {
                    targets.insert(id.to_owned(), target.to_owned());
                }
            }
        }
        drop(doc);
        Ok(Self {
            part,
            text,
            by_id,
            targets,
            unnamed,
            freed: BTreeSet::new(),
            next: 1,
            edits: vec![],
            added: vec![],
        })
    }

    /// Adds a relationship of `kind` to `target` under the first free ID;
    /// `external` targets leave the package.
    pub(super) fn add(&mut self, kind: &str, target: &str, external: bool) -> Result<String> {
        ensure!(!self.unnamed, "relationship ID missing");
        let number = match self.freed.pop_first() {
            Some(number) => number,
            None => {
                while self.by_id.contains_key(&format!("rId{}", self.next)) {
                    self.next += 1;
                }
                self.next += 1;
                self.next - 1
            }
        };
        let id = format!("rId{number}");
        self.by_id.insert(id.clone(), Held::Added(self.added.len()));
        self.targets.insert(id.clone(), target.to_owned());
        let mode = if external {
            r#"TargetMode="External" "#
        } else {
            ""
        };
        self.added.push(Some(format!(
            r#"<Relationship {mode}Id="{id}" Type="{}" Target="{}"/>"#,
            xml_attr(kind),
            xml_attr(target)
        )));
        Ok(id)
    }

    fn remove(&mut self, id: &str) {
        self.targets.remove(id);
        match self.by_id.remove(id) {
            Some(Held::Read(range)) => self.edits.push((range, String::new())),
            Some(Held::Added(index)) => self.added[index] = None,
            None => return,
        }
        if let Some(number) = id
            .strip_prefix("rId")
            .and_then(|number| number.parse::<u32>().ok())
            .filter(|number| *number < self.next && format!("rId{number}") == id)
        {
            self.freed.insert(number);
        }
    }

    fn write(self, writing: &mut Writing<'_>) -> Result<()> {
        let mut edits = self.edits;
        let added: String = self.added.into_iter().flatten().collect();
        if !added.is_empty() {
            let end = self
                .text
                .rfind("</")
                .context("relationships root has no closing tag")?;
            edits.push((end..end, added));
        }
        if !edits.is_empty() {
            writing.set(&self.part, edited(&self.text, edits, "relationships")?);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- links

enum Element {
    Read(Range<usize>),
    Added(String),
}

struct Link {
    element: Element,
    area: Option<Area>,
    location: Option<String>,
    tooltip: Option<String>,
    relationship: Option<String>,
    gone: bool,
}

/// The links of a worksheet.
#[derive(Default)]
struct Links {
    items: Vec<Link>,
    placed: Placed,
    unreadable: Option<String>,
    list: Option<List>,
    /// How many links the list holds.
    left: usize,
    /// The list that went with its last link.
    dropped: Option<Range<usize>>,
}

impl Links {
    fn read(text: &str, root: Node<'_, '_>) -> Result<Self> {
        let mut links = Self::default();
        let Some(list) = child(root, "hyperlinks") else {
            return Ok(links);
        };
        for node in list
            .children()
            .filter(|n| n.has_tag_name((NS, "hyperlink")))
        {
            let range = node.attribute("ref").unwrap_or_default().trim();
            let area = match Area::parse(range) {
                Ok(area) => Some(area),
                Err(_) => {
                    // A link over no cells is met by no range.
                    if !range.is_empty() {
                        links.unreadable.get_or_insert_with(|| range.to_owned());
                    }
                    None
                }
            };
            links.push(Link {
                element: Element::Read(node.range()),
                area,
                location: node.attribute("location").map(str::to_owned),
                tooltip: node.attribute("tooltip").map(str::to_owned),
                relationship: node.attribute((REL, "id")).map(str::to_owned),
                gone: false,
            });
        }
        links.list = Some(List::read(text, list)?);
        Ok(links)
    }

    fn push(&mut self, link: Link) {
        if let Some(area) = link.area {
            self.placed.add(self.items.len(), area);
        }
        self.items.push(link);
        self.left += 1;
    }

    /// Takes away the links meeting `area`, returning their relationships.
    fn clear(&mut self, area: Area) -> Result<Vec<String>> {
        ensure_readable(self.unreadable.as_ref())?;
        let mut relationships = vec![];
        for index in self.placed.meeting(area) {
            let link = &mut self.items[index];
            link.gone = true;
            if let Some(area) = link.area {
                self.placed.remove(index, area);
            }
            relationships.extend(link.relationship.take());
            self.left -= 1;
            if self.left == 0 && self.dropped.is_none() {
                self.dropped = self.list.take().map(|list| list.range);
            }
        }
        Ok(relationships)
    }

    fn write(self, place: usize, prefix: &str, edits: &mut Edits) {
        let mut added = String::new();
        for link in self.items {
            match link.element {
                // Those of a list that went go with it.
                Element::Read(range) if link.gone => {
                    if self.dropped.is_none() {
                        edits.push((range, String::new()));
                    }
                }
                Element::Added(element) if !link.gone => added.push_str(&element),
                _ => {}
            }
        }
        edits.extend(self.dropped.map(|range| (range, String::new())));
        edits.extend(add_members(self.list.as_ref(), place, added, |members| {
            format!("<{prefix}hyperlinks>{members}</{prefix}hyperlinks>")
        }));
    }
}

// ---------------------------------------------------------------- rules

/// A range of a rule, or the parts of it left where cells were cleared.
struct Piece {
    area: Area,
    rule: usize,
    /// The piece it was cut from, and its place among the parts.
    parent: Option<(usize, usize)>,
    cut: Option<Vec<usize>>,
}

/// A part of what a rule added holds.
#[derive(Clone)]
enum Part {
    Text(String),
    /// A formula, and whether it is written in an attribute.
    Formula(String, bool),
    /// The priority of a rule, less the conditional formats added ahead of
    /// the others before it: each of them moves all priorities by one.
    Priority(i64),
    /// The ranges of a conditional format of the extension list, which holds
    /// them in an element of its own.
    Cells(String),
}

enum RuleElement {
    Read {
        range: Range<usize>,
        /// Its opening tag, or the text of its `xm:sqref`.
        cells: Range<usize>,
        extended: bool,
        /// Its formulas, where they are written and whether in an attribute.
        formulas: Vec<(Range<usize>, String, bool)>,
    },
    Added {
        opening: String,
        rest: Vec<Part>,
        /// Whether it goes to the extension list.
        extended: bool,
    },
}

/// A rule taken apart to be written elsewhere.
struct Written {
    opening: String,
    parts: Vec<Part>,
    /// Whether it is one of the extension list.
    extended: bool,
}

struct Rule {
    element: RuleElement,
    /// The list it is in, unless it is in a new one or its own.
    list: Option<usize>,
    /// The cell (column, row) its formulas are seen from: the top left of its
    /// first range, also once that cell is cleared from it.
    base: Option<(u32, u32)>,
    pieces: Vec<usize>,
    /// How many ranges it has left.
    left: usize,
    changed: bool,
    gone: bool,
}

struct RuleList {
    list: List,
    opening: Range<usize>,
    left: usize,
    dropped: bool,
}

/// The validations or the conditional formats of a worksheet, with those of
/// its extension list.
#[derive(Default)]
struct Rules {
    rules: Vec<Rule>,
    pieces: Vec<Piece>,
    placed: Placed,
    unreadable: Option<String>,
    lists: Vec<RuleList>,
    /// The list new validations go to, until it goes with its last.
    main: Option<usize>,
    /// The conditional formats of the extension list.
    extension: Option<List>,
    /// The rules that went since [`Rules::taken`] was asked.
    taken: Vec<usize>,
    changed: bool,
}

impl Rules {
    fn read(text: &str, root: Node<'_, '_>, name: &str) -> Result<Self> {
        let mut rules = Self::default();
        // A conditional format is its own list.
        let listed = name == "dataValidation";
        let mut lists: HashMap<usize, usize> = HashMap::default();
        if listed && let Some(node) = child(root, "dataValidations") {
            rules.main = Some(rules.add_list(text, node)?);
            lists.insert(node.range().start, 0);
        }
        for node in root
            .descendants()
            .filter(|n| n.has_tag_name((NS, name)) || n.has_tag_name((X14, name)))
        {
            let extended = node.has_tag_name((X14, name));
            let (sqref, cells) = if extended {
                let inner = node
                    .children()
                    .find(|n| n.has_tag_name((XM, "sqref")))
                    .and_then(|n| n.children().find(Node::is_text));
                (
                    inner.and_then(|n| n.text()).unwrap_or_default(),
                    inner.map_or(0..0, |n| n.range()),
                )
            } else {
                (
                    node.attribute("sqref").unwrap_or_default(),
                    opening_range(text, node)?,
                )
            };
            let mut areas = vec![];
            for range in sqref.split_whitespace() {
                match Area::parse(range) {
                    Ok(area) => areas.push(area),
                    Err(_) => {
                        rules.unreadable.get_or_insert_with(|| range.to_owned());
                    }
                }
            }
            let list = if listed {
                let parent = node.parent_element().context("rule without its list")?;
                let start = parent.range().start;
                let index = match lists.get(&start) {
                    Some(index) => *index,
                    None => {
                        let index = rules.add_list(text, parent)?;
                        lists.insert(start, index);
                        index
                    }
                };
                Some(index)
            } else {
                if extended && rules.extension.is_none() {
                    let parent = node.parent_element().context("rule without its list")?;
                    rules.extension = Some(List::read(text, parent)?);
                }
                None
            };
            let element = RuleElement::Read {
                range: node.range(),
                cells,
                extended,
                formulas: formula_places(node),
            };
            rules.push(element, list, areas);
        }
        Ok(rules)
    }

    fn add_list(&mut self, text: &str, node: Node<'_, '_>) -> Result<usize> {
        self.lists.push(RuleList {
            list: List::read(text, node)?,
            opening: opening_range(text, node)?,
            left: 0,
            dropped: false,
        });
        Ok(self.lists.len() - 1)
    }

    fn add_piece(&mut self, rule: usize, area: Area, parent: Option<(usize, usize)>) -> usize {
        let id = self.pieces.len();
        self.placed.add(id, area);
        self.pieces.push(Piece {
            area,
            rule,
            parent,
            cut: None,
        });
        id
    }

    fn push(&mut self, element: RuleElement, list: Option<usize>, areas: Vec<Area>) {
        let rule = self.rules.len();
        let base = areas
            .first()
            .map(|area| (area.first_column(), area.first_row()));
        let pieces: Vec<usize> = areas
            .into_iter()
            .map(|area| self.add_piece(rule, area, None))
            .collect();
        if let Some(list) = list {
            self.lists[list].left += 1;
        }
        self.rules.push(Rule {
            element,
            list,
            left: pieces.len(),
            base,
            pieces,
            changed: false,
            gone: false,
        });
    }

    /// Adds the rule written as `written` over `areas`.
    fn add(&mut self, written: Written, areas: Vec<Area>) {
        self.changed = true;
        let Written {
            opening,
            parts: rest,
            extended,
        } = written;
        let element = RuleElement::Added {
            opening,
            rest,
            extended,
        };
        self.push(element, self.main, areas);
    }

    /// Has the rule `rule` cover `areas` too.
    fn extend(&mut self, rule: usize, areas: Vec<Area>) {
        for area in areas {
            let piece = self.add_piece(rule, area, None);
            let rule = &mut self.rules[rule];
            rule.pieces.push(piece);
            rule.left += 1;
            rule.changed = true;
        }
        self.changed = true;
    }

    /// The rules covering cells of `area`, in their order, each with its
    /// ranges there in the order it lists them.
    fn covering(&self, area: Area) -> Vec<(usize, Vec<Area>)> {
        let mut found: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for id in self.placed.meeting(area) {
            found.entry(self.pieces[id].rule).or_default().push(id);
        }
        found
            .into_iter()
            .map(|(rule, mut pieces)| {
                if pieces.len() > 1 {
                    pieces.sort_by_cached_key(|id| self.listed_at(*id));
                }
                let areas = pieces.iter().map(|id| self.pieces[*id].area).collect();
                (rule, areas)
            })
            .collect()
    }

    /// Where a rule lists the piece `id`: its first piece, then the part of
    /// it, the part of that part and so on.
    fn listed_at(&self, id: usize) -> Vec<usize> {
        let mut places = vec![];
        let mut at = id;
        while let Some((parent, place)) = self.pieces[at].parent {
            places.push(place);
            at = parent;
        }
        places.push(at);
        places.reverse();
        places
    }

    /// The opening tag of `rule` and what follows it, of the worksheet
    /// `text` whose elements have the prefix `prefix`. A validation of the
    /// extension list is given as one of the worksheet's own, which holds the
    /// same.
    fn parts(&self, text: &str, rule: usize, prefix: &str) -> Result<Written> {
        let listed = self.rules[rule].list.is_some();
        Ok(match &self.rules[rule].element {
            RuleElement::Added {
                opening,
                rest,
                extended,
            } => Written {
                opening: opening.clone(),
                parts: rest.clone(),
                extended: *extended,
            },
            RuleElement::Read {
                range,
                formulas,
                extended: true,
                ..
            } if listed => {
                let (raw, _) = xml_opening(&text[range.clone()])?;
                let mut opening = format!("<{prefix}dataValidation");
                for name in VALIDATION_ATTRIBUTES {
                    if let Some(value) = xml_attribute_value(raw, name)? {
                        opening.push_str(&format!(r#" {name}="{value}""#));
                    }
                }
                opening.push('>');
                let mut parts = vec![];
                for ((_, formula, _), name) in formulas.iter().zip(["formula1", "formula2"]) {
                    parts.push(Part::Text(format!("<{prefix}{name}>")));
                    parts.push(Part::Formula(formula.clone(), false));
                    parts.push(Part::Text(format!("</{prefix}{name}>")));
                }
                parts.push(Part::Text(format!("</{prefix}dataValidation>")));
                Written {
                    opening,
                    parts,
                    extended: false,
                }
            }
            RuleElement::Read {
                range,
                cells,
                extended,
                formulas,
            } => {
                let mut places: Vec<(&Range<usize>, Part)> = formulas
                    .iter()
                    .map(|(place, formula, attribute)| {
                        (place, Part::Formula(formula.clone(), *attribute))
                    })
                    .collect();
                let opening = if *extended {
                    places.push((cells, Part::Cells(String::new())));
                    places.sort_by_key(|(place, _)| place.start);
                    xml_opening(&text[range.clone()])?.0
                } else {
                    &text[cells.clone()]
                };
                let mut parts = vec![];
                let mut at = range.start + opening.len();
                for (place, part) in places {
                    parts.push(Part::Text(text[at..place.start].to_owned()));
                    parts.push(part);
                    at = place.end;
                }
                parts.push(Part::Text(text[at..range.end].to_owned()));
                Written {
                    opening: opening.to_owned(),
                    parts,
                    extended: *extended,
                }
            }
        })
    }

    /// The rules that went since the last call.
    fn taken(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.taken)
    }

    /// Clears the cells of `area` from the rules: a rule keeps the cells
    /// outside `area` and goes when none is left, a list with its last rule.
    fn clear(&mut self, area: Area) -> Result<()> {
        ensure_readable(self.unreadable.as_ref())?;
        for id in self.placed.meeting(area) {
            let Piece {
                area: whole, rule, ..
            } = self.pieces[id];
            self.placed.remove(id, whole);
            self.changed = true;
            let kept = subtract(whole, area);
            // What one part is left of stays the piece it is.
            if let [left] = kept[..] {
                self.pieces[id].area = left;
                self.placed.add(id, left);
                self.rules[rule].changed = true;
                continue;
            }
            let kept: Vec<usize> = kept
                .into_iter()
                .enumerate()
                .map(|(place, area)| self.add_piece(rule, area, Some((id, place))))
                .collect();
            let index = rule;
            let rule = &mut self.rules[rule];
            rule.left = rule.left + kept.len() - 1;
            rule.changed = true;
            rule.gone = rule.left == 0;
            self.pieces[id].cut = Some(kept);
            if rule.gone {
                self.taken.push(index);
            }
            if rule.gone
                && let Some(index) = rule.list
            {
                let list = &mut self.lists[index];
                list.left -= 1;
                if list.left == 0 {
                    list.dropped = true;
                    if self.main == Some(index) {
                        self.main = None;
                    }
                }
            }
        }
        Ok(())
    }

    /// The ranges `rule` is left with, in the order it lists them.
    fn areas(&self, rule: &Rule) -> Vec<Area> {
        let mut kept = vec![];
        let mut next: Vec<usize> = rule.pieces.iter().rev().copied().collect();
        while let Some(id) = next.pop() {
            let piece = &self.pieces[id];
            match &piece.cut {
                Some(parts) => next.extend(parts.iter().rev()),
                None => kept.push(piece.area),
            }
        }
        kept
    }

    /// The elements writing `rule`, whose ranges changed: the ranges of each
    /// and its formulas as seen from there. More than one, when no range left
    /// starts at the top left of all of them.
    fn elements(&self, rule: &Rule, text: &str) -> Result<Vec<(String, Vec<String>)>> {
        let areas = self.areas(rule);
        let (formulas, held): (Vec<String>, String) = match &rule.element {
            RuleElement::Read {
                formulas, range, ..
            } => (
                formulas.iter().map(|(_, text, _)| text.clone()).collect(),
                text[range.clone()].to_owned(),
            ),
            RuleElement::Added { rest, .. } => {
                let mut formulas = vec![];
                let mut held = String::new();
                for part in rest {
                    match part {
                        Part::Text(text) => held.push_str(text),
                        Part::Formula(formula, _) => formulas.push(formula.clone()),
                        Part::Priority(_) | Part::Cells(_) => {}
                    }
                }
                (formulas, held)
            }
        };
        let left = sqref(&areas)?;
        let base = rule.base.context("rule without ranges")?;
        let written = from_corner(areas, formulas, base)?;
        if written.len() > 1
            && let Some(kind) = WHOLE_RANGE_RULES
                .iter()
                .find(|kind| held.contains(&format!(r#"type="{kind}""#)))
        {
            bail!(
                "a conditional format would be left on {left} with a rule comparing all its cells ({kind}) beside a formula seen from each cell, which ARP cannot write; clear the conditional formats of its whole range and add them again"
            );
        }
        written
            .into_iter()
            .map(|(areas, formulas)| Ok((sqref(&areas)?, formulas)))
            .collect()
    }

    /// Puts the changes of the rules read into `edits`, returning those
    /// added; `formats` conditional formats were added ahead of the others.
    /// Also how many elements more than rules each list holds.
    fn write(
        &self,
        text: &str,
        formats: i64,
        edits: &mut Edits,
    ) -> Result<(String, HashMap<Option<usize>, usize>)> {
        let mut added = String::new();
        let mut extension = String::new();
        let mut more: HashMap<Option<usize>, usize> = HashMap::default();
        for list in self.lists.iter().filter(|list| list.dropped) {
            edits.push((list.list.range.clone(), String::new()));
        }
        for rule in &self.rules {
            let elements = if rule.changed && !rule.gone {
                self.elements(rule, text)?
            } else {
                vec![]
            };
            if elements.len() > 1 {
                *more.entry(rule.list).or_default() += elements.len() - 1;
            }
            match &rule.element {
                RuleElement::Read { range, .. } if rule.gone => {
                    if !rule.list.is_some_and(|list| self.lists[list].dropped) {
                        edits.push((range.clone(), String::new()));
                    }
                }
                RuleElement::Read {
                    range,
                    cells,
                    extended,
                    formulas,
                } if rule.changed => {
                    for (index, (sqref, seen)) in elements.iter().enumerate() {
                        let updated = if *extended {
                            xml_attr(sqref)
                        } else {
                            set_xml_attribute(&text[cells.clone()], "sqref", sqref)?
                        };
                        let mut own = vec![(cells.clone(), updated)];
                        for ((place, was, attribute), formula) in formulas.iter().zip(seen) {
                            if was != formula {
                                own.push((place.clone(), formula_xml(formula, *attribute)));
                            }
                        }
                        if index == 0 {
                            edits.extend(own);
                            continue;
                        }
                        for (place, _) in &mut own {
                            *place = place.start - range.start..place.end - range.start;
                        }
                        let element = edited(&text[range.clone()], own, "rule")?;
                        edits.push((range.end..range.end, with_priorities(&element, formats)));
                    }
                }
                RuleElement::Added {
                    opening,
                    rest,
                    extended,
                } if !rule.gone => {
                    let added = if *extended {
                        &mut extension
                    } else {
                        &mut added
                    };
                    let mut write =
                        |opening: &str, cells: Option<&str>, seen: Option<&[String]>| {
                            added.push_str(opening);
                            let mut seen = seen.into_iter().flatten();
                            for part in rest {
                                match part {
                                    Part::Text(text) => added.push_str(text),
                                    Part::Formula(formula, attribute) => {
                                        let formula = seen.next().unwrap_or(formula);
                                        added.push_str(&formula_xml(formula, *attribute));
                                    }
                                    Part::Priority(priority) => {
                                        added.push_str(&(priority + formats).to_string());
                                    }
                                    Part::Cells(held) => added.push_str(cells.unwrap_or(held)),
                                }
                            }
                        };
                    if !rule.changed {
                        write(opening, None, None);
                    }
                    for (sqref, seen) in &elements {
                        let opening = if *extended {
                            opening.clone()
                        } else {
                            set_xml_attribute(opening, "sqref", sqref)?
                        };
                        write(&opening, Some(sqref), Some(seen));
                    }
                }
                _ => {}
            }
        }
        // They copy one of the list, so it is there and not closed.
        if let Some(List { end: Some(end), .. }) = &self.extension
            && !extension.is_empty()
        {
            edits.push((*end..*end, extension));
        }
        Ok((added, more))
    }
}

/// `areas` as a rule lists them.
fn sqref(areas: &[Area]) -> Result<String> {
    Ok(areas
        .iter()
        .map(|area| area.render())
        .collect::<Result<Vec<_>>>()?
        .join(" "))
}

fn formula_xml(formula: &str, attribute: bool) -> String {
    if attribute {
        xml_attr(formula)
    } else {
        xml_text(formula)
    }
}

/// `element` with the priorities of its rules moved by `by`.
fn with_priorities(element: &str, by: i64) -> String {
    static PRIORITY: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"( priority=")(\d+)""#).unwrap());
    if by == 0 {
        return element.to_owned();
    }
    PRIORITY
        .replace_all(element, |found: &regex::Captures<'_>| {
            let priority: i64 = found[2].parse().unwrap_or_default();
            format!("{}{}\"", &found[1], priority + by)
        })
        .into_owned()
}

/// The attributes of a data validation, the same in the extension list.
const VALIDATION_ATTRIBUTES: [&str; 12] = [
    "type",
    "errorStyle",
    "imeMode",
    "operator",
    "allowBlank",
    "showDropDown",
    "showInputMessage",
    "showErrorMessage",
    "errorTitle",
    "error",
    "promptTitle",
    "prompt",
];

/// The rules of a conditional format that compare all the cells of its
/// ranges, so that they cannot be parted.
const WHOLE_RANGE_RULES: [&str; 7] = [
    "top10",
    "aboveAverage",
    "duplicateValues",
    "uniqueValues",
    "colorScale",
    "dataBar",
    "iconSet",
];

/// `parts` with the priorities their text writes (`priority="3"`) apart from
/// it, each as `renumber` gives it.
fn renumbered(parts: Vec<Part>, mut renumber: impl FnMut() -> i64) -> Result<Vec<Part>> {
    const NAMED: &str = "priority=\"";
    let mut all = vec![];
    for part in parts {
        let Part::Text(text) = part else {
            all.push(match part {
                Part::Priority(_) => Part::Priority(renumber()),
                other => other,
            });
            continue;
        };
        let mut rest = text.as_str();
        while let Some(found) = rest.find(NAMED) {
            let (before, number) = rest.split_at(found + NAMED.len());
            all.push(Part::Text(before.to_owned()));
            // One written apart from the text already follows it.
            let end = match number.find('"') {
                _ if number.is_empty() => break,
                Some(end) => end,
                None => bail!("invalid priority"),
            };
            all.push(Part::Priority(renumber()));
            rest = &number[end..];
        }
        if !rest.ends_with(NAMED) {
            all.push(Part::Text(rest.to_owned()));
        }
    }
    Ok(all)
}

// ---------------------------------------------------------------- worksheets

/// A rule of a conditional format read, with its priority.
struct Priority {
    opening: Range<usize>,
    priority: i64,
    /// The conditional format it is in.
    format: Option<usize>,
}

/// The links and rules of a worksheet.
pub(super) struct Sheet {
    text: String,
    /// The prefix of its own elements, unless it is no worksheet.
    prefix: Option<String>,
    /// Where new conditional formats, validations, links and table parts go.
    places: [usize; 4],
    links: Links,
    relations: Option<Relations>,
    validations: Rules,
    formats: Rules,
    priorities: Vec<Priority>,
    /// The priorities there are, as [`Part::Priority`] holds them, with how
    /// many rules have each.
    numbered: BTreeMap<i64, usize>,
    /// How many conditional formats were added ahead of the others.
    formats_added: i64,
    table_parts: Option<List>,
    table_parts_opening: Range<usize>,
    table_parts_count: usize,
    table_parts_added: String,
    /// The filter of the sheet, and whether a table made took it over.
    pub(super) filter: Option<SheetFilter>,
    pub(super) filter_moved: bool,
}

impl Sheet {
    fn read(text: String) -> Result<Self> {
        let doc = xml(text.as_bytes())?;
        let root = doc.root_element();
        let formats = Rules::read(&text, root, "conditionalFormatting")?;
        let mut priorities = vec![];
        let mut numbered = BTreeMap::new();
        for node in root
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "cfRule")
        {
            let Some(priority) = node.attribute("priority").and_then(|p| p.parse().ok()) else {
                continue;
            };
            let parent = node.parent_element().map(|parent| parent.range().start);
            let format = formats
                .rules
                .binary_search_by_key(&parent, |rule| match &rule.element {
                    RuleElement::Read { range, .. } => Some(range.start),
                    RuleElement::Added { .. } => None,
                });
            *numbered.entry(priority).or_default() += 1;
            priorities.push(Priority {
                opening: opening_range(&text, node)?,
                priority,
                format: format.ok(),
            });
        }
        let prefix = element_tag(&text[root.range()])?
            .strip_suffix("worksheet")
            .map(str::to_owned);
        let places = [
            member_place(&doc, &text, "conditionalFormatting")?,
            member_place(&doc, &text, "dataValidations")?,
            member_place(&doc, &text, "hyperlinks")?,
            member_place(&doc, &text, "tableParts")?,
        ];
        let tables = child(root, "tableParts");
        let table_parts = tables.map(|node| List::read(&text, node)).transpose()?;
        let table_parts_opening = tables
            .map(|node| opening_range(&text, node))
            .transpose()?
            .unwrap_or_default();
        let table_parts_count = tables.map_or(0, |node| {
            node.children()
                .filter(|n| n.has_tag_name((NS, "tablePart")))
                .count()
        });
        let links = Links::read(&text, root)?;
        let validations = Rules::read(&text, root, "dataValidation")?;
        let filter = child(root, "autoFilter")
            .map(SheetFilter::read)
            .transpose()?;
        drop(doc);
        Ok(Self {
            prefix,
            places,
            links,
            relations: None,
            validations,
            formats,
            priorities,
            numbered,
            formats_added: 0,
            table_parts,
            table_parts_opening,
            table_parts_count,
            table_parts_added: String::new(),
            filter,
            filter_moved: false,
            text,
        })
    }

    fn prefix(&self) -> Result<String> {
        self.prefix.clone().context("invalid worksheet tag")
    }

    /// Clears `area` from the conditional formats.
    fn clear_formats(&mut self, area: Area) -> Result<()> {
        self.formats.clear(area)?;
        for rule in self.formats.taken() {
            let mut gone: Vec<i64> = vec![];
            match &self.formats.rules[rule].element {
                RuleElement::Read { .. } => {
                    let first = self
                        .priorities
                        .partition_point(|held| held.format < Some(rule));
                    gone.extend(
                        self.priorities[first..]
                            .iter()
                            .take_while(|held| held.format == Some(rule))
                            .map(|held| held.priority),
                    );
                }
                RuleElement::Added { rest, .. } => {
                    gone.extend(rest.iter().filter_map(|part| match part {
                        Part::Priority(priority) => Some(*priority),
                        _ => None,
                    }));
                }
            }
            for priority in gone {
                if let Some(count) = self.numbered.get_mut(&priority) {
                    *count -= 1;
                    if *count == 0 {
                        self.numbered.remove(&priority);
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds the conditional format `written` over `areas` with the priorities
    /// it gives.
    fn add_format(&mut self, written: Written, areas: Vec<Area>) {
        for part in &written.parts {
            if let Part::Priority(priority) = part {
                *self.numbered.entry(*priority).or_default() += 1;
            }
        }
        self.formats.add(written, areas);
    }

    /// Lists the table part of the relationship `id`.
    pub(super) fn add_table_part(&mut self, id: &str) -> Result<()> {
        let member = format!(
            r#"<{}tablePart xmlns:r="{REL}" r:id="{}"/>"#,
            self.prefix()?,
            xml_attr(id)
        );
        self.table_parts_added.push_str(&member);
        self.table_parts_count += 1;
        Ok(())
    }

    fn write(self, writing: &mut Writing<'_>, part: &str) -> Result<()> {
        let prefix = self.prefix.clone().unwrap_or_default();
        let mut edits = vec![];
        let (formats, _) = self
            .formats
            .write(&self.text, self.formats_added, &mut edits)?;
        if !formats.is_empty() {
            edits.push((self.places[0]..self.places[0], formats));
        }
        if self.formats_added > 0 {
            for rule in &self.priorities {
                if rule
                    .format
                    .is_some_and(|format| self.formats.rules[format].gone)
                {
                    continue;
                }
                let opening = &self.text[rule.opening.clone()];
                let priority = (rule.priority + self.formats_added).to_string();
                edits.push((
                    rule.opening.clone(),
                    set_xml_attribute(opening, "priority", &priority)?,
                ));
            }
        }
        let (added, more) = self.validations.write(&self.text, 0, &mut edits)?;
        let more = |list: Option<usize>| more.get(&list).copied().unwrap_or_default();
        if self.validations.changed {
            for (index, list) in self.validations.lists.iter().enumerate() {
                let opening = &self.text[list.opening.clone()];
                let count = (list.left + more(Some(index))).to_string();
                if self.validations.main != Some(index)
                    && !list.dropped
                    && xml_attribute_value(opening, "count")?.is_some_and(|held| held != count)
                {
                    let opening = set_xml_attribute(opening, "count", &count)?;
                    edits.push((list.opening.clone(), opening));
                }
            }
            let list = self
                .validations
                .main
                .map(|main| &self.validations.lists[main]);
            let new = self
                .validations
                .rules
                .iter()
                .filter(|rule| !rule.gone && rule.list.is_none())
                .count();
            // A closed list the new ones replace has their count with them.
            let left = list.map_or(new, |list| list.left) + more(self.validations.main);
            if let Some(list) = list.filter(|list| list.list.end.is_some() || added.is_empty()) {
                edits.push((
                    list.opening.clone(),
                    set_xml_attribute(
                        &self.text[list.opening.clone()],
                        "count",
                        &left.to_string(),
                    )?,
                ));
            }
            edits.extend(add_members(
                list.map(|list| &list.list),
                self.places[1],
                added,
                |members| {
                    format!(
                        r#"<{prefix}dataValidations count="{left}">{members}</{prefix}dataValidations>"#
                    )
                },
            ));
        }
        self.links.write(self.places[2], &prefix, &mut edits);
        if let Some(filter) = self.filter.filter(|_| self.filter_moved) {
            edits.push((filter.element, String::new()));
        }
        if !self.table_parts_added.is_empty() {
            let count = self.table_parts_count;
            if self
                .table_parts
                .as_ref()
                .is_some_and(|list| list.end.is_some())
            {
                let opening = &self.text[self.table_parts_opening.clone()];
                edits.push((
                    self.table_parts_opening.clone(),
                    set_xml_attribute(opening, "count", &count.to_string())?,
                ));
            }
            edits.extend(add_members(
                self.table_parts.as_ref(),
                self.places[3],
                self.table_parts_added,
                |members| {
                    format!(r#"<{prefix}tableParts count="{count}">{members}</{prefix}tableParts>"#)
                },
            ));
        }
        if !edits.is_empty() {
            writing.set(part, edited(&self.text, edits, "worksheet")?);
        }
        match self.relations {
            Some(relations) => relations.write(writing),
            None => Ok(()),
        }
    }
}

// ---------------------------------------------------------------- differential formats

/// The styles part while conditional formats add differential formats to it.
struct Differential {
    text: String,
    prefix: String,
    list: Option<List>,
    opening: Range<usize>,
    /// Where the list goes when there is none.
    place: Option<usize>,
    count: usize,
    added: String,
}

impl Differential {
    fn read(writing: &Writing<'_>) -> Result<Self> {
        // dxfs follows these members of a styles part.
        const BEFORE: [&str; 7] = [
            "numFmts",
            "fonts",
            "fills",
            "borders",
            "cellStyleXfs",
            "cellXfs",
            "cellStyles",
        ];
        let text = writing
            .text(STYLES)?
            .context("the workbook has no styles part, so ARP cannot add a conditional format")?;
        let doc = xml(text.as_bytes())?;
        let root = doc.root_element();
        let prefix = element_tag(&text[root.range()])?
            .strip_suffix("styleSheet")
            .context("invalid styleSheet tag")?
            .to_owned();
        let node = child(root, "dxfs");
        let list = node.map(|node| List::read(&text, node)).transpose()?;
        let opening = node
            .map(|node| opening_range(&text, node))
            .transpose()?
            .unwrap_or_default();
        let count = node.map_or(0, |node| node.children().filter(Node::is_element).count());
        let place = root
            .children()
            .filter(Node::is_element)
            .rfind(|n| BEFORE.contains(&n.tag_name().name()))
            .map(|n| n.range().end);
        drop(doc);
        Ok(Self {
            text,
            prefix,
            list,
            opening,
            place,
            count,
            added: String::new(),
        })
    }

    /// Adds the differential format `format` (fill, font color and emphasis,
    /// number format), returning its index.
    fn add(&mut self, format: &Value) -> usize {
        let prefix = &self.prefix;
        let mut font = String::new();
        for (key, name) in [("bold", "b"), ("italic", "i"), ("strike", "strike")] {
            if format[key] == true {
                font.push_str(&format!("<{prefix}{name}/>"));
            }
        }
        if let Some(color) = format["font_color"].as_str() {
            font.push_str(&format!(r#"<{prefix}color rgb="FF{color}"/>"#));
        }
        let mut dxf = String::new();
        if !font.is_empty() {
            dxf.push_str(&format!("<{prefix}font>{font}</{prefix}font>"));
        }
        if let Some(code) = format["number_format"].as_str() {
            dxf.push_str(&format!(
                r#"<{prefix}numFmt numFmtId="{}" formatCode="{}"/>"#,
                super::import::built_in_format(code).unwrap_or(200 + self.count as u32),
                xml_attr(code)
            ));
        }
        if let Some(color) = format["fill"].as_str() {
            dxf.push_str(&format!(
                r#"<{prefix}fill><{prefix}patternFill><{prefix}bgColor rgb="FF{color}"/></{prefix}patternFill></{prefix}fill>"#
            ));
        }
        self.added
            .push_str(&format!("<{prefix}dxf>{dxf}</{prefix}dxf>"));
        self.count += 1;
        self.count - 1
    }

    fn write(self, writing: &mut Writing<'_>) -> Result<()> {
        if self.added.is_empty() {
            return Ok(());
        }
        let (prefix, count) = (&self.prefix, self.count);
        let mut edits = vec![];
        if self.list.as_ref().is_some_and(|list| list.end.is_some()) {
            let opening = &self.text[self.opening.clone()];
            edits.push((
                self.opening.clone(),
                set_xml_attribute(opening, "count", &count.to_string())?,
            ));
        }
        let place = match &self.list {
            Some(list) => list.range.start,
            None => self.place.context("styles part without its formats")?,
        };
        edits.extend(add_members(
            self.list.as_ref(),
            place,
            self.added,
            |members| format!(r#"<{prefix}dxfs count="{count}">{members}</{prefix}dxfs>"#),
        ));
        writing.set(STYLES, edited(&self.text, edits, "differential formats")?);
        Ok(())
    }
}

// ---------------------------------------------------------------- notes

struct Note {
    /// Its element, unless an operation made the note.
    read: Option<Range<usize>>,
    cell: String,
    area: Option<Area>,
    /// The element an operation wrote for it.
    written: Option<String>,
    text: String,
    author: String,
    gone: bool,
}

/// A 0-based (row, column), as a VML shape names its cell.
type ShapeCell = (u32, u32);

/// The notes of a worksheet: its comments part and the VML drawing with their
/// shapes.
struct Notes {
    comments_part: String,
    comments: String,
    prefix: String,
    authors: HashMap<String, usize>,
    author_count: usize,
    author_list: Option<List>,
    authors_added: String,
    list: Option<List>,
    notes: Vec<Note>,
    /// The first note of each cell.
    by_cell: HashMap<String, usize>,
    placed: Placed,
    unreadable: Option<String>,
    /// The cells holding threaded comments.
    threads: HashSet<String>,
    vml_part: String,
    vml: String,
    shapes: HashMap<ShapeCell, Vec<Held>>,
    shapes_added: Vec<Option<String>>,
    shapes_gone: Edits,
    next_shape: u32,
}

impl Notes {
    fn read(
        writing: &Writing<'_>,
        part: &str,
        (comments_part, vml_part): (String, String),
    ) -> Result<Self> {
        let mut threads = HashSet::default();
        if let Some((_, threaded)) = writing.related(part, &format!("{MS_REL}/threadedComment"))?
            && let Some(text) = writing.text(&threaded)?
        {
            threads.extend(
                text.split(r#"ref=""#)
                    .skip(1)
                    .filter_map(|rest| Some(rest.split_once('"')?.0.to_owned())),
            );
        }
        let comments = writing
            .text(&comments_part)?
            .context("comments part missing")?;
        let doc = xml(comments.as_bytes())?;
        let root = doc.root_element();
        let prefix = element_tag(&comments[root.range()])?
            .strip_suffix("comments")
            .context("invalid comments tag")?
            .to_owned();
        let read_list = |name: &str| {
            child(root, name)
                .map(|node| List::read(&comments, node))
                .transpose()
        };
        let (author_list, list) = (read_list("authors")?, read_list("commentList")?);
        let mut authors = HashMap::default();
        let mut author_count = 0;
        let mut names: Vec<&str> = vec![];
        for author in child(root, "authors")
            .into_iter()
            .flat_map(|list| list.children().filter(|n| n.has_tag_name((NS, "author"))))
        {
            names.push(author.text().unwrap_or_default());
            if let Some(name) = author.text() {
                authors.entry(name.to_owned()).or_insert(author_count);
            }
            author_count += 1;
        }
        let mut notes = vec![];
        let mut by_cell = HashMap::default();
        let mut placed = Placed::default();
        let mut unreadable = None;
        for node in root
            .descendants()
            .filter(|n| n.has_tag_name((NS, "comment")))
        {
            let cell = node.attribute("ref").unwrap_or_default().to_owned();
            let area = Area::parse(&cell).ok();
            match area {
                Some(area) => placed.add(notes.len(), area),
                None if cell.trim().is_empty() => {}
                None => {
                    unreadable.get_or_insert_with(|| cell.clone());
                }
            }
            by_cell.entry(cell.clone()).or_insert(notes.len());
            notes.push(Note {
                read: Some(node.range()),
                cell,
                area,
                written: None,
                text: node
                    .descendants()
                    .filter(|n| n.has_tag_name((NS, "t")))
                    .filter_map(|n| n.text())
                    .collect(),
                author: node
                    .attribute("authorId")
                    .and_then(|id| names.get(id.parse::<usize>().ok()?))
                    .map(|name| (*name).to_owned())
                    .unwrap_or_default(),
                gone: false,
            });
        }
        drop(doc);
        let vml = writing.text(&vml_part)?.context("VML drawing missing")?;
        let mut shapes: HashMap<ShapeCell, Vec<Held>> = HashMap::default();
        for (cell, range) in note_shapes(&vml) {
            shapes.entry(cell).or_default().push(Held::Read(range));
        }
        Ok(Self {
            comments_part,
            comments,
            prefix,
            authors,
            author_count,
            author_list,
            authors_added: String::new(),
            list,
            notes,
            by_cell,
            placed,
            unreadable,
            threads,
            next_shape: next_shape_id(&vml),
            vml_part,
            vml,
            shapes,
            shapes_added: vec![],
            shapes_gone: vec![],
        })
    }

    fn set(&mut self, cell: &str, text: &str, author: &str) -> Result<()> {
        ensure!(
            !self.threads.contains(cell),
            "{cell} holds a threaded comment; edit it in Excel"
        );
        let prefix = &self.prefix;
        let name = if author.is_empty() { "ARP" } else { author };
        let author_id = match self.authors.get(name) {
            Some(index) => *index,
            None => {
                ensure!(self.author_list.is_some(), "comments without authors");
                self.authors_added.push_str(&format!(
                    "<{prefix}author>{}</{prefix}author>",
                    xml_text(name)
                ));
                self.authors.insert(name.to_owned(), self.author_count);
                self.author_count += 1;
                self.author_count - 1
            }
        };
        ensure!(self.list.is_some(), "comments without their list");
        let written = format!(
            r#"<{prefix}comment ref="{cell}" authorId="{author_id}"><{prefix}text><{prefix}t xml:space="preserve">{}</{prefix}t></{prefix}text></{prefix}comment>"#,
            xml_text(text)
        );
        match self.by_cell.get(cell) {
            Some(index) => {
                let note = &mut self.notes[*index];
                note.written = Some(written);
                note.text = text.to_owned();
                note.author = name.to_owned();
            }
            None => {
                let area = Area::parse(cell)?;
                self.placed.add(self.notes.len(), area);
                self.by_cell.insert(cell.to_owned(), self.notes.len());
                self.notes.push(Note {
                    read: None,
                    cell: cell.to_owned(),
                    area: Some(area),
                    written: Some(written),
                    text: text.to_owned(),
                    author: name.to_owned(),
                    gone: false,
                });
            }
        }
        // A new note gets its shape, hidden beside the cell as Excel puts it.
        let (column, row) = coordinate(cell)?;
        let shapes = self.shapes.entry((row - 1, column - 1)).or_default();
        if shapes.is_empty() {
            let id = self.next_shape;
            self.next_shape += 1;
            shapes.push(Held::Added(self.shapes_added.len()));
            self.shapes_added.push(Some(format!(
                r##"<v:shape id="_x0000_s{id}" type="#_x0000_t202" style="position:absolute;margin-left:0;margin-top:0;width:108pt;height:59.25pt;z-index:{id};visibility:hidden" fillcolor="#ffffe1" o:insetmode="auto"><v:fill color2="#ffffe1"/><v:shadow on="t" color="black" obscured="t"/><v:path o:connecttype="none"/><v:textbox style="mso-direction-alt:auto"><div style="text-align:left"></div></v:textbox><x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{}, 15, {}, 10, {}, 15, {}, 4</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{}</x:Row><x:Column>{}</x:Column></x:ClientData></v:shape>"##,
                column,
                row.saturating_sub(2),
                column + 2,
                row + 2,
                row - 1,
                column - 1
            )));
        }
        Ok(())
    }

    fn clear(&mut self, area: Area) -> Result<()> {
        ensure_readable(self.unreadable.as_ref())?;
        for index in self.placed.meeting(area) {
            let note = &mut self.notes[index];
            note.gone = true;
            if let Some(area) = note.area {
                self.placed.remove(index, area);
            }
            self.by_cell.remove(&note.cell);
            let (column, row) = coordinate(&note.cell)?;
            for shape in self
                .shapes
                .remove(&(row - 1, column - 1))
                .unwrap_or_default()
            {
                match shape {
                    Held::Read(range) => self.shapes_gone.push((range, String::new())),
                    Held::Added(index) => self.shapes_added[index] = None,
                }
            }
        }
        Ok(())
    }

    fn write(self, writing: &mut Writing<'_>) -> Result<()> {
        let prefix = &self.prefix;
        let mut edits = vec![];
        let mut added = String::new();
        for note in self.notes {
            match (note.read, note.written) {
                (Some(range), _) if note.gone => edits.push((range, String::new())),
                (Some(range), Some(element)) => edits.push((range, element)),
                (None, Some(element)) if !note.gone => added.push_str(&element),
                _ => {}
            }
        }
        for (list, name, members) in [
            (&self.author_list, "authors", self.authors_added),
            (&self.list, "commentList", added),
        ] {
            if let Some(list) = list {
                edits.extend(add_members(
                    Some(list),
                    list.range.start,
                    members,
                    |members| format!("<{prefix}{name}>{members}</{prefix}{name}>"),
                ));
            }
        }
        if !edits.is_empty() {
            writing.set(
                &self.comments_part,
                edited(&self.comments, edits, "comments")?,
            );
        }
        let mut edits = self.shapes_gone;
        let added: String = self.shapes_added.into_iter().flatten().collect();
        if !added.is_empty() {
            let close = self.vml.rfind("</xml>").context("invalid VML drawing")?;
            edits.push((close..close, added));
        }
        if !edits.is_empty() {
            writing.set(&self.vml_part, edited(&self.vml, edits, "VML drawing")?);
        }
        Ok(())
    }
}

/// The comments part and VML drawing of the sheet `part`, made when it has
/// none. It reads the relationships of the sheet: [`Notes`] holds the parts
/// for all the operations on a sheet.
pub(super) fn note_parts(
    writing: &mut Writing<'_>,
    part: &str,
    make: bool,
) -> Result<Option<(String, String)>> {
    let comments = writing.related(part, COMMENTS)?;
    let vml = writing.related(part, VML_DRAWING)?;
    match (comments, vml) {
        (Some((_, comments)), Some((_, vml))) => Ok(Some((comments, vml))),
        (None, _) if !make => Ok(None),
        (comments, vml) => {
            ensure!(make, "a note's parts are missing");
            let comments = match comments {
                Some((_, comments)) => comments,
                None => {
                    let name = next_part(|p| writing.exists(p), "xl", "comments");
                    writing.set(
                        &name,
                        format!(r#"<comments xmlns="{NS}"><authors><author>ARP</author></authors><commentList></commentList></comments>"#),
                    );
                    writing.content_type(
                        "xml",
                        "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml",
                        Some(&format!("/{name}")),
                    )?;
                    writing.relate(part, COMMENTS, &relative_target(part, &name)?, false)?;
                    name
                }
            };
            let vml = match vml {
                Some((_, vml)) => vml,
                None => {
                    let name = next_vml_part(writing);
                    let block = next_idmap(writing)?;
                    writing.set(&name, new_vml(block));
                    writing.content_type(
                        "vml",
                        "application/vnd.openxmlformats-officedocument.vmlDrawing",
                        None,
                    )?;
                    let id =
                        writing.relate(part, VML_DRAWING, &relative_target(part, &name)?, false)?;
                    let text = writing.text(part)?.context("worksheet missing")?;
                    let prefix = prefix_of(&text)?;
                    let element = format!(
                        r#"<{prefix}legacyDrawing xmlns:r="{REL}" r:id="{}"/>"#,
                        xml_attr(&id)
                    );
                    writing.set(part, insert_member(&text, "legacyDrawing", &element)?);
                    name
                }
            };
            Ok(Some((comments, vml)))
        }
    }
}

fn next_vml_part(writing: &Writing<'_>) -> String {
    (1..)
        .map(|n| format!("xl/drawings/vmlDrawing{n}.vml"))
        .find(|name| !writing.exists(name))
        .unwrap_or_default()
}

/// A block of shape IDs (`o:idmap`) no VML drawing of the workbook uses.
fn next_idmap(writing: &Writing<'_>) -> Result<u32> {
    let mut used = 0;
    let parts: BTreeSet<String> = writing
        .book
        .parts
        .keys()
        .chain(writing.patched.keys())
        .filter(|name| name.ends_with(".vml"))
        .cloned()
        .collect();
    for name in parts {
        if let Some(text) = writing.text(&name)? {
            for data in text.split("data=\"").skip(1) {
                for block in data.split('"').next().unwrap_or_default().split(',') {
                    used = used.max(block.trim().parse::<u32>().unwrap_or(0));
                }
            }
        }
    }
    Ok(used + 1)
}

fn new_vml(block: u32) -> String {
    format!(
        r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="{block}"/></o:shapelayout><v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype></xml>"#
    )
}

/// The VML shapes of notes in `vml`, by their 0-based (row, column).
fn note_shapes(vml: &str) -> Vec<((u32, u32), std::ops::Range<usize>)> {
    let mut shapes = vec![];
    let mut at = 0;
    while let Some(start) = vml[at..].find("<v:shape ").map(|i| i + at) {
        let Some(end) = vml[start..]
            .find("</v:shape>")
            .map(|i| start + i + "</v:shape>".len())
        else {
            break;
        };
        let shape = &vml[start..end];
        let number = |tag: &str| -> Option<u32> {
            let open = format!("<x:{tag}>");
            let from = shape.find(&open)? + open.len();
            let to = from + shape[from..].find('<')?;
            shape[from..to].trim().parse().ok()
        };
        if shape.contains(r#"ObjectType="Note""#)
            && let (Some(row), Some(column)) = (number("Row"), number("Column"))
        {
            shapes.push(((row, column), start..end));
        }
        at = end;
    }
    shapes
}

/// A shape number the VML drawing `vml` does not use, in its ID block.
fn next_shape_id(vml: &str) -> u32 {
    let block: u32 = vml
        .split("data=\"")
        .nth(1)
        .and_then(|data| data.split(['"', ',']).next())
        .and_then(|data| data.trim().parse().ok())
        .unwrap_or(1);
    let used = vml
        .split("_x0000_s")
        .skip(1)
        .filter_map(|rest| {
            rest.split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse::<u32>().ok())
        })
        .max();
    used.map_or(block * 1024 + 1, |used| used + 1)
}

/// A link of cells copied, with the range it is pasted to.
struct CopiedLink {
    range: String,
    location: Option<String>,
    url: Option<String>,
    tooltip: Option<String>,
}

/// A rule of cells copied, as it is pasted.
struct CopiedRule {
    /// Whether it is a conditional format.
    formats: bool,
    /// The validation that covers the copies too, unless they replace it.
    extended: Option<usize>,
    written: Written,
    areas: Vec<Area>,
}

/// The identities a copy gives its conditional formats: the two halves Excel
/// keeps of a data bar, one in the worksheet and one in its extension list,
/// name each other by one, which no other rule has.
struct Identities {
    /// What tells this copy from the others of the workbook.
    copy: String,
    renewed: HashMap<String, String>,
}

impl Identities {
    fn new(part: &str, source: Area, before: usize, away: (i64, i64)) -> Self {
        Self {
            copy: format!("{part} {before} {:?} {away:?}", bounds(source)),
            renewed: HashMap::default(),
        }
    }

    /// `text` with the identities of conditional formats in it renewed.
    fn renewed(&mut self, text: &str) -> String {
        static IDENTITY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r#"(\sid="|[<:]id>)(\{[0-9A-Fa-f-]{36}\})"#).unwrap()
        });
        IDENTITY
            .replace_all(text, |found: &regex::Captures<'_>| {
                let new = self.renewed.entry(found[2].to_owned()).or_insert_with(|| {
                    let hash = crate::data::hash(format!("{} {}", self.copy, &found[2]).as_bytes())
                        .to_uppercase();
                    format!(
                        "{{{}-{}-{}-{}-{}}}",
                        &hash[..8],
                        &hash[8..12],
                        &hash[12..16],
                        &hash[16..20],
                        &hash[20..32]
                    )
                });
                format!("{}{new}", &found[1])
            })
            .into_owned()
    }
}

// ---------------------------------------------------------------- all together

/// The worksheets operations are applied to, each read when the first one
/// needs it.
pub(super) struct Carried<'w, 'a> {
    pub(super) writing: &'w mut Writing<'a>,
    sheets: BTreeMap<String, Sheet>,
    /// The notes of the worksheets, none for one without.
    notes: BTreeMap<String, Option<Notes>>,
    differential: Option<Differential>,
    pub(super) tables: Option<Tables<'a>>,
}

impl<'w, 'a> Carried<'w, 'a> {
    pub(super) fn new(writing: &'w mut Writing<'a>) -> Self {
        Self {
            writing,
            sheets: BTreeMap::new(),
            notes: BTreeMap::new(),
            differential: None,
            tables: None,
        }
    }

    pub(super) fn sheet(&mut self, part: &str) -> Result<&mut Sheet> {
        if !self.sheets.contains_key(part) {
            let text = self.writing.text(part)?.context("worksheet missing")?;
            self.sheets.insert(part.to_owned(), Sheet::read(text)?);
        }
        self.sheets.get_mut(part).context("worksheet missing")
    }

    pub(super) fn clear_links(&mut self, part: &str, area: Area) -> Result<()> {
        let cleared = self.sheet(part)?.links.clear(area)?;
        for id in cleared {
            self.relations(part)?.remove(&id);
        }
        Ok(())
    }

    pub(super) fn relations(&mut self, part: &str) -> Result<&mut Relations> {
        if self.sheet(part)?.relations.is_none() {
            let read = Relations::read(self.writing, part)?;
            self.sheet(part)?.relations = Some(read);
        }
        self.sheet(part)?
            .relations
            .as_mut()
            .context("relationships missing")
    }

    pub(super) fn add_link(
        &mut self,
        part: &str,
        range: &str,
        location: Option<&str>,
        url: Option<&str>,
        tooltip: Option<&str>,
    ) -> Result<()> {
        let mut attributes = format!(r#" ref="{}""#, xml_attr(range));
        let relationship = url
            .map(|url| self.relations(part)?.add(HYPERLINK, url, true))
            .transpose()?;
        if let Some(id) = &relationship {
            attributes.push_str(&format!(r#" xmlns:r="{REL}" r:id="{}""#, xml_attr(id)));
        }
        if let Some(location) = location {
            attributes.push_str(&format!(r#" location="{}""#, xml_attr(location)));
        }
        if let Some(tooltip) = tooltip {
            attributes.push_str(&format!(r#" tooltip="{}""#, xml_attr(tooltip)));
        }
        let sheet = self.sheet(part)?;
        let element = format!("<{}hyperlink{attributes}/>", sheet.prefix()?);
        sheet.links.push(Link {
            element: Element::Added(element),
            area: Some(Area::parse(range)?),
            location: location.map(str::to_owned),
            tooltip: tooltip.map(str::to_owned),
            relationship,
            gone: false,
        });
        Ok(())
    }

    pub(super) fn clear_validations(&mut self, part: &str, area: Area) -> Result<()> {
        self.sheet(part)?.validations.clear(area)
    }

    pub(super) fn clear_conditional_formats(&mut self, part: &str, area: Area) -> Result<()> {
        self.sheet(part)?.clear_formats(area)
    }

    /// Adds the validation `rule` over `areas`, its formulas `formulas` as
    /// seen from the first.
    pub(super) fn add_validation(
        &mut self,
        part: &str,
        areas: Vec<Area>,
        rule: &Value,
        formulas: &[String],
    ) -> Result<()> {
        let sheet = self.sheet(part)?;
        let prefix = sheet.prefix()?;
        let mut attributes = format!(r#" type="{}""#, xml_attr(string(&rule["type"])?));
        for (key, attribute) in [("operator", "operator"), ("error_style", "errorStyle")] {
            if let Some(value) = rule[key].as_str() {
                attributes.push_str(&format!(r#" {attribute}="{}""#, xml_attr(value)));
            }
        }
        if rule["allow_blank"] != false {
            attributes.push_str(r#" allowBlank="1""#);
        }
        attributes.push_str(r#" showInputMessage="1" showErrorMessage="1""#);
        for (key, attribute) in [
            ("error_title", "errorTitle"),
            ("error", "error"),
            ("prompt_title", "promptTitle"),
            ("prompt", "prompt"),
        ] {
            if let Some(value) = rule[key].as_str() {
                attributes.push_str(&format!(r#" {attribute}="{}""#, xml_attr(value)));
            }
        }
        let mut rest = vec![];
        for (name, formula) in ["formula1", "formula2"].iter().zip(formulas) {
            rest.push(Part::Text(format!("<{prefix}{name}>")));
            rest.push(Part::Formula(formula.clone(), false));
            rest.push(Part::Text(format!("</{prefix}{name}>")));
        }
        rest.push(Part::Text(format!("</{prefix}dataValidation>")));
        let opening = format!(
            r#"<{prefix}dataValidation{attributes} sqref="{}">"#,
            xml_attr(&sqref(&areas)?)
        );
        let written = Written {
            opening,
            parts: rest,
            extended: false,
        };
        sheet.validations.add(written, areas);
        Ok(())
    }

    /// Adds a conditional format over `areas` ahead of the others, as Excel
    /// puts it, its formulas `formulas` as seen from the first.
    pub(super) fn add_conditional_format(
        &mut self,
        part: &str,
        areas: Vec<Area>,
        rule: &Value,
        formulas: &[String],
    ) -> Result<()> {
        let differential = match &mut self.differential {
            Some(differential) => differential,
            none => none.insert(Differential::read(self.writing)?),
        };
        let dxf = differential.add(&rule["format"]);
        let sheet = self.sheet(part)?;
        let prefix = sheet.prefix()?;
        let mut attributes = String::new();
        if let Some(operator) = rule["operator"].as_str() {
            attributes.push_str(&format!(r#" operator="{}""#, xml_attr(operator)));
        }
        if rule["stop"] == true {
            attributes.push_str(r#" stopIfTrue="1""#);
        }
        let opening = format!(
            r#"<{prefix}conditionalFormatting sqref="{}">"#,
            xml_attr(&sqref(&areas)?)
        );
        sheet.formats_added += 1;
        let mut rest = vec![
            Part::Text(format!(
                r#"<{prefix}cfRule type="{}" dxfId="{dxf}" priority=""#,
                xml_attr(string(&rule["type"])?)
            )),
            Part::Priority(1 - sheet.formats_added),
            Part::Text(format!(r#""{attributes}>"#)),
        ];
        for formula in formulas {
            rest.push(Part::Text(format!("<{prefix}formula>")));
            rest.push(Part::Formula(formula.clone(), false));
            rest.push(Part::Text(format!("</{prefix}formula>")));
        }
        rest.push(Part::Text(format!(
            "</{prefix}cfRule></{prefix}conditionalFormatting>"
        )));
        let written = Written {
            opening,
            parts: rest,
            extended: false,
        };
        sheet.add_format(written, areas);
        Ok(())
    }

    /// Copies what the cells of `source` carry to the place of its size at
    /// the top left of `target`, as Excel pastes them, and returns that
    /// place: what it holds gives way; a rule whose relative references would
    /// read other cells there is written as its own, from its new place.
    pub(super) fn copy(&mut self, part: &str, source: Area, target: Area) -> Result<Area> {
        let (down, right) = away(source, target);
        let dest = shifted(source, down, right)?;
        // The part of a range in the cells copied, where it is pasted.
        let pasted = |area: Area| pasted(area, source, target);
        // All the cells copied carry is read before the place pasted to is
        // cleared: the two may share cells.
        let links = self.links_copied(part, source, pasted)?;
        let rules = self.rules_copied(part, source, (down, right), pasted)?;
        let notes: Vec<(String, String, String)> = match self.notes(part)? {
            Some(notes) => {
                ensure_readable(notes.unreadable.as_ref())?;
                notes
                    .placed
                    .meeting(source)
                    .into_iter()
                    .filter_map(|index| Some((&notes.notes[index], notes.notes[index].area?)))
                    .map(|(note, area)| {
                        let cell = pasted(area)?.render()?;
                        Ok((cell, note.text.clone(), note.author.clone()))
                    })
                    .collect::<Result<_>>()?
            }
            _ => vec![],
        };
        self.clear_links(part, dest)?;
        self.clear_notes(part, dest)?;
        self.clear_validations(part, dest)?;
        self.clear_conditional_formats(part, dest)?;
        for link in links {
            self.add_link(
                part,
                &link.range,
                link.location.as_deref(),
                link.url.as_deref(),
                link.tooltip.as_deref(),
            )?;
        }
        self.add_copied(part, rules)?;
        for (cell, text, author) in notes {
            self.set_note(part, &cell, &text, &author)?;
        }
        Ok(dest)
    }

    fn links_copied(
        &mut self,
        part: &str,
        source: Area,
        pasted: impl Fn(Area) -> Result<Area>,
    ) -> Result<Vec<CopiedLink>> {
        let links = &self.sheet(part)?.links;
        ensure_readable(links.unreadable.as_ref())?;
        let mut copied: Vec<CopiedLink> = links
            .placed
            .meeting(source)
            .into_iter()
            .filter_map(|index| Some((&links.items[index], links.items[index].area?)))
            .map(|(link, area)| {
                Ok(CopiedLink {
                    range: pasted(area)?.render()?,
                    location: link.location.clone(),
                    url: link.relationship.clone(),
                    tooltip: link.tooltip.clone(),
                })
            })
            .collect::<Result<_>>()?;
        for link in &mut copied {
            if let Some(id) = link.url.take() {
                link.url = self.relations(part)?.targets.get(&id).cloned();
            }
        }
        Ok(copied)
    }

    fn rules_copied(
        &mut self,
        part: &str,
        source: Area,
        (down, right): (i64, i64),
        pasted: impl Fn(Area) -> Result<Area>,
    ) -> Result<Vec<CopiedRule>> {
        let sheet = self.sheet(part)?;
        let prefix = sheet.prefix.clone().unwrap_or_default();
        let mut copied = vec![];
        let mut identities =
            Identities::new(part, source, sheet.formats.rules.len(), (down, right));
        for formats in [false, true] {
            let rules = if formats {
                &sheet.formats
            } else {
                &sheet.validations
            };
            ensure_readable(rules.unreadable.as_ref())?;
            for (rule, areas) in rules.covering(source) {
                let (Some(base), Some(first)) = (rules.rules[rule].base, areas.first()) else {
                    continue;
                };
                // Relative references read from the cell the rule is seen from.
                let first = shared(*first, source);
                let rows_by = i64::from(first.first_row()) - i64::from(base.1) + down;
                let columns_by = i64::from(first.first_column()) - i64::from(base.0) + right;
                let areas = areas
                    .into_iter()
                    .map(&pasted)
                    .collect::<Result<Vec<Area>>>()?;
                let cells = sqref(&areas)?;
                let mut written = rules.parts(&sheet.text, rule, &prefix)?;
                let mut same = true;
                for part in &mut written.parts {
                    match part {
                        Part::Formula(formula, _) => {
                            let moved =
                                super::references::shift_relative(formula, rows_by, columns_by)?;
                            same &= moved == *formula;
                            *formula = moved;
                        }
                        Part::Text(text) if formats => *text = identities.renewed(text),
                        Part::Cells(held) => held.clone_from(&cells),
                        _ => {}
                    }
                }
                if !written.extended {
                    written.opening = set_xml_attribute(&written.opening, "sqref", &cells)?;
                }
                copied.push(CopiedRule {
                    formats,
                    // A validation reading the same cells from the copies
                    // covers them too, as Excel extends it.
                    extended: (same && !formats).then_some(rule),
                    written,
                    areas,
                });
            }
        }
        Ok(copied)
    }

    fn add_copied(&mut self, part: &str, rules: Vec<CopiedRule>) -> Result<()> {
        let sheet = self.sheet(part)?;
        for rule in rules {
            if let Some(extended) = rule
                .extended
                .filter(|rule| !sheet.validations.rules[*rule].gone)
            {
                sheet.validations.extend(extended, rule.areas);
                continue;
            }
            // Its base goes from the cells copied to its new place; the
            // formulas of one the same everywhere stay as they are.
            if !rule.formats {
                sheet.validations.add(rule.written, rule.areas);
                continue;
            }
            // The copies are evaluated after the rules they copy.
            let mut last = sheet
                .numbered
                .last_key_value()
                .map_or(-sheet.formats_added, |(priority, _)| *priority);
            let mut written = rule.written;
            written.parts = renumbered(written.parts, || {
                last += 1;
                last
            })?;
            sheet.add_format(written, rule.areas);
        }
        Ok(())
    }

    pub(super) fn set_note(
        &mut self,
        part: &str,
        cell: &str,
        text: &str,
        author: &str,
    ) -> Result<()> {
        if !matches!(self.notes.get(part), Some(Some(_))) {
            // Making the parts of its notes changes the worksheet.
            self.settle(part)?;
            let parts = note_parts(self.writing, part, true)?.context("note parts")?;
            let notes = Notes::read(self.writing, part, parts)?;
            self.notes.insert(part.to_owned(), Some(notes));
        }
        self.notes
            .get_mut(part)
            .and_then(Option::as_mut)
            .context("note parts")?
            .set(cell, text, author)
    }

    /// The notes of the sheet `part`.
    fn notes(&mut self, part: &str) -> Result<Option<&mut Notes>> {
        if !self.notes.contains_key(part) {
            let notes = note_parts(self.writing, part, false)?
                .map(|parts| Notes::read(self.writing, part, parts))
                .transpose()?;
            self.notes.insert(part.to_owned(), notes);
        }
        Ok(self.notes.get_mut(part).and_then(Option::as_mut))
    }

    pub(super) fn clear_notes(&mut self, part: &str, area: Area) -> Result<()> {
        self.notes(part)?.map_or(Ok(()), |notes| notes.clear(area))
    }

    /// Writes what is held of the sheet `part`, for what changes its parts
    /// themselves; the next operation on it reads them again.
    fn settle(&mut self, part: &str) -> Result<()> {
        if let Some(sheet) = self.sheets.remove(part) {
            sheet.write(self.writing, part)?;
        }
        if let Some(Some(notes)) = self.notes.remove(part) {
            notes.write(self.writing)?;
        }
        Ok(())
    }

    /// Writes all that is held.
    pub(super) fn finish(mut self) -> Result<()> {
        let parts: BTreeSet<String> = self
            .sheets
            .keys()
            .chain(self.notes.keys())
            .cloned()
            .collect();
        for part in parts {
            self.settle(&part)?;
        }
        if let Some(differential) = self.differential {
            differential.write(self.writing)?;
        }
        if let Some(tables) = self.tables {
            tables.write(self.writing)?;
        }
        Ok(())
    }
}
