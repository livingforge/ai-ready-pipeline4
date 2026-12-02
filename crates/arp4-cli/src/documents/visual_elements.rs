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
            ensure!(visuals.get(&id).is_none(), "duplicate visual ID");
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
