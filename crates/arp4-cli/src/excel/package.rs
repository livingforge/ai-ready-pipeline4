use super::*;
use foldhash::HashMap;

/// The pattern of ` name="value"` (or single-quoted) in an opening tag, with the
/// value in group 1 or 2. Relocation edits attributes of every moved cell, row,
/// formula and range, so each name is compiled once and kept for the run: a
/// clone of a pattern builds a matching cache of its own on its first match.
pub(super) fn attribute_pattern(name: &str) -> Result<&'static regex::Regex> {
    static PATTERNS: std::sync::LazyLock<
        std::sync::Mutex<BTreeMap<String, &'static regex::Regex>>,
    > = std::sync::LazyLock::new(Default::default);
    let mut patterns = PATTERNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(pattern) = patterns.get(name) {
        return Ok(pattern);
    }
    let pattern: &'static regex::Regex = Box::leak(Box::new(regex::Regex::new(&format!(
        r#"\s+{}\s*=\s*(?:"([^"]*)"|'([^']*)')"#,
        regex::escape(name)
    ))?));
    patterns.insert(name.to_owned(), pattern);
    Ok(pattern)
}

/// The raw value of attribute `name` in an opening tag.
pub(super) fn xml_attribute_value<'a>(opening: &'a str, name: &str) -> Result<Option<&'a str>> {
    Ok(attribute_pattern(name)?
        .captures(opening)
        .and_then(|captures| captures.get(1).or_else(|| captures.get(2)))
        .map(|value| value.as_str()))
}

pub(super) fn replace_xml_attribute(opening: &str, name: &str, value: &str) -> Result<String> {
    let re = attribute_pattern(name)?;
    ensure!(re.is_match(opening), "missing XML attribute: {name}");
    // NoExpand: a value such as `$B$4` holds `$`, which would read as a group reference.
    let replacement = format!(" {name}=\"{value}\"");
    Ok(re
        .replace(opening, regex::NoExpand(&replacement))
        .into_owned())
}

/// Sets an attribute of an opening or empty-element tag, adding it when absent.
pub(super) fn set_xml_attribute(opening: &str, name: &str, value: &str) -> Result<String> {
    if let Ok(replaced) = replace_xml_attribute(opening, name, value) {
        return Ok(replaced);
    }
    let end = opening
        .strip_suffix("/>")
        .or_else(|| opening.strip_suffix('>'))
        .context("invalid XML element")?
        .trim_end()
        .len();
    Ok(format!(
        "{} {name}=\"{value}\"{}",
        &opening[..end],
        opening[end..].trim_start()
    ))
}

pub(super) fn remove_xml_attribute(opening: &str, name: &str) -> Result<String> {
    Ok(attribute_pattern(name)?.replace(opening, "").into_owned())
}

/// The length of the opening tag `raw` starts with. The value of an attribute
/// may hold a `>`: a sheet name, a prompt or a pattern does.
pub(super) fn opening_length(raw: &str) -> Result<usize> {
    let mut quote = None;
    for (at, byte) in raw.bytes().enumerate() {
        match (quote, byte) {
            (None, b'>') => return Ok(at + 1),
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), _) if open == byte => quote = None,
            _ => {}
        }
    }
    bail!("invalid XML element")
}

pub(super) fn xml_opening(raw: &str) -> Result<(&str, &str)> {
    Ok(raw.split_at(opening_length(raw)?))
}

/// `value` as an attribute holds it: line breaks and tabs by their numbers,
/// which a reader takes for spaces when they stand as they are.
pub(crate) fn xml_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
        .replace('\t', "&#9;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
}

pub(super) fn relationships_part(part: &str) -> Result<String> {
    let (directory, file) = part.rsplit_once('/').context("part has no directory")?;
    Ok(format!("{directory}/_rels/{file}.rels"))
}

pub(super) fn normalized_part(path: &str) -> Result<String> {
    let mut segments = vec![];
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => ensure!(segments.pop().is_some(), "relationship escapes package"),
            value => segments.push(value),
        }
    }
    ensure!(!segments.is_empty(), "empty package part");
    Ok(segments.join("/"))
}

pub(crate) fn relationship_target(base_part: &str, target: &str) -> Result<String> {
    if target.starts_with('/') {
        return normalized_part(target.trim_start_matches('/'));
    }
    let directory = base_part
        .rsplit_once('/')
        .map_or("", |(directory, _)| directory);
    normalized_part(&format!("{directory}/{target}"))
}

pub(super) fn relative_target(base_part: &str, target_part: &str) -> Result<String> {
    let base = base_part
        .rsplit_once('/')
        .map_or_else(Vec::new, |(directory, _)| directory.split('/').collect());
    let target: Vec<_> = target_part.split('/').collect();
    let common = base
        .iter()
        .zip(&target)
        .take_while(|(left, right)| left == right)
        .count();
    let mut parts = vec![];
    parts.extend(std::iter::repeat_n("..", base.len() - common));
    parts.extend(target.iter().skip(common).copied());
    ensure!(!parts.is_empty(), "empty relationship target");
    Ok(parts.join("/"))
}

/// The type and target of the relationship `id` of a relationships part. It
/// parses the part: many are looked up in [`Relationships`].
pub(super) fn relationship(rels: &str, id: &str) -> Result<Option<(String, String)>> {
    let doc = xml(rels.as_bytes())?;
    Ok(Relationships::new(&doc)
        .get(id)?
        .map(|(kind, target)| (kind.to_owned(), target.to_owned())))
}

/// The relationships of a parsed relationships part by their IDs, for a part
/// with an entry per link or picture of its sheet.
pub(super) struct Relationships<'a, 'input>(HashMap<&'a str, Node<'a, 'input>>);

impl<'a, 'input> Relationships<'a, 'input> {
    pub(super) fn new(doc: &'a Document<'input>) -> Self {
        let mut nodes = HashMap::default();
        for node in doc
            .root_element()
            .children()
            .filter(|node| node.has_tag_name((PKG_REL, "Relationship")))
        {
            if let Some(id) = node.attribute("Id") {
                // The first of those with one ID is the one it names.
                nodes.entry(id).or_insert(node);
            }
        }
        Self(nodes)
    }

    /// The type and target of the relationship `id`.
    pub(super) fn get(&self, id: &str) -> Result<Option<(&'a str, &'a str)>> {
        let Some(node) = self.0.get(id) else {
            return Ok(None);
        };
        Ok(Some((
            node.attribute("Type")
                .context("relationship type missing")?,
            node.attribute("Target")
                .context("relationship target missing")?,
        )))
    }
}

pub(super) fn relationship_id(rels: Option<&str>) -> Result<String> {
    let Some(rels) = rels else {
        return Ok("rId1".to_owned());
    };
    let used = relationship_ids(rels)?;
    for number in 1..u32::MAX {
        let candidate = format!("rId{number}");
        if !used.contains(&candidate) {
            return Ok(candidate);
        }
    }
    bail!("relationship ID space exhausted")
}

/// The IDs of the relationships of a relationships part.
pub(super) fn relationship_ids(rels: &str) -> Result<BTreeSet<String>> {
    let doc = xml(rels.as_bytes())?;
    let mut used = BTreeSet::new();
    for node in doc
        .root_element()
        .children()
        .filter(|node| node.has_tag_name((PKG_REL, "Relationship")))
    {
        let id = node.attribute("Id").context("relationship ID missing")?;
        used.insert(id.to_owned());
    }
    Ok(used)
}

pub(super) fn append_relationship(
    rels: Option<&str>,
    id: &str,
    kind: &str,
    target: &str,
) -> Result<String> {
    let mut output = rels
        .map(str::to_owned)
        .unwrap_or_else(|| format!(r#"<Relationships xmlns="{PKG_REL}"></Relationships>"#));
    let doc = xml(output.as_bytes())?;
    ensure!(
        relationship(&output, id)?.is_none(),
        "duplicate relationship ID"
    );
    ensure!(
        doc.root_element().has_tag_name((PKG_REL, "Relationships")),
        "invalid relationships part"
    );
    let element = format!(
        r#"<Relationship Id="{}" Type="{}" Target="{}"/>"#,
        xml_attr(id),
        xml_attr(kind),
        xml_attr(target)
    );
    let end = output
        .rfind("</")
        .context("relationships root has no closing tag")?;
    output.insert_str(end, &element);
    Ok(output)
}

pub(super) fn insert_before_root_children(
    original: &str,
    child_xml: &str,
    boundaries: &[(&str, &str)],
) -> Result<String> {
    let doc = xml(original.as_bytes())?;
    let root = doc.root_element();
    let end = root
        .children()
        .filter(Node::is_element)
        .find(|node| {
            boundaries
                .iter()
                .any(|(namespace, name)| node.has_tag_name((*namespace, *name)))
        })
        .map_or_else(
            || original.rfind("</").context("XML root has no closing tag"),
            |node| Ok(node.range().start),
        )?;
    let mut output = original.to_owned();
    output.insert_str(end, child_xml);
    Ok(output)
}

pub(super) fn append_xml_child(original: &str, child_xml: &str) -> Result<String> {
    insert_before_root_children(original, child_xml, &[])
}

pub(crate) fn write_archive(
    raw: &[u8],
    destination: &Path,
    patched: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    write_archive_without(raw, destination, patched, &BTreeSet::new())
}

/// Writes the original bytes to a new file, so an unedited export keeps the
/// source hash.
pub(crate) fn write_unchanged(raw: &[u8], destination: &Path) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    file.write_all(raw)?;
    file.sync_all()?;
    Ok(())
}

/// The package bytes with `patched` parts replaced, for a writer that edits
/// the result again before anything is written.
pub(crate) fn archive_bytes(raw: &[u8], patched: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    if patched.is_empty() {
        return Ok(raw.to_vec());
    }
    let mut source = crate::document_source::office_archive(raw)?;
    let output = copy_archive(&mut source, Cursor::new(vec![]), patched, &BTreeSet::new())?;
    Ok(output.into_inner())
}

/// Copies the entries of `source` into `writer`, with `patched` parts
/// replaced or added and `removed` parts left out.
fn copy_archive<R: Read + std::io::Seek, W: Write + std::io::Seek>(
    source: &mut ZipArchive<R>,
    writer: W,
    patched: &BTreeMap<String, Vec<u8>>,
    removed: &BTreeSet<String>,
) -> Result<W> {
    let mut output = ZipWriter::new(writer);
    output.set_raw_comment(source.comment().to_vec().into())?;
    let mut copied = BTreeSet::new();
    for i in 0..source.len() {
        let entry = source.by_index(i)?;
        let name = entry.name()?.into_owned();
        copied.insert(name.clone());
        if removed.contains(name.as_str()) {
            continue;
        }
        if let Some(bytes) = patched.get(name.as_str()) {
            let mut options = SimpleFileOptions::default().compression_method(entry.compression());
            if let Some(time) = entry.last_modified() {
                options = options.last_modified_time(time)
            }
            if let Some(mode) = entry.unix_mode() {
                options = options.unix_permissions(mode)
            }
            output.start_file(name, options)?;
            output.write_all(bytes)?;
        } else {
            output.raw_copy_file(entry)?;
        }
    }
    for (name, bytes) in patched {
        if copied.contains(name) {
            continue;
        }
        output.start_file(name, SimpleFileOptions::default())?;
        output.write_all(bytes)?;
    }
    Ok(output.finish()?)
}

/// Writes the package with `patched` parts replaced or added and `removed`
/// parts left out; all other entries are copied unchanged.
pub(crate) fn write_archive_without(
    raw: &[u8],
    destination: &Path,
    patched: &BTreeMap<String, Vec<u8>>,
    removed: &BTreeSet<String>,
) -> Result<()> {
    // Rebuilding the archive rewrites ZIP headers (the zip crate adds S_IFREG
    // to external attributes) even when every part is copied as-is.
    if patched.is_empty() && removed.is_empty() {
        return write_unchanged(raw, destination);
    }
    let mut source = crate::document_source::office_archive(raw)?;
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    copy_archive(&mut source, file, patched, removed)?.sync_all()?;
    // Every untouched member, including print settings, ActiveX binaries,
    // charts and media, must survive the package rewrite unchanged.
    let mut written = ZipArchive::new(fs::File::open(destination)?)?;
    for index in 0..source.len() {
        let original = source.by_index(index)?;
        let name = original.name()?;
        let name = name.as_ref();
        if patched.contains_key(name) || removed.contains(name) {
            continue;
        }
        let copy = written.by_name(name)?;
        ensure!(
            original.crc32() == copy.crc32()
                && original.size() == copy.size()
                && original.compressed_size() == copy.compressed_size()
                && original.compression() == copy.compression(),
            "unchanged Office part was not preserved: {name}"
        );
    }
    Ok(())
}

/// Gives the rows and cells of every worksheet of `parts` written without an
/// address theirs: a cell follows the one before it in its row, and a row the
/// one before it, unless an address of its cells tells which it is. The
/// attribute is optional and some programs leave it out, while cells are
/// found by it when they are read and written. The original is not changed; a
/// part an edit writes has them.
pub(super) fn address_cells(parts: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
    for (name, bytes) in parts.iter_mut() {
        if !name.ends_with(".xml") {
            continue;
        }
        if let Ok(text) = std::str::from_utf8(bytes)
            && let Some(addressed) = addressed(text).with_context(|| name.clone())?
        {
            *bytes = addressed.into_bytes();
        }
    }
    Ok(())
}

/// `text`, a worksheet, with the addresses its rows and cells lack; none when
/// they lack none, or when it is no worksheet or not read here to its end: a
/// part that is no XML is reported where it is read.
fn addressed(text: &str) -> Result<Option<String>> {
    const DATA: &str = "sheetData";
    let (Some(start), Some(end)) = (text.find(DATA), text.rfind(DATA)) else {
        return Ok(None);
    };
    let mut edits = vec![];
    let (mut row, mut column) = (0u32, 0u32);
    // Where the row read last and its cells lack an address, with the column
    // of the cells: which row it is may be told by a cell further on.
    let mut lacking: Vec<(usize, Option<String>)> = vec![];
    let mut told = true;
    let mut give = |lacking: &mut Vec<(usize, Option<String>)>, row: u32| {
        for (at, column) in lacking.drain(..) {
            let column = column.unwrap_or_default();
            edits.push((at..at, format!(" r=\"{column}{row}\"")));
        }
    };
    let mut at = start;
    while let Some(open) = text[at..end].find('<') {
        let tag = &text[at + open..end];
        let skipped = [("<!--", "-->"), ("<![CDATA[", "]]>")]
            .into_iter()
            .find(|(begins, _)| tag.starts_with(begins));
        if let Some((_, ends)) = skipped {
            let Some(length) = tag.find(ends) else {
                return Ok(None);
            };
            at += open + length + ends.len();
            continue;
        }
        let name = tag[1..]
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
            .map_or(tag, |length| &tag[..length + 1]);
        at += open + name.len().max(1);
        let local = name[1..].rsplit(':').next().unwrap_or_default();
        if !matches!(local, "row" | "c") {
            continue;
        }
        let address = plain_attribute(&tag[name.len()..], "r");
        if local == "row" {
            give(&mut lacking, row);
            column = 0;
            told = address.is_some();
            row = match address.map(|r| r.trim().parse()) {
                Some(Ok(number)) => number,
                Some(Err(_)) => return Ok(None),
                None => row.saturating_add(1),
            };
            if !told {
                lacking.push((at, None));
            }
        } else if let Some(address) = address {
            let Ok(place) = coordinate(address) else {
                return Ok(None);
            };
            column = place.0;
            if !std::mem::replace(&mut told, true) {
                row = place.1;
            }
        } else {
            column += 1;
            lacking.push((at, Some(column_name(column)?)));
        }
    }
    give(&mut lacking, row);
    if edits.is_empty() {
        return Ok(None);
    }
    splice(text, edits, "worksheet address").map(Some)
}

/// The value of the attribute `name` among those `tag` starts with, up to
/// the end of its tag.
fn plain_attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        rest = rest.trim_ascii_start();
        if rest.starts_with(['/', '>']) {
            return None;
        }
        let (written, value) = rest.split_once('=')?;
        let value = value.trim_ascii_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, after) = value[1..].split_once(quote)?;
        if written.trim_ascii_end() == name {
            return Some(value);
        }
        rest = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_cells_without_addresses_follow_the_ones_before_them() {
        let sheet = |rows: &str| format!("<worksheet><sheetData>{rows}</sheetData></worksheet>");
        let given = addressed(&sheet(
            r#"<row spans="1:3"><c t="inlineStr"><is><t>a</t></is></c><!-- <c> --><c/><x:c r='E1'/><c s="1"/></row><row r="4" ht="3"><c/></row><row/>"#,
        ))
        .unwrap()
        .unwrap();
        assert_eq!(
            given,
            sheet(
                r#"<row r="1" spans="1:3"><c r="A1" t="inlineStr"><is><t>a</t></is></c><!-- <c> --><c r="B1"/><x:c r='E1'/><c r="F1" s="1"/></row><row r="4" ht="3"><c r="A4"/></row><row r="5"/>"#
            )
        );
        assert_eq!(addressed(&given).unwrap(), None);
        // The cells of a row without a number tell which it is.
        let given = addressed(&sheet(
            r#"<row><c r="A1"/></row><row><c/><c r="C3"/><c/></row><row><c/></row>"#,
        ))
        .unwrap()
        .unwrap();
        assert_eq!(
            given,
            sheet(
                r#"<row r="1"><c r="A1"/></row><row r="3"><c r="A3"/><c r="C3"/><c r="D3"/></row><row r="4"><c r="A4"/></row>"#
            )
        );
        // A cell past the last column has no address.
        assert!(addressed(&sheet(r#"<row><c r="XFD1"/><c/></row>"#)).is_err());
    }

    #[test]
    fn relationships_are_found_by_id_the_first_of_those_with_one() {
        let rels = format!(
            r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="t" Target="a"/><Relationship Id="rId1" Type="t" Target="b"/><Relationship Id="rId2" Type="t"/><Relationship Type="t" Target="c"/></Relationships>"#
        );
        let doc = xml(rels.as_bytes()).unwrap();
        let found = Relationships::new(&doc);
        assert_eq!(found.get("rId1").unwrap(), Some(("t", "a")));
        assert_eq!(found.get("rId3").unwrap(), None);
        // One without its target fails only when it is looked up.
        let error = found.get("rId2").unwrap_err();
        assert_eq!(error.to_string(), "relationship target missing");
        assert_eq!(
            relationship(&rels, "rId1").unwrap(),
            Some(("t".to_owned(), "a".to_owned()))
        );
    }

    #[test]
    fn attribute_edits_keep_dollar_signs_literal() {
        // Twice, so the second call runs on the cached pattern.
        for _ in 0..2 {
            assert_eq!(
                replace_xml_attribute(r#"<c r='A1' t="n">"#, "r", "$B$4").unwrap(),
                r#"<c r="$B$4" t="n">"#
            );
            assert_eq!(
                replace_xml_attribute(r#"<mergeCell ref='A1:B2'/>"#, "ref", "$B$4").unwrap(),
                r#"<mergeCell ref="$B$4"/>"#
            );
            assert!(replace_xml_attribute("<c>", "r", "A1").is_err());
            assert_eq!(
                remove_xml_attribute(r#"<c r="A1" t="s" st="x">"#, "t").unwrap(),
                r#"<c r="A1" st="x">"#
            );
            assert_eq!(
                xml_attribute_value(r#"<row r="3" s='7' customFormat="1">"#, "s").unwrap(),
                Some("7")
            );
            assert_eq!(xml_attribute_value(r#"<row r="3">"#, "s").unwrap(), None);
        }
    }
}
