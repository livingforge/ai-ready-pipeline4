use super::*;
use roxmltree::NodeId;
use std::cell::OnceCell;

/// The shared string table of a package, parsed when a cell first refers to it.
pub(super) struct SharedStrings<'a> {
    parts: &'a BTreeMap<String, Vec<u8>>,
    table: OnceCell<StringTable<'a>>,
}

struct StringTable<'a> {
    source: &'a str,
    document: Document<'a>,
    items: Vec<NodeId>,
}

impl<'a> SharedStrings<'a> {
    pub(super) fn new(parts: &'a BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            parts,
            table: OnceCell::new(),
        }
    }

    /// The `si` at `index`, if any, and the text it was parsed from.
    fn item(&self, index: usize) -> Result<(Option<Node<'_, 'a>>, &'a str)> {
        let table = match self.table.get() {
            Some(table) => table,
            None => {
                let source = std::str::from_utf8(
                    self.parts
                        .get("xl/sharedStrings.xml")
                        .context("missing shared strings")?,
                )?;
                let document = xml(source.as_bytes())?;
                let items = document
                    .root_element()
                    .children()
                    .filter(|node| node.has_tag_name((NS, "si")))
                    .map(|node| node.id())
                    .collect();
                self.table.get_or_init(|| StringTable {
                    source,
                    document,
                    items,
                })
            }
        };
        Ok((
            table
                .items
                .get(index)
                .and_then(|id| table.document.get_node(*id)),
            table.source,
        ))
    }
}

/// Run properties remain invariant when shared strings become cell-local text.
pub(super) fn run_properties(
    cell: Node<'_, '_>,
    original: &str,
    shared: &SharedStrings<'_>,
) -> Result<Vec<String>> {
    let (container, source) = if cell.attribute("t") == Some("s") {
        let index: usize = child(cell, "v")
            .and_then(|node| node.text())
            .context("missing shared string index")?
            .parse()?;
        shared.item(index)?
    } else {
        (child(cell, "is"), original)
    };
    Ok(container
        .into_iter()
        .flat_map(|container| {
            container
                .children()
                .filter(|node| node.has_tag_name((NS, "r")))
        })
        .map(|run| child(run, "rPr").map_or(String::new(), |node| source[node.range()].to_owned()))
        .collect())
}

/// Text whose characters have formats or readings of their own, and the
/// content of a cell holding it so.
pub(super) type OwnText = (String, String);

/// The text a cell holds, and the content of a cell holding it when its
/// characters have formats or readings of their own.
#[derive(Clone)]
pub(super) struct HeldText {
    pub(super) text: String,
    pub(super) own: Option<String>,
}

/// The [`OwnText`] of `cell`, none for text all in the cell's format.
pub(super) fn own_text(
    cell: Node<'_, '_>,
    original: &str,
    shared: &SharedStrings<'_>,
) -> Result<Option<OwnText>> {
    let held = held_text(cell, original, shared)?;
    Ok(held.and_then(|held| Some((held.text, held.own?))))
}

/// The text `cell` holds, none when it holds a number, a formula or nothing.
pub(super) fn held_text(
    cell: Node<'_, '_>,
    original: &str,
    shared: &SharedStrings<'_>,
) -> Result<Option<HeldText>> {
    let (container, source) = match cell.attribute("t") {
        Some("s") => {
            let index = child(cell, "v")
                .and_then(|node| node.text())
                .context("missing shared string index")?;
            shared.item(index.parse()?)?
        }
        Some("inlineStr") => (child(cell, "is"), original),
        _ => return Ok(None),
    };
    let Some(container) = container.filter(|_| child(cell, "f").is_none()) else {
        return Ok(None);
    };
    let own = container
        .children()
        .any(|node| node.has_tag_name((NS, "r")) || node.has_tag_name((NS, "rPh")))
        .then(|| {
            let content = preserved_container(container, source)?;
            // Whether the cell shows its readings.
            Ok::<_, anyhow::Error>(match cell.attribute("ph") {
                Some("1" | "true") => format!(r#" ph="1"{content}"#),
                _ => content,
            })
        })
        .transpose()?;
    Ok(Some(HeldText {
        text: texts(container),
        own,
    }))
}

/// Edit only one unambiguously identified rich-text run. Shared strings are
/// copied into this cell, never changed in the shared string table.
pub(super) fn edited_body(
    cell: Node<'_, '_>,
    original: &str,
    shared: &SharedStrings<'_>,
    value: &Value,
    prefix: &str,
) -> Result<String> {
    let (container, source) = if cell.attribute("t") == Some("s") {
        let index: usize = child(cell, "v")
            .and_then(|node| node.text())
            .context("missing shared string index")?
            .parse()?;
        let (container, source) = shared.item(index)?;
        (
            Some(container.context("invalid shared string index")?),
            source,
        )
    } else {
        (child(cell, "is"), original)
    };
    let Some(container) = container else {
        return scalar_body(prefix, value);
    };
    if value
        .as_str()
        .is_some_and(|after| after == texts(container))
    {
        return preserved_container(container, source);
    }
    let runs: Vec<_> = container
        .children()
        .filter(|node| node.has_tag_name((NS, "r")))
        .collect();
    // Readings (rPh) of parts of the text, and the settings of how they show.
    let readings: Vec<_> = container
        .children()
        .filter(|node| node.has_tag_name((NS, "rPh")))
        .collect();
    let phonetic = !readings.is_empty() || child(container, "phoneticPr").is_some();
    if runs.is_empty() && !phonetic {
        return scalar_body(prefix, value);
    }
    let Some(after) = value.as_str() else {
        ensure!(runs.is_empty(), "rich text must be edited as a string");
        // A value that is no text has no readings.
        return scalar_body(prefix, value);
    };
    // Validate Excel's text limit and XML characters before preserving run markup.
    scalar_body(prefix, value)?;
    ensure!(
        container.children().filter(Node::is_element).all(|node| {
            node.has_tag_name((NS, if runs.is_empty() { "t" } else { "r" }))
                || node.has_tag_name((NS, "rPh"))
                || node.has_tag_name((NS, "phoneticPr"))
        }),
        "unsupported rich text content; edit it in Excel"
    );
    let mut before = String::new();
    let mut ranges = vec![];
    if runs.is_empty() {
        let text = child(container, "t").context("phonetic text has no text")?;
        before.push_str(&decode_xstring(text.text().unwrap_or("")));
        ranges.push((0..before.len(), text));
    }
    for run in &runs {
        let text = child(*run, "t").context("rich text run has no text")?;
        ensure!(
            run.children()
                .filter(|node| node.has_tag_name((NS, "t")))
                .count()
                == 1,
            "unsupported rich text run"
        );
        let start = before.len();
        before.push_str(&decode_xstring(text.text().unwrap_or("")));
        ranges.push((start..before.len(), text));
    }
    let units: Vec<std::ops::Range<usize>> =
        ranges.iter().map(|(range, _)| range.clone()).collect();
    let changes = crate::text_changes::changes(&before, after, &units);
    // The text of each run a change is in, with the parts it takes.
    let mut texts: BTreeMap<usize, (usize, String)> = BTreeMap::new();
    for change in &changes {
        let (start, end) = (change.old.start, change.old.end);
        ensure!(
            change.left.is_none(),
            "ambiguous repeated text: which part changes decides the runs and readings it keeps; edit it in Excel"
        );
        let mut touched = ranges.iter().enumerate().filter(|(_, (range, _))| {
            if start == end {
                range.start <= start && start <= range.end
            } else {
                range.start < end && start < range.end
            }
        });
        let (Some((index, (range, _))), None) = (touched.next(), touched.next()) else {
            bail!(
                "rich text edit crosses a run boundary: the text that changes is written in more than one format. Change text of one format only, or edit it in Excel"
            );
        };
        let (at, text) = texts.entry(index).or_insert((range.start, String::new()));
        text.push_str(&before[*at..start]);
        text.push_str(&after[change.new.clone()]);
        *at = end;
    }
    // Keep the original run and property XML; change only its t element.
    let raw = &source[container.range()];
    let opening_end = raw.find('>').context("invalid rich text container")? + 1;
    let closing_start = raw.rfind("</").context("invalid rich text container")?;
    let content_start = container.range().start + opening_end;
    let local =
        |node: Node<'_, '_>| node.range().start - content_start..node.range().end - content_start;
    let mut edits = vec![];
    for (index, (at, mut text)) in texts {
        let (range, node) = &ranges[index];
        text.push_str(&before[at..range.end]);
        let encoded = encode_xstring(&text)
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\r', "&#13;");
        let tag = element_tag(&source[node.range()])?;
        let (opening, _) = xml_opening(&source[node.range()])?;
        let opening = set_xml_attribute(opening, "xml:space", "preserve")?;
        edits.push((
            local(*node),
            format!(
                "{}>{encoded}</{tag}>",
                opening.trim_end_matches('>').trim_end_matches('/')
            ),
        ));
    }
    // The UTF-16 units each change replaces, and by how many more; the last
    // first, so that those before stay where the text before has them.
    let mut shifts = vec![];
    if !readings.is_empty() {
        let (mut at, mut units) = (0, 0u32);
        for change in &changes {
            let mut count = |to: usize| -> Result<u32> {
                units += u32::try_from(before[at..to].encode_utf16().count())?;
                at = to;
                Ok(units)
            };
            let changed = (count(change.old.start)?, count(change.old.end)?);
            let new = u32::try_from(after[change.new.clone()].encode_utf16().count())?;
            shifts.push((changed, i64::from(new) - i64::from(changed.1 - changed.0)));
        }
        shifts.reverse();
    }
    for reading in readings {
        let span = reading_span(reading)?;
        let mut moved = Some(span);
        for (changed, shift) in &shifts {
            if let Some(at) = moved {
                moved = moved_reading(at, *changed, *shift)?;
            }
        }
        match moved {
            Some(moved) if moved == span => {}
            Some((first, last)) => {
                let (opening, _) = xml_opening(&source[reading.range()])?;
                let opening = set_xml_attribute(opening, "sb", &first.to_string())?;
                let opening = set_xml_attribute(&opening, "eb", &last.to_string())?;
                let range = local(reading);
                edits.push((range.start..range.start + opening.len(), opening));
            }
            None => edits.push((local(reading), String::new())),
        }
    }
    let content = splice(&raw[opening_end..closing_start], edits, "text")?;
    wrap_container(container, &content)
}

/// The first and end UTF-16 units of the text a reading (`rPh`) reads.
fn reading_span(reading: Node<'_, '_>) -> Result<(u32, u32)> {
    let index = |name: &str| -> Result<u32> {
        Ok(reading
            .attribute(name)
            .with_context(|| format!("reading without {name}"))?
            .parse()?)
    };
    Ok((index("sb")?, index("eb")?))
}

/// Where a reading of the units `span` goes when the units `changed` of the
/// text are replaced by text `shift` units longer: a reading before the
/// change stays, one after it moves with its text, and one of text the
/// change touches is dropped, since what the new text reads is not known.
fn moved_reading(span: (u32, u32), changed: (u32, u32), shift: i64) -> Result<Option<(u32, u32)>> {
    let (first, last) = span;
    if last <= changed.0 {
        return Ok(Some(span));
    }
    if first >= changed.1 {
        let moved = |unit: u32| u32::try_from(i64::from(unit) + shift);
        return Ok(Some((moved(first)?, moved(last)?)));
    }
    Ok(None)
}

fn preserved_container(container: Node<'_, '_>, source: &str) -> Result<String> {
    let raw = &source[container.range()];
    let start = raw.find('>').context("invalid rich text container")? + 1;
    let end = raw.rfind("</").unwrap_or(start);
    wrap_container(container, &raw[start..end])
}

fn wrap_container(container: Node<'_, '_>, content: &str) -> Result<String> {
    let namespaces: String = container
        .namespaces()
        .filter(|ns| ns.name() != Some("xml"))
        .map(|ns| match ns.name() {
            Some(name) => format!(" xmlns:{name}=\"{}\"", xml_attr(ns.uri())),
            None => String::new(),
        })
        .collect();
    Ok(format!(
        " t=\"inlineStr\"><is xmlns=\"{NS}\"{namespaces}>{content}</is>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_strings_are_the_si_elements_by_position() {
        let parts = BTreeMap::from([(
            "xl/sharedStrings.xml".to_owned(),
            format!(
                r#"<sst xmlns="{NS}"><si><t>a</t></si><extLst/><si><r><rPr><b/></rPr><t>b</t></r></si></sst>"#
            )
            .into_bytes(),
        )]);
        let shared = SharedStrings::new(&parts);
        for (index, text) in [(1, Some("b")), (0, Some("a")), (2, None), (1, Some("b"))] {
            let (item, _) = shared.item(index).unwrap();
            assert_eq!(item.map(texts).as_deref(), text);
        }
        let sheet = format!(r#"<c xmlns="{NS}" r="A1" t="s"><v>1</v></c>"#);
        let doc = Document::parse(&sheet).unwrap();
        assert_eq!(
            run_properties(doc.root_element(), &sheet, &shared).unwrap(),
            ["<rPr><b/></rPr>"]
        );
        let none = BTreeMap::new();
        let error =
            run_properties(doc.root_element(), &sheet, &SharedStrings::new(&none)).unwrap_err();
        assert_eq!(error.to_string(), "missing shared strings");
    }
}
