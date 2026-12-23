//! What cells carry besides their values and formats: links (`<hyperlinks>`),
//! notes (comments with their VML shapes), data validations and conditional
//! formats. The extraction reads them, and operations set or clear them on a
//! range (`set_link`, `clear_links`, `set_note`, `clear_notes`,
//! `set_validation`, `clear_validations`, `add_conditional_format`,
//! `clear_conditional_formats`). Like a format operation, each names its
//! range in the cells the operations recorded before it leave and is written
//! last, after the row and column operations, into the cells they leave; the
//! operations recorded after it move its range as they move the cells.
use super::*;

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

const HYPERLINK: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
const COMMENTS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
const VML_DRAWING: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/vmlDrawing";

/// What an operation does to the cells of its range.
#[derive(Clone, Debug, PartialEq)]
pub enum CellObjectKind {
    /// A link to a place in the workbook (`location`, `Sheet!A1` or a name)
    /// or to a URL, replacing the links of the range.
    Link {
        location: Option<String>,
        url: Option<String>,
        tooltip: Option<String>,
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
    /// pastes them.
    Copy {
        to: String,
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
                    keep_format: value["keep_format"] == true,
                }
            }
            "clear_links" => CellObjectKind::ClearLinks,
            "set_note" => CellObjectKind::Note {
                text: string(&value["text"])?.to_owned(),
                author: text("author").unwrap_or_default(),
            },
            "clear_notes" => CellObjectKind::ClearNotes,
            "set_validation" => CellObjectKind::Validation(value["rule"].clone()),
            "clear_validations" => CellObjectKind::ClearValidations,
            "add_conditional_format" => CellObjectKind::ConditionalFormat(value["rule"].clone()),
            "copy_cells" => CellObjectKind::Copy {
                to: string(&value["to"])?.to_owned(),
            },
            "make_table" => {
                let (name, style) = (text("name"), text("style"));
                if let Some(name) = &name {
                    ensure!(table_name(name), "{}", TABLE_NAME);
                }
                if let Some(style) = style.as_deref().filter(|style| *style != "none") {
                    let number = ["TableStyleLight", "TableStyleMedium", "TableStyleDark"]
                        .iter()
                        .find_map(|family| style.strip_prefix(family));
                    ensure!(
                        number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
                        "a table style is one of Excel's, such as TableStyleMedium2, or none"
                    );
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
fn bounds(area: Area) -> (u32, u32, u32, u32) {
    let (c0, c1) = area.columns.unwrap_or((1, MAX_COLUMN));
    let (r0, r1) = area.rows.unwrap_or((1, MAX_ROW));
    (c0, c1, r0, r1)
}

fn meets(a: Area, b: Area) -> bool {
    let ((a0, a1, a2, a3), (b0, b1, b2, b3)) = (bounds(a), bounds(b));
    a0 <= b1 && b0 <= a1 && a2 <= b3 && b2 <= a3
}

/// The parts of `area` outside `cut`.
fn subtract(area: Area, cut: Area) -> Vec<Area> {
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

/// The space-separated ranges `sqref` without the cells of `cut`; none when
/// no cell is left.
fn sqref_without(sqref: &str, cut: Area) -> Result<Option<String>> {
    let mut kept = vec![];
    for part in sqref.split_whitespace() {
        for area in subtract(Area::parse(part)?, cut) {
            kept.push(area.render()?);
        }
    }
    Ok((!kept.is_empty()).then(|| kept.join(" ")))
}

fn sqref_meets(sqref: &str, cut: Area) -> Result<bool> {
    for part in sqref.split_whitespace() {
        if meets(Area::parse(part)?, cut) {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------- writing

/// `text` (a worksheet) with `element` put among the worksheet's members
/// where its schema orders `name`: after the last member before it.
fn insert_member(text: &str, name: &str, element: &str) -> Result<String> {
    let doc = xml(text.as_bytes())?;
    let root = doc.root_element();
    let rank = WORKSHEET_ORDER
        .iter()
        .position(|member| *member == name)
        .context("unknown worksheet member")?;
    let after = root.children().filter(Node::is_element).rfind(|node| {
        node.tag_name().namespace() == Some(NS)
            && WORKSHEET_ORDER[..=rank].contains(&node.tag_name().name())
    });
    let at = match after {
        Some(node) => node.range().end,
        None => {
            let (opening, _) = xml_opening(&text[root.range()])?;
            root.range().start + opening.len()
        }
    };
    let mut out = text.to_owned();
    out.insert_str(at, element);
    Ok(out)
}

/// The prefix the worksheet `text` writes its own elements with (`x:`), or
/// none.
fn prefix_of(text: &str) -> Result<String> {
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
    fn related(&self, part: &str, kind: &str) -> Result<Option<(String, String)>> {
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

    fn unrelate(&mut self, part: &str, id: &str) -> Result<()> {
        let rels_part = relationships_part(part)?;
        let Some(rels) = self.text(&rels_part)? else {
            return Ok(());
        };
        let doc = xml(rels.as_bytes())?;
        let Some(node) = doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
            .find(|n| n.attribute("Id") == Some(id))
        else {
            return Ok(());
        };
        let mut text = rels.clone();
        text.replace_range(node.range(), "");
        self.set(&rels_part, text);
        Ok(())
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
/// and the row and column operations `structural` wrote, and returns the
/// parts they change.
pub(super) fn apply_cell_objects(
    path: &Path,
    structural: &[StructuralOperation],
    operations: &[CellObjectOperation],
) -> Result<Vec<String>> {
    if operations.is_empty() {
        return Ok(vec![]);
    }
    let book = Workbook::open(path)?;
    let mut writing = Writing {
        book: &book,
        patched: BTreeMap::new(),
        removed: BTreeSet::new(),
    };
    let mut written = vec![];
    for operation in operations {
        let part = book
            .sheets
            .iter()
            .find(|sheet| sheet["name"] == operation.sheet.as_str())
            .map(|sheet| string(&sheet["part"]))
            .transpose()?
            .with_context(|| format!("sheet {} is missing", operation.sheet))?
            .to_owned();
        let later: Vec<&StructuralOperation> = structural[operation.preceding..]
            .iter()
            .filter(|later| later.sheet == operation.sheet)
            .collect();
        // Rules grow into rows and columns inserted after them, as Excel
        // formats those like the cells before; links and notes stay on theirs.
        let grows = matches!(
            operation.kind,
            CellObjectKind::Validation(_)
                | CellObjectKind::ClearValidations
                | CellObjectKind::ConditionalFormat(_)
                | CellObjectKind::ClearConditionalFormats
                | CellObjectKind::Table { .. }
        );
        if let CellObjectKind::Copy { to } = &operation.kind {
            copy_objects(&mut writing, &part, operation, to, &later)?;
            continue;
        }
        let Some(range) = map_sqref(&operation.range, &later, grows)? else {
            continue;
        };
        for part_range in range.split_whitespace() {
            write_one(&mut writing, &part, operation, part_range)?;
        }
        written.push((operation, range));
    }
    link_looks(&mut writing, &book, &written)?;
    let Writing {
        patched, removed, ..
    } = writing;
    let mut patched = patched;
    patched.retain(|part, bytes| book.parts.get(part) != Some(bytes) || removed.contains(part));
    if patched.is_empty() && removed.is_empty() {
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

/// Gives the cells the links of `written` link the look Excel gives them,
/// underlined in the theme's link color, and takes it off the cells whose
/// links are cleared, leaving the rest of their format.
fn link_looks(
    writing: &mut Writing<'_>,
    book: &Workbook,
    written: &[(&CellObjectOperation, String)],
) -> Result<()> {
    let linked: Vec<_> = written
        .iter()
        .filter(|(operation, _)| {
            matches!(
                operation.kind,
                CellObjectKind::Link {
                    keep_format: false,
                    ..
                } | CellObjectKind::ClearLinks
            )
        })
        .collect();
    if linked.is_empty() {
        return Ok(());
    }
    let source = writing
        .text("xl/styles.xml")?
        .context("the workbook has no styles part, so ARP cannot show links")?;
    let mut styles = super::fonts::StyleFormats::new(&source)?;
    for (operation, range) in linked {
        let part = book
            .sheets
            .iter()
            .find(|sheet| sheet["name"] == operation.sheet.as_str())
            .map(|sheet| string(&sheet["part"]))
            .transpose()?
            .context("linked sheet missing")?;
        for area in range.split_whitespace() {
            let area = Area::parse(area)?;
            let (c0, c1, r0, r1) = bounds(area);
            let text = writing.text(part)?.context("worksheet missing")?;
            let link = matches!(operation.kind, CellObjectKind::Link { .. });
            let restyled =
                super::formatting::restyle(&text, (c0, c1), (r0, r1), |_, _, current| {
                    Ok(Some(if link {
                        styles.with_link_font(current)?
                    } else {
                        styles.without_link_font(current)?
                    }))
                })?;
            writing.set(part, restyled);
        }
    }
    let finished = styles.finish()?;
    writing.set("xl/styles.xml", finished);
    Ok(())
}

/// Writes one operation over one range of the sheet `part`.
fn write_one(
    writing: &mut Writing<'_>,
    part: &str,
    operation: &CellObjectOperation,
    range: &str,
) -> Result<()> {
    let area = Area::parse(range)?;
    match &operation.kind {
        CellObjectKind::Link {
            location,
            url,
            tooltip,
            ..
        } => {
            clear_links(writing, part, area)?;
            add_link(
                writing,
                part,
                range,
                location.as_deref(),
                url.as_deref(),
                tooltip.as_deref(),
            )
        }
        CellObjectKind::ClearLinks => clear_links(writing, part, area),
        CellObjectKind::Note { text, author } => {
            let cell = format!("{}{}", column_name(area.first_column())?, area.first_row());
            set_note(writing, part, &cell, text, author)
        }
        CellObjectKind::ClearNotes => clear_notes(writing, part, area),
        CellObjectKind::Validation(rule) => {
            clear_rules(writing, part, area, "dataValidation")?;
            add_validation(writing, part, range, rule)
        }
        CellObjectKind::ClearValidations => clear_rules(writing, part, area, "dataValidation"),
        CellObjectKind::ConditionalFormat(rule) => {
            add_conditional_format(writing, part, range, rule)
        }
        CellObjectKind::ClearConditionalFormats => {
            clear_rules(writing, part, area, "conditionalFormatting")
        }
        CellObjectKind::Copy { .. } => bail!("a copy is written with its source"),
        CellObjectKind::Table { name, style } => {
            make_table(writing, part, range, name.as_deref(), style.as_deref())
        }
    }
}

const TABLE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/table";

/// Makes the cells `range` of the sheet `part` an Excel table: its first
/// row gives the headings, which are texts that differ, and the rows under
/// it its values. The table has a filter and the style `style` (Excel's
/// medium style 2 when none is named, no style for `none`), and the name
/// `name`, or the first `Table<n>` no table of the workbook has.
fn make_table(
    writing: &mut Writing<'_>,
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
    let index = writing
        .book
        .sheets
        .iter()
        .position(|sheet| sheet["part"] == part)
        .context("table sheet missing")?;
    let sheet = &writing.book.sheets[index];
    for merge in sheet["merges"].as_array().into_iter().flatten() {
        if let Some(merge) = merge.as_str()
            && meets(Area::parse(merge)?, area)
        {
            bail!(
                "{range} holds the merged cells {merge}, which a table cannot hold; take the merge apart first (documents format --unmerge)"
            );
        }
    }
    let texts: BTreeMap<&str, &Cell> = writing.book.cells[index]
        .iter()
        .map(|cell| (&*cell.address, cell))
        .collect();
    let mut headings: Vec<String> = vec![];
    for column in c0..=c1 {
        let address = format!("{}{r0}", column_name(column)?);
        let heading = texts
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
            !headings
                .iter()
                .any(|other| other.to_lowercase() == heading.to_lowercase()),
            "the heading {heading} is given to two columns of the table; headings differ"
        );
        headings.push(heading.to_owned());
    }
    // The tables of the workbook: their names and IDs, and those of this
    // sheet with their cells.
    let own: BTreeSet<String> = match writing.text(&relationships_part(part)?)? {
        Some(rels) => xml(rels.as_bytes())?
            .root_element()
            .children()
            .filter(|n| n.attribute("Type") == Some(TABLE))
            .filter_map(|n| relationship_target(part, n.attribute("Target")?).ok())
            .collect(),
        None => BTreeSet::new(),
    };
    let parts: BTreeSet<String> = writing
        .book
        .parts
        .keys()
        .chain(writing.patched.keys())
        .filter(|name| name.starts_with("xl/tables/") && name.ends_with(".xml"))
        .cloned()
        .collect();
    let (mut names, mut last_id) = (BTreeSet::new(), 0u32);
    for table in &parts {
        let Some(text) = writing.text(table)? else {
            continue;
        };
        let doc = xml(text.as_bytes())?;
        let root = doc.root_element();
        for key in ["name", "displayName"] {
            names.extend(root.attribute(key).map(str::to_lowercase));
        }
        last_id = last_id.max(
            root.attribute("id")
                .and_then(|id| id.parse().ok())
                .unwrap_or(0),
        );
        if own.contains(table)
            && let Some(cells) = root.attribute("ref")
            && meets(Area::parse(cells)?, area)
        {
            bail!(
                "{range} meets the table {} over {cells}; a cell is in one table",
                root.attribute("displayName").unwrap_or_default()
            );
        }
    }
    let name = match name {
        Some(name) => {
            ensure!(
                !names.contains(&name.to_lowercase()),
                "the workbook has a table named {name}; give another name"
            );
            name.to_owned()
        }
        None => (1..)
            .map(|number| format!("Table{number}"))
            .find(|name| !names.contains(&name.to_lowercase()))
            .context("table name")?,
    };
    let new = (1..)
        .map(|number| format!("xl/tables/table{number}.xml"))
        .find(|candidate| !writing.exists(candidate))
        .context("table part")?;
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
    let look = match style {
        Some("none") => String::new(),
        style => format!(
            r#"<tableStyleInfo name="{}" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/>"#,
            style.unwrap_or("TableStyleMedium2")
        ),
    };
    let cells = format!("{}{r0}:{}{r1}", column_name(c0)?, column_name(c1)?);
    writing.set(
        &new,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><table xmlns="{NS}" id="{}" name="{name}" displayName="{name}" ref="{cells}" totalsRowShown="0"><autoFilter ref="{cells}"/><tableColumns count="{}">{columns}</tableColumns>{look}</table>"#,
            last_id + 1,
            headings.len(),
            name = xml_attr(&name)
        ),
    );
    let relationship = writing.relate(part, TABLE, &relative_target(part, &new)?, false)?;
    writing.content_type(
        "xml",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml",
        Some(&format!("/{new}")),
    )?;
    let text = writing.text(part)?.context("worksheet missing")?;
    let prefix = prefix_of(&text)?;
    let member = format!(
        r#"<{prefix}tablePart xmlns:r="{REL}" r:id="{}"/>"#,
        xml_attr(&relationship)
    );
    let doc = xml(text.as_bytes())?;
    let listed = child(doc.root_element(), "tableParts");
    let text = match listed {
        Some(list) if !text[list.range()].ends_with("/>") => {
            let at = list.range().start
                + text[list.range()]
                    .rfind("</")
                    .context("invalid tableParts")?;
            let mut out = text.clone();
            out.insert_str(at, &member);
            recount(&out, "tableParts", "tablePart")?
        }
        Some(list) => {
            let mut out = text.clone();
            out.replace_range(
                list.range(),
                &format!(r#"<{prefix}tableParts count="1">{member}</{prefix}tableParts>"#),
            );
            out
        }
        None => insert_member(
            &text,
            "tableParts",
            &format!(r#"<{prefix}tableParts count="1">{member}</{prefix}tableParts>"#),
        )?,
    };
    writing.set(part, text);
    Ok(())
}

/// Copies the links, notes, validations and conditional formats of the
/// cells of `operation` (a `copy_cells`) to the place at `to`, both moved by
/// the operations recorded after it, as Excel pastes them: those of the place
/// pasted to give way; a rule whose relative references would read other
/// cells there is written as its own, from its new place.
fn copy_objects(
    writing: &mut Writing<'_>,
    part: &str,
    operation: &CellObjectOperation,
    to: &str,
    later: &[&StructuralOperation],
) -> Result<()> {
    let recorded = Area::parse(&operation.range)?;
    let (Some(source), Some(target)) = (
        map_area(recorded, later)?,
        map_area(Area::parse(to)?, later)?,
    ) else {
        return Ok(());
    };
    let (c0, c1, r0, r1) = bounds(source);
    let (down, right) = (
        i64::from(target.first_row()) - i64::from(r0),
        i64::from(target.first_column()) - i64::from(c0),
    );
    let moved = |area: Area| -> Result<Area> {
        let (a0, a1, b0, b1) = bounds(area);
        let shift = |value: u32, by: i64| -> Result<u32> {
            u32::try_from(i64::from(value) + by).context("copied place outside the sheet")
        };
        Ok(Area {
            columns: Some((shift(a0, right)?, shift(a1, right)?)),
            rows: Some((shift(b0, down)?, shift(b1, down)?)),
        })
    };
    let dest = moved(source)?;
    let within = |area: Area| -> Option<Area> {
        let (a0, a1, b0, b1) = bounds(area);
        let (x0, x1, y0, y1) = (a0.max(c0), a1.min(c1), b0.max(r0), b1.min(r1));
        (x0 <= x1 && y0 <= y1).then_some(Area {
            columns: Some((x0, x1)),
            rows: Some((y0, y1)),
        })
    };
    // What the place pasted to holds gives way.
    clear_links(writing, part, dest)?;
    clear_notes(writing, part, dest)?;
    clear_rules(writing, part, dest, "dataValidation")?;
    clear_rules(writing, part, dest, "conditionalFormatting")?;
    let text = writing.text(part)?.context("worksheet missing")?;
    let doc = xml(text.as_bytes())?;
    let root = doc.root_element();
    // Links, with the cells they cover in the range.
    let rels = writing.text(&relationships_part(part)?)?;
    let rels = rels.as_ref().map(|rels| xml(rels.as_bytes())).transpose()?;
    let rels = rels.as_ref().map(Relationships::new);
    let mut links = vec![];
    for link in child(root, "hyperlinks").into_iter().flat_map(|list| {
        list.children()
            .filter(|n| n.has_tag_name((NS, "hyperlink")))
    }) {
        let Some(area) = link
            .attribute("ref")
            .map(Area::parse)
            .transpose()?
            .and_then(within)
        else {
            continue;
        };
        let url = match (link.attribute((REL, "id")), &rels) {
            (Some(id), Some(rels)) => rels.get(id)?.map(|(_, target)| target.to_owned()),
            _ => None,
        };
        links.push((
            moved(area)?.render()?,
            link.attribute("location").map(str::to_owned),
            url,
            link.attribute("tooltip").map(str::to_owned),
        ));
    }
    // Validations and conditional formats, as the elements to add.
    let mut rules: Vec<(&str, String)> = vec![];
    let mut extended: Vec<(String, String)> = vec![];
    for (name, list) in [
        ("dataValidation", "dataValidations"),
        ("conditionalFormatting", ""),
    ] {
        let nodes: Vec<Node<'_, '_>> = if list.is_empty() {
            root.children()
                .filter(|n| n.has_tag_name((NS, name)))
                .collect()
        } else {
            child(root, list)
                .into_iter()
                .flat_map(|l| l.children().filter(|n| n.has_tag_name((NS, name))))
                .collect()
        };
        for node in nodes {
            let sqref = node.attribute("sqref").unwrap_or_default();
            let mut parts = vec![];
            for item in sqref.split_whitespace() {
                if let Some(area) = within(Area::parse(item)?) {
                    parts.push(area);
                }
            }
            let Some(first) = parts.first().copied() else {
                continue;
            };
            // Relative references read from the top left cell of the rule.
            let anchor = Area::parse(sqref.split_whitespace().next().unwrap_or_default())?;
            let (rows_by, columns_by) = (
                i64::from(first.first_row()) - i64::from(anchor.first_row()) + down,
                i64::from(first.first_column()) - i64::from(anchor.first_column()) + right,
            );
            let raw = &text[node.range()];
            let mut element = raw.to_owned();
            let mut edits = vec![];
            for formula in node.descendants().filter(|n| {
                n.has_tag_name((NS, "formula"))
                    || n.has_tag_name((NS, "formula1"))
                    || n.has_tag_name((NS, "formula2"))
            }) {
                if let Some(text_node) = formula.children().find(Node::is_text) {
                    let shifted = super::references::shift_relative(
                        text_node.text().unwrap_or_default(),
                        rows_by,
                        columns_by,
                    )?;
                    let start = text_node.range().start - node.range().start;
                    let end = text_node.range().end - node.range().start;
                    edits.push((start..end, xml_text(&shifted)));
                }
            }
            edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
            let same = edits
                .iter()
                .all(|(range, replacement)| raw[range.clone()] == *replacement);
            for (range, replacement) in edits {
                element.replace_range(range, &replacement);
            }
            let sqref = parts
                .iter()
                .map(|area| moved(*area)?.render())
                .collect::<Result<Vec<_>>>()?
                .join(" ");
            // A validation reading the same cells from the copies covers them
            // too, as Excel extends it.
            if same && name == "dataValidation" {
                extended.push((
                    node.attribute("sqref").unwrap_or_default().to_owned(),
                    sqref,
                ));
                continue;
            }
            let (opening, rest) = xml_opening(&element)?;
            let opening = set_xml_attribute(opening, "sqref", &sqref)?;
            rules.push((name, format!("{opening}{rest}")));
        }
    }
    // Notes, by the cells they are on.
    let mut notes = vec![];
    if let Some((comments_part, _)) = note_parts(writing, part, false)? {
        let comments = writing
            .text(&comments_part)?
            .context("comments part missing")?;
        let doc = xml(comments.as_bytes())?;
        let authors: Vec<String> = doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "author")))
            .map(|n| n.text().unwrap_or_default().to_owned())
            .collect();
        for comment in doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "comment")))
        {
            let cell = comment.attribute("ref").unwrap_or_default();
            let Some(area) = within(Area::parse(cell)?) else {
                continue;
            };
            let text: String = comment
                .descendants()
                .filter(|n| n.has_tag_name((NS, "t")))
                .filter_map(|n| n.text())
                .collect();
            let author = comment
                .attribute("authorId")
                .and_then(|id| id.parse::<usize>().ok())
                .and_then(|id| authors.get(id).cloned())
                .unwrap_or_default();
            notes.push((moved(area)?.render()?, text, author));
        }
    }
    for (range, location, url, tooltip) in links {
        add_link(
            writing,
            part,
            &range,
            location.as_deref(),
            url.as_deref(),
            tooltip.as_deref(),
        )?;
    }
    for (name, element) in rules {
        let text = writing.text(part)?.context("worksheet missing")?;
        let updated = if name == "conditionalFormatting" {
            // The copies are evaluated after the rules they copy.
            let doc = xml(text.as_bytes())?;
            let next = doc
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "cfRule")
                .filter_map(|n| n.attribute("priority")?.parse::<u64>().ok())
                .max()
                .unwrap_or(0);
            let mut element = element;
            let mut priority = next;
            let mut at = 0;
            while let Some(found) = element[at..].find("priority=\"") {
                let start = at + found + "priority=\"".len();
                let end = start + element[start..].find('"').context("invalid priority")?;
                priority += 1;
                element.replace_range(start..end, &priority.to_string());
                at = start;
            }
            insert_member(&text, "conditionalFormatting", &element)?
        } else {
            let prefix = prefix_of(&text)?;
            let doc = xml(text.as_bytes())?;
            let updated = match child(doc.root_element(), "dataValidations") {
                Some(list) if !text[list.range()].trim_end().ends_with("/>") => {
                    let raw = &text[list.range()];
                    let close =
                        list.range().start + raw.rfind("</").context("invalid dataValidations")?;
                    let mut out = text.clone();
                    out.insert_str(close, &element);
                    out
                }
                _ => insert_member(
                    &text,
                    "dataValidations",
                    &format!(
                        r#"<{prefix}dataValidations count="1">{element}</{prefix}dataValidations>"#
                    ),
                )?,
            };
            recount(&updated, "dataValidations", "dataValidation")?
        };
        writing.set(part, updated);
    }
    for (sqref, added) in extended {
        let text = writing.text(part)?.context("worksheet missing")?;
        let doc = xml(text.as_bytes())?;
        let Some(node) = doc.descendants().find(|n| {
            n.has_tag_name((NS, "dataValidation")) && n.attribute("sqref") == Some(sqref.as_str())
        }) else {
            continue;
        };
        let opening = opening_range(&text, node)?;
        let mut out = text.clone();
        out.replace_range(
            opening.clone(),
            &set_xml_attribute(&text[opening], "sqref", &format!("{sqref} {added}"))?,
        );
        writing.set(part, out);
    }
    for (cell, text, author) in notes {
        set_note(writing, part, &cell, &text, &author)?;
    }
    Ok(())
}

fn clear_links(writing: &mut Writing<'_>, part: &str, area: Area) -> Result<()> {
    let text = writing.text(part)?.context("worksheet missing")?;
    let doc = xml(text.as_bytes())?;
    let Some(list) = child(doc.root_element(), "hyperlinks") else {
        return Ok(());
    };
    let links: Vec<Node<'_, '_>> = list
        .children()
        .filter(|n| n.has_tag_name((NS, "hyperlink")))
        .collect();
    let mut gone = vec![];
    let mut ids = vec![];
    for link in &links {
        if sqref_meets(link.attribute("ref").unwrap_or_default(), area)? {
            gone.push(link.range());
            if let Some(id) = link.attribute((REL, "id")) {
                ids.push(id.to_owned());
            }
        }
    }
    if gone.is_empty() {
        return Ok(());
    }
    let edits: Vec<_> = if gone.len() == links.len() {
        vec![(list.range(), String::new())]
    } else {
        gone.into_iter()
            .map(|range| (range, String::new()))
            .collect()
    };
    let updated = splice(&text, edits, "links")?;
    writing.set(part, updated);
    for id in ids {
        writing.unrelate(part, &id)?;
    }
    Ok(())
}

fn add_link(
    writing: &mut Writing<'_>,
    part: &str,
    range: &str,
    location: Option<&str>,
    url: Option<&str>,
    tooltip: Option<&str>,
) -> Result<()> {
    let mut attributes = format!(r#" ref="{}""#, xml_attr(range));
    if let Some(url) = url {
        let id = writing.relate(part, HYPERLINK, url, true)?;
        attributes.push_str(&format!(r#" xmlns:r="{REL}" r:id="{}""#, xml_attr(&id)));
    }
    if let Some(location) = location {
        attributes.push_str(&format!(r#" location="{}""#, xml_attr(location)));
    }
    if let Some(tooltip) = tooltip {
        attributes.push_str(&format!(r#" tooltip="{}""#, xml_attr(tooltip)));
    }
    let text = writing.text(part)?.context("worksheet missing")?;
    let prefix = prefix_of(&text)?;
    let element = format!("<{prefix}hyperlink{attributes}/>");
    let doc = xml(text.as_bytes())?;
    let updated = match child(doc.root_element(), "hyperlinks") {
        Some(list) if !text[list.range()].trim_end().ends_with("/>") => {
            let raw = &text[list.range()];
            let close = list.range().start + raw.rfind("</").context("invalid hyperlinks")?;
            let mut out = text.clone();
            out.insert_str(close, &element);
            out
        }
        Some(list) => {
            let mut out = text.clone();
            out.replace_range(
                list.range(),
                &format!("<{prefix}hyperlinks>{element}</{prefix}hyperlinks>"),
            );
            out
        }
        None => insert_member(
            &text,
            "hyperlinks",
            &format!("<{prefix}hyperlinks>{element}</{prefix}hyperlinks>"),
        )?,
    };
    writing.set(part, updated);
    Ok(())
}

/// Clears the cells of `area` from the rules named `name`
/// (`dataValidation`, `conditionalFormatting`) of the worksheet and its
/// extension list: a rule keeps the cells outside `area`, and goes when none
/// is left.
fn clear_rules(writing: &mut Writing<'_>, part: &str, area: Area, name: &str) -> Result<()> {
    let text = writing.text(part)?.context("worksheet missing")?;
    let doc = xml(text.as_bytes())?;
    let mut edits = vec![];
    let mut emptied: BTreeMap<(usize, usize), (usize, usize)> = BTreeMap::new();
    for node in doc
        .descendants()
        .filter(|n| n.has_tag_name((NS, name)) || n.has_tag_name((X14, name)))
    {
        let extended = node.has_tag_name((X14, name));
        let sqref_node = node.children().find(|n| n.has_tag_name((XM, "sqref")));
        let sqref = if extended {
            sqref_node.and_then(|n| n.text()).unwrap_or_default()
        } else {
            node.attribute("sqref").unwrap_or_default()
        };
        if !sqref_meets(sqref, area)? {
            continue;
        }
        // The list holding the rule, which goes with its last rule.
        let list = node.parent_element().context("rule without its list")?;
        let counted = emptied
            .entry((list.range().start, list.range().end))
            .or_insert_with(|| {
                (
                    list.children()
                        .filter(|n| n.is_element() && n.tag_name().name() == name)
                        .count(),
                    0,
                )
            });
        match sqref_without(sqref, area)? {
            Some(kept) if extended => {
                let sqref_node = sqref_node.context("rule without its cells")?;
                let inner = sqref_node
                    .children()
                    .find(Node::is_text)
                    .context("rule without its cells")?;
                edits.push((inner.range(), xml_attr(&kept)));
            }
            Some(kept) => {
                let opening = opening_range(&text, node)?;
                edits.push((
                    opening.clone(),
                    set_xml_attribute(&text[opening], "sqref", &kept)?,
                ));
            }
            None => {
                counted.1 += 1;
                edits.push((node.range(), String::new()));
            }
        }
    }
    // A list left without a rule goes; a conditional format is its own list.
    for (&(start, end), (all, gone)) in &emptied {
        if name == "conditionalFormatting" {
            continue;
        }
        if all == gone {
            edits.retain(|(range, _)| !(range.start >= start && range.end <= end));
            edits.push((start..end, String::new()));
        }
    }
    if edits.is_empty() {
        return Ok(());
    }
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut updated = splice(&text, edits, "rules")?;
    if name == "dataValidation" {
        updated = recount(&updated, "dataValidations", "dataValidation")?;
    }
    writing.set(part, updated);
    Ok(())
}

/// The worksheet `text` with the `count` of its list `list` set to the
/// number of its `member` elements.
fn recount(text: &str, list: &str, member: &str) -> Result<String> {
    let doc = xml(text.as_bytes())?;
    let Some(node) = child(doc.root_element(), list) else {
        return Ok(text.to_owned());
    };
    let count = node
        .children()
        .filter(|n| n.has_tag_name((NS, member)))
        .count();
    let opening = opening_range(text, node)?;
    let mut out = text.to_owned();
    out.replace_range(
        opening.clone(),
        &set_xml_attribute(&text[opening], "count", &count.to_string())?,
    );
    Ok(out)
}

fn add_validation(writing: &mut Writing<'_>, part: &str, range: &str, rule: &Value) -> Result<()> {
    let text = writing.text(part)?.context("worksheet missing")?;
    let prefix = prefix_of(&text)?;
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
    attributes.push_str(&format!(r#" sqref="{}""#, xml_attr(range)));
    let mut formulas = String::new();
    for name in ["formula1", "formula2"] {
        if let Some(formula) = rule[name].as_str() {
            formulas.push_str(&format!(
                "<{prefix}{name}>{}</{prefix}{name}>",
                xml_text(formula)
            ));
        }
    }
    let element =
        format!("<{prefix}dataValidation{attributes}>{formulas}</{prefix}dataValidation>");
    let doc = xml(text.as_bytes())?;
    let updated = match child(doc.root_element(), "dataValidations") {
        Some(list) if !text[list.range()].trim_end().ends_with("/>") => {
            let raw = &text[list.range()];
            let close = list.range().start + raw.rfind("</").context("invalid dataValidations")?;
            let mut out = text.clone();
            out.insert_str(close, &element);
            out
        }
        Some(list) => {
            let mut out = text.clone();
            out.replace_range(
                list.range(),
                &format!(
                    r#"<{prefix}dataValidations count="1">{element}</{prefix}dataValidations>"#
                ),
            );
            out
        }
        None => insert_member(
            &text,
            "dataValidations",
            &format!(r#"<{prefix}dataValidations count="1">{element}</{prefix}dataValidations>"#),
        )?,
    };
    writing.set(
        part,
        recount(&updated, "dataValidations", "dataValidation")?,
    );
    Ok(())
}

/// Text written as the content of an element.
fn xml_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn add_conditional_format(
    writing: &mut Writing<'_>,
    part: &str,
    range: &str,
    rule: &Value,
) -> Result<()> {
    let dxf = add_differential_format(writing, &rule["format"])?;
    let text = writing.text(part)?.context("worksheet missing")?;
    let prefix = prefix_of(&text)?;
    // A new rule goes ahead of the others, as Excel puts it.
    let doc = xml(text.as_bytes())?;
    let mut edits = vec![];
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "cfRule")
    {
        if let Some(priority) = node
            .attribute("priority")
            .and_then(|p| p.parse::<u64>().ok())
        {
            let opening = opening_range(&text, node)?;
            edits.push((
                opening.clone(),
                set_xml_attribute(&text[opening], "priority", &(priority + 1).to_string())?,
            ));
        }
    }
    let shifted = splice(&text, edits, "priorities")?;
    let mut attributes = format!(
        r#" type="{}" dxfId="{dxf}" priority="1""#,
        xml_attr(string(&rule["type"])?)
    );
    if let Some(operator) = rule["operator"].as_str() {
        attributes.push_str(&format!(r#" operator="{}""#, xml_attr(operator)));
    }
    if rule["stop"] == true {
        attributes.push_str(r#" stopIfTrue="1""#);
    }
    let formulas: String = rule["formulas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|formula| format!("<{prefix}formula>{}</{prefix}formula>", xml_text(formula)))
        .collect();
    let element = format!(
        r#"<{prefix}conditionalFormatting sqref="{}"><{prefix}cfRule{attributes}>{formulas}</{prefix}cfRule></{prefix}conditionalFormatting>"#,
        xml_attr(range)
    );
    writing.set(
        part,
        insert_member(&shifted, "conditionalFormatting", &element)?,
    );
    Ok(())
}

/// Adds the differential format `format` (fill, font color and emphasis,
/// number format) to the styles part, returning its index.
fn add_differential_format(writing: &mut Writing<'_>, format: &Value) -> Result<usize> {
    let styles = writing
        .text("xl/styles.xml")?
        .context("the workbook has no styles part, so ARP cannot add a conditional format")?;
    let doc = xml(styles.as_bytes())?;
    let root = doc.root_element();
    let prefix = element_tag(&styles[root.range()])?
        .strip_suffix("styleSheet")
        .context("invalid styleSheet tag")?
        .to_owned();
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
            200 + child(root, "dxfs")
                .map_or(0, |list| list.children().filter(Node::is_element).count()),
            xml_attr(code)
        ));
    }
    if let Some(color) = format["fill"].as_str() {
        dxf.push_str(&format!(
            r#"<{prefix}fill><{prefix}patternFill><{prefix}bgColor rgb="FF{color}"/></{prefix}patternFill></{prefix}fill>"#
        ));
    }
    let element = format!("<{prefix}dxf>{dxf}</{prefix}dxf>");
    let (updated, index) = match child(root, "dxfs") {
        Some(list) => {
            let count = list.children().filter(Node::is_element).count();
            let raw = &styles[list.range()];
            let (opening, _) = xml_opening(raw)?;
            let opening = set_xml_attribute(opening, "count", &(count + 1).to_string())?;
            let replaced = if raw.trim_end().ends_with("/>") {
                format!(
                    "{}>{element}</{prefix}dxfs>",
                    opening
                        .trim_end_matches('>')
                        .trim_end_matches('/')
                        .trim_end()
                )
            } else {
                let close = raw.rfind("</").context("invalid dxfs")?;
                format!(
                    "{opening}{}{element}{}",
                    &raw[xml_opening(raw)?.0.len()..close],
                    &raw[close..]
                )
            };
            let mut out = styles.clone();
            out.replace_range(list.range(), &replaced);
            (out, count)
        }
        None => {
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
            let after = root
                .children()
                .filter(Node::is_element)
                .rfind(|n| BEFORE.contains(&n.tag_name().name()))
                .context("styles part without its formats")?;
            let mut out = styles.clone();
            out.insert_str(
                after.range().end,
                &format!(r#"<{prefix}dxfs count="1">{element}</{prefix}dxfs>"#),
            );
            (out, 0)
        }
    };
    writing.set("xl/styles.xml", updated);
    Ok(index)
}

// ---------------------------------------------------------------- notes

/// The comments part and VML drawing of the sheet `part`, made when it has
/// none.
fn note_parts(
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

fn set_note(
    writing: &mut Writing<'_>,
    part: &str,
    cell: &str,
    text: &str,
    author: &str,
) -> Result<()> {
    if let Some((_, threaded)) = writing.related(part, &format!("{MS_REL}/threadedComment"))?
        && let Some(threads) = writing.text(&threaded)?
        && threads.contains(&format!(r#"ref="{cell}""#))
    {
        bail!("{cell} holds a threaded comment; edit it in Excel");
    }
    let (comments_part, vml_part) = note_parts(writing, part, true)?.context("note parts")?;
    let comments = writing
        .text(&comments_part)?
        .context("comments part missing")?;
    let doc = xml(comments.as_bytes())?;
    let root = doc.root_element();
    let prefix = element_tag(&comments[root.range()])?
        .strip_suffix("comments")
        .context("invalid comments tag")?
        .to_owned();
    // The note's author, added to the authors when new.
    let authors: Vec<Node<'_, '_>> = child(root, "authors")
        .map(|list| {
            list.children()
                .filter(|n| n.has_tag_name((NS, "author")))
                .collect()
        })
        .unwrap_or_default();
    let name = if author.is_empty() { "ARP" } else { author };
    let mut edits = vec![];
    let author_id = match authors.iter().position(|a| a.text() == Some(name)) {
        Some(index) => index,
        None => {
            let list = child(root, "authors").context("comments without authors")?;
            let raw = &comments[list.range()];
            let element = format!("<{prefix}author>{}</{prefix}author>", xml_text(name));
            if raw.trim_end().ends_with("/>") {
                edits.push((
                    list.range(),
                    format!("<{prefix}authors>{element}</{prefix}authors>"),
                ));
            } else {
                let close = list.range().start + raw.rfind("</").context("invalid authors")?;
                edits.push((close..close, element));
            }
            authors.len()
        }
    };
    let body = format!(
        r#"<{prefix}text><{prefix}t xml:space="preserve">{}</{prefix}t></{prefix}text>"#,
        xml_text(text)
    );
    let list = child(root, "commentList").context("comments without their list")?;
    let existing = list
        .children()
        .find(|n| n.has_tag_name((NS, "comment")) && n.attribute("ref") == Some(cell));
    let element =
        format!(r#"<{prefix}comment ref="{cell}" authorId="{author_id}">{body}</{prefix}comment>"#);
    match existing {
        Some(node) => edits.push((node.range(), element)),
        None => {
            let raw = &comments[list.range()];
            if raw.trim_end().ends_with("/>") {
                edits.push((
                    list.range(),
                    format!("<{prefix}commentList>{element}</{prefix}commentList>"),
                ));
            } else {
                let close = list.range().start + raw.rfind("</").context("invalid commentList")?;
                edits.push((close..close, element));
            }
        }
    }
    edits.sort_by_key(|(range, _)| range.start);
    writing.set(&comments_part, splice(&comments, edits, "comments")?);
    // A new note gets its shape, hidden beside the cell as Excel puts it.
    let vml = writing.text(&vml_part)?.context("VML drawing missing")?;
    let (column, row) = coordinate(cell)?;
    if !note_shapes(&vml)
        .iter()
        .any(|(at, _)| *at == (row - 1, column - 1))
    {
        let id = next_shape_id(&vml);
        let shape = format!(
            r##"<v:shape id="_x0000_s{id}" type="#_x0000_t202" style="position:absolute;margin-left:0;margin-top:0;width:108pt;height:59.25pt;z-index:{id};visibility:hidden" fillcolor="#ffffe1" o:insetmode="auto"><v:fill color2="#ffffe1"/><v:shadow on="t" color="black" obscured="t"/><v:path o:connecttype="none"/><v:textbox style="mso-direction-alt:auto"><div style="text-align:left"></div></v:textbox><x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{}, 15, {}, 10, {}, 15, {}, 4</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{}</x:Row><x:Column>{}</x:Column></x:ClientData></v:shape>"##,
            column,
            row.saturating_sub(2),
            column + 2,
            row + 2,
            row - 1,
            column - 1
        );
        let close = vml.rfind("</xml>").context("invalid VML drawing")?;
        let mut out = vml.clone();
        out.insert_str(close, &shape);
        writing.set(&vml_part, out);
    }
    Ok(())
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

fn clear_notes(writing: &mut Writing<'_>, part: &str, area: Area) -> Result<()> {
    let Some((comments_part, vml_part)) = note_parts(writing, part, false)? else {
        return Ok(());
    };
    let comments = writing
        .text(&comments_part)?
        .context("comments part missing")?;
    let doc = xml(comments.as_bytes())?;
    let mut gone = BTreeSet::new();
    let mut edits = vec![];
    for node in doc
        .descendants()
        .filter(|n| n.has_tag_name((NS, "comment")))
    {
        let cell = node.attribute("ref").unwrap_or_default();
        if sqref_meets(cell, area)? {
            let (column, row) = coordinate(cell)?;
            gone.insert((row - 1, column - 1));
            edits.push((node.range(), String::new()));
        }
    }
    if edits.is_empty() {
        return Ok(());
    }
    writing.set(&comments_part, splice(&comments, edits, "comments")?);
    let vml = writing.text(&vml_part)?.context("VML drawing missing")?;
    let edits: Vec<_> = note_shapes(&vml)
        .into_iter()
        .filter(|(at, _)| gone.contains(at))
        .map(|(_, range)| (range, String::new()))
        .collect();
    writing.set(&vml_part, splice(&vml, edits, "VML drawing")?);
    Ok(())
}

// ---------------------------------------------------------------- checking

/// Each operation is in the workbook `read` back as written: a link, note,
/// validation or conditional format over its range, or none of the cleared
/// ones left there.
fn ensure_written(read: &Workbook, written: &[(&CellObjectOperation, String)]) -> Result<()> {
    // Only the last operation of a range shows: an earlier one is replaced.
    for (index, (operation, range)) in written.iter().enumerate() {
        let sheet = read
            .sheets
            .iter()
            .find(|sheet| sheet["name"] == operation.sheet.as_str())
            .context("written sheet missing")?;
        // A later operation on the same things over some of the cells
        // decides what they read back.
        let replaced = written[index + 1..].iter().any(|(later, later_range)| {
            later.sheet == operation.sheet
                && same_family(&later.kind, &operation.kind)
                && later_range.split_whitespace().any(|part| {
                    Area::parse(part).is_ok_and(|area| sqref_meets(range, area).unwrap_or(true))
                })
        });
        if replaced {
            continue;
        }
        let cells = |list: &str, key: &str| -> Vec<String> {
            sheet[list]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| entry[key].as_str().map(str::to_owned))
                .collect()
        };
        let covers = |list: &str, key: &str| -> Result<bool> {
            for part in range.split_whitespace() {
                let area = Area::parse(part)?;
                if !cells(list, key)
                    .iter()
                    .any(|sqref| sqref_meets(sqref, area).unwrap_or(false))
                {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        let clear = |list: &str, key: &str| -> Result<bool> { Ok(!covers(list, key)?) };
        let fine = match &operation.kind {
            CellObjectKind::Link { .. } => covers("links", "range")?,
            CellObjectKind::ClearLinks => clear("links", "range")?,
            CellObjectKind::Note { text, .. } => sheet["comments"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|note| {
                    note["text"] == text.as_str()
                        && range.starts_with(note["address"].as_str().unwrap_or("?"))
                }),
            CellObjectKind::ClearNotes => clear("comments", "address")?,
            CellObjectKind::Validation(_) => covers("validations", "range")?,
            CellObjectKind::ClearValidations => clear("validations", "range")?,
            CellObjectKind::ConditionalFormat(_) => covers("conditional_formats", "range")?,
            CellObjectKind::ClearConditionalFormats => clear("conditional_formats", "range")?,
            CellObjectKind::Copy { .. } => true,
            CellObjectKind::Table { .. } => read.parts.iter().any(|(name, bytes)| {
                name.starts_with("xl/tables/")
                    && String::from_utf8_lossy(bytes).contains(&format!("ref=\"{range}\""))
            }),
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

/// Whether two kinds set or clear the same things.
fn same_family(a: &CellObjectKind, b: &CellObjectKind) -> bool {
    use CellObjectKind::*;
    let family = |kind: &CellObjectKind| match kind {
        Link { .. } | ClearLinks => 0,
        Note { .. } | ClearNotes => 1,
        Validation(_) | ClearValidations => 2,
        ConditionalFormat(_) | ClearConditionalFormats => 3,
        Copy { .. } => 4,
        Table { .. } => 5,
    };
    family(a) == family(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_workbook::Package;

    const SHEET: &str = "xl/worksheets/sheet1.xml";
    const SHEET_RELS: &str = "xl/worksheets/_rels/sheet1.xml.rels";
    const STYLES: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><cellXfs count="1"><xf numFmtId="0" fontId="0"/></cellXfs></styleSheet>"#;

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
        assert_eq!(operations[2].kind, CellObjectKind::Copy { to: "D4".into() });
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
            "TableStyleMediumX",
            "TableStyleMedium2 ",
            "PivotStyleLight1",
            "Fancy2",
        ] {
            assert!(
                refusal(table(json!({"style":style}))).contains("a table style"),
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

    #[test]
    fn a_sqref_without_a_cut_keeps_its_other_ranges_and_none_when_all_go() {
        assert_eq!(
            sqref_without("A1:A3 C1:C3", area("A1:A3"))
                .unwrap()
                .as_deref(),
            Some("C1:C3")
        );
        assert_eq!(
            sqref_without("A1:A3 C1:C3", area("B2")).unwrap().as_deref(),
            Some("A1:A3 C1:C3")
        );
        assert_eq!(
            sqref_without("A1:A3  C1:C3", area("A2"))
                .unwrap()
                .as_deref(),
            Some("A1 A3 C1:C3")
        );
        assert_eq!(sqref_without("A1:A3 C1:C3", area("A:C")).unwrap(), None);
        assert!(!sqref_meets("A1 C1", area("B1")).unwrap());
        assert!(sqref_meets("A1 C1", area("C:C")).unwrap());
        assert!(sqref_meets("A1 C1", area("1:1")).unwrap());
        assert!(sqref_meets("A1 nonsense", area("B1")).is_err());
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

    #[test]
    fn a_list_is_recounted_by_its_members_and_a_missing_list_is_left() {
        let text = worksheet(
            r#"<sheetData/><dataValidations count="5"><dataValidation sqref="A1"/><dataValidation sqref="B1"/></dataValidations>"#,
        );
        let counted = recount(&text, "dataValidations", "dataValidation").unwrap();
        assert!(
            counted.contains(r#"<dataValidations count="2">"#),
            "{counted}"
        );
        let none = worksheet("<sheetData/>");
        assert_eq!(recount(&none, "tableParts", "tablePart").unwrap(), none);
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
    /// is marked so; taking it away leaves the others. (The kinds given are
    /// ones the extraction does not follow, so their parts need not exist.)
    #[test]
    fn a_relationship_takes_a_free_id_and_goes_alone() {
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
        writing.unrelate(SHEET, "rId3").unwrap();
        writing.unrelate(SHEET, "rId9").unwrap();
        assert_eq!(writing.related(SHEET, SECOND).unwrap(), None);
        assert_eq!(
            relationship_ids(&read(&writing, SHEET_RELS)).unwrap(),
            BTreeSet::from(["rId1".into(), "rId2".into(), "rId4".into()])
        );
    }

    /// Links read back as written; clearing some cells takes away the links
    /// meeting them with their relationships, and the list with its last.
    #[test]
    fn links_read_back_and_go_with_their_relationships() {
        let book = Package::content("<sheetData/><pageMargins/>").workbook();
        let mut writing = writing(&book);
        add_link(
            &mut writing,
            SHEET,
            "A1",
            None,
            Some("https://example.com"),
            Some("Go & see"),
        )
        .unwrap();
        add_link(&mut writing, SHEET, "B2:B3", Some("S!D1"), None, None).unwrap();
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

        clear_links(&mut writing, SHEET, area("A1:A5")).unwrap();
        let text = read(&writing, SHEET);
        let doc = xml(text.as_bytes()).unwrap();
        let links = extract_links(&parts(&writing), SHEET, doc.root_element()).unwrap();
        assert_eq!(links, [json!({"range":"B2:B3","location":"S!D1"})]);
        assert_eq!(writing.related(SHEET, HYPERLINK).unwrap(), None);

        clear_links(&mut writing, SHEET, area("3:3")).unwrap();
        assert_eq!(
            members(&read(&writing, SHEET)),
            ["sheetData", "pageMargins"]
        );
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
        clear_rules(&mut writing, SHEET, area("B2"), "dataValidation").unwrap();
        assert_eq!(ranges(&writing), ["A1:C1 A3:C3 A2 C2", "E1", "F1:F4"]);
        clear_rules(&mut writing, SHEET, area("E1:F2"), "dataValidation").unwrap();
        assert_eq!(ranges(&writing), ["A1:C1 A3:C3 A2 C2", "F3:F4"]);
        assert!(read(&writing, SHEET).contains(r#"<dataValidations count="1">"#));
        clear_rules(&mut writing, SHEET, area("A:C"), "dataValidation").unwrap();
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
        clear_rules(&mut writing, SHEET, area("A:A"), "conditionalFormatting").unwrap();
        clear_rules(&mut writing, SHEET, area("B2"), "conditionalFormatting").unwrap();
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
            add_validation(&mut writing, SHEET, "C1:C3", &rule).unwrap();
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
        add_conditional_format(&mut writing, SHEET, "B1:B5", &rule).unwrap();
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
        make_table(&mut writing, SHEET, "A1:B3", None, None).unwrap();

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
        make_table(&mut writing, SHEET, "A1:C2", None, None).unwrap();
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
        make_table(&mut writing, SHEET, "D1:E2", Some("Prices"), Some("none")).unwrap();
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
            ("A1:A3", Some("SALES"), "has a table named SALES"),
        ] {
            let mut writing = writing(&book);
            let error = make_table(&mut writing, SHEET, range, name, None)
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
        let copy = operation("c", "A1:A2", CellObjectKind::Copy { to: "C1".into() });
        copy_objects(&mut writing, SHEET, &copy, "C1", &[]).unwrap();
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
            merges: false,
            vba_unchanged: false,
            band: None,
        };
        let operations = [
            operation(
                "link",
                "A1",
                CellObjectKind::Link {
                    location: None,
                    url: Some("https://example.com".into()),
                    tooltip: None,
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
        let changed = apply_cell_objects(&path, &[inserted], &operations).unwrap();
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
            apply_cell_objects(&path, &[], &operations).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
