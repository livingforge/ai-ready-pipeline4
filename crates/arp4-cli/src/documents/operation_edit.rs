//! Listing the pending operations of a document and taking one back. The
//! operation leaves mappings.yml with what it did to the content: the values
//! of the rows, columns and slides it inserted leave the content pages, and
//! those it deleted come back from the extraction. Like an edit, the result
//! is validated like `check` before anything is written.
use super::deleted_values::{self, Given};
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
        // An operation whose image is lost can be taken back without it.
        let keep = inspection::Keep {
            lost_images: true,
            ..Default::default()
        };
        let (inspected, _) = self
            .inspect_layout(&dir, false, &Planned::new(), &keep)
            .map_err(fails_check)?;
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
        if excel::is_sheet_operation(&removed) {
            // What names the sheet is read as it would be written, images too.
            self.recorded_images(&dir, id, &recorded)
                .map_err(|lost| rejection("invalid_asset", lost))?;
            self.ensure_sheets_named(&dir, &inspected, &recorded, &removed, false)?;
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
        // A formula a deletion of another sheet took out comes back written as
        // the cells stood: after this one, or one recorded after it.
        let position = |name: &str| recorded.iter().position(|o| o["id"] == name);
        let from_here = |name: &str| position(name).is_some_and(|at| at >= index);
        let keeping: Vec<&str> = deleted_values::written_after(&mappings, from_here)
            .into_iter()
            .map(|(deletion, _)| deletion)
            .filter(|deletion| *deletion != operation)
            .collect();
        if !keeping.is_empty() {
            return Err(Rejection(json!({"code":"operation_has_dependents","message":format!("operations {} deleted cells holding formulas written as the cells stand after {operation}; remove them first, the last first", keeping.join(", ")),"dependents":keeping})).into());
        }
        // A formula written as the cells stand after an operation recorded
        // after this one would read other cells without it; those written
        // after this one are taken back with it, below.
        for (page, sheet) in stored["sheets"].as_object().into_iter().flatten() {
            let frames = sheet["formulas"]
                .as_object()
                .into_iter()
                .flat_map(|f| f.values())
                .filter_map(|target| target["written_after"].as_str());
            for frame in frames {
                if position(frame).is_some_and(|at| at > index) {
                    return Err(Rejection(json!({"code":"operation_has_dependents","message":format!("formulas of {} copied or moved after {operation} are written as the cells stand after {frame}; clear them with documents values first", sheet["name"].as_str().unwrap_or(page)),"dependents":[frame]})).into());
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
        let mut interpreted = None;
        // The same with the rows and columns deleted, which cells shifted off
        // them are told by; none where it is the same.
        let mut origins = None;
        if let Some((structure, _)) = self.recorded_interpretation(&inspected)? {
            let groups = |layout: &Layout| {
                elements::interpreted_groups(layout, extraction, &structure.elements)
            };
            interpreted = Some(groups(&layout)?);
            let shifts = excel::parse_operations(&remaining, &after.sheets)?;
            origins = identity::with_withdrawn(&layout, &shifts)
                .map(|layout| groups(&layout))
                .transpose()?;
        }
        // The interpretation is of the original: a copy of a sheet has the
        // tables of that sheet, whose rows and columns it names alike.
        for copy in remaining.iter().filter(|o| o["kind"] == "copy_sheet") {
            let (name, from) = (string(&copy["name"])?, string(&copy["from"])?);
            if let (Some((_, copy)), Some((_, from))) =
                (page_of(&before, name)?, page_of(&before, from)?)
            {
                for pages in [&mut interpreted, &mut origins].into_iter().flatten() {
                    if let Some(groups) = pages.get(&from).cloned() {
                        pages.insert(copy.clone(), groups);
                    }
                }
            }
        }
        // The groups of the pages cells come back to, by page.
        let mut page_groups: BTreeMap<String, elements::Groups> = BTreeMap::new();
        let mut pages: BTreeMap<String, Value> = BTreeMap::new();
        let mut removed_values = 0;
        let mut restored_values = 0;
        // What comes back from the extraction alone, to have its edits made
        // again: the shape texts of a page, or every value of a page (none
        // listed). The cells a deletion took out come back with what it kept.
        let mut restored: Vec<Restored> = vec![];
        // The cells that go in the tables around them, by page.
        let mut adopted: Vec<(String, Vec<String>)> = vec![];
        match kind {
            "insert_rows" | "insert_columns" | "delete_rows" | "delete_columns" => {
                let sheet = string(&removed["sheet"])?;
                let (place, page) = page_of(&before, sheet)?.context("operation sheet missing")?;
                let file = inspected
                    .page_files
                    .get(&page)
                    .context("operation sheet has no content page")?
                    .clone();
                let mut content = self.read_content(&dir, &file, extraction)?;
                let rows = kind.ends_with("_rows");
                // The IDs of the cells that come back.
                let mut returned: Vec<elements::Returned> = vec![];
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
                    let mut lines = identity::KeyLines::new(layout_sheet);
                    let originals = identity::OriginalCells::new(layout_sheet);
                    // Cells shifted within a band come back to the row and
                    // column the shift left them on, not to their own.
                    let shifts = without.iter().any(|o| !o.whole());
                    // The formulas of a sheet with cells shifted kept their
                    // places while the rows or columns were deleted.
                    let formula_places = identity::formula_keys(layout_sheet, &page, true)?;
                    let mut ids = vec![];
                    for cell in &source.cells {
                        let address = cell.address();
                        if with_map.map_point(sheet, address)?.is_some() {
                            continue;
                        }
                        let Some((x, y)) = without_map.map_point(sheet, address)? else {
                            continue;
                        };
                        let (row, column) = if shifts {
                            (
                                excel::axis_key(y, &without, true)?,
                                excel::axis_key(x, &without, false)?,
                            )
                        } else {
                            let (column, row) = excel::coordinate(address)?;
                            (format!("r{row}"), excel::column_name(column)?)
                        };
                        let row_id = lines.line(layout_sheet, "rows", &row, y);
                        let column_id = lines.line(layout_sheet, "columns", &column, x);
                        let font = crate::extraction::font(source, cell)?;
                        if cell.kind() == CellKind::Formula {
                            let id = cell.id();
                            let field = &identity::formula_name(&page, &row, &column);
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
                            if formula_places.get(id).is_none_or(|key| **key != **field) {
                                let formulas = layout_sheet["formulas"]
                                    .as_object_mut()
                                    .context("layout formulas missing")?;
                                let identity = if formulas.contains_key(id) {
                                    elements::token("formula", &[&row_id, &column_id])
                                } else {
                                    id.to_owned()
                                };
                                formulas.insert(identity, json!({"row":row_id,"column":column_id}));
                            }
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
                        let origin = if shifts { originals.id(address)? } else { None };
                        ids.push((elements::cell_id(&row_id, &column_id), origin));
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
                        restored_values += 1;
                    }
                    returned = ids;
                }
                if let Some(classified) = interpreted.as_ref().and_then(|c| c.get(&page)) {
                    let mut groups = elements::metadata_groups(&layout.sheet(&page)?.metadata)?;
                    // The operation may have cost the cells it left their
                    // headings, as a heading row deleted or a column inserted
                    // across it does: they are again what the interpretation
                    // makes them.
                    let without = excel::parse_operations(&remaining, &after.sheets)?;
                    returned.extend(settled(
                        &groups,
                        layout.sheet(&page)?,
                        &before.sheets[place],
                        (sheet, &without),
                    )?);
                    let origins = origins.as_ref().and_then(|o| o.get(&page));
                    elements::restore_groups(
                        &mut groups,
                        (classified, origins.unwrap_or(classified)),
                        &returned,
                    );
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
                if kind == "insert_cells" {
                    drop_edits_of_inserted(
                        &mut mappings["value_edits"],
                        (sheet, operation),
                        (current.sheet(&page)?, &page),
                        &with,
                        &gone,
                    )?;
                }
                let mut back: Vec<(String, String)> =
                    moves.iter().map(|(_, to)| to.clone()).collect();
                if kind == "delete_cells" {
                    let cells = cell_edit::restore_cells(
                        &mut grid,
                        sheet,
                        &page,
                        &before.sheets[index],
                        layout.sheet_mut(&page)?,
                        &without,
                        &undone,
                    )?;
                    restored_values += cells.len();
                    back.extend(cells);
                }
                let layout_sheet = layout.sheet(&page)?;
                let mut groups = elements::metadata_groups(&layout_sheet.metadata)?;
                // A cell in no table now was in none before the shift, which
                // leaves a cell in its table.
                let shown = current.sheet(&page)?;
                let [rows, columns] =
                    ["rows", "columns"].map(|axis| identity::key_identities(shown, axis));
                let outside: foldhash::HashSet<&(String, String)> = moves
                    .iter()
                    .filter(|((row, column), _)| {
                        let identities = rows.get(row).zip(columns.get(column));
                        identities
                            .and_then(|(row, column)| groups.get_at(row, column))
                            .is_none_or(|group| group.table.is_none())
                    })
                    .map(|(_, to)| to)
                    .collect();
                cell_edit::carry_tables(&mut groups, (shown, layout_sheet), &moves);
                // The cells back where they were are in the tables the
                // interpretation puts them in.
                if let Some(classified) = interpreted.as_ref().and_then(|c| c.get(&page)) {
                    let identities = ["rows", "columns"]
                        .map(|axis| identity::key_identities(layout_sheet, axis));
                    let id = |row: &str, column: &str| {
                        Some(elements::cell_id(
                            identities[0].get(row)?,
                            identities[1].get(column)?,
                        ))
                    };
                    let originals = identity::OriginalCells::new(layout_sheet);
                    let cells = before.sheets[index].cells.iter();
                    let held: foldhash::HashSet<&str> = cells.map(|cell| cell.address()).collect();
                    let mut returned = vec![];
                    // The cells the original leaves empty, given a value.
                    let mut filled = vec![];
                    // Those of rows and columns inserted that are in no table.
                    let mut apart = vec![];
                    for place in &back {
                        let (row, column) = place;
                        let Some(cell) = id(row, column) else {
                            continue;
                        };
                        let origin =
                            match super::mapping::shown_origin(sheet, row, column, &without)? {
                                Some(excel::Origin::Original(address))
                                    if held.contains(address.as_str()) =>
                                {
                                    originals.id(&address)?
                                }
                                Some(excel::Origin::Original(_))
                                    if !classified.contains_key(&cell) =>
                                {
                                    filled.push(cell);
                                    continue;
                                }
                                Some(excel::Origin::Inserted { .. }) if outside.contains(place) => {
                                    apart.push(cell);
                                    continue;
                                }
                                _ => None,
                            };
                        returned.push((cell, origin));
                    }
                    // Those it left, too: a heading shifted out of its row
                    // costs the others of the row theirs.
                    returned.extend(settled(
                        &groups,
                        layout_sheet,
                        &before.sheets[index],
                        (sheet, &without),
                    )?);
                    let origins = origins.as_ref().and_then(|o| o.get(&page));
                    elements::restore_groups(
                        &mut groups,
                        (classified, origins.unwrap_or(classified)),
                        &returned,
                    );
                    for cell in filled.iter().chain(&apart) {
                        groups.remove(cell);
                    }
                    adopted.push((page.clone(), filled));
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
            // The body lists the values in the order of the columns again.
            "move_columns" => {
                let sheet = string(&removed["sheet"])?;
                let (_, page) = page_of(&before, sheet)?.context("operation sheet missing")?;
                let file = inspected
                    .page_files
                    .get(&page)
                    .context("operation sheet has no content page")?;
                pages.insert(file.clone(), self.read_content(&dir, file, extraction)?);
            }
            // The other operations change the original alone.
            _ => {}
        }
        // The edits made as part of it, and the formulas written as the cells
        // stand after it, go back to what they were before.
        let operated = excel::parse_operations(&remaining, &after.sheets)?;
        let (taken, given) = take_back_edits(
            &mut mappings["value_edits"],
            operation,
            (&after, &operated),
            &mut pages,
            &layout,
            (&inspected.page_files, |file| {
                self.read_content(&dir, file, extraction)
            }),
        )?;
        for (sheet, page, file, given) in given {
            let content = pages.get_mut(&file).context("content page missing")?;
            let cells = given.write(content, &mut layout, &page, (&sheet, &operated))?;
            adopted.push((page, cells));
        }
        // What the cells deleted held beyond the original comes back as it was.
        let mut reapplied = 0;
        let kept = deleted_values::of(&mappings, operation);
        if !kept.is_empty() {
            let sheet = string(&removed["sheet"])?;
            let (_, page) = page_of(&after, sheet)?.context("operation sheet missing")?;
            // The page of a sheet that comes back is none of those there are.
            let file = inspected.page_files.get(&page).or(restored_pages.first());
            let content = file
                .and_then(|file| pages.get_mut(file))
                .context("operation sheet has no content page")?;
            let operated = (sheet, operated.as_slice());
            let cells = deleted_values::give_back(kept, content, &mut layout, &page, operated)?;
            reapplied += kept.len();
            adopted.push((page, cells));
        }
        // A cell the original leaves empty is in the table around it.
        for (page, cells) in adopted {
            let sheet = layout.sheet(&page)?;
            let mut groups = match page_groups.remove(&page) {
                Some(groups) => groups,
                None => elements::metadata_groups(&sheet.metadata)?,
            };
            elements::part_from_tables(&mut groups);
            elements::adopt_cells(sheet, &mut groups, &cells)?;
            page_groups.insert(page, groups);
        }
        // The value and font edits made to what comes back of a slide or a
        // drawing are made again.
        reapplied += reapply(&mappings["value_edits"], &restored, &mut pages, &layout)?;
        // What it kept goes with it.
        planned.insert(
            "mappings.yml".into(),
            Some(stored_mappings(&mappings_path, &mappings)?),
        );
        let sources: HashMap<String, &Sheet> = after
            .sheets
            .iter()
            .enumerate()
            .map(|(index, sheet)| (identity::page_id(&sheet.fields, index), sheet))
            .collect();
        for (name, mut page) in pages {
            let page_id = &string(&page["page_id"])?.to_owned();
            let groups = page_groups.remove(page_id);
            if let Some(source) = sources.get(page_id.as_str()) {
                // The block the first values or formulas of the page made
                // goes with the last of them.
                let calculated = source.cells.iter().any(|cell| cell.formula().is_some());
                for (block, held) in [
                    ("table-1", !source.cells.is_empty()),
                    ("formulas", calculated),
                ] {
                    if !held
                        && page["blocks"][block]["rows"]
                            .as_object()
                            .is_none_or(serde_json::Map::is_empty)
                        && let Some(blocks) = page["blocks"].as_object_mut()
                    {
                        blocks.remove(block);
                    }
                }
                identity::drop_unused_lines(
                    layout.sheet_mut(page_id)?,
                    &page,
                    source,
                    (&operated, &mappings),
                )?;
            }
            let body = elements::encode(page, &mut layout, groups)?;
            planned.insert(name, Some(elements::content_bytes(&body, &layout)?));
        }
        planned.insert(
            "layout.yml".into(),
            Some(identity::stored(layout, extraction)?),
        );
        let (checked, _) = self
            .inspect_layout(&dir, false, &planned, &keep)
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
        if taken.formulas > 0 {
            report["reverted_formulas"] = json!(taken.formulas);
        }
        let numbered = kind == "insert_rows";
        if taken.values > 0 {
            let counted = if numbered {
                "reverted_numbers"
            } else {
                "reverted_values"
            };
            report[counted] = json!(taken.values);
        }
        if !taken.left.is_empty() {
            let left = listed(&taken.left);
            super::sheet_edit::push_warning(
                &mut report,
                if numbered {
                    format!(
                        "the numbers of {left} were changed after the insertion renumbered them, and stay as they are: compare them with the records around them"
                    )
                } else {
                    format!(
                        "the cells {left} were changed after the command recording {operation} gave them values, and stay as they are: give them the values they are to hold with documents values"
                    )
                },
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
        // that inspection rather than by inspecting the document again, but
        // for the image another operation has lost, which it passed over.
        let row = match self.recorded_images(&dir, id, &remaining) {
            Ok(()) => self.state_of(id, &dir, Ok(checked)),
            Err(_) => self.state(id, &dir, false),
        };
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

/// The cells of the page laid out by `layout` that stand where the original
/// (`source`) has them, whose groups are those of the interpretation: every
/// cell of `groups`, or where the `operations` of `sheet` shift cells within a
/// band, those of the original they leave at their row and column.
fn settled(
    groups: &elements::Groups,
    layout: &LayoutSheet,
    source: &crate::extraction::Sheet,
    (sheet, operations): (&str, &[excel::StructuralOperation]),
) -> Result<Vec<elements::Returned>> {
    if !operations.iter().any(|o| o.sheet == sheet && !o.whole()) {
        return Ok(groups.iter().map(|(id, _)| (id, None)).collect());
    }
    let own: Vec<_> = operations
        .iter()
        .filter(|o| o.sheet == sheet)
        .cloned()
        .collect();
    let map = excel::CoordinateMap::new(&own);
    let [rows, columns] = ["rows", "columns"].map(|axis| identity::key_identities(layout, axis));
    let mut cells = vec![];
    for cell in &source.cells {
        let Some((x, y)) = map.map_point(sheet, cell.address())? else {
            continue;
        };
        let (column, row) = excel::coordinate(cell.address())?;
        let (row, column) = (format!("r{row}"), excel::column_name(column)?);
        if excel::axis_key(y, &own, true)? == row
            && excel::axis_key(x, &own, false)? == column
            && let (Some(row), Some(column)) = (rows.get(&row), columns.get(&column))
        {
            cells.push((elements::cell_id(row, column), None));
        }
    }
    Ok(cells)
}

/// Takes the edits of the cells the insertion `operation` of `sheet` added
/// out of `records` (the `value_edits` of mappings): the page, laid out by
/// `layout`, held the values `gone` in them, and `operations` are those with
/// it. The cells have the names of the cells they moved, whose edits stay:
/// those of a cell added start from an empty one and end in what it held.
fn drop_edits_of_inserted(
    records: &mut Value,
    (sheet, operation): (&str, &str),
    (layout, page): (&LayoutSheet, &str),
    operations: &[excel::StructuralOperation],
    gone: &[elements::GridValue],
) -> Result<()> {
    let formulas = identity::sheet_formula_places(page, layout)?;
    let held: HashMap<(&str, &str), &Value> = gone
        .iter()
        .filter_map(|value| match &*value.block {
            "formulas" => formulas
                .get(&*value.row)
                .map(|(row, column, _)| ((row.as_str(), column.as_str()), &value.value)),
            _ => Some(((&*value.row, &*value.column), &value.value)),
        })
        .collect();
    let Some(list) = records.as_array_mut() else {
        return Ok(());
    };
    // The edits named by an element of the sheet, by the place it names now.
    let mut edits: BTreeMap<(&str, &str), Vec<(usize, usize)>> = BTreeMap::new();
    for (r, record) in list.iter().enumerate() {
        for (e, edit) in record["edits"].as_array().into_iter().flatten().enumerate() {
            let named = edit["element"].as_str().filter(|_| edit["sheet"] == sheet);
            if let Some((row, column)) = named.and_then(elements::cell_axes)
                && let (Some(row), Some(column)) =
                    (layout.rows.key(&row), layout.columns.key(&column))
            {
                edits.entry((row, column)).or_default().push((r, e));
            }
        }
    }
    let mut dropped = vec![];
    for ((row, column), edits) in edits {
        let origin = super::mapping::shown_origin(sheet, row, column, operations)?;
        if !matches!(origin, Some(excel::Origin::Inserted { operation: by, .. }) if by == operation)
        {
            continue;
        }
        let edit = |&(r, e): &(usize, usize)| &list[r]["edits"][e];
        let valued = |at: &&(usize, usize)| edit(at).get("after").is_some();
        let start = edits
            .iter()
            .rposition(|at| edit(at).get("before").is_some_and(Value::is_null));
        let last = edits.iter().rfind(valued).map(|at| &edit(at)["after"]);
        let present = held.get(&(row, column)).copied().unwrap_or(&Value::Null);
        if let (Some(start), Some(last)) = (start, last)
            && super::value_edit::reads_as(present, last)
        {
            dropped.extend_from_slice(&edits[start..]);
        }
    }
    for (r, e) in dropped {
        list[r]["edits"][e] = Value::Null;
    }
    super::mapping::drop_value_edits(records, Value::is_null);
    Ok(())
}

/// What became of the value edits taken back with an operation.
#[derive(Default)]
struct TakenBack {
    /// The formulas written as the cells stand after it.
    formulas: usize,
    /// The values given as part of it: the numbers `rows insert --renumber`
    /// gave the records after the rows inserted, the cells `cells copy`
    /// pasted, those of the table `tables add` laid in free cells.
    values: usize,
    /// The cells of such values changed since, where the sheet shows them now.
    left: Vec<String>,
}

/// The first of `cells`, or of other names, and how many more there are.
pub(super) fn listed(cells: &[String]) -> String {
    const LISTED: usize = 10;
    let named = cells[..cells.len().min(LISTED)].join(", ");
    match cells.len().saturating_sub(LISTED) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// What the cells of a sheet, its page and the file of it are given.
type GivenTo = (String, String, String, Given);

/// Takes back the value edits of `records` (the `value_edits` of mappings)
/// that go with `operation`: those recorded as part of it, and the formulas
/// written as the cells stand after it. Each cell still holding what the last
/// of them gave it gets back what it held before them, a value or a formula
/// written as the edit before left it, or nothing; what is given is told by
/// sheet, and the edits leave the records. A cell changed since keeps what it
/// holds, and an edit recorded as part of the operation stays as one of its
/// own. The cells are those of the extraction `after` it, placed by the
/// `operations` left and `layout`; `read` gives the content of a file of
/// `page_files`, for one `pages` has not.
fn take_back_edits(
    records: &mut Value,
    operation: &str,
    (after, operations): (&Extraction, &[excel::StructuralOperation]),
    pages: &mut BTreeMap<String, Value>,
    layout: &Layout,
    (page_files, read): (&BTreeMap<String, String>, impl Fn(&str) -> Result<Value>),
) -> Result<(TakenBack, Vec<GivenTo>)> {
    let mut taken = TakenBack::default();
    let mut all = vec![];
    let Some(list) = records.as_array_mut() else {
        return Ok((taken, all));
    };
    // The value edits of each sheet that has any going with the operation,
    // by record and place in it, in order.
    let part = |record: &Value| record["operation"] == operation;
    let goes = |(r, e): (usize, usize), list: &[Value]| {
        part(&list[r]) || list[r]["edits"][e]["written_after"] == operation
    };
    let mut edits: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    for (r, record) in list.iter().enumerate() {
        for (e, edit) in record["edits"].as_array().into_iter().flatten().enumerate() {
            if edit.get("after").is_some() {
                let sheet = edit["sheet"].as_str().unwrap_or_default().to_owned();
                edits.entry(sheet).or_default().push((r, e));
            }
        }
    }
    edits.retain(|_, places| places.iter().any(|&at| goes(at, list)));
    let coordinates = excel::CoordinateMap::new(operations);
    let mut gone = vec![];
    for (sheet, edits) in edits {
        let Some((index, source)) = after
            .sheets
            .iter()
            .enumerate()
            .find(|(_, source)| source["name"] == sheet.as_str())
        else {
            continue;
        };
        let page = identity::page_id(&source.fields, index);
        let Some(file) = page_files.get(&page) else {
            continue;
        };
        if !pages.contains_key(file) {
            pages.insert(file.clone(), read(file)?);
        }
        let content = &pages[file];
        let own: Vec<_> = operations
            .iter()
            .filter(|o| o.sheet == sheet)
            .cloned()
            .collect();
        let shifts = own.iter().any(|operation| !operation.whole());
        let sheet_layout = layout.sheet(&page)?;
        // The edits of each cell, by the keys of its row and column.
        let mut cells: BTreeMap<(String, String), Vec<(usize, usize)>> = BTreeMap::new();
        for at in edits {
            let edit = &list[at.0]["edits"][at.1];
            let place = if let Some(cell) = edit["cell"].as_str() {
                if shifts {
                    match coordinates.map_point(&sheet, cell)? {
                        Some((column, row)) => Some((
                            excel::axis_key(row, &own, true)?,
                            excel::axis_key(column, &own, false)?,
                        )),
                        None => None,
                    }
                } else {
                    let (column, row) = excel::coordinate(cell)?;
                    Some((format!("r{row}"), excel::column_name(column)?))
                }
            } else {
                edit["element"]
                    .as_str()
                    .and_then(elements::cell_axes)
                    .and_then(|(row, column)| {
                        let row = sheet_layout.rows.key(&row)?;
                        Some((
                            row.to_owned(),
                            sheet_layout.columns.key(&column)?.to_owned(),
                        ))
                    })
            };
            match place {
                Some(place) => cells.entry(place).or_default().push(at),
                // A cell deleted since: a formula of it goes unseen.
                None if goes(at, list) => gone.push(at),
                None => {}
            }
        }
        let kinds: HashMap<&str, CellKind> = source
            .cells
            .iter()
            .map(|cell| (cell.address(), cell.kind()))
            .collect();
        let mut given = Given::default();
        for ((row, column), edits) in cells {
            let Some(last) = edits.iter().rposition(|&at| goes(at, list)) else {
                continue;
            };
            let first = edits[..last]
                .iter()
                .rposition(|&at| !goes(at, list))
                .map_or(0, |at| at + 1);
            let edit = |at: usize| {
                let (r, e) = edits[at];
                &list[r]["edits"][e]
            };
            let key = identity::formula_name(&page, &row, &column);
            let present = match &content["blocks"]["formulas"]["rows"][&key]["formula"] {
                Value::Null => &content["blocks"]["table-1"]["rows"][&row][&column],
                formula => formula,
            };
            if !super::value_edit::same_value(present, &edit(last)["after"]) {
                // Changed since: one set back by hand holds what it is to hold.
                let stands = super::value_edit::same_value(present, &edit(first)["before"]);
                for &at in &edits[..=last] {
                    if part(&list[at.0]) && !stands {
                        taken.left.extend(
                            excel::key_position(&sheet, &row, operations, true)
                                .zip(excel::key_position(&sheet, &column, operations, false))
                                .map(|(row, column)| {
                                    Ok::<_, anyhow::Error>(format!(
                                        "{}{row}",
                                        excel::column_name(column)?
                                    ))
                                })
                                .transpose()?,
                        );
                    } else if !part(&list[at.0]) && goes(at, list) {
                        taken.formulas += 1;
                        gone.push(at);
                    }
                }
                continue;
            }
            // Whether the cell held a formula before the first of the edits,
            // and what it was written after.
            let original = match super::mapping::shown_origin(&sheet, &row, &column, operations)? {
                Some(excel::Origin::Original(address)) => kinds.get(address.as_str()).copied(),
                _ => None,
            };
            let mut formula = original == Some(CellKind::Formula);
            let mut frame = None;
            for at in 0..first {
                let edit = edit(at);
                formula = edit["formula"] == true
                    || formula && !(edit["after"].is_null() && original.is_none());
                frame = edit["written_after"].as_str().map(str::to_owned);
            }
            let before = edit(first)["before"].clone();
            let place = (row, column);
            if formula {
                given.formulas.push((place, before, frame));
            } else {
                let empty = before.is_null() && original.is_none();
                given.values.push((place, (!empty).then_some(before)));
            }
            for &at in &edits[..=last] {
                if part(&list[at.0]) {
                    taken.values += 1;
                    gone.push(at);
                } else if goes(at, list) {
                    taken.formulas += 1;
                    gone.push(at);
                }
            }
        }
        all.push((sheet, page, file.clone(), given));
    }
    for (r, e) in gone {
        list[r]["edits"][e] = Value::Null;
    }
    for record in list.iter_mut().filter(|record| part(record)) {
        if let Some(record) = record.as_object_mut() {
            record.remove("operation");
        }
    }
    super::mapping::drop_value_edits(records, Value::is_null);
    Ok((taken, all))
}

/// Makes the value and font edits of `records` (the `value_edits` of
/// mappings) again on what comes back of a slide or a drawing, in the order
/// they were made: each edit whose target comes back holding its `before`
/// again. Returns how many edits were made.
fn reapply(
    records: &Value,
    restored: &[Restored],
    pages: &mut BTreeMap<String, Value>,
    layout: &Layout,
) -> Result<usize> {
    let mut count = 0;
    // What the element IDs of each page name, read once for all the edits
    // rather than for each.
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
            let (column, row) = excel::coordinate(cell)?;
            Some((
                "table-1".to_owned(),
                format!("r{row}"),
                excel::column_name(column)?,
            ))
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
            if super::value_edit::reads_as(present, &edit["before"]) {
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

    /// The project of [`Project::orders`] with cells given what the original
    /// does not hold: a value, a new text and new formulas.
    fn edited_orders() -> Project {
        let project = Project::orders();
        project.insert_rows("new", after("3"), 1).unwrap();
        project
            .values(json!([
                // A number read as text, as `before` may give it.
                {"sheet":"S","cell":"B2","before":"2","after":7},
                {"sheet":"S","cell":"D2","before":null,"after":"追加"},
                {"sheet":"S","cell":"D3","before":null,"after":"=B3*2","formula":true},
                {"sheet":"S","cell":"C3","before":"=B3*10","after":"=B3*10+B2"},
                {"sheet":"S","cell":"A3","before":"みかん","after":null},
                {"sheet":"S","cell":"D5","before":null,"after":"=SUM(B2:B3)","formula":true},
            ]))
            .unwrap();
        project
    }

    #[test]
    fn a_deletion_taken_back_brings_back_what_its_cells_held() {
        let project = edited_orders();
        let (before, shown) = (project.files(), project.shown("S"));
        for held in ["B2=7", "D2=追加", "D3==B3*2", "C3==B3*10+B2"] {
            assert!(shown.contains(&held.to_owned()), "{held}: {shown:?}");
        }
        let rows = |id| project.delete_rows(id, "2", 2).unwrap();
        let columns = |id| {
            let delete = EditKind::Delete {
                from: "B".into(),
                count: 3,
            };
            project
                .store
                .edit_sheet(BOOK, false, &sheet_edit(id, Axis::Columns, delete))
                .unwrap()
        };
        let cells = |id: &str| {
            let edit = CellRequest {
                sheet: "S".into(),
                range: "A2:D3".into(),
                insertion: false,
                shift: "up".into(),
                id: Some(id.into()),
                reason: "test".into(),
                base: None,
                dry_run: false,
                vba_unchanged: false,
            };
            project.store.shift_cells(BOOK, false, &edit).unwrap()
        };
        let deletions: [&dyn Fn(&'static str) -> Value; 3] = [&rows, &columns, &cells];
        for (delete, id) in deletions.into_iter().zip(["rows", "columns", "cells"]) {
            delete(id);
            assert_ne!(project.shown("S"), shown, "{id}");
            let kept = &project.files()["mappings.yml"];
            assert!(
                String::from_utf8_lossy(kept).contains("deleted_values"),
                "{id}"
            );
            let report = take_back(&project, id).unwrap();
            assert_eq!(report["state"], "written", "{id}");
            assert!(report["reapplied_edits"].as_u64() > Some(0), "{report}");
            assert_eq!(project.shown("S"), shown, "{id}");
            assert_eq!(project.read("S"), shown, "{id}");
            assert!(project.files() == before, "{id}");
        }
    }

    /// A table deleted whole leaves its title as a text of its own, and has
    /// it as its title again when it is back.
    #[test]
    fn a_table_brought_back_whole_has_its_title_again() {
        // The ruled cells below it make the text over them a title.
        let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border><border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="0" fillId="0" borderId="1" xfId="0" applyBorder="1"/></cellXfs></styleSheet>"#;
        let mut content = cells(&[
            ("A1", "表1 受注の一覧"),
            ("A2", "品名"),
            ("B2", "数量"),
            ("A3", "りんご"),
            ("B3", "2"),
            ("A4", "みかん"),
            ("B4", "3"),
            ("A8", "以上"),
        ]);
        for cell in ["A2", "B2", "A3", "B3", "A4", "B4"] {
            let named = format!(r#"<c r="{cell}""#);
            content = content.replace(&named, &format!(r#"{named} s="1""#));
        }
        let project = Project::workbook(&book(&content).styles(styles));
        let before = project.files();
        let page = |project: &Project| -> String {
            let files = project.files();
            let (_, page) = files
                .iter()
                .find(|(name, _)| name.starts_with("content/"))
                .unwrap();
            String::from_utf8_lossy(page).into_owned()
        };
        assert!(page(&project).contains("title: 表1 受注の一覧"));
        project.delete_rows("gone", "2", 3).unwrap();
        assert!(!page(&project).contains("title: 表1 受注の一覧"));
        take_back(&project, "gone").unwrap();
        assert!(project.files() == before, "{}", page(&project));
    }

    /// What the cells of a deletion held is taken back with it, and a sheet
    /// their formulas name stays until then.
    #[test]
    fn a_sheet_named_by_deleted_formulas_stays_until_they_are_back() {
        let project = Project::orders();
        let edit = WorksheetEdit {
            name: "新".into(),
            from: None,
            next_to: None,
            id: Some("sheet".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
        };
        project.store.add_worksheet(BOOK, false, &edit).unwrap();
        project
            .values(json!([
                {"sheet":"新","cell":"A1","before":null,"after":3},
                {"sheet":"S","cell":"D3","before":null,"after":"=新!A1","formula":true},
            ]))
            .unwrap();
        let before = project.files();
        project.delete_rows("gone", "3", 1).unwrap();
        assert_eq!(
            code(take_back(&project, "sheet")),
            "operation_has_dependents"
        );
        take_back(&project, "gone").unwrap();
        assert!(project.files() == before);
    }

    /// A cell given a value and then a formula, or the text of one, while
    /// rows are inserted holds the value again when they are taken back.
    #[test]
    fn a_formula_written_over_a_value_is_taken_back_with_the_insertion() {
        for value in [json!("x"), json!(5), json!("=B4")] {
            let project = Project::orders();
            project.insert_rows("new", after("2"), 1).unwrap();
            project
                .values(json!([{"sheet":"S","cell":"G4","before":null,"after":value}]))
                .unwrap();
            project
                .values(
                    json!([{"sheet":"S","cell":"G4","before":value,"after":"=B4","formula":true}]),
                )
                .unwrap();
            take_back(&project, "new").unwrap();
            let grid = project.part("xl/worksheets/sheet1.xml");
            assert!(grid.contains(r#"r="G3""#), "{value}: {grid}");
            assert!(!grid.contains("<f>B4</f>"), "{value}: {grid}");
            let held = match &value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            assert!(
                project.shown("S").contains(&format!("G3={held}")),
                "{:?}",
                project.shown("S")
            );
        }
    }

    #[test]
    fn a_copy_taken_back_takes_the_values_it_wrote_with_it() {
        let project = Project::orders();
        let copy = CopyRequest {
            sheet: "S".into(),
            range: "A2:C2".into(),
            to: "A4".into(),
            formats: true,
            values: true,
            objects: true,
            id: Some("copy".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
        };
        let shown = project.shown("S");
        project.store.copy_cells(BOOK, false, &copy).unwrap();
        assert!(project.shown("S").contains(&"C4==B4*10".to_owned()));
        let report = take_back(&project, "copy").unwrap();
        assert_eq!(report["reverted_values"], 3, "{report}");
        assert_eq!(report["warnings"], Value::Null, "{report}");
        assert_eq!(project.shown("S"), shown);
        // A value changed since stays, and is told.
        project.store.copy_cells(BOOK, false, &copy).unwrap();
        project
            .values(json!([{"sheet":"S","cell":"A4","before":"りんご","after":"もも"}]))
            .unwrap();
        let report = take_back(&project, "copy").unwrap();
        assert_eq!(report["reverted_values"], 2, "{report}");
        assert!(report["warnings"].to_string().contains("A4"), "{report}");
        let left = project.shown("S");
        assert!(left.contains(&"A4=もも".to_owned()), "{left:?}");
        assert_eq!(left.len(), shown.len() + 1);
        // One emptied since holds what it held before the copy.
        project
            .values(json!([{"sheet":"S","cell":"A4","before":"もも","after":null}]))
            .unwrap();
        project.store.copy_cells(BOOK, false, &copy).unwrap();
        project
            .values(json!([{"sheet":"S","cell":"A4","before":"りんご","after":null}]))
            .unwrap();
        let report = take_back(&project, "copy").unwrap();
        assert_eq!(report["warnings"], Value::Null, "{report}");
        assert_eq!(project.shown("S"), shown);
    }

    /// A formula given the text it is stored with, but written as the cells
    /// stand after an operation, reads other cells: the edit is recorded, and
    /// taken back with the operation.
    #[test]
    fn a_formula_written_after_an_operation_with_its_old_text_goes_with_it() {
        let project = Project::orders();
        let before = project.files();
        assert!(project.shown("S").contains(&"C3==B3*10".to_owned()));
        project
            .insert_rows("new", Position::Before("2".into()), 1)
            .unwrap();
        assert!(project.shown("S").contains(&"C4==B4*10".to_owned()));
        let edit = json!([{"sheet":"S","cell":"C4","before":"=B4*10","after":"=B3*10"}]);
        let report = project.values(edit).unwrap();
        assert_eq!(report["state"], "written", "{report}");
        assert!(project.shown("S").contains(&"C4==B3*10".to_owned()));
        let report = take_back(&project, "new").unwrap();
        assert_eq!(report["reverted_formulas"], 1, "{report}");
        assert!(project.files() == before);
    }

    /// The formulas of a copied sheet are named by those of the sheet, and
    /// come back too.
    #[test]
    fn cells_deleted_on_a_copied_sheet_come_back_with_their_formulas() {
        let project = Project::orders();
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
        let before = project.files();
        let edit = CellRequest {
            sheet: "写し".into(),
            range: "B2:C3".into(),
            insertion: false,
            shift: "left".into(),
            id: Some("gone".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        };
        project.store.shift_cells(BOOK, false, &edit).unwrap();
        take_back(&project, "gone").unwrap();
        assert!(project.files() == before);
    }

    /// The page of a copied sheet keeps the fonts it was copied with when
    /// another edit is recorded.
    #[test]
    fn a_copied_sheet_keeps_its_fonts_after_another_edit() {
        let content = r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>見出し</t></is></c><c r="B1" t="inlineStr"><is><t>本</t></is></c><c r="C1" s="1" t="inlineStr"><is><t>赤</t></is></c></row></sheetData>"#;
        let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="20"/><color rgb="FFFF0000"/><name val="Arial"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs></styleSheet>"#;
        let project = Project::workbook(&book(content).styles(styles));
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
        let copied = |project: &Project| -> Vec<String> {
            project
                .files()
                .into_values()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .filter(|text| text.contains("写し") && text.contains("fonts"))
                .collect()
        };
        let before = copied(&project);
        assert!(!before.is_empty());
        let mut last = before.clone();
        for (edited, sheet) in ["S", "写し", "S"].into_iter().enumerate() {
            project
                .values(json!([{"sheet":sheet,"cell":format!("E{}", edited + 1),"before":null,"after":"x"}]))
                .unwrap();
            let now = copied(&project);
            assert_eq!(now.len(), before.len(), "{sheet}");
            last = now;
        }
        let fonts = |texts: &[String]| texts.iter().filter(|t| t.contains("Arial")).count();
        assert_eq!(fonts(&last), fonts(&before));
        assert!(fonts(&before) > 0, "{before:?}");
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

    /// The cells a shift taken back leaves, and those a deletion after a shift
    /// gives back, are in the tables they were in, and in none when they were
    /// in none.
    #[test]
    fn cells_taken_back_are_in_the_tables_they_were_in() {
        let rows: Vec<String> = (1..=6)
            .map(|row| {
                // D5 is empty.
                let columns = if row == 5 { "ABC" } else { "ABCD" };
                let texts: String = columns.chars().map(|column| {
                    let text = if row == 1 { "見出し" } else { "値" };
                    format!(r#"<c r="{column}{row}" t="inlineStr"><is><t>{text}{column}{row}</t></is></c>"#)
                }).collect();
                let beside = if row == 3 {
                    r#"<c r="F3"><f>1+1</f><v>2</v></c>"#
                } else {
                    ""
                };
                format!(r#"<row r="{row}">{texts}{beside}</row>"#)
            })
            .collect();
        let content = format!("<sheetData>{}</sheetData>", rows.concat());
        let project = Project::workbook(&book(&content));
        let page = || project.files()["content/S.yml"].clone();
        let shift = |id: &str, range: &str, insertion, shift: &str| {
            let edit = CellRequest {
                sheet: "S".into(),
                range: range.into(),
                insertion,
                shift: shift.into(),
                id: Some(id.into()),
                reason: "test".into(),
                base: None,
                dry_run: false,
                vba_unchanged: false,
            };
            project.store.shift_cells(BOOK, false, &edit).unwrap();
        };
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        // The formula beside the table is in it while the shift stands.
        let before = text(page());
        assert!(before.contains("- formula: =1+1"), "{before}");
        shift("out", "B2:C3", false, "left");
        assert!(!text(page()).contains("- formula: =1+1"));
        take_back(&project, "out").unwrap();
        assert_eq!(text(page()), before);
        // A value given to an empty cell beside it, too: G3 stays in none.
        project
            .values(json!([{"sheet":"S","cell":"G3","before":null,"after":"外"}]))
            .unwrap();
        project
            .values(json!([{"sheet":"S","cell":"D5","before":null,"after":"=1+2","formula":true}]))
            .unwrap();
        let before = text(page());
        assert!(before.contains("D: =1+2"), "{before}");
        shift("given", "B3:C3", false, "left");
        take_back(&project, "given").unwrap();
        assert_eq!(text(page()), before);
        // The cells of the table shifted as far as G3 do not take it in.
        shift("wide", "D3:F4", true, "right");
        take_back(&project, "wide").unwrap();
        assert_eq!(text(page()), before);
        // A new formula, too, stays in the table a shift takes it out of.
        shift("given", "C5", true, "right");
        assert!(text(page()).contains("E: =1+2"), "{}", text(page()));
        take_back(&project, "given").unwrap();
        assert_eq!(text(page()), before);
        // A heading shifted out of its row costs the row its headings, which
        // it has again though other cells stay shifted.
        shift("far", "J7", true, "right");
        let before = text(page());
        assert!(before.contains("A: 見出しA1"), "{before}");
        shift("head", "C1:D1", true, "right");
        assert!(!text(page()).contains("A: 見出しA1\n"), "{}", text(page()));
        take_back(&project, "head").unwrap();
        assert_eq!(text(page()), before);
        take_back(&project, "far").unwrap();
        // The last cell of a row, out of the table by a shift, is still of it.
        shift("in", "D4", true, "right");
        let shifted = text(page());
        for (axis, from) in [(Axis::Columns, "E"), (Axis::Rows, "4")] {
            let delete = EditKind::Delete {
                from: from.into(),
                count: 1,
            };
            project
                .store
                .edit_sheet(BOOK, false, &sheet_edit("gone", axis, delete))
                .unwrap();
            take_back(&project, "gone").unwrap();
            assert_eq!(text(page()), shifted, "{from}");
        }
    }

    /// The texts of rows inserted below a table, which a shift moves on as it
    /// puts cells of the table on their rows, are again in no table.
    #[test]
    fn inserted_texts_shifted_past_a_table_come_back_outside_it() {
        let project = Project::workbook(&book(&cells(&[
            ("A1", "品名"),
            ("B1", "数量"),
            ("A2", "りんご"),
            ("B2", "二"),
            ("A3", "みかん"),
            ("B3", "三"),
            ("A4", "もも"),
            ("B4", "四"),
            ("A5", "なし"),
            ("B5", "五"),
            ("A7", "注記"),
        ])));
        project
            .insert_rows("new", Position::After("6".into()), 1)
            .unwrap();
        project
            .values(json!([{"sheet":"S","cell":"A7","before":null,"after":"追加"}]))
            .unwrap();
        let page = || String::from_utf8(project.files()["content/S.yml"].clone()).unwrap();
        let before = page();
        assert!(before.contains("- text: 追加"), "{before}");
        let edit = CellRequest {
            sheet: "S".into(),
            range: "A1:A3".into(),
            insertion: true,
            shift: "down".into(),
            id: Some("down".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        };
        project.store.shift_cells(BOOK, false, &edit).unwrap();
        assert_ne!(page(), before);
        take_back(&project, "down").unwrap();
        assert_eq!(page(), before);
    }

    /// A cell shifted off a row deleted since is in the table it was shifted
    /// from when the row it is on, past the table, is deleted and comes back.
    #[test]
    fn a_shifted_cell_whose_own_row_is_gone_comes_back_into_its_table() {
        let project = Project::workbook(&book(&cells(&[
            ("A1", "品名"),
            ("B1", "数量"),
            ("A2", "りんご"),
            ("B2", "二"),
            ("A3", "みかん"),
            ("B3", "三"),
            ("A4", "もも"),
            ("B4", "四"),
            ("A6", "注記"),
        ])));
        let edit = CellRequest {
            sheet: "S".into(),
            range: "B2:B3".into(),
            insertion: true,
            shift: "down".into(),
            id: Some("down".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        };
        project.store.shift_cells(BOOK, false, &edit).unwrap();
        project.delete_rows("four", "4", 1).unwrap();
        let before = project.files();
        project.delete_rows("noted", "5", 1).unwrap();
        take_back(&project, "noted").unwrap();
        assert_eq!(
            String::from_utf8(project.files()["layout.yml"].clone()).unwrap(),
            String::from_utf8(before["layout.yml"].clone()).unwrap()
        );
        assert!(project.files() == before);
    }

    /// The column of a formula past the sheet, deleted with its row, stays
    /// for it when an operation recorded after the deletion is taken back.
    #[test]
    fn the_column_of_a_deleted_formula_stays_when_a_later_operation_is_taken_back() {
        let project = Project::orders();
        project
            .values(json!([{"sheet":"S","cell":"H3","before":null,"after":"=B2","formula":true}]))
            .unwrap();
        let whole = project.files();
        project.delete_rows("gone", "3", 1).unwrap();
        let before = project.files();
        project.insert_rows("new", after("1"), 1).unwrap();
        take_back(&project, "new").unwrap();
        assert!(project.files() == before);
        take_back(&project, "gone").unwrap();
        assert!(project.files() == whole);
    }

    /// A formula given to a cell shifted from past the last column of the
    /// sheet stays a formula when an operation recorded after it is taken
    /// back.
    #[test]
    fn a_formula_from_past_the_sheet_stays_one_when_a_later_operation_is_taken_back() {
        let project = Project::workbook(&book(&cells(&[
            ("A1", "品名"),
            ("B1", "数量"),
            ("A2", "りんご"),
            ("B2", "二"),
            ("A3", "みかん"),
            ("B3", "三"),
            ("A5", "注記"),
        ])));
        let edit = CellRequest {
            sheet: "S".into(),
            range: "A2:B2".into(),
            insertion: false,
            shift: "left".into(),
            id: Some("gone".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        };
        project.store.shift_cells(BOOK, false, &edit).unwrap();
        project
            .values(json!([{"sheet":"S","cell":"B2","before":null,"after":"=A1","formula":true}]))
            .unwrap();
        let before = project.files();
        assert!(project.shown("S").contains(&"B2==A1".to_owned()));
        project.insert_rows("new", after("3"), 1).unwrap();
        take_back(&project, "new").unwrap();
        assert!(project.shown("S").contains(&"B2==A1".to_owned()));
        assert!(project.files() == before);
    }

    /// Rows and columns deleted after cells were shifted within a band come
    /// back with the cells the shift had left on them, not those of their
    /// own numbers.
    #[test]
    fn a_deletion_after_cells_shifted_brings_back_the_cells_that_stood_there() {
        for (range, insertion, shift, axis, from) in [
            ("A2", true, "right", Axis::Rows, "2"),
            ("A2", true, "right", Axis::Columns, "C"),
            ("A2", true, "right", Axis::Columns, "D"),
            ("C2", true, "down", Axis::Rows, "3"),
            ("C2", true, "down", Axis::Rows, "4"),
            ("C2", true, "down", Axis::Columns, "C"),
            ("A1:A2", false, "up", Axis::Rows, "1"),
            ("A3", false, "left", Axis::Columns, "B"),
        ] {
            let project = Project::orders();
            let edit = CellRequest {
                sheet: "S".into(),
                range: range.into(),
                insertion,
                shift: shift.into(),
                id: None,
                reason: "test".into(),
                base: None,
                dry_run: false,
                vba_unchanged: false,
            };
            project.store.shift_cells(BOOK, false, &edit).unwrap();
            let shown = (project.shown("S"), project.shown("T"));
            let written = project.read("S");
            let delete = EditKind::Delete {
                from: from.into(),
                count: 1,
            };
            let case = format!("{range} {shift}, {from} deleted");
            project
                .store
                .edit_sheet(BOOK, false, &sheet_edit("gone", axis, delete))
                .unwrap();
            assert_ne!(project.shown("S"), shown.0, "{case}");
            take_back(&project, "gone").unwrap_or_else(|error| panic!("{case}: {error:#}"));
            assert_eq!((project.shown("S"), project.shown("T")), shown, "{case}");
            assert_eq!(project.read("S"), written, "{case}");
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
        assert_eq!(project.store.page_names(BOOK, false).unwrap(), ["S", "T"]);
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
        // What its cells were given since comes back with it.
        project
            .values(json!([
                {"sheet":"消す","cell":"A1","before":"戻る","after":"直した"},
                {"sheet":"消す","cell":"C1","before":null,"after":"=1+2","formula":true},
                {"sheet":"消す","cell":"C2","before":null,"after":"加えた"},
            ]))
            .unwrap();
        let (shown, before) = (project.shown("消す"), project.files());
        project.store.change_worksheet(BOOK, false, &edit).unwrap();
        let report = take_back(&project, "drop").unwrap();
        assert_eq!(report["reapplied_edits"], 3, "{report}");
        assert_eq!(project.shown("消す"), shown);
        assert_eq!(project.files().len(), before.len());
    }

    /// A heading a shift moves out of its row is that of its column again when
    /// the shift is taken back, for the cells another shift put under it too.
    #[test]
    fn a_heading_shifted_away_heads_its_column_again() {
        let mut held: Vec<(String, String)> = vec![("A1".into(), "見出し".into())];
        for (at, heading) in ["No", "品名", "数量", "単価", "金額"].iter().enumerate() {
            let column = excel::column_name(at as u32 + 1).unwrap();
            held.push((format!("{column}3"), (*heading).into()));
            for row in 4..=11 {
                let text = match at {
                    1 => format!("品{row}"),
                    _ => (row * 10 + at).to_string(),
                };
                held.push((format!("{column}{row}"), text));
            }
        }
        let held: Vec<(&str, &str)> = held.iter().map(|(a, v)| (&**a, &**v)).collect();
        let project = Project::workbook(&book(&cells(&held)));
        project.delete_rows("rows", "5", 2).unwrap();
        let shift = |id: &str, range: &str, insertion, shift: &str| {
            let edit = CellRequest {
                sheet: "S".into(),
                range: range.into(),
                insertion,
                shift: shift.into(),
                id: Some(id.into()),
                reason: "test".into(),
                base: None,
                dry_run: false,
                vba_unchanged: false,
            };
            project.store.shift_cells(BOOK, false, &edit).unwrap();
        };
        shift("left", "A4:D9", false, "left");
        let before = project.files();
        shift("right", "B3:C7", true, "right");
        take_back(&project, "right").unwrap();
        assert!(project.files() == before);
    }

    /// The edits of the cells a cell insertion added go with them, those of
    /// the cells it moved stay.
    #[test]
    fn the_edits_of_cells_inserted_go_with_them() {
        let project = Project::orders();
        project
            .values(json!([{"sheet":"S","cell":"A3","before":"みかん","after":"もも"}]))
            .unwrap();
        let before = project.files();
        let edit = CellRequest {
            sheet: "S".into(),
            range: "A2:A3".into(),
            insertion: true,
            shift: "down".into(),
            id: Some("down".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        };
        project.store.shift_cells(BOOK, false, &edit).unwrap();
        for (held, given) in [(Value::Null, "かき"), (json!("かき"), "なし")] {
            project
                .values(json!([{"sheet":"S","cell":"A3","before":held,"after":given}]))
                .unwrap();
        }
        take_back(&project, "down").unwrap();
        assert!(project.files() == before);
    }

    /// An empty sheet is as it was once what gave it its first values is
    /// taken back, also with the deletion of the sheet between them, which
    /// takes the operations recorded on it along.
    #[test]
    fn an_empty_sheet_given_values_is_empty_again() {
        let project = Project::workbook(
            &book(&cells(&[("A1", "残る")])).and_sheet("空", worksheet("<sheetData/>")),
        );
        let before = project.files();
        let first = || {
            let mut insertion = sheet_edit(
                "rows",
                Axis::Rows,
                EditKind::Insert {
                    position: Position::After("last".into()),
                    count: None,
                    style_from: None,
                    no_merges: false,
                    values: Some(json!([{"A":"初","B":{"formula":"=1+2"}}])),
                },
            );
            insertion.sheet = "空".into();
            project.store.edit_sheet(BOOK, false, &insertion).unwrap();
        };
        first();
        assert_eq!(project.shown("空")[0], "A1=初");
        take_back(&project, "rows").unwrap();
        assert!(project.files() == before);
        first();
        let edit = SheetChangeEdit {
            sheet: "空".into(),
            name: None,
            id: Some("drop".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
        };
        project.store.change_worksheet(BOOK, false, &edit).unwrap();
        take_back(&project, "drop").unwrap();
        assert!(project.files() == before);
    }

    /// A text beside a table in a row inserted into it is beside it again
    /// when a shift that reached over it is taken back.
    #[test]
    fn a_text_beside_a_table_in_an_inserted_row_stays_beside_it() {
        let project = Project::orders();
        project
            .values(json!([{"sheet":"S","cell":"F2","before":null,"after":"脇"}]))
            .unwrap();
        project.insert_rows("new", after("2"), 1).unwrap();
        project
            .values(json!([
                {"sheet":"S","cell":"A3","before":null,"after":"もも"},
                {"sheet":"S","cell":"F3","before":null,"after":"脇の値"},
            ]))
            .unwrap();
        let page = || String::from_utf8(project.files()["content/S.yml"].clone()).unwrap();
        let before = page();
        assert!(before.contains("- text: 脇の値"), "{before}");
        let edit = CellRequest {
            sheet: "S".into(),
            range: "C4:F4".into(),
            insertion: true,
            shift: "right".into(),
            id: Some("right".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        };
        project.store.shift_cells(BOOK, false, &edit).unwrap();
        assert!(!page().contains("- text: 脇の値"), "{}", page());
        take_back(&project, "right").unwrap();
        assert_eq!(page(), before);
    }

    /// So is a text of a row deleted, though the row inserted for it as it
    /// moved took its copy into the table.
    #[test]
    fn a_text_beside_a_table_in_a_row_moved_back_stays_beside_it() {
        let project = Project::orders();
        project
            .values(json!([{"sheet":"S","cell":"D3","before":null,"after":"脇"}]))
            .unwrap();
        let page = || String::from_utf8(project.files()["content/S.yml"].clone()).unwrap();
        let before = page();
        assert!(before.contains("- text: 脇"), "{before}");
        let edit = super::super::move_edit::MoveRequest {
            sheet: "S".into(),
            from: 3,
            count: 1,
            position: Position::Before("2".into()),
            id: Some("moved".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        };
        project.store.move_rows(BOOK, false, &edit).unwrap();
        for id in project.operation_ids().iter().rev() {
            take_back(&project, id).unwrap();
        }
        assert_eq!(page(), before);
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
