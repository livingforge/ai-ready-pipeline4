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
        // Between the two stand the prefixes declared on what the anchor is
        // in, as `mc:Choice` declares the one it requires.
        let between: String = anchor
            .namespaces()
            .filter_map(|namespace| Some((namespace.name()?, namespace.uri())))
            .filter(|(prefix, _)| {
                *prefix != "xml"
                    && doc
                        .root_element()
                        .lookup_namespace_uri(Some(*prefix))
                        .is_none()
            })
            .map(|(prefix, uri)| format!(r#" xmlns:{prefix}="{}""#, xml_attr(uri)))
            .collect();
        let mut text = format!(
            "{}{between}>{}</{root_tag}>",
            &root[..root.len() - 1],
            &source[anchor.range()]
        );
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
    if !two_cell {
        // Excel keeps every object by two corners, one it is to move without
        // sizing or to leave in place too: one given its corners is kept so.
        let one_cell = anchor.has_tag_name((XDR, "oneCellAnchor"));
        let own = if one_cell { "oneCell" } else { "absolute" };
        let placement = operation.placement.as_deref();
        let (Some(from), Some(to)) = (operation.from, operation.to) else {
            ensure!(
                placement == Some(own),
                "drawing {} is held by {}, so it can only be --placement {own}; to give it another placement, give the cells of its corners with it: --from and --to",
                operation.drawing,
                if one_cell {
                    "its top left cell and its size"
                } else {
                    "its place on the sheet and its size"
                }
            );
            return Ok(text.to_owned());
        };
        let offsets = operation.offsets.unwrap_or_default();
        let markers = [("from", from, offsets[0]), ("to", to, offsets[1])]
            .map(|(name, cell, offset)| marker(&prefix, name, cell, offset))
            .concat();
        let edit_as = Some(placement.unwrap_or(own)).filter(|placement| *placement != "twoCell");
        return anchored(text, anchor, &prefix, "twoCellAnchor", edit_as, &markers);
    }
    let mut edits = vec![];
    if let Some(placement) = &operation.placement {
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
        let offsets = operation.offsets.unwrap_or_default();
        for (name, cell, offset) in [("from", from, offsets[0]), ("to", to, offsets[1])] {
            let held = anchor
                .children()
                .find(|n| n.has_tag_name((XDR, name)))
                .with_context(|| format!("anchor without {name}"))?;
            edits.push((held.range(), marker(&prefix, name, cell, offset)));
        }
    }
    splice(text, edits, "placement")
}

/// The marker `name` of an anchor at `cell` (its column and row), `offset`
/// into it across and down.
fn marker(
    prefix: &str,
    name: &str,
    (column, row): (u32, u32),
    (column_offset, row_offset): (u64, u64),
) -> String {
    format!(
        "<{prefix}{name}><{prefix}col>{}</{prefix}col><{prefix}colOff>{column_offset}</{prefix}colOff><{prefix}row>{}</{prefix}row><{prefix}rowOff>{row_offset}</{prefix}rowOff></{prefix}{name}>",
        column - 1,
        row - 1
    )
}

/// The drawing `text` with its anchor `anchor` made one of the `kind`, held
/// by `markers` and moved as `edit_as`, around the same object.
fn anchored(
    text: &str,
    anchor: Node<'_, '_>,
    prefix: &str,
    kind: &str,
    edit_as: Option<&str>,
    markers: &str,
) -> Result<String> {
    let opening = &text[opening_range(text, anchor)?];
    let tag = match edit_as {
        Some(placement) => set_xml_attribute(opening, "editAs", placement)?,
        None => remove_xml_attribute(opening, "editAs")?,
    };
    let old_name = element_tag(&text[anchor.range()])?;
    let name = format!("{prefix}{kind}");
    let tag = tag.replacen(&format!("<{old_name}"), &format!("<{name}"), 1);
    // The object and what follows it.
    let rest: String = anchor
        .children()
        .filter(|child| {
            child.is_element()
                && !(child.tag_name().namespace() == Some(XDR)
                    && ["from", "to", "ext", "pos"].contains(&child.tag_name().name()))
        })
        .map(|child| &text[child.range()])
        .collect();
    let anchor = anchor.range();
    Ok(format!(
        "{}{tag}{markers}{rest}</{name}>{}",
        &text[..anchor.start],
        &text[anchor.end..]
    ))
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
        "drawing {} is held by its place on the sheet, not by a cell; place it by the cells of its corners, --from and --to",
        operation.drawing
    );
    let from = match operation.from {
        Some(cell) => {
            let [offset, _] = operation.offsets.unwrap_or_default();
            marker(prefix, "from", cell, offset)
        }
        None => {
            let marker = anchor
                .children()
                .find(|n| n.has_tag_name((XDR, "from")))
                .context("anchor without from")?;
            text[marker.range()].to_owned()
        }
    };
    // The object's own extent takes the size when the anchor takes the place
    // of the one the other edits wrote.
    let markers = format!("{from}<{prefix}ext cx=\"{width}\" cy=\"{height}\"/>");
    anchored(text, anchor, prefix, "oneCellAnchor", None, &markers)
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
    let markers = |node: Node<'_, '_>| {
        node.tag_name().namespace() == Some(XDR)
            && ["from", "to", "ext", "pos"].contains(&node.tag_name().name())
    };
    // The size of an anchor sized by its width and height, which the
    // object's own extent takes too.
    let size = new
        .children()
        .find(|n| n.has_tag_name((XDR, "ext")))
        .and_then(|ext| Some((ext.attribute("cx")?, ext.attribute("cy")?)));
    // An anchor sized by its width and height, or given corners it had not,
    // is of another kind: it takes the place of the target's, with the
    // object the other edits wrote.
    if new.tag_name().name() != anchor.tag_name().name() {
        let opening = &placed[opening_range(placed, new)?];
        let placed_markers: String = new
            .children()
            .filter(|n| n.is_element() && markers(*n))
            .map(|n| &placed[n.range()])
            .collect();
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
    if let Some(size) = size {
        for object in anchor.children().filter(|n| n.is_element() && !markers(*n)) {
            let raw = &target[object.range()];
            let sized = with_extent(raw, object, size)?;
            if sized != raw {
                edits.push((object.range(), sized));
            }
        }
    }
    splice(target, edits, "anchor")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_workbook::Package;

    const PART: &str = "xl/drawings/drawing1.xml";
    const ID: &str = "xl/drawings/drawing1.xml#2";

    fn refusal<T>(result: Result<T>) -> String {
        match result {
            Ok(_) => panic!("accepted"),
            Err(error) => format!("{error:#}"),
        }
    }

    /// The marker `name` (`from`, `to`) at [column, column offset, row, row
    /// offset].
    fn marker(name: &str, [column, column_offset, row, row_offset]: [u64; 4]) -> String {
        format!(
            "<xdr:{name}><xdr:col>{column}</xdr:col><xdr:colOff>{column_offset}</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>{row_offset}</xdr:rowOff></xdr:{name}>"
        )
    }

    /// A shape `id` stating its own extent.
    fn shape(id: u32) -> String {
        format!(
            r#"<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="Shape {id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x="10" y="20"/><a:ext cx="100" cy="200"/></a:xfrm></xdr:spPr></xdr:sp>"#
        )
    }

    fn two_cell(edit_as: &str, object: &str, from: [u64; 4], to: [u64; 4]) -> String {
        let edit_as = if edit_as.is_empty() {
            String::new()
        } else {
            format!(r#" editAs="{edit_as}""#)
        };
        format!(
            "<xdr:twoCellAnchor{edit_as}>{}{}{object}<xdr:clientData/></xdr:twoCellAnchor>",
            marker("from", from),
            marker("to", to)
        )
    }

    fn one_cell(object: &str, from: [u64; 4]) -> String {
        format!(
            r#"<xdr:oneCellAnchor>{}<xdr:ext cx="5" cy="6"/>{object}<xdr:clientData/></xdr:oneCellAnchor>"#,
            marker("from", from)
        )
    }

    fn drawing(body: &str) -> String {
        format!(
            r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DRAWING}" xmlns:r="{REL}">{body}</xdr:wsDr>"#
        )
    }

    /// A group `id` of a shape `id + 1`, stating no extent of its own.
    fn group(id: u32) -> String {
        format!(
            r#"<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="{id}" name="Group {id}"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr/>{}</xdr:grpSp>"#,
            shape(id + 1)
        )
    }

    fn placement() -> PlaceOperation {
        PlaceOperation {
            id: "place".into(),
            sheet: "S".into(),
            drawing: ID.into(),
            from: None,
            to: None,
            offsets: None,
            placement: None,
            size: None,
            preceding: 0,
        }
    }

    /// An anchor as read back: its kind, placement, markers ([column,
    /// column offset, row, row offset]) and extent, and the members after
    /// the markers.
    #[derive(Debug, PartialEq)]
    struct Anchor {
        kind: String,
        edit_as: Option<String>,
        from: Option<[u64; 4]>,
        to: Option<[u64; 4]>,
        ext: Option<[u64; 2]>,
        members: Vec<String>,
    }

    fn anchor(drawing: &str, number: &str) -> Anchor {
        let doc = xml(drawing.as_bytes()).unwrap();
        let anchor = doc
            .descendants()
            .find(|n| n.has_tag_name((XDR, "cNvPr")) && n.attribute("id") == Some(number))
            .unwrap_or_else(|| panic!("no object {number}"))
            .ancestors()
            .find(|n| n.tag_name().name().ends_with("Anchor"))
            .unwrap();
        let point = |name: &str| {
            let marker = child_ns(anchor, XDR, name)?;
            Some(["col", "colOff", "row", "rowOff"].map(|part| {
                child_ns(marker, XDR, part)
                    .and_then(|n| n.text())
                    .unwrap()
                    .parse()
                    .unwrap()
            }))
        };
        Anchor {
            kind: anchor.tag_name().name().to_owned(),
            edit_as: anchor.attribute("editAs").map(str::to_owned),
            from: point("from"),
            to: point("to"),
            ext: child_ns(anchor, XDR, "ext")
                .map(|ext| ["cx", "cy"].map(|name| ext.attribute(name).unwrap().parse().unwrap())),
            members: anchor
                .children()
                .filter(Node::is_element)
                .map(|n| n.tag_name().name().to_owned())
                .collect(),
        }
    }

    fn ids(drawing: &str) -> Vec<String> {
        let doc = xml(drawing.as_bytes()).unwrap();
        doc.descendants()
            .filter(|n| n.has_tag_name((XDR, "cNvPr")))
            .map(|n| n.attribute("id").unwrap().to_owned())
            .collect()
    }

    #[test]
    fn an_object_is_placed_by_its_own_anchor_not_inside_a_group() {
        let (from, to) = ([1, 0, 1, 0], [3, 0, 4, 0]);
        let text = drawing(
            &[
                two_cell("", &shape(2), from, to),
                two_cell("", &group(3), from, to),
            ]
            .concat(),
        );
        let doc = xml(text.as_bytes()).unwrap();
        assert!(
            top_level_anchor(&doc, "2", ID)
                .unwrap()
                .has_tag_name((XDR, "twoCellAnchor"))
        );
        // A group is placed itself.
        assert!(top_level_anchor(&doc, "3", "d#3").is_ok());
        assert_eq!(
            refusal(top_level_anchor(&doc, "4", "d#4")),
            "drawing d#4 is inside a group; place the group, which its objects move and size with"
        );
        assert_eq!(
            refusal(top_level_anchor(&doc, "9", "d#9")),
            "drawing d#9 is missing"
        );
    }

    /// Excel leaves out the placement that moves and sizes with the cells.
    #[test]
    fn a_placement_sets_how_a_two_cell_anchor_moves() {
        let (from, to) = ([1, 0, 1, 0], [3, 0, 4, 0]);
        let text = drawing(&two_cell("oneCell", &shape(2), from, to));
        let mut operation = placement();
        operation.placement = Some("absolute".into());
        let placed = anchor(&place(&text, &operation).unwrap(), "2");
        assert_eq!(placed.edit_as.as_deref(), Some("absolute"));
        assert_eq!((placed.from, placed.to), (Some(from), Some(to)));
        operation.placement = Some("twoCell".into());
        assert_eq!(
            anchor(&place(&text, &operation).unwrap(), "2").edit_as,
            None
        );
        // One held by its top left cell and size moves as `oneCell` already;
        // to move otherwise it needs its other corner.
        let text = drawing(&one_cell(&shape(2), from));
        let error = refusal(place(&text, &operation));
        assert!(error.contains("--placement oneCell"), "{error}");
        assert!(error.contains("--from and --to"), "{error}");
        operation.placement = Some("oneCell".into());
        assert_eq!(place(&text, &operation).unwrap(), text);
    }

    #[test]
    fn corners_placed_take_their_cells_and_offsets() {
        let text = drawing(&two_cell("", &shape(2), [1, 10, 1, 10], [3, 10, 4, 10]));
        let mut operation = placement();
        operation.from = Some((3, 4));
        operation.to = Some((5, 9));
        operation.offsets = Some([(7, 8), (9, 10)]);
        let placed = anchor(&place(&text, &operation).unwrap(), "2");
        assert_eq!(
            (placed.from, placed.to),
            (Some([2, 7, 3, 8]), Some([4, 9, 8, 10]))
        );
        assert_eq!(placed.members, ["from", "to", "sp", "clientData"]);
        // Without offsets, the corners are at the top left of their cells.
        operation.offsets = None;
        let placed = anchor(&place(&text, &operation).unwrap(), "2");
        assert_eq!(
            (placed.from, placed.to),
            (Some([2, 0, 3, 0]), Some([4, 0, 8, 0]))
        );
    }

    /// An object held by its size is held by the corners it is given, as
    /// Excel holds one, and moves as it did unless the placement says how.
    #[test]
    fn corners_given_to_an_object_held_by_its_size_make_a_two_cell_anchor() {
        let absolute = format!(
            r#"<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="1" cy="1"/>{}<xdr:clientData/></xdr:absoluteAnchor>"#,
            shape(2)
        );
        let mut operation = placement();
        operation.from = Some((3, 4));
        operation.to = Some((5, 9));
        for (held, own) in [
            (one_cell(&shape(2), [1, 0, 1, 0]), "oneCell"),
            (absolute, "absolute"),
        ] {
            let target = drawing(&held);
            for (given, edit_as) in [
                (None, Some(own)),
                (Some("twoCell"), None),
                (Some("absolute"), Some("absolute")),
            ] {
                operation.placement = given.map(str::to_owned);
                let placed = place(&target, &operation).unwrap();
                let replaced = replace_anchor(&target, &placed, "2", ID).unwrap();
                assert_eq!(
                    anchor(&replaced, "2"),
                    Anchor {
                        kind: "twoCellAnchor".into(),
                        edit_as: edit_as.map(str::to_owned),
                        from: Some([2, 0, 3, 0]),
                        to: Some([4, 0, 8, 0]),
                        ext: None,
                        members: ["from", "to", "sp", "clientData"].map(str::to_owned).into(),
                    }
                );
            }
        }
    }

    /// Markers written into a drawing whose elements take no prefix take
    /// none either.
    #[test]
    fn markers_placed_take_the_prefix_of_the_anchor() {
        let text = format!(
            r#"<wsDr xmlns="{XDR}" xmlns:a="{DRAWING}"><twoCellAnchor><from><col>1</col><colOff>0</colOff><row>1</row><rowOff>0</rowOff></from><to><col>3</col><colOff>0</colOff><row>4</row><rowOff>0</rowOff></to><sp><nvSpPr><cNvPr id="2" name="s"/><cNvSpPr/></nvSpPr><spPr/></sp><clientData/></twoCellAnchor></wsDr>"#
        );
        let mut operation = placement();
        operation.from = Some((2, 2));
        operation.to = Some((6, 7));
        let placed = place(&text, &operation).unwrap();
        assert!(!placed.contains("xdr:"), "{placed}");
        let placed = anchor(&placed, "2");
        assert_eq!(
            (placed.from, placed.to),
            (Some([1, 0, 1, 0]), Some([5, 0, 6, 0]))
        );
    }

    /// Sized by its width and height, an object is anchored at its top
    /// left cell, where it is unless the placement gives one.
    #[test]
    fn a_sized_object_becomes_a_one_cell_anchor_of_its_extent() {
        let text = drawing(&two_cell(
            "absolute",
            &shape(2),
            [1, 10, 1, 20],
            [3, 0, 4, 0],
        ));
        let mut operation = placement();
        operation.size = Some((10.0, 20.0));
        let placed = place(&text, &operation).unwrap();
        assert_eq!(
            anchor(&placed, "2"),
            Anchor {
                kind: "oneCellAnchor".into(),
                edit_as: None,
                from: Some([1, 10, 1, 20]),
                to: None,
                ext: Some([127_000, 254_000]),
                members: ["from", "ext", "sp", "clientData"]
                    .map(str::to_owned)
                    .into(),
            }
        );
        operation.from = Some((5, 6));
        operation.offsets = Some([(1, 2), (0, 0)]);
        // Sized again, a one-cell anchor takes the extent in place of its own.
        let again = anchor(&place(&placed, &operation).unwrap(), "2");
        assert_eq!(again.from, Some([4, 1, 5, 2]));
        assert_eq!(again.ext, Some([127_000, 254_000]));
        assert_eq!(again.members, ["from", "ext", "sp", "clientData"]);
        let absolute = drawing(&format!(
            r#"<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="1" cy="1"/>{}<xdr:clientData/></xdr:absoluteAnchor>"#,
            shape(2)
        ));
        let error = refusal(place(&absolute, &operation));
        assert!(
            error.contains("not by a cell; place it by the cells of its corners, --from and --to"),
            "{error}"
        );
    }

    #[test]
    fn an_object_takes_the_extent_of_its_size_but_not_the_objects_of_its_group() {
        let (from, to) = ([1, 0, 1, 0], [3, 0, 4, 0]);
        let text = drawing(
            &[
                two_cell("", &shape(2), from, to),
                two_cell("", &group(3), from, to),
            ]
            .concat(),
        );
        let doc = xml(text.as_bytes()).unwrap();
        let object = |number: &str| {
            doc.descendants()
                .find(|n| n.has_tag_name((XDR, "cNvPr")) && n.attribute("id") == Some(number))
                .and_then(|n| n.parent_element()?.parent_element())
                .unwrap()
        };
        let sized = with_extent(&text[object("2").range()], object("2"), ("5", "6")).unwrap();
        assert!(sized.contains(r#"<a:off x="10" y="20"/>"#), "{sized}");
        assert!(
            sized.contains(r#"cx="5""#) && sized.contains(r#"cy="6""#),
            "{sized}"
        );
        assert!(!sized.contains(r#"cx="100""#), "{sized}");
        let raw = &text[object("3").range()];
        assert_eq!(with_extent(raw, object("3"), ("5", "6")).unwrap(), raw);
    }

    /// The other edits may have changed the object (here its name); the
    /// placement gives the anchor's placement and markers only.
    #[test]
    fn an_anchor_placed_replaces_the_markers_written_and_keeps_the_object_written() {
        let (from, to) = ([1, 0, 1, 0], [3, 0, 4, 0]);
        let target = drawing(
            &[
                two_cell("oneCell", &shape(2).replace("Shape 2", "Renamed"), from, to),
                two_cell("", &shape(5), from, to),
            ]
            .concat(),
        );
        let placed = drawing(&two_cell("absolute", &shape(2), [6, 1, 7, 2], [8, 3, 9, 4]));
        let replaced = replace_anchor(&target, &placed, "2", ID).unwrap();
        let moved = anchor(&replaced, "2");
        assert_eq!(moved.edit_as.as_deref(), Some("absolute"));
        assert_eq!(
            (moved.from, moved.to),
            (Some([6, 1, 7, 2]), Some([8, 3, 9, 4]))
        );
        assert!(replaced.contains(r#"name="Renamed""#), "{replaced}");
        assert_eq!(anchor(&replaced, "5"), anchor(&target, "5"));
        let placed = drawing(&two_cell("", &shape(2), from, to));
        let replaced = replace_anchor(&target, &placed, "2", ID).unwrap();
        assert_eq!(anchor(&replaced, "2").edit_as, None);
    }

    /// An anchor sized by its width and height is of another kind: it takes
    /// the place of the one written, with the object written, whose own
    /// extent takes the size.
    #[test]
    fn an_anchor_sized_takes_the_place_of_the_two_cell_anchor_written() {
        let target = drawing(&two_cell("", &shape(2), [1, 0, 1, 0], [3, 0, 4, 0]));
        let mut operation = placement();
        operation.size = Some((10.0, 20.0));
        let placed = place(&target, &operation).unwrap();
        let replaced = replace_anchor(&target, &placed, "2", ID).unwrap();
        assert_eq!(
            anchor(&replaced, "2"),
            Anchor {
                kind: "oneCellAnchor".into(),
                edit_as: None,
                from: Some([1, 0, 1, 0]),
                to: None,
                ext: Some([127_000, 254_000]),
                members: ["from", "ext", "sp", "clientData"]
                    .map(str::to_owned)
                    .into(),
            }
        );
        let doc = xml(replaced.as_bytes()).unwrap();
        let extent = doc
            .descendants()
            .find(|n| n.has_tag_name((DRAWING, "ext")))
            .unwrap();
        assert_eq!(
            (extent.attribute("cx"), extent.attribute("cy")),
            (Some("127000"), Some("254000"))
        );
    }

    /// An object anchored to one cell and sized again keeps its anchor's
    /// kind; its own extent takes the size as well as its anchor's.
    #[test]
    fn an_object_anchored_to_one_cell_sized_again_takes_the_size_itself() {
        let target = drawing(&one_cell(&shape(2), [1, 0, 1, 0]));
        let mut operation = placement();
        operation.size = Some((10.0, 20.0));
        let placed = place(&target, &operation).unwrap();
        let replaced = replace_anchor(&target, &placed, "2", ID).unwrap();
        assert_eq!(anchor(&replaced, "2").ext, Some([127_000, 254_000]));
        let doc = xml(replaced.as_bytes()).unwrap();
        let extent = doc
            .descendants()
            .find(|n| n.has_tag_name((DRAWING, "ext")))
            .unwrap();
        assert_eq!(
            (extent.attribute("cx"), extent.attribute("cy")),
            (Some("127000"), Some("254000"))
        );
    }

    #[test]
    fn an_anchor_removed_leaves_the_others() {
        let (from, to) = ([1, 0, 1, 0], [3, 0, 4, 0]);
        let target = drawing(
            &[
                two_cell("", &shape(2), from, to),
                two_cell("", &shape(5), from, to),
            ]
            .concat(),
        );
        assert_eq!(ids(&remove_anchor(&target, "2", ID).unwrap()), ["5"]);
        assert_eq!(
            refusal(remove_anchor(&target, "9", "d#9")),
            "drawing d#9 is missing"
        );
    }

    fn operation(kind: OperationKind, at: u32, count: u32) -> StructuralOperation {
        StructuralOperation {
            id: "op".into(),
            sheet: "S".into(),
            kind,
            at,
            count,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        }
    }

    /// A workbook of one sheet showing the drawing of the anchors `body`.
    fn package(body: &str) -> Package {
        Package::content(r#"<sheetData/><drawing r:id="d1"/>"#)
            .part(
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="d1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#),
            )
            .part(PART, drawing(body))
    }

    /// The objects 2 and 5, and the workbook written to a file.
    fn written() -> (Workbook, tempfile::TempDir, std::path::PathBuf) {
        let package = package(
            &[
                two_cell("", &shape(2), [1, 10, 1, 10], [3, 10, 4, 10]),
                two_cell("", &shape(5), [0, 0, 10, 0], [1, 0, 12, 0]),
            ]
            .concat(),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        fs::write(&path, package.bytes()).unwrap();
        (package.workbook(), dir, path)
    }

    fn drawing_of(path: &Path) -> String {
        String::from_utf8(Workbook::open(path).unwrap().parts[PART].clone()).unwrap()
    }

    /// Corners placed are in the cells the operations before leave, and
    /// the operations after move them by the anchor's placement.
    #[test]
    fn placements_write_the_anchor_into_the_workbook_the_other_edits_wrote() {
        let (original, _dir, path) = written();
        let before = drawing_of(&path);
        let mut moved = placement();
        moved.from = Some((3, 4));
        moved.to = Some((5, 9));
        let structural = [operation(OperationKind::InsertRows, 1, 2)];
        let changed = apply_placements(&original, &path, &structural, &[moved]).unwrap();
        assert_eq!(changed, [PART]);
        assert!(!path.with_extension("placed.xlsx").exists());
        let after = drawing_of(&path);
        let placed = anchor(&after, "2");
        assert_eq!(
            (placed.from, placed.to),
            (Some([2, 0, 5, 0]), Some([4, 0, 10, 0]))
        );
        // The other edits moved the other objects.
        assert_eq!(anchor(&after, "5"), anchor(&before, "5"));
    }

    /// Excel writes what an older reader cannot show in `mc:Choice`, which
    /// declares the prefix it requires.
    #[test]
    fn an_object_in_an_alternative_is_placed_with_the_prefixes_declared_there() {
        const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
        let shape = shape(2).replace("<a:xfrm>", r#"<a14:m/><a:xfrm>"#);
        // One held by its size is given an anchor of another kind there.
        for held in [
            two_cell("", &shape, [1, 0, 1, 0], [3, 0, 4, 0]),
            one_cell(&shape, [1, 0, 1, 0]),
        ] {
            let package = package(&format!(
                r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:a14="urn:a14" Requires="a14">{held}</mc:Choice><mc:Fallback/></mc:AlternateContent>"#
            ));
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("book.xlsx");
            fs::write(&path, package.bytes()).unwrap();
            let mut moved = placement();
            moved.from = Some((3, 4));
            moved.to = Some((5, 9));
            apply_placements(&package.workbook(), &path, &[], &[moved]).unwrap();
            let after = drawing_of(&path);
            let placed = anchor(&after, "2");
            assert_eq!(placed.kind, "twoCellAnchor");
            assert_eq!(
                (placed.from, placed.to),
                (Some([2, 0, 3, 0]), Some([4, 0, 8, 0]))
            );
            assert!(
                after.contains(r#"<mc:Choice xmlns:a14="urn:a14""#) && after.contains("<a14:m/>"),
                "{after}"
            );
        }
    }

    #[test]
    fn an_object_a_later_deletion_takes_leaves_the_drawing_written() {
        let (original, _dir, path) = written();
        let mut moved = placement();
        moved.from = Some((2, 3));
        moved.to = Some((4, 6));
        let structural = [operation(OperationKind::DeleteRows, 3, 3)];
        let changed = apply_placements(&original, &path, &structural, &[moved]).unwrap();
        assert_eq!(changed, [PART]);
        assert_eq!(ids(&drawing_of(&path)), ["5"]);
    }

    #[test]
    fn placing_nothing_or_what_changes_nothing_leaves_the_workbook() {
        let (original, _dir, path) = written();
        assert!(
            apply_placements(&original, Path::new("missing.xlsx"), &[], &[])
                .unwrap()
                .is_empty()
        );
        let bytes = fs::read(&path).unwrap();
        let mut same = placement();
        same.placement = Some("twoCell".into());
        assert!(
            apply_placements(&original, &path, &[], &[same])
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let mut missing = placement();
        missing.drawing = format!("{PART}#9");
        assert_eq!(
            refusal(apply_placements(&original, &path, &[], &[missing])),
            format!("drawing {PART}#9 is missing")
        );
    }
}
