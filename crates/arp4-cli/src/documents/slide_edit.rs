//! Slide insertion, deletion, moving and hiding on a PowerPoint document. Like
//! a row edit, the operation in mappings.yml and the content pages it adds or
//! removes change together, are validated like `check` before anything is
//! written, and replace the document's directory in one rename.
use super::sheet_edit::{base_changed, rejection};
use super::*;
use crate::document_source::{SlidePosition, is_shape_operation, slide_order};

pub enum SlideEditKind {
    /// A copy of slide `from`, with its notes page, placed next to a slide.
    Insert {
        from: String,
        position: SlidePosition,
    },
    /// A new slide made from a layout (its name or part), placed next to a slide.
    Add {
        layout: String,
        position: SlidePosition,
    },
    Delete {
        slide: String,
    },
    /// Slide `slide` placed next to another slide in the show order.
    Move {
        slide: String,
        position: SlidePosition,
    },
    /// Slide `slide` hidden from the slide show, or shown again.
    Visibility {
        slide: String,
        hidden: bool,
    },
}

pub struct SlideEdit {
    pub kind: SlideEditKind,
    pub id: Option<String>,
    pub reason: String,
    /// The content fingerprint the edit was planned against.
    pub base: Option<String>,
    pub dry_run: bool,
}

impl Store {
    /// Inserts a copy of a slide or deletes a slide of an adopted presentation,
    /// or of the proposal of `id`, recording the operation with the content
    /// pages it adds or removes.
    pub fn edit_slides(&self, id: &str, proposal: bool, edit: &SlideEdit) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false).map_err(|error| {
            rejection(
                "invalid_document",
                format!("the document fails check before the edit; fix that first: {error:#}"),
            )
        })?;
        if let Some(base) = &edit.base
            && *base != inspected.fingerprint
        {
            return Err(base_changed(&inspected));
        }
        let source_path = string(&inspected.meta["source"]["path"])?;
        if !Path::new(source_path).extension().is_some_and(|extension| {
            extension
                .to_str()
                .is_some_and(|e| crate::document_source::is_powerpoint(&e.to_ascii_lowercase()))
        }) {
            return Err(rejection(
                "unsupported_format",
                "slide edits apply to PowerPoint presentations (.pptx)",
            ));
        }
        if !inspected.source_current {
            return Err(rejection(
                "source_changed",
                "the original changed or is missing; re-import it before editing slides",
            ));
        }
        if edit.reason.trim().is_empty() {
            return Err(rejection("invalid_reason", "--reason must not be empty"));
        }
        let mappings_path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&mappings_path)?;
        let recorded = array(&mappings["operations"])?.clone();
        let op_id = match &edit.id {
            Some(op) => {
                identifier(op).map_err(|_| {
                    rejection(
                        "invalid_operation_id",
                        format!("--id {op} must match ^[a-zA-Z0-9][a-zA-Z0-9_-]*$"),
                    )
                })?;
                op.clone()
            }
            None => {
                let prefix = match edit.kind {
                    SlideEditKind::Insert { .. } => "add-slide",
                    SlideEditKind::Add { .. } => "new-slide",
                    SlideEditKind::Delete { .. } => "del-slide",
                    SlideEditKind::Move { .. } => "move-slide",
                    SlideEditKind::Visibility { hidden: true, .. } => "hide-slide",
                    SlideEditKind::Visibility { hidden: false, .. } => "show-slide",
                };
                next_operation_id(&recorded, prefix)
            }
        };
        let operation = match &edit.kind {
            SlideEditKind::Insert { from, position } => {
                let mut operation =
                    json!({"id":op_id,"kind":"insert_slide","from":from,"reason":edit.reason});
                match position {
                    SlidePosition::After(slide) => operation["after"] = json!(slide),
                    SlidePosition::Before(slide) => operation["before"] = json!(slide),
                }
                operation
            }
            SlideEditKind::Add { layout, position } => {
                // A layout is named by its part or by its name, if no other has it.
                let layouts = inspected.extraction["slide_layouts"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let matches: Vec<&Value> = layouts
                    .iter()
                    .filter(|l| l["part"] == layout.as_str() || l["name"] == layout.as_str())
                    .collect();
                let names = || {
                    layouts
                        .iter()
                        .filter_map(|l| {
                            Some(format!("{} ({})", l["name"].as_str()?, l["part"].as_str()?))
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let part = match matches.as_slice() {
                    [one] => string(&one["part"])?.to_owned(),
                    [] => {
                        return Err(rejection(
                            "invalid_layout",
                            format!(
                                "{layout} is not a slide layout of the presentation; the layouts are: {}",
                                names()
                            ),
                        ));
                    }
                    _ => {
                        return Err(rejection(
                            "invalid_layout",
                            format!(
                                "more than one layout is named {layout}; name it by its part: {}",
                                names()
                            ),
                        ));
                    }
                };
                let mut operation =
                    json!({"id":op_id,"kind":"add_slide","layout":part,"reason":edit.reason});
                match position {
                    SlidePosition::After(slide) => operation["after"] = json!(slide),
                    SlidePosition::Before(slide) => operation["before"] = json!(slide),
                }
                operation
            }
            SlideEditKind::Delete { slide } => {
                json!({"id":op_id,"kind":"delete_slide","slide":slide,"reason":edit.reason})
            }
            SlideEditKind::Move { slide, position } => {
                let mut operation =
                    json!({"id":op_id,"kind":"move_slide","slide":slide,"reason":edit.reason});
                match position {
                    SlidePosition::After(anchor) => operation["after"] = json!(anchor),
                    SlidePosition::Before(anchor) => operation["before"] = json!(anchor),
                }
                operation
            }
            SlideEditKind::Visibility { slide, hidden } => {
                json!({"id":op_id,"kind":"set_slide_visibility","slide":slide,"hidden":hidden,"reason":edit.reason})
            }
        };
        if let Some(existing) = recorded.iter().find(|o| o["id"] == op_id.as_str()) {
            if *existing == operation {
                return Ok(
                    json!({"state":"unchanged","operation":operation,"content":inspected.fingerprint}),
                );
            }
            return Err(Rejection(json!({"code":"operation_id_conflict","message":format!("operation {op_id} is already recorded with other settings; choose another --id, or omit --id to have one generated"),"recorded":existing})).into());
        }

        let sheets = &inspected.extraction.sheets;
        let prior = parse_slide_operations(&recorded, sheets)?;
        let mut values = recorded.clone();
        values.push(operation.clone());
        let operations = parse_slide_operations(&values, sheets)
            .map_err(|error| rejection("invalid_slide", format!("{error:#}")))?;
        let layouts = inspected.extraction["slide_layouts"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let before = slide_view(sheets, layouts, &prior)?;
        let after = slide_view(sheets, layouts, &operations)?;
        let page_of = |view: &[Sheet], name: &str| {
            view.iter()
                .find(|sheet| sheet["name"] == name)
                .and_then(|sheet| sheet["page"].as_str())
                .map(str::to_owned)
        };
        let file_of = |page: &str| inspected.page_files.get(page).cloned();
        let mut planned = Planned::new();
        let mut layout = identity::load(&dir, &inspected.extraction, &planned)?;
        let mut added = vec![];
        let mut removed = vec![];
        // The slide and its notes page, as the recorded operations leave them.
        let with_notes = |slide: &str| -> Result<Vec<String>> {
            let order = slide_order(sheets, &prior)?;
            let notes = order
                .into_iter()
                .find(|(name, _)| name == slide)
                .and_then(|(_, notes)| notes);
            Ok(std::iter::once(slide.to_owned()).chain(notes).collect())
        };
        // The shape operations recorded on a slide.
        let shape_operations = |slide: &str| -> Vec<String> {
            recorded
                .iter()
                .filter(|o| is_shape_operation(o) && o["slide"] == slide)
                .filter_map(|o| o["id"].as_str().map(str::to_owned))
                .collect()
        };
        // The row operations recorded on the pages of a slide.
        let row_operations = |pages: &[String]| -> Vec<String> {
            recorded
                .iter()
                .filter(|o| {
                    !is_slide_operation(o)
                        && o["sheet"]
                            .as_str()
                            .is_some_and(|sheet| pages.iter().any(|p| p == sheet))
                })
                .filter_map(|o| o["id"].as_str().map(str::to_owned))
                .collect()
        };
        let mut dropped = vec![];
        match &edit.kind {
            SlideEditKind::Insert { from, .. } => {
                // A copy is made of the slide as the original holds it, so its
                // content cannot hold the rows operations add to or take from it.
                let edited = row_operations(&with_notes(from)?);
                if !edited.is_empty() {
                    return Err(rejection(
                        "invalid_slide",
                        format!(
                            "{from} has row operations ({}); copy the slide before inserting or deleting its rows, or remove those operations",
                            edited.join(", ")
                        ),
                    ));
                }
                let shaped = shape_operations(from);
                if !shaped.is_empty() {
                    return Err(rejection(
                        "invalid_slide",
                        format!(
                            "{from} has shape operations ({}), which its copy would not have; take them back with documents operations remove, the last first, copy the slide and change the shapes on each slide, or apply them first",
                            shaped.join(", ")
                        ),
                    ));
                }
                // The copy takes the page's current values, edits included.
                for source in with_notes(from)? {
                    let name = if source == *from {
                        op_id.clone()
                    } else {
                        format!("notes-{op_id}")
                    };
                    let source_page = page_of(&before, &source).context("copied page missing")?;
                    let file = file_of(&source_page)
                        .with_context(|| format!("{source} has no content page {source_page}"))?;
                    let page_id = page_of(&after, &name).context("inserted page missing")?;
                    let mut page = read(&under(&dir, &file)?, Some("content"))?;
                    let copy = layout.sheet(&source_page)?.clone();
                    layout.sheets.insert(page_id.clone(), copy);
                    layout.sheet_mut(&page_id)?["name"] = json!(name);
                    page["page_id"] = json!(page_id);
                    page["title"] = json!(name);
                    let target = format!("content/{name}.yml");
                    if under(&dir, &target)?.exists() {
                        return Err(rejection(
                            "page_exists",
                            format!("{target} already exists; choose another --id"),
                        ));
                    }
                    self.check_record_paths(id, [target.as_str()], None)
                        .map_err(|error| rejection("path_too_long", format!("{error:#}")))?;
                    planned.insert(target.clone(), Some(elements::page_bytes(&page, &layout)?));
                    added.push(target);
                }
            }
            SlideEditKind::Delete { slide } => {
                let names = with_notes(slide)?;
                // Changes to the rows and shapes of a deleted slide go with it.
                dropped = row_operations(&names);
                dropped.extend(shape_operations(slide));
                values.retain(|o| {
                    !o["id"]
                        .as_str()
                        .is_some_and(|id| dropped.iter().any(|d| d == id))
                });
                let gone: BTreeSet<String> = names
                    .iter()
                    .filter_map(|name| page_of(&before, name))
                    .collect();
                for page in &gone {
                    layout.sheets.remove(page);
                    if let Some(file) = file_of(page) {
                        planned.insert(file.clone(), None);
                        removed.push(file);
                    }
                }
                let kept = |value: &Value| !gone.contains(value.as_str().unwrap_or(""));
                let entries = array(&mappings["entries"])?
                    .iter()
                    .filter(|e| kept(&e["page"]))
                    .cloned()
                    .collect::<Vec<_>>();
                mappings["entries"] = json!(entries);
                let omissions = array(&mappings["omissions"])?
                    .iter()
                    .filter(|o| {
                        !o["target"]["sheet"]
                            .as_str()
                            .is_some_and(|sheet| names.iter().any(|name| name == sheet))
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                mappings["omissions"] = json!(omissions);
            }
            SlideEditKind::Add { .. } => {
                // The new slide's page holds the text of its empty placeholders.
                let page_id = page_of(&after, &op_id).context("added page missing")?;
                let sheet = after
                    .iter()
                    .find(|sheet| sheet["name"] == op_id.as_str())
                    .context("added page missing")?;
                let target = format!("content/{op_id}.yml");
                if under(&dir, &target)?.exists() {
                    return Err(rejection(
                        "page_exists",
                        format!("{target} already exists; choose another --id"),
                    ));
                }
                self.check_record_paths(id, [target.as_str()], None)
                    .map_err(|error| rejection("path_too_long", format!("{error:#}")))?;
                let note = array(&inspected.extraction["findings"])?
                    .iter()
                    .find(|f| f["code"] == "R001")
                    .map(|f| f["message"].clone())
                    .unwrap_or(json!(""));
                let mut rows = json!({});
                let mut fonts = json!({});
                let mut table = elements::Fonts::default();
                for cell in &sheet.cells {
                    let (_, row) = crate::excel::coordinate(cell.address())?;
                    rows[format!("r{row}")]["A"] = cell.value().to_json();
                    let font = crate::extraction::font(sheet, cell)?;
                    if !font.is_null() {
                        fonts["table-1"][format!("r{row}")]["A"] = table.add(font);
                    }
                }
                let mut blocks =
                    json!({"extraction-notes":{"title":"未抽出・注意事項","text":note}});
                if rows.as_object().is_some_and(|rows| !rows.is_empty()) {
                    blocks["table-1"] = json!({"title":"本文","rows":rows});
                }
                layout
                    .sheets
                    .insert(page_id.clone(), identity::initial_sheet(sheet)?);
                identity::check_axes(&layout)?;
                let mut page = json!({"schema_version":identity::GRID_VERSION,"page_id":page_id,"title":op_id,"blocks":blocks,"fonts":fonts});
                page[elements::FONT_TABLE] = Value::Array(table.list);
                let page = elements::encode(page, &mut layout, None)?;
                planned.insert(
                    target.clone(),
                    Some(elements::content_bytes(&page, &layout)?),
                );
                added.push(target);
            }
            // The slide keeps its pages; only the presentation changes.
            SlideEditKind::Move { .. } | SlideEditKind::Visibility { .. } => {}
        }
        mappings["operations"] = Value::Array(values.clone());
        planned.insert(
            "mappings.yml".to_owned(),
            Some(stored_mappings(&mappings_path, &mappings)?),
        );
        planned.insert(
            "layout.yml".into(),
            Some(identity::stored(layout, &inspected.extraction)?),
        );
        Source::open(&under(&self.root, source_path)?)?
            .ensure_slide_edits_supported(&values)
            .map_err(|error| rejection("structural_edit_unsupported", format!("{error:#}")))?;
        self.try_slides(&dir, source_path, &values)
            .map_err(|error| rejection("structural_edit_unsupported", format!("{error:#}")))?;
        let result = self
            .inspect_with(&dir, false, &planned)
            .map_err(|error| rejection("validation_failed", format!("{error:#}")))?;
        let order = slide_order(sheets, &operations)?;
        let mut report = json!({
            "operation":operation,
            "added_pages":added,
            "removed_pages":removed,
            "slides":order.iter().map(|(slide, _)| slide).collect::<Vec<_>>(),
        });
        if !dropped.is_empty() {
            report["dropped_operations"] = json!(dropped);
        }
        if edit.dry_run {
            report["state"] = json!("planned");
            report["content"] = json!(result.fingerprint);
            return Ok(report);
        }
        self.commit(&dir, &planned, &inspected.fingerprint)?;
        report["state"] = json!("written");
        report["content"] = json!(result.fingerprint);
        // The written content was inspected above; its status is made from
        // that inspection rather than by inspecting the document again.
        let row = self.state_of(id, &dir, Ok(result));
        self.remember_state(id, &dir, &row);
        Ok(report)
    }
}
