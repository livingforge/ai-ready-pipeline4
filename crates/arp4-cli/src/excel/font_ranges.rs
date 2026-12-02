//! Fonts given to ranges of the characters of a cell's text or a shape's
//! text. A cell's text becomes the cell's own rich text, a run for each
//! stretch of characters with one font: a stretch a range takes gets the
//! font of its run, or of the cell where it has none, with what the range
//! sets. A shape's runs are parted in the same way.
use super::fonts::StyleFormats;
use super::*;
use crate::fonts::{FontEdit, RangeEdit};

/// The runs of a cell's text: the characters of each with its properties
/// as written, none for text in the cell's font.
type Runs = Vec<(String, Option<String>)>;

/// The text of a `t` element as Excel writes it.
fn text_element(text: &str) -> String {
    format!(
        r#"<t xml:space="preserve">{}</t>"#,
        crate::fonts::element_text(&encode_xstring(text)).replace('\r', "&#13;")
    )
}

/// Run properties with the font the styles part writes as `font`: its
/// children, the name as a run names it.
fn run_properties_of(font: &str) -> Result<String> {
    let wrapped = format!(r#"<wrap xmlns="{NS}" xmlns:x="{NS}">{font}</wrap>"#);
    let doc = Document::parse(&wrapped)?;
    let element = doc
        .root_element()
        .first_element_child()
        .context("font element")?;
    let children: String = crate::fonts::children_of(&wrapped, element)
        .into_iter()
        .map(|(name, xml)| {
            if name == "name" {
                xml.replacen("name", "rFont", 1)
            } else {
                xml
            }
        })
        .collect();
    Ok(format!("<rPr>{children}</rPr>"))
}

/// `runs` with the ranges of `edits` given their fonts; `base` is the
/// properties a run without any takes them over.
fn ranged_runs(runs: Runs, base: &str, edits: &[RangeEdit]) -> Result<Runs> {
    let apply = |wrapped: &str, element: Option<Node<'_, '_>>, edit: &FontEdit| {
        crate::fonts::edited_excel_font(wrapped, element.context("run properties")?, "rFont", edit)
    };
    let mut out: Runs = vec![];
    let mut at = 0;
    for (text, properties) in runs {
        let chars = at..at + text.chars().count();
        at = chars.end;
        for (stretch, taking) in crate::fonts::stretches(&chars, edits) {
            let part = stretch.start - chars.start..stretch.end - chars.start;
            let written = if taking.is_empty() {
                properties.clone()
            } else {
                crate::fonts::folded_properties(
                    Some(properties.as_deref().unwrap_or(base)),
                    &format!(r#" xmlns="{NS}" xmlns:x="{NS}""#),
                    &taking,
                    &apply,
                )?
            };
            out.push((crate::fonts::characters(&text, &part), written));
        }
    }
    Ok(out)
}

/// The font changes of `fonts` that name a range, by the part of their
/// sheet or drawing, then their cell or shape.
type Ranged = BTreeMap<String, BTreeMap<String, Vec<RangeEdit>>>;

impl Workbook {
    /// The workbook with the fonts of `fonts` that name a `range` (its first
    /// and next-to-last character) written to those characters of their
    /// cells and shapes, and the parts changed.
    pub(super) fn with_font_ranges(&self, fonts: &[Value]) -> Result<(Workbook, Vec<String>)> {
        let (mut cells, mut shapes) = (Ranged::new(), Ranged::new());
        for change in fonts {
            let sheet = self
                .sheets
                .iter()
                .find(|s| s["name"] == change["sheet"])
                .with_context(|| format!("font edit sheet {} is missing", change["sheet"]))?;
            let chars = (|| {
                Some(
                    usize::try_from(change["range"][0].as_u64()?).ok()?
                        ..usize::try_from(change["range"][1].as_u64()?).ok()?,
                )
            })()
            .context("font range")?;
            let edit = FontEdit::parse_ranged(&change["after"])?;
            ensure!(
                edit.size.is_none_or(|size| size <= 409.0),
                "Excel font size must be 1 to 409 points"
            );
            let ranged = RangeEdit { chars, edit };
            if let Some(shape) = change["shape"].as_str() {
                let (part, id) = shape
                    .rsplit_once('#')
                    .context("shape ID without drawing part")?;
                shapes
                    .entry(part.to_owned())
                    .or_default()
                    .entry(id.to_owned())
                    .or_default()
                    .push(ranged);
            } else {
                crate::fonts::excel_name(&ranged.edit)?;
                cells
                    .entry(string(&sheet["part"])?.to_owned())
                    .or_default()
                    .entry(string(&change["cell"])?.to_owned())
                    .or_default()
                    .push(ranged);
            }
        }
        let mut patched = BTreeMap::new();
        if !cells.is_empty() {
            let styles = std::str::from_utf8(
                self.parts
                    .get("xl/styles.xml")
                    .context("the workbook has no styles part, so ARP cannot set cell fonts")?,
            )?;
            let formats = StyleFormats::new(styles)?;
            let shared = self
                .parts
                .get("xl/sharedStrings.xml")
                .map(|bytes| std::str::from_utf8(bytes))
                .transpose()?;
            let shared_doc = shared.map(Document::parse).transpose()?;
            let shared_items: Vec<Node<'_, '_>> = shared_doc
                .as_ref()
                .map(|doc| {
                    doc.root_element()
                        .children()
                        .filter(|n| n.has_tag_name((NS, "si")))
                        .collect()
                })
                .unwrap_or_default();
            for (part, edits) in &cells {
                let source = std::str::from_utf8(&self.parts[part])?;
                let doc = Document::parse(source)?;
                let mut splices = vec![];
                let mut seen = BTreeSet::new();
                for cell in doc.descendants().filter(|n| {
                    n.has_tag_name((NS, "c"))
                        && n.parent().is_some_and(|p| p.has_tag_name((NS, "row")))
                }) {
                    let address = cell.attribute("r").context("missing cell address")?;
                    let Some(edits) = edits.get(address) else {
                        continue;
                    };
                    seen.insert(address);
                    let (container, container_source) = match cell.attribute("t") {
                        Some("s") => {
                            let index: usize = child(cell, "v")
                                .and_then(|n| n.text())
                                .context("missing shared string index")?
                                .parse()?;
                            (
                                shared_items
                                    .get(index)
                                    .copied()
                                    .context("invalid shared string index")?,
                                shared.context("missing shared strings")?,
                            )
                        }
                        Some("inlineStr") => (
                            child(cell, "is").context("inline string without its text")?,
                            source,
                        ),
                        _ => bail!(
                            "{part}!{address} holds no text of its own; a range of characters is given a font in a text cell"
                        ),
                    };
                    let mut runs: Runs = vec![];
                    let mut rest = String::new();
                    for node in container.children().filter(Node::is_element) {
                        let text = |node: Node<'_, '_>| {
                            child(node, "t")
                                .and_then(|t| t.text())
                                .map(|t| decode_xstring(t).into_owned())
                                .unwrap_or_default()
                        };
                        if node.has_tag_name((NS, "t")) {
                            runs.push((
                                decode_xstring(node.text().unwrap_or_default()).into_owned(),
                                None,
                            ));
                        } else if node.has_tag_name((NS, "r")) {
                            runs.push((
                                text(node),
                                child(node, "rPr").map(|p| container_source[p.range()].to_owned()),
                            ));
                        } else {
                            // Phonetic readings follow the text, which keeps
                            // its characters.
                            rest.push_str(&container_source[node.range()]);
                        }
                    }
                    let length: usize = runs.iter().map(|(text, _)| text.chars().count()).sum();
                    ensure!(
                        edits.iter().all(|edit| edit.chars.end <= length),
                        "a font range of {part}!{address} ends past its text of {length} characters"
                    );
                    let format: usize = cell.attribute("s").unwrap_or("0").parse()?;
                    let base = run_properties_of(formats.font_of(format)?)?;
                    let content: String = ranged_runs(runs, &base, edits)?
                        .into_iter()
                        .filter(|(text, _)| !text.is_empty())
                        .map(|(text, properties)| {
                            format!(
                                "<r>{}{}</r>",
                                properties.unwrap_or_default(),
                                text_element(&text)
                            )
                        })
                        .collect();
                    let namespaces: String = container
                        .namespaces()
                        .filter(|ns| ns.name().is_some_and(|name| name != "xml"))
                        .map(|ns| {
                            format!(
                                " xmlns:{}=\"{}\"",
                                ns.name().unwrap_or_default(),
                                xml_attr(ns.uri())
                            )
                        })
                        .collect();
                    let raw = &source[cell.range()];
                    let (opening, _) = xml_opening(raw)?;
                    let tag = element_tag(raw)?;
                    let opening = remove_xml_attribute(opening, "t")?;
                    let opening = opening.trim_end_matches('>').trim_end_matches('/');
                    let retained: String = cell
                        .children()
                        .filter(Node::is_element)
                        .filter(|node| {
                            !node.has_tag_name((NS, "v")) && !node.has_tag_name((NS, "is"))
                        })
                        .map(|node| &source[node.range()])
                        .collect();
                    splices.push((
                        cell.range(),
                        format!(
                            "{opening} t=\"inlineStr\"><is xmlns=\"{NS}\"{namespaces}>{content}{rest}</is>{retained}</{tag}>"
                        ),
                    ));
                }
                if let Some(missing) = edits.keys().find(|a| !seen.contains(a.as_str())) {
                    bail!("font edit target {part}!{missing} has no cell element");
                }
                patched.insert(
                    part.clone(),
                    splice(source, splices, "cell font range")?.into_bytes(),
                );
            }
        }
        for (part, edits) in &shapes {
            let drawing = std::str::from_utf8(
                self.parts
                    .get(part)
                    .with_context(|| format!("drawing part {part} is missing"))?,
            )?;
            let edited = crate::document_source::edit_shape_font_ranges(drawing, edits)?;
            patched.insert(part.clone(), edited.into_bytes());
        }
        let written = Workbook::from_bytes(archive_bytes(&self.raw, &patched)?)?;
        // The texts stand as they were: only their fonts are parted.
        for (old, new) in self.sheet_values().iter().zip(&written.sheet_values()) {
            let sheet = string(&old["name"])?;
            for (before, after) in array(&old["cells"])?.iter().zip(array(&new["cells"])?) {
                ensure!(
                    before["address"] == after["address"]
                        && before["value"] == after["value"]
                        && before["formula"] == after["formula"],
                    "a font range changed the value of {sheet}!{}",
                    before["address"]
                );
            }
            for (before, after) in array(&old["drawings"])?
                .iter()
                .zip(array(&new["drawings"])?)
            {
                ensure!(
                    before["text"] == after["text"],
                    "a font range changed the text of shape {}",
                    before["id"]
                );
            }
        }
        Ok((written, patched.into_keys().collect()))
    }
}
