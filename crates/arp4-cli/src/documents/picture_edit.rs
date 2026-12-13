//! A picture of an Excel worksheet showing another image (`replace_image`)
//! or a drawing object taken away (`delete_drawing`), recorded after a
//! trial write of every pending change. The object is one of the original,
//! named by its extraction ID; a picture keeps its place, size, crop and
//! rotation, and a shape taken away takes its text out of the content.
use super::format_edit::SheetOperation;
use super::sheet_edit::rejection;
use super::*;

pub struct PictureRequest {
    pub sheet: String,
    /// The picture's extraction ID, `<drawing part>#<cNvPr id>`.
    pub drawing: String,
    /// The image it shows from now on, assets/<file>.png in the document
    /// folder; none to take the picture away.
    pub asset: Option<String>,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
}

/// The width and height a PNG file states, in pixels.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let header = bytes
        .strip_prefix(b"\x89PNG\r\n\x1a\n")?
        .get(4..16)?
        .strip_prefix(b"IHDR")?;
    let number = |at: usize| Some(u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?));
    Some((number(0)?, number(4)?))
}

impl Store {
    /// Records the image a picture of an adopted workbook, or of the
    /// proposal of `id`, shows from now on, or that the picture is taken
    /// away. The report of a replacement names the image replaced and
    /// tells when the new one has other proportions, which the picture's
    /// frame stretches it to.
    pub fn edit_picture(&self, id: &str, proposal: bool, edit: &PictureRequest) -> Result<Value> {
        let header = SheetOperation {
            sheet: &edit.sheet,
            kind: if edit.asset.is_some() {
                "replace_image"
            } else {
                "delete_drawing"
            },
            prefix: if edit.asset.is_some() {
                "replace-image"
            } else {
                "delete-drawing"
            },
            id: edit.id.as_deref(),
            reason: &edit.reason,
            base: edit.base.as_deref(),
            dry_run: edit.dry_run,
        };
        let dir = if proposal {
            self.proposal(id)?
        } else {
            self.document(id)?
        };
        let mut images = json!({});
        let settings = |inspected: &Inspection, operation: &mut Value| -> Result<()> {
            let values = array(&inspected.mappings["operations"]).map_or(&[][..], Vec::as_slice);
            let sheets = &inspected.extraction.sheets;
            let source = sheets
                .iter()
                .find(|sheet| sheet["name"] == edit.sheet.as_str());
            let drawings = source
                .and_then(|sheet| sheet["drawings"].as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let drawing = drawings.iter().find(|d| d["id"] == edit.drawing.as_str());
            let (Some(source), Some(drawing)) = (source, drawing) else {
                return Err(super::visual_elements::drawing_not_found(
                    &edit.sheet,
                    &edit.drawing,
                    drawings,
                ));
            };
            if edit.asset.is_some() && drawing["kind"] != "picture" {
                return Err(rejection(
                    "invalid_operation",
                    format!(
                        "drawing {} is a {}, not a picture; an image is given to a picture",
                        edit.drawing,
                        drawing["kind"].as_str().unwrap_or("drawing")
                    ),
                ));
            }
            let pictures = excel::parse_picture_operations(values, sheets)?;
            let gone = super::visual_elements::deleted_drawings(
                source,
                &excel::parse_operations(values, sheets)?,
                &excel::parse_place_operations(values, sheets)?,
                &pictures,
            )?;
            if edit.asset.is_none() {
                let drawings = source["drawings"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                // What goes: the object, and what its group holds.
                let mut going = BTreeSet::from([edit.drawing.as_str()]);
                let mut grew = true;
                while grew {
                    grew = false;
                    for member in drawings {
                        if let (Some(group), Some(member)) =
                            (member["group"].as_str(), member["id"].as_str())
                            && going.contains(group)
                        {
                            grew |= going.insert(member);
                        }
                    }
                }
                // A chart draws from parts and names of its own, and a
                // control is bound to a cell: Excel takes those apart.
                if let Some(kept) = drawings.iter().find(|d| {
                    d["id"].as_str().is_some_and(|id| going.contains(id))
                        && (d["chart_part"].is_string() || !d["control"].is_null())
                }) {
                    return Err(rejection(
                        "invalid_operation",
                        format!(
                            "drawing {} is a chart or a form control{}; delete it in Excel and re-import",
                            kept["id"].as_str().unwrap_or_default(),
                            if kept["id"] == edit.drawing.as_str() {
                                ""
                            } else {
                                ", which the group holds"
                            }
                        ),
                    ));
                }
                // A connector left joined to nothing would point at a shape
                // that is gone.
                let joined: Vec<&str> = drawings
                    .iter()
                    .filter(|connector| {
                        connector["connections"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|end| end["target"].as_str())
                            .any(|target| going.contains(target))
                    })
                    .filter_map(|connector| connector["id"].as_str())
                    .filter(|id| !going.contains(id) && !gone.contains(id))
                    .collect();
                if !joined.is_empty() {
                    return Err(Rejection(json!({"code":"invalid_operation","message":format!("connectors {} are joined to drawing {}; delete them first with documents drawings delete", joined.join(", "), edit.drawing),"joined_connectors":joined})).into());
                }
            }
            if gone.contains(edit.drawing.as_str()) {
                return Err(Rejection(json!({"code":"target_not_found","message":format!("drawing {} is deleted by a recorded operation: it goes with the rows or columns a deletion takes, or documents drawings delete took it; take that operation back (documents operations remove) first",edit.drawing)})).into());
            }
            operation["drawing"] = json!(edit.drawing);
            let Some(asset) = &edit.asset else {
                return Ok(());
            };
            operation["asset"] = json!(asset);
            let new = self
                .image_assets(&dir, std::slice::from_ref(asset))
                .map_err(|error| rejection("invalid_asset", format!("{error:#}")))?;
            let size =
                |size: Option<(u32, u32)>| size.map(|(width, height)| json!([width, height]));
            let new_size = new.get(asset).and_then(|bytes| png_size(bytes));
            images["image"] = json!({"asset":asset,"size":size(new_size)});
            // The image shown until now: the last a recorded operation gave
            // the picture, else the original's.
            let shown = pictures
                .iter()
                .rev()
                .find(|picture| picture.drawing == edit.drawing)
                .and_then(|picture| picture.asset.clone())
                .or_else(|| {
                    drawing["image"]["asset"]
                        .as_str()
                        .map(|name| format!("assets/{name}"))
                });
            if let Some(shown) = shown {
                let old_size = self
                    .logical(&dir)?
                    .get(&shown)
                    .and_then(|path| fs::read(path).ok())
                    .and_then(|bytes| png_size(&bytes));
                images["replaced"] = json!({"asset":shown,"size":size(old_size)});
                if let (Some((w, h)), Some((old_w, old_h))) = (new_size, old_size)
                    && h > 0
                    && old_h > 0
                {
                    let (ratio, old_ratio) = (
                        f64::from(w) / f64::from(h),
                        f64::from(old_w) / f64::from(old_h),
                    );
                    if (ratio / old_ratio - 1.0).abs() > 0.01 {
                        images["stretched"] = json!(true);
                    }
                }
            }
            Ok(())
        };
        let mut report = self.record_sheet_operation(
            id,
            proposal,
            &header,
            settings,
            |values, inspected| {
                excel::parse_picture_operations(values, &inspected.extraction.sheets).map(|_| ())
            },
            |dir, inspected, values, planned| {
                self.pictured_content(dir, inspected, values, &edit.sheet, planned)
            },
        )?;
        if let (Value::Object(images), Some(report)) = (images, report.as_object_mut()) {
            report.extend(images);
        }
        Ok(report)
    }

    /// Writes into `planned` the content page of `sheet` as the picture
    /// operations among `values` leave its pictures: a picture taken away
    /// leaves the page, and one showing another image is written with that
    /// image and without what was read of the one it replaces.
    fn pictured_content(
        &self,
        dir: &Path,
        inspected: &Inspection,
        values: &[Value],
        sheet: &str,
        planned: &mut Planned,
    ) -> Result<Value> {
        let extraction = &inspected.extraction;
        let sheets = &extraction.sheets;
        let index = sheets
            .iter()
            .position(|s| s["name"] == sheet)
            .context("no such worksheet")?;
        let page_id = identity::page_id(&sheets[index].fields, index);
        let Some(page_name) = inspected.page_files.get(&page_id).cloned() else {
            return Ok(json!({}));
        };
        let mut layout = identity::load(dir, extraction, &Planned::new())?;
        let mut page = self.read_content_grid_with(dir, &page_name, extraction, &layout)?;
        // The texts of the shapes the operation takes away leave the page.
        let structural = excel::parse_operations(values, sheets)?;
        let placements = excel::parse_place_operations(values, sheets)?;
        let deleted = |values: &[Value]| -> Result<BTreeSet<&str>> {
            super::visual_elements::deleted_drawings(
                &sheets[index],
                &structural,
                &placements,
                &excel::parse_picture_operations(values, sheets)?,
            )
        };
        let (before, after) = (deleted(&values[..values.len() - 1])?, deleted(values)?);
        let texts = super::mapping::shape_texts(&sheets[index].fields)?;
        let taken: Vec<(&str, &Value)> = texts
            .iter()
            .filter(|(_, drawing)| {
                drawing["id"]
                    .as_str()
                    .is_some_and(|id| after.contains(id) && !before.contains(id))
            })
            .map(|(key, drawing)| (key.as_str(), *drawing))
            .collect();
        let mut report = json!({});
        if !taken.is_empty() {
            let places: foldhash::HashSet<(&str, &str, &str)> = taken
                .iter()
                .map(|(key, _)| ("shapes", *key, "text"))
                .collect();
            page.remove_all(&places);
            report["deleted_text"] = taken
                .iter()
                .map(|(_, drawing)| json!({"drawing":drawing["id"],"text":drawing["text"]}))
                .collect();
        }
        layout.pictures = std::sync::Arc::new(excel::parse_picture_operations(values, sheets)?);
        identity::arrange(&mut layout, extraction, &structural)?;
        let groups = elements::metadata_groups(&layout.sheet(&page_id)?.metadata)?;
        let body = elements::encode_runtime(page, &mut layout, Some(groups))?;
        planned.insert(page_name, Some(elements::content_bytes(&body, &layout)?));
        planned.insert(
            "layout.yml".into(),
            Some(identity::stored(layout, extraction)?),
        );
        Ok(report)
    }
}
