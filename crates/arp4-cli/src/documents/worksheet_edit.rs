//! Worksheets added to an Excel workbook: an empty one or a copy of another
//! (see [`excel::sheet_view`]). Like a slide edit, the operation in
//! mappings.yml, the sheet's page of the layout and its content page are
//! written together, after the same validation as check and a trial write.
//! A copy's content page takes the current values of the page it copies,
//! edits included, and its formulas name the copy where they name the sheet.
use super::sheet_edit::{base_changed, rejection};
use super::*;

/// The kinds of operation on a sheet copied that are recorded on its copy
/// too: those that leave its rows, columns and cells where they are.
const COPIED: [&str; 15] = [
    "format_cells",
    "copy_cells",
    "set_link",
    "clear_links",
    "set_note",
    "clear_notes",
    "set_validation",
    "clear_validations",
    "add_conditional_format",
    "clear_conditional_formats",
    "place_drawing",
    "add_image",
    "add_drawing",
    "replace_image",
    "delete_drawing",
];

/// The names of the worksheets the sheet operations `values` leave, in order.
fn sheet_order(original: &Extraction, values: &[Value]) -> Result<Vec<String>> {
    let written = excel::written_sheets(
        &original.sheets,
        &excel::parse_sheet_operations(values, &original.sheets)?,
        &excel::parse_sheet_changes(values, &original.sheets)?,
    )?;
    Ok(written.into_iter().map(|sheet| sheet.name).collect())
}

/// The operation of `recorded` that adds the sheet `sheet`, or that renames
/// the sheet the original calls so.
fn recorded_of<'a>(recorded: &'a [Value], sheet: &str) -> (Option<&'a Value>, Option<&'a Value>) {
    let find = |kinds: &[&str], named: &str| {
        recorded.iter().find(|operation| {
            kinds.iter().any(|kind| operation["kind"] == *kind) && operation[named] == sheet
        })
    };
    (
        find(&["add_sheet", "copy_sheet"], "name"),
        find(&["rename_sheet"], "sheet"),
    )
}

/// The refusal of an edit of a sheet for the pending operation `blocking` of
/// the document `id`, or of its proposal, which is to be taken back first.
fn blocked(id: &str, proposal: bool, blocking: &Value, message: String) -> anyhow::Error {
    let operation = blocking["id"].as_str().unwrap_or_default();
    let which = if proposal { "--proposal" } else { "" };
    let remove = suggest("documents operations remove", &[id, operation], which);
    Rejection(json!({"code":"invalid_sheet","message":message,"next_actions":[remove]})).into()
}

/// The ID of a new sheet operation of `kind`: none `recorded` has, nor one a
/// sheet of the `original` was added by before.
fn sheet_operation_id(recorded: &[Value], original: &Extraction, kind: &str) -> String {
    let prefix = kind.replace('_', "-");
    let mut taken = recorded.to_vec();
    loop {
        let id = next_operation_id(&taken, &prefix);
        if excel::sheet_id_free(&id, &original.sheets) {
            return id;
        }
        taken.push(json!({"id":id}));
    }
}

/// A worksheet of the original deleted, or renamed `name`.
pub struct SheetChangeEdit {
    pub sheet: String,
    /// The new name; none for a deletion.
    pub name: Option<String>,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
}

pub struct WorksheetEdit {
    pub name: String,
    /// The sheet copied; none for an empty sheet.
    pub from: Option<String>,
    /// The sheet the new one goes next to, and whether after it; none for last.
    pub next_to: Option<(String, bool)>,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
}

impl Store {
    /// Deletes or renames a worksheet of the original of an adopted workbook,
    /// or of the proposal of `id`: export does it after every other edit. A
    /// deleted sheet's content page goes, with the operations and value
    /// edits recorded on it.
    pub fn change_worksheet(
        &self,
        id: &str,
        proposal: bool,
        edit: &SheetChangeEdit,
    ) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false).map_err(fails_check)?;
        if let Some(base) = &edit.base
            && *base != inspected.fingerprint
        {
            return Err(base_changed(&inspected));
        }
        let extraction = &inspected.extraction;
        if !identity::is_excel(extraction) {
            return Err(rejection(
                "unsupported_format",
                "sheets are deleted and renamed in Excel workbooks; delete PowerPoint slides with documents slides",
            ));
        }
        self.ensure_editable(&inspected)?;
        if crate::data::blank(&edit.reason) {
            return Err(rejection("invalid_reason", "--reason must not be empty"));
        }
        let mappings_path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&mappings_path)?;
        let recorded = array(&mappings["operations"])?.clone();
        let kind = if edit.name.is_some() {
            "rename_sheet"
        } else {
            "delete_sheet"
        };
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
            None => next_operation_id(&recorded, kind.replace('_', "-").as_str()),
        };
        let mut operation = json!({"id":op_id,"kind":kind,"sheet":edit.sheet,"reason":edit.reason});
        if let Some(name) = &edit.name {
            operation["name"] = json!(name);
        }
        if let Some(existing) = recorded.iter().find(|o| o["id"] == op_id.as_str()) {
            if *existing == operation {
                return Ok(
                    json!({"state":"unchanged","operation":operation,"content":inspected.fingerprint}),
                );
            }
            return Err(Rejection(json!({"code":"operation_id_conflict","message":format!("operation {op_id} is already recorded with other settings; choose another --id, or omit --id to have one generated"),"recorded":existing})).into());
        }
        let (adding, renaming) = recorded_of(&recorded, &edit.sheet);
        if let Some(adding) = adding {
            return Err(blocked(
                id,
                proposal,
                adding,
                format!(
                    "{} is not in the original yet: the pending operation {} adds it. Take that operation back{}",
                    edit.sheet,
                    adding["id"].as_str().unwrap_or_default(),
                    if edit.name.is_some() {
                        ", and add the sheet by the other name"
                    } else {
                        " to be without the sheet"
                    }
                ),
            ));
        }
        ensure_sheet(&inspected, &edit.sheet)?;
        let mut dropped: Vec<String> = vec![];
        let mut values = recorded.clone();
        if let Some(renaming) = renaming {
            if edit.name.is_some() {
                return Err(blocked(
                    id,
                    proposal,
                    renaming,
                    format!(
                        "{} is renamed {} already by the pending operation {}; take that operation back, then rename the sheet",
                        edit.sheet,
                        renaming["name"].as_str().unwrap_or_default(),
                        renaming["id"].as_str().unwrap_or_default()
                    ),
                ));
            }
            // A sheet that goes is not renamed.
            self.ensure_sheets_named(&dir, &inspected, &recorded, renaming, true)?;
            values.retain(|operation| operation["id"] != renaming["id"]);
            dropped.extend(renaming["id"].as_str().map(str::to_owned));
        }
        values.push(operation.clone());
        excel::parse_sheet_changes(&values, &extraction.sheets)
            .map_err(|error| rejection("invalid_sheet", format!("{error:#}")))?;
        let mut planned = Planned::new();
        let mut removed_pages = vec![];
        let mut dropped_edits = 0;
        if edit.name.is_none() {
            let (index, sheet) = extraction
                .sheets
                .iter()
                .enumerate()
                .find(|(_, sheet)| {
                    sheet["name"] == edit.sheet.as_str() && sheet["added_by"].is_null()
                })
                .context("deleted sheet missing")?;
            let page = identity::page_id(&sheet.fields, index);
            // What is recorded on the sheet goes with it.
            dropped.extend(
                values
                    .iter()
                    .filter(|o| !excel::is_sheet_operation(o) && o["sheet"] == edit.sheet.as_str())
                    .filter_map(|o| o["id"].as_str().map(str::to_owned)),
            );
            let gone: BTreeSet<&str> = dropped.iter().map(String::as_str).collect();
            values.retain(|o| !o["id"].as_str().is_some_and(|id| gone.contains(id)));
            let mut layout = identity::load(&dir, extraction, &Planned::new())?;
            // The formulas of the sheet itself go with it.
            for (other, sheet) in layout.sheets.iter().filter(|(other, _)| **other != page) {
                let frames = sheet["formulas"]
                    .as_object()
                    .into_iter()
                    .flat_map(|f| f.values())
                    .filter_map(|target| target["written_after"].as_str());
                for frame in frames {
                    if gone.contains(frame) {
                        return Err(rejection(
                            "operation_has_dependents",
                            format!(
                                "formulas of {} are written as the cells stand after {frame}, which goes with {}; clear them with documents values first",
                                sheet["name"].as_str().unwrap_or(other),
                                edit.sheet
                            ),
                        ));
                    }
                }
            }
            // Those another sheet's deletion took out come back with it.
            let keeping: Vec<&str> =
                super::deleted_values::written_after(&mappings, |after| gone.contains(after))
                    .into_iter()
                    .filter(|(_, sheet)| *sheet != edit.sheet)
                    .map(|(deletion, _)| deletion)
                    .collect();
            if !keeping.is_empty() {
                return Err(Rejection(json!({"code":"operation_has_dependents","message":format!("operations {} deleted cells holding formulas written as the cells stand after an operation that goes with {}; remove them first, the last first, and clear the formulas with documents values", keeping.join(", "), edit.sheet),"dependents":keeping})).into());
            }
            if let Some(file) = inspected.page_files.get(&page) {
                let content = self.read_content_grid_with(&dir, file, extraction, &layout)?;
                let held = super::deleted_values::of_sheet(
                    &content,
                    (&page, layout.sheet(&page)?),
                    sheet,
                    &excel::parse_operations(&recorded, &extraction.sheets)?,
                )?;
                super::deleted_values::keep(&mut mappings, &op_id, &edit.sheet, held);
                planned.insert(file.clone(), None);
                removed_pages.push(file.clone());
            }
            layout.sheets.remove(&page);
            identity::forget(&mut layout, &dropped);
            let entries: Vec<Value> = array(&mappings["entries"])?
                .iter()
                .filter(|e| e["page"] != page.as_str())
                .cloned()
                .collect();
            mappings["entries"] = json!(entries);
            let omissions: Vec<Value> = array(&mappings["omissions"])?
                .iter()
                .filter(|o| o["target"]["sheet"] != edit.sheet.as_str())
                .cloned()
                .collect();
            mappings["omissions"] = json!(omissions);
            let on_sheet = |e: &Value| e["sheet"] == edit.sheet.as_str();
            dropped_edits = array(&mappings["value_edits"])?
                .iter()
                .flat_map(|record| record["edits"].as_array().into_iter().flatten())
                .filter(|e| on_sheet(e))
                .count();
            super::mapping::drop_value_edits(&mut mappings["value_edits"], on_sheet);
            planned.insert(
                "layout.yml".into(),
                Some(identity::stored(layout, extraction)?),
            );
        }
        let order = sheet_order(inspected.original_extraction(), &values)?;
        mappings["operations"] = Value::Array(values);
        planned.insert(
            "mappings.yml".to_owned(),
            Some(stored_mappings(&mappings_path, &mappings)?),
        );
        let checked = self
            .inspect_with(&dir, false, &planned)
            .map_err(|error| rejection("validation_failed", format!("{error:#}")))?;
        if !self.tried_later() {
            let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
            let book = Source::open(&source)?;
            self.try_writing(&dir, &checked, &planned, &book, true)?;
        }
        let mut report = json!({"operation":operation,"sheets":order});
        if !removed_pages.is_empty() {
            report["removed_pages"] = json!(removed_pages);
        }
        if !dropped.is_empty() {
            report["dropped_operations"] = json!(dropped);
        }
        if dropped_edits > 0 {
            report["dropped_edits"] = json!(dropped_edits);
        }
        if edit.dry_run {
            report["state"] = json!("planned");
            report["content"] = json!(checked.fingerprint);
            return Ok(report);
        }
        self.commit(&dir, &planned, &inspected.fingerprint)?;
        report["state"] = json!("written");
        report["content"] = json!(checked.fingerprint);
        self.written(id, &dir, checked);
        Ok(report)
    }

    /// Adds an empty worksheet or a copy of one to an adopted workbook, or to
    /// the proposal of `id`, with its content page.
    pub fn add_worksheet(&self, id: &str, proposal: bool, edit: &WorksheetEdit) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false).map_err(fails_check)?;
        if let Some(base) = &edit.base
            && *base != inspected.fingerprint
        {
            return Err(base_changed(&inspected));
        }
        let extraction = &inspected.extraction;
        if !identity::is_excel(extraction) {
            return Err(rejection(
                "unsupported_format",
                "sheets are added to Excel workbooks; add PowerPoint slides with documents slides",
            ));
        }
        self.ensure_editable(&inspected)?;
        if crate::data::blank(&edit.reason) {
            return Err(rejection("invalid_reason", "--reason must not be empty"));
        }
        let mappings_path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&mappings_path)?;
        let recorded = array(&mappings["operations"])?.clone();
        let kind = if edit.from.is_some() {
            "copy_sheet"
        } else {
            "add_sheet"
        };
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
            None => sheet_operation_id(&recorded, inspected.original_extraction(), kind),
        };
        let mut operation = json!({"id":op_id,"kind":kind,"name":edit.name,"reason":edit.reason});
        if let Some(from) = &edit.from {
            operation["from"] = json!(from);
        }
        match &edit.next_to {
            Some((sheet, true)) => operation["after"] = json!(sheet),
            Some((sheet, false)) => operation["before"] = json!(sheet),
            None => {}
        }
        if let Some(existing) = recorded.iter().find(|o| o["id"] == op_id.as_str()) {
            if *existing == operation {
                return Ok(
                    json!({"state":"unchanged","operation":operation,"content":inspected.fingerprint}),
                );
            }
            return Err(Rejection(json!({"code":"operation_id_conflict","message":format!("operation {op_id} is already recorded with other settings; choose another --id, or omit --id to have one generated"),"recorded":existing})).into());
        }
        // The part and the page of the sheet are named by the ID.
        if !excel::sheet_id_free(&op_id, &inspected.original_extraction().sheets) {
            return Err(rejection(
                "invalid_operation_id",
                format!(
                    "--id {op_id} names no new sheet: an ID made of digits alone, or one a sheet of the original was added by, is a sheet's already; choose another --id, or omit --id to have one generated"
                ),
            ));
        }
        for sheet in edit
            .from
            .iter()
            .chain(edit.next_to.iter().map(|(sheet, _)| sheet))
        {
            ensure_sheet(&inspected, sheet)?;
        }
        if let Some(from) = &edit.from
            && let (Some(adding), _) = recorded_of(&recorded, from)
        {
            let copied = adding["from"].as_str().unwrap_or_default();
            return Err(rejection(
                "invalid_sheet",
                format!(
                    "{from} is not in the original yet: the pending operation {} adds it, and a sheet is copied from the original. {}, or export and apply the document first",
                    adding["id"].as_str().unwrap_or_default(),
                    if copied.is_empty() {
                        "Add another empty sheet".to_owned()
                    } else {
                        format!("Copy {copied}, which it is a copy of")
                    }
                ),
            ));
        }
        let mut values = recorded.clone();
        values.push(operation.clone());
        let parsed = excel::parse_sheet_operations(&values, &extraction.sheets)
            .map_err(|error| rejection("invalid_sheet", format!("{error:#}")))?;
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        let book = Source::open(&source)?;
        // What the sheet holds that is not copied is told before its page is
        // made of the rest.
        if edit.from.is_some()
            && let Source::Excel(book) = &book
        {
            excel::ensure_sheets_copied(book, &parsed)
                .map_err(|error| rejection("invalid_sheet", format!("{error:#}")))?;
        }
        let added = parsed.last().context("sheet operation missing")?;
        let page_id = excel::sheet_page(&op_id);
        let after = operated_extraction(extraction, &json!(values))?;
        let sheet = after
            .sheets
            .iter()
            .find(|sheet| sheet["page"] == page_id.as_str())
            .context("added sheet missing")?;
        let file = format!("content/{}", excel::filename(&edit.name));
        if under(&dir, &file)?.exists() {
            return Err(rejection(
                "page_exists",
                format!("{file} already exists; choose another --name"),
            ));
        }
        self.check_record_paths(id, [file.as_str()], None)
            .map_err(|error| rejection("path_too_long", format!("{error:#}")))?;
        let mut layout = identity::load(&dir, extraction, &Planned::new())?;
        let mut copied_operations = vec![];
        let page = match &added.from {
            Some(from) => {
                // A copy is made of the sheet as the original holds it, so its
                // page cannot hold the rows, columns and cells operations add to
                // or take from it; the formats, placements, pictures and what
                // cells carry recorded on it are recorded on the copy too.
                let edited: Vec<&Value> = recorded
                    .iter()
                    .filter(|o| o["sheet"] == from.as_str() && !excel::is_sheet_operation(o))
                    .collect();
                let structural: Vec<&str> = edited
                    .iter()
                    .filter(|o| !COPIED.contains(&o["kind"].as_str().unwrap_or_default()))
                    .filter_map(|o| o["id"].as_str())
                    .collect();
                if !structural.is_empty() {
                    return Err(rejection(
                        "invalid_sheet",
                        format!(
                            "{from} has rows, columns, cells or tables changed by the pending operations {}, which a copy cannot hold; copy the sheet before such changes, or take those operations back (the last first)",
                            structural.join(", ")
                        ),
                    ));
                }
                let tables = excel::copied_tables(&extraction.sheets, &parsed)?;
                let names = tables.get(&op_id).map_or(&[][..], Vec::as_slice);
                // Edits name the sheet by the name it is given too.
                let renamed = recorded_of(&recorded, from).1;
                let renamed = renamed.and_then(|renaming| renaming["name"].as_str());
                let own = |formula: &str| -> Result<String> {
                    let formula = match renamed {
                        Some(name) => excel::copied_formula(formula, name, &edit.name, &[])?,
                        None => formula.to_owned(),
                    };
                    excel::copied_formula(&formula, from, &edit.name, names)
                };
                for operation in edited {
                    let mut again = operation.clone();
                    each_formula(&mut again, &RULE_FORMULAS, &mut |formula| {
                        *formula = own(formula)?;
                        Ok(())
                    })?;
                    let source_id = string(&operation["id"])?;
                    again["id"] = json!(format!("{op_id}-{source_id}"));
                    again["sheet"] = json!(edit.name);
                    if let Some(drawing) = operation["drawing"].as_str()
                        && let Some((_, number)) = drawing.rsplit_once('#')
                    {
                        again["drawing"] =
                            json!(format!("{}#{number}", excel::copied_drawing_part(&op_id)));
                    }
                    copied_operations.push(again);
                }
                let (index, _) = extraction
                    .sheets
                    .iter()
                    .enumerate()
                    .find(|(_, sheet)| sheet["name"] == from.as_str())
                    .context("copied sheet missing")?;
                let source_page = identity::page_id(&extraction.sheets[index].fields, index);
                let source_file = inspected
                    .page_files
                    .get(&source_page)
                    .with_context(|| format!("{from} has no content page {source_page}"))?;
                // The copy's layout: the sheet's, its drawings the copy's own.
                let mut copy = layout.sheet(&source_page)?.to_value();
                if let Some(part) = extraction.sheets[index]["drawings"][0]["part"].as_str() {
                    let text = serde_json::to_string(&copy)?.replace(
                        &format!("{part}#"),
                        &format!("{}#", excel::copied_drawing_part(&op_id)),
                    );
                    copy = serde_json::from_str(&text)?;
                }
                copy["name"] = json!(edit.name);
                layout
                    .sheets
                    .insert(page_id.clone(), LayoutSheet::from_value(copy)?);
                // The page's values, its formulas named for the copy.
                let mut page = self.read_content(&dir, source_file, extraction)?;
                let prefix = |page: &str| format!("c-{}-", page.trim_start_matches("sheet-"));
                let (old, new) = (prefix(&source_page), prefix(&page_id));
                for pointer in ["/blocks/formulas/rows", "/fonts/formulas"] {
                    if let Some(rows) = page.pointer_mut(pointer).and_then(Value::as_object_mut) {
                        let taken = std::mem::take(rows);
                        for (key, mut value) in taken {
                            if pointer.starts_with("/blocks")
                                && let Some(text) = value["formula"].as_str()
                            {
                                let formula = text.trim_start_matches('=');
                                value["formula"] = json!(format!("={}", own(formula)?));
                            }
                            let key = match key.strip_prefix(&old) {
                                Some(rest) => format!("{new}{rest}"),
                                None => key,
                            };
                            rows.insert(key, value);
                        }
                    }
                }
                page["page_id"] = json!(page_id);
                page["title"] = json!(edit.name);
                page
            }
            None => {
                let note = array(&extraction["findings"])?
                    .iter()
                    .find(|f| f["code"] == "R001")
                    .map(|f| f["message"].clone())
                    .unwrap_or(json!(""));
                layout
                    .sheets
                    .insert(page_id.clone(), identity::initial_sheet(sheet)?);
                super::import::initial_page(sheet, &page_id, &note)?
            }
        };
        identity::check_axes(&layout)?;
        let copied: Vec<Value> = copied_operations.iter().map(|o| o["id"].clone()).collect();
        values.extend(copied_operations);
        // The drawings of the copy are read where its own operations leave
        // them, with the lines between them.
        let after = operated_extraction(extraction, &json!(values))?;
        layout.placements =
            std::sync::Arc::new(excel::parse_place_operations(&values, &after.sheets)?);
        layout.pictures =
            std::sync::Arc::new(excel::parse_picture_operations(&values, &after.sheets)?);
        let structural = excel::parse_operations(&values, &after.sheets)?;
        elements::geometry(&mut layout, &after, &structural)?;
        let body = elements::encode(page, &mut layout, None)?;
        let mut planned = Planned::new();
        planned.insert(file.clone(), Some(elements::content_bytes(&body, &layout)?));
        mappings["operations"] = Value::Array(values);
        planned.insert(
            "mappings.yml".to_owned(),
            Some(stored_mappings(&mappings_path, &mappings)?),
        );
        planned.insert(
            "layout.yml".into(),
            Some(identity::stored(layout, extraction)?),
        );
        let checked = self
            .inspect_with(&dir, false, &planned)
            .map_err(|error| rejection("validation_failed", format!("{error:#}")))?;
        // Every pending change is written once to a scratch copy with the
        // sheet, as export will write them.
        if !self.tried_later() {
            self.try_writing(&dir, &checked, &planned, &book, true)?;
        }
        let mut report = json!({
            "operation":operation,
            "page":page_id,
            "added_pages":[file],
            "sheets":sheet_order(inspected.original_extraction(), array(&mappings["operations"])?)?,
        });
        if !copied.is_empty() {
            report["copied_operations"] = json!(copied);
        }
        if edit.dry_run {
            report["state"] = json!("planned");
            report["content"] = json!(checked.fingerprint);
            return Ok(report);
        }
        self.commit(&dir, &planned, &inspected.fingerprint)?;
        report["state"] = json!("written");
        report["content"] = json!(checked.fingerprint);
        self.written(id, &dir, checked);
        Ok(report)
    }
}

impl Store {
    /// Refuses to take the sheet operation `removed` of the operations
    /// `recorded` on the document in `dir` back while a formula, rule or link
    /// recorded, or one a deletion took out, names a sheet by the name it gives: Excel would ask for a
    /// file in its place. What is recorded on a sheet it adds goes with it,
    /// and so does what is on a renamed sheet `deleted`.
    pub(super) fn ensure_sheets_named(
        &self,
        dir: &Path,
        inspected: &Inspection,
        recorded: &[Value],
        removed: &Value,
        deleted: bool,
    ) -> Result<()> {
        let Some(name) = removed["name"].as_str() else {
            return Ok(());
        };
        // Its own name in other letters names the sheet without it too.
        let renamed = removed["sheet"].as_str();
        if renamed.is_some_and(|sheet| sheet.to_lowercase() == name.to_lowercase()) {
            return Ok(());
        }
        let goes = if deleted { renamed } else { Some(name) };
        let removed_id = removed["id"].as_str().unwrap_or_default();
        let named = |formula: &str| excel::names_sheet(formula, name);
        let mut dependents: Vec<&str> = vec![];
        for operation in recorded {
            if excel::is_sheet_operation(operation) || operation["sheet"].as_str() == goes {
                continue;
            }
            let mut names = false;
            let [a, b, c] = RULE_FORMULAS;
            each_formula(
                &mut operation.clone(),
                &[a, b, c, LINK_PLACE],
                &mut |text| {
                    names |= named(text)?;
                    Ok(())
                },
            )?;
            if names {
                dependents.extend(operation["id"].as_str());
            }
        }
        // The formulas of cells a deletion took out come back with them.
        for record in inspected.mappings[super::deleted_values::LIST]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|record| record["sheet"].as_str() != goes)
        {
            for value in record["values"].as_array().into_iter().flatten() {
                if let Some(formula) = value["formula"].as_str()
                    && named(formula)?
                {
                    dependents.extend(record["operation"].as_str());
                    break;
                }
            }
        }
        let mut places: Vec<String> = vec![];
        if inspected.source_current {
            let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
            let writeback =
                self.writeback(dir, inspected, &Planned::new(), &Source::open(&source)?)?;
            let given = |formula: &&Value| formula["formula"] == true;
            for change in writeback
                .formulas
                .iter()
                .chain(writeback.changes.iter().filter(given))
            {
                let (Some(sheet), Some(formula)) =
                    (change["sheet"].as_str(), change["after"].as_str())
                else {
                    continue;
                };
                if Some(sheet) != goes && named(formula)? {
                    let cell = change["final_cell"].as_str().or(change["cell"].as_str());
                    places.push(format!("{sheet}!{}", cell.unwrap_or_default()));
                }
            }
        }
        let (mut naming, mut first) = (vec![], vec![]);
        if !dependents.is_empty() {
            naming.push(format!("operations {}", dependents.join(", ")));
            first.push("take those operations back, the last first");
        }
        if !places.is_empty() {
            let more = places.len().saturating_sub(MOST_PLACES);
            places.truncate(MOST_PLACES);
            let more = match more {
                0 => String::new(),
                more => format!(" and {more} more cells"),
            };
            naming.push(format!("the formulas of {}{more}", places.join(", ")));
            first.push("change those formulas with documents values");
        }
        if naming.is_empty() {
            return Ok(());
        }
        let message = format!(
            "{} name the sheet {name}, which only the operation {removed_id} gives; first {}",
            naming.join(" and "),
            first.join(" and ")
        );
        let mut refusal = json!({"code":"operation_has_dependents","message":message});
        if !dependents.is_empty() {
            refusal["dependents"] = json!(dependents);
        }
        Err(Rejection(refusal).into())
    }
}

/// The most places a refusal names.
const MOST_PLACES: usize = 10;

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn add(name: &str, from: Option<&str>) -> WorksheetEdit {
        WorksheetEdit {
            name: name.into(),
            from: from.map(str::to_owned),
            next_to: None,
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
        }
    }

    fn change(sheet: &str, name: Option<&str>) -> SheetChangeEdit {
        SheetChangeEdit {
            sheet: sheet.into(),
            name: name.map(str::to_owned),
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
        }
    }

    #[test]
    fn an_empty_sheet_goes_where_it_is_told() {
        let project = Project::orders();
        let mut edit = add("間", None);
        edit.next_to = Some(("T".into(), false));
        let report = project.store.add_worksheet(BOOK, false, &edit).unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(report["operation"]["id"], "add-sheet-1");
        assert_eq!(report["operation"]["before"], "T");
        assert_eq!(report["sheets"], json!(["S", "間", "T"]));
        let edit = add("末尾", None);
        let report = project.store.add_worksheet(BOOK, false, &edit).unwrap();
        assert_eq!(report["sheets"], json!(["S", "間", "T", "末尾"]));
        assert!(project.shown("間").is_empty());
    }

    /// The copy holds what the sheet holds now, with the edits made since
    /// import, and reads itself where the sheet reads itself.
    #[test]
    fn a_copy_takes_the_current_values_and_its_own_formulas() {
        let project = Project::workbook(&book(&cells(&[
            ("A1", "元"),
            ("B1", "2"),
            ("C1", "=S!B1*2"),
        ])));
        project
            .values(json!([{"sheet":"S","cell":"A1","before":"元","after":"改"}]))
            .unwrap();
        let mut edit = add("Copy", Some("S"));
        edit.next_to = Some(("S".into(), true));
        let report = project.store.add_worksheet(BOOK, false, &edit).unwrap();
        assert_eq!(report["operation"]["id"], "copy-sheet-1");
        assert_eq!(project.shown("Copy"), ["A1=改", "B1=2", "C1==Copy!B1*2"]);
        assert_eq!(project.shown("S"), ["A1=改", "B1=2", "C1==S!B1*2"]);
    }

    /// The cells of a copy keep their fonts through the edits after it, and
    /// take others.
    #[test]
    fn a_copy_keeps_its_fonts_when_the_document_is_edited_on() {
        let project = Project::workbook(&book(&cells(&[("A1", "元"), ("B1", "先")])));
        let edit = add("Copy", Some("S"));
        project.store.add_worksheet(BOOK, false, &edit).unwrap();
        project
            .values(json!([{"sheet":"S","cell":"A1","before":"元","after":"改"}]))
            .unwrap();
        for (cell, size) in [("A1", 20), ("B1", 30)] {
            project
                .values(json!([{"sheet":"Copy","cell":cell,
                    "font":{"before":{"size":11},"after":{"size":size}}}]))
                .unwrap();
        }
        let dir = project.store.document(BOOK).unwrap();
        let inspected = project.store.inspect(&dir, false).unwrap();
        let given: Vec<Value> = super::super::value_edit::font_changes(&inspected)
            .unwrap()
            .iter()
            .map(|change| json!([change["sheet"], change["cell"], change["after"]["size"]]))
            .collect();
        assert_eq!(
            given,
            [json!(["Copy", "A1", 20]), json!(["Copy", "B1", 30])]
        );
    }

    #[test]
    fn names_excel_does_not_take_are_refused() {
        let project = Project::orders();
        let before = project.files();
        let store = &project.store;
        for name in ["t", "", "a/b", "[x]", &"長".repeat(32)] {
            assert!(
                store.add_worksheet(BOOK, false, &add(name, None)).is_err(),
                "{name}"
            );
            assert_eq!(
                code(store.change_worksheet(BOOK, false, &change("S", Some(name)))),
                "invalid_sheet",
                "{name}"
            );
        }
        assert!(project.files() == before);
    }

    #[test]
    fn a_deleted_sheet_takes_its_operations_and_edits_along() {
        let project = Project::workbook(
            &book(&cells(&[("A1", "残る")]))
                .and_sheet("消す", worksheet(&cells(&[("A1", "値"), ("A2", "下")]))),
        );
        let after = || Position::After("1".into());
        let mut insertion = sheet_edit(
            "rows",
            Axis::Rows,
            EditKind::Insert {
                position: after(),
                count: Some(1),
                style_from: None,
                no_merges: false,
                values: None,
            },
        );
        insertion.sheet = "消す".into();
        project.store.edit_sheet(BOOK, false, &insertion).unwrap();
        project.insert_rows("kept", after(), 1).unwrap();
        project
            .values(json!([{"sheet":"消す","cell":"A1","before":"値","after":"新"}]))
            .unwrap();
        let report = project
            .store
            .change_worksheet(BOOK, false, &change("消す", None))
            .unwrap();
        assert_eq!(report["sheets"], json!(["S"]));
        assert_eq!(report["dropped_operations"], json!(["rows"]));
        assert_eq!(report["dropped_edits"], 1);
        assert_eq!(report["removed_pages"].as_array().unwrap().len(), 1);
        assert_eq!(project.operation_ids(), ["kept", "delete-sheet-1"]);
        let dir = project.store.document(BOOK).unwrap();
        let mappings = read_mappings(&dir.join("mappings.yml")).unwrap();
        let edits = mappings["value_edits"].as_array();
        assert!(edits.is_none_or(Vec::is_empty));
    }

    /// The formulas of the sheet deleted go with it, whatever they are
    /// written after; one of another sheet stands in the way.
    #[test]
    fn a_deleted_sheet_takes_its_formulas_along() {
        let edited = || {
            let project = Project::workbook(
                &book(&cells(&[("A1", "1"), ("A2", "2")]))
                    .and_sheet("T", worksheet(&cells(&[("A1", "残る")]))),
            );
            project
                .insert_rows("rows", Position::After("1".into()), 1)
                .unwrap();
            project
        };
        let give = |project: &Project, sheet: &str, cell: &str, formula: &str| {
            project
                .values(json!([{"sheet":sheet,"cell":cell,"before":null,"after":formula,"formula":true,"written_after":"rows"}]))
                .unwrap();
        };
        let project = edited();
        give(&project, "S", "B1", "=A3*2");
        let report = project
            .store
            .change_worksheet(BOOK, false, &change("S", None))
            .unwrap();
        assert_eq!(report["dropped_operations"], json!(["rows"]));
        assert_eq!(project.shown("T"), ["A1=残る"]);
        let project = edited();
        give(&project, "T", "B1", "=S!A3*2");
        let delete = || {
            project
                .store
                .change_worksheet(BOOK, false, &change("S", None))
        };
        assert_eq!(code(delete()), "operation_has_dependents");
        // Deleted with its row, it would come back naming that operation.
        let mut deletion = sheet_edit(
            "gone",
            Axis::Rows,
            EditKind::Delete {
                from: "1".into(),
                count: 1,
            },
        );
        deletion.sheet = "T".into();
        project.store.edit_sheet(BOOK, false, &deletion).unwrap();
        let refusal = refused(delete());
        assert_eq!(refusal["code"], "operation_has_dependents");
        assert_eq!(refusal["dependents"], json!(["gone"]));
    }

    /// openpyxl declares the prefix of relationships on each sheet of
    /// workbook.xml, not on its root.
    #[test]
    fn a_sheet_is_added_where_the_workbook_declares_no_relationship_prefix() {
        let project = Project::workbook(&book(&cells(&[("A1", "元")])).part(
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheets><sheet xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" name="S" sheetId="1" r:id="r1"/></sheets></workbook>"#,
        ));
        for edit in [add("空", None), add("写し", Some("S"))] {
            project.store.add_worksheet(BOOK, false, &edit).unwrap();
        }
        assert_eq!(project.shown("写し"), ["A1=元"]);
        assert!(project.shown("空").is_empty());
    }

    #[test]
    fn a_sheet_renamed_is_listed_under_its_new_name() {
        let project = Project::orders();
        let report = project
            .store
            .change_worksheet(BOOK, false, &change("S", Some("注文")))
            .unwrap();
        assert_eq!(report["operation"]["kind"], "rename_sheet");
        assert_eq!(report["sheets"], json!(["注文", "T"]));
        assert!(report.get("removed_pages").is_none());
    }

    #[test]
    fn the_last_sheet_and_unknown_sheets_are_not_deleted() {
        let project = Project::workbook(&book(&cells(&[("A1", "a")])));
        for (sheet, refused) in [("S", "invalid_sheet"), ("無い", "sheet_not_found")] {
            let edit = change(sheet, None);
            assert_eq!(
                code(project.store.change_worksheet(BOOK, false, &edit)),
                refused
            );
        }
    }

    /// A refusal of an edit of a sheet that pending operations stand in the
    /// way of names the operation and the command taking it back.
    #[test]
    fn a_refusal_names_the_operation_to_take_back() {
        let project = Project::orders();
        let store = &project.store;
        store.add_worksheet(BOOK, false, &add("新", None)).unwrap();
        store
            .change_worksheet(BOOK, false, &change("S", Some("注文")))
            .unwrap();
        for (sheet, name, operation) in [
            ("新", None, "add-sheet-1"),
            ("新", Some("別"), "add-sheet-1"),
            ("S", Some("別"), "rename-sheet-1"),
        ] {
            let reply = refused(store.change_worksheet(BOOK, false, &change(sheet, name)));
            assert_eq!(reply["code"], "invalid_sheet", "{reply}");
            assert!(
                reply["message"].as_str().unwrap().contains(operation),
                "{reply}"
            );
            assert_eq!(
                reply["next_actions"],
                json!([format!(
                    "arp4 documents operations remove {BOOK} {operation}"
                )]),
            );
        }
        let reply = refused(store.add_worksheet(BOOK, false, &add("写し", Some("新"))));
        assert_eq!(reply["code"], "invalid_sheet");
        // The new name is no name of the edits: the original's is told.
        let reply = refused(store.change_worksheet(BOOK, false, &change("注文", None)));
        assert_eq!(reply["code"], "sheet_not_found");
        assert!(reply["message"].as_str().unwrap().contains('S'), "{reply}");
    }

    #[test]
    fn a_renamed_sheet_is_copied_and_its_deletion_takes_the_renaming_back() {
        let project = Project::workbook(
            &book(&cells(&[("A1", "2"), ("B1", "=S!A1*2")]))
                .and_sheet("T", worksheet(&cells(&[("A1", "残る")]))),
        );
        let store = &project.store;
        let rename = |name: &str| store.change_worksheet(BOOK, false, &change("S", Some(name)));
        // Its own name in other letters is a new one.
        rename("s").unwrap();
        store
            .remove_operation(BOOK, false, "rename-sheet-1", None, false)
            .unwrap();
        rename("注文").unwrap();
        store
            .add_worksheet(BOOK, false, &add("写し", Some("S")))
            .unwrap();
        assert_eq!(project.shown("写し"), ["A1=2", "B1==写し!A1*2"]);
        assert_eq!(project.shown("S"), ["A1=2", "B1==S!A1*2"]);
        let report = store
            .change_worksheet(BOOK, false, &change("S", None))
            .unwrap();
        assert_eq!(report["dropped_operations"], json!(["rename-sheet-1"]));
        assert_eq!(report["sheets"], json!(["T", "写し"]));
        assert_eq!(project.operation_ids(), ["copy-sheet-1", "delete-sheet-1"]);
    }

    /// Formulas naming the sheet still do when a renaming in other letters is
    /// taken back, and those on a sheet go with it.
    #[test]
    fn formulas_that_name_a_sheet_without_its_renaming_do_not_keep_it() {
        let project = Project::workbook(
            &book(&cells(&[("A1", "2")])).and_sheet("T", worksheet(&cells(&[("A1", "残る")]))),
        );
        let store = &project.store;
        let formula = |sheet: &str, formula: &str| {
            project
                .values(json!([{"sheet":sheet,"cell":"B2","before":null,"after":formula,"formula":true}]))
                .unwrap();
        };
        let change = |name: Option<&str>| store.change_worksheet(BOOK, false, &change("S", name));
        change(Some("s")).unwrap();
        formula("T", "=S!A1");
        store
            .remove_operation(BOOK, false, "rename-sheet-1", None, false)
            .unwrap();
        change(Some("注文")).unwrap();
        formula("S", "=注文!A1");
        let report = change(None).unwrap();
        assert_eq!(report["dropped_operations"], json!(["rename-sheet-1"]));
    }

    /// The formulas, rules and links naming a sheet by the name an operation
    /// gives it would name no sheet without it.
    #[test]
    fn a_name_formulas_use_is_not_taken_back() {
        let project = Project::orders();
        let store = &project.store;
        store.add_worksheet(BOOK, false, &add("新", None)).unwrap();
        project
            .values(
                json!([{"sheet":"S","cell":"D2","before":null,"after":"=新!A1","formula":true}]),
            )
            .unwrap();
        let taken = || store.remove_operation(BOOK, false, "add-sheet-1", None, false);
        let reply = refused(taken());
        assert_eq!(reply["code"], "operation_has_dependents");
        assert!(
            reply["message"].as_str().unwrap().contains("S!D2"),
            "{reply}"
        );
        assert!(reply["dependents"].is_null(), "{reply}");
        project
            .values(json!([{"sheet":"S","cell":"D2","before":"=新!A1","after":null}]))
            .unwrap();
        taken().unwrap();
        assert!(project.operation_ids().is_empty());
    }

    /// The part and the page of a sheet are named by the ID of its
    /// operation, and stay the sheet's after apply.
    #[test]
    fn a_sheet_takes_an_id_no_sheet_was_added_by() {
        let sheet = worksheet(&cells(&[("A1", "前の追加")]));
        let project = Project::workbook(
            &book(&cells(&[("A1", "元")]))
                .part("xl/worksheets/sheet-add-sheet-1.xml", sheet)
                .part("xl/workbook.xml", r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="r1"/><sheet name="N" sheetId="2" r:id="r2"/></sheets></workbook>"#)
                .part("xl/_rels/workbook.xml.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="r2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet-add-sheet-1.xml"/></Relationships>"#),
        );
        for id in ["2", "add-sheet-1"] {
            let mut edit = add("新", None);
            edit.id = Some(id.into());
            assert_eq!(
                code(project.store.add_worksheet(BOOK, false, &edit)),
                "invalid_operation_id"
            );
        }
        let report = project
            .store
            .add_worksheet(BOOK, false, &add("新", None))
            .unwrap();
        assert_eq!(report["operation"]["id"], "add-sheet-2");
    }

    #[test]
    fn dry_runs_and_refused_requests_write_nothing() {
        let project = Project::orders();
        let before = project.files();
        let store = &project.store;
        let mut planned = add("新", None);
        planned.dry_run = true;
        let report = store.add_worksheet(BOOK, false, &planned).unwrap();
        assert_eq!(report["state"], "planned");
        assert_ne!(report["content"], project.content());
        let mut planned = change("T", None);
        planned.dry_run = true;
        let report = store.change_worksheet(BOOK, false, &planned).unwrap();
        assert_eq!(report["state"], "planned");

        type Change = fn(&mut WorksheetEdit);
        let cases: [(&str, Change); 3] = [
            ("base_changed", |e| e.base = Some("0".repeat(64))),
            ("invalid_reason", |e| e.reason = " ".into()),
            ("invalid_operation_id", |e| e.id = Some("a b".into())),
        ];
        for (expected, alter) in cases {
            let mut edit = add("新", None);
            alter(&mut edit);
            assert_eq!(code(store.add_worksheet(BOOK, false, &edit)), expected);
            let edit = SheetChangeEdit {
                sheet: "T".into(),
                name: None,
                id: edit.id,
                reason: edit.reason,
                base: edit.base,
                dry_run: false,
            };
            assert_eq!(code(store.change_worksheet(BOOK, false, &edit)), expected);
        }
        assert!(project.files() == before);
    }

    #[test]
    fn a_sheet_operation_given_again_is_unchanged() {
        let project = Project::orders();
        let mut edit = add("新", None);
        edit.id = Some("new".into());
        project.store.add_worksheet(BOOK, false, &edit).unwrap();
        let again = project.store.add_worksheet(BOOK, false, &edit).unwrap();
        assert_eq!(again["state"], "unchanged");
        edit.name = "別".into();
        assert_eq!(
            code(project.store.add_worksheet(BOOK, false, &edit)),
            "operation_id_conflict"
        );
    }
}
