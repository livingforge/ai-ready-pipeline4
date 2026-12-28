//! Listing the pending operations of a document and taking one back. The
//! operation leaves mappings.yml with what it did to the content: the values
//! of the rows, columns and slides it inserted leave the content pages, and
//! those it deleted come back from the extraction. Like an edit, the result
//! is validated like `check` before anything is written.
use super::sheet_edit::{base_changed, rejection};
use super::*;
use crate::document_source::{FailedOperation, is_presentation_operation, slide_order};

/// The kinds of operation that place rows, columns, pictures, formats,
/// links, notes and rules on a sheet by positions the operations before them
/// leave.
const POSITIONED: [&str; 21] = [
    "make_table",
    "copy_cells",
    "set_link",
    "clear_links",
    "set_note",
    "clear_notes",
    "set_validation",
    "clear_validations",
    "add_conditional_format",
    "clear_conditional_formats",
    "insert_rows",
    "delete_rows",
    "insert_cells",
    "delete_cells",
    "insert_columns",
    "delete_columns",
    "move_columns",
    "add_image",
    "add_drawing",
    "format_cells",
    "place_drawing",
];

/// The IDs of the operations of `recorded` that depend on the one at
/// `index`: a later operation placing rows, columns or pictures on its sheet
/// by positions it leaves, and any naming what it adds, by its ID.
fn dependents(recorded: &[Value], index: usize) -> Vec<String> {
    let operation = &recorded[index];
    let id = operation["id"].as_str().unwrap_or_default();
    let mut names = vec![id.to_owned(), format!("notes-{id}")];
    // A sheet added is named by its name.
    if excel::is_sheet_operation(operation)
        && let Some(name) = operation["name"].as_str()
    {
        names.push(name.to_owned());
    }
    let positioned = |o: &Value| {
        o["kind"]
            .as_str()
            .is_some_and(|kind| POSITIONED.contains(&kind))
            && !is_presentation_operation(o)
    };
    recorded
        .iter()
        .enumerate()
        .filter(|&(at, other)| {
            if at == index {
                return false;
            }
            let after_on_sheet = at > index
                && positioned(operation)
                && positioned(other)
                && other["sheet"] == operation["sheet"];
            let naming = other.as_object().is_some_and(|fields| {
                fields
                    .iter()
                    .filter(|(key, _)| {
                        !matches!(
                            key.as_str(),
                            "id" | "kind" | "reason" | "name" | "text" | "description"
                        )
                    })
                    // A connector names the shapes at its ends.
                    .flat_map(|(_, value)| [value, &value["shape"]])
                    .any(|value| {
                        value
                            .as_str()
                            .is_some_and(|text| names.iter().any(|n| n == text))
                    })
            });
            after_on_sheet || naming
        })
        .filter_map(|(_, other)| other["id"].as_str().map(str::to_owned))
        .collect()
}

impl Store {
    /// The pending operations of an adopted document, or of the proposal of
    /// `id`, in the order apply writes them.
    pub fn operations(&self, id: &str, proposal: bool) -> Result<Vec<Value>> {
        let dir = self.structure_dir(id, proposal)?;
        Ok(array(&read_mappings(&dir.join("mappings.yml"))?["operations"])?.clone())
    }

    /// Takes the pending operation `operation` of an adopted document, or of
    /// the proposal of `id`, back with what it did to the content.
    pub fn remove_operation(
        &self,
        id: &str,
        proposal: bool,
        operation: &str,
        base: Option<&str>,
        dry_run: bool,
    ) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false).map_err(|error| {
            rejection(
                "invalid_document",
                format!("the document fails check before the edit; fix that first: {error:#}"),
            )
        })?;
        if base.is_some_and(|base| base != inspected.fingerprint) {
            return Err(base_changed(&inspected));
        }
        // An operation is taken back on the extraction the document was made
        // of, so an original changed since does not keep it: import takes
        // that original only once no operation is pending.
        let extraction = &inspected.extraction;
        let mappings_path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&mappings_path)?;
        let recorded = array(&mappings["operations"])?.clone();
        let Some(index) = recorded.iter().position(|o| o["id"] == operation) else {
            let ids: Vec<&Value> = recorded.iter().map(|o| &o["id"]).collect();
            return Err(Rejection(json!({"code":"operation_not_found","message":format!("{id} has no pending operation {operation}"),"operations":ids})).into());
        };
        let removed = recorded[index].clone();
        let dependents = dependents(&recorded, index);
        if !dependents.is_empty() {
            return Err(Rejection(json!({"code":"operation_has_dependents","message":format!("operations {} depend on {operation}; remove them first, the last first", dependents.join(", ")),"dependents":dependents})).into());
        }
        let mut remaining = recorded.clone();
        remaining.remove(index);
        mappings["operations"] = Value::Array(remaining.clone());
        // A sheet taken back leaves the sheets of the extraction.
        let without;
        let extraction = if excel::is_sheet_operation(&removed) {
            without = operated_extraction(
                inspected.original_extraction(),
                &Value::Array(remaining.clone()),
            )?
            .into_owned();
            &without
        } else {
            extraction
        };
        let kind = string(&removed["kind"])?;
        // The value edits of what the operation added go with it.
        let pages = [operation.to_owned(), format!("notes-{operation}")];
        let added = |edit: &Value| -> bool {
            let sheet = edit["sheet"].as_str().unwrap_or_default();
            match kind {
                "insert_slide" | "add_slide" => pages.iter().any(|page| page == sheet),
                "add_sheet" | "copy_sheet" => removed["name"] == sheet,
                "insert_rows" | "insert_columns" => {
                    removed["sheet"] == sheet
                        && edit["element"]
                            .as_str()
                            .and_then(elements::cell_axes)
                            .is_some_and(|(row, column)| {
                                [row, column].iter().any(|key| {
                                    key.strip_prefix(&format!("{operation}-"))
                                        .is_some_and(|n| n.parse::<u32>().is_ok())
                                })
                            })
                }
                _ => false,
            }
        };
        super::mapping::drop_value_edits(&mut mappings["value_edits"], added);
        let sheets = &extraction.sheets;
        let before = operated_extraction(extraction, &Value::Array(recorded.clone()))?;
        let after = operated_extraction(extraction, &Value::Array(remaining.clone()))?;
        let page_of = |view: &Extraction, name: &str| -> Result<Option<(usize, String)>> {
            Ok(view
                .sheets
                .iter()
                .enumerate()
                .find(|(_, sheet)| sheet["name"] == name)
                .map(|(i, sheet)| (i, identity::page_id(&sheet.fields, i))))
        };
        // The stored layout without what the operation added to it.
        let mut stored = read(&dir.join("layout.yml"), Some("document-layout"))?;
        if let Some(history) = stored.get_mut("history").and_then(Value::as_array_mut) {
            history.retain(|record| record["id"] != operation);
        }
        // The formulas given to the cells an insertion added go with them.
        if matches!(kind, "insert_rows" | "insert_columns") {
            let prefix = format!("{operation}-");
            let added = |identity: &Value| {
                identity
                    .as_str()
                    .and_then(|id| id.strip_prefix(&prefix))
                    .is_some_and(|n| n.parse::<u32>().is_ok())
            };
            for sheet in stored["sheets"]
                .as_object_mut()
                .into_iter()
                .flat_map(|sheets| sheets.values_mut())
            {
                if let Some(formulas) = sheet.get_mut("formulas").and_then(Value::as_object_mut) {
                    formulas
                        .retain(|_, target| !added(&target["row"]) && !added(&target["column"]));
                }
            }
        }
        // A formula written as the cells stand after an operation recorded
        // after this one would read other cells without it; those written
        // after this one are taken back with it, below.
        let position = |name: &str| recorded.iter().position(|o| o["id"] == name);
        for (page, sheet) in stored["sheets"].as_object().into_iter().flatten() {
            let frames = sheet["formulas"]
                .as_object()
                .into_iter()
                .flat_map(|f| f.values())
                .filter_map(|target| target["written_after"].as_str());
            for frame in frames {
                if position(frame).is_some_and(|at| at > index) {
                    return Err(Rejection(json!({"code":"operation_has_dependents","message":format!("formulas of {page} copied or moved after {operation} are written as the cells stand after {frame}; clear them with documents values first"),"dependents":[frame]})).into());
                }
            }
        }
        let mut planned = Planned::new();
        let mut removed_pages = vec![];
        let mut restored_pages = vec![];
        let added_pages = match kind {
            "insert_slide" | "add_slide" => {
                vec![operation.to_owned(), format!("notes-{operation}")]
            }
            "add_sheet" | "copy_sheet" => vec![string(&removed["name"])?.to_owned()],
            _ => vec![],
        };
        if !added_pages.is_empty() {
            for name in added_pages {
                let Some((_, page)) = page_of(&before, &name)? else {
                    continue;
                };
                stored["sheets"]
                    .as_object_mut()
                    .context("layout sheets missing")?
                    .remove(&page);
                if let Some(file) = inspected.page_files.get(&page) {
                    planned.insert(file.clone(), None);
                    removed_pages.push(file.clone());
                }
            }
        }
        planned.insert(
            "layout.yml".into(),
            Some(serialized(Path::new("layout.yml"), &stored)?),
        );
        planned.insert(
            "mappings.yml".into(),
            Some(stored_mappings(&mappings_path, &mappings)?),
        );
        // A deleted slide's pages are not in the stored layout, which is read
        // as it stands and given them.
        let mut layout = if matches!(kind, "delete_slide" | "delete_sheet") {
            identity::load(&dir, extraction, &Planned::new())?
        } else {
            identity::load(&dir, extraction, &planned)?
        };
        // The pages of a deleted slide and its notes come back as import makes
        // them, by their names and the places of their pages.
        let mut slide_pages = vec![];
        if kind == "delete_sheet" {
            let name = string(&removed["sheet"])?;
            if let Some((index, page)) = page_of(&after, name)? {
                layout
                    .sheets
                    .insert(page.clone(), identity::initial_sheet(&after.sheets[index])?);
                slide_pages.push((name.to_owned(), index, page));
            }
            let operations = excel::parse_operations(&remaining, &after.sheets)?;
            elements::geometry(&mut layout, &after, &operations)?;
        }
        if kind == "delete_slide" {
            let slide = string(&removed["slide"])?;
            let order = slide_order(
                sheets,
                &crate::document_source::parse_slide_operations(&remaining, sheets)?,
            )?;
            let notes = order
                .into_iter()
                .find(|(name, _)| name == slide)
                .and_then(|(_, notes)| notes);
            for name in std::iter::once(slide.to_owned()).chain(notes) {
                if let Some((index, page)) = page_of(&after, &name)? {
                    layout
                        .sheets
                        .insert(page.clone(), identity::initial_sheet(&after.sheets[index])?);
                    slide_pages.push((name, index, page));
                }
            }
            let operations = excel::parse_operations(&remaining, &after.sheets)?;
            elements::geometry(&mut layout, &after, &operations)?;
        }
        // The interpretation of the extraction, which places cells that come
        // back in the tables they were in.
        let interpreted = match self.recorded_interpretation(&inspected)? {
            Some((structure, _)) => Some(elements::interpreted_groups(
                &layout,
                extraction,
                &structure.elements,
            )?),
            None => None,
        };
        // The groups of the pages cells come back to, by page.
        let mut page_groups: BTreeMap<String, elements::Groups> = BTreeMap::new();
        let mut pages: BTreeMap<String, Value> = BTreeMap::new();
        let mut removed_values = 0;
        let mut restored_values = 0;
        // What comes back from the extraction: the cells of a page by block,
        // row and column, or every value of a page (none listed).
        let mut restored: Vec<Restored> = vec![];
        match kind {
            "insert_rows" | "insert_columns" | "delete_rows" | "delete_columns" => {
                let sheet = string(&removed["sheet"])?;
                let (_, page) = page_of(&before, sheet)?.context("operation sheet missing")?;
                let file = inspected
                    .page_files
                    .get(&page)
                    .context("operation sheet has no content page")?
                    .clone();
                let mut content = self.read_content(&dir, &file, extraction)?;
                let rows = kind.ends_with("_rows");
                // The IDs of the cells that come back.
                let mut returned: Vec<String> = vec![];
                if kind.starts_with("insert_") {
                    let prefix = format!("{operation}-");
                    let inserted = |key: &str| {
                        key.strip_prefix(&prefix)
                            .is_some_and(|n| n.parse::<u32>().is_ok())
                    };
                    // The formulas given to the cells it inserted leave with them.
                    let places = identity::formula_places(&identity::load(
                        &dir,
                        extraction,
                        &Planned::new(),
                    )?)?;
                    if let Some(formulas) = content
                        .pointer_mut("/blocks/formulas/rows")
                        .and_then(Value::as_object_mut)
                    {
                        let before = formulas.len();
                        formulas.retain(|key, _| {
                            !places
                                .get(&page)
                                .and_then(|places| places.get(key))
                                .is_some_and(|(row, column, _)| inserted(row) || inserted(column))
                        });
                        removed_values += before - formulas.len();
                    }
                    // The values and their fonts, by row then column.
                    for (pointer, counted) in
                        [("/blocks/table-1/rows", true), ("/fonts/table-1", false)]
                    {
                        let Some(grid) =
                            content.pointer_mut(pointer).and_then(Value::as_object_mut)
                        else {
                            continue;
                        };
                        let before: usize = grid
                            .values()
                            .map(|values| values.as_object().map_or(0, |v| v.len()))
                            .sum();
                        if rows {
                            grid.retain(|key, _| !inserted(key));
                        } else {
                            for values in grid.values_mut() {
                                if let Some(values) = values.as_object_mut() {
                                    values.retain(|column, _| !inserted(column));
                                }
                            }
                            grid.retain(|_, values| {
                                values.as_object().is_none_or(|v| !v.is_empty())
                            });
                        }
                        if counted {
                            let left: usize = grid
                                .values()
                                .map(|values| values.as_object().map_or(0, |v| v.len()))
                                .sum();
                            removed_values += before - left;
                        }
                    }
                } else {
                    let own = |values: &[Value]| -> Result<Vec<excel::StructuralOperation>> {
                        Ok(excel::parse_operations(values, &before.sheets)?
                            .into_iter()
                            .filter(|o| o.sheet == sheet)
                            .collect())
                    };
                    let with = own(&recorded)?;
                    let without = own(&remaining)?;
                    let source = before
                        .sheets
                        .iter()
                        .find(|s| s["name"] == sheet)
                        .context("operation sheet missing")?;
                    let layout_sheet = layout.sheet_mut(&page)?;
                    // Each row and column is placed and named once, not for
                    // every cell in it; the loop adds formulas, not rows or
                    // columns.
                    let (with_map, without_map) = (
                        excel::CoordinateMap::new(&with),
                        excel::CoordinateMap::new(&without),
                    );
                    let identities = ["rows", "columns"]
                        .map(|axis| identity::key_identities(layout_sheet, axis));
                    let identity = |axis: usize, key: &str| identities[axis].get(key).cloned();
                    let mut cells = vec![];
                    let mut slots = BTreeSet::new();
                    for cell in &source.cells {
                        let address = cell.address();
                        if with_map.map(sheet, address)?.is_some()
                            || without_map.map(sheet, address)?.is_none()
                        {
                            continue;
                        }
                        let (column, row) = excel::coordinate(address)?;
                        let (row, column) = (format!("r{row}"), excel::column_name(column)?);
                        let font = crate::extraction::font(source, cell)?;
                        if cell.kind() == CellKind::Formula {
                            let field = cell.id();
                            let formula = cell.formula().context("formula cell without formula")?;
                            content["blocks"]["formulas"]["rows"][field]["formula"] =
                                json!(format!("={formula}"));
                            if content["blocks"]["formulas"]["title"].is_null() {
                                content["blocks"]["formulas"]["title"] = json!("数式原文");
                            }
                            if !font.is_null() {
                                elements::set_grid_font(
                                    &mut content,
                                    "formulas",
                                    field,
                                    "formula",
                                    font.clone(),
                                );
                            }
                            // The cell takes its formula identity back.
                            let (Some(row_id), Some(column_id)) =
                                (identity(0, &row), identity(1, &column))
                            else {
                                bail!(
                                    "{sheet}!{address} has no row or column identity to come back to"
                                );
                            };
                            let formulas = layout_sheet["formulas"]
                                .as_object_mut()
                                .context("layout formulas missing")?;
                            let identity = if formulas.contains_key(field) {
                                elements::token("formula", &[&row_id, &column_id])
                            } else {
                                field.to_owned()
                            };
                            formulas.insert(identity, json!({"row":row_id,"column":column_id}));
                        } else {
                            content["blocks"]["table-1"]["rows"][&row][&column] =
                                cell.value().to_json();
                            if content["blocks"]["table-1"]["title"].is_null() {
                                content["blocks"]["table-1"]["title"] = json!("本文");
                            }
                            if !font.is_null() {
                                elements::set_grid_font(
                                    &mut content,
                                    "table-1",
                                    &row,
                                    &column,
                                    font.clone(),
                                );
                            }
                        }
                        if cell.kind() == CellKind::Formula {
                            slots.insert((
                                "formulas".to_owned(),
                                cell.id().to_string(),
                                "formula".to_owned(),
                            ));
                        } else {
                            slots.insert(("table-1".to_owned(), row.clone(), column.clone()));
                        }
                        cells.push((row, column));
                        restored_values += 1;
                    }
                    // The texts of the drawings it deleted with their cells.
                    let placed_with = excel::parse_place_operations(&recorded, &before.sheets)?;
                    let placed_without = excel::parse_place_operations(&remaining, &after.sheets)?;
                    let pictures_with = excel::parse_picture_operations(&recorded, &before.sheets)?;
                    let pictures_without =
                        excel::parse_picture_operations(&remaining, &after.sheets)?;
                    let deleted_with = super::visual_elements::deleted_drawings(
                        source,
                        &with,
                        &placed_with,
                        &pictures_with,
                    )?;
                    let deleted_without = super::visual_elements::deleted_drawings(
                        source,
                        &without,
                        &placed_without,
                        &pictures_without,
                    )?;
                    for (key, drawing) in super::mapping::shape_texts(&source.fields)? {
                        let id = string(&drawing["id"])?;
                        if !deleted_with.contains(id) || deleted_without.contains(id) {
                            continue;
                        }
                        content["blocks"]["shapes"]["rows"][&key]["text"] = drawing["text"].clone();
                        if content["blocks"]["shapes"]["title"].is_null() {
                            content["blocks"]["shapes"]["title"] = json!("図形の文字");
                        }
                        if let Some(font) = drawing.get("font") {
                            elements::set_grid_font(
                                &mut content,
                                "shapes",
                                &key,
                                "text",
                                font.clone(),
                            );
                        }
                        slots.insert(("shapes".to_owned(), key, "text".to_owned()));
                        restored_values += 1;
                    }
                    let ids: Vec<String> = cells
                        .iter()
                        .filter_map(|(row, column)| {
                            Some(elements::cell_id(&identity(0, row)?, &identity(1, column)?))
                        })
                        .collect();
                    returned = ids;
                    restored.push(Restored {
                        file: file.clone(),
                        sheet: sheet.to_owned(),
                        page: page.clone(),
                        slots: Some(slots),
                    });
                }
                if let Some(classified) = interpreted.as_ref().and_then(|c| c.get(&page)) {
                    let mut groups = elements::metadata_groups(&layout.sheet(&page)?.metadata)?;
                    // The operation may have cost the cells it left their
                    // headings, as a heading row deleted or a column inserted
                    // across it does: they are again what the interpretation
                    // makes them. Cells shifted are no longer where it has
                    // them, and keep the tables carried with them.
                    let shifted = remaining.iter().any(|o| {
                        o["sheet"] == sheet
                            && matches!(o["kind"].as_str(), Some("insert_cells" | "delete_cells"))
                    });
                    if !shifted {
                        returned.extend(groups.iter().map(|(id, _)| id.to_string()));
                    }
                    elements::restore_groups(&mut groups, classified, &returned);
                    page_groups.insert(page.clone(), groups);
                }
                pages.insert(file, content);
            }
            // The cells come back: those it moved where they were, and those
            // it deleted from the extraction.
            "insert_cells" | "delete_cells" => {
                let sheet = string(&removed["sheet"])?;
                let (index, page) = page_of(&before, sheet)?.context("operation sheet missing")?;
                let file = inspected
                    .page_files
                    .get(&page)
                    .context("operation sheet has no content page")?
                    .clone();
                let with = excel::parse_operations(&recorded, &before.sheets)?;
                let without = excel::parse_operations(&remaining, &after.sheets)?;
                let shifted = with
                    .iter()
                    .find(|o| o.id == operation)
                    .context("operation missing")?;
                let current = identity::load(&dir, extraction, &Planned::new())?;
                let mut grid = self.read_content_grid_with(&dir, &file, extraction, &current)?;
                let undone = cell_edit::inverse(shifted);
                let (moves, gone) = cell_edit::shift_values(
                    &mut grid,
                    sheet,
                    &page,
                    (current.sheet(&page)?, layout.sheet_mut(&page)?),
                    (&with, &without),
                    &undone,
                )?;
                removed_values += gone.len();
                let mut back: Vec<(String, String)> =
                    moves.iter().map(|(_, to)| to.clone()).collect();
                if kind == "delete_cells" {
                    let slots = cell_edit::restore_cells(
                        &mut grid,
                        sheet,
                        &page,
                        &before.sheets[index],
                        layout.sheet_mut(&page)?,
                        &without,
                        &undone,
                    )?;
                    let cells = slots
                        .iter()
                        .filter(|(block, _, _)| block == "table-1")
                        .map(|(_, row, column)| (row.clone(), column.clone()));
                    let before = back.len();
                    back.extend(cells);
                    restored_values += back.len() - before;
                    restored.push(Restored {
                        file: file.clone(),
                        sheet: sheet.to_owned(),
                        page: page.clone(),
                        slots: Some(slots),
                    });
                }
                let layout_sheet = layout.sheet(&page)?;
                let mut groups = elements::metadata_groups(&layout_sheet.metadata)?;
                cell_edit::carry_tables(&mut groups, (current.sheet(&page)?, layout_sheet), &moves);
                // The cells back where they were are in the tables the
                // interpretation puts them in.
                if let Some(classified) = interpreted.as_ref().and_then(|c| c.get(&page)) {
                    let identities = ["rows", "columns"]
                        .map(|axis| identity::key_identities(layout_sheet, axis));
                    let ids: Vec<String> = back
                        .iter()
                        .filter_map(|(row, column)| {
                            Some(elements::cell_id(
                                identities[0].get(row)?,
                                identities[1].get(column)?,
                            ))
                        })
                        .collect();
                    elements::restore_groups(&mut groups, classified, &ids);
                }
                page_groups.insert(page.clone(), groups);
                pages.insert(file, grid.to_value());
            }
            "delete_slide" | "delete_sheet" => {
                let note = array(&extraction["findings"])?
                    .iter()
                    .find(|f| f["code"] == "R001")
                    .map(|f| f["message"].clone())
                    .unwrap_or(json!(""));
                for (name, index, page) in &slide_pages {
                    let source = &after.sheets[*index];
                    if let Some(groups) = interpreted.as_ref().and_then(|c| c.get(page)) {
                        page_groups.insert(page.clone(), groups.clone());
                    }
                    let file = format!("content/{}", excel::filename(name));
                    ensure!(
                        !under(&dir, &file)?.exists(),
                        "{file} already exists; it would hold the restored slide"
                    );
                    restored_pages.push(file.clone());
                    restored.push(Restored {
                        file: file.clone(),
                        sheet: name.clone(),
                        page: page.clone(),
                        slots: None,
                    });
                    pages.insert(file, super::import::initial_page(source, page, &note)?);
                }
            }
            // The pictures of the sheet are written again as they are
            // without it: one it took away comes back, and one it gave
            // another image shows the image it had.
            "replace_image" | "delete_drawing" => {
                let sheet = string(&removed["sheet"])?;
                if let Some((_, page)) = page_of(&before, sheet)?
                    && let Some(file) = inspected.page_files.get(&page)
                {
                    page_groups.insert(
                        page.clone(),
                        elements::metadata_groups(&layout.sheet(&page)?.metadata)?,
                    );
                    let mut content = self.read_content(&dir, file, extraction)?;
                    // The texts of the shapes it took away come back.
                    let source = before
                        .sheets
                        .iter()
                        .find(|s| s["name"] == sheet)
                        .context("operation sheet missing")?;
                    let structural = excel::parse_operations(&recorded, &before.sheets)?;
                    let placed = excel::parse_place_operations(&recorded, &before.sheets)?;
                    let deleted_with = super::visual_elements::deleted_drawings(
                        source,
                        &structural,
                        &placed,
                        &excel::parse_picture_operations(&recorded, &before.sheets)?,
                    )?;
                    let deleted_without = super::visual_elements::deleted_drawings(
                        source,
                        &structural,
                        &placed,
                        &excel::parse_picture_operations(&remaining, &before.sheets)?,
                    )?;
                    let mut slots = BTreeSet::new();
                    for (key, drawing) in super::mapping::shape_texts(&source.fields)? {
                        let id = string(&drawing["id"])?;
                        if !deleted_with.contains(id) || deleted_without.contains(id) {
                            continue;
                        }
                        content["blocks"]["shapes"]["rows"][&key]["text"] = drawing["text"].clone();
                        if content["blocks"]["shapes"]["title"].is_null() {
                            content["blocks"]["shapes"]["title"] = json!("図形の文字");
                        }
                        if let Some(font) = drawing.get("font") {
                            elements::set_grid_font(
                                &mut content,
                                "shapes",
                                &key,
                                "text",
                                font.clone(),
                            );
                        }
                        slots.insert(("shapes".to_owned(), key, "text".to_owned()));
                        restored_values += 1;
                    }
                    if !slots.is_empty() {
                        restored.push(Restored {
                            file: file.clone(),
                            sheet: sheet.to_owned(),
                            page: page.clone(),
                            slots: Some(slots),
                        });
                    }
                    pages.insert(file.clone(), content);
                }
            }
            // The other operations change the original alone.
            _ => {}
        }
        // The formulas written as the cells stand after it go back to what
        // they were before.
        let reverted = revert_framed(
            &mut mappings["value_edits"],
            operation,
            &mut pages,
            &mut layout,
            |file| self.read_content(&dir, file, extraction),
            &inspected.page_files,
            extraction,
        )?;
        if reverted > 0 {
            planned.insert(
                "mappings.yml".into(),
                Some(stored_mappings(&mappings_path, &mappings)?),
            );
        }
        // The numbers it gave the records after the rows it inserted go back.
        let numbers = if kind == "insert_rows" {
            let sheet = string(&removed["sheet"])?;
            let (_, page) = page_of(&after, sheet)?.context("operation sheet missing")?;
            let content = inspected
                .page_files
                .get(&page)
                .and_then(|file| pages.get_mut(file))
                .context("operation sheet has no content page")?;
            revert_numbers(
                &mut mappings["value_edits"],
                operation,
                content,
                &identity::SheetLookup::new(layout.sheet(&page)?, &page),
                (sheet, &excel::parse_operations(&remaining, &after.sheets)?),
            )?
        } else {
            Renumbered::default()
        };
        if numbers.found {
            planned.insert(
                "mappings.yml".into(),
                Some(stored_mappings(&mappings_path, &mappings)?),
            );
        }
        // The value and font edits made to what comes back are made again,
        // and the formulas given to its empty cells given again.
        let reapplied =
            reapply(
                &mappings["value_edits"],
                &restored,
                &mut pages,
                &layout,
                &before,
            )? + restore_formulas(&mappings["value_edits"], &restored, &mut pages, &mut layout)?;
        for (name, page) in pages {
            let groups = page_groups.remove(string(&page["page_id"])?);
            let body = elements::encode(page, &mut layout, groups)?;
            planned.insert(name, Some(elements::content_bytes(&body, &layout)?));
        }
        planned.insert(
            "layout.yml".into(),
            Some(identity::stored(layout, extraction)?),
        );
        let checked = self
            .inspect_with(&dir, false, &planned)
            .map_err(|error| rejection("validation_failed", format!("{error:#}")))?;
        // Later operations on slides may need what this one did: a shape
        // placed that they turned, a connector deleted with its shape. Where
        // the operations could not be written with this one either, taking
        // them back one by one is the way out.
        if inspected.source_current && remaining.iter().any(is_presentation_operation) {
            let source = string(&inspected.meta["source"]["path"])?;
            if let Err(error) = self.try_slides(&dir, source, &remaining)
                && self.try_slides(&dir, source, &recorded).is_ok()
            {
                return Err(match error.downcast_ref::<FailedOperation>() {
                    Some(FailedOperation(dependent)) => Rejection(json!({"code":"operation_has_dependents","message":format!("operation {dependent} cannot be written without {operation}; remove it first: {error:#}"),"dependents":[dependent]})).into(),
                    None => rejection("validation_failed", format!("{error:#}")),
                });
            }
        }
        let mut report = json!({"operation":removed,"content":checked.fingerprint});
        if removed_values > 0 {
            report["removed_values"] = json!(removed_values);
        }
        if restored_values > 0 {
            report["restored_values"] = json!(restored_values);
        }
        if reapplied > 0 {
            report["reapplied_edits"] = json!(reapplied);
        }
        if reverted > 0 {
            report["reverted_formulas"] = json!(reverted);
        }
        if numbers.reverted > 0 {
            report["reverted_numbers"] = json!(numbers.reverted);
        }
        if !numbers.left.is_empty() {
            super::sheet_edit::push_warning(
                &mut report,
                format!(
                    "the numbers of {} were changed after the insertion renumbered them, and stay as they are: compare them with the records around them",
                    listed(&numbers.left)
                ),
            );
        }
        if !removed_pages.is_empty() {
            report["removed_pages"] = json!(removed_pages);
        }
        if !restored_pages.is_empty() {
            report["restored_pages"] = json!(restored_pages);
        }
        if dry_run {
            report["state"] = json!("planned");
            return Ok(report);
        }
        self.commit(&dir, &planned, &inspected.fingerprint)?;
        report["state"] = json!("written");
        // The written content was inspected above; its status is made from
        // that inspection rather than by inspecting the document again.
        let row = self.state_of(id, &dir, Ok(checked));
        self.remember_state(id, &dir, &row);
        Ok(report)
    }
}

/// Content an operation taken back gives back from the extraction: on the
/// page `page` of `sheet`, kept in `file`, the values at `slots` (block, row
/// and column keys), or every value of the page.
struct Restored {
    file: String,
    sheet: String,
    page: String,
    slots: Option<BTreeSet<(String, String, String)>>,
}

/// Takes back the formula edits of `records` (the `value_edits` of
/// mappings) written as the cells stand after the operation `operation`,
/// the last first: each formula gets back its text before the edit, written
/// as the edit before it on the cell was, or as the original's places give
/// them; a formula the edit gave a cell holding none goes. The edits leave
/// the records. Returns how many.
fn revert_framed(
    records: &mut Value,
    operation: &str,
    pages: &mut BTreeMap<String, Value>,
    layout: &mut Layout,
    read: impl Fn(&str) -> Result<Value>,
    page_files: &BTreeMap<String, String>,
    extraction: &Extraction,
) -> Result<usize> {
    let Some(list) = records.as_array_mut() else {
        return Ok(0);
    };
    // Each edit by record and place, in order.
    let edits: Vec<(usize, usize, Value)> = list
        .iter()
        .enumerate()
        .flat_map(|(r, record)| {
            record["edits"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(move |(e, edit)| (r, e, edit.clone()))
        })
        .collect();
    // The page and formula key an edit names.
    let place = |layout: &Layout, edit: &Value| -> Result<Option<(String, String)>> {
        let sheet = edit["sheet"].as_str().unwrap_or_default();
        let Some((index, source)) = extraction
            .sheets
            .iter()
            .enumerate()
            .find(|(_, s)| s["name"] == sheet)
        else {
            return Ok(None);
        };
        let page = identity::page_id(&source.fields, index);
        let keys = if let Some(cell) = edit["cell"].as_str() {
            let (column, row) = excel::coordinate(cell)?;
            Some((format!("r{row}"), excel::column_name(column)?))
        } else if let Some((row, column)) = edit["element"].as_str().and_then(elements::cell_axes) {
            identity::keys_at(layout, &page, &row, &column)?
        } else {
            None
        };
        Ok(keys.map(|(row, column)| {
            let key = identity::formula_name(&page, &row, &column);
            (page, key)
        }))
    };
    let mut gone = vec![];
    for (at, (r, e, edit)) in edits.iter().enumerate().rev() {
        if edit["written_after"] != operation {
            continue;
        }
        let Some((page, key)) = place(layout, edit)? else {
            continue;
        };
        let Some(file) = page_files.get(&page) else {
            continue;
        };
        if !pages.contains_key(file) {
            pages.insert(file.clone(), read(file)?);
        }
        let content = pages.get_mut(file).context("content page missing")?;
        // The frame of the edit before it on the cell, if any.
        let mut earlier = None;
        for (r2, e2, other) in edits[..at].iter().rev() {
            if !gone.contains(&(*r2, *e2))
                && other.get("after").is_some()
                && place(layout, other)? == Some((page.clone(), key.clone()))
            {
                earlier = Some(other.clone());
                break;
            }
        }
        if edit["before"].is_null() {
            if let Some(rows) = content
                .pointer_mut("/blocks/formulas/rows")
                .and_then(Value::as_object_mut)
            {
                rows.remove(&key);
            }
            identity::drop_formula(layout, &page, &key)?;
        } else {
            content["blocks"]["formulas"]["rows"][&key]["formula"] = edit["before"].clone();
            let frame = earlier
                .as_ref()
                .and_then(|other| other["written_after"].as_str())
                .map(str::to_owned);
            identity::frame_formula(layout, &page, &key, frame.as_deref())?;
        }
        gone.push((*r, *e));
    }
    for (r, e) in &gone {
        if let Some(edits) = list[*r]["edits"].as_array_mut() {
            edits[*e] = Value::Null;
        }
    }
    super::mapping::drop_value_edits(records, Value::is_null);
    Ok(gone.len())
}

/// What became of the numbers `rows insert --renumber` gave the records after
/// the rows it inserted, once the insertion is taken back.
#[derive(Default)]
struct Renumbered {
    /// Whether any edit belonged to it.
    found: bool,
    reverted: usize,
    /// The cells changed since, where the sheet shows them now.
    left: Vec<String>,
}

/// The first of `cells`, and how many more there are.
fn listed(cells: &[String]) -> String {
    const LISTED: usize = 10;
    let named = cells[..cells.len().min(LISTED)].join(", ");
    match cells.len().saturating_sub(LISTED) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// Takes back the value edits of `records` (the `value_edits` of mappings)
/// that belong to `operation`, on the page `content` that `lookup` reads the
/// elements of: each cell still holding the value given gets the one before,
/// and its edit leaves the records; the others stay, as edits of their own.
/// `remaining` are the sheet and the operations left.
fn revert_numbers(
    records: &mut Value,
    operation: &str,
    content: &mut Value,
    lookup: &identity::SheetLookup<'_>,
    remaining: (&str, &[excel::StructuralOperation]),
) -> Result<Renumbered> {
    let mut numbers = Renumbered::default();
    let Some(list) = records.as_array_mut() else {
        return Ok(numbers);
    };
    for record in list.iter_mut() {
        if record["operation"] != operation {
            continue;
        }
        numbers.found = true;
        if let Some(fields) = record.as_object_mut() {
            fields.remove("operation");
        }
        let Some(edits) = record["edits"].as_array_mut() else {
            continue;
        };
        let mut kept = vec![];
        for edit in std::mem::take(edits) {
            let place = if let Some(cell) = edit["cell"].as_str() {
                let (column, row) = excel::coordinate(cell)?;
                Some((format!("r{row}"), excel::column_name(column)?))
            } else {
                let (block, row, column) = lookup.binding(string(&edit["element"])?)??;
                lookup.place(&block, &row, &column)?
            };
            let (row, column) = place.context("cell of a number given")?;
            let present = content
                .pointer_mut("/blocks/table-1/rows")
                .and_then(|rows| rows.get_mut(&row))
                .and_then(|cells| cells.get_mut(&column));
            if let Some(present) = present
                && *present == edit["after"]
            {
                *present = edit["before"].clone();
                numbers.reverted += 1;
                continue;
            }
            let (sheet, operations) = remaining;
            if let (Some(row), Some(column)) = (
                excel::key_position(sheet, &row, operations, true),
                excel::key_position(sheet, &column, operations, false),
            ) {
                numbers
                    .left
                    .push(format!("{}{row}", excel::column_name(column)?));
            }
            kept.push(edit);
        }
        *edits = kept;
    }
    list.retain(|record| record["edits"].as_array().is_some_and(|e| !e.is_empty()));
    Ok(numbers)
}

/// Gives the formulas the edits of `records` (the `value_edits` of
/// mappings) gave to cells holding none back to those of them that come
/// back: the last formula each such cell was given, unless it was cleared
/// after, where the cell holds no value or formula now. Returns how many.
fn restore_formulas(
    records: &Value,
    restored: &[Restored],
    pages: &mut BTreeMap<String, Value>,
    layout: &mut Layout,
) -> Result<usize> {
    // The last formula of each cell, by page and row and column identity.
    let mut given: BTreeMap<(String, String, String), (usize, Option<Value>)> = BTreeMap::new();
    let mut order = 0;
    for edit in records
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|record| record["edits"].as_array().into_iter().flatten())
    {
        let sheet = edit["sheet"].as_str().unwrap_or_default();
        let Some(target) = restored.iter().find(|r| r.sheet == sheet) else {
            continue;
        };
        let identities = if let Some(cell) = edit["cell"].as_str() {
            let (column, row) = excel::coordinate(cell)?;
            identity::identities_at(
                layout,
                &target.page,
                &format!("r{row}"),
                &excel::column_name(column)?,
            )?
        } else {
            edit["element"].as_str().and_then(elements::cell_axes)
        };
        let Some((row, column)) = identities else {
            continue;
        };
        let place = (target.page.clone(), row, column);
        if edit["formula"] == true {
            order += 1;
            given.insert(place, (order, Some(edit.clone())));
        } else if edit["after"].is_null() && given.contains_key(&place) {
            order += 1;
            given.insert(place, (order, None));
        }
    }
    let mut count = 0;
    let mut given: Vec<_> = given.into_iter().collect();
    given.sort_by_key(|(_, (order, _))| *order);
    for ((page, row, column), (_, edit)) in given {
        let Some(edit) = edit else {
            continue;
        };
        let Some(formula) = edit["after"].as_str() else {
            continue;
        };
        let Some(target) = restored.iter().find(|r| r.page == page) else {
            continue;
        };
        let Some((row_key, column_key)) = identity::keys_at(layout, &page, &row, &column)? else {
            continue;
        };
        let Some(content) = pages.get_mut(&target.file) else {
            continue;
        };
        let key = identity::formula_name(&page, &row_key, &column_key);
        let holds = !content["blocks"]["table-1"]["rows"][&row_key][&column_key].is_null()
            || !content["blocks"]["formulas"]["rows"][&key]["formula"].is_null();
        if holds {
            continue;
        }
        identity::add_formula(layout, &page, &row, &column)?;
        identity::frame_formula(layout, &page, &key, edit["written_after"].as_str())?;
        if content["blocks"]["formulas"].is_null() {
            content["blocks"]["formulas"] = json!({"title":"数式原文","rows":{}});
        }
        content["blocks"]["formulas"]["rows"][&key] = json!({"formula":formula});
        count += 1;
    }
    Ok(count)
}

/// Makes the value and font edits of `records` (the `value_edits` of
/// mappings) again on the content that comes back, in the order they were
/// made: each edit whose target comes back holding its `before` again.
/// Returns how many edits were made.
fn reapply(
    records: &Value,
    restored: &[Restored],
    pages: &mut BTreeMap<String, Value>,
    layout: &Layout,
    extraction: &Extraction,
) -> Result<usize> {
    let mut count = 0;
    // The formula cells of each sheet by address, and what the element IDs
    // of each page name, read once for all the edits rather than for each.
    let mut formulas: HashMap<(&str, &str), Cell<'_>> = HashMap::default();
    for sheet in &extraction.sheets {
        let name = sheet["name"].as_str().unwrap_or_default();
        for cell in &sheet.cells {
            if cell.kind() == CellKind::Formula {
                formulas.entry((name, cell.address())).or_insert(cell);
            }
        }
    }
    let mut lookups: HashMap<&str, identity::SheetLookup<'_>> = HashMap::default();
    for edit in records
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|record| record["edits"].as_array().into_iter().flatten())
    {
        let sheet = edit["sheet"].as_str().unwrap_or_default();
        let Some(target) = restored.iter().find(|r| r.sheet == sheet) else {
            continue;
        };
        let layout_sheet = layout.sheet(&target.page)?;
        let lookup = lookups
            .entry(target.page.as_str())
            .or_insert_with(|| identity::SheetLookup::new(layout_sheet, &target.page));
        let slot = if let Some(cell) = edit["cell"].as_str() {
            let formula = formulas.get(&(sheet, cell)).copied();
            match formula {
                Some(c) => Some((
                    "formulas".to_owned(),
                    c.id().to_string(),
                    "formula".to_owned(),
                )),
                None => {
                    let (column, row) = excel::coordinate(cell)?;
                    Some((
                        "table-1".to_owned(),
                        format!("r{row}"),
                        excel::column_name(column)?,
                    ))
                }
            }
        } else if let Some(shape) = edit["shape"].as_str() {
            shape.rsplit_once('#').map(|(_, raw)| {
                (
                    "shapes".to_owned(),
                    format!("shape-{raw}"),
                    "text".to_owned(),
                )
            })
        } else if let Some(element) = edit["element"].as_str() {
            let Ok((block, row, column)) = lookup.binding(element)? else {
                continue;
            };
            lookup
                .place(&block, &row, &column)?
                .map(|(row, column)| (block, row, column))
        } else {
            None
        };
        let Some((block, row, column)) = slot else {
            continue;
        };
        if target
            .slots
            .as_ref()
            .is_some_and(|slots| !slots.contains(&(block.clone(), row.clone(), column.clone())))
        {
            continue;
        }
        let Some(page) = pages.get_mut(&target.file) else {
            continue;
        };
        let mut made = false;
        if edit.get("before").is_some() {
            let present = &page["blocks"][&block]["rows"][&row][&column];
            if *present == edit["before"]
                || (present.is_number()
                    && edit["before"].is_number()
                    && present.as_f64() == edit["before"].as_f64())
            {
                page["blocks"][&block]["rows"][&row][&column] = edit["after"].clone();
                made = true;
            }
        }
        if let Some(font) = edit.get("font") {
            let present = elements::grid_font(page, &block, &row, &column)?.clone();
            let matches = font["before"].as_object().is_some_and(|before| {
                before
                    .iter()
                    .all(|(property, value)| crate::fonts::same(&present[property.as_str()], value))
            });
            if matches && !present.is_null() {
                let change = crate::fonts::FontEdit::parse(&font["after"])?;
                elements::set_grid_font(page, &block, &row, &column, change.applied(&present));
                made = true;
            }
            // A range is given its font again where the text holds its
            // characters as the edit named them.
            let text = page["blocks"][&block]["rows"][&row][&column]
                .as_str()
                .map(str::to_owned);
            if let (Some(wanted), Some(text), false) =
                (font["range"]["text"].as_str(), text, present.is_null())
            {
                let length = wanted.chars().count();
                let starts = crate::fonts::occurrences(&text, wanted);
                let start = match font["range"]["start"].as_u64() {
                    Some(start) => starts.iter().copied().find(|at| *at as u64 == start),
                    None => match starts.as_slice() {
                        [start] => Some(*start),
                        _ => None,
                    },
                };
                if let Some(start) = start {
                    let mut range = crate::fonts::FontEdit::parse_ranged(&font["after"])?.json();
                    range["start"] = json!(start);
                    range["end"] = json!(start + length);
                    let mut applied = present.clone();
                    let mut ranges = applied["ranges"].as_array().cloned().unwrap_or_default();
                    ranges.push(range);
                    applied["ranges"] = Value::Array(ranges);
                    elements::set_grid_font(page, &block, &row, &column, applied);
                    made = true;
                }
            }
            if font["clear_ranges"] == true
                && let Some(mut applied) = present.as_object().cloned()
                && applied.remove("ranges").is_some()
            {
                elements::set_grid_font(page, &block, &row, &column, Value::Object(applied));
                made = true;
            }
        }
        count += usize::from(made);
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn after(row: &str) -> Position {
        Position::After(row.into())
    }

    fn take_back(project: &Project, operation: &str) -> Result<Value> {
        project
            .store
            .remove_operation(BOOK, false, operation, None, false)
    }

    #[test]
    fn later_operations_by_position_on_the_same_sheet_depend_on_one_before() {
        let recorded = [
            json!({"id":"a","kind":"insert_rows","sheet":"S","reason":"r"}),
            json!({"id":"b","kind":"format_cells","sheet":"S","reason":"r"}),
            json!({"id":"c","kind":"insert_rows","sheet":"T","reason":"r"}),
            json!({"id":"d","kind":"replace_image","sheet":"S","reason":"r"}),
        ];
        assert_eq!(dependents(&recorded, 0), ["b"]);
        assert!(dependents(&recorded, 1).is_empty(), "those before do not");
        assert!(dependents(&recorded, 2).is_empty());
        assert!(dependents(&recorded, 3).is_empty());
    }

    #[test]
    fn operations_naming_what_one_adds_depend_on_it() {
        let recorded = [
            json!({"id":"new","kind":"add_sheet","name":"追加","reason":"r"}),
            json!({"id":"b","kind":"format_cells","sheet":"追加","reason":"r"}),
            json!({"id":"c","kind":"add_sheet","name":"他","after":"追加","reason":"r"}),
            // A reason naming it is no reference to it.
            json!({"id":"d","kind":"add_sheet","name":"別","reason":"追加"}),
        ];
        assert_eq!(dependents(&recorded, 0), ["b", "c"]);
        let slides = [
            json!({"id":"s","kind":"insert_slide","from":"slide-1","reason":"r"}),
            json!({"id":"n","kind":"insert_rows","sheet":"notes-s","reason":"r"}),
        ];
        assert_eq!(dependents(&slides, 0), ["n"]);
        // A connector names the shapes it joins; a name is not a reference.
        let shapes = [
            json!({"id":"a","kind":"add_shape","slide":"slide-1","name":"箱"}),
            json!({"id":"k","kind":"add_connector","slide":"slide-1","name":"線",
                "begin":{"shape":"a","site":0},"end":{"shape":"ppt/slides/slide1.xml#2","site":0}}),
            json!({"id":"b","kind":"add_shape","slide":"slide-1","name":"a","text":"a"}),
        ];
        assert_eq!(dependents(&shapes, 0), ["k"]);
    }

    #[test]
    fn an_insertion_taken_back_takes_its_values_with_it() {
        let project = Project::orders();
        let shown = project.shown("S");
        project
            .rows(
                "new",
                EditKind::Insert {
                    position: after("2"),
                    count: Some(2),
                    style_from: None,
                    no_merges: false,
                    values: Some(json!([{"A":"なし","B":4},{"A":"もも"}])),
                },
            )
            .unwrap();
        project
            .values(json!([{"sheet":"S","cell":"B4","before":null,"after":5}]))
            .unwrap();
        assert_ne!(project.shown("S"), shown);
        let report = take_back(&project, "new").unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(project.shown("S"), shown);
        assert!(project.operation_ids().is_empty());
        assert_eq!(report["content"], project.content());
    }

    #[test]
    fn a_deletion_taken_back_brings_its_values_and_formulas_back() {
        let project = Project::orders();
        let shown = (project.shown("S"), project.shown("T"));
        project.delete_rows("gone", "2", 1).unwrap();
        assert_eq!(project.shown("T"), ["A1==S!C2"]);
        assert!(
            !project
                .shown("S")
                .iter()
                .any(|cell| cell.contains("りんご"))
        );
        take_back(&project, "gone").unwrap();
        assert_eq!((project.shown("S"), project.shown("T")), shown);
    }

    #[test]
    fn columns_are_taken_back_as_rows_are() {
        let project = Project::orders();
        let shown = project.shown("S");
        let edit = |id: &str, kind| {
            project
                .store
                .edit_sheet(BOOK, false, &sheet_edit(id, Axis::Columns, kind))
                .unwrap()
        };
        edit(
            "in",
            EditKind::Insert {
                position: after("A"),
                count: Some(1),
                style_from: None,
                no_merges: false,
                values: Some(json!([{"1":"産地","2":"青森"}])),
            },
        );
        assert!(project.shown("S").contains(&"D2==C2*10".to_owned()));
        assert!(project.shown("S").contains(&"B2=青森".to_owned()));
        take_back(&project, "in").unwrap();
        assert_eq!(project.shown("S"), shown);
        edit(
            "out",
            EditKind::Delete {
                from: "A".into(),
                count: 1,
            },
        );
        assert!(project.shown("S").contains(&"B2==A2*10".to_owned()));
        take_back(&project, "out").unwrap();
        assert_eq!(project.shown("S"), shown);
    }

    #[test]
    fn cells_shifted_go_back_where_they_were() {
        let project = Project::orders();
        let shown = project.shown("S");
        for (id, insertion, shift) in [("in", true, "down"), ("out", false, "up")] {
            let edit = CellRequest {
                sheet: "S".into(),
                range: "A2".into(),
                insertion,
                shift: shift.into(),
                id: Some(id.into()),
                reason: "test".into(),
                base: None,
                dry_run: false,
                vba_unchanged: false,
            };
            project.store.shift_cells(BOOK, false, &edit).unwrap();
            assert_ne!(project.shown("S"), shown);
            take_back(&project, id).unwrap();
            assert_eq!(project.shown("S"), shown, "{id}");
        }
    }

    #[test]
    fn a_sheet_added_is_taken_back_with_its_page() {
        let project = Project::orders();
        let names = |project: &Project| -> Vec<String> { project.files().into_keys().collect() };
        let before = names(&project);
        let edit = WorksheetEdit {
            name: "写し".into(),
            from: Some("S".into()),
            next_to: None,
            id: Some("copy".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
        };
        project.store.add_worksheet(BOOK, false, &edit).unwrap();
        assert_eq!(names(&project).len(), before.len() + 1);
        let report = take_back(&project, "copy").unwrap();
        assert_eq!(report["removed_pages"].as_array().map(Vec::len), Some(1));
        assert_eq!(names(&project), before);
        assert_eq!(project.store.page_names(BOOK).unwrap(), ["S", "T"]);
    }

    #[test]
    fn a_deleted_sheet_comes_back_as_import_read_it() {
        let project = Project::workbook(
            &book(&cells(&[("A1", "残る")]))
                .and_sheet("消す", worksheet(&cells(&[("A1", "戻る"), ("B2", "7")]))),
        );
        let edit = SheetChangeEdit {
            sheet: "消す".into(),
            name: None,
            id: Some("drop".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
        };
        project.store.change_worksheet(BOOK, false, &edit).unwrap();
        take_back(&project, "drop").unwrap();
        assert_eq!(project.shown("消す"), ["A1=戻る", "B2=7"]);
    }

    #[test]
    fn an_operation_others_depend_on_stays_until_they_go() {
        let project = Project::orders();
        project.insert_rows("first", after("2"), 1).unwrap();
        project.insert_rows("second", after("last"), 1).unwrap();
        let before = project.files();
        let refusal = refused(take_back(&project, "first"));
        assert_eq!(refusal["code"], "operation_has_dependents");
        assert_eq!(refusal["dependents"], json!(["second"]));
        assert!(project.files() == before);
        take_back(&project, "second").unwrap();
        take_back(&project, "first").unwrap();
        assert!(project.operation_ids().is_empty());
    }

    #[test]
    fn a_dry_run_and_the_refusals_write_nothing() {
        let project = Project::orders();
        project.insert_rows("new", after("2"), 1).unwrap();
        let before = project.files();
        let remove = |base: &str, dry_run| {
            project
                .store
                .remove_operation(BOOK, false, "new", Some(base), dry_run)
        };
        assert_eq!(
            remove(&project.content(), true).unwrap()["state"],
            "planned"
        );
        let stale = refused(remove(&"0".repeat(64), false));
        assert_eq!(stale["code"], "base_changed");
        assert_eq!(stale["current"]["base"], project.content());
        let unknown = refused(take_back(&project, "none"));
        assert_eq!(unknown["code"], "operation_not_found");
        assert_eq!(unknown["operations"], json!(["new"]));
        assert!(project.files() == before);
    }

    #[test]
    fn an_operation_is_taken_back_when_the_original_changed() {
        let project = Project::orders();
        let before = project.files();
        for original in [Some(b"changed"), None] {
            let kept = fs::read(project.original(BOOK)).unwrap();
            project.insert_rows("new", after("2"), 1).unwrap();
            match original {
                Some(bytes) => fs::write(project.original(BOOK), bytes).unwrap(),
                None => fs::remove_file(project.original(BOOK)).unwrap(),
            }
            take_back(&project, "new").unwrap();
            assert!(project.files() == before);
            fs::write(project.original(BOOK), kept).unwrap();
        }
    }
}
