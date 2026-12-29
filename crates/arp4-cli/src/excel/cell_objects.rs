//! What cells carry besides their values and formats: links (`<hyperlinks>`),
//! notes (comments with their VML shapes), data validations and conditional
//! formats. The extraction reads them, and operations set or clear them on a
//! range (`set_link`, `clear_links`, `set_note`, `clear_notes`,
//! `set_validation`, `clear_validations`, `add_conditional_format`,
//! `clear_conditional_formats`). Like a format operation, each names its
//! range in the cells the operations recorded before it leave and is written
//! last, after the row and column operations, into the cells they leave; the
//! operations recorded after it move its range as they move the cells.
use super::carried::{Carried, LinkText, Moment, Placed};
use super::*;
use foldhash::{HashMap, HashSet};

/// The members of a worksheet in the order its schema gives them.
const WORKSHEET_ORDER: [&str; 39] = [
    "sheetPr",
    "dimension",
    "sheetViews",
    "sheetFormatPr",
    "cols",
    "sheetData",
    "sheetCalcPr",
    "sheetProtection",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "drawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

/// What an operation does to the cells of its range.
#[derive(Clone, Debug, PartialEq)]
pub enum CellObjectKind {
    /// A link to a place in the workbook (`location`, `Sheet!A1` or a name)
    /// or to a URL, replacing the links of the range.
    Link {
        location: Option<String>,
        url: Option<String>,
        tooltip: Option<String>,
        /// The text Excel keeps with the link, of one moved with its cells.
        display: Option<String>,
        /// Leave the cells' format as it is, without the look of a link.
        keep_format: bool,
    },
    ClearLinks,
    /// A note with this text on the range's top left cell.
    Note {
        text: String,
        author: String,
    },
    ClearNotes,
    /// A data validation over the range, replacing the ones there.
    Validation(Value),
    ClearValidations,
    /// A conditional format over the range, ahead of the others.
    ConditionalFormat(Value),
    ClearConditionalFormats,
    /// The links, notes, validations and conditional formats of the range
    /// copied to the place of its size at `to` (`copy_cells`), as Excel
    /// pastes them: of formats alone, the conditional formats.
    Copy {
        to: String,
        formats_only: bool,
    },
    /// The range made an Excel table: its first row the headings, with a
    /// filter and the table style named, none for no style.
    Table {
        name: Option<String>,
        style: Option<String>,
    },
}

/// An operation setting or clearing what cells carry.
#[derive(Clone, Debug)]
pub struct CellObjectOperation {
    pub id: String,
    pub sheet: String,
    pub range: String,
    pub kind: CellObjectKind,
    /// How many row and column operations were recorded before it.
    pub preceding: usize,
}

/// The operation kinds of this module.
pub const KINDS: [&str; 9] = [
    "make_table",
    "set_link",
    "clear_links",
    "set_note",
    "clear_notes",
    "set_validation",
    "clear_validations",
    "add_conditional_format",
    "clear_conditional_formats",
];

const TABLE_NAME: &str = "a table name starts with a letter or an underscore, holds letters, digits, underscores and periods, and is no cell address (A1 or R1C1)";

/// Whether `name` is a name Excel takes for a table.
fn table_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && characters.all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && name.chars().count() <= 255
        && coordinate(&name.to_ascii_uppercase()).is_err()
        && !r1c1(name)
}

/// Whether `name` reads as a reference in R1C1 notation (`R`, `C`, `RC`,
/// `R2C`, `R1C1`), which Excel refuses as a name.
fn r1c1(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    match upper.strip_prefix('R') {
        Some(rest) => match rest.split_once('C') {
            Some((row, column)) => digits(row) && digits(column),
            None => rest.is_empty(),
        },
        None => upper == "C",
    }
}

/// The formulas of the rule of a validation or a conditional format.
fn rule_formulas(rule: &Value) -> impl Iterator<Item = &str> {
    let listed = rule["formulas"].as_array().into_iter().flatten();
    [&rule["formula1"], &rule["formula2"]]
        .into_iter()
        .chain(listed)
        .filter_map(Value::as_str)
}

/// The `rule` of the operation `id`, whose formulas Excel can read and which
/// reaches nothing outside the workbook, as Excel takes no rule that does.
fn checked_rule(id: &str, rule: &Value) -> Result<Value> {
    for formula in rule_formulas(rule) {
        if let Some(reached) = external_reference(formula) {
            bail!(
                "the rule of operation {id} reaches {reached}: a rule takes nothing from outside the workbook; documents operations remove takes it back"
            );
        }
        if let Err(error) = check_formula(formula) {
            bail!(
                "the formula {formula} of operation {id} cannot be read: {error}; documents operations remove takes it back"
            );
        }
    }
    if let Some(code) = rule["format"]["number_format"].as_str() {
        super::number_format::check(code).with_context(|| {
            format!("the format of operation {id}; documents operations remove takes it back")
        })?;
    }
    Ok(rule.clone())
}

/// Checks that the names the rules and links of `operations` use are defined
/// in the workbook of `parts`: Excel shows no list, no format and no target
/// for one that is not.
fn ensure_names_defined(
    parts: &BTreeMap<String, Vec<u8>>,
    operations: &[CellObjectOperation],
) -> Result<()> {
    let mut defined: Option<BTreeSet<String>> = None;
    for operation in operations {
        let (formulas, link): (Vec<&str>, bool) = match &operation.kind {
            CellObjectKind::Validation(rule) | CellObjectKind::ConditionalFormat(rule) => {
                (rule_formulas(rule).collect(), false)
            }
            CellObjectKind::Link {
                location: Some(location),
                ..
            } => (vec![location.as_str()], true),
            _ => continue,
        };
        for name in formulas.into_iter().flat_map(defined_names) {
            let known = match &defined {
                Some(known) => known,
                None => defined.insert(names_of(parts)?),
            };
            if known.contains(&name.to_lowercase())
                || link && known.contains(&format!("[{}", name.to_lowercase()))
            {
                continue;
            }
            bail!(
                "operation {} uses the name {name}, which the workbook does not define{}",
                operation.id,
                if link {
                    "; a link goes to a cell, such as 'Sheet 2'!B5, or a defined name"
                } else {
                    "; a text in a formula is written in double quotes"
                }
            );
        }
    }
    Ok(())
}

/// The names the workbook of `parts` defines, in lower case, and those of its
/// tables after a `[`.
fn names_of(parts: &BTreeMap<String, Vec<u8>>) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    if let Some(workbook) = parts.get("xl/workbook.xml") {
        let doc = xml(workbook)?;
        let list = child(doc.root_element(), "definedNames");
        names.extend(
            list.into_iter()
                .flat_map(|list| list.children())
                .filter_map(|name| Some(name.attribute("name")?.to_lowercase())),
        );
    }
    for (_, table) in parts
        .iter()
        .filter(|(part, _)| part.starts_with("xl/tables/") && part.ends_with(".xml"))
    {
        let doc = xml(table)?;
        let name = doc.root_element().attribute("displayName");
        names.extend(name.map(|name| format!("[{}", name.to_lowercase())));
    }
    Ok(names)
}

/// The operations of `values` this module writes, in the order recorded.
pub fn parse_cell_object_operations(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
) -> Result<Vec<CellObjectOperation>> {
    let sheet_names: BTreeSet<String> = sheets
        .iter()
        .map(|sheet| string(&sheet.fields()["name"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    let mut ids = BTreeSet::new();
    let mut operations = vec![];
    let mut preceding = 0;
    for value in values {
        let Some(kind) = value["kind"]
            .as_str()
            .filter(|kind| KINDS.contains(kind) || *kind == "copy_cells")
        else {
            preceding += usize::from(super::operations::structural(value));
            continue;
        };
        let (id, sheet) = super::operations::operation_header(value, &sheet_names, &mut ids)?;
        let range = string(&value["range"])?.to_owned();
        Area::parse(&range)?;
        let text = |name: &str| value[name].as_str().map(str::to_owned);
        let kind = match kind {
            "set_link" => {
                let (location, url) = (text("location"), text("url"));
                ensure!(
                    location.is_some() != url.is_some(),
                    "a link goes to a location or a URL"
                );
                CellObjectKind::Link {
                    location,
                    url,
                    tooltip: text("tooltip"),
                    display: text("display"),
                    keep_format: value["keep_format"] == true,
                }
            }
            "clear_links" => CellObjectKind::ClearLinks,
            "set_note" => CellObjectKind::Note {
                text: string(&value["text"])?.to_owned(),
                author: text("author").unwrap_or_default(),
            },
            "clear_notes" => CellObjectKind::ClearNotes,
            "set_validation" => CellObjectKind::Validation(checked_rule(&id, &value["rule"])?),
            "clear_validations" => CellObjectKind::ClearValidations,
            "add_conditional_format" => {
                CellObjectKind::ConditionalFormat(checked_rule(&id, &value["rule"])?)
            }
            "copy_cells" => CellObjectKind::Copy {
                to: string(&value["to"])?.to_owned(),
                formats_only: value["formats_only"] == true,
            },
            "make_table" => {
                let (name, style) = (text("name"), text("style"));
                if let Some(name) = &name {
                    ensure!(table_name(name), "{}", TABLE_NAME);
                }
                if style.is_some() {
                    crate::data::validate_member("make_table", "style", &value["style"])
                        .map_err(|rule| anyhow::anyhow!("the table style: {rule}"))?;
                }
                CellObjectKind::Table { name, style }
            }
            _ => CellObjectKind::ClearConditionalFormats,
        };
        operations.push(CellObjectOperation {
            id,
            sheet,
            range,
            kind,
            preceding,
        });
    }
    Ok(operations)
}

// ---------------------------------------------------------------- reading

/// The links of a worksheet: the cells (`range`) and where each goes, a
/// `location` in the workbook or a `url`, with its `tooltip`.
pub(super) fn extract_links(
    parts: &BTreeMap<String, Vec<u8>>,
    sheet_part: &str,
    worksheet: Node<'_, '_>,
) -> Result<Vec<Value>> {
    let Some(list) = child(worksheet, "hyperlinks") else {
        return Ok(vec![]);
    };
    let rels = parts
        .get(&relationships_part(sheet_part)?)
        .map(|bytes| std::str::from_utf8(bytes))
        .transpose()?;
    // Parsed once, not for each link, as it has an entry per link to a URL,
    // and only when a link names one.
    let named = list.children().any(|n| n.has_attribute((REL, "id")));
    let rels = rels.filter(|_| named);
    let rels = rels.map(|rels| xml(rels.as_bytes())).transpose()?;
    let rels = rels.as_ref().map(Relationships::new);
    let mut links = vec![];
    for link in list
        .children()
        .filter(|n| n.has_tag_name((NS, "hyperlink")))
    {
        let mut entry = json!({"range":link.attribute("ref").context("link without its cells")?});
        if let Some(location) = link.attribute("location") {
            entry["location"] = json!(location);
        }
        if let (Some(id), Some(rels)) = (link.attribute((REL, "id")), &rels)
            && let Some((_, target)) = rels.get(id)?
        {
            entry["url"] = json!(target);
        }
        if let Some(tooltip) = link.attribute("tooltip") {
            entry["tooltip"] = json!(tooltip);
        }
        links.push(entry);
    }
    Ok(links)
}

/// The data validations of a worksheet, those of its extension list (which
/// Excel writes for lists on other sheets) included: the cells (`range`),
/// the type, operator, formulas, whether blanks pass, and the messages.
pub(super) fn extract_validations(worksheet: Node<'_, '_>) -> Vec<Value> {
    let mut validations = vec![];
    let ext = worksheet
        .descendants()
        .filter(|n| n.has_tag_name((X14, "dataValidation")));
    let main = child(worksheet, "dataValidations")
        .into_iter()
        .flat_map(|list| {
            list.children()
                .filter(|n| n.has_tag_name((NS, "dataValidation")))
        });
    for node in main.chain(ext) {
        let extended = node.has_tag_name((X14, "dataValidation"));
        let range = if extended {
            node.children()
                .find(|n| n.has_tag_name((XM, "sqref")))
                .and_then(|n| n.text())
        } else {
            node.attribute("sqref")
        };
        let mut entry = json!({"range":range.unwrap_or_default(),
            "type":node.attribute("type").unwrap_or("none"),
            "allow_blank":node.attribute("allowBlank").is_some_and(|v| v == "1" || v == "true")});
        for (attribute, key) in [
            ("operator", "operator"),
            ("errorStyle", "error_style"),
            ("promptTitle", "prompt_title"),
            ("prompt", "prompt"),
            ("errorTitle", "error_title"),
            ("error", "error"),
        ] {
            if let Some(value) = node.attribute(attribute) {
                entry[key] = json!(value);
            }
        }
        for name in ["formula1", "formula2"] {
            let formula = node
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == name)
                .and_then(|f| {
                    if extended {
                        f.children()
                            .find(|n| n.has_tag_name((XM, "f")))
                            .and_then(|n| n.text())
                    } else {
                        f.text()
                    }
                });
            if let Some(formula) = formula {
                entry[name] = json!(formula);
            }
        }
        validations.push(entry);
    }
    validations
}

/// The conditional formats of a worksheet, those of its extension list
/// included: the cells (`range`) and their rules in order, each with its
/// type, operator, formulas, priority and the format it gives (`format`, as
/// `dxfs` gives the differential formats of the styles part).
pub(super) fn extract_conditional_formats(worksheet: Node<'_, '_>, dxfs: &[Value]) -> Vec<Value> {
    let mut formats = vec![];
    let main = worksheet
        .children()
        .filter(|n| n.has_tag_name((NS, "conditionalFormatting")));
    let ext = worksheet
        .descendants()
        .filter(|n| n.has_tag_name((X14, "conditionalFormatting")));
    for node in main.chain(ext) {
        let extended = node.has_tag_name((X14, "conditionalFormatting"));
        let range = if extended {
            node.children()
                .find(|n| n.has_tag_name((XM, "sqref")))
                .and_then(|n| n.text())
        } else {
            node.attribute("sqref")
        };
        let rules: Vec<Value> = node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "cfRule")
            .map(|rule| {
                let formulas: Vec<&str> = rule
                    .descendants()
                    .filter(|n| n.has_tag_name((NS, "formula")) || n.has_tag_name((XM, "f")))
                    .filter_map(|n| n.text())
                    .collect();
                let mut entry = json!({"type":rule.attribute("type").unwrap_or_default(),
                    "priority":rule.attribute("priority").and_then(|p| p.parse::<u64>().ok()),
                    "formulas":formulas});
                if let Some(operator) = rule.attribute("operator") {
                    entry["operator"] = json!(operator);
                }
                if rule
                    .attribute("stopIfTrue")
                    .is_some_and(|v| v == "1" || v == "true")
                {
                    entry["stop"] = json!(true);
                }
                if let Some(format) = rule
                    .attribute("dxfId")
                    .and_then(|id| id.parse::<usize>().ok())
                    .and_then(|id| dxfs.get(id))
                {
                    entry["format"] = format.clone();
                }
                entry
            })
            .collect();
        formats.push(json!({"range":range.unwrap_or_default(),"rules":rules}));
    }
    formats
}

/// The differential formats of a styles part, as conditional formats give
/// them: the fill color, font color and emphasis, number format.
pub(super) fn differential_formats(styles: Option<&[u8]>) -> Result<Vec<Value>> {
    let Some(styles) = styles else {
        return Ok(vec![]);
    };
    let doc = xml(styles)?;
    let Some(list) = child(doc.root_element(), "dxfs") else {
        return Ok(vec![]);
    };
    let rgb = |node: Option<Node<'_, '_>>| -> Option<String> {
        crate::fonts::argb_rgb(node?.attribute("rgb")?)
    };
    Ok(list
        .children()
        .filter(|n| n.has_tag_name((NS, "dxf")))
        .map(|dxf| {
            let mut format = json!({});
            if let Some(font) = child(dxf, "font") {
                for (name, key) in [("b", "bold"), ("i", "italic"), ("strike", "strike")] {
                    if let Some(node) = child(font, name) {
                        format[key] = json!(
                            node.attribute("val")
                                .is_none_or(|v| v == "1" || v == "true")
                        );
                    }
                }
                if let Some(color) = rgb(child(font, "color")) {
                    format["font_color"] = json!(color);
                }
            }
            if let Some(fill) = child(dxf, "fill").and_then(|fill| child(fill, "patternFill")) {
                // A solid fill of a differential format is its background.
                if let Some(color) =
                    rgb(child(fill, "bgColor")).or_else(|| rgb(child(fill, "fgColor")))
                {
                    format["fill"] = json!(color);
                }
            }
            if let Some(code) = child(dxf, "numFmt").and_then(|n| n.attribute("formatCode")) {
                format["number_format"] = json!(code);
            }
            format
        })
        .collect())
}

// ---------------------------------------------------------------- areas

/// The bounds of `area`: (first column, last column, first row, last row).
pub(super) fn bounds(area: Area) -> (u32, u32, u32, u32) {
    let (c0, c1) = area.columns.unwrap_or((1, MAX_COLUMN));
    let (r0, r1) = area.rows.unwrap_or((1, MAX_ROW));
    (c0, c1, r0, r1)
}

pub(super) fn meets(a: Area, b: Area) -> bool {
    let ((a0, a1, a2, a3), (b0, b1, b2, b3)) = (bounds(a), bounds(b));
    a0 <= b1 && b0 <= a1 && a2 <= b3 && b2 <= a3
}

/// The parts of `area` outside `cut`.
pub(super) fn subtract(area: Area, cut: Area) -> Vec<Area> {
    if !meets(area, cut) {
        return vec![area];
    }
    let (c0, c1, r0, r1) = bounds(area);
    let (x0, x1, y0, y1) = bounds(cut);
    let rect = |c: (u32, u32), r: (u32, u32)| Area {
        columns: Some(c),
        rows: Some(r),
    };
    let mut parts = vec![];
    if y0 > r0 {
        parts.push(rect((c0, c1), (r0, y0 - 1)));
    }
    if y1 < r1 {
        parts.push(rect((c0, c1), (y1 + 1, r1)));
    }
    let (top, bottom) = (r0.max(y0), r1.min(y1));
    if x0 > c0 {
        parts.push(rect((c0, x0 - 1), (top, bottom)));
    }
    if x1 < c1 {
        parts.push(rect((x1 + 1, c1), (top, bottom)));
    }
    parts
}

// ---------------------------------------------------------------- writing

/// Where the worksheet's schema has the member `name` of the worksheet `text`,
/// which `doc` is parsed from: after the last member before it.
pub(super) fn member_place(doc: &Document<'_>, text: &str, name: &str) -> Result<usize> {
    let root = doc.root_element();
    let rank = WORKSHEET_ORDER
        .iter()
        .position(|member| *member == name)
        .context("unknown worksheet member")?;
    let after = root.children().filter(Node::is_element).rfind(|node| {
        node.tag_name().namespace() == Some(NS)
            && WORKSHEET_ORDER[..=rank].contains(&node.tag_name().name())
    });
    Ok(match after {
        Some(node) => node.range().end,
        None => {
            let (opening, _) = xml_opening(&text[root.range()])?;
            root.range().start + opening.len()
        }
    })
}

/// `text` (a worksheet) with `element` put among the worksheet's members
/// where its schema orders `name`.
pub(super) fn insert_member(text: &str, name: &str, element: &str) -> Result<String> {
    let at = member_place(&xml(text.as_bytes())?, text, name)?;
    let mut out = text.to_owned();
    out.insert_str(at, element);
    Ok(out)
}

/// The prefix the worksheet `text` writes its own elements with (`x:`), or
/// none.
pub(super) fn prefix_of(text: &str) -> Result<String> {
    let doc = xml(text.as_bytes())?;
    Ok(element_tag(&text[doc.root_element().range()])?
        .strip_suffix("worksheet")
        .context("invalid worksheet tag")?
        .to_owned())
}

/// The workbook being written: its parts as the operations change them.
pub(super) struct Writing<'a> {
    pub(super) book: &'a Workbook,
    pub(super) patched: BTreeMap<String, Vec<u8>>,
    pub(super) removed: BTreeSet<String>,
}

impl Writing<'_> {
    pub(super) fn text(&self, part: &str) -> Result<Option<String>> {
        if self.removed.contains(part) {
            return Ok(None);
        }
        Ok(
            match self.patched.get(part).or_else(|| self.book.parts.get(part)) {
                Some(bytes) => Some(String::from_utf8(bytes.clone())?),
                None => None,
            },
        )
    }

    pub(super) fn set(&mut self, part: &str, text: String) {
        self.removed.remove(part);
        self.patched.insert(part.to_owned(), text.into_bytes());
    }

    pub(super) fn exists(&self, part: &str) -> bool {
        !self.removed.contains(part)
            && (self.patched.contains_key(part) || self.book.parts.contains_key(part))
    }

    /// The part a relationship of `kind` of `part` targets, with its ID.
    pub(super) fn related(&self, part: &str, kind: &str) -> Result<Option<(String, String)>> {
        let Some(rels) = self.text(&relationships_part(part)?)? else {
            return Ok(None);
        };
        let doc = xml(rels.as_bytes())?;
        for rel in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
        {
            if rel.attribute("Type") == Some(kind) {
                let target = rel
                    .attribute("Target")
                    .context("relationship target missing")?;
                return Ok(Some((
                    rel.attribute("Id")
                        .context("relationship ID missing")?
                        .to_owned(),
                    relationship_target(part, target)?,
                )));
            }
        }
        Ok(None)
    }

    /// Adds a relationship of `part`, returning its ID; `external` targets
    /// leave the package.
    pub(super) fn relate(
        &mut self,
        part: &str,
        kind: &str,
        target: &str,
        external: bool,
    ) -> Result<String> {
        let rels_part = relationships_part(part)?;
        let rels = self.text(&rels_part)?;
        let id = relationship_id(rels.as_deref())?;
        let mut text = append_relationship(rels.as_deref(), &id, kind, target)?;
        if external {
            let element = format!(r#"Id="{}""#, xml_attr(&id));
            let at = text.find(&element).context("relationship just added")?;
            text.insert_str(at, r#"TargetMode="External" "#);
        }
        self.set(&rels_part, text);
        Ok(id)
    }

    pub(super) fn content_type(
        &mut self,
        extension: &str,
        kind: &str,
        part: Option<&str>,
    ) -> Result<()> {
        let types = self
            .text("[Content_Types].xml")?
            .context("package without content types")?;
        let updated = ensure_content_type(&types, extension, kind, part)?;
        self.set("[Content_Types].xml", updated);
        Ok(())
    }
}

/// Writes `operations` into the workbook at `path`, which the other edits
/// and the row and column operations `structural` wrote from `original`, and
/// returns the parts they change.
pub(super) fn apply_cell_objects(
    original: &Workbook,
    path: &Path,
    structural: &[StructuralOperation],
    operations: &[CellObjectOperation],
) -> Result<Vec<String>> {
    if operations.is_empty() {
        return Ok(vec![]);
    }
    let book = Workbook::open(path)?;
    ensure_names_defined(&book.parts, operations)?;
    let mut writing = Writing {
        book: &book,
        patched: BTreeMap::new(),
        removed: BTreeSet::new(),
    };
    let mut parts: HashMap<&str, &str> = HashMap::default();
    for sheet in &book.sheets {
        parts
            .entry(string(&sheet["name"])?)
            .or_insert(string(&sheet["part"])?);
    }
    let mut carried = Carried::new(&mut writing, original);
    let mut written = vec![];
    let part_of = |operation: &CellObjectOperation| -> Result<&str> {
        parts
            .get(operation.sheet.as_str())
            .copied()
            .with_context(|| format!("sheet {} is missing", operation.sheet))
    };
    let later_of = |operation: &CellObjectOperation| -> Vec<&StructuralOperation> {
        structural[operation.preceding..]
            .iter()
            .filter(|later| later.sheet == operation.sheet)
            .collect()
    };
    for operation in operations {
        if matches!(operation.kind, CellObjectKind::Note { .. })
            && map_sqref(&operation.range, &later_of(operation), false)?.is_some()
        {
            carried.make_notes(part_of(operation)?)?;
        }
    }
    for operation in operations {
        let part = part_of(operation)?;
        let later = later_of(operation);
        if let CellObjectKind::Copy { to, formats_only } = &operation.kind {
            let copied =
                copy_objects(&mut carried, part, operation, to, *formats_only, structural)?;
            let range: Vec<String> = copied
                .iter()
                .map(|pasted| pasted.to.render())
                .collect::<Result<_>>()?;
            written.push(Written {
                operation,
                range: range.join(" "),
                copied,
            });
            continue;
        }
        if let CellObjectKind::Validation(rule) | CellObjectKind::ConditionalFormat(rule) =
            &operation.kind
        {
            if let Some(range) = write_rule(&mut carried, part, operation, rule, structural)? {
                written.push(Written {
                    operation,
                    range,
                    copied: vec![],
                });
            }
            continue;
        }
        // Rules grow into rows and columns inserted after them, as Excel
        // formats those like the cells before; links and notes stay on theirs.
        let grows = matches!(
            operation.kind,
            CellObjectKind::ClearValidations | CellObjectKind::ClearConditionalFormats
        );
        let linked = write_links(&mut carried, part, operation, structural)?;
        let range = if let CellObjectKind::Table { .. } = &operation.kind {
            carried
                .table_cells(part, &operation.range, &later)
                .with_context(|| format!("operation {}", operation.id))?
        } else {
            match map_sqref(&operation.range, &later, grows)? {
                Some(range) => range,
                None => continue,
            }
        };
        if !linked {
            for part_range in range.split_whitespace() {
                write_one(&mut carried, part, operation, part_range)?;
            }
        }
        written.push(Written {
            operation,
            range,
            copied: vec![],
        });
    }
    carried.finish()?;
    link_looks(&mut writing, &parts, &written, structural)?;
    let Writing {
        patched, removed, ..
    } = writing;
    let mut patched = patched;
    patched.retain(|part, bytes| book.parts.get(part) != Some(bytes) || removed.contains(part));
    if patched.is_empty() && removed.is_empty() {
        ensure_written(&book, &written)?;
        return Ok(vec![]);
    }
    let staged = path.with_extension(format!(
        "objects.{}",
        path.extension()
            .context("workbook without an extension")?
            .to_string_lossy()
    ));
    write_archive_without(&book.raw, &staged, &patched, &removed)?;
    let read = Workbook::open(&staged)?;
    ensure_written(&read, &written)?;
    // What cells carry changes no value.
    for (before, after) in book.cells.iter().zip(&read.cells) {
        let values = |cells: &[Cell]| -> Vec<(String, Value, Option<Box<str>>)> {
            cells
                .iter()
                .map(|cell| {
                    (
                        cell.address.to_string(),
                        cell.value.clone(),
                        cell.formula.clone(),
                    )
                })
                .collect()
        };
        ensure!(
            values(before) == values(after),
            "an operation on links, notes or rules changed cell values"
        );
    }
    fs::rename(&staged, path)?;
    let mut parts: Vec<String> = patched.into_keys().collect();
    parts.extend(removed);
    Ok(parts)
}

/// An operation written, with the range it is over in the cells every
/// operation leaves; of a copy the place pasted to, with the cells copied to
/// each part of it.
struct Written<'a> {
    operation: &'a CellObjectOperation,
    range: String,
    copied: Vec<Pasted>,
}

/// Cells pasted, or inserted since like cells pasted: those they were copied
/// from, or are made like, and where they are.
struct Pasted {
    from: Area,
    to: Area,
    inserted: bool,
}

/// The looks of links given to a sheet and taken off it, as the copies
/// recorded among them carry them on. Of those of a cell the last counts: a
/// link set and cleared leaves the cell as it was.
#[derive(Default)]
struct Looks {
    /// Each with whether it is the look of a link, its cells, and whether
    /// another took its place.
    given: Vec<(bool, Area, bool)>,
    placed: Placed,
}

impl Looks {
    /// Takes the looks off the cells `area`.
    fn take(&mut self, area: Area) {
        for id in self.placed.meeting(area) {
            let (link, whole, replaced) = &mut self.given[id];
            *replaced = true;
            let (link, whole) = (*link, *whole);
            self.placed.remove(id, whole);
            for left in subtract(whole, area) {
                self.give(link, left);
            }
        }
    }

    fn give(&mut self, link: bool, area: Area) {
        self.placed.add(self.given.len(), area);
        self.given.push((link, area, false));
    }

    fn add(&mut self, link: bool, area: Area) {
        self.take(area);
        self.give(link, area);
    }

    /// The looks of the cells copied replace those of the cells pasted to.
    fn copy(&mut self, copies: &[Pasted]) -> Result<()> {
        let pasted: Vec<&Pasted> = copies.iter().filter(|copy| !copy.inserted).collect();
        let mut copied = vec![];
        for copy in &pasted {
            for id in self.placed.meeting(copy.from) {
                let (link, area, _) = self.given[id];
                copied.push((link, super::carried::pasted(area, copy.from, copy.to)?));
            }
        }
        for copy in &pasted {
            self.take(copy.to);
        }
        for (link, area) in copied {
            self.give(link, area);
        }
        Ok(())
    }

    /// The looks left, each cell in one of them at most.
    fn finish(self) -> impl Iterator<Item = (bool, Area)> {
        self.given
            .into_iter()
            .filter(|(_, _, replaced)| !replaced)
            .map(|(link, area, _)| (link, area))
    }
}

/// The row and column operations of a sheet, each with its place among those
/// of the workbook and the lines those it inserts take their format from in
/// turn: found once for all the ranges moved through them.
struct Lines<'a> {
    places: Vec<usize>,
    operations: Vec<&'a StructuralOperation>,
    like: Vec<Vec<Option<u32>>>,
}

impl<'a> Lines<'a> {
    fn new(sheet: &str, structural: &'a [StructuralOperation]) -> Self {
        let (places, operations): (Vec<usize>, Vec<_>) = structural
            .iter()
            .enumerate()
            .filter(|(_, operation)| operation.sheet == sheet)
            .unzip();
        let like = (places.iter().zip(&operations))
            .map(|(&place, operation)| {
                super::formatting::style_lines(operation, &structural[..place])
            })
            .collect();
        Self {
            places,
            operations,
            like,
        }
    }

    /// The cells of `area`, given a format after `preceding` operations of
    /// the workbook, and those inserted since that take it from them.
    fn formatted_like(
        &self,
        area: Area,
        preceding: usize,
    ) -> Result<Vec<super::references::Piece>> {
        let from = self.places.partition_point(|place| *place < preceding);
        pasted_and_like(area, area, &self.operations[from..], |index| {
            self.like[from + index].clone()
        })
    }
}

/// Gives the cells the links of `written` link the look Excel gives them,
/// underlined in the theme's link color, and takes it off the cells whose
/// links are cleared, leaving the rest of their format.
fn link_looks(
    writing: &mut Writing<'_>,
    parts: &HashMap<&str, &str>,
    written: &[Written<'_>],
    structural: &[StructuralOperation],
) -> Result<()> {
    let mut by_part: BTreeMap<&str, Looks> = BTreeMap::new();
    let mut inserted: BTreeMap<&str, Lines<'_>> = BTreeMap::new();
    for one in written {
        let part = *parts
            .get(one.operation.sheet.as_str())
            .context("linked sheet missing")?;
        let link = match &one.operation.kind {
            CellObjectKind::Link { keep_format, .. } if !keep_format => true,
            CellObjectKind::ClearLinks => false,
            CellObjectKind::Copy { .. } => {
                if let Some(looks) = by_part.get_mut(part) {
                    looks.copy(&one.copied)?;
                }
                continue;
            }
            _ => continue,
        };
        let looks = by_part.entry(part).or_default();
        // With the rows inserted since that are formatted like them.
        let CellObjectOperation {
            range,
            preceding,
            sheet,
            ..
        } = one.operation;
        let area = Area::parse(range)?;
        let lines = inserted
            .entry(sheet)
            .or_insert_with(|| Lines::new(sheet, structural));
        for piece in lines.formatted_like(area, *preceding)? {
            looks.add(link, piece.area());
        }
    }
    if by_part.is_empty() {
        return Ok(());
    }
    let source = writing
        .text("xl/styles.xml")?
        .context("the workbook has no styles part, so ARP cannot show links")?;
    let mut styles = super::fonts::StyleFormats::new(&source)?;
    // Each worksheet is read and written once for all the links in it.
    for (part, looks) in by_part {
        let text = writing.text(part)?.context("worksheet missing")?;
        let doc = xml(text.as_bytes())?;
        let mut painting = super::painting::Painting::new(&text, &doc)?;
        for (link, area) in looks.finish() {
            let (c0, c1, r0, r1) = bounds(area);
            painting.restyle(((c0, c1), (r0, r1)), |_, _, current| {
                Ok(Some(if link {
                    styles.with_link_font(current)?
                } else {
                    styles.without_link_font(current)?
                }))
            })?;
        }
        writing.set(part, painting.write()?);
    }
    let finished = styles.finish()?;
    writing.set("xl/styles.xml", finished);
    Ok(())
}

/// Writes the validation or conditional format `rule` of `operation` as the
/// operations recorded after it, those of any sheet in `structural`, leave
/// its cells and the cells its formulas name, returning its ranges; none when its cells
/// are deleted.
fn write_rule(
    carried: &mut Carried<'_, '_>,
    part: &str,
    operation: &CellObjectOperation,
    rule: &Value,
    structural: &[StructuralOperation],
) -> Result<Option<String>> {
    let validation = matches!(operation.kind, CellObjectKind::Validation(_));
    let formulas: Vec<String> = if validation {
        ["formula1", "formula2"]
            .iter()
            .filter_map(|name| rule[*name].as_str())
            .map(str::to_owned)
            .collect()
    } else {
        rule["formulas"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let areas = operation
        .range
        .split_whitespace()
        .map(Area::parse)
        .collect::<Result<_>>()?;
    let course = super::rules::Course::new(areas, formulas, operation.preceding);
    let rules = course
        .clone()
        .written(&operation.sheet, structural)
        .with_context(|| format!("the rule of {}", operation.id))?;
    let mut ranges = vec![];
    for (areas, _) in &rules {
        for area in areas {
            ranges.push(area.render()?);
            if validation {
                carried.clear_validations(part, *area)?;
            }
        }
    }
    for (areas, formulas) in rules {
        if validation {
            carried.add_validation(part, areas, rule, &formulas, course.clone())?;
        } else {
            carried.add_conditional_format(part, areas, rule, &formulas, course.clone())?;
        }
    }
    Ok((!ranges.is_empty()).then(|| ranges.join(" ")))
}

/// Writes `operation` when it sets or clears links, telling whether it does:
/// over the cells of its range as it was recorded, also those deleted since,
/// as that leaves a link in two parts.
fn write_links(
    carried: &mut Carried<'_, '_>,
    part: &str,
    operation: &CellObjectOperation,
    structural: &[StructuralOperation],
) -> Result<bool> {
    let link = match &operation.kind {
        CellObjectKind::Link {
            location,
            url,
            tooltip,
            display,
            ..
        } => Some((
            url,
            LinkText {
                location: location.clone(),
                tooltip: tooltip.clone(),
                display: display.clone(),
            },
        )),
        CellObjectKind::ClearLinks => None,
        _ => return Ok(false),
    };
    let at = Moment {
        sheet: &operation.sheet,
        structural,
        preceding: operation.preceding,
    };
    let area = Area::parse(&operation.range)?;
    carried.clear_links(part, at, area)?;
    if let Some((url, text)) = link {
        carried.add_link(part, at, area, url.as_deref(), &text)?;
    }
    Ok(true)
}

/// Writes one operation over one range of the sheet `part`.
fn write_one(
    carried: &mut Carried<'_, '_>,
    part: &str,
    operation: &CellObjectOperation,
    range: &str,
) -> Result<()> {
    let area = Area::parse(range)?;
    match &operation.kind {
        CellObjectKind::Note { text, author } => {
            carried.set_note(part, &first_cell(area)?, text, author)
        }
        CellObjectKind::ClearNotes => carried.clear_notes(part, area),
        CellObjectKind::ClearValidations => carried.clear_validations(part, area),
        CellObjectKind::ClearConditionalFormats => carried.clear_conditional_formats(part, area),
        CellObjectKind::Link { .. }
        | CellObjectKind::ClearLinks
        | CellObjectKind::Copy { .. }
        | CellObjectKind::Validation(_)
        | CellObjectKind::ConditionalFormat(_) => bail!("written by its own function"),
        CellObjectKind::Table { name, style } => {
            carried.make_table(part, range, name.as_deref(), style.as_deref())
        }
    }
}

/// The cell at the top left of `area`, which takes a note given to it.
fn first_cell(area: Area) -> Result<String> {
    Ok(format!(
        "{}{}",
        column_name(area.first_column())?,
        area.first_row()
    ))
}

/// Copies the links, notes, validations and conditional formats of the
/// cells of `operation` (a `copy_cells`), or of them the conditional formats
/// where it copies `formats_only`, to the place at `to`, both moved by
/// the operations of `structural` recorded after it, returning where
/// the two are, part by part. Cells those operations insert after a cell
/// pasted take its rules, as Excel extends them.
fn copy_objects(
    carried: &mut Carried<'_, '_>,
    part: &str,
    operation: &CellObjectOperation,
    to: &str,
    formats_only: bool,
    structural: &[StructuralOperation],
) -> Result<Vec<Pasted>> {
    let (recorded, to) = (Area::parse(&operation.range)?, Area::parse(to)?);
    let own =
        super::references::sheet_operations(&operation.sheet, &structural[operation.preceding..]);
    let source = copied_cells(&operation.id, recorded, &own)?;
    let pieces = pasted_and_like(recorded, to, &own, |index| {
        vec![own[index].at.checked_sub(1).filter(|&line| line > 0)]
    })?;
    carried.copy(
        part,
        &super::carried::Copying {
            sheet: &operation.sheet,
            recorded,
            to,
            source,
            pieces: &pieces,
            formats_only,
            structural,
            preceding: operation.preceding,
        },
    )?;
    Ok(pieces
        .into_iter()
        .map(|piece| Pasted {
            from: piece.copied_from(source),
            to: piece.area(),
            inserted: piece.inserted(),
        })
        .collect())
}

/// Text written as the content of an element.
pub(super) fn xml_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// ---------------------------------------------------------------- checking

/// Each operation is in the workbook `read` back as written: a link, note,
/// validation or conditional format over its range, or none of the cleared
/// ones left there.
fn ensure_written(read: &Workbook, written: &[Written<'_>]) -> Result<()> {
    let mut sheets: HashMap<&str, &Value> = HashMap::default();
    for sheet in &read.sheets {
        sheets.entry(string(&sheet["name"])?).or_insert(sheet);
    }
    let areas = written
        .iter()
        .map(|one| one.range.split_whitespace().map(Area::parse).collect())
        .collect::<Result<Vec<Vec<Area>>>>()?;
    // Only the last operation of a range shows: a later operation on the same
    // things over some of the cells decides what they read back.
    let mut later: HashMap<(&str, u8), Placed> = HashMap::default();
    let mut replaced = vec![false; written.len()];
    let mut next = 0;
    for (index, Written { operation, .. }) in written.iter().enumerate().rev() {
        for family in families(&operation.kind) {
            let placed = later
                .entry((operation.sheet.as_str(), *family))
                .or_default();
            replaced[index] |= areas[index].iter().any(|area| placed.meets(*area));
            for area in &areas[index] {
                placed.add(next, *area);
                next += 1;
            }
        }
    }
    let mut lists: HashMap<(&str, &str), Placed> = HashMap::default();
    let mut notes: HashMap<&str, HashSet<(&str, &str)>> = HashMap::default();
    let mut tables: Option<HashSet<String>> = None;
    for (index, one) in written.iter().enumerate() {
        let Written {
            operation, range, ..
        } = one;
        let name = operation.sheet.as_str();
        let sheet = *sheets.get(name).context("written sheet missing")?;
        if replaced[index] {
            continue;
        }
        let areas = &areas[index];
        let mut covers = |list: &'static str, key: &str| {
            let placed = lists
                .entry((name, list))
                .or_insert_with(|| listed_ranges(sheet, list, key));
            areas.iter().all(|area| placed.meets(*area))
        };
        let fine = match &operation.kind {
            CellObjectKind::Link { .. } => covers("links", "range"),
            CellObjectKind::ClearLinks => !covers("links", "range"),
            CellObjectKind::Note { text, .. } => {
                let notes = notes.entry(name).or_insert_with(|| {
                    sheet["comments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|note| {
                            Some((note["address"].as_str()?, note["text"].as_str()?))
                        })
                        .collect()
                });
                let mut found = true;
                for area in areas {
                    found &= notes.contains(&(first_cell(*area)?.as_str(), text.as_str()));
                }
                found
            }
            CellObjectKind::ClearNotes => !covers("comments", "address"),
            CellObjectKind::Validation(_) => covers("validations", "range"),
            CellObjectKind::ClearValidations => !covers("validations", "range"),
            CellObjectKind::ConditionalFormat(_) => covers("conditional_formats", "range"),
            CellObjectKind::ClearConditionalFormats => !covers("conditional_formats", "range"),
            CellObjectKind::Copy { .. } => true,
            CellObjectKind::Table { .. } => tables
                .get_or_insert_with(|| table_ranges(read))
                .contains(range),
        };
        ensure!(
            fine,
            "{} of {} did not read back as written over {range}",
            operation.id,
            operation.sheet
        );
    }
    Ok(())
}

/// The ranges the entries of `list` of the extracted `sheet` give at `key`.
fn listed_ranges(sheet: &Value, list: &str, key: &str) -> Placed {
    let mut placed = Placed::default();
    let areas = sheet[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry[key].as_str())
        .flat_map(str::split_whitespace)
        .filter_map(|range| Area::parse(range).ok());
    for (id, area) in areas.enumerate() {
        placed.add(id, area);
    }
    placed
}

/// What the tables of the workbook give as `ref`, their ranges among them.
fn table_ranges(read: &Workbook) -> HashSet<String> {
    let mut ranges = HashSet::default();
    for (_, bytes) in read
        .parts
        .iter()
        .filter(|(name, _)| name.starts_with("xl/tables/"))
    {
        let text = String::from_utf8_lossy(bytes);
        ranges.extend(
            text.split("ref=\"")
                .skip(1)
                .filter_map(|rest| Some(rest.split_once('"')?.0.to_owned())),
        );
    }
    ranges
}

/// What a kind sets or clears: those of one number replace each other. A copy
/// replaces the links, notes and rules of the place it is pasted to, one of
/// formats alone its conditional formats.
fn families(kind: &CellObjectKind) -> &'static [u8] {
    use CellObjectKind::*;
    match kind {
        Link { .. } | ClearLinks => &[0],
        Note { .. } | ClearNotes => &[1],
        Validation(_) | ClearValidations => &[2],
        ConditionalFormat(_) | ClearConditionalFormats => &[3],
        Copy {
            formats_only: true, ..
        } => &[3],
        Copy { .. } => &[0, 1, 2, 3],
        Table { .. } => &[4],
    }
}

#[cfg(test)]
mod tests {
    use super::super::carried::HYPERLINK;
    use super::super::made_tables::TABLE;
    use super::*;
    use crate::excel::test_workbook::Package;

    const SHEET: &str = "xl/worksheets/sheet1.xml";
    const SHEET_RELS: &str = "xl/worksheets/_rels/sheet1.xml.rels";
    const STYLES: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><cellXfs count="1"><xf numFmtId="0" fontId="0"/></cellXfs></styleSheet>"#;

    fn pasted_at(to: &str) -> CellObjectKind {
        CellObjectKind::Copy {
            to: to.into(),
            formats_only: false,
        }
    }

    fn area(text: &str) -> Area {
        Area::parse(text).unwrap()
    }

    fn rendered(areas: &[Area]) -> Vec<String> {
        areas.iter().map(|area| area.render().unwrap()).collect()
    }

    /// A worksheet holding `content`, as `Package::content` writes it.
    fn worksheet(content: &str) -> String {
        format!(r#"<worksheet xmlns="{NS}" xmlns:r="{REL}">{content}</worksheet>"#)
    }

    /// The sheet data of rows of texts from A1, an empty text no cell.
    fn texts(rows: &[&[&str]]) -> String {
        let mut data = String::from("<sheetData>");
        for (index, row) in rows.iter().enumerate() {
            let number = index + 1;
            data.push_str(&format!(r#"<row r="{number}">"#));
            for (column, text) in row.iter().enumerate() {
                if !text.is_empty() {
                    let column = column_name(u32::try_from(column).unwrap() + 1).unwrap();
                    data.push_str(&format!(
                        r#"<c r="{column}{number}" t="inlineStr"><is><t>{text}</t></is></c>"#
                    ));
                }
            }
            data.push_str("</row>");
        }
        data.push_str("</sheetData>");
        data
    }

    fn relationships(members: &str) -> String {
        format!(r#"<Relationships xmlns="{PKG_REL}">{members}</Relationships>"#)
    }

    fn writing(book: &Workbook) -> Writing<'_> {
        Writing {
            book,
            patched: BTreeMap::new(),
            removed: BTreeSet::new(),
        }
    }

    /// What `change` does to what the sheets of `writing` carry, written once.
    fn carry(writing: &mut Writing<'_>, change: impl FnOnce(&mut Carried<'_, '_>) -> Result<()>) {
        let book = writing.book;
        let mut carried = Carried::new(writing, book);
        change(&mut carried).unwrap();
        carried.finish().unwrap();
    }

    /// The rule over `range` given with no operation recorded.
    fn given(range: &str, formulas: &[String]) -> super::super::rules::Course {
        super::super::rules::Course::new(vec![area(range)], formulas.to_vec(), 0)
    }

    /// With no operation recorded.
    const START: Moment<'static> = Moment {
        sheet: "S",
        structural: &[],
        preceding: 0,
    };

    /// Copies the cells `source` to the place of their size at the top left
    /// of `to`, no operation recorded since.
    fn paste(carried: &mut Carried<'_, '_>, source: Area, to: Area) -> Result<()> {
        carried.copy(
            SHEET,
            &super::super::carried::Copying {
                sheet: "S",
                recorded: source,
                to,
                source,
                pieces: &super::super::references::pasted_pieces(source, to, &[])?,
                formats_only: false,
                structural: &[],
                preceding: 0,
            },
        )
    }

    fn read(writing: &Writing<'_>, part: &str) -> String {
        writing.text(part).unwrap().unwrap()
    }

    /// The parts of the workbook as `writing` leaves them.
    fn parts(writing: &Writing<'_>) -> BTreeMap<String, Vec<u8>> {
        let mut parts = writing.book.parts.clone();
        parts.extend(writing.patched.clone());
        parts
    }

    /// The local names of the members of the worksheet `text`, in order.
    fn members(text: &str) -> Vec<String> {
        let doc = xml(text.as_bytes()).unwrap();
        doc.root_element()
            .children()
            .filter(Node::is_element)
            .map(|node| node.tag_name().name().to_owned())
            .collect()
    }

    fn operation(id: &str, range: &str, kind: CellObjectKind) -> CellObjectOperation {
        CellObjectOperation {
            id: id.into(),
            sheet: "S".into(),
            range: range.into(),
            kind,
            preceding: 0,
        }
    }

    fn parse(values: &[Value]) -> Result<Vec<CellObjectOperation>> {
        parse_cell_object_operations(values, &[json!({"name":"S"})])
    }

    fn refusal(value: Value) -> String {
        parse(&[value]).unwrap_err().to_string()
    }

    #[test]
    fn a_table_name_reads_as_no_cell_and_keeps_to_its_characters() {
        let longest = format!("T{}", "a".repeat(254));
        for name in [
            "Sales", "_x", "a.b_1", "売上", "Table1", // TABLE is past the last column.
            "XFE1",   // XFE is past the last column too.
            &longest,
        ] {
            assert!(table_name(name), "{name} should be taken");
        }
        let too_long = format!("T{}", "a".repeat(255));
        for name in [
            "",
            "1st",
            ".a",
            "A1",
            "b3",
            "xfd1048576",
            "Sales 2026",
            "a-b",
            &too_long,
            // Excel reads these as R1C1 references and refuses them.
            "R",
            "c",
            "RC",
            "rc",
            "R1C1",
            "R2C",
            "RC3",
            "r10c20",
        ] {
            assert!(!table_name(name), "{name} should be refused");
        }
        for name in ["Rate", "Col", "RC_1", "R1C1x", "CR"] {
            assert!(table_name(name), "{name} should be taken");
        }
    }

    /// An operation keeps how many row and column operations were recorded
    /// before it, so it is moved only by those after it; operations of other
    /// modules that move no cells are not counted.
    #[test]
    fn operations_count_the_row_and_column_operations_recorded_before_them() {
        let operations = parse(&[
            json!({"kind":"insert_rows","sheet":"S","at":1,"count":1}),
            json!({"id":"a","kind":"set_link","sheet":"S","range":"A1","url":"https://example.com","reason":"r"}),
            json!({"kind":"format_cells","sheet":"S","range":"A1"}),
            json!({"kind":"delete_columns","sheet":"S","at":2,"count":1}),
            json!({"id":"b","kind":"set_note","sheet":"S","range":"B2:C3","text":"see","reason":"r"}),
            json!({"id":"c","kind":"copy_cells","sheet":"S","range":"A1:B2","to":"D4","reason":"r"}),
        ])
        .unwrap();
        let seen: Vec<(&str, usize)> = operations
            .iter()
            .map(|operation| (operation.id.as_str(), operation.preceding))
            .collect();
        assert_eq!(seen, [("a", 1), ("b", 2), ("c", 2)]);
        assert_eq!(
            operations[1].kind,
            CellObjectKind::Note {
                text: "see".into(),
                author: String::new()
            }
        );
        assert_eq!(operations[2].kind, pasted_at("D4"));
    }

    #[test]
    fn a_link_goes_to_one_place_and_a_table_takes_only_excel_styles() {
        let link = |extra: Value| {
            let mut value =
                json!({"id":"a","kind":"set_link","sheet":"S","range":"A1","reason":"r"});
            for (key, item) in extra.as_object().unwrap() {
                value[key] = item.clone();
            }
            value
        };
        for extra in [
            json!({}),
            json!({"location":"S!B2","url":"https://example.com"}),
        ] {
            assert!(
                refusal(link(extra.clone())).contains("a location or a URL"),
                "{extra}"
            );
        }
        assert!(parse(&[link(json!({"location":"S!B2"}))]).is_ok());

        let table = |extra: Value| {
            let mut value =
                json!({"id":"t","kind":"make_table","sheet":"S","range":"A1:B3","reason":"r"});
            for (key, item) in extra.as_object().unwrap() {
                value[key] = item.clone();
            }
            value
        };
        for style in [
            "TableStyleLight1",
            "TableStyleMedium28",
            "TableStyleDark11",
            "none",
        ] {
            assert!(parse(&[table(json!({"style":style}))]).is_ok(), "{style}");
        }
        for style in [
            "TableStyleMedium",
            "TableStyleMedium0",
            "TableStyleMedium29",
            "TableStyleLight22",
            "TableStyleDark12",
            "TableStyleMediumX",
            "TableStyleMedium2 ",
            "PivotStyleLight1",
            "Fancy2",
        ] {
            assert!(
                refusal(table(json!({"style":style}))).contains("Excel's table styles"),
                "{style}"
            );
        }
        assert!(refusal(table(json!({"name":"B3"}))).contains("no cell address"));
        assert!(refusal(table(json!({"range":"A1:"}))).contains("invalid Excel range"));
    }

    #[test]
    fn a_cut_area_leaves_the_bands_around_it() {
        for (range, cut, left) in [
            // Missing the range.
            ("B2:C3", "E5", vec!["B2:C3"]),
            // Covering it.
            ("B2:C3", "A1:D4", vec![]),
            ("B2:C3", "B:C", vec![]),
            // Inside it: the rows above and below, then the sides.
            ("A1:C3", "B2", vec!["A1:C1", "A3:C3", "A2", "C2"]),
            // Over a corner.
            ("A1:C3", "C3:D4", vec!["A1:C2", "A3:B3"]),
            // Through it, whole rows or columns.
            ("A1:C3", "2:2", vec!["A1:C1", "A3:C3"]),
            ("A1:C3", "B:B", vec!["A1:A3", "C1:C3"]),
            // A whole column or row less one cell.
            ("B:B", "B5", vec!["B1:B4", "B6:B1048576"]),
            ("2:2", "C2", vec!["A2:B2", "D2:XFD2"]),
        ] {
            assert_eq!(
                rendered(&subtract(area(range), area(cut))),
                left,
                "{range} without {cut}"
            );
        }
    }

    /// The parts left of an area cover each of its cells outside the cut
    /// once, and none inside it.
    #[test]
    fn the_parts_left_of_an_area_cover_its_cells_outside_the_cut_once() {
        let range = area("B2:F7");
        for cut in ["A1", "B2", "D4", "C3:E5", "A4:Z4", "F7:H9", "D:D", "1:3"] {
            let left = subtract(range, area(cut));
            for column in 2..=6 {
                for row in 2..=7 {
                    let cell = Area {
                        columns: Some((column, column)),
                        rows: Some((row, row)),
                    };
                    let covering = left.iter().filter(|part| meets(**part, cell)).count();
                    let expected = usize::from(!meets(area(cut), cell));
                    assert_eq!(covering, expected, "{cut}: {column},{row}");
                }
            }
        }
    }

    /// Ranges of any height are found by the cells they share, whole rows and
    /// columns among them.
    #[test]
    fn placed_ranges_are_found_by_the_cells_they_share() {
        let ranges = ["A1", "C:C", "A2:B9", "1:1", "D5:D6", "A1048576"];
        let mut placed = Placed::default();
        for (id, range) in ranges.iter().enumerate() {
            placed.add(id, area(range));
        }
        for cut in ["A1", "B3", "C1048576", "D4", "D6:E7", "A:A", "2:4", "E2:F3"] {
            let cut = area(cut);
            assert_eq!(
                placed.meets(cut),
                ranges.iter().any(|range| meets(area(range), cut)),
                "{cut:?}"
            );
        }
        assert!(!placed.meets(area("E2:F3")));
    }

    /// A member goes after the last one its schema puts before it, whatever
    /// the prefix, and first when none of those is there.
    #[test]
    fn a_member_is_put_in_the_order_of_the_worksheet_schema() {
        let text = worksheet(
            "<sheetData/><conditionalFormatting/><pageMargins/><legacyDrawing/><extLst/>",
        );
        let at = |name: &str| members(&insert_member(&text, name, &format!("<{name}/>")).unwrap());
        assert_eq!(
            at("hyperlinks"),
            [
                "sheetData",
                "conditionalFormatting",
                "hyperlinks",
                "pageMargins",
                "legacyDrawing",
                "extLst"
            ]
        );
        // A second conditional format goes after the first.
        assert_eq!(
            at("conditionalFormatting")[..3],
            [
                "sheetData",
                "conditionalFormatting",
                "conditionalFormatting"
            ]
        );
        assert_eq!(at("tableParts")[4..], ["tableParts", "extLst"]);
        assert_eq!(at("sheetPr")[..2], ["sheetPr", "sheetData"]);
        assert!(insert_member(&text, "rows", "<rows/>").is_err());

        let prefixed =
            format!(r#"<x:worksheet xmlns:x="{NS}"><x:sheetData/><x:pageMargins/></x:worksheet>"#);
        assert_eq!(prefix_of(&prefixed).unwrap(), "x:");
        assert_eq!(prefix_of(&text).unwrap(), "");
        assert_eq!(
            members(&insert_member(&prefixed, "dataValidations", "<x:dataValidations/>").unwrap()),
            ["sheetData", "dataValidations", "pageMargins"]
        );
    }

    /// A part set after it was removed is there again; a removed part reads
    /// as none though the workbook holds it.
    #[test]
    fn a_part_reads_as_set_or_removed_over_the_workbook() {
        let book = Package::content("<sheetData/>").workbook();
        let mut writing = writing(&book);
        assert!(read(&writing, SHEET).contains("<sheetData/>"));
        assert!(!writing.exists("xl/comments1.xml"));
        writing.set("xl/comments1.xml", "<comments/>".into());
        assert!(writing.exists("xl/comments1.xml"));
        writing.removed.insert(SHEET.into());
        assert!(!writing.exists(SHEET));
        assert_eq!(writing.text(SHEET).unwrap(), None);
        writing.set(SHEET, worksheet("<sheetData><row r=\"1\"/></sheetData>"));
        assert!(writing.exists(SHEET));
        assert!(read(&writing, SHEET).contains("<row r=\"1\"/>"));
    }

    /// A new relationship takes the first free ID, and only an external one
    /// is marked so. (The kinds given are ones the extraction does not
    /// follow, so their parts need not exist.)
    #[test]
    fn a_relationship_takes_a_free_id() {
        const FIRST: &str = "urn:arp:first";
        const SECOND: &str = "urn:arp:second";
        let book = Package::content("<sheetData/>")
            .part(
                SHEET_RELS,
                relationships(&format!(
                    r#"<Relationship Id="rId1" Type="{FIRST}" Target="../first.xml"/><Relationship Id="rId3" Type="{SECOND}" Target="../drawings/second.xml"/>"#
                )),
            )
            .workbook();
        let mut writing = writing(&book);
        let link = writing
            .relate(SHEET, HYPERLINK, "https://example.com/?a=1&b=2", true)
            .unwrap();
        assert_eq!(link, "rId2");
        let table = writing
            .relate(SHEET, TABLE, "../tables/table1.xml", false)
            .unwrap();
        assert_eq!(table, "rId4");
        let rels = read(&writing, SHEET_RELS);
        let doc = xml(rels.as_bytes()).unwrap();
        let modes: Vec<(&str, Option<&str>)> = doc
            .root_element()
            .children()
            .filter(Node::is_element)
            .map(|n| (n.attribute("Id").unwrap(), n.attribute("TargetMode")))
            .collect();
        assert_eq!(
            modes,
            [
                ("rId1", None),
                ("rId3", None),
                ("rId2", Some("External")),
                ("rId4", None)
            ]
        );
        assert_eq!(
            relationship(&rels, "rId2").unwrap().unwrap().1,
            "https://example.com/?a=1&b=2"
        );
        assert_eq!(
            writing.related(SHEET, SECOND).unwrap(),
            Some(("rId3".into(), "xl/drawings/second.xml".into()))
        );
        assert_eq!(
            relationship_ids(&read(&writing, SHEET_RELS)).unwrap(),
            BTreeSet::from(["rId1".into(), "rId2".into(), "rId3".into(), "rId4".into()])
        );
    }

    /// Links read back as written; clearing some cells takes the links off
    /// them with their relationships, and the list with its last.
    #[test]
    fn links_read_back_and_go_with_their_relationships() {
        let book = Package::content("<sheetData/><pageMargins/>").workbook();
        let mut writing = writing(&book);
        carry(&mut writing, |carried| {
            let text = |location: Option<&str>, tooltip: Option<&str>| LinkText {
                location: location.map(str::to_owned),
                tooltip: tooltip.map(str::to_owned),
                display: None,
            };
            let url = Some("https://example.com");
            carried.add_link(SHEET, START, area("A1"), url, &text(None, Some("Go & see")))?;
            carried.add_link(SHEET, START, area("B2:B3"), None, &text(Some("S!D1"), None))
        });
        let text = read(&writing, SHEET);
        assert_eq!(members(&text), ["sheetData", "hyperlinks", "pageMargins"]);
        let doc = xml(text.as_bytes()).unwrap();
        let links = extract_links(&parts(&writing), SHEET, doc.root_element()).unwrap();
        assert_eq!(
            links,
            [
                json!({"range":"A1","url":"https://example.com","tooltip":"Go & see"}),
                json!({"range":"B2:B3","location":"S!D1"})
            ]
        );

        carry(&mut writing, |c| c.clear_links(SHEET, START, area("A1:A5")));
        let text = read(&writing, SHEET);
        let doc = xml(text.as_bytes()).unwrap();
        let links = extract_links(&parts(&writing), SHEET, doc.root_element()).unwrap();
        assert_eq!(links, [json!({"range":"B2:B3","location":"S!D1"})]);
        assert_eq!(writing.related(SHEET, HYPERLINK).unwrap(), None);

        carry(&mut writing, |c| c.clear_links(SHEET, START, area("2:3")));
        assert_eq!(
            members(&read(&writing, SHEET)),
            ["sheetData", "pageMargins"]
        );
    }

    /// The other cells of a link keep it where some are cleared or linked
    /// elsewhere, and a relationship stays while a link is of it.
    #[test]
    fn a_link_cleared_off_some_cells_stays_on_the_others() {
        let book = Package::content(
            r#"<sheetData/><hyperlinks><hyperlink ref="B2:C4" r:id="rId1" tooltip="t" display="窓口"/><hyperlink ref="E1" r:id="rId1"/></hyperlinks>"#,
        )
        .part(
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="{HYPERLINK}" Target="https://example.com" TargetMode="External"/></Relationships>"#),
        )
        .workbook();
        let mut writing = writing(&book);
        let links = |writing: &Writing<'_>| -> Vec<Value> {
            let text = read(writing, SHEET);
            let doc = xml(text.as_bytes()).unwrap();
            extract_links(&parts(writing), SHEET, doc.root_element()).unwrap()
        };
        let url = |range: &str| json!({"range":range,"url":"https://example.com","tooltip":"t"});
        let single = json!({"range":"E1","url":"https://example.com"});
        carry(&mut writing, |c| c.clear_links(SHEET, START, area("B3")));
        assert_eq!(
            links(&writing),
            [single.clone(), url("B2:C2"), url("B4:C4"), url("C3")]
        );
        // Each keeps the text Excel wrote for the link.
        assert_eq!(
            read(&writing, SHEET).matches(r#"display="窓口""#).count(),
            3
        );
        carry(&mut writing, |c| c.clear_links(SHEET, START, area("A2:C4")));
        assert_eq!(links(&writing), [single]);
        carry(&mut writing, |c| c.clear_links(SHEET, START, area("E1")));
        assert_eq!(writing.related(SHEET, HYPERLINK).unwrap(), None);
    }

    /// A merged cell is cleared whole by its top left cell, as its link is
    /// written over all the cells of the merge.
    #[test]
    fn a_link_cleared_off_a_merged_cell_stays_on_none_it_hides() {
        let book = Package::content(
            r#"<sheetData/><mergeCells count="3"><mergeCell ref="A1:C2"/><mergeCell ref="A3:C3"/><mergeCell ref="E1:E2"/></mergeCells><hyperlinks><hyperlink ref="A1:E3" location="S!B9"/></hyperlinks>"#,
        )
        .workbook();
        let mut writing = writing(&book);
        carry(&mut writing, |c| c.clear_links(SHEET, START, area("A1:A3")));
        let text = read(&writing, SHEET);
        let doc = xml(text.as_bytes()).unwrap();
        let links = extract_links(&parts(&writing), SHEET, doc.root_element()).unwrap();
        let cleared: Vec<&str> = links.iter().filter_map(|l| l["range"].as_str()).collect();
        let left = |cell: &str| {
            cleared.iter().any(|range| {
                let held = Area::parse(range).unwrap();
                meets(held, area(cell))
            })
        };
        for hidden in ["A1", "B1", "C2", "A3", "C3"] {
            assert!(!left(hidden), "{hidden} in {cleared:?}");
        }
        for other in ["D1", "D3", "E1", "E3"] {
            assert!(left(other), "{other} not in {cleared:?}");
        }
    }

    /// Clearing cells from validations keeps each rule's other cells, drops a
    /// rule left with none, and the list with its last rule; the extension
    /// list's rules give up their cells too.
    #[test]
    fn cleared_cells_leave_the_rest_of_each_validation() {
        let book = Package::content(&format!(
            r#"<sheetData/><dataValidations count="2"><dataValidation type="whole" sqref="A1:C3"><formula1>1</formula1></dataValidation><dataValidation type="list" sqref="E1"><formula1>"a,b"</formula1></dataValidation></dataValidations><pageMargins/><extLst><ext uri="x"><x14:dataValidations xmlns:x14="{X14}" xmlns:xm="{XM}" count="1"><x14:dataValidation type="list"><x14:formula1><xm:f>T!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>F1:F4</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst>"#
        ))
        .workbook();
        let mut writing = writing(&book);
        let ranges = |writing: &Writing<'_>| -> Vec<String> {
            let text = read(writing, SHEET);
            let doc = xml(text.as_bytes()).unwrap();
            extract_validations(doc.root_element())
                .iter()
                .map(|v| v["range"].as_str().unwrap().to_owned())
                .collect()
        };
        carry(&mut writing, |c| c.clear_validations(SHEET, area("B2")));
        assert_eq!(ranges(&writing), ["A1:C1 A3:C3 A2 C2", "E1", "F1:F4"]);
        carry(&mut writing, |c| c.clear_validations(SHEET, area("E1:F2")));
        assert_eq!(ranges(&writing), ["A1:C1 A3:C3 A2 C2", "F3:F4"]);
        assert!(read(&writing, SHEET).contains(r#"<dataValidations count="1">"#));
        carry(&mut writing, |c| c.clear_validations(SHEET, area("A:C")));
        assert_eq!(ranges(&writing), ["F3:F4"]);
        assert_eq!(
            members(&read(&writing, SHEET)),
            ["sheetData", "pageMargins", "extLst"]
        );
    }

    #[test]
    fn a_cleared_conditional_format_goes_and_the_others_stay() {
        let book = Package::content(
            r#"<sheetData/><conditionalFormatting sqref="A1:A2"><cfRule type="expression" priority="1"><formula>A1&gt;0</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="B1:B4"><cfRule type="expression" priority="2"><formula>B1&gt;0</formula></cfRule></conditionalFormatting>"#,
        )
        .workbook();
        let mut writing = writing(&book);
        carry(&mut writing, |carried| {
            carried.clear_conditional_formats(SHEET, area("A:A"))?;
            carried.clear_conditional_formats(SHEET, area("B2"))
        });
        let text = read(&writing, SHEET);
        let doc = xml(text.as_bytes()).unwrap();
        let formats = extract_conditional_formats(doc.root_element(), &[]);
        assert_eq!(
            formats,
            [
                json!({"range":"B1 B3:B4","rules":[{"type":"expression","priority":2,"formulas":["B1>0"]}]})
            ]
        );
    }

    /// A validation goes into an empty list, or into a new list before the
    /// links when there is none, and reads back with what it was given.
    #[test]
    fn a_validation_added_reads_back_with_its_rule() {
        let rule = json!({"type":"list","operator":"between","formula1":"\"a,<b>\"","allow_blank":false,"prompt":"Pick one","error_style":"warning"});
        for content in [
            r#"<sheetData/><dataValidations count="0"/><hyperlinks><hyperlink ref="Z1" location="S!A1"/></hyperlinks>"#,
            r#"<sheetData/><hyperlinks><hyperlink ref="Z1" location="S!A1"/></hyperlinks>"#,
        ] {
            let book = Package::content(content).workbook();
            let mut writing = writing(&book);
            carry(&mut writing, |c| {
                let formulas = vec!["\"a,<b>\"".to_owned()];
                let course = given("C1:C3", &formulas);
                c.add_validation(SHEET, vec![area("C1:C3")], &rule, &formulas, course)
            });
            let text = read(&writing, SHEET);
            assert_eq!(
                members(&text),
                ["sheetData", "dataValidations", "hyperlinks"]
            );
            assert!(text.contains(r#"<dataValidations count="1">"#), "{text}");
            let doc = xml(text.as_bytes()).unwrap();
            assert_eq!(
                extract_validations(doc.root_element()),
                [
                    json!({"range":"C1:C3","type":"list","allow_blank":false,"operator":"between","error_style":"warning","prompt":"Pick one","formula1":"\"a,<b>\""})
                ]
            );
        }
    }

    /// A conditional format added goes ahead of the others: it takes
    /// priority 1 and theirs move down; its format is a new differential
    /// format after those of the styles part.
    #[test]
    fn a_conditional_format_added_goes_ahead_with_its_own_format() {
        let styles = STYLES.replace(
            "</cellXfs>",
            r#"</cellXfs><dxfs count="1"><dxf><font><b val="0"/><i/></font><fill><patternFill><fgColor rgb="FF00FF00"/></patternFill></fill></dxf></dxfs>"#,
        );
        let book = Package::content(
            r#"<sheetData/><conditionalFormatting sqref="A1"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>5</formula></cfRule></conditionalFormatting>"#,
        )
        .styles(styles)
        .workbook();
        let mut writing = writing(&book);
        let rule = json!({"type":"expression","stop":true,"formulas":["B1<0"],"format":{"bold":true,"font_color":"FF0000","fill":"FFFF00","number_format":"0.0%"}});
        carry(&mut writing, |c| {
            let formulas = vec!["B1<0".to_owned()];
            let course = given("B1:B5", &formulas);
            c.add_conditional_format(SHEET, vec![area("B1:B5")], &rule, &formulas, course)
        });
        let formats =
            differential_formats(Some(read(&writing, "xl/styles.xml").as_bytes())).unwrap();
        assert_eq!(
            formats,
            [
                json!({"bold":false,"italic":true,"fill":"00FF00"}),
                json!({"bold":true,"font_color":"FF0000","fill":"FFFF00","number_format":"0.0%"})
            ]
        );
        assert!(read(&writing, "xl/styles.xml").contains(r#"<dxfs count="2">"#));
        let text = read(&writing, SHEET);
        let doc = xml(text.as_bytes()).unwrap();
        assert_eq!(
            extract_conditional_formats(doc.root_element(), &formats),
            [
                json!({"range":"A1","rules":[{"type":"cellIs","priority":2,"formulas":["5"],"operator":"greaterThan","format":formats[0]}]}),
                json!({"range":"B1:B5","rules":[{"type":"expression","priority":1,"formulas":["B1<0"],"stop":true,"format":formats[1]}]})
            ]
        );
    }

    #[test]
    fn a_differential_format_prefers_its_background_and_reads_flags_by_value() {
        assert_eq!(differential_formats(None).unwrap(), Vec::<Value>::new());
        let styles = format!(
            r#"<styleSheet xmlns="{NS}"><dxfs count="3"><dxf><font><strike val="true"/><color rgb="FF112233"/></font><fill><patternFill><fgColor rgb="FFAAAAAA"/><bgColor rgb="FFBBBBBB"/></patternFill></fill></dxf><dxf><numFmt numFmtId="200" formatCode="0.00"/></dxf><dxf/></dxfs></styleSheet>"#
        );
        assert_eq!(
            differential_formats(Some(styles.as_bytes())).unwrap(),
            [
                json!({"strike":true,"font_color":"112233","fill":"BBBBBB"}),
                json!({"number_format":"0.00"}),
                json!({})
            ]
        );
    }

    /// A table takes its headings from its first row, the first `Table<n>`
    /// name and part no table of the workbook has, an ID past theirs, a
    /// relationship ID of its own, and a content type; its part goes in the
    /// worksheet's place for table parts.
    #[test]
    fn a_table_made_takes_free_names_and_lists_its_part() {
        let book = Package::content(&format!(
            "{}<pageMargins/><extLst/>",
            texts(&[&["Name", "Qty"], &["a", "1"], &["b", "2"]])
        ))
        .part(
            SHEET_RELS,
            relationships(&format!(
                r#"<Relationship Id="rId1" Type="{HYPERLINK}" Target="https://example.com" TargetMode="External"/>"#
            )),
        )
        .part(
            "xl/tables/table1.xml",
            format!(r#"<table xmlns="{NS}" id="7" name="Other" displayName="TABLE1" ref="A1:A2"/>"#),
        )
        .workbook();
        let mut writing = writing(&book);
        carry(&mut writing, |c| c.make_table(SHEET, "A1:B3", None, None));

        let table = read(&writing, "xl/tables/table2.xml");
        let doc = xml(table.as_bytes()).unwrap();
        let root = doc.root_element();
        assert_eq!(root.attribute("id"), Some("8"));
        assert_eq!(root.attribute("name"), Some("Table2"));
        assert_eq!(root.attribute("ref"), Some("A1:B3"));
        assert_eq!(
            child(root, "autoFilter").unwrap().attribute("ref"),
            Some("A1:B3")
        );
        let columns: Vec<&str> = root
            .descendants()
            .filter(|n| n.has_tag_name((NS, "tableColumn")))
            .map(|n| n.attribute("name").unwrap())
            .collect();
        assert_eq!(columns, ["Name", "Qty"]);
        assert_eq!(
            child(root, "tableStyleInfo").unwrap().attribute("name"),
            Some("TableStyleMedium2")
        );

        assert_eq!(
            writing.related(SHEET, TABLE).unwrap(),
            Some(("rId2".into(), "xl/tables/table2.xml".into()))
        );
        let types = read(&writing, "[Content_Types].xml");
        assert!(
            types.contains(r#"PartName="/xl/tables/table2.xml""#),
            "{types}"
        );
        let text = read(&writing, SHEET);
        assert_eq!(
            members(&text),
            ["sheetData", "pageMargins", "tableParts", "extLst"]
        );
        assert!(
            text.contains(r#"<tableParts count="1"><tablePart"#),
            "{text}"
        );
        assert!(text.contains(r#"r:id="rId2""#), "{text}");
    }

    /// A column of a table is named as its heading reads: the text is
    /// escaped once for the attribute, not once as text and again.
    #[test]
    fn a_table_column_is_named_as_its_heading_reads() {
        let book = Package::content(&texts(&[&["Q&amp;A", "a&lt;b", "\"x\""], &["1", "2", "3"]]))
            .workbook();
        let mut writing = writing(&book);
        carry(&mut writing, |c| c.make_table(SHEET, "A1:C2", None, None));
        let table = read(&writing, "xl/tables/table1.xml");
        let doc = xml(table.as_bytes()).unwrap();
        let columns: Vec<&str> = doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "tableColumn")))
            .map(|n| n.attribute("name").unwrap())
            .collect();
        assert_eq!(columns, ["Q&A", "a<b", "\"x\""]);
    }

    /// A second table of a sheet joins its list of table parts, which is
    /// counted again; without a style it has no style information.
    #[test]
    fn a_table_made_beside_another_joins_the_list_of_table_parts() {
        let book = Package::content(&format!(
            r#"{}<tableParts count="1"><tablePart r:id="rId1"/></tableParts>"#,
            texts(&[&["A", "B", "", "D", "E"], &["1", "2", "", "3", "4"]])
        ))
        .part(
            SHEET_RELS,
            relationships(&format!(
                r#"<Relationship Id="rId1" Type="{TABLE}" Target="../tables/table1.xml"/>"#
            )),
        )
        .part(
            "xl/tables/table1.xml",
            format!(
                r#"<table xmlns="{NS}" id="1" name="Table1" displayName="Table1" ref="A1:B2"/>"#
            ),
        )
        .workbook();
        let mut writing = writing(&book);
        carry(&mut writing, |c| {
            c.make_table(SHEET, "D1:E2", Some("Prices"), Some("none"))
        });
        let text = read(&writing, SHEET);
        let doc = xml(text.as_bytes()).unwrap();
        let list = child(doc.root_element(), "tableParts").unwrap();
        assert_eq!(list.attribute("count"), Some("2"));
        let ids: Vec<&str> = list
            .children()
            .filter_map(|n| n.attribute((REL, "id")))
            .collect();
        assert_eq!(ids, ["rId1", "rId2"]);
        let table = read(&writing, "xl/tables/table2.xml");
        assert!(table.contains(r#"name="Prices""#), "{table}");
        assert!(!table.contains("tableStyleInfo"), "{table}");
    }

    #[test]
    fn a_table_is_refused_over_cells_it_cannot_hold() {
        let book = Package::content(&format!(
            r#"{}<mergeCells count="1"><mergeCell ref="G1:G2"/></mergeCells>"#,
            texts(&[
                &["Name", "name", "", "Qty", "Qty", "Note", "M", "One"],
                &["a", "1", "", "2", "3", "x", "", ""],
                &["b", "2", "", "4", "5", "y", "", ""],
            ])
            // A heading by a formula.
            .replace(
                r#"<c r="F1" t="inlineStr"><is><t>Note</t></is></c>"#,
                r#"<c r="F1" t="str"><f>"Note"</f><v>Note</v></c>"#,
            )
        ))
        .part(
            SHEET_RELS,
            relationships(&format!(
                r#"<Relationship Id="rId1" Type="{TABLE}" Target="../tables/table1.xml"/>"#
            )),
        )
        .part(
            "xl/tables/table1.xml",
            format!(r#"<table xmlns="{NS}" id="1" name="Sales" displayName="Sales" ref="H1:H3"/>"#),
        )
        .workbook();
        for (range, name, problem) in [
            ("A1:B1", None, "is one row"),
            ("A:B", None, "one range of cells"),
            ("A1:B3", None, "given to two columns"),
            ("C1:D3", None, "C1 is in the heading row"),
            ("F1:F3", None, "F1 is in the heading row"),
            ("D1:E3", None, "given to two columns"),
            ("G1:G3", None, "merged cells G1:G2"),
            ("H1:H3", None, "meets the table Sales"),
            ("A1:A3", Some("SALES"), "a table or a defined name SALES"),
        ] {
            let mut writing = writing(&book);
            let error = Carried::new(&mut writing, &book)
                .make_table(SHEET, range, name, None)
                .unwrap_err()
                .to_string();
            assert!(error.contains(problem), "{range}: {error}");
            assert!(writing.patched.is_empty(), "{range}");
        }
    }

    /// A copy carries the links, validations and conditional formats of the
    /// cells: a validation reading the same cells from the copy grows over
    /// it, a rule whose relative references move is written as its own and
    /// evaluated after the rule it copies.
    #[test]
    fn copied_cells_carry_their_links_and_rules() {
        let book = Package::content(
            r#"<sheetData/><conditionalFormatting sqref="A1"><cfRule type="expression" priority="1"><formula>A1&gt;0</formula></cfRule></conditionalFormatting><dataValidations count="1"><dataValidation type="list" sqref="A1:A2"><formula1>$D$1:$D$3</formula1></dataValidation></dataValidations><hyperlinks><hyperlink ref="A1" location="S!D1" tooltip="t"/><hyperlink ref="E9" location="S!D2"/></hyperlinks>"#,
        )
        .workbook();
        let mut writing = writing(&book);
        let copy = operation("c", "A1:A2", pasted_at("C1"));
        carry(&mut writing, |c| {
            copy_objects(c, SHEET, &copy, "C1", false, &[]).map(drop)
        });
        let text = read(&writing, SHEET);
        let doc = xml(text.as_bytes()).unwrap();
        let root = doc.root_element();
        let links: Vec<String> = extract_links(&parts(&writing), SHEET, root)
            .unwrap()
            .iter()
            .map(|link| link["range"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(links, ["A1", "E9", "C1"]);
        assert!(
            text.contains(r#"<hyperlink ref="C1" location="S!D1" tooltip="t"/>"#),
            "{text}"
        );
        assert_eq!(
            extract_validations(root)
                .iter()
                .map(|v| v["range"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["A1:A2 C1:C2"]
        );
        assert_eq!(
            extract_conditional_formats(root, &[]),
            [
                json!({"range":"A1","rules":[{"type":"expression","priority":1,"formulas":["A1>0"]}]}),
                json!({"range":"C1","rules":[{"type":"expression","priority":2,"formulas":["C1>0"]}]})
            ]
        );
    }

    /// The conditional formats and validations of `text` as (ranges,
    /// formulas), those evaluated first before the others.
    fn rules_of(text: &str) -> Vec<(String, Vec<String>)> {
        let doc = xml(text.as_bytes()).unwrap();
        let mut rules = vec![];
        for format in extract_conditional_formats(doc.root_element(), &[]) {
            for rule in format["rules"].as_array().unwrap() {
                let formulas = rule["formulas"].as_array().unwrap();
                rules.push((
                    rule["priority"].as_u64().unwrap(),
                    format["range"].as_str().unwrap().to_owned(),
                    formulas
                        .iter()
                        .map(|formula| formula.as_str().unwrap().to_owned())
                        .collect(),
                ));
            }
        }
        rules.sort();
        let mut rules: Vec<_> = rules.into_iter().map(|(_, r, f)| (r, f)).collect();
        for rule in extract_validations(doc.root_element()) {
            rules.push((
                rule["range"].as_str().unwrap().to_owned(),
                ["formula1", "formula2"]
                    .iter()
                    .filter_map(|name| rule[*name].as_str().map(str::to_owned))
                    .collect(),
            ));
        }
        rules
    }

    fn seen(rules: &[(&str, &str)]) -> Vec<(String, Vec<String>)> {
        rules
            .iter()
            .map(|(range, formula)| ((*range).to_owned(), vec![(*formula).to_owned()]))
            .collect()
    }

    /// Cells copied to a place sharing cells with them carry all they had
    /// before the place was cleared, whichever way they go.
    #[test]
    fn cells_copied_over_themselves_carry_what_they_had() {
        let book = Package::content(
            r#"<sheetData/><conditionalFormatting sqref="B2:B3"><cfRule type="expression" priority="1"><formula>B2&gt;0</formula></cfRule></conditionalFormatting><dataValidations count="2"><dataValidation type="whole" sqref="B2"><formula1>A2</formula1></dataValidation><dataValidation type="list" sqref="B3"><formula1>$D$1:$D$3</formula1></dataValidation></dataValidations><hyperlinks><hyperlink ref="B2" r:id="rId1"/><hyperlink ref="B3" location="S!D1"/></hyperlinks>"#,
        )
        .part(
            SHEET_RELS,
            relationships(&format!(
                r#"<Relationship Id="rId1" Type="{HYPERLINK}" Target="https://example.com" TargetMode="External"/>"#
            )),
        )
        .workbook();
        for (to, links, notes, rules) in [
            // Down: B3 is both read and written over.
            (
                "B3",
                ["B3", "B4"],
                ["B2", "B3", "B4"],
                vec![
                    ("B2", "B2>0"),
                    ("B3:B4", "B3>0"),
                    ("B2", "A2"),
                    ("B3", "A3"),
                    ("B4", "$D$1:$D$3"),
                ],
            ),
            // Up: so is B2.
            (
                "B1",
                ["B1", "B2"],
                ["B1", "B2", "B3"],
                vec![
                    ("B3", "B3>0"),
                    ("B1:B2", "B1>0"),
                    ("B2 B3", "$D$1:$D$3"),
                    ("B1", "A1"),
                ],
            ),
        ] {
            let mut writing = writing(&book);
            let copied = area("B2:B3");
            carry(&mut writing, |carried| {
                carried.set_note(SHEET, "B2", "first", "")?;
                carried.set_note(SHEET, "B3", "second", "")?;
                paste(carried, copied, area(to))
            });
            let text = read(&writing, SHEET);
            let doc = xml(text.as_bytes()).unwrap();
            let read_links = extract_links(&parts(&writing), SHEET, doc.root_element()).unwrap();
            for (at, target) in links.iter().zip(["https://example.com", "S!D1"]) {
                assert!(
                    read_links
                        .iter()
                        .any(|link| link["range"] == *at && link.to_string().contains(target)),
                    "{to}: {read_links:?}"
                );
            }
            let comments = read(&writing, "xl/comments1.xml");
            for cell in notes {
                assert!(comments.contains(&format!(r#"ref="{cell}""#)), "{comments}");
            }
            assert_eq!(rules_of(&text), seen(&rules), "{to}: {text}");
        }
    }

    /// Rows inserted among cells pasted, or after them, take the rules pasted
    /// on the row before them and no links, also where the cells copied are
    /// among those pasted to.
    #[test]
    fn rows_inserted_among_pasted_cells_take_the_rules_pasted() {
        let book = Package::content(
            r#"<sheetData/><conditionalFormatting sqref="B2:B3"><cfRule type="expression" priority="1"><formula>B2&gt;0</formula></cfRule></conditionalFormatting><dataValidations count="1"><dataValidation type="list" sqref="B2:B3"><formula1>$D$1:$D$3</formula1></dataValidation></dataValidations><hyperlinks><hyperlink ref="B3" location="S!D1"/></hyperlinks>"#,
        )
        .workbook();
        let insert = |at| StructuralOperation {
            id: "in".into(),
            sheet: "S".into(),
            kind: OperationKind::InsertRows,
            at,
            count: 1,
            style_from: Some(at - 1),
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        for (to, at, covered, link) in [
            ("E2", 4, vec!["E2", "E3", "E4"], "E3"),
            // B4 is pasted from B3, and the row after it is like it.
            ("B3", 5, vec!["B2", "B3", "B4", "B5"], "B4"),
        ] {
            let mut writing = writing(&book);
            let copy = operation("c", "B2:B3", pasted_at(to));
            let later = insert(at);
            carry(&mut writing, |carried| {
                copy_objects(carried, SHEET, &copy, to, false, &[later]).map(drop)
            });
            let text = read(&writing, SHEET);
            let doc = xml(text.as_bytes()).unwrap();
            let ranges = |list: Vec<Value>| -> Vec<Area> {
                list.iter()
                    .flat_map(|rule| rule["range"].as_str().unwrap().split(' '))
                    .map(area)
                    .collect()
            };
            for rules in [
                ranges(extract_conditional_formats(doc.root_element(), &[])),
                ranges(extract_validations(doc.root_element())),
            ] {
                for cell in &covered {
                    let cell = area(cell);
                    let over = rules.iter().filter(|rule| meets(**rule, cell)).count();
                    assert_eq!(over, 1, "{to}: {text}");
                }
            }
            let links = extract_links(&parts(&writing), SHEET, doc.root_element()).unwrap();
            let on = |cell: &str| links.iter().filter(|link| link["range"] == cell).count();
            assert_eq!(on(link), 1, "{links:?}");
            assert_eq!(on(covered[covered.len() - 1]), 0, "{links:?}");
        }
    }

    /// A rule keeps testing the cells it tested when its first cell, row or
    /// column is cleared: its formulas are written as seen from the cell
    /// left at its top left.
    #[test]
    fn a_rule_cleared_from_its_first_cells_still_tests_the_others() {
        let book = Package::content(&format!(
            r#"<sheetData/><conditionalFormatting sqref="B4:C6"><cfRule type="expression" priority="3"><formula>B4&gt;5</formula></cfRule></conditionalFormatting><dataValidations count="1"><dataValidation type="custom" sqref="B4:C6"><formula1>A4&lt;&gt;""</formula1></dataValidation></dataValidations><extLst><ext uri="y"><x14:dataValidations xmlns:x14="{X14}" xmlns:xm="{XM}" count="1"><x14:dataValidation type="custom"><x14:formula1><xm:f>T!B4=1</xm:f></x14:formula1><xm:sqref>B4:C6</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst>"#
        ))
        .styles(STYLES)
        .workbook();
        for (cut, expected) in [
            // The first row, the first column, and cells not at the top left.
            ("B4:C4", vec![("B5:C6", "B5")]),
            ("B4:B6", vec![("C4:C6", "C4")]),
            ("C5", vec![("B4:C4 B6:C6 B5", "B4")]),
            // The corner alone: no range left starts there.
            ("B4", vec![("B5:C6", "B5"), ("C4", "C4")]),
        ] {
            let mut writing = writing(&book);
            carry(&mut writing, |carried| {
                carried.clear_conditional_formats(SHEET, area(cut))?;
                carried.clear_validations(SHEET, area(cut))
            });
            let text = read(&writing, SHEET);
            let left = |cell: &str| format!("A{}", &cell[1..]);
            let mut rules: Vec<(String, Vec<String>)> = vec![];
            for (range, cell) in &expected {
                rules.push(((*range).to_owned(), vec![format!("{cell}>5")]));
            }
            for (range, cell) in &expected {
                let before = if cell.starts_with('B') {
                    left(cell)
                } else {
                    format!("B{}", &cell[1..])
                };
                rules.push(((*range).to_owned(), vec![format!("{before}<>\"\"")]));
            }
            for (range, cell) in &expected {
                rules.push(((*range).to_owned(), vec![format!("T!{cell}=1")]));
            }
            assert_eq!(rules_of(&text), rules, "{cut}: {text}");
            assert_eq!(
                text.matches(&format!(r#"count="{}""#, expected.len()))
                    .count(),
                2,
                "{text}"
            );
        }

        // A new rule ahead of the others moves the priority of both parts.
        let mut writing = writing(&book);
        let rule = json!({"type":"expression","format":{"bold":true}});
        carry(&mut writing, |carried| {
            carried.clear_conditional_formats(SHEET, area("B4"))?;
            let formulas = vec!["E1>0".to_owned()];
            let course = given("E1", &formulas);
            carried.add_conditional_format(SHEET, vec![area("E1")], &rule, &formulas, course)
        });
        assert_eq!(read(&writing, SHEET).matches(r#"priority="4""#).count(), 2);

        // Rules comparing all the cells of a range cannot be parted.
        let book = Package::content(
            r#"<sheetData/><conditionalFormatting sqref="B4:C6"><cfRule type="expression" priority="1"><formula>B4&gt;5</formula></cfRule><cfRule type="top10" priority="2" rank="3"/></conditionalFormatting>"#,
        )
        .workbook();
        let mut writing = self::writing(&book);
        let mut carried = Carried::new(&mut writing, &book);
        carried
            .clear_conditional_formats(SHEET, area("B4"))
            .unwrap();
        let error = carried.finish().unwrap_err().to_string();
        assert!(
            error.contains("top10") && error.contains("B5:C6 C4"),
            "{error}"
        );
    }

    /// A validation the extension list holds, as Excel writes one naming
    /// another sheet, goes with the cells copied: it covers the copies when
    /// they read the same cells, and is written as the worksheet's own when
    /// they read others.
    #[test]
    fn a_validation_of_the_extension_list_is_copied() {
        let book = Package::content(&format!(
            r#"<sheetData/><extLst><ext uri="y"><x14:dataValidations xmlns:x14="{X14}" xmlns:xm="{XM}" count="2"><x14:dataValidation type="list" allowBlank="1"><x14:formula1><xm:f>T!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>B1:B4</xm:sqref></x14:dataValidation><x14:dataValidation type="custom" error="a&amp;b"><x14:formula1><xm:f>T!C1&lt;3</xm:f></x14:formula1><xm:sqref>C1:C4</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst>"#
        ))
        .workbook();
        let mut writing = writing(&book);
        carry(&mut writing, |carried| {
            paste(carried, area("B2:C2"), area("B6"))
        });
        let text = read(&writing, SHEET);
        assert_eq!(
            rules_of(&text),
            seen(&[
                ("C6", "T!C6<3"),
                ("B1:B4 B6", "T!$A$1:$A$3"),
                ("C1:C4", "T!C1<3")
            ]),
            "{text}"
        );
        assert!(
            text.contains(r#"<dataValidation type="custom" error="a&amp;b" sqref="C6">"#),
            "{text}"
        );
    }

    /// The conditional formats of the extension list go with the cells copied
    /// as those of the worksheet do, the two halves of a data bar naming each
    /// other by an identity no other has.
    #[test]
    fn conditional_formats_of_the_extension_list_are_copied() {
        let bar = "{DA7ABA51-AAAA-BBBB-0001-000000000001}";
        let book = Package::content(&format!(
            r#"<sheetData/><conditionalFormatting sqref="A1:A4"><cfRule type="dataBar" priority="1"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF0000FF"/></dataBar><extLst><ext xmlns:x14="{X14}" uri="{{B025F937-C7B1-47D3-B67F-A62EFF666E3E}}"><x14:id>{bar}</x14:id></ext></extLst></cfRule></conditionalFormatting><extLst><ext uri="y"><x14:conditionalFormattings xmlns:x14="{X14}" xmlns:xm="{XM}"><x14:conditionalFormatting><x14:cfRule type="dataBar" id="{bar}"><x14:dataBar><x14:cfvo type="autoMin"/></x14:dataBar></x14:cfRule><xm:sqref>A1:A4</xm:sqref></x14:conditionalFormatting><x14:conditionalFormatting><x14:cfRule type="expression" priority="2" id="{{11111111-2222-3333-4444-555555555555}}"><xm:f>B1&gt;T!$A$1</xm:f></x14:cfRule><xm:sqref>B1:B4</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst>"#
        ))
        .workbook();
        let mut writing = writing(&book);
        carry(&mut writing, |carried| {
            paste(carried, area("A2:B3"), area("D5"))?;
            // Over part of the copy itself, and part of it cleared.
            paste(carried, area("D5:E5"), area("D6"))?;
            carried.clear_conditional_formats(SHEET, area("E5"))
        });
        let text = read(&writing, SHEET);
        let doc = xml(text.as_bytes()).unwrap();
        let mut rules: Vec<(String, String, String)> = vec![];
        for format in extract_conditional_formats(doc.root_element(), &[]) {
            for rule in format["rules"].as_array().unwrap() {
                rules.push((
                    format["range"].as_str().unwrap().to_owned(),
                    rule["type"].as_str().unwrap().to_owned(),
                    rule["formulas"].to_string(),
                ));
            }
        }
        let expected = [
            ("A1:A4", "dataBar", "[]"),
            ("D5", "dataBar", "[]"),
            ("D6", "dataBar", "[]"),
            ("A1:A4", "dataBar", "[]"),
            ("B1:B4", "expression", r#"["B1>T!$A$1"]"#),
            ("D5", "dataBar", "[]"),
            ("D6", "dataBar", "[]"),
            ("E6", "expression", r#"["E6>T!$A$1"]"#),
        ]
        .map(|(range, kind, formulas)| (range.to_owned(), kind.to_owned(), formulas.to_owned()));
        assert_eq!(rules, expected, "{text}");
        // Each half of a bar has the identity of the half over its cells.
        let halves = |name: &str| -> Vec<String> {
            doc.descendants()
                .filter(|n| n.has_tag_name((X14, name)))
                .filter_map(|n| match name {
                    "id" => n.text(),
                    _ => n
                        .attribute("id")
                        .filter(|_| n.attribute("type") == Some("dataBar")),
                })
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(halves("id"), halves("cfRule"), "{text}");
        assert_eq!(halves("id").iter().collect::<HashSet<_>>().len(), 3);
        // No two rules have one priority.
        let priorities: Vec<&str> = doc
            .descendants()
            .filter_map(|n| n.attribute("priority"))
            .collect();
        assert_eq!(
            priorities.iter().collect::<HashSet<_>>().len(),
            priorities.len()
        );
    }

    /// Operations held together and written once leave the parts that writing
    /// each before the next one leaves, over sheets that carry links, notes
    /// and rules already and over one that carries none.
    #[test]
    fn operations_written_together_leave_what_one_after_another_does() {
        // Headings and values for the tables made, right of the cells the
        // other operations are of.
        let data: String = (1..=24)
            .map(|row| {
                format!(
                    r#"<row r="{row}"><c r="J{row}" t="inlineStr"><is><t>a</t></is></c><c r="K{row}" t="inlineStr"><is><t>b</t></is></c></row>"#
                )
            })
            .collect();
        let data = format!("<sheetData>{data}</sheetData>");
        let carrying = format!(
            r#"{data}<conditionalFormatting sqref="A1:C4 E1"><cfRule type="expression" priority="1"><formula>A1&gt;0</formula></cfRule><cfRule type="expression" priority="4"><formula>A1&gt;1</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="B2"><cfRule type="expression" priority="2"><formula>B2&gt;0</formula></cfRule></conditionalFormatting><dataValidations count="2" disablePrompts="1"><dataValidation type="whole" sqref="A1:C3"><formula1>1</formula1></dataValidation><dataValidation type="list" sqref="E1"><formula1>"a,b"</formula1></dataValidation></dataValidations><hyperlinks><hyperlink ref="A1" r:id="rId1"/><hyperlink ref="B2:C3" location="S!D1"/></hyperlinks><pageMargins/><extLst><ext uri="x"><x14:conditionalFormattings xmlns:x14="{X14}" xmlns:xm="{XM}"><x14:conditionalFormatting><x14:cfRule type="expression" priority="3"/><xm:sqref>B1:B4</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext><ext uri="y"><x14:dataValidations xmlns:x14="{X14}" xmlns:xm="{XM}" count="1"><x14:dataValidation type="list"><x14:formula1><xm:f>T!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>D1:D4</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst>"#
        );
        let rels = relationships(&format!(
            r#"<Relationship Id="rId1" Type="{HYPERLINK}" Target="https://example.com" TargetMode="External"/>"#
        ));
        let books = [
            Package::content(&carrying)
                .part(SHEET_RELS, rels)
                .styles(STYLES)
                .workbook(),
            Package::content(&format!("{data}<pageMargins/>"))
                .styles(STYLES)
                .workbook(),
        ];
        // The number of a shape taken away is used again only when the drawing
        // is read again.
        let number = regex::Regex::new(r#"_x0000_s\d+|z-index:\d+"#).unwrap();
        // Numbers that look random and are the same in each run.
        let mut state = 7u32;
        let mut pick = |below: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) % below
        };
        // The rules of each cell in the order they are evaluated, as seen
        // from it, and the worksheet without them: one written after another
        // may be parted into more elements that say the same.
        let rules = regex::Regex::new(
            r"(?s)<conditionalFormatting .*?</conditionalFormatting>|<dataValidations .*?</dataValidations>|<x14:(conditionalFormattings|dataValidations) .*?</x14:(conditionalFormattings|dataValidations)>",
        )
        .unwrap();
        let read_rules = |text: &str| {
            let doc = xml(text.as_bytes()).unwrap();
            let root = doc.root_element();
            let mut held: BTreeMap<(u32, u32), Vec<(u64, String)>> = BTreeMap::new();
            let mut hold = |range: &Value, priority: u64, rule: &Value, formulas: &[&Value]| {
                let areas: Vec<Area> = range
                    .as_str()
                    .unwrap()
                    .split_whitespace()
                    .map(area)
                    .collect();
                for one in &areas {
                    let (c0, c1, r0, r1) = bounds(*one);
                    for (column, row) in (c0..=c1).flat_map(|c| (r0..=r1).map(move |r| (c, r))) {
                        let seen: Vec<String> = formulas
                            .iter()
                            .filter_map(|formula| formula.as_str())
                            .map(|formula| {
                                shift_relative(
                                    formula,
                                    i64::from(row) - i64::from(areas[0].first_row()),
                                    i64::from(column) - i64::from(areas[0].first_column()),
                                )
                                .unwrap()
                            })
                            .collect();
                        held.entry((column, row)).or_default().push((
                            priority,
                            format!("{} {seen:?} {}", rule["type"], rule["format"]),
                        ));
                    }
                }
            };
            for rule in extract_validations(root) {
                hold(&rule["range"], 0, &rule, &[&rule["formula1"]]);
            }
            for format in extract_conditional_formats(root, &[]) {
                for rule in format["rules"].as_array().unwrap() {
                    let formulas: Vec<&Value> =
                        rule["formulas"].as_array().unwrap().iter().collect();
                    let priority = rule["priority"].as_u64().unwrap();
                    hold(&format["range"], priority, rule, &formulas);
                }
            }
            let held: BTreeMap<(u32, u32), Vec<String>> = held
                .into_iter()
                .map(|(cell, mut rules)| {
                    rules.sort();
                    (cell, rules.into_iter().map(|(_, rule)| rule).collect())
                })
                .collect();
            (rules.replace_all(text, "").into_owned(), held)
        };
        // A copy goes to the place of its size at this cell.
        enum Step {
            Write(CellObjectOperation),
            Copy(Area, Area),
            Table(String),
        }
        for round in 0..90 {
            let steps: Vec<Step> = (0..12)
                .map(|index| {
                    let (column, row) = (pick(5) + 1, pick(4) + 1);
                    let (last, below) = (column + pick(2), row + pick(3));
                    let range = Area {
                        columns: Some((column, last)),
                        rows: Some((row, below)),
                    };
                    let kind = match pick(14) {
                        10..=12 => {
                            let (down, right) = (pick(6), pick(4));
                            let to = Area {
                                columns: Some((column + right, column + right)),
                                rows: Some((row + down, row + down)),
                            };
                            return Step::Copy(range, to);
                        }
                        13 => {
                            let top = 2 * index + 1;
                            return Step::Table(format!("J{top}:K{}", top + 1));
                        }
                        0 | 1 => CellObjectKind::Link {
                            location: None,
                            url: Some(format!("https://example.com/{index}")),
                            tooltip: None,
                            display: None,
                            keep_format: true,
                        },
                        2 => CellObjectKind::ClearLinks,
                        3 | 4 => CellObjectKind::Note {
                            text: format!("note {index}"),
                            author: ["", "Ann", "Bo"][pick(3) as usize].into(),
                        },
                        5 => CellObjectKind::ClearNotes,
                        6 => CellObjectKind::Validation(json!({"type":"list","formula1":"$A$1"})),
                        7 => CellObjectKind::ClearValidations,
                        8 => CellObjectKind::ConditionalFormat(
                            json!({"type":"expression","formulas":["A1<0"],"format":{"bold":true}}),
                        ),
                        _ => CellObjectKind::ClearConditionalFormats,
                    };
                    Step::Write(operation(
                        &index.to_string(),
                        &range.render().unwrap(),
                        kind,
                    ))
                })
                .collect();
            let book = &books[round % 2];
            let apply = |carried: &mut Carried<'_, '_>, step: &Step| match step {
                Step::Write(operation) => match &operation.kind {
                    CellObjectKind::Validation(rule) | CellObjectKind::ConditionalFormat(rule) => {
                        write_rule(carried, SHEET, operation, rule, &[]).map(drop)
                    }
                    _ if write_links(carried, SHEET, operation, &[])? => Ok(()),
                    _ => write_one(carried, SHEET, operation, &operation.range),
                },
                Step::Copy(source, to) => paste(carried, *source, *to),
                Step::Table(range) => carried.make_table(SHEET, range, None, None),
            };
            let mut together = writing(book);
            // The parts of notes are made first, whichever step writes one.
            let note = |step: &Step| matches!(step, Step::Write(one) if matches!(one.kind, CellObjectKind::Note { .. }));
            let noted = |carried: &mut Carried<'_, '_>| match steps.iter().any(note) {
                true => carried.make_notes(SHEET),
                false => Ok(()),
            };
            carry(&mut together, |carried| {
                noted(carried)?;
                steps.iter().try_for_each(|one| apply(carried, one))
            });
            let mut apart = writing(book);
            carry(&mut apart, noted);
            for one in &steps {
                carry(&mut apart, |carried| apply(carried, one));
            }
            // A link given and taken away again leaves relationships that name
            // nothing, unless the two are written together.
            let [together, apart] = [together, apart].map(|writing| {
                let mut parts = parts(&writing);
                parts.retain(|name, bytes| {
                    !name.ends_with(".rels")
                        || String::from_utf8_lossy(bytes).contains("<Relationship ")
                });
                parts
            });
            assert_eq!(
                together.keys().collect::<Vec<_>>(),
                apart.keys().collect::<Vec<_>>()
            );
            for (name, bytes) in &together {
                let mut texts =
                    [bytes, &apart[name]].map(|b| String::from_utf8(b.clone()).unwrap());
                if name.ends_with(".vml") {
                    texts = texts.map(|text| number.replace_all(&text, "").into_owned());
                }
                // The parts are declared in no order that means anything.
                if name == "[Content_Types].xml" {
                    texts = texts.map(|text| {
                        let mut declared: Vec<&str> = text.split('<').collect();
                        declared.sort_unstable();
                        declared.join("<")
                    });
                }
                if name == SHEET {
                    let [together, apart] = [&texts[0], &texts[1]].map(|text| read_rules(text));
                    assert_eq!(together, apart, "round {round}: {}\n{}", texts[0], texts[1]);
                    continue;
                }
                assert_eq!(texts[0], texts[1], "round {round}: {name}");
            }
        }
    }

    /// Operations written to a file move with the row operations recorded
    /// after them, and the workbook reads back with the link, note and
    /// validation where they went.
    #[test]
    fn operations_applied_to_a_file_land_where_the_later_rows_move_their_cells() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        let bytes = Package::content(&texts(&[&["x"], &["y"], &["z"]]))
            .styles(STYLES)
            .bytes();
        fs::write(&path, bytes).unwrap();
        let inserted = StructuralOperation {
            id: "rows".into(),
            sheet: "S".into(),
            kind: OperationKind::InsertRows,
            at: 1,
            count: 1,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        let operations = [
            operation(
                "link",
                "A1",
                CellObjectKind::Link {
                    location: None,
                    url: Some("https://example.com".into()),
                    tooltip: None,
                    display: None,
                    keep_format: false,
                },
            ),
            operation(
                "note",
                "B1:B2",
                CellObjectKind::Note {
                    text: "Check <this>".into(),
                    author: String::new(),
                },
            ),
            operation(
                "rule",
                "C1:C2",
                CellObjectKind::Validation(
                    json!({"type":"whole","operator":"greaterThan","formula1":"0"}),
                ),
            ),
        ];
        let changed = apply_cell_objects(
            &Workbook::open(&path).unwrap(),
            &path,
            &[inserted],
            &operations,
        )
        .unwrap();
        for part in [SHEET, SHEET_RELS, "xl/styles.xml", "[Content_Types].xml"] {
            assert!(
                changed.iter().any(|name| name == part),
                "{part}: {changed:?}"
            );
        }
        assert!(
            changed.iter().any(|name| name.ends_with(".vml")),
            "{changed:?}"
        );
        let book = Workbook::open(&path).unwrap();
        let sheet = &book.sheets[0];
        assert_eq!(
            sheet["links"],
            json!([{"range":"A2","url":"https://example.com"}])
        );
        assert_eq!(sheet["comments"][0]["address"], "B2");
        assert_eq!(sheet["comments"][0]["text"], "Check <this>");
        assert_eq!(sheet["validations"][0]["range"], "C2:C3");
        // No staged file is left beside the workbook.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// A copy recorded over cells given links, notes and rules before it
    /// replaces them, and the look of the links with them; rows recorded
    /// after a rule move the cells its formulas name.
    #[test]
    fn a_copy_replaces_what_operations_before_it_gave_the_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        let bytes = Package::content(&texts(&[&["x", "p", "q"], &["y", "r", "s"]]))
            .styles(STYLES)
            .bytes();
        fs::write(&path, bytes).unwrap();
        let link = |url: &str| CellObjectKind::Link {
            location: None,
            url: Some(url.into()),
            tooltip: None,
            display: None,
            keep_format: false,
        };
        let note = |text: &str| CellObjectKind::Note {
            text: text.into(),
            author: String::new(),
        };
        let format = json!({"type":"expression","formulas":["$B1>0"],"format":{"bold":true}});
        let operations = [
            operation("a", "A1", link("https://example.com/a")),
            operation("b", "B1", link("https://example.com/b")),
            operation("c", "C2", note("old")),
            operation("d", "C1:C2", CellObjectKind::ConditionalFormat(format)),
            operation(
                "e",
                "C1",
                CellObjectKind::Validation(json!({"type":"custom","formula1":"A1<>T!A1"})),
            ),
            // Nothing is on A2, so C2 is left with nothing, and C1 with the
            // link of A1.
            operation("f", "A1:A2", pasted_at("C1")),
            operation("g", "B2", pasted_at("B1")),
            operation(
                "h",
                "A1:A2",
                CellObjectKind::Validation(json!({"type":"custom","formula1":"B1<>T!A1"})),
            ),
        ];
        let above = |sheet: &str, count: u32| StructuralOperation {
            id: "rows".into(),
            sheet: sheet.into(),
            kind: OperationKind::InsertRows,
            at: 1,
            count,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        apply_cell_objects(
            &Workbook::open(&path).unwrap(),
            &path,
            &[above("S", 1), above("T", 4)],
            &operations,
        )
        .unwrap();
        let book = Workbook::open(&path).unwrap();
        let sheet = &book.sheets[0];
        let links: Vec<(&str, &str)> = sheet["links"]
            .as_array()
            .unwrap()
            .iter()
            .map(|link| {
                (
                    link["range"].as_str().unwrap(),
                    link["url"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            links,
            [
                ("A2", "https://example.com/a"),
                ("C2", "https://example.com/a")
            ]
        );
        assert_eq!(sheet["comments"].as_array().map_or(0, Vec::len), 0);
        assert!(sheet["conditional_formats"].as_array().unwrap().is_empty());
        assert_eq!(sheet["validations"].as_array().unwrap().len(), 1);
        assert_eq!(sheet["validations"][0]["range"], "A2:A3");
        assert_eq!(sheet["validations"][0]["formula1"], "B2<>T!A5");
        // The link's look goes with it: A2 and C2 have it, B2 no longer.
        let text = String::from_utf8(book.parts[SHEET].clone()).unwrap();
        let doc = xml(text.as_bytes()).unwrap();
        let style = |cell: &str| {
            doc.descendants()
                .find(|n| n.has_tag_name((NS, "c")) && n.attribute("r") == Some(cell))
                .and_then(|n| n.attribute("s"))
                .unwrap_or("0")
                .to_owned()
        };
        assert_ne!(style("A2"), "0");
        assert_eq!(style("C2"), style("A2"));
        assert_eq!(style("B2"), "0");
    }

    /// Operations on links written together leave the links that writing one
    /// after another does: a cell inserted beside one a link was taken off, or
    /// given another, is of neither part of the link, also once that cell is
    /// deleted; the cells shifted under a link of several columns keep it.
    #[test]
    fn a_link_is_cut_where_its_cells_were_when_it_was_recorded() {
        type Linked = BTreeMap<(u32, u32), (Value, String)>;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        let book = Package::content(
            r#"<sheetData/><mergeCells count="1"><mergeCell ref="F2:F3"/></mergeCells><hyperlinks><hyperlink ref="B2:C6" r:id="rId1" tooltip="t" display="窓口"/><hyperlink ref="E1" r:id="rId1"/><hyperlink ref="F1:F6" location="T!A1"/></hyperlinks>"#,
        )
        .part(
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="{HYPERLINK}" Target="https://example.com" TargetMode="External"/></Relationships>"#),
        )
        .styles(STYLES)
        .bytes();
        let write = |book: &[u8], operations: &[Value]| -> Vec<u8> {
            Workbook::from_bytes(book.to_vec())
                .unwrap()
                .patch_with_fonts(&path, operations, &[], &[], &[], &BTreeMap::new())
                .unwrap();
            let written = fs::read(&path).unwrap();
            fs::remove_file(&path).unwrap();
            written
        };
        let linked = |book: &[u8]| -> Linked {
            let book = Workbook::from_bytes(book.to_vec()).unwrap();
            let texts = book.link_texts("S").unwrap();
            let mut linked = Linked::new();
            for link in book.sheets[0]["links"].as_array().unwrap() {
                let range = link["range"].as_str().unwrap();
                let to = json!([link["url"], link["location"], link["tooltip"]]);
                let (c0, c1, r0, r1) = bounds(area(range));
                for cell in (r0..=r1).flat_map(|row| (c0..=c1).map(move |column| (column, row))) {
                    let text = texts.get(range).cloned().unwrap_or_default();
                    let double = linked.insert(cell, (to.clone(), text));
                    assert!(double.is_none(), "{range} is linked twice");
                }
            }
            linked
        };
        let clear = |range: &str| json!({"kind":"clear_links","range":range});
        let set =
            |range: &str| json!({"kind":"set_link","range":range,"location":"T!A9","tooltip":"別"});
        let insert = |at: u32| json!({"kind":"insert_rows","at":at,"count":1});
        let delete = |at: u32| json!({"kind":"delete_rows","at":at,"count":1});
        let cells =
            |kind: &str, range: &str, shift: &str| json!({"kind":kind,"range":range,"shift":shift});
        for (steps, held, left) in [
            (vec![clear("B4:C4"), insert(5)], "B6 C7 B3", "B4 B5 C5"),
            (vec![clear("B4:C4"), insert(4)], "B6 C7 B3", "B4 B5 C4"),
            (vec![clear("B4"), insert(5)], "C4 B6 C7", "B4 B5 C5"),
            (vec![clear("B4:C4"), delete(4), insert(4)], "B3 B5", "B4 C4"),
            (vec![set("B4"), insert(5)], "B4 B6", "B5"),
            (
                vec![insert(4), clear("B4:C5"), insert(5)],
                "B3 B7 C8",
                "B4 B5 B6",
            ),
            (
                vec![clear("B4"), cells("insert_cells", "B5", "down")],
                "B3 B6 B7 C5",
                "B4 B5",
            ),
            (
                vec![cells("insert_cells", "B4", "down"), clear("C4")],
                "B4 B7 C5 C6",
                "C4 C7",
            ),
            (
                vec![cells("delete_cells", "B4", "up"), set("C6")],
                "B5 C5 C6",
                "B6",
            ),
            (
                vec![
                    json!({"kind":"copy_cells","range":"B3:B4","to":"C4"}),
                    insert(5),
                ],
                "C4 C5 C6",
                "",
            ),
            (
                vec![insert(1), clear("F3"), insert(5)],
                "F2 F6 F8",
                "F3 F4 F5",
            ),
            // The merge F2:F3 is cleared whole, whichever of its rows goes.
            (vec![clear("F2"), delete(2)], "F1 F3 F5", "F2"),
            (vec![clear("F2"), delete(3)], "F1 F3 F5", "F2"),
            (vec![insert(3), clear("F2"), delete(2)], "F1 F4 F6", "F2 F3"),
        ] {
            let steps: Vec<Value> = (steps.iter().enumerate())
                .map(|(index, step)| {
                    let mut step = step.clone();
                    step["id"] = json!(format!("o{index}"));
                    step["sheet"] = json!("S");
                    step["reason"] = json!("r");
                    step
                })
                .collect();
            let together = linked(&write(&book, &steps));
            let apart = steps.iter().fold(book.clone(), |book, step| {
                write(&book, std::slice::from_ref(step))
            });
            assert_eq!(together, linked(&apart), "{steps:?}");
            for (cells, expected) in [(held, true), (left, false)] {
                for cell in cells.split_whitespace() {
                    let place = coordinate(cell).unwrap();
                    assert_eq!(together.contains_key(&place), expected, "{cell}: {steps:?}");
                }
            }
            // Each part keeps the text Excel wrote for the link.
            for (to, text) in together.values().filter(|(to, _)| to[2] == "t") {
                assert_eq!(text, "窓口", "{to}: {steps:?}");
            }
        }
    }

    /// Clearing what no cell carries changes no part, and the file is left
    /// as it was.
    #[test]
    fn clearing_what_is_not_there_leaves_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        let bytes = Package::content(&texts(&[&["x"]])).styles(STYLES).bytes();
        fs::write(&path, &bytes).unwrap();
        let operations = [
            operation("a", "A1:C3", CellObjectKind::ClearValidations),
            operation("b", "A:A", CellObjectKind::ClearConditionalFormats),
            operation("c", "1:1", CellObjectKind::ClearNotes),
        ];
        assert_eq!(
            apply_cell_objects(&Workbook::open(&path).unwrap(), &path, &[], &operations).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
