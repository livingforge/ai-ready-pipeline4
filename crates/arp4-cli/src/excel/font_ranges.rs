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
            crate::fonts::ensure_excel_size(&edit)?;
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
        let shown = |edits: &Ranged, part: &str, target: &str, held: &Value| -> Result<()> {
            match edits.get(part).and_then(|part| part.get(target)) {
                Some(edits) => crate::fonts::ensure_shown(held, edits).with_context(|| {
                    format!("the font of {part}!{target} was not written as given")
                }),
                None => Ok(()),
            }
        };
        let mut bold = BTreeMap::new();
        for part in shapes.keys() {
            let drawing = std::str::from_utf8(&written.parts[part])?;
            bold.insert(
                part.as_str(),
                crate::document_source::bold_shape_text(drawing)?,
            );
        }
        // The texts stand as they were: only their fonts are parted.
        for (old, new) in self.sheet_values().iter().zip(&written.sheet_values()) {
            let sheet = string(&old["name"])?;
            let part = string(&old["part"])?;
            for (before, after) in array(&old["cells"])?.iter().zip(array(&new["cells"])?) {
                ensure!(
                    before["address"] == after["address"]
                        && before["value"] == after["value"]
                        && before["formula"] == after["formula"],
                    "a font range changed the value of {sheet}!{}",
                    before["address"]
                );
                shown(&cells, part, string(&after["address"])?, after)?;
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
                if let Some((part, id)) = after["id"].as_str().and_then(|id| id.rsplit_once('#'))
                    && let Some(bold) = bold.get(part).and_then(|part| part.get(id))
                {
                    // What is recorded of a shape leaves out its bold.
                    let mut held = after.clone();
                    held["style"]["partial"]["bold"] =
                        bold.iter().map(|on| json!([on.start, on.end])).collect();
                    shown(&shapes, part, id, &held)?;
                }
            }
        }
        Ok((written, patched.into_keys().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_workbook::Package;

    fn bold(chars: std::ops::Range<usize>) -> RangeEdit {
        RangeEdit {
            chars,
            edit: FontEdit {
                bold: Some(true),
                ..FontEdit::default()
            },
        }
    }

    fn sized(chars: std::ops::Range<usize>, size: f64) -> RangeEdit {
        RangeEdit {
            chars,
            edit: FontEdit {
                size: Some(size),
                ..FontEdit::default()
            },
        }
    }

    fn runs(list: &[(&str, Option<&str>)]) -> Runs {
        list.iter()
            .map(|(text, properties)| ((*text).to_owned(), properties.map(str::to_owned)))
            .collect()
    }

    const BASE: &str = r#"<rPr><sz val="11"/><rFont val="Calibri"/></rPr>"#;

    #[test]
    fn a_styles_font_becomes_run_properties_naming_its_font_as_runs_do() {
        assert_eq!(
            run_properties_of(r#"<font><b/><sz val="11"/><color theme="1"/><name val="Calibri"/><family val="2"/><scheme val="minor"/></font>"#)
                .unwrap(),
            r#"<rPr><b/><sz val="11"/><color theme="1"/><rFont val="Calibri"/><family val="2"/><scheme val="minor"/></rPr>"#
        );
        // Only the element is renamed, not a face that is called so.
        assert_eq!(
            run_properties_of(r#"<font><name val="name"/></font>"#).unwrap(),
            r#"<rPr><rFont val="name"/></rPr>"#
        );
        assert_eq!(run_properties_of("<font/>").unwrap(), "<rPr></rPr>");
        assert!(run_properties_of("<font>").is_err());
    }

    #[test]
    fn a_range_inside_a_run_parts_it_in_three() {
        assert_eq!(
            ranged_runs(runs(&[("Hello world", None)]), BASE, &[bold(2..5)]).unwrap(),
            runs(&[
                ("He", None),
                (
                    "llo",
                    Some(r#"<rPr><sz val="11"/><rFont val="Calibri"/><b/></rPr>"#)
                ),
                (" world", None),
            ])
        );
    }

    /// A run with properties of its own keeps them under the range's; a run
    /// in the cell's font takes the cell's font first.
    #[test]
    fn a_range_across_runs_edits_each_runs_own_properties() {
        let italic = r#"<rPr><i/><sz val="9"/></rPr>"#;
        assert_eq!(
            ranged_runs(
                runs(&[("ab", Some(italic)), ("cd", None)]),
                BASE,
                &[sized(1..3, 14.0)]
            )
            .unwrap(),
            runs(&[
                ("a", Some(italic)),
                ("b", Some(r#"<rPr><i/><sz val="14"/></rPr>"#)),
                (
                    "c",
                    Some(r#"<rPr><rFont val="Calibri"/><sz val="14"/></rPr>"#)
                ),
                ("d", None),
            ])
        );
    }

    #[test]
    fn overlapping_ranges_apply_in_the_order_given() {
        let parted = ranged_runs(
            runs(&[("abcd", None)]),
            BASE,
            &[sized(0..3, 12.0), sized(1..4, 20.0), bold(2..3)],
        )
        .unwrap();
        assert_eq!(
            parted,
            runs(&[
                (
                    "a",
                    Some(r#"<rPr><rFont val="Calibri"/><sz val="12"/></rPr>"#)
                ),
                (
                    "b",
                    Some(r#"<rPr><rFont val="Calibri"/><sz val="20"/></rPr>"#)
                ),
                (
                    "c",
                    Some(r#"<rPr><rFont val="Calibri"/><sz val="20"/><b/></rPr>"#)
                ),
                (
                    "d",
                    Some(r#"<rPr><rFont val="Calibri"/><sz val="20"/></rPr>"#)
                ),
            ])
        );
    }

    /// Ranges count characters, not bytes, so text outside the Basic
    /// Multilingual Plane is one character; an empty run holds none.
    #[test]
    fn ranges_count_characters_and_skip_empty_runs() {
        let parted = ranged_runs(
            runs(&[("売上😀", None), ("", Some("<rPr><b/></rPr>")), ("x", None)]),
            BASE,
            &[bold(2..4)],
        )
        .unwrap();
        let texts: Vec<_> = parted.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(texts, ["売上", "😀", "x"]);
        assert!(parted[0].1.is_none());
        assert!(parted[1].1.as_deref().unwrap().ends_with("<b/></rPr>"));
        assert!(parted[2].1.as_deref().unwrap().ends_with("<b/></rPr>"));
    }

    #[test]
    fn runs_no_range_reaches_are_kept_as_they_were() {
        let original = runs(&[("ab", Some("<rPr><i/></rPr>")), ("cd", None)]);
        assert_eq!(ranged_runs(original.clone(), BASE, &[]).unwrap(), original);
        assert_eq!(
            ranged_runs(original.clone(), BASE, &[bold(4..6)]).unwrap(),
            original
        );
    }

    #[test]
    fn run_text_keeps_its_spaces_and_escapes_what_xml_needs() {
        assert_eq!(
            text_element(" a<b>&c\r_x0041_ "),
            r#"<t xml:space="preserve"> a&lt;b&gt;&amp;c&#13;_x005F_x0041_ </t>"#
        );
    }

    /// A workbook of one sheet `S` whose cells are `cells`, with the shared
    /// strings `shared` and two fonts.
    fn workbook(cells: &str, shared: &[&str]) -> Workbook {
        Package::sheet(format!(
            r#"<worksheet xmlns="{NS}"><sheetData><row r="1">{cells}</row></sheetData></worksheet>"#
        ))
        .styles(format!(
            r#"<styleSheet xmlns="{NS}"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><i/><sz val="9"/><name val="Arial"/></font></fonts><cellXfs count="2"><xf fontId="0"/><xf fontId="1" applyFont="1"/></cellXfs></styleSheet>"#
        ))
        .shared_strings(shared)
        .workbook()
    }

    fn change(cell: &str, range: [u64; 2], after: Value) -> Value {
        json!({"sheet":"S","cell":cell,"range":range,"after":after})
    }

    fn sheet_xml(book: &Workbook) -> &str {
        std::str::from_utf8(&book.parts["xl/worksheets/sheet1.xml"]).unwrap()
    }

    /// A shared string becomes the cell's own text, its runs parted where
    /// the range starts and ends, in the font of the cell's format.
    #[test]
    fn a_shared_string_cell_becomes_rich_text_of_its_own() {
        let book = workbook(r#"<c r="A1" s="1" t="s"><v>0</v></c>"#, &["<t>abcd</t>"]);
        let (written, changed) = book
            .with_font_ranges(&[change("A1", [1, 3], json!({"bold":true}))])
            .unwrap();
        assert_eq!(changed, ["xl/worksheets/sheet1.xml"]);
        let font = r#"<i/><sz val="9"/><rFont val="Arial"/>"#;
        assert!(
            sheet_xml(&written).contains(&format!(
                r#"<c r="A1" s="1" t="inlineStr"><is xmlns="{NS}"><r><t xml:space="preserve">a</t></r><r><rPr>{font}<b/></rPr><t xml:space="preserve">bc</t></r><r><t xml:space="preserve">d</t></r></is></c>"#
            )),
            "{}",
            sheet_xml(&written)
        );
    }

    /// Phonetic readings follow the runs and are kept as they were.
    #[test]
    fn an_inline_string_keeps_its_runs_and_phonetic_readings() {
        let book = workbook(
            r#"<c r="A1" t="inlineStr"><is><r><rPr><b/></rPr><t>東京</t></r><r><t>都</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></is></c>"#,
            &[],
        );
        let (written, _) = book
            .with_font_ranges(&[change("A1", [1, 2], json!({"size":20}))])
            .unwrap();
        let sheet = sheet_xml(&written);
        assert!(
            sheet.contains(r#"<r><rPr><b/></rPr><t xml:space="preserve">東</t></r><r><rPr><b/><sz val="20"/></rPr><t xml:space="preserve">京</t></r><r><t xml:space="preserve">都</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></is>"#),
            "{sheet}"
        );
    }

    #[test]
    fn a_range_is_refused_on_cells_without_that_much_text() {
        let book = workbook(
            r#"<c r="A1"><v>12</v></c><c r="B1" t="s"><v>0</v></c>"#,
            &["<t>ab</t>"],
        );
        let refusal = |change: Value| book.with_font_ranges(&[change]).err().unwrap().to_string();
        let bold = json!({"bold":true});
        assert!(refusal(change("A1", [0, 1], bold.clone())).contains("holds no text of its own"));
        assert!(
            refusal(change("B1", [1, 3], bold.clone()))
                .contains("ends past its text of 2 characters")
        );
        assert!(refusal(change("C1", [0, 1], bold.clone())).contains("has no cell element"));
        assert!(refusal(change("B1", [0, 1], json!({"size":410}))).contains("1 to 409 points"));
        assert!(
            refusal(change(
                "B1",
                [0, 1],
                json!({"latin":"Arial","east_asian":"Meiryo"})
            ))
            .contains("one font name")
        );
        let missing = json!({"sheet":"T","cell":"A1","range":[0,1],"after":bold});
        assert!(book.with_font_ranges(&[missing]).is_err());
        // The whole text may take a range ending at its last character.
        book.with_font_ranges(&[change("B1", [0, 2], json!({"size":409}))])
            .unwrap();
    }
}
