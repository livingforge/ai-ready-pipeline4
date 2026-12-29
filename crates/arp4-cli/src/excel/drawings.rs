use super::*;

/// The width of the line around a shape added, in EMU (12,700 a point).
const LINE_EMU: u32 = 9525;

pub fn validate_image_asset(path: &str, bytes: &[u8]) -> Result<()> {
    ensure!(
        path.starts_with("assets/") && path.to_ascii_lowercase().ends_with(".png"),
        "only PNG image assets are supported"
    );
    ensure!(
        bytes.len() <= 64 * 1024 * 1024,
        "image asset exceeds size budget"
    );
    crate::picture::check_png(bytes)
}

/// Moves cell-anchored drawings with their cells as Excel does, by the object's
/// placement (`editAs`): `absolute` stays where it is, `oneCell` moves with its
/// top-left cell and keeps its size, and the default `twoCell` moves and sizes
/// with the cells under both corners, and goes with the rows or columns a
/// deletion takes whole (see [`deleted_with_cells`]).
/// The objects whose `cNvPr` IDs `placed` holds are moved but not deleted:
/// their placements decide (see [`drawing_deleted`]).
pub(super) fn rewrite_drawing_anchors(
    original: &str,
    operations: &[StructuralOperation],
    placed: &BTreeSet<String>,
) -> Result<String> {
    rewrite_anchors(original, operations, Some(placed))
}

/// [`rewrite_drawing_anchors`] for an object a placement (`place_drawing`)
/// moves: it is not deleted with the cells it ends in, as the deletions it
/// would go with are refused by the original's anchor, which the content
/// follows too.
pub(super) fn move_placed_anchors(
    original: &str,
    operations: &[StructuralOperation],
) -> Result<String> {
    rewrite_anchors(original, operations, None)
}

/// [`rewrite_drawing_anchors`], deleting the objects the deletions take
/// but those `kept` names when it is given, else none.
fn rewrite_anchors(
    original: &str,
    operations: &[StructuralOperation],
    kept: Option<&BTreeSet<String>>,
) -> Result<String> {
    if operations.is_empty() {
        return Ok(original.to_owned());
    }
    let doc = xml(original.as_bytes())?;
    let mut edits = vec![];
    for anchor in doc.descendants().filter(|node| {
        node.has_tag_name((XDR, "oneCellAnchor")) || node.has_tag_name((XDR, "twoCellAnchor"))
    }) {
        let placement = if anchor.has_tag_name((XDR, "oneCellAnchor")) {
            "oneCell"
        } else {
            anchor.attribute("editAs").unwrap_or("twoCell")
        };
        let placed = || {
            anchor
                .descendants()
                .find(|n| n.has_tag_name((XDR, "cNvPr")))
                .and_then(|n| n.attribute("id"))
                .is_some_and(|id| kept.is_some_and(|kept| kept.contains(id)))
        };
        if kept.is_some()
            && !placed()
            && let Some(from) = marker_corner(anchor, "from")?
            && deleted_with_cells(placement, from, marker_corner(anchor, "to")?, operations)?
        {
            edits.push((anchor.range(), String::new()));
            continue;
        }
        move_marker_anchor(anchor, placement, operations, &mut edits)?;
    }
    splice(original, edits, "drawing")
}

/// The corner of the marker `name` (`from`, `to`) of a cell anchor.
fn marker_corner(anchor: Node<'_, '_>, name: &str) -> Result<Option<Corner>> {
    let Some(marker) = anchor
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
    else {
        return Ok(None);
    };
    let mut corner = [(0, false); 2];
    for (axis, (index, offset)) in [("col", "colOff"), ("row", "rowOff")]
        .into_iter()
        .enumerate()
    {
        let (Some(index), Some(offset)) =
            (child_ns(marker, XDR, index), child_ns(marker, XDR, offset))
        else {
            return Ok(None);
        };
        corner[axis] = (
            index
                .text()
                .context("anchor coordinate is empty")?
                .trim()
                .parse()?,
            offset.text().is_some_and(|text| text.trim() == "0"),
        );
    }
    Ok(Some(corner))
}

/// A corner of an anchor on one axis: its 0-based column or row index and
/// whether its offset into that cell is 0.
pub(super) type Corner = [(u32, bool); 2];

/// Where an anchor's corners go when rows and columns move, by placement:
/// `absolute` stays, `oneCell` moves with its top-left cell and keeps its
/// size, and `twoCell` moves and sizes with the cells under both corners.
/// Each corner is [column, row]; the result gives each new index and whether
/// its offset resets to 0 because its cell was deleted.
pub(super) fn move_corners(
    placement: &str,
    from: Corner,
    to: Option<Corner>,
    operations: &[StructuralOperation],
) -> Result<(Corner, Option<Corner>)> {
    let unchanged = |corner: Corner| corner.map(|(index, _)| (index, false));
    if placement == "absolute" {
        return Ok((unchanged(from), to.map(unchanged)));
    }
    let position = |index: u32| index.checked_add(1).context("anchor coordinate overflow");
    // Each corner as it goes: its index, whether its offset is 0, and whether
    // an operation deleted its cell.
    let mut from_now = from.map(|(index, _)| (index, false, false));
    let mut to_now = to.map(|corner| corner.map(|(index, at_edge)| (index, at_edge, false)));
    for operation in operations {
        let axis = usize::from(operation.row_operation());
        // Cells shifted in a band move an object the band holds across, and
        // leave alone one it misses or holds only part of, as Excel does.
        if let Some((first, last)) = operation.band {
            let across = 1 - axis;
            let low = from_now[across].0 + 1;
            let high = match to_now {
                Some(to) if to[across].1 && to[across].0 > from_now[across].0 => to[across].0,
                Some(to) => to[across].0 + 1,
                None => low,
            };
            if low < first || high > last {
                continue;
            }
        }
        let whole = StructuralOperation {
            band: None,
            ..operation.clone()
        };
        let whole = std::slice::from_ref(&whole);
        let start = position(from_now[axis].0)?;
        let (mapped, deleted) = map_anchor_index(start, whole, axis == 1, false)?;
        let shift = i64::from(mapped) - i64::from(start);
        from_now[axis] = (mapped - 1, from_now[axis].1, from_now[axis].2 || deleted);
        if let Some(to) = &mut to_now {
            let (index, at_edge, was_deleted) = to[axis];
            let end = position(index)?;
            to[axis] = if placement == "oneCell" {
                let moved = i64::from(end) + shift;
                (
                    u32::try_from(moved.max(1)).context("anchor coordinate overflow")? - 1,
                    at_edge,
                    was_deleted,
                )
            } else {
                let (mapped, deleted) = map_anchor_index(end, whole, axis == 1, at_edge)?;
                (mapped - 1, at_edge, was_deleted || deleted)
            };
        }
    }
    let corner =
        |corner: [(u32, bool, bool); 2]| corner.map(|(index, _, deleted)| (index, deleted));
    Ok((corner(from_now), to_now.map(corner)))
}

/// Whether `operations` delete an object with the rows or columns holding
/// it, as Excel does (checked against Excel): one that moves and sizes with
/// its cells (`twoCell`) goes with the rows or columns a deletion takes
/// whole, its far corner at most at the edge after them; one that only
/// moves or stays keeps its size and is never deleted.
pub(super) fn deleted_with_cells(
    placement: &str,
    from: Corner,
    to: Option<Corner>,
    operations: &[StructuralOperation],
) -> Result<bool> {
    let (true, Some(mut to)) = (placement == "twoCell", to) else {
        return Ok(false);
    };
    let mut from = from;
    for operation in operations {
        if operation.whole()
            && matches!(
                operation.kind,
                OperationKind::DeleteRows | OperationKind::DeleteColumns
            )
        {
            let axis = usize::from(operation.row_operation());
            // 0-based, as the markers count.
            let first = operation.at - 1;
            let end = first + operation.count;
            let (start, _) = from[axis];
            let (stop, at_edge) = to[axis];
            if start >= first && (stop < end || stop == end && at_edge) {
                return Ok(true);
            }
        }
        let (moved_from, moved_to) =
            move_corners(placement, from, Some(to), std::slice::from_ref(operation))?;
        let moved_to = moved_to.context("corner without its pair")?;
        from = [0, 1].map(|axis| (moved_from[axis].0, from[axis].1 || moved_from[axis].1));
        to = [0, 1].map(|axis| (moved_to[axis].0, to[axis].1 || moved_to[axis].1));
    }
    Ok(false)
}

/// [`deleted_with_cells`] for an anchor of the extraction (`anchor` of a
/// drawing): an absolute anchor and a slide's never are.
pub(crate) fn anchor_deleted(anchor: &Value, operations: &[StructuralOperation]) -> Result<bool> {
    if anchor["kind"] != "twoCellAnchor" || anchor.get("to").is_none() {
        return Ok(false);
    }
    let corner = |key: &str| -> Result<Corner> {
        let mut out = [(0, false); 2];
        for (axis, name) in ["col", "row"].iter().enumerate() {
            out[axis] = (
                u32::try_from(
                    anchor[key][name]
                        .as_u64()
                        .context("invalid drawing marker")?,
                )?,
                anchor[key][format!("{name}Off")].as_i64().unwrap_or(0) == 0,
            );
        }
        Ok(out)
    };
    deleted_with_cells(
        anchor["edit_as"].as_str().unwrap_or("twoCell"),
        corner("from")?,
        Some(corner("to")?),
        operations,
    )
}

/// Whether the drawing `id` of the sheet `sheet`, whose extraction anchor is
/// `anchor`, goes with the cells the row and column `operations` (of every
/// sheet, in the order recorded) delete, as Excel deletes an object that
/// moves and sizes with its cells: the placements among them set its
/// corners and placement as they come, so a deletion takes it where it is
/// then.
pub(crate) fn drawing_deleted(
    sheet: &str,
    id: &str,
    anchor: &Value,
    operations: &[StructuralOperation],
    placements: &[PlaceOperation],
) -> Result<bool> {
    if placements.iter().any(|p| p.drawing == id) {
        return Ok(drawing_anchor(sheet, id, anchor, operations, placements)?.is_none());
    }
    let own: Vec<StructuralOperation> = operations
        .iter()
        .filter(|operation| operation.sheet == sheet)
        .cloned()
        .collect();
    anchor_deleted(anchor, &own)
}

/// The anchor the drawing `id` of the sheet `sheet`, whose extraction anchor
/// is `anchor`, has once the row and column `operations` (of every sheet, in
/// the order recorded) and the placements among and after them are taken;
/// none when one of the operations deletes it with its cells, as
/// [`drawing_deleted`] tells.
pub(crate) fn drawing_anchor(
    sheet: &str,
    id: &str,
    anchor: &Value,
    operations: &[StructuralOperation],
    placements: &[PlaceOperation],
) -> Result<Option<Value>> {
    let placed: Vec<&PlaceOperation> = placements.iter().filter(|p| p.drawing == id).collect();
    if placed.is_empty() {
        let own: Vec<StructuralOperation> = operations
            .iter()
            .filter(|operation| operation.sheet == sheet)
            .cloned()
            .collect();
        return Ok(if anchor_deleted(anchor, &own)? {
            None
        } else {
            Some(project_anchor(anchor, &own)?)
        });
    }
    let mut current = anchor.clone();
    for (index, operation) in operations.iter().enumerate() {
        for placement in placed.iter().filter(|p| p.preceding == index) {
            current = placed_anchor(&current, placement);
        }
        if operation.sheet != sheet {
            continue;
        }
        let step = std::slice::from_ref(operation);
        if anchor_deleted(&current, step)? {
            return Ok(None);
        }
        current = project_anchor(&current, step)?;
    }
    for placement in placed.iter().filter(|p| p.preceding >= operations.len()) {
        current = placed_anchor(&current, placement);
    }
    Ok(Some(current))
}

/// The extraction anchor `anchor` with the corners and placement
/// `placement` sets.
fn placed_anchor(anchor: &Value, placement: &PlaceOperation) -> Value {
    let mut anchor = anchor.clone();
    if let (Some(from), Some(to)) = (placement.from, placement.to) {
        let [a, b] = placement.offsets.unwrap_or_default();
        anchor["from"] = json!({"col":from.0 - 1,"row":from.1 - 1,"colOff":a.0,"rowOff":a.1});
        anchor["to"] = json!({"col":to.0 - 1,"row":to.1 - 1,"colOff":b.0,"rowOff":b.1});
        // Held by its corners, it moves as it did, if it is not told to move
        // otherwise.
        let moves = match anchor["kind"].as_str() {
            Some("oneCellAnchor") => Some("oneCell"),
            Some("absoluteAnchor") => Some("absolute"),
            _ => None,
        };
        if let Some(moves) = moves {
            anchor["kind"] = json!("twoCellAnchor");
            anchor["edit_as"] = json!(moves);
            if let Some(fields) = anchor.as_object_mut() {
                fields.remove("ext");
                fields.remove("pos");
            }
        }
    }
    if let Some(edit_as) = &placement.placement {
        anchor["edit_as"] = json!(edit_as);
    }
    // Sized by its width and height, it moves with its top left cell.
    if let Some((width, height)) = placement.size {
        if let Some(from) = placement.from {
            let [a, _] = placement.offsets.unwrap_or_default();
            anchor["from"] = json!({"col":from.0 - 1,"row":from.1 - 1,"colOff":a.0,"rowOff":a.1});
        }
        if let Some(fields) = anchor.as_object_mut() {
            fields.remove("to");
            fields.remove("edit_as");
        }
        anchor["kind"] = json!("oneCellAnchor");
        anchor["ext"] = json!({"cx":emu(width).to_string(),"cy":emu(height).to_string()});
    }
    anchor
}

/// A length in points as EMU.
pub(super) fn emu(points: f64) -> u64 {
    (points * 12_700.0).round() as u64
}

/// Project captured DrawingML anchors with exactly the same placement rules as
/// native writeback. Coordinates and offsets remain in their original units;
/// an offset of 0 is left out, as an extracted anchor leaves it out.
pub(crate) fn project_anchor(anchor: &Value, operations: &[StructuralOperation]) -> Result<Value> {
    let mut result = anchor.clone();
    if anchor["kind"] == "absoluteAnchor" {
        return Ok(result);
    }
    let corner = |key: &str| -> Result<Corner> {
        let mut out = [(0, false); 2];
        for (axis, name) in ["col", "row"].iter().enumerate() {
            out[axis] = (
                u32::try_from(
                    anchor[key][name]
                        .as_u64()
                        .context("invalid drawing marker")?,
                )?,
                anchor[key][format!("{name}Off")].as_i64().unwrap_or(0) == 0,
            );
        }
        Ok(out)
    };
    let placement = if anchor["kind"] == "oneCellAnchor" {
        "oneCell"
    } else {
        anchor["edit_as"].as_str().unwrap_or("twoCell")
    };
    let from = corner("from")?;
    let to = anchor.get("to").map(|_| corner("to")).transpose()?;
    let (from, to) = move_corners(placement, from, to, operations)?;
    for (key, point) in [("from", Some(from)), ("to", to)] {
        if let Some(point) = point {
            for (axis, name) in ["col", "row"].iter().enumerate() {
                result[key][name] = json!(point[axis].0);
                if point[axis].1
                    && let Some(marker) = result[key].as_object_mut()
                {
                    marker.remove(&format!("{name}Off"));
                }
            }
        }
    }
    Ok(result)
}

/// Moves an anchor whose `from` and `to` markers hold XDR `col`, `colOff`,
/// `row` and `rowOff` (drawings, form controls and embedded objects), adding
/// the edits of their text.
pub(super) fn move_marker_anchor(
    anchor: Node<'_, '_>,
    placement: &str,
    operations: &[StructuralOperation],
    edits: &mut Vec<(std::ops::Range<usize>, String)>,
) -> Result<()> {
    type Marker<'a, 'input> = [(Node<'a, 'input>, Node<'a, 'input>); 2];
    let marker = |name: &str| -> Option<Marker<'_, '_>> {
        let marker = anchor
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == name)?;
        let part = |index: &str, offset: &str| {
            child_ns(marker, XDR, index).zip(child_ns(marker, XDR, offset))
        };
        Some([part("col", "colOff")?, part("row", "rowOff")?])
    };
    let Some(from) = marker("from") else {
        return Ok(());
    };
    let to = marker("to");
    let corner = |marker: &Marker<'_, '_>| -> Result<Corner> {
        let mut corner = [(0, false); 2];
        for (axis, (index, offset)) in marker.iter().enumerate() {
            corner[axis] = (
                index
                    .text()
                    .context("anchor coordinate is empty")?
                    .trim()
                    .parse()?,
                offset.text().is_some_and(|text| text.trim() == "0"),
            );
        }
        Ok(corner)
    };
    let (moved_from, moved_to) = move_corners(
        placement,
        corner(&from)?,
        to.as_ref().map(corner).transpose()?,
        operations,
    )?;
    let mut set = |node: Node<'_, '_>, value: String| -> Result<()> {
        let text = node
            .children()
            .find(Node::is_text)
            .context("anchor coordinate has no text")?;
        if text.text() != Some(value.as_str()) {
            edits.push((text.range(), value));
        }
        Ok(())
    };
    for (marker, moved) in std::iter::once((from, moved_from)).chain(to.zip(moved_to)) {
        for ((index, offset), (new_index, reset)) in marker.into_iter().zip(moved) {
            set(index, new_index.to_string())?;
            if reset {
                set(offset, "0".to_owned())?;
            }
        }
    }
    Ok(())
}

/// The attributes naming the cells an object shows: a shape's text, and what a
/// linked picture (Excel's Camera) is of (`a14:cameraTool`).
pub(super) const SHOWN_CELLS: [&str; 2] = ["textlink", "cellRange"];

/// A shape can show a cell's value (`textlink="$B$5"` or `Data!$B$5`), and a
/// linked picture a range; the link follows the cells like a formula of the
/// sheet holding the drawing.
pub(super) fn rewrite_text_links(original: &str, sheet: &str, moves: &Moves<'_>) -> Result<String> {
    let doc = xml(original.as_bytes())?;
    let mut attributes = AttributeEdits::default();
    for node in doc.descendants() {
        move_cells_named(original, node, &SHOWN_CELLS, sheet, moves, &mut attributes)?;
    }
    apply_edits(original, attributes.into_edits().collect(), vec![])
}

pub(super) fn worksheet_drawing(
    parts: &BTreeMap<String, Vec<u8>>,
    worksheet_part: &str,
    worksheet_xml: &str,
) -> Result<Option<(String, String)>> {
    let around = around_rows(worksheet_xml)?;
    let doc = xml(around.as_bytes())?;
    let Some(drawing) = doc
        .root_element()
        .children()
        .find(|node| node.has_tag_name((NS, "drawing")))
    else {
        return Ok(None);
    };
    let relationship_id = drawing
        .attribute((REL, "id"))
        .context("worksheet drawing relationship ID missing")?;
    let rels_part = relationships_part(worksheet_part)?;
    let rels = parts
        .get(&rels_part)
        .context("worksheet drawing relationships missing")?;
    let rels = std::str::from_utf8(rels)?;
    let (kind, target) =
        relationship(rels, relationship_id)?.context("worksheet drawing relationship missing")?;
    ensure!(
        kind.ends_with("/drawing"),
        "worksheet drawing relationship has wrong type"
    );
    let drawing_part = relationship_target(worksheet_part, &target)?;
    ensure!(
        drawing_part.starts_with("xl/drawings/") && parts.contains_key(&drawing_part),
        "worksheet drawing target is missing or outside drawings"
    );
    Ok(Some((
        drawing_part.clone(),
        relationships_part(&drawing_part)?,
    )))
}

/// The first `{directory}/{prefix}{n}.xml` for which `exists` is false.
pub(super) fn next_part(exists: impl Fn(&str) -> bool, directory: &str, prefix: &str) -> String {
    let mut number = 1u32;
    loop {
        let candidate = format!("{directory}/{prefix}{number}.xml");
        if !exists(&candidate) {
            return candidate;
        }
        number += 1;
    }
}

pub(super) fn ensure_content_type(
    original: &str,
    extension: &str,
    content_type: &str,
    part_name: Option<&str>,
) -> Result<String> {
    let doc = xml(original.as_bytes())?;
    ensure!(
        doc.root_element().has_tag_name((CONTENT_TYPES, "Types")),
        "invalid content types part"
    );
    let exists = if let Some(part_name) = part_name {
        doc.root_element().children().any(|node| {
            node.has_tag_name((CONTENT_TYPES, "Override"))
                && node.attribute("PartName") == Some(part_name)
        })
    } else {
        doc.root_element().children().any(|node| {
            node.has_tag_name((CONTENT_TYPES, "Default"))
                && node
                    .attribute("Extension")
                    .is_some_and(|value| value.eq_ignore_ascii_case(extension))
        })
    };
    if exists {
        return Ok(original.to_owned());
    }
    let element = if let Some(part_name) = part_name {
        format!(
            r#"<Override PartName="{}" ContentType="{}"/>"#,
            xml_attr(part_name),
            xml_attr(content_type)
        )
    } else {
        format!(
            r#"<Default Extension="{}" ContentType="{}"/>"#,
            xml_attr(extension),
            xml_attr(content_type)
        )
    };
    append_xml_child(original, &element)
}

/// A media part name for `bytes`: one `part` gives no bytes for, or these bytes.
pub(super) fn next_media_name<'a>(
    part: impl Fn(&str) -> Option<&'a Vec<u8>>,
    requested: &str,
    bytes: &[u8],
) -> Result<String> {
    let file = requested
        .rsplit('/')
        .next()
        .context("image asset filename missing")?;
    ensure!(
        file.to_ascii_lowercase().ends_with(".png"),
        "image asset must be PNG"
    );
    // The part of a file named in other letters is named image: the names of
    // parts are plain letters (`logo.png`, but `image.png` for ロゴ.png).
    let plain = file
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte));
    let file = if plain { file } else { "image.png" };
    let stem = &file[..file.len() - 4];
    for suffix in 0..u32::MAX {
        let name = if suffix == 0 {
            format!("xl/media/{file}")
        } else {
            format!("xl/media/{stem}-{suffix}.png")
        };
        match part(&name) {
            None => return Ok(name),
            Some(existing) if existing == bytes => return Ok(name),
            Some(_) => {}
        }
    }
    bail!("image media name space exhausted")
}

pub(super) fn next_doc_pr_id(drawing: &str) -> Result<u32> {
    let doc = xml(drawing.as_bytes())?;
    let mut max = 0u32;
    for node in doc
        .descendants()
        .filter(|node| node.has_tag_name((XDR, "cNvPr")))
    {
        let id: u32 = node
            .attribute("id")
            .context("drawing non-visual ID missing")?
            .parse()?;
        max = max.max(id);
    }
    max.checked_add(1).context("drawing non-visual ID overflow")
}

/// The names of the drawing objects in `drawing`, a drawing part or anchors of one.
pub(super) fn picture_names(drawing: &str) -> Result<BTreeSet<String>> {
    let doc = xml(drawing.as_bytes())?;
    Ok(doc
        .descendants()
        .filter(|node| node.has_tag_name((XDR, "cNvPr")))
        .filter_map(|node| node.attribute("name").map(str::to_owned))
        .collect())
}

/// The name of a picture added beside the drawing objects named `names`.
pub(super) fn picture_name(
    names: &BTreeSet<String>,
    requested: Option<&str>,
    asset: &str,
) -> Result<String> {
    let default = asset
        .rsplit('/')
        .next()
        .context("image asset filename missing")?;
    let base = requested.unwrap_or(default);
    ensure!(!base.trim().is_empty(), "image name must be nonempty");
    if requested.is_some() {
        ensure!(!names.contains(base), "duplicate drawing name");
        return Ok(base.to_owned());
    }
    for suffix in 0..u32::MAX {
        let candidate = if suffix == 0 {
            base.to_owned()
        } else {
            format!("{base} ({suffix})")
        };
        if !names.contains(&candidate) {
            return Ok(candidate);
        }
    }
    bail!("drawing name space exhausted")
}

pub(super) fn image_anchor_xml(
    operation: &ImageOperation,
    relationship_id: &str,
    doc_pr_id: u32,
    name: &str,
) -> String {
    let from_col = operation.from.column - 1;
    let from_row = operation.from.row - 1;
    let to_col = operation.to.column - 1;
    let to_row = operation.to.row - 1;
    format!(
        r#"<xdr:twoCellAnchor xmlns:xdr="{XDR}" xmlns:a="{DRAWING}" xmlns:r="{REL}" editAs="oneCell"><xdr:from><xdr:col>{from_col}</xdr:col><xdr:colOff>{from_col_off}</xdr:colOff><xdr:row>{from_row}</xdr:row><xdr:rowOff>{from_row_off}</xdr:rowOff></xdr:from><xdr:to><xdr:col>{to_col}</xdr:col><xdr:colOff>{to_col_off}</xdr:colOff><xdr:row>{to_row}</xdr:row><xdr:rowOff>{to_row_off}</xdr:rowOff></xdr:to><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{doc_pr_id}" name="{name}"/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="{relationship_id}"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic><xdr:clientData/></xdr:twoCellAnchor>"#,
        from_col_off = operation.from.column_offset,
        from_row_off = operation.from.row_offset,
        to_col_off = operation.to.column_offset,
        to_row_off = operation.to.row_offset,
        name = xml_attr(name),
        relationship_id = xml_attr(relationship_id),
    )
}

/// The text of an element, `&`, `<` and `>` escaped.
fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The anchor of the shape or text box `operation` adds: its corners at the
/// cells given, moving with its top left cell and keeping its size like a
/// picture added, its text one paragraph a line in the font given.
pub(super) fn shape_anchor_xml(operation: &ShapeAddition, doc_pr_id: u32, name: &str) -> String {
    let marker = |tag: &str, point: &AnchorPoint| {
        format!(
            "<xdr:{tag}><xdr:col>{}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:{tag}>",
            point.column - 1,
            point.column_offset,
            point.row - 1,
            point.row_offset
        )
    };
    let text_box = operation.geometry == "textBox";
    let geometry = if text_box {
        "rect"
    } else {
        &operation.geometry
    };
    let fill = match &operation.fill {
        Some(color) => format!(r#"<a:solidFill><a:srgbClr val="{color}"/></a:solidFill>"#),
        None => "<a:noFill/>".to_owned(),
    };
    let line = match &operation.line {
        Some(color) => format!(
            r#"<a:ln w="{LINE_EMU}"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></a:ln>"#
        ),
        None => "<a:ln><a:noFill/></a:ln>".to_owned(),
    };
    let font = &operation.font;
    let mut attributes = String::from(r#" lang="ja-JP" altLang="en-US""#);
    if let Some(size) = font.size {
        attributes.push_str(&format!(r#" sz="{}""#, (size * 100.0).round() as u32));
    }
    if font.bold {
        attributes.push_str(r#" b="1""#);
    }
    if font.italic {
        attributes.push_str(r#" i="1""#);
    }
    if font.underline {
        attributes.push_str(r#" u="sng""#);
    }
    if font.strike {
        attributes.push_str(r#" strike="sngStrike""#);
    }
    // The text is black unless a colour is given: a shape without a style
    // would else take the theme's light text.
    let mut properties = format!(
        r#"<a:solidFill><a:srgbClr val="{}"/></a:solidFill>"#,
        font.color.as_deref().unwrap_or("000000")
    );
    if let Some(face) = &font.name {
        let face = xml_attr(face);
        properties.push_str(&format!(
            r#"<a:latin typeface="{face}"/><a:ea typeface="{face}"/>"#
        ));
    }
    let align = match operation.horizontal.as_str() {
        "center" => "ctr",
        "right" => "r",
        _ => "l",
    };
    let anchor = match operation.vertical.as_str() {
        "middle" => "ctr",
        "bottom" => "b",
        _ => "t",
    };
    let paragraphs: String = operation
        .text
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                format!(
                    r#"<a:p><a:pPr algn="{align}"/><a:endParaRPr{attributes}>{properties}</a:endParaRPr></a:p>"#
                )
            } else {
                format!(
                    r#"<a:p><a:pPr algn="{align}"/><a:r><a:rPr{attributes}>{properties}</a:rPr><a:t>{}</a:t></a:r></a:p>"#,
                    xml_text(line)
                )
            }
        })
        .collect();
    format!(
        r#"<xdr:twoCellAnchor xmlns:xdr="{XDR}" xmlns:a="{DRAWING}" editAs="oneCell">{from}{to}<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{doc_pr_id}" name="{name}"/><xdr:cNvSpPr{box_mark}/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom>{fill}{line}</xdr:spPr><xdr:txBody><a:bodyPr vertOverflow="clip" horzOverflow="clip" wrap="square" rtlCol="0" anchor="{anchor}"/><a:lstStyle/>{paragraphs}</xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>"#,
        from = marker("from", &operation.from),
        to = marker("to", &operation.to),
        name = xml_attr(name),
        box_mark = if text_box { r#" txBox="1""# } else { "" },
    )
}

pub(super) fn new_drawing() -> String {
    format!(r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DRAWING}" xmlns:r="{REL}"></xdr:wsDr>"#)
}

/// Adds `<drawing r:id>` to a worksheet. The element takes the worksheet's own
/// prefix and declares the relationships namespace itself, so the root element
/// (and the XML declaration before it) stay as written.
pub(super) fn append_drawing_reference(worksheet: &str, relationship_id: &str) -> Result<String> {
    let doc = xml(worksheet.as_bytes())?;
    let root = doc.root_element();
    let prefix = element_tag(&worksheet[root.range()])?
        .strip_suffix("worksheet")
        .context("invalid worksheet tag")?;
    let drawing = format!(
        r#"<{prefix}drawing xmlns:r="{REL}" r:id="{}"/>"#,
        xml_attr(relationship_id)
    );
    insert_before_root_children(
        worksheet,
        &drawing,
        &[
            (NS, "legacyDrawing"),
            (NS, "legacyDrawingHF"),
            (NS, "picture"),
            (NS, "oleObjects"),
            (NS, "controls"),
            (NS, "webPublishItems"),
            (NS, "tableParts"),
            (NS, "extLst"),
        ],
    )
}

pub(super) fn append_drawing_anchor(drawing: &str, anchor: &str) -> Result<String> {
    insert_before_root_children(drawing, anchor, &[(XDR, "extLst")])
}

/// The relationships of a drawing part as pictures are added to it, read
/// once: each picture takes the first ID not in use, and the relationships
/// added are written in after those there, in order, as one after the other.
pub(super) struct DrawingRelationships {
    part: String,
    current: Option<String>,
    used: BTreeSet<String>,
    next: u32,
    added: String,
}

impl DrawingRelationships {
    pub(super) fn read(
        parts: &BTreeMap<String, Vec<u8>>,
        patched: &BTreeMap<String, Vec<u8>>,
        drawing_part: &str,
    ) -> Result<Self> {
        let part = relationships_part(drawing_part)?;
        let current = patched
            .get(&part)
            .or_else(|| parts.get(&part))
            .map(|bytes| std::str::from_utf8(bytes).map(str::to_owned))
            .transpose()?;
        let used = match &current {
            Some(rels) => relationship_ids(rels)?,
            None => BTreeSet::new(),
        };
        Ok(Self {
            part,
            current,
            used,
            next: 1,
            added: String::new(),
        })
    }

    /// The ID of a relationship of the drawing to the picture `image_part`.
    pub(super) fn add(&mut self, drawing_part: &str, image_part: &str) -> Result<String> {
        let target = relative_target(drawing_part, image_part)?;
        // What `append_relationship` checks of the part, which pictures added
        // do not change.
        if self.added.is_empty()
            && let Some(rels) = &self.current
        {
            ensure!(
                xml(rels.as_bytes())?
                    .root_element()
                    .has_tag_name((PKG_REL, "Relationships")),
                "invalid relationships part"
            );
            ensure!(rels.contains("</"), "relationships root has no closing tag");
        }
        let id = loop {
            ensure!(self.next < u32::MAX, "relationship ID space exhausted");
            let candidate = format!("rId{}", self.next);
            self.next += 1;
            if !self.used.contains(&candidate) {
                break candidate;
            }
        };
        self.used.insert(id.clone());
        self.added.push_str(&format!(
            r#"<Relationship Id="{}" Type="{}" Target="{}"/>"#,
            xml_attr(&id),
            xml_attr("http://schemas.openxmlformats.org/officeDocument/2006/relationships/image"),
            xml_attr(&target)
        ));
        Ok(id)
    }

    pub(super) fn write(self, patched: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
        if self.added.is_empty() {
            return Ok(());
        }
        let mut output = self
            .current
            .unwrap_or_else(|| format!(r#"<Relationships xmlns="{PKG_REL}"></Relationships>"#));
        let end = output
            .rfind("</")
            .context("relationships root has no closing tag")?;
        output.insert_str(end, &self.added);
        patched.insert(self.part, output.into_bytes());
        Ok(())
    }
}

/// The pictures and the shapes operations add to the sheets of a workbook.
pub(super) struct Additions<'a> {
    pub(super) images: &'a [ImageOperation],
    pub(super) shapes: &'a [ShapeAddition],
}

pub(super) fn apply_image_operations(
    parts: &BTreeMap<String, Vec<u8>>,
    patched: &mut BTreeMap<String, Vec<u8>>,
    sheets: &[Value],
    structural: &[StructuralOperation],
    added: &Additions<'_>,
    placements: &[PlaceOperation],
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    let Additions { images, shapes } = *added;
    for sheet in sheets {
        let sheet_name = string(&sheet["name"])?;
        let worksheet_part = string(&sheet["part"])?;
        let sheet_operations: Vec<_> = structural
            .iter()
            .filter(|operation| operation.sheet == sheet_name)
            .cloned()
            .collect();
        let sheet_images: Vec<_> = images
            .iter()
            .filter(|operation| operation.sheet == sheet_name)
            .collect();
        let sheet_shapes: Vec<_> = shapes
            .iter()
            .filter(|operation| operation.sheet == sheet_name)
            .collect();
        if sheet_operations.is_empty() && sheet_images.is_empty() && sheet_shapes.is_empty() {
            continue;
        }
        let worksheet_xml = patched
            .get(worksheet_part)
            .or_else(|| parts.get(worksheet_part))
            .context("worksheet part missing")?;
        let worksheet_xml = std::str::from_utf8(worksheet_xml)?.to_owned();
        let existing = worksheet_drawing(parts, worksheet_part, &worksheet_xml)?;
        if existing.is_none() && sheet_images.is_empty() && sheet_shapes.is_empty() {
            continue;
        }
        let drawing_part = if let Some(existing) = existing {
            existing.0
        } else {
            let drawing_part = next_part(
                |name| patched.contains_key(name) || parts.contains_key(name),
                "xl/drawings",
                "drawing",
            );
            let drawing_rels_part = relationships_part(&drawing_part)?;
            patched.insert(drawing_part.clone(), new_drawing().into_bytes());
            patched.insert(
                drawing_rels_part.clone(),
                format!(r#"<Relationships xmlns="{PKG_REL}"></Relationships>"#).into_bytes(),
            );
            let worksheet_rels_part = relationships_part(worksheet_part)?;
            let current = patched
                .get(&worksheet_rels_part)
                .or_else(|| parts.get(&worksheet_rels_part))
                .map(|bytes| std::str::from_utf8(bytes))
                .transpose()?;
            let relationship_id = relationship_id(current)?;
            let target = relative_target(worksheet_part, &drawing_part)?;
            let relationships = append_relationship(
                current,
                &relationship_id,
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing",
                &target,
            )?;
            patched.insert(worksheet_rels_part, relationships.into_bytes());
            patched.insert(
                worksheet_part.to_owned(),
                append_drawing_reference(&worksheet_xml, &relationship_id)?.into_bytes(),
            );
            drawing_part
        };
        let drawing_bytes = patched
            .get(&drawing_part)
            .or_else(|| parts.get(&drawing_part))
            .context("drawing part missing")?;
        let drawing = std::str::from_utf8(drawing_bytes)?;
        // The objects placements move, which they delete or keep.
        let placed: BTreeSet<String> = placements
            .iter()
            .filter_map(|placement| placement.drawing.rsplit_once('#'))
            .filter(|(part, _)| *part == drawing_part)
            .map(|(_, number)| number.to_owned())
            .collect();
        let mut drawing = rewrite_drawing_anchors(drawing, &sheet_operations, &placed)?;
        let mut doc_pr_id = next_doc_pr_id(&drawing)?;
        // The drawing's relationships and the names of its objects, read when
        // the first picture is added; the pictures go in after the objects
        // there, together.
        let mut relationships: Option<DrawingRelationships> = None;
        let mut names: Option<BTreeSet<String>> = None;
        let mut anchors = String::new();
        for operation in sheet_images {
            let bytes = assets
                .get(&operation.asset)
                .with_context(|| format!("image asset missing: {}", operation.asset))?;
            validate_image_asset(&operation.asset, bytes)?;
            let media_part = next_media_name(
                |name| patched.get(name).or_else(|| parts.get(name)),
                &operation.asset,
                bytes,
            )?;
            if !patched.contains_key(&media_part) && !parts.contains_key(&media_part) {
                patched.insert(media_part.clone(), bytes.clone());
            }
            let relationship_id = match &mut relationships {
                Some(relationships) => relationships,
                None => {
                    relationships.insert(DrawingRelationships::read(parts, patched, &drawing_part)?)
                }
            }
            .add(&drawing_part, &media_part)?;
            let names = match &mut names {
                Some(names) => names,
                None => names.insert(picture_names(&drawing)?),
            };
            let name = picture_name(names, operation.name.as_deref(), &operation.asset)?;
            // Like a picture Excel inserts, it moves with its top left cell
            // when rows and columns change after it.
            let later: Vec<_> = structural[operation.preceding..]
                .iter()
                .filter(|later| later.sheet == sheet_name)
                .cloned()
                .collect();
            let anchor = rewrite_drawing_anchors(
                &image_anchor_xml(operation, &relationship_id, doc_pr_id, &name),
                &later,
                &BTreeSet::new(),
            )?;
            // The name as the drawing reads it back.
            names.extend(picture_names(&anchor)?);
            anchors.push_str(&anchor);
            doc_pr_id = doc_pr_id
                .checked_add(1)
                .context("drawing non-visual ID overflow")?;
        }
        // The shapes go in above the pictures added, in the order recorded.
        for operation in sheet_shapes {
            let names = match &mut names {
                Some(names) => names,
                None => names.insert(picture_names(&drawing)?),
            };
            let name = match &operation.name {
                Some(name) => {
                    ensure!(!names.contains(name), "duplicate drawing name");
                    name.clone()
                }
                None => {
                    let base = if operation.geometry == "textBox" {
                        "TextBox"
                    } else {
                        "Shape"
                    };
                    (1..u32::MAX)
                        .map(|number| format!("{base} {number}"))
                        .find(|candidate| !names.contains(candidate))
                        .context("drawing name space exhausted")?
                }
            };
            let later: Vec<_> = structural[operation.preceding..]
                .iter()
                .filter(|later| later.sheet == sheet_name)
                .cloned()
                .collect();
            let anchor = rewrite_drawing_anchors(
                &shape_anchor_xml(operation, doc_pr_id, &name),
                &later,
                &BTreeSet::new(),
            )?;
            names.extend(picture_names(&anchor)?);
            anchors.push_str(&anchor);
            doc_pr_id = doc_pr_id
                .checked_add(1)
                .context("drawing non-visual ID overflow")?;
        }
        if let Some(relationships) = relationships {
            relationships.write(patched)?;
        }
        if !anchors.is_empty() {
            drawing = append_drawing_anchor(&drawing, &anchors)?;
        }
        let drawing_part_name = format!("/{drawing_part}");
        patched.insert(drawing_part, drawing.into_bytes());
        let content_types = patched
            .get("[Content_Types].xml")
            .or_else(|| parts.get("[Content_Types].xml"))
            .context("content types part missing")?;
        let content_types = std::str::from_utf8(content_types)?;
        let content_types = if images.is_empty() {
            content_types.to_owned()
        } else {
            ensure_content_type(content_types, "png", "image/png", None)?
        };
        let content_types = ensure_content_type(
            &content_types,
            "xml",
            "application/vnd.openxmlformats-officedocument.drawing+xml",
            Some(&drawing_part_name),
        )?;
        patched.insert("[Content_Types].xml".into(), content_types.into_bytes());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_workbook::Package;

    /// A picture of one pixel.
    pub(super) const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x04\0\0\0\xb5\x1c\x0c\x02\0\0\0\x0bIDATx\xdacd\xf8\x0f\0\x01\x05\x01\x01'\x18\xe3f\0\0\0\0IEND\xaeB`\x82";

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

    fn rows(kind: OperationKind, at: u32, count: u32) -> Vec<StructuralOperation> {
        vec![operation(kind, at, count)]
    }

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

    /// A two-cell anchor of the shape `id`, with the placement `edit_as`
    /// unless it is empty.
    fn two_cell(edit_as: &str, id: u32, from: [u64; 4], to: [u64; 4]) -> String {
        let edit_as = if edit_as.is_empty() {
            String::new()
        } else {
            format!(r#" editAs="{edit_as}""#)
        };
        format!(
            r#"<xdr:twoCellAnchor{edit_as}>{}{}<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="Shape {id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>"#,
            marker("from", from),
            marker("to", to)
        )
    }

    fn drawing(body: &str) -> String {
        format!(
            r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DRAWING}" xmlns:r="{REL}">{body}</xdr:wsDr>"#
        )
    }

    /// The markers of each cell anchor of `drawing` by the ID of its
    /// object, each [column, column offset, row, row offset].
    type Markers = (Option<[u64; 4]>, Option<[u64; 4]>);
    fn markers(drawing: &str) -> BTreeMap<String, Markers> {
        let doc = xml(drawing.as_bytes()).unwrap();
        doc.descendants()
            .filter(|n| {
                n.has_tag_name((XDR, "twoCellAnchor")) || n.has_tag_name((XDR, "oneCellAnchor"))
            })
            .map(|anchor| {
                let id = anchor
                    .descendants()
                    .find(|n| n.has_tag_name((XDR, "cNvPr")))
                    .and_then(|n| n.attribute("id"))
                    .unwrap()
                    .to_owned();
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
                (id, (point("from"), point("to")))
            })
            .collect()
    }

    fn point(column: u32, row: u32, column_offset: u64, row_offset: u64) -> AnchorPoint {
        AnchorPoint {
            column,
            row,
            column_offset,
            row_offset,
        }
    }

    /// [`PNG`] stating another width and height.
    fn header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = PNG.to_vec();
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        let mut sum = flate2::Crc::new();
        sum.update(&bytes[12..29]);
        bytes[29..33].copy_from_slice(&sum.sum().to_be_bytes());
        bytes
    }

    #[test]
    fn an_image_asset_is_a_whole_png_under_assets() {
        for path in [
            "assets/sub/logo-1_a.b.PNG",
            "assets/my logo.png",
            "assets/ロゴ.png",
        ] {
            validate_image_asset(path, PNG).unwrap();
        }
        for (path, bytes, problem) in [
            ("media/logo.png", PNG, "only PNG image assets are supported"),
            (
                "assets/logo.jpg",
                PNG,
                "only PNG image assets are supported",
            ),
            ("assets/logo.png", b"GIF89a".as_slice(), "is not a PNG"),
            ("assets/logo.png", &PNG[..40], "damaged PNG"),
            ("assets/logo.png", &PNG[..PNG.len() - 12], "damaged PNG"),
            (
                "assets/logo.png",
                &header(0x0100_0000, 0x0100_0000),
                "damaged PNG",
            ),
            ("assets/logo.png", &header(0, 1), "without a width"),
        ] {
            let error = refusal(validate_image_asset(path, bytes));
            assert!(error.contains(problem), "{path}: {error}");
        }
    }

    #[test]
    fn an_image_asset_may_hold_up_to_64_mib() {
        // The picture with a text of `size` bytes in it.
        let big = |size: usize| {
            let mut bytes = PNG[..33].to_vec();
            bytes.extend((size as u32).to_be_bytes());
            bytes.extend(b"tEXt");
            bytes.resize(bytes.len() + size + 4, 0);
            bytes.extend(&PNG[33..]);
            bytes
        };
        let most = 64 * 1024 * 1024 - PNG.len() - 12;
        let error = refusal(validate_image_asset("assets/big.png", &big(most + 1)));
        assert!(error.contains("exceeds size budget"), "{error}");
        validate_image_asset("assets/big.png", &big(most)).unwrap();
    }

    /// Rows inserted between an object's corners stretch one that moves and
    /// sizes with its cells and not one that only moves; rows inserted above
    /// move both, and leave one that stays where it is.
    #[test]
    fn each_placement_follows_rows_inserted_its_own_way() {
        let from = [(1, false), (2, false)];
        let to = Some([(3, false), (6, false)]);
        let inside = rows(OperationKind::InsertRows, 5, 2);
        let above = rows(OperationKind::InsertRows, 1, 2);
        let rows_of = |placement: &str, operations: &[StructuralOperation]| {
            let (from, to) = move_corners(placement, from, to, operations).unwrap();
            let to = to.unwrap();
            assert_eq!((from[0], to[0]), ((1, false), (3, false)), "{placement}");
            (from[1].0, to[1].0)
        };
        assert_eq!(rows_of("twoCell", &inside), (2, 8));
        assert_eq!(rows_of("oneCell", &inside), (2, 6));
        assert_eq!(rows_of("absolute", &inside), (2, 6));
        assert_eq!(rows_of("twoCell", &above), (4, 8));
        assert_eq!(rows_of("oneCell", &above), (4, 8));
        assert_eq!(rows_of("absolute", &above), (2, 6));
    }

    /// A corner at the top edge of a row (offset 0) lies on the line above
    /// it: rows inserted at that row go below a bottom corner there, and
    /// push down a top corner there.
    #[test]
    fn rows_inserted_at_a_corner_on_the_edge_of_its_row() {
        let insert = rows(OperationKind::InsertRows, 6, 3);
        let bottom = |at_edge: bool| {
            let (_, to) = move_corners(
                "twoCell",
                [(0, true), (1, true)],
                Some([(2, at_edge), (5, at_edge)]),
                &insert,
            )
            .unwrap();
            to.unwrap()[1]
        };
        assert_eq!(bottom(true), (5, false));
        assert_eq!(bottom(false), (8, false));
        let (from, _) = move_corners(
            "twoCell",
            [(0, true), (5, true)],
            Some([(2, true), (9, true)]),
            &insert,
        )
        .unwrap();
        assert_eq!(from[1], (8, false));
    }

    /// A corner whose row is deleted lands on the row after the deletion and
    /// loses its offset, which no longer fits there; an absolute object keeps
    /// both.
    #[test]
    fn a_corner_in_a_deleted_row_resets_its_offset() {
        let delete = rows(OperationKind::DeleteRows, 4, 1);
        let from = [(1, false), (3, false)];
        let to = Some([(3, false), (8, false)]);
        let (moved_from, moved_to) = move_corners("twoCell", from, to, &delete).unwrap();
        assert_eq!(moved_from, [(1, false), (3, true)]);
        assert_eq!(moved_to, Some([(3, false), (7, false)]));
        let (kept_from, kept_to) = move_corners("absolute", from, to, &delete).unwrap();
        assert_eq!(kept_from, [(1, false), (3, false)]);
        assert_eq!(kept_to, Some([(3, false), (8, false)]));
    }

    /// Cells shifted down in a band of columns move an object lying across
    /// the band, one whose right corner is on the left edge of the column
    /// after it included, and leave one reaching out of the band.
    #[test]
    fn cells_shifted_in_a_band_move_only_objects_the_band_holds_across() {
        let mut shift = operation(OperationKind::InsertRows, 2, 1);
        // Columns A to C.
        shift.band = Some((1, 3));
        let shift = [shift];
        let row_after = |from_column: u32, to_column: (u32, bool)| {
            move_corners(
                "twoCell",
                [(from_column, false), (4, false)],
                Some([to_column, (6, false)]),
                &shift,
            )
            .unwrap()
            .0[1]
                .0
        };
        assert_eq!(row_after(1, (2, false)), 5, "B:C");
        assert_eq!(row_after(0, (2, false)), 5, "A:C");
        assert_eq!(row_after(1, (3, true)), 5, "B:C up to the edge of D");
        assert_eq!(row_after(1, (3, false)), 4, "B:D");
    }

    #[test]
    fn a_corner_past_the_last_index_is_refused() {
        let error = refusal(move_corners(
            "twoCell",
            [(0, false), (u32::MAX, false)],
            None,
            &rows(OperationKind::InsertRows, 1, 1),
        ));
        assert!(error.contains("anchor coordinate overflow"), "{error}");
    }

    /// A two-cell object goes with deleted rows that hold it whole, its
    /// bottom corner at most on the top edge of the row after them.
    #[test]
    fn a_two_cell_object_goes_with_the_rows_holding_it_whole() {
        // Rows 3 to 5: 0-based 2 to 4, the top edge of the next row 5.
        let delete = rows(OperationKind::DeleteRows, 3, 3);
        let deleted = |from_row: u32, to: (u32, bool)| {
            deleted_with_cells(
                "twoCell",
                [(0, false), (from_row, false)],
                Some([(2, false), to]),
                &delete,
            )
            .unwrap()
        };
        assert!(deleted(2, (4, false)));
        assert!(deleted(4, (4, false)));
        assert!(deleted(2, (5, true)));
        assert!(!deleted(2, (5, false)), "reaching into the row after");
        assert!(!deleted(1, (4, false)), "starting in the row before");
    }

    #[test]
    fn objects_that_keep_their_size_and_cells_shifted_in_a_band_delete_nothing() {
        let delete = rows(OperationKind::DeleteRows, 3, 3);
        let from = [(0, false), (2, false)];
        let to = Some([(2, false), (4, false)]);
        for placement in ["oneCell", "absolute"] {
            assert!(!deleted_with_cells(placement, from, to, &delete).unwrap());
        }
        assert!(!deleted_with_cells("twoCell", from, None, &delete).unwrap());
        let mut shifted = operation(OperationKind::DeleteRows, 3, 3);
        shifted.band = Some((1, 16384));
        assert!(!deleted_with_cells("twoCell", from, to, &[shifted]).unwrap());
    }

    /// A deletion takes an object where the operations before it moved it.
    #[test]
    fn a_deletion_takes_an_object_where_earlier_insertions_moved_it() {
        // Rows 3 and 4, then 5 and 6.
        let from = [(0, false), (2, false)];
        let to = Some([(2, false), (3, false)]);
        let insert = operation(OperationKind::InsertRows, 1, 2);
        let deleted = |at: u32| {
            deleted_with_cells(
                "twoCell",
                from,
                to,
                &[insert.clone(), operation(OperationKind::DeleteRows, at, 2)],
            )
            .unwrap()
        };
        assert!(deleted(5));
        assert!(!deleted(3));
    }

    /// An extraction leaves out offsets of 0: a missing offset puts the
    /// corner on the edge of its cell.
    #[test]
    fn an_extracted_anchor_without_offsets_lies_on_cell_edges() {
        let delete = rows(OperationKind::DeleteRows, 3, 3);
        let mut anchor =
            json!({"kind":"twoCellAnchor","from":{"col":0,"row":2},"to":{"col":2,"row":5}});
        assert!(anchor_deleted(&anchor, &delete).unwrap());
        anchor["to"]["rowOff"] = json!(1);
        assert!(!anchor_deleted(&anchor, &delete).unwrap());
        anchor["to"]["rowOff"] = json!(0);
        anchor["edit_as"] = json!("oneCell");
        assert!(!anchor_deleted(&anchor, &delete).unwrap());
        let one_cell =
            json!({"kind":"oneCellAnchor","from":{"col":0,"row":2},"ext":{"cx":"1","cy":"1"}});
        assert!(!anchor_deleted(&one_cell, &delete).unwrap());
        let invalid =
            json!({"kind":"twoCellAnchor","from":{"col":"A","row":2},"to":{"col":2,"row":5}});
        assert!(refusal(anchor_deleted(&invalid, &delete)).contains("invalid drawing marker"));
    }

    #[test]
    fn a_projected_anchor_drops_the_offset_of_a_corner_whose_row_is_deleted() {
        let anchor = json!({"kind":"twoCellAnchor","from":{"col":1,"colOff":7,"row":3,"rowOff":500},"to":{"col":3,"row":8,"rowOff":40}});
        let projected = project_anchor(&anchor, &rows(OperationKind::DeleteRows, 4, 1)).unwrap();
        assert_eq!(projected["from"], json!({"col":1,"colOff":7,"row":3}));
        assert_eq!(projected["to"], json!({"col":3,"row":7,"rowOff":40}));
    }

    #[test]
    fn a_projected_absolute_anchor_stays_and_a_one_cell_anchor_keeps_its_extent() {
        let insert = rows(OperationKind::InsertRows, 1, 2);
        let absolute =
            json!({"kind":"absoluteAnchor","pos":{"x":"1","y":"2"},"ext":{"cx":"3","cy":"4"}});
        assert_eq!(project_anchor(&absolute, &insert).unwrap(), absolute);
        let one_cell =
            json!({"kind":"oneCellAnchor","from":{"col":1,"row":3},"ext":{"cx":"30","cy":"40"}});
        assert_eq!(
            project_anchor(&one_cell, &insert).unwrap(),
            json!({"kind":"oneCellAnchor","from":{"col":1,"row":5},"ext":{"cx":"30","cy":"40"}})
        );
    }

    const ID: &str = "xl/drawings/drawing1.xml#2";

    fn placement(placement: Option<&str>, preceding: usize) -> PlaceOperation {
        PlaceOperation {
            id: "place".into(),
            sheet: "S".into(),
            drawing: ID.into(),
            from: None,
            to: None,
            offsets: None,
            placement: placement.map(str::to_owned),
            size: None,
            preceding,
        }
    }

    /// An object over rows 3 to 5, its corners inside its cells.
    fn held() -> Value {
        json!({"kind":"twoCellAnchor","from":{"col":1,"colOff":10,"row":2,"rowOff":10},"to":{"col":3,"colOff":10,"row":4,"rowOff":10}})
    }

    #[test]
    fn a_placement_decides_whether_a_later_deletion_takes_the_object() {
        let delete = rows(OperationKind::DeleteRows, 3, 3);
        assert!(drawing_deleted("S", ID, &held(), &delete, &[]).unwrap());
        // Moving with its top left cell only, it keeps its size and stays.
        let before = [placement(Some("oneCell"), 0)];
        assert!(!drawing_deleted("S", ID, &held(), &delete, &before).unwrap());
        // Given that placement after the deletion, it is gone already.
        let after = [placement(Some("oneCell"), 1)];
        assert!(drawing_deleted("S", ID, &held(), &delete, &after).unwrap());
        assert!(
            drawing_anchor("S", ID, &held(), &delete, &after)
                .unwrap()
                .is_none()
        );
        // The placement of another object leaves it to its own.
        let mut other = placement(Some("oneCell"), 0);
        other.drawing = "xl/drawings/drawing1.xml#3".into();
        assert!(drawing_deleted("S", ID, &held(), &delete, &[other]).unwrap());
    }

    #[test]
    fn operations_on_another_sheet_leave_a_drawing_where_it_is() {
        let mut insert = operation(OperationKind::InsertRows, 1, 4);
        insert.sheet = "T".into();
        let mut delete = operation(OperationKind::DeleteRows, 3, 3);
        delete.sheet = "T".into();
        assert_eq!(
            drawing_anchor("S", ID, &held(), &[insert, delete.clone()], &[]).unwrap(),
            Some(held())
        );
        assert!(!drawing_deleted("S", ID, &held(), &[delete], &[]).unwrap());
    }

    /// Corners a placement sets are in the cells the operations before it
    /// leave, and the operations after it move them.
    #[test]
    fn a_placement_moves_with_the_operations_recorded_after_it() {
        let operations = [
            operation(OperationKind::InsertRows, 1, 1),
            operation(OperationKind::InsertRows, 1, 2),
        ];
        let mut placed = placement(None, 1);
        placed.from = Some((2, 2));
        placed.to = Some((3, 4));
        let anchor = drawing_anchor("S", ID, &held(), &operations, &[placed])
            .unwrap()
            .unwrap();
        assert_eq!(
            anchor["from"],
            json!({"col":1,"row":3,"colOff":0,"rowOff":0})
        );
        assert_eq!(anchor["to"], json!({"col":2,"row":5,"colOff":0,"rowOff":0}));
    }

    /// Sized by its width and height, an object becomes a one-cell anchor
    /// of that extent, which a deletion of its rows no longer takes.
    #[test]
    fn a_sized_placement_makes_a_one_cell_anchor_of_that_extent() {
        let mut sized = placement(None, 0);
        sized.from = Some((3, 3));
        sized.size = Some((10.0, 20.5));
        let delete = rows(OperationKind::DeleteRows, 3, 3);
        let anchor = drawing_anchor("S", ID, &held(), &delete, std::slice::from_ref(&sized))
            .unwrap()
            .unwrap();
        assert_eq!(anchor["kind"], "oneCellAnchor");
        assert_eq!(anchor["ext"], json!({"cx":"127000","cy":"260350"}));
        assert!(anchor.get("to").is_none() && anchor.get("edit_as").is_none());
        // Its row deleted, it lands on the row after, without its offset.
        assert_eq!(anchor["from"], json!({"col":2,"row":2,"colOff":0}));
        assert!(!drawing_deleted("S", ID, &held(), &delete, &[sized]).unwrap());
    }

    #[test]
    fn points_round_to_the_nearest_emu() {
        assert_eq!(emu(1.0), 12_700);
        assert_eq!(emu(0.75), 9_525);
        // 0.508 and 0.381 EMU.
        assert_eq!(emu(0.00004), 1);
        assert_eq!(emu(0.00003), 0);
    }

    #[test]
    fn rows_inserted_rewrite_each_anchor_of_a_drawing_by_its_placement() {
        let (from, to) = ([1, 10, 2, 20], [3, 30, 6, 40]);
        let one_cell = format!(
            r#"<xdr:oneCellAnchor>{}<xdr:ext cx="1" cy="1"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="4" name="Shape 4"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:oneCellAnchor>"#,
            marker("from", [0, 0, 6, 5])
        );
        let original = drawing(
            &[
                two_cell("", 1, from, to),
                two_cell("oneCell", 2, from, to),
                two_cell("absolute", 3, from, to),
                one_cell,
            ]
            .concat(),
        );
        let rewritten = rewrite_drawing_anchors(
            &original,
            &rows(OperationKind::InsertRows, 5, 2),
            &BTreeSet::new(),
        )
        .unwrap();
        let moved = markers(&rewritten);
        assert_eq!(moved["1"], (Some(from), Some([3, 30, 8, 40])));
        assert_eq!(moved["2"], (Some(from), Some(to)));
        assert_eq!(moved["3"], (Some(from), Some(to)));
        assert_eq!(moved["4"], (Some([0, 0, 8, 5]), None));
    }

    #[test]
    fn a_marker_in_a_deleted_row_loses_its_offset_in_the_drawing() {
        let original = drawing(&two_cell("", 1, [1, 10, 3, 500], [3, 30, 8, 40]));
        let rewritten = rewrite_drawing_anchors(
            &original,
            &rows(OperationKind::DeleteRows, 4, 1),
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(
            markers(&rewritten)["1"],
            (Some([1, 10, 3, 0]), Some([3, 30, 7, 40]))
        );
    }

    /// Rows 3 and 4 deleted take the two-cell anchor over them, but not the
    /// one a placement moves, whose placement decides, and not one that
    /// only moves with its cells.
    #[test]
    fn deleted_rows_take_a_two_cell_anchor_unless_a_placement_decides() {
        let (from, to) = ([1, 0, 2, 0], [3, 0, 4, 0]);
        let original =
            drawing(&[two_cell("", 1, from, to), two_cell("oneCell", 2, from, to)].concat());
        let delete = rows(OperationKind::DeleteRows, 3, 2);
        let rewritten = rewrite_drawing_anchors(&original, &delete, &BTreeSet::new()).unwrap();
        let left = markers(&rewritten);
        assert_eq!(left.keys().collect::<Vec<_>>(), ["2"]);
        assert_eq!(left["2"], (Some(from), Some(to)));
        let placed =
            rewrite_drawing_anchors(&original, &delete, &BTreeSet::from(["1".to_owned()])).unwrap();
        assert_eq!(markers(&placed)["1"], (Some(from), Some([3, 0, 2, 0])));
        assert_eq!(move_placed_anchors(&original, &delete).unwrap(), placed);
    }

    #[test]
    fn a_drawing_without_operations_is_left_as_written_and_an_empty_coordinate_refused() {
        let original = format!(
            "<?xml version=\"1.0\"?>\n{}",
            drawing(&two_cell("", 1, [1, 0, 2, 0], [3, 0, 4, 0]))
        )
        .replace("<xdr:row>2</xdr:row>", "<xdr:row></xdr:row>");
        assert_eq!(
            rewrite_drawing_anchors(&original, &[], &BTreeSet::new()).unwrap(),
            original
        );
        let error = refusal(rewrite_drawing_anchors(
            &original,
            &rows(OperationKind::InsertRows, 1, 1),
            &BTreeSet::new(),
        ));
        assert!(error.contains("anchor coordinate is empty"), "{error}");
    }

    #[test]
    fn a_text_link_follows_its_cell_like_a_formula_of_the_sheet() {
        let shape = |id: u32, link: &str| {
            format!(
                r#"<xdr:oneCellAnchor>{}<xdr:ext cx="1" cy="1"/><xdr:sp macro="" textlink="{link}"><xdr:nvSpPr><xdr:cNvPr id="{id}" name="s{id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp><xdr:clientData/></xdr:oneCellAnchor>"#,
                marker("from", [0, 0, 0, 0])
            )
        };
        let original = drawing(&[shape(1, "$B$5"), shape(2, "Data!$B$5"), shape(3, "")].concat())
            .replacen(
                "<xdr:cNvSpPr/>",
                r#"<xdr:cNvSpPr/><a:extLst><a:ext uri="u"><a14:cameraTool xmlns:a14="urn:a14" cellRange="Data!$A$4:$B$6"/></a:ext></a:extLst>"#,
                1,
            );
        let links = |sheet: &str| {
            let mut insert = operation(OperationKind::InsertRows, 2, 1);
            insert.sheet = sheet.into();
            let operations = [insert];
            let rewritten =
                rewrite_text_links(&original, "S", &Moves::new(&operations, BTreeMap::new()))
                    .unwrap();
            let doc = xml(rewritten.as_bytes()).unwrap();
            doc.descendants()
                .filter_map(|n| n.attribute("textlink").or(n.attribute("cellRange")))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(links("S"), ["$B$6", "Data!$A$4:$B$6", "Data!$B$5", ""]);
        assert_eq!(links("Data"), ["$B$5", "Data!$A$5:$B$7", "Data!$B$6", ""]);
    }

    #[test]
    fn a_worksheet_names_its_drawing_and_the_drawing_relationships() {
        let worksheet = format!(
            r#"<worksheet xmlns="{NS}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><drawing r:id="rId2"/></worksheet>"#
        );
        let parts = |kind: &str, target: &str| {
            BTreeMap::from([
                (
                    "xl/worksheets/_rels/sheet1.xml.rels".to_owned(),
                    format!(r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId2" Type="{REL}/{kind}" Target="{target}"/></Relationships>"#).into_bytes(),
                ),
                ("xl/drawings/drawing1.xml".to_owned(), drawing("").into_bytes()),
                ("xl/media/image1.png".to_owned(), PNG.to_vec()),
            ])
        };
        let found = |parts: &BTreeMap<String, Vec<u8>>, worksheet: &str| {
            worksheet_drawing(parts, "xl/worksheets/sheet1.xml", worksheet)
        };
        assert_eq!(
            found(&parts("drawing", "../drawings/drawing1.xml"), &worksheet).unwrap(),
            Some((
                "xl/drawings/drawing1.xml".to_owned(),
                "xl/drawings/_rels/drawing1.xml.rels".to_owned()
            ))
        );
        let without = format!(r#"<worksheet xmlns="{NS}"><sheetData/></worksheet>"#);
        assert_eq!(found(&BTreeMap::new(), &without).unwrap(), None);
        for (kind, target, problem) in [
            ("image", "../drawings/drawing1.xml", "has wrong type"),
            (
                "drawing",
                "../media/image1.png",
                "missing or outside drawings",
            ),
            (
                "drawing",
                "../drawings/drawing2.xml",
                "missing or outside drawings",
            ),
        ] {
            let error = refusal(found(&parts(kind, target), &worksheet));
            assert!(error.contains(problem), "{target}: {error}");
        }
        let error = refusal(found(&BTreeMap::new(), &worksheet));
        assert!(error.contains("relationships missing"), "{error}");
    }

    #[test]
    fn a_new_part_takes_the_first_free_number() {
        let taken = BTreeSet::from([
            "xl/drawings/drawing1.xml",
            "xl/drawings/drawing2.xml",
            "xl/drawings/drawing4.xml",
        ]);
        assert_eq!(
            next_part(|name| taken.contains(name), "xl/drawings", "drawing"),
            "xl/drawings/drawing3.xml"
        );
        assert_eq!(
            next_part(|_| false, "xl/drawings", "drawing"),
            "xl/drawings/drawing1.xml"
        );
    }

    #[test]
    fn a_content_type_is_added_once() {
        const DRAWING_TYPE: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
        let types = format!(
            r#"<Types xmlns="{CONTENT_TYPES}"><Default Extension="PNG" ContentType="image/png"/></Types>"#
        );
        // An extension matches whatever its case.
        assert_eq!(
            ensure_content_type(&types, "png", "image/png", None).unwrap(),
            types
        );
        let part = Some("/xl/drawings/drawing1.xml");
        let added = ensure_content_type(&types, "xml", DRAWING_TYPE, part).unwrap();
        assert_eq!(
            ensure_content_type(&added, "xml", DRAWING_TYPE, part).unwrap(),
            added
        );
        let added = ensure_content_type(&added, "jpeg", "image/jpeg", None).unwrap();
        let doc = xml(added.as_bytes()).unwrap();
        let entries: Vec<(&str, &str, &str)> = doc
            .root_element()
            .children()
            .filter(Node::is_element)
            .map(|n| {
                (
                    n.tag_name().name(),
                    n.attribute("Extension")
                        .or(n.attribute("PartName"))
                        .unwrap(),
                    n.attribute("ContentType").unwrap(),
                )
            })
            .collect();
        assert_eq!(
            entries,
            [
                ("Default", "PNG", "image/png"),
                ("Override", "/xl/drawings/drawing1.xml", DRAWING_TYPE),
                ("Default", "jpeg", "image/jpeg"),
            ]
        );
        let error = refusal(ensure_content_type("<Types/>", "png", "image/png", None));
        assert!(error.contains("invalid content types part"), "{error}");
    }

    #[test]
    fn a_media_name_reuses_the_same_image_and_numbers_another() {
        let parts = BTreeMap::from([
            ("xl/media/logo.png".to_owned(), PNG.to_vec()),
            ("xl/media/logo-1.png".to_owned(), b"other".to_vec()),
        ]);
        let name = |requested: &str, bytes: &[u8]| {
            next_media_name(|name| parts.get(name), requested, bytes)
        };
        assert_eq!(name("assets/logo.png", PNG).unwrap(), "xl/media/logo.png");
        // The names of parts are plain letters.
        for asset in ["assets/ロゴ.png", "assets/my logo.png"] {
            assert_eq!(name(asset, PNG).unwrap(), "xl/media/image.png");
        }
        assert_eq!(
            name("assets/logo.png", b"other").unwrap(),
            "xl/media/logo-1.png"
        );
        assert_eq!(
            name("assets/logo.png", b"third").unwrap(),
            "xl/media/logo-2.png"
        );
        assert_eq!(name("assets/new.PNG", PNG).unwrap(), "xl/media/new.PNG");
        for requested in ["assets/logo.gif", "png"] {
            assert!(refusal(name(requested, PNG)).contains("image asset must be PNG"));
        }
    }

    #[test]
    fn a_new_object_takes_the_id_after_the_largest() {
        let (from, to) = ([0, 0, 0, 0], [1, 0, 1, 0]);
        assert_eq!(next_doc_pr_id(&drawing("")).unwrap(), 1);
        let both = drawing(&[two_cell("", 7, from, to), two_cell("", 3, from, to)].concat());
        assert_eq!(next_doc_pr_id(&both).unwrap(), 8);
        let last = drawing(&two_cell("", u32::MAX, from, to));
        assert!(refusal(next_doc_pr_id(&last)).contains("ID overflow"));
        let without = drawing(&two_cell("", 1, from, to).replace(r#"id="1" "#, ""));
        assert!(refusal(next_doc_pr_id(&without)).contains("ID missing"));
    }

    #[test]
    fn a_picture_added_takes_its_file_name_numbered_past_the_names_in_use() {
        let (from, to) = ([0, 0, 0, 0], [1, 0, 1, 0]);
        let existing = drawing(
            &[
                two_cell("", 1, from, to).replace("Shape 1", "logo.png"),
                two_cell("", 2, from, to).replace("Shape 2", "logo.png (1)"),
            ]
            .concat(),
        );
        let names = picture_names(&existing).unwrap();
        assert_eq!(
            names,
            BTreeSet::from(["logo.png".to_owned(), "logo.png (1)".to_owned()])
        );
        assert_eq!(
            picture_name(&names, None, "assets/logo.png").unwrap(),
            "logo.png (2)"
        );
        assert_eq!(
            picture_name(&names, None, "assets/mark.png").unwrap(),
            "mark.png"
        );
        assert_eq!(
            picture_name(&names, Some("Logo"), "assets/logo.png").unwrap(),
            "Logo"
        );
        let error = refusal(picture_name(&names, Some("logo.png"), "assets/x.png"));
        assert!(error.contains("duplicate drawing name"), "{error}");
        let error = refusal(picture_name(&names, Some(" "), "assets/x.png"));
        assert!(error.contains("image name must be nonempty"), "{error}");
    }

    #[test]
    fn an_image_anchor_moves_with_its_top_left_cell_and_embeds_its_image() {
        let name = r#"a "b" & <c>"#;
        let operation = ImageOperation {
            id: "image".into(),
            sheet: "S".into(),
            asset: "assets/logo.png".into(),
            name: None,
            from: point(2, 3, 5, 6),
            to: point(4, 7, 0, 0),
            preceding: 0,
        };
        let anchor = image_anchor_xml(&operation, "rId9", 12, name);
        let doc = xml(anchor.as_bytes()).unwrap();
        let root = doc.root_element();
        assert!(root.has_tag_name((XDR, "twoCellAnchor")));
        assert_eq!(root.attribute("editAs"), Some("oneCell"));
        assert_eq!(
            markers(&anchor)["12"],
            (Some([1, 5, 2, 6]), Some([3, 0, 6, 0]))
        );
        assert_eq!(
            picture_names(&anchor).unwrap(),
            BTreeSet::from([name.to_owned()])
        );
        let blip = doc
            .descendants()
            .find(|n| n.has_tag_name((DRAWING, "blip")))
            .unwrap();
        assert_eq!(blip.attribute((REL, "embed")), Some("rId9"));
    }

    fn shape(geometry: &str, text: &str) -> ShapeAddition {
        ShapeAddition {
            id: "shape".into(),
            sheet: "S".into(),
            geometry: geometry.into(),
            name: None,
            from: point(1, 1, 0, 0),
            to: point(3, 4, 0, 0),
            text: text.into(),
            fill: None,
            line: None,
            font: ShapeFont::default(),
            horizontal: "left".into(),
            vertical: "top".into(),
            preceding: 0,
        }
    }

    fn element<'a, 'input>(
        doc: &'a Document<'input>,
        namespace: &str,
        name: &str,
    ) -> Node<'a, 'input> {
        doc.descendants()
            .find(|n| n.has_tag_name((namespace, name)))
            .unwrap_or_else(|| panic!("no {name}"))
    }

    /// The fill colour (`a:solidFill/a:srgbClr`) an element holds.
    fn fill(node: Node<'_, '_>) -> Option<String> {
        child_ns(child_ns(node, DRAWING, "solidFill")?, DRAWING, "srgbClr")?
            .attribute("val")
            .map(str::to_owned)
    }

    /// A text box is a rectangle marked as a box; its text is a paragraph a
    /// line, an empty line holding no run, in black unless a colour is given.
    #[test]
    fn a_text_box_writes_a_paragraph_a_line() {
        let mut operation = shape("textBox", "a < b & c\n\nlast");
        operation.horizontal = "center".into();
        operation.vertical = "middle".into();
        let anchor = shape_anchor_xml(&operation, 4, "Box");
        let doc = xml(anchor.as_bytes()).unwrap();
        assert_eq!(
            element(&doc, DRAWING, "prstGeom").attribute("prst"),
            Some("rect")
        );
        assert_eq!(element(&doc, XDR, "cNvSpPr").attribute("txBox"), Some("1"));
        assert_eq!(
            element(&doc, DRAWING, "bodyPr").attribute("anchor"),
            Some("ctr")
        );
        assert_eq!(
            markers(&anchor)["4"],
            (Some([0, 0, 0, 0]), Some([2, 0, 3, 0]))
        );
        let paragraphs: Vec<(String, Option<&str>)> = doc
            .descendants()
            .filter(|n| n.has_tag_name((DRAWING, "p")))
            .map(|p| {
                let text: String = p
                    .descendants()
                    .filter(|n| n.has_tag_name((DRAWING, "t")))
                    .filter_map(|n| n.text())
                    .collect();
                let align = child_ns(p, DRAWING, "pPr").and_then(|n| n.attribute("algn"));
                (text, align)
            })
            .collect();
        assert_eq!(
            paragraphs,
            [
                ("a < b & c".to_owned(), Some("ctr")),
                (String::new(), Some("ctr")),
                ("last".to_owned(), Some("ctr")),
            ]
        );
        let properties = element(&doc, XDR, "spPr");
        assert!(child_ns(properties, DRAWING, "noFill").is_some());
        let line = child_ns(properties, DRAWING, "ln").unwrap();
        assert!(child_ns(line, DRAWING, "noFill").is_some());
        for run in doc
            .descendants()
            .filter(|n| n.has_tag_name((DRAWING, "rPr")) || n.has_tag_name((DRAWING, "endParaRPr")))
        {
            assert_eq!(fill(run).as_deref(), Some("000000"));
        }
    }

    #[test]
    fn a_shape_takes_its_colours_and_font() {
        let mut operation = shape("ellipse", "x");
        operation.fill = Some("FF0000".into());
        operation.line = Some("00FF00".into());
        operation.font = ShapeFont {
            name: Some("Meiryo & Co".into()),
            size: Some(10.5),
            color: Some("0000FF".into()),
            bold: true,
            italic: true,
            underline: true,
            strike: true,
        };
        operation.horizontal = "right".into();
        operation.vertical = "bottom".into();
        let anchor = shape_anchor_xml(&operation, 4, "Oval");
        let doc = xml(anchor.as_bytes()).unwrap();
        assert_eq!(
            element(&doc, DRAWING, "prstGeom").attribute("prst"),
            Some("ellipse")
        );
        assert_eq!(element(&doc, XDR, "cNvSpPr").attribute("txBox"), None);
        assert_eq!(fill(element(&doc, XDR, "spPr")).as_deref(), Some("FF0000"));
        let line = element(&doc, DRAWING, "ln");
        assert_eq!(line.attribute("w"), Some("9525"));
        assert_eq!(fill(line).as_deref(), Some("00FF00"));
        let run = element(&doc, DRAWING, "rPr");
        for (attribute, value) in [
            ("sz", "1050"),
            ("b", "1"),
            ("i", "1"),
            ("u", "sng"),
            ("strike", "sngStrike"),
        ] {
            assert_eq!(run.attribute(attribute), Some(value), "{attribute}");
        }
        assert_eq!(fill(run).as_deref(), Some("0000FF"));
        for face in ["latin", "ea"] {
            assert_eq!(
                child_ns(run, DRAWING, face).and_then(|n| n.attribute("typeface")),
                Some("Meiryo & Co")
            );
        }
        assert_eq!(element(&doc, DRAWING, "pPr").attribute("algn"), Some("r"));
        assert_eq!(
            element(&doc, DRAWING, "bodyPr").attribute("anchor"),
            Some("b")
        );
    }

    /// The reference takes the worksheet's prefix and goes before the
    /// members the schema puts after it; the declaration and root stay.
    #[test]
    fn a_drawing_reference_goes_before_the_members_that_follow_it() {
        let worksheet = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<x:worksheet xmlns:x=\"{NS}\"><x:sheetData/><x:pageMargins left=\"1\" right=\"1\" top=\"1\" bottom=\"1\" header=\"0\" footer=\"0\"/><x:legacyDrawing xmlns:r=\"{REL}\" r:id=\"v\"/><x:tableParts count=\"0\"/></x:worksheet>"
        );
        let written = append_drawing_reference(&worksheet, "rId3").unwrap();
        let start = worksheet.find("<x:sheetData").unwrap();
        assert_eq!(written[..start], worksheet[..start]);
        let doc = xml(written.as_bytes()).unwrap();
        let members: Vec<&str> = doc
            .root_element()
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name())
            .collect();
        assert_eq!(
            members,
            [
                "sheetData",
                "pageMargins",
                "drawing",
                "legacyDrawing",
                "tableParts"
            ]
        );
        let reference = element(&doc, NS, "drawing");
        assert_eq!(reference.attribute((REL, "id")), Some("rId3"));
        assert!(written.contains("<x:drawing "), "{written}");
    }

    #[test]
    fn an_anchor_added_goes_before_the_drawing_extensions() {
        let original = drawing(r#"<xdr:extLst><xdr:ext uri="x"/></xdr:extLst>"#);
        let anchor = two_cell("", 3, [0, 0, 0, 0], [1, 0, 1, 0]);
        let written = append_drawing_anchor(&original, &anchor).unwrap();
        let doc = xml(written.as_bytes()).unwrap();
        let members: Vec<&str> = doc
            .root_element()
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name())
            .collect();
        assert_eq!(members, ["twoCellAnchor", "extLst"]);
    }

    const DRAWING_PART: &str = "xl/drawings/drawing1.xml";
    const DRAWING_RELS: &str = "xl/drawings/_rels/drawing1.xml.rels";

    /// The ID and target of each relationship of a relationships part.
    fn relationships(text: &[u8]) -> Vec<(String, String)> {
        let text = std::str::from_utf8(text).unwrap();
        let doc = xml(text.as_bytes()).unwrap();
        doc.root_element()
            .children()
            .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
            .map(|n| {
                (
                    n.attribute("Id").unwrap().to_owned(),
                    n.attribute("Target").unwrap().to_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn pictures_added_take_the_free_relationship_ids_in_turn() {
        let rels = format!(
            r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="{REL}/image" Target="../media/a.png"/><Relationship Id="rId3" Type="{REL}/image" Target="../media/b.png"/></Relationships>"#
        );
        let parts = BTreeMap::from([(DRAWING_RELS.to_owned(), rels.into_bytes())]);
        let mut patched = BTreeMap::new();
        let mut added = DrawingRelationships::read(&parts, &patched, DRAWING_PART).unwrap();
        assert_eq!(added.add(DRAWING_PART, "xl/media/c.png").unwrap(), "rId2");
        assert_eq!(added.add(DRAWING_PART, "xl/media/d.png").unwrap(), "rId4");
        added.write(&mut patched).unwrap();
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(id, target)| ((*id).to_owned(), (*target).to_owned()))
                .collect()
        };
        assert_eq!(
            relationships(&patched[DRAWING_RELS]),
            pairs(&[
                ("rId1", "../media/a.png"),
                ("rId3", "../media/b.png"),
                ("rId2", "../media/c.png"),
                ("rId4", "../media/d.png"),
            ])
        );
    }

    #[test]
    fn a_drawing_without_relationships_gets_its_part_only_when_a_picture_is_added() {
        let parts = BTreeMap::new();
        let mut patched = BTreeMap::new();
        DrawingRelationships::read(&parts, &patched, DRAWING_PART)
            .unwrap()
            .write(&mut patched)
            .unwrap();
        assert!(patched.is_empty());
        let mut added = DrawingRelationships::read(&parts, &patched, DRAWING_PART).unwrap();
        assert_eq!(added.add(DRAWING_PART, "xl/media/c.png").unwrap(), "rId1");
        added.write(&mut patched).unwrap();
        assert_eq!(
            relationships(&patched[DRAWING_RELS]),
            [("rId1".to_owned(), "../media/c.png".to_owned())]
        );
        // The relationships the other edits wrote are read before the original's.
        let parts = BTreeMap::from([(DRAWING_RELS.to_owned(), b"<Other/>".to_vec())]);
        let mut added = DrawingRelationships::read(&parts, &patched, DRAWING_PART).unwrap();
        assert_eq!(added.add(DRAWING_PART, "xl/media/d.png").unwrap(), "rId2");
        let mut added = DrawingRelationships::read(&parts, &BTreeMap::new(), DRAWING_PART).unwrap();
        let error = refusal(added.add(DRAWING_PART, "xl/media/d.png"));
        assert!(error.contains("invalid relationships part"), "{error}");
    }

    fn text(parts: &BTreeMap<String, Vec<u8>>, name: &str) -> String {
        String::from_utf8(parts[name].clone()).unwrap()
    }

    /// A picture added to a sheet without drawings brings its drawing, the
    /// worksheet's reference to it and the relationships and content types
    /// both need; row operations recorded after it move it.
    #[test]
    fn a_picture_added_to_a_sheet_without_drawings_brings_its_drawing() {
        let book = Package::content("<sheetData/>").workbook();
        let image = ImageOperation {
            id: "image".into(),
            sheet: "S".into(),
            asset: "assets/logo.png".into(),
            name: None,
            from: point(2, 2, 0, 0),
            to: point(4, 5, 0, 0),
            preceding: 0,
        };
        let assets = BTreeMap::from([("assets/logo.png".to_owned(), PNG.to_vec())]);
        let mut patched = BTreeMap::new();
        apply_image_operations(
            &book.parts,
            &mut patched,
            &book.sheets,
            &rows(OperationKind::InsertRows, 1, 1),
            &Additions {
                images: &[image],
                shapes: &[],
            },
            &[],
            &assets,
        )
        .unwrap();
        assert_eq!(patched["xl/media/logo.png"], PNG);
        let worksheet = text(&patched, "xl/worksheets/sheet1.xml");
        let doc = xml(worksheet.as_bytes()).unwrap();
        let reference = element(&doc, NS, "drawing").attribute((REL, "id")).unwrap();
        assert_eq!(
            relationship(
                &text(&patched, "xl/worksheets/_rels/sheet1.xml.rels"),
                reference
            )
            .unwrap(),
            Some((
                format!("{REL}/drawing"),
                "../drawings/drawing1.xml".to_owned()
            ))
        );
        let drawing = text(&patched, DRAWING_PART);
        assert_eq!(
            markers(&drawing)["1"],
            (Some([1, 0, 2, 0]), Some([3, 0, 5, 0]))
        );
        assert_eq!(
            picture_names(&drawing).unwrap(),
            BTreeSet::from(["logo.png".to_owned()])
        );
        let doc = xml(drawing.as_bytes()).unwrap();
        let embed = element(&doc, DRAWING, "blip")
            .attribute((REL, "embed"))
            .unwrap();
        assert_eq!(
            relationships(&patched[DRAWING_RELS]),
            [(embed.to_owned(), "../media/logo.png".to_owned())]
        );
        let types = text(&patched, "[Content_Types].xml");
        assert!(
            types.contains(r#"<Default Extension="png" ContentType="image/png"/>"#),
            "{types}"
        );
        assert!(
            types.contains(r#"PartName="/xl/drawings/drawing1.xml""#),
            "{types}"
        );
    }

    /// Objects added to a drawing take IDs after the largest left once the
    /// row operations have deleted what they take, names none in use, and
    /// go in after the objects there, pictures before shapes.
    #[test]
    fn objects_added_to_a_drawing_take_fresh_ids_and_names() {
        let existing = [
            // Rows 10 and 11, which are deleted.
            two_cell("", 1, [0, 0, 9, 0], [2, 0, 11, 0]),
            two_cell("", 5, [0, 0, 1, 0], [2, 0, 3, 0]).replace("Shape 5", "logo.png"),
            two_cell("", 3, [0, 0, 1, 0], [2, 0, 3, 0]),
        ]
        .concat();
        let book = Package::content(r#"<sheetData/><drawing r:id="d1"/>"#)
            .part(
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="d1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#),
            )
            .part(DRAWING_PART, drawing(&existing))
            .workbook();
        let image = ImageOperation {
            id: "image".into(),
            sheet: "S".into(),
            asset: "assets/logo.png".into(),
            name: None,
            from: point(5, 5, 0, 0),
            to: point(6, 6, 0, 0),
            preceding: 1,
        };
        let mut box_shape = shape("textBox", "x");
        box_shape.preceding = 1;
        let mut named = shape("rect", "y");
        named.name = Some("Shape 3".into());
        named.preceding = 1;
        let assets = BTreeMap::from([("assets/logo.png".to_owned(), PNG.to_vec())]);
        let delete = rows(OperationKind::DeleteRows, 10, 2);
        let add = |shapes: &[ShapeAddition]| {
            let mut patched = BTreeMap::new();
            apply_image_operations(
                &book.parts,
                &mut patched,
                &book.sheets,
                &delete,
                &Additions {
                    images: std::slice::from_ref(&image),
                    shapes,
                },
                &[],
                &assets,
            )
            .map(|()| patched)
        };
        let mut unnamed = shape("rect", "y");
        unnamed.preceding = 1;
        let patched = add(&[box_shape, unnamed]).unwrap();
        let drawing = text(&patched, DRAWING_PART);
        let doc = xml(drawing.as_bytes()).unwrap();
        let objects: Vec<(&str, &str)> = doc
            .descendants()
            .filter(|n| n.has_tag_name((XDR, "cNvPr")))
            .map(|n| (n.attribute("id").unwrap(), n.attribute("name").unwrap()))
            .collect();
        assert_eq!(
            objects,
            [
                ("5", "logo.png"),
                ("3", "Shape 3"),
                ("6", "logo.png (1)"),
                ("7", "TextBox 1"),
                ("8", "Shape 1"),
            ]
        );
        // "Shape 3" is in use.
        let error = refusal(add(&[named]));
        assert!(error.contains("duplicate drawing name"), "{error}");
    }
}
