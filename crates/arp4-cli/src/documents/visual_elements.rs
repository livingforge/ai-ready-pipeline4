//! Body references to captured visual objects. Facts, assets and interpretation
//! remain outside the body; no picture or chart data is duplicated into text.
use super::*;
use foldhash::HashSet;

/// Gives `layout` what is read of the visuals of `extraction` under the
/// correction `journal` of its structure interpretation, for its pages to
/// write: a layout loaded has those of the journal stored with it.
pub(super) fn read(layout: &mut Layout, extraction: &Extraction, journal: &Value) -> Result<()> {
    let readings = std::sync::Arc::new(super::visual_readings::Readings::of(extraction, journal)?);
    let pictures = layout.pictures.clone();
    let replaced = replaced_pictures(&pictures);
    for sheet in layout.sheets.values_mut() {
        sheet.readings = std::sync::Arc::new(readings.page(
            sheet["name"].as_str().unwrap_or(""),
            &sheet["visuals"],
            &replaced,
        ));
    }
    layout.readings = readings;
    Ok(())
}

pub(super) fn refresh(
    layout: &mut Layout,
    extraction: &Extraction,
    operations: &[excel::StructuralOperation],
) -> Result<()> {
    // The extraction's assets by path and its chart parts, gathered once a
    // drawing refers to one.
    let mut assets: Option<HashMap<&str, &Value>> = None;
    let mut chart_parts: Option<HashSet<&str>> = None;
    let placements = layout.placements.clone();
    let pictures = layout.pictures.clone();
    let readings = layout.readings.clone();
    // The image each picture replaced shows: the last recorded.
    let replaced: HashMap<&str, &str> = pictures
        .iter()
        .filter_map(|picture| Some((picture.drawing.as_str(), picture.asset.as_deref()?)))
        .collect();
    for (si, sheet) in extraction.sheets.iter().enumerate() {
        let mut visuals = json!({});
        let deleted = deleted_drawings(sheet, operations, &placements, &pictures)?;
        let operations: Vec<_> = operations
            .iter()
            .filter(|op| op.sheet == sheet["name"].as_str().unwrap_or(""))
            .cloned()
            .collect();
        for (di, drawing) in sheet["drawings"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let drawing_id = string(&drawing["id"])?;
            if deleted.contains(drawing_id) {
                continue;
            }
            let id = elements::token("visual", &[drawing_id]);
            let kind = if drawing["kind"] == "picture" {
                "image"
            } else if drawing["chart_part"].is_string() {
                "chart"
            } else {
                "drawing"
            };
            // A slide object sits at a place on the slide, which no row operation moves.
            let slide = drawing["anchor"]["kind"] == "slide";
            let anchor = if slide {
                drawing["anchor"].clone()
            } else {
                excel::project_anchor(&drawing["anchor"], &operations)?
            };
            let order_basis = if anchor["from"]["row"].is_u64() && anchor["from"]["col"].is_u64() {
                "cell_anchor"
            } else {
                "unpositioned"
            };
            let mut reference = json!({"kind":kind,"source":format!("/sheets/{si}/drawings/{di}"),"drawing_id":drawing_id,"anchor":anchor,"order_basis":order_basis});
            if let Some(asset) = replaced.get(drawing_id) {
                // The image is the document's own asset, checked with the
                // operation; what the import read of the picture it replaces
                // is not read of it.
                reference["asset"] = json!(asset);
            } else if let Some(asset) = drawing["image"]["asset"].as_str() {
                if assets.is_none() {
                    let mut by_path = HashMap::default();
                    for metadata in array(&extraction["assets"])? {
                        if let Some(path) = metadata["path"].as_str() {
                            // The first of a path, as a search finds it.
                            by_path.entry(path).or_insert(metadata);
                        }
                    }
                    assets = Some(by_path);
                }
                let metadata = *assets
                    .as_ref()
                    .and_then(|assets| assets.get(asset))
                    .context("visual asset missing")?;
                ensure!(
                    metadata["sha256"] == drawing["image"]["sha256"],
                    "visual asset hash mismatch"
                );
                reference["asset"] = json!(format!("assets/{asset}"));
            }
            if let Some(part) = drawing["chart_part"].as_str() {
                let parts = chart_parts.get_or_insert_with(|| {
                    extraction["chart_parts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["part"].as_str())
                        .collect()
                });
                ensure!(parts.contains(part), "visual chart part missing");
                reference["chart_part"] = json!(part);
            }
            // Slide text is laid out with the slide's paragraphs, not as shape
            // text; a chart's titles are not edited as its frame's text.
            if !slide
                && drawing["chart_part"].is_null()
                && drawing["text"].as_str().is_some_and(|s| !s.is_empty())
            {
                let (_, raw) = drawing_id
                    .rsplit_once('#')
                    .context("drawing ID without part")?;
                reference["text_key"] = json!(format!("shape-{raw}"));
            }
            if let Some(group) = drawing["group"].as_str() {
                reference["parent"] = json!(elements::token("visual", &[group]));
            }
            ensure!(
                visuals.get(&id).is_none(),
                "{} has two drawing objects with the ID {drawing_id}, the second named {}: give each a number of its own (cNvPr id), as saving the file again in Office does",
                sheet["name"],
                drawing["name"]
            );
            visuals[&id] = reference;
        }
        for v in visuals.as_object().unwrap().values() {
            if let Some(parent) = v["parent"].as_str() {
                ensure!(visuals.get(parent).is_some(), "visual parent missing");
            }
        }
        let typed = layout
            .sheets
            .entry(identity::page_id(&sheet.fields, si))
            .or_insert_with(|| LayoutSheet::new(json!({})));
        // The drawings the lines join, which the body writes together.
        typed.diagrams = std::sync::Arc::new(super::diagrams::derive(
            sheet,
            &visuals,
            typed,
            &operations,
        )?);
        typed.readings = std::sync::Arc::new(readings.page(
            sheet["name"].as_str().unwrap_or(""),
            &visuals,
            &replaced_pictures(&pictures),
        ));
        typed["visuals"] = visuals;
    }
    Ok(())
}

/// The IDs of the drawings `pictures` show another image in.
fn replaced_pictures(pictures: &[excel::PictureOperation]) -> BTreeSet<&str> {
    pictures
        .iter()
        .filter(|picture| picture.asset.is_some())
        .map(|picture| picture.drawing.as_str())
        .collect()
}

/// The IDs of the drawings of the extraction `sheet` the row and column
/// `operations` of the workbook delete with the cells holding them, as
/// Excel does, a drawing `placements` move where they put it, and of the
/// drawings in a group deleted so; with the pictures `pictures` take away
/// (`delete_drawing`).
pub(super) fn deleted_drawings<'a>(
    sheet: &'a Sheet,
    operations: &[excel::StructuralOperation],
    placements: &[excel::PlaceOperation],
    pictures: &[excel::PictureOperation],
) -> Result<BTreeSet<&'a str>> {
    let mut deleted = BTreeSet::new();
    let name = string(&sheet["name"])?;
    let taken: BTreeSet<&str> = pictures
        .iter()
        .filter(|picture| picture.asset.is_none() && picture.sheet == name)
        .map(|picture| picture.drawing.as_str())
        .collect();
    let with_cells = operations
        .iter()
        .any(|operation| operation.sheet == name && !operation.insertion());
    if !with_cells && taken.is_empty() {
        return Ok(deleted);
    }
    let drawings: Vec<&Value> = sheet["drawings"].as_array().into_iter().flatten().collect();
    for drawing in &drawings {
        let id = string(&drawing["id"])?;
        if taken.contains(id)
            || with_cells
                && drawing["group"].is_null()
                && drawing["anchor"]["kind"] != "slide"
                && excel::drawing_deleted(name, id, &drawing["anchor"], operations, placements)?
        {
            deleted.insert(id);
        }
    }
    // The members of a deleted group, and of the groups in it.
    loop {
        let before = deleted.len();
        for drawing in &drawings {
            if drawing["group"]
                .as_str()
                .is_some_and(|group| deleted.contains(group))
            {
                deleted.insert(string(&drawing["id"])?);
            }
        }
        if deleted.len() == before {
            return Ok(deleted);
        }
    }
}

/// The refusal of `given`, which names no drawing of the extraction sheet
/// `sheet` holding `drawings`. Other replies name a drawing otherwise: an
/// element ID (`visual_<ID>`), the text element of a shape (`shape-<n>`), a
/// pointer into the extraction (`/sheets/0/drawings/16`). The drawing such a
/// name seems to point to is returned as `error.drawing`, with its name and
/// text to check it by; else `error.drawings` lists those of the sheet.
pub(super) fn drawing_not_found(sheet: &str, given: &str, drawings: &[Value]) -> anyhow::Error {
    const LISTED: usize = 30;
    let id = |drawing: &Value| drawing["id"].as_str().unwrap_or_default().to_owned();
    // The number `text` starts with.
    let number = |text: &str| -> Option<String> {
        let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty()).then_some(digits)
    };
    let pointed = drawings
        .iter()
        .find(|drawing| {
            let id = id(drawing);
            !id.is_empty() && given.ends_with(&id)
        })
        .or_else(|| {
            let (_, rest) = given.split_once("/sheets/")?;
            let rest = rest.strip_prefix(number(rest)?.as_str())?;
            let rest = rest.strip_prefix("/drawings/")?;
            drawings.get(number(rest)?.parse::<usize>().ok()?)
        })
        .or_else(|| {
            let (_, rest) = given.split_once("shape-")?;
            let suffix = format!("#{}", number(rest)?);
            let mut found = drawings
                .iter()
                .filter(|drawing| id(drawing).ends_with(&suffix));
            let first = found.next()?;
            found.next().is_none().then_some(first)
        });
    if let Some(drawing) = pointed {
        return Rejection(json!({
            "code": "target_not_found",
            "message": format!("{given} is not a drawing ID of {sheet}; it seems to name {} (error.drawing, with its name and text to check), the ID the drawings and images commands take", id(drawing)),
            "drawing": summary(drawing),
        }))
        .into();
    }
    let mut error = json!({
        "code": "target_not_found",
        "message": format!("{sheet} has no drawing {given}; give the id of one of error.drawings, or the drawing a search hit of the shape's text gives"),
        "drawings": drawings.iter().take(LISTED).map(summary).collect::<Vec<_>>(),
    });
    if drawings.len() > LISTED {
        error["more_drawings"] = json!(drawings.len() - LISTED);
    }
    Rejection(error).into()
}

/// What a reader checks a drawing by: its ID, kind, name and the start of
/// its text.
fn summary(drawing: &Value) -> Value {
    let mut entry = json!({"id": drawing["id"], "kind": drawing["kind"], "name": drawing["name"]});
    if let Some(text) = drawing["text"].as_str().filter(|text| !text.is_empty()) {
        let mut shown: String = text.chars().take(40).collect();
        if shown.len() < text.len() {
            shown.push('…');
        }
        entry["text"] = json!(shown);
    }
    entry
}

/// The cells an anchor of the extraction covers, 1-based: its left column,
/// top row, right column and bottom row. A corner at a cell's top or left
/// edge does not reach into it; an anchor with one corner covers its cell.
fn covered(anchor: &Value) -> Option<[u64; 4]> {
    let from = &anchor["from"];
    let (left, top) = (from["col"].as_u64()? + 1, from["row"].as_u64()? + 1);
    let end = |name: &str, start: u64| match anchor["to"][name].as_u64() {
        Some(index) if anchor["to"][format!("{name}Off")].as_i64().unwrap_or(0) > 0 => {
            (index + 1).max(start)
        }
        Some(index) => index.max(start),
        None => start,
    };
    Some([left, top, end("col", left), end("row", top)])
}

/// `cells` as the sheet names them: `B3`, or `B3:F9`.
fn cells_name([left, top, right, bottom]: [u64; 4]) -> Result<String> {
    let cell = |column: u64, row: u64| -> Result<String> {
        Ok(format!(
            "{}{row}",
            excel::column_name(u32::try_from(column)?)?
        ))
    };
    Ok(if (left, top) == (right, bottom) {
        cell(left, top)?
    } else {
        format!("{}:{}", cell(left, top)?, cell(right, bottom)?)
    })
}

/// What the operations recorded last do to the drawings of the original on
/// `sheet`: `before` are the operations recorded until then and `after`
/// those with the last ones, as mappings.yml lists them. Gives the drawings
/// they delete with their cells (`deleted`, with the cells each covered),
/// those whose cells they make more or fewer (`resized`) and those they
/// move (`moved`), each with what it covers before and after, as the sheet
/// shows them; none when they leave every drawing where it is. Excel moves
/// and deletes the drawings so on writeback, which only the rendered images
/// would show otherwise.
pub(super) fn drawing_changes(
    sheets: &[Sheet],
    sheet: &str,
    before: &[Value],
    after: &[Value],
) -> Result<Option<Value>> {
    const CELLS_LISTED: usize = 10;
    let Some(source) = sheets.iter().find(|source| source["name"] == sheet) else {
        return Ok(None);
    };
    if source["drawings"].as_array().is_none_or(Vec::is_empty) {
        return Ok(None);
    }
    let state = |values: &[Value]| -> Result<_> {
        Ok((
            excel::parse_operations(values, sheets)?,
            excel::parse_place_operations(values, sheets)?,
            excel::parse_picture_operations(values, sheets)?,
        ))
    };
    let (operations_before, placements_before, pictures_before) = state(before)?;
    let (operations_after, placements_after, pictures_after) = state(after)?;
    let gone_before = deleted_drawings(
        source,
        &operations_before,
        &placements_before,
        &pictures_before,
    )?;
    let gone_after = deleted_drawings(
        source,
        &operations_after,
        &placements_after,
        &pictures_after,
    )?;
    let mut lists: [(&str, Vec<Value>); 3] =
        [("deleted", vec![]), ("resized", vec![]), ("moved", vec![])];
    for drawing in source["drawings"].as_array().into_iter().flatten() {
        let id = string(&drawing["id"])?;
        if !drawing["group"].is_null()
            || drawing["anchor"]["kind"] == "slide"
            || gone_before.contains(id)
        {
            continue;
        }
        let anchor = |operations, placements| {
            excel::drawing_anchor(sheet, id, &drawing["anchor"], operations, placements)
        };
        let Some(was) = anchor(&operations_before, &placements_before)?
            .as_ref()
            .and_then(covered)
        else {
            continue;
        };
        let mut entry = summary(drawing);
        if gone_after.contains(id) {
            entry["cells"] = json!(cells_name(was)?);
            lists[0].1.push(entry);
            continue;
        }
        let Some(is) = anchor(&operations_after, &placements_after)?
            .as_ref()
            .and_then(covered)
        else {
            continue;
        };
        if was == is {
            continue;
        }
        entry["cells"] = json!({"before": cells_name(was)?, "after": cells_name(is)?});
        let size = |[left, top, right, bottom]: [u64; 4]| (right - left, bottom - top);
        lists[if size(was) == size(is) { 2 } else { 1 }]
            .1
            .push(entry);
    }
    let mut changes = serde_json::Map::new();
    for (name, list) in lists {
        if list.len() > CELLS_LISTED {
            changes.insert(format!("more_{name}"), json!(list.len() - CELLS_LISTED));
        }
        if !list.is_empty() {
            changes.insert(
                name.to_owned(),
                json!(list.into_iter().take(CELLS_LISTED).collect::<Vec<_>>()),
            );
        }
    }
    Ok((!changes.is_empty()).then_some(Value::Object(changes)))
}

/// The warning for the drawings `changes` ([`drawing_changes`]) names as
/// deleted with the cells of the operation `operation` of `document`, which
/// tells how to keep one: none when it deletes none.
pub(super) fn deleted_drawings_warning(
    changes: &Value,
    document: &str,
    sheet: &str,
    operation: &str,
) -> Option<String> {
    let deleted = changes["deleted"]
        .as_array()
        .filter(|list| !list.is_empty())?;
    let names: Vec<String> = deleted
        .iter()
        .map(|drawing| {
            let id = drawing["id"].as_str().unwrap_or_default();
            match drawing["name"].as_str() {
                Some(name) => format!("{id} ({name})"),
                None => id.to_owned(),
            }
        })
        .collect();
    Some(format!(
        "the cells deleted take drawings {} with them (drawings.deleted), as Excel deletes what lies within deleted rows or columns and moves and sizes with its cells; if one is to stay, first set it to move without sizing ({}) or move it with --from and --to, then delete the cells ({} takes a recorded deletion back)",
        names.join(", "),
        suggest(
            "documents drawings place",
            &[document],
            &format!(
                "{} --drawing <its id> --placement oneCell --reason <why>",
                option("--sheet", sheet)
            )
        ),
        suggest("documents operations remove", &[document, operation], "")
    ))
}

pub(super) fn position(visual: &Value) -> (u64, u64) {
    let marker = &visual["anchor"]["from"];
    match (marker["row"].as_u64(), marker["col"].as_u64()) {
        (Some(row), Some(column)) => (row.saturating_add(1), column.saturating_add(1)),
        _ => (u64::MAX, u64::MAX),
    }
}

/// Checks the references of a page's element `metadata` to the visuals of its
/// layout `sheet`.
pub(super) fn validate_references(metadata: &[Meta], sheet: &Value) -> Result<()> {
    let visuals = sheet["visuals"]
        .as_object()
        .context("visual bindings missing")?;
    let bindings = super::elements::Bindings::of(sheet)?;
    let mut seen = BTreeSet::new();
    for element in metadata {
        if let Some(reference) = element["ref"].as_str() {
            let visual = visuals.get(reference).context("unknown visual reference")?;
            ensure!(
                element["id"] == reference && element["type"] == visual["kind"],
                "visual reference kind or identity mismatch"
            );
            ensure!(seen.insert(reference), "duplicate visual reference");
        }
        if let Some(reference) = element["visual"].as_str() {
            let visual = visuals
                .get(reference)
                .context("text references unknown visual")?;
            let (block, row, _) = bindings.get(string(&element["id"])?)?;
            ensure!(
                block == "shapes" && visual["text_key"] == row.as_str(),
                "visual text binding mismatch"
            );
        }
    }
    ensure!(
        seen.len() == visuals.len(),
        "visual reference coverage mismatch"
    );
    Ok(())
}
