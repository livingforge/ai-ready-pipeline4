//! Drawing objects moved, resized or given another placement
//! (`place_drawing`). An object's anchor is followed from the original
//! through the row and column operations in the order recorded: those before
//! a placement move it by its old placement, the placement sets its corners
//! or placement, and those after move it by the new one, as Excel moves an
//! object whose placement is changed between edits. The anchor then replaces
//! the one the other edits wrote.
use super::*;

/// Writes `placements` into the workbook at `path`, which the other edits of
/// `original` and the row and column operations `structural` wrote, and
/// returns the parts they change.
pub(super) fn apply_placements(
    original: &Workbook,
    path: &Path,
    structural: &[StructuralOperation],
    placements: &[PlaceOperation],
) -> Result<Vec<String>> {
    if placements.is_empty() {
        return Ok(vec![]);
    }
    let written = Workbook::open(path)?;
    let mut by_object: BTreeMap<&str, Vec<&PlaceOperation>> = BTreeMap::new();
    for placement in placements {
        by_object
            .entry(placement.drawing.as_str())
            .or_default()
            .push(placement);
    }
    let mut patched: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (id, operations) in by_object {
        let (part, number) = id.rsplit_once('#').context("drawing ID without its part")?;
        // A deletion after a placement takes the object where it is then.
        let sheet = &operations[0].sheet;
        let extracted = original
            .sheets
            .iter()
            .find(|s| s["name"] == sheet.as_str())
            .and_then(|s| s["drawings"].as_array())
            .and_then(|drawings| drawings.iter().find(|d| d["id"] == id))
            .with_context(|| format!("drawing {id} is missing"))?;
        let deleted = drawing_deleted(sheet, id, &extracted["anchor"], structural, placements)?;
        let source = std::str::from_utf8(
            original
                .parts
                .get(part)
                .with_context(|| format!("drawing part {part} is missing"))?,
        )?;
        let doc = xml(source.as_bytes())?;
        let anchor = top_level_anchor(&doc, number, id)?;
        let (root, _) = xml_opening(&source[doc.root_element().range()])?;
        let root_tag = element_tag(root)?;
        let mut text = format!("{root}{}</{root_tag}>", &source[anchor.range()]);
        let sheet = &operations[0].sheet;
        let own = |from: usize, to: usize| -> Vec<StructuralOperation> {
            structural[from..to]
                .iter()
                .filter(|operation| &operation.sheet == sheet)
                .cloned()
                .collect()
        };
        let mut done = 0;
        for operation in operations {
            text = move_placed_anchors(&text, &own(done, operation.preceding))?;
            done = operation.preceding;
            text = place(&text, operation)?;
        }
        text = move_placed_anchors(&text, &own(done, structural.len()))?;
        let target = match patched.get(part) {
            Some(bytes) => String::from_utf8(bytes.clone())?,
            None => std::str::from_utf8(
                written
                    .parts
                    .get(part)
                    .with_context(|| format!("drawing part {part} is missing"))?,
            )?
            .to_owned(),
        };
        let replaced = if deleted {
            remove_anchor(&target, number, id)?
        } else {
            replace_anchor(&target, &text, number, id)?
        };
        patched.insert(part.to_owned(), replaced.into_bytes());
    }
    patched.retain(|part, bytes| written.parts.get(part) != Some(bytes));
    if patched.is_empty() {
        return Ok(vec![]);
    }
    let staged = path.with_extension(format!(
        "placed.{}",
        path.extension()
            .context("workbook without an extension")?
            .to_string_lossy()
    ));
    write_archive_without(&written.raw, &staged, &patched, &BTreeSet::new())?;
    Workbook::open(&staged)?;
    fs::rename(&staged, path)?;
    Ok(patched.into_keys().collect())
}

/// The anchor of the object whose `cNvPr` id is `number`, refused for an
/// object inside a group, which moves with its group.
fn top_level_anchor<'a>(doc: &'a Document<'a>, number: &str, id: &str) -> Result<Node<'a, 'a>> {
    let properties = doc
        .descendants()
        .find(|n| n.has_tag_name((XDR, "cNvPr")) && n.attribute("id") == Some(number))
        .with_context(|| format!("drawing {id} is missing"))?;
    let anchor = properties
        .ancestors()
        .find(|n| {
            n.has_tag_name((XDR, "twoCellAnchor"))
                || n.has_tag_name((XDR, "oneCellAnchor"))
                || n.has_tag_name((XDR, "absoluteAnchor"))
        })
        .with_context(|| format!("drawing {id} has no anchor"))?;
    // The object is the element whose non-visual properties hold the ID.
    let object = properties
        .parent_element()
        .and_then(|n| n.parent_element())
        .context("drawing object")?;
    // A group is placed itself; its own element is no group holding it.
    ensure!(
        !object
            .ancestors()
            .skip(1)
            .take_while(|n| *n != anchor)
            .any(|n| n.has_tag_name((XDR, "grpSp"))),
        "drawing {id} is inside a group; place the group, which its objects move and size with"
    );
    Ok(anchor)
}

/// The drawing `text` holding one anchor, with the corners and placement of
/// `operation` set.
fn place(text: &str, operation: &PlaceOperation) -> Result<String> {
    let doc = xml(text.as_bytes())?;
    let anchor = doc.root_element().first_element_child().context("anchor")?;
    let prefix = element_tag(&text[anchor.range()])?
        .rsplit_once(':')
        .map(|(prefix, _)| format!("{prefix}:"))
        .unwrap_or_default();
    let two_cell = anchor.has_tag_name((XDR, "twoCellAnchor"));
    if let Some((width, height)) = operation.size {
        return sized(text, anchor, &prefix, operation, (emu(width), emu(height)));
    }
    let mut edits = vec![];
    if let Some(placement) = &operation.placement {
        ensure!(
            two_cell,
            "drawing {} is anchored to one cell or to the sheet; Excel sets the placement of a two-cell anchor",
            operation.drawing
        );
        // Excel leaves out the placement that moves and sizes with the cells.
        let opening = opening_range(text, anchor)?;
        let tag = if placement == "twoCell" {
            remove_xml_attribute(&text[opening.clone()], "editAs")?
        } else {
            set_xml_attribute(&text[opening.clone()], "editAs", placement)?
        };
        edits.push((opening, tag));
    }
    if let (Some(from), Some(to)) = (operation.from, operation.to) {
        ensure!(
            two_cell,
            "drawing {} is anchored to one cell or to the sheet; place a two-cell anchor by its corners",
            operation.drawing
        );
        let offsets = operation.offsets.unwrap_or_default();
        for (corner, (name, (column, row))) in [("from", from), ("to", to)].into_iter().enumerate()
        {
            let (column_offset, row_offset) = offsets[corner];
            let marker = anchor
                .children()
                .find(|n| n.has_tag_name((XDR, name)))
                .with_context(|| format!("anchor without {name}"))?;
            edits.push((
                marker.range(),
                format!(
                    "<{prefix}{name}><{prefix}col>{}</{prefix}col><{prefix}colOff>{column_offset}</{prefix}colOff><{prefix}row>{}</{prefix}row><{prefix}rowOff>{row_offset}</{prefix}rowOff></{prefix}{name}>",
                    column - 1,
                    row - 1
                ),
            ));
        }
    }
    splice(text, edits, "placement")
}

/// The drawing `text` holding the one anchor `anchor`, anchored at its top
/// left cell (the one `operation` gives, else where it is) with the width
/// and height `size` (EMU), which it keeps: the object's own extent, where
/// it states one, is that size too.
fn sized(
    text: &str,
    anchor: Node<'_, '_>,
    prefix: &str,
    operation: &PlaceOperation,
    (width, height): (u64, u64),
) -> Result<String> {
    ensure!(
        !anchor.has_tag_name((XDR, "absoluteAnchor")),
        "drawing {} is anchored to the sheet, not to a cell; size it in Excel",
        operation.drawing
    );
    let from = match operation.from {
        Some((column, row)) => {
            let [(column_offset, row_offset), _] = operation.offsets.unwrap_or_default();
            format!(
                "<{prefix}from><{prefix}col>{}</{prefix}col><{prefix}colOff>{column_offset}</{prefix}colOff><{prefix}row>{}</{prefix}row><{prefix}rowOff>{row_offset}</{prefix}rowOff></{prefix}from>",
                column - 1,
                row - 1
            )
        }
        None => {
            let marker = anchor
                .children()
                .find(|n| n.has_tag_name((XDR, "from")))
                .context("anchor without from")?;
            text[marker.range()].to_owned()
        }
    };
    let opening = opening_range(text, anchor)?;
    let tag = remove_xml_attribute(&text[opening.clone()], "editAs")?;
    let old_name = element_tag(&text[anchor.range()])?.to_owned();
    let name = format!("{prefix}oneCellAnchor");
    let tag = tag.replacen(&format!("<{old_name}"), &format!("<{name}"), 1);
    // The object and what follows it; its own extent takes the size when
    // the anchor takes the place of the one the other edits wrote.
    let rest: String = anchor
        .children()
        .filter(|child| {
            child.is_element()
                && !(child.tag_name().namespace() == Some(XDR)
                    && ["from", "to", "ext"].contains(&child.tag_name().name()))
        })
        .map(|child| &text[child.range()])
        .collect();
    let (start, end) = (anchor.range().start, anchor.range().end);
    Ok(format!(
        "{}{tag}{from}<{prefix}ext cx=\"{width}\" cy=\"{height}\"/>{rest}</{name}>{}",
        &text[..start],
        &text[end..]
    ))
}

/// `raw`, the object `object` of an anchor as written, with the extent it
/// states of itself (not of an object a group holds) the width and height
/// given, as text.
fn with_extent(raw: &str, object: Node<'_, '_>, size: (&str, &str)) -> Result<String> {
    let extent = object
        .descendants()
        .find(|n| n.has_tag_name((DRAWING, "xfrm")))
        .filter(|xfrm| xfrm.ancestors().nth(2) == Some(object))
        .and_then(|xfrm| xfrm.children().find(|n| n.has_tag_name((DRAWING, "ext"))));
    let Some(extent) = extent else {
        return Ok(raw.to_owned());
    };
    let at = extent.range().start - object.range().start..extent.range().end - object.range().start;
    let edited = set_xml_attribute(
        &set_xml_attribute(&raw[at.clone()], "cx", size.0)?,
        "cy",
        size.1,
    )?;
    Ok(format!("{}{edited}{}", &raw[..at.start], &raw[at.end..]))
}

/// The drawing `target` without the anchor of object `number`.
fn remove_anchor(target: &str, number: &str, id: &str) -> Result<String> {
    let doc = xml(target.as_bytes())?;
    let anchor = top_level_anchor(&doc, number, id)?;
    splice(target, vec![(anchor.range(), String::new())], "anchor")
}

/// The drawing `target` with the anchor of object `number` taking the
/// placement and corners of the one anchor `placed` holds.
fn replace_anchor(target: &str, placed: &str, number: &str, id: &str) -> Result<String> {
    let doc = xml(target.as_bytes())?;
    let anchor = top_level_anchor(&doc, number, id)?;
    let placed_doc = xml(placed.as_bytes())?;
    let new = placed_doc
        .root_element()
        .first_element_child()
        .context("anchor")?;
    // An anchor sized by its width and height is of another kind: it takes
    // the place of the target's, with the object the other edits wrote.
    if new.tag_name().name() != anchor.tag_name().name() {
        let markers = |node: Node<'_, '_>| {
            node.tag_name().namespace() == Some(XDR)
                && ["from", "to", "ext", "pos"].contains(&node.tag_name().name())
        };
        let opening = &placed[opening_range(placed, new)?];
        let placed_markers: String = new
            .children()
            .filter(|n| n.is_element() && markers(*n))
            .map(|n| &placed[n.range()])
            .collect();
        let size = new
            .children()
            .find(|n| n.has_tag_name((XDR, "ext")))
            .and_then(|ext| Some((ext.attribute("cx")?, ext.attribute("cy")?)));
        let mut kept = String::new();
        for object in anchor.children().filter(|n| n.is_element() && !markers(*n)) {
            let raw = &target[object.range()];
            match size {
                Some(size) => kept.push_str(&with_extent(raw, object, size)?),
                None => kept.push_str(raw),
            }
        }
        let name = element_tag(&placed[new.range()])?;
        return splice(
            target,
            vec![(
                anchor.range(),
                format!("{opening}{placed_markers}{kept}</{name}>"),
            )],
            "anchor",
        );
    }
    let mut edits = vec![];
    let opening = opening_range(target, anchor)?;
    let mut tag = target[opening.clone()].to_owned();
    tag = match new.attribute("editAs") {
        Some(placement) => set_xml_attribute(&tag, "editAs", placement)?,
        None => remove_xml_attribute(&tag, "editAs")?,
    };
    edits.push((opening, tag));
    for name in ["from", "to", "ext"] {
        let (Some(old), Some(marker)) = (
            anchor.children().find(|n| n.has_tag_name((XDR, name))),
            new.children().find(|n| n.has_tag_name((XDR, name))),
        ) else {
            continue;
        };
        edits.push((old.range(), placed[marker.range()].to_owned()));
    }
    splice(target, edits, "anchor")
}
