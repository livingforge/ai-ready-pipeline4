use super::*;
use crate::document_source::InsertedText;

/// What the content of a document writes back to its original: the values,
/// shape texts and formulas that differ from the extraction, the fonts that
/// differ from the original's, the entries left out or unresolved, the cells
/// the operations delete, and the image assets the operations add.
pub(super) struct Writeback {
    pub(super) changes: Vec<Value>,
    pub(super) formulas: Vec<Value>,
    pub(super) fonts: Vec<Value>,
    pub(super) excluded: Vec<Value>,
    pub(super) pending: Vec<Value>,
    pub(super) deleted_cells: Vec<Value>,
    pub(super) assets: BTreeMap<String, Vec<u8>>,
    /// The operations without the renaming of sheets, when some are renamed.
    unrenamed: Option<Vec<Value>>,
}

impl Writeback {
    /// [`Self::edits`] with the sheets by the names the edits call them by,
    /// those they have in the original or are added by, for a trial write
    /// read back by them: only the export and an edit of the sheets
    /// themselves write the sheets renamed.
    pub(super) fn trial_edits<'a>(
        &'a self,
        result: &'a Inspection,
    ) -> Result<crate::document_source::Edits<'a>> {
        let mut edits = self.edits(result)?;
        if let Some(unrenamed) = &self.unrenamed {
            edits.operations = unrenamed;
        }
        Ok(edits)
    }

    /// The edits `patch` writes to the original.
    pub(super) fn edits<'a>(
        &'a self,
        result: &'a Inspection,
    ) -> Result<crate::document_source::Edits<'a>> {
        Ok(crate::document_source::Edits {
            operations: array(&result.mappings["operations"])?,
            changes: &self.changes,
            formulas: &self.formulas,
            fonts: &self.fonts,
            assets: &self.assets,
        })
    }
}

impl Store {
    /// The [`Writeback`] of the inspected document in `dir`, with the files
    /// `planned` it was inspected with, whose original `book` holds. Row, column and slide operations its original cannot take
    /// are refused here, before any output is written.
    pub(super) fn writeback(
        &self,
        dir: &Path,
        result: &Inspection,
        planned: &Planned,
        book: &Source,
    ) -> Result<Writeback> {
        // Inserted slides are written like pages of the original they copy.
        let operated = operated_extraction(&result.extraction, &result.mappings["operations"])?;
        let operations =
            excel::parse_operations(array(&result.mappings["operations"])?, &operated.sheets)?;
        let mut operations_by_sheet: BTreeMap<&str, Vec<excel::StructuralOperation>> =
            BTreeMap::new();
        for operation in &operations {
            operations_by_sheet
                .entry(&operation.sheet)
                .or_default()
                .push(operation.clone());
        }
        let sheet_operations = |sheet: &str| {
            operations_by_sheet
                .get(sheet)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        };
        book.ensure_row_edits_supported(
            &operations,
            array(&result.mappings["operations"])?,
            &InsertedText::new(),
        )?;
        book.ensure_slide_edits_supported(array(&result.mappings["operations"])?)?;
        let assets = operation_assets(array(&result.mappings["operations"])?, &operated.sheets)?;
        let image_assets = self.image_assets(dir, &assets)?;
        let mut changes = vec![];
        let mut formulas = vec![];
        let mut excluded = vec![];
        let mut pending = vec![];
        let mut deleted_cells = vec![];
        // Each cell by sheet and address, so that an entry does not scan its sheet.
        let mut cells = BTreeMap::new();
        for sheet in &operated.sheets {
            let sheet_name = string(&sheet["name"])?;
            let own_operations = sheet_operations(sheet_name);
            let has_deletions = own_operations.iter().any(|operation| {
                matches!(
                    operation.kind,
                    excel::OperationKind::DeleteRows | excel::OperationKind::DeleteColumns
                )
            });
            let mut deleted_rows = BTreeMap::new();
            let mut deleted_columns = BTreeMap::new();
            for cell in &sheet.cells {
                let address = cell.address();
                cells.entry((sheet_name, address)).or_insert(cell);
                if !has_deletions {
                    continue;
                }
                // Cells deleted in a band go by cell, not by row or column.
                if own_operations.iter().any(|operation| !operation.whole()) {
                    if excel::map_coordinate(sheet_name, address, own_operations)?.is_none() {
                        deleted_cells.push(json!({"sheet":sheet_name,"cell":address}));
                    }
                    continue;
                }
                let (column, row) = excel::coordinate(address)?;
                let row_deleted = match deleted_rows.get(&row) {
                    Some(deleted) => *deleted,
                    None => {
                        let deleted = excel::axis_deleted(row, own_operations, true)?;
                        deleted_rows.insert(row, deleted);
                        deleted
                    }
                };
                let column_deleted = match deleted_columns.get(&column) {
                    Some(deleted) => *deleted,
                    None => {
                        let deleted = excel::axis_deleted(column, own_operations, false)?;
                        deleted_columns.insert(column, deleted);
                        deleted
                    }
                };
                if row_deleted || column_deleted {
                    deleted_cells.push(json!({"sheet":sheet_name,"cell":address}));
                }
            }
        }
        // The text of each shape by sheet and extraction ID.
        let mut shapes = BTreeMap::new();
        for sheet in &result.extraction.sheets {
            for drawing in sheet["drawings"].as_array().into_iter().flatten() {
                shapes.insert(
                    (string(&sheet["name"])?, string(&drawing["id"])?),
                    &drawing["text"],
                );
            }
        }
        // The layout, read when a formula edit needs its frame.
        let mut layout: Option<identity::FormulaPlaces> = None;
        let recorded: BTreeSet<&str> = operations.iter().map(|o| o.id.as_str()).collect();
        for (index, e) in result.entries().enumerate() {
            // A cell holding the value the original holds writes nothing:
            // most entries of a large sheet, read without the JSON of each.
            if e.writeback()? == "cell"
                && let Some(MappingTarget::Cell { sheet, cell }) = e.target()?
                && cells
                    .get(&(sheet, cell))
                    .map_or(CellValue::Null, |old| old.value())
                    == result.content[index].value
            {
                continue;
            }
            // An entry the report lists is listed as it is made, not a copy
            // of it: a sheet of formulas has one for each calculated value.
            let e = e.json();
            let listed = match string(&e["writeback"])? {
                "excluded" => Some(&mut excluded),
                "pending" => Some(&mut pending),
                _ => None,
            };
            if let Some(listed) = listed {
                listed.push(e.into_owned());
                continue;
            }
            let e = &*e;
            match string(&e["writeback"])? {
                "cell" => {
                    let new = &result.content[index].value;
                    match mapping_target(&e["target"])?.context("cell writeback requires target")? {
                        MappingTarget::Cell { sheet, cell } => {
                            // A cell the original leaves empty is none of the extraction's.
                            let old = cells
                                .get(&(sheet, cell))
                                .map_or(CellValue::Null, |old| old.value());
                            if old != *new
                                && let Some(mapped) =
                                    excel::map_coordinate(sheet, cell, sheet_operations(sheet))?
                            {
                                changes.push(json!({"sheet":sheet,"cell":mapped,"source_cell":cell,"before":old,"after":new,"field":e["field"]}));
                            }
                        }
                        target @ (MappingTarget::InsertionRow { sheet, .. }
                        | MappingTarget::InsertionColumn { sheet, .. }) => {
                            if !new.is_null() {
                                let mut change = json!({"sheet":sheet,"cell":target.shown_at(&operations)?,"before":Value::Null,"after":new,"field":e["field"],"inserted":true});
                                // A text original is written by its rows.
                                if let MappingTarget::InsertionRow {
                                    insertion,
                                    offset,
                                    column,
                                    ..
                                } = target
                                {
                                    change["insertion"] = json!(insertion);
                                    change["offset"] = json!(offset);
                                    change["column"] = json!(column);
                                }
                                changes.push(change);
                            }
                        }
                        MappingTarget::Shape { .. } => {
                            bail!("the text of a shape is written back with shape writeback")
                        }
                    }
                }
                // A formula given to a cell holding none is written as one.
                "new_formula" => {
                    let new = &result.content[index].value;
                    let target = mapping_target(&e["target"])?
                        .context("formula writeback requires a target")?;
                    let (sheet, cell, source) = match target {
                        MappingTarget::Cell { sheet, cell } => (
                            sheet,
                            excel::map_coordinate(sheet, cell, sheet_operations(sheet))?
                                .with_context(|| {
                                    format!("{sheet}!{cell} takes a formula, but an operation deletes the cell")
                                })?,
                            Some(cell),
                        ),
                        target @ (MappingTarget::InsertionRow { sheet, .. }
                        | MappingTarget::InsertionColumn { sheet, .. }) => (
                            sheet,
                            target
                                .shown_at(&operations)?
                                .context("inserted cell without a place")?,
                            None,
                        ),
                        MappingTarget::Shape { .. } => {
                            bail!("the text of a shape is written back with shape writeback")
                        }
                    };
                    let mut change = json!({"sheet":sheet,"cell":cell,"before":Value::Null,"after":new,"field":e["field"],"formula":true});
                    if let Some(source) = source {
                        change["source_cell"] = json!(source);
                    }
                    if let Some(frame) = e["written_after"].as_str() {
                        change["written_after"] = json!(frame);
                    }
                    changes.push(change);
                }
                "shape" => {
                    let new = &result.content[index].value;
                    let Some(MappingTarget::Shape { sheet, shape }) = mapping_target(&e["target"])?
                    else {
                        bail!("shape writeback requires a shape target");
                    };
                    let old = shapes
                        .get(&(sheet, shape))
                        .with_context(|| format!("shape {shape} on {sheet} is missing"))?;
                    if **old != *new {
                        changes.push(json!({"sheet":sheet,"shape":shape,"before":old,"after":new,"field":e["field"]}));
                    }
                }
                "operation" => {
                    bail!("operation writeback entries are not supported; use operations")
                }
                "formula" => {
                    let new = &result.content[index].value;
                    let Some(MappingTarget::Cell { sheet, cell }) = mapping_target(&e["target"])?
                    else {
                        bail!("formula writeback requires a cell target");
                    };
                    let old = cells.get(&(sheet, cell)).context("missing cell")?;
                    let before = format!(
                        "={}",
                        old.formula().context("formula cell without formula")?
                    );
                    // A formula written as the cells stand after an operation
                    // may read as the original's and be another.
                    let layout = if operations.is_empty() {
                        None
                    } else {
                        Some(match &layout {
                            Some(layout) => layout,
                            None => layout.insert(identity::formula_places(&identity::load(
                                dir,
                                &result.extraction,
                                planned,
                            )?)?),
                        })
                    };
                    let frame = match (layout, e["page"].as_str(), e["position"]["row"].as_str()) {
                        (Some(layout), Some(page), Some(key)) => layout
                            .get(page)
                            .and_then(|places| places.get(key))
                            .and_then(|(_, _, frame)| frame.as_deref())
                            // As the original has it, after nothing recorded.
                            .filter(|frame| *new != before || recorded.contains(frame)),
                        _ => None,
                    };
                    if *new != before || frame.is_some() {
                        let mapped = excel::map_coordinate(sheet, cell, sheet_operations(sheet))?;
                        let mut edit = json!({"sheet":sheet,"cell":cell,"final_cell":mapped,"before":before,"after":new,"field":e["field"]});
                        if let Some(frame) = frame {
                            edit["written_after"] = json!(frame);
                        }
                        formulas.push(edit);
                    }
                }
                other => bail!("unsupported writeback: {other}"),
            }
        }
        // Fonts are written to the original cells; a cell an operation deletes keeps none.
        let mut fonts = super::value_edit::font_changes(result)?;
        for change in &fonts {
            if let Some(cell) = change["cell"].as_str() {
                let sheet = string(&change["sheet"])?;
                ensure!(
                    excel::map_coordinate(sheet, cell, sheet_operations(sheet))?.is_some(),
                    "the font of {sheet}!{cell} is edited, but an operation deletes the cell"
                );
            }
        }
        fonts.sort_by(|a, b| a["field"].as_str().cmp(&b["field"].as_str()));
        Ok(Writeback {
            changes,
            formulas,
            fonts,
            excluded,
            pending,
            deleted_cells,
            assets: image_assets,
            unrenamed: {
                let recorded = array(&result.mappings["operations"])?;
                let renames = |operation: &Value| operation["kind"] == "rename_sheet";
                recorded
                    .iter()
                    .any(renames)
                    .then(|| recorded.iter().filter(|o| !renames(o)).cloned().collect())
            },
        })
    }

    /// The new file in .arp/cache/export that `output` names for an export
    /// of the original `source`, resolved: refused when it is outside the
    /// project or that folder, has another extension than the original, or
    /// is taken by an earlier output or its report (output_exists).
    fn output_of(&self, source: &Path, output: &Path, option: &str) -> Result<PathBuf> {
        let extension = source.extension().unwrap_or_default().to_string_lossy();
        // The option given without a file: the original's name in
        // .arp/cache/export, numbered past the files earlier exports wrote.
        if output == Path::new(super::AUTO_EXPORT) {
            let folder = self.arp.join("cache/export");
            let stem = source.file_stem().unwrap_or_default().to_string_lossy();
            return Ok((1..)
                .map(|number| match number {
                    1 => format!("{stem}.{extension}"),
                    n => format!("{stem}-{n}.{extension}"),
                })
                .map(|name| folder.join(&name))
                .find(|file| {
                    !file.exists()
                        && !file
                            .with_extension(format!("{extension}.report.json"))
                            .exists()
                })
                .unwrap());
        }
        // A bare file name names a file of that folder, given the original's
        // extension when it has none.
        let in_folder;
        let output = if output.is_relative()
            && output
                .parent()
                .is_none_or(|parent| parent.as_os_str().is_empty())
        {
            in_folder = self
                .arp
                .join("cache/export")
                .join(match output.extension() {
                    Some(_) => output.to_owned(),
                    None => output.with_extension(&*extension),
                });
            in_folder.as_path()
        } else {
            output
        };
        // The file export takes in place of one it refuses: the same name, in
        // its folder and with the original's extension.
        let instead = format!(
            "{option} .arp/cache/export/{}.{extension}",
            output
                .file_stem()
                .map_or("export".into(), |stem| stem.to_string_lossy())
        );
        let output = if output.is_absolute() {
            output.to_owned()
        } else {
            std::env::current_dir()?.join(output)
        };
        let relative = crate::data::plain(&output)
            .strip_prefix(&self.root)
            .map_err(|_| {
                anyhow::anyhow!(
                    "{option} names a new file in .arp/cache/export/ of the project, and {} is outside the project: give {instead}",
                    output.display()
                )
            })?
            .to_string_lossy()
            .replace('\\', "/");
        let output = under(&self.root, &relative)?;
        ensure!(
            output.starts_with(self.arp.join("cache/export"))
                && output.extension() == source.extension(),
            "{option} names a new file in .arp/cache/export/ of the project with the original's extension, and {relative} is not one: give {instead}"
        );
        let report_path = output.with_extension(format!(
            "{}.report.json",
            output.extension().unwrap().to_string_lossy()
        ));
        if output.exists() || report_path.exists() {
            // The first name beside it, numbered, that no output or report takes.
            let stem = output
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let free = (2..)
                .map(|number| format!("{stem}-{number}.{extension}"))
                .find(|name| {
                    let file = output.with_file_name(name);
                    !file.exists() && !file.with_file_name(format!("{name}.report.json")).exists()
                })
                .unwrap();
            let folder = output
                .parent()
                .and_then(|parent| parent.strip_prefix(&self.root).ok())
                .map(|parent| parent.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            return Err(Rejection(json!({"code":"output_exists","message":format!("{} or its report {} exists already, and an export writes new files only: give {option} alone, without a file, which takes a free name, or {option} {folder}/{free}", output.display(), report_path.display())})).into());
        }
        Ok(output)
    }

    /// The new file an export of the document `id` to `output` writes, as
    /// export resolves it: given no file, the original's name in
    /// .arp/cache/export, numbered past earlier ones; a bare name, that
    /// name there.
    pub fn export_output(&self, id: &str, output: &Path) -> Result<PathBuf> {
        self.document(id)?;
        let source = under(&self.root, &self.source_path(id)?)?;
        self.output_of(&source, output, "--out")
    }

    /// Refuses `output` for an export of the document `id` unless it names a
    /// new file in .arp/cache/export with the original's extension, as
    /// export with that output would, named by `option`: to check it before
    /// a review or a change the export is to follow.
    pub fn check_export_output(&self, id: &str, output: &Path, option: &str) -> Result<()> {
        self.ensure_exportable(id)?;
        let source = under(&self.root, &self.source_path(id)?)?;
        self.output_of(&source, output, option).map(|_| ())
    }

    /// Refuses a document that is never exported: one that is not adopted,
    /// or a plain text, which is edited in the original itself. Asked before
    /// a command that ends in an export or apply records anything.
    pub fn ensure_exportable(&self, id: &str) -> Result<()> {
        self.structure_dir(id, false)?;
        let format = Path::new(id)
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        ensure!(
            !crate::document_source::is_native_text(&format),
            "{}",
            crate::document_source::NATIVE_UNEXPORTED
        );
        Ok(())
    }

    /// Plans the export of the document `id`, or with `output` writes it
    /// there; with `calculate` desktop Excel calculates the formulas of a
    /// workbook and their results are written in. Only an output asks for a
    /// review: a plan writes nothing, and tells what an export would write
    /// before the review of what it changes.
    pub fn export(&self, id: &str, output: Option<&Path>, calculate: bool) -> Result<Value> {
        self.ensure_exportable(id)?;
        let dir = self.document(id)?;
        let result = self.inspect(&dir, output.is_some())?;
        self.ensure_original(&result)?;
        let source = under(&self.root, string(&result.meta["source"]["path"])?)?;
        let book = Source::open(&source)?;
        ensure!(
            !calculate || crate::document_source::is_excel(&extension(&source)),
            "--calculate applies to Excel workbooks"
        );
        let mut plan = self.writeback(&dir, &result, &Planned::new(), &book)?;
        let complete = plan.pending.is_empty();
        let mut report = json!({"schema_version":"1","document_id":id,"content":result.fingerprint,"source_sha256":result.meta["source"]["sha256"],"changes":plan.changes,"formula_changes":plan.formulas,"font_changes":plan.fonts,"omissions":result.mappings["omissions"],"operations":result.mappings["operations"],"value_edits":result.mappings["value_edits"],"engine":book.engine(),"complete":complete,"written":false});
        // What only the report lists is given to it, not copied: a sheet of
        // formulas lists an entry for each calculated value.
        report["unreflected"] = Value::Array(std::mem::take(&mut plan.pending));
        report["excluded"] = Value::Array(std::mem::take(&mut plan.excluded));
        report["deleted_cells"] = Value::Array(std::mem::take(&mut plan.deleted_cells));
        // The macros to check on the candidate: their addresses stay put
        // while the operations move the cells.
        if array(&result.mappings["operations"])?
            .iter()
            .any(|o| o["vba_unchanged"] == true)
        {
            report["vba"] = json!(book.vba_report());
        }
        let Some(output) = output else {
            return Ok(report);
        };
        ensure!(complete, "unresolved writeback mappings");
        let output = self.output_of(&source, output, "--out")?;
        let report_path = output.with_extension(format!(
            "{}.report.json",
            output.extension().unwrap().to_string_lossy()
        ));
        let stage = Stage::new_in(output.parent().unwrap(), &self.arp)?;
        let staged = stage.path().join(format!(
            "result.{}",
            source.extension().unwrap().to_string_lossy()
        ));
        let info = book.patch(&staged, &plan.edits(&result)?)?;
        for (k, v) in info.as_object().unwrap() {
            report[k] = v.clone()
        }
        // Where the candidate no longer keeps the form of the original:
        // apply waits for these to be put right, or accepted.
        let differences = form_differences(&result, &book, &staged, array(&report["changes"])?)?;
        if !differences.is_empty() {
            report["form_differences"] = Value::Array(differences);
        }
        if calculate {
            report["calculation"] = if report["requires_excel_recalculation"] == true {
                let mut calculation = excel::calculate(&staged, &source)?;
                if calculation["missing"] == 0 {
                    report["requires_excel_recalculation"] = json!(false);
                }
                report["changed_parts"] = calculation["changed_parts"].take();
                calculation.as_object_mut().unwrap().remove("changed_parts");
                calculation
            } else {
                json!({"state":"not_needed"})
            };
        }
        report["written"] = json!(true);
        report["output_sha256"] = json!(hash(&fs::read(&staged)?));
        let staged_report = stage.path().join("report.json");
        write(&staged_report, &report)?;
        ensure!(
            self.fingerprint(&dir)?.as_deref() == Some(&result.fingerprint)
                && hash(&fs::read(under(
                    &self.root,
                    string(&result.meta["source"]["path"])?
                )?)?)
                    == result.meta["source"]["sha256"],
            "source/document changed during export"
        );
        fs::hard_link(&staged, &output)?;
        if let Err(error) = fs::hard_link(&staged_report, &report_path) {
            if fs::read(&output).ok() == fs::read(&staged).ok() {
                fs::remove_file(&output)?
            }
            return Err(error.into());
        }
        Ok(report)
    }
}

/// Where the candidate written to `candidate` no longer keeps the form of
/// the `original`, as far as the files say without a look at them: values
/// written over the cells below or above them, in place of a row inserted or
/// deleted, inserted rows that no longer look like the rows they took their
/// formats from, and text written into empty cells in another font than the
/// values of their column around them.
/// Each kind is put right as [`FORM_REMEDIES`] tells.
fn form_differences(
    result: &Inspection,
    original: &Source,
    candidate: &Path,
    changes: &[Value],
) -> Result<Vec<Value>> {
    let mut differences = shifted_values(changes, &pasted_cells(result))?;
    let operations = array(&result.mappings["operations"])?;
    let workbook = crate::document_source::is_excel(&extension(candidate));
    let written = written_into_empty(changes);
    if workbook && (!operations.is_empty() || !written.is_empty()) {
        let mut book = excel::Workbook::open(candidate)?;
        // The operations and changes call a sheet by its name in the original.
        let called: HashMap<&str, &Value> = operations
            .iter()
            .filter(|operation| operation["kind"] == "rename_sheet")
            .filter_map(|operation| Some((operation["name"].as_str()?, &operation["sheet"])))
            .collect();
        for sheet in &mut book.sheets {
            let name = sheet["name"].as_str().and_then(|name| called.get(name));
            if let Some(&name) = name {
                sheet["name"] = name.clone();
            }
        }
        let beside = values_beside(&book, &written);
        if let Source::Excel(original) = original
            && !operations.is_empty()
        {
            let sheets = &result.extraction.sheets;
            let mut models = excel::ColumnModels::new();
            for text in &beside {
                let own = models.entry(text.sheet).or_default();
                own.insert(text.place, text.like);
            }
            let unlike = book.inserted_row_differences(original, operations, sheets, &models)?;
            differences.extend(unlike);
        }
        differences.extend(fonts_unlike_column(&beside));
    }
    Ok(differences)
}

/// The cells of `changes` written with text where the original held none,
/// by sheet: their column and row.
fn written_into_empty(changes: &[Value]) -> BTreeMap<&str, BTreeSet<(u32, u32)>> {
    let mut written: BTreeMap<&str, BTreeSet<(u32, u32)>> = BTreeMap::new();
    for change in changes {
        let empty = |value: &Value| value.is_null() || value.as_str() == Some("");
        let (Some(sheet), Some(cell)) = (change["sheet"].as_str(), change["cell"].as_str()) else {
            continue;
        };
        if !empty(&change["before"]) || empty(&change["after"]) {
            continue;
        }
        if let Ok(place) = excel::coordinate(cell) {
            written.entry(sheet).or_default().insert(place);
        }
    }
    written
}

/// How the differences [`form_differences`] finds are put right, by kind.
const FORM_REMEDIES: [(&str, &str); 5] = [
    (
        "inserted_row_unlike",
        "a format laid over the inserted row `row` since makes it differ from `like_row` in the columns of `differs`; take that format back (documents operations list <document>, then documents operations remove <document> <id>), or lay the look of like_row over it with documents cells copy <document> --sheet <sheet> --range <those cells of like_row> --to <the first of them in row> --formats-only --reason <why>.",
    ),
    (
        "values_shifted_down",
        "the cells took the values of the cells next to them; write the values back as they were (documents values) and insert or delete the row with documents rows insert or rows delete.",
    ),
    (
        "values_shifted_up",
        "the cells took the values of the cells next to them; write the values back as they were (documents values) and insert or delete the row with documents rows insert or rows delete.",
    ),
    (
        "bottom_line_above_inserted_rows",
        "the rows `rows` went in under the last record of a table, `line_under_row`, with the format of another record, so the table's bottom line stays above them in `columns`; take the insertion back (documents operations remove) and insert again with --style-from line_under_row, which moves the line under the new rows.",
    ),
    (
        "font_unlike_column",
        "the text written into `cell`, empty in the original, is in `font`, while the values of its column around it, `like_cell` the nearest, are in `like_font` (a mark beside a table written in the font of the empty cell); give it their look with documents format <document> --sheet <sheet> --range <cell> --from <like_cell> --reason <why>, or documents cells copy <document> --sheet <sheet> --range <like_cell> --to <cell> --formats-only --reason <why> to take its merge too.",
    ),
];

/// How the kinds among `differences` are put right ([`FORM_REMEDIES`]), each
/// after its name; those not listed are not told.
pub fn form_remedies(differences: &[Value]) -> String {
    let mut told: Vec<(String, &str)> = vec![];
    for (kind, remedy) in FORM_REMEDIES {
        if !differences.iter().any(|d| d["kind"] == kind) {
            continue;
        }
        // The two shifts are put right alike, and told once.
        match told.last_mut().filter(|(_, last)| *last == remedy) {
            Some((kinds, _)) => kinds.push_str(&format!(", {kind}")),
            None => told.push((kind.to_owned(), remedy)),
        }
    }
    let told: Vec<String> = (told.into_iter())
        .map(|(kinds, remedy)| format!("{kinds}: {remedy}"))
        .collect();
    told.join(" ")
}

/// The most changes a reply of `apply` lists of those it wrote.
const WRITTEN_LISTED: usize = 10;

/// The first changes of values and formulas an apply wrote, as the report
/// `report` of its export lists them, and how many more there are: agents
/// read the original again to see what was written. A formula is told as the
/// original written, whose extraction is `written`, holds it, and each sheet
/// by its name there.
pub(super) fn written_changes(
    report: &Value,
    written: &crate::extraction::Extraction,
) -> Option<Value> {
    let renamed: HashMap<&str, &str> = (report["operations"].as_array().into_iter().flatten())
        .filter(|operation| operation["kind"] == "rename_sheet")
        .filter_map(|operation| Some((operation["sheet"].as_str()?, operation["name"].as_str()?)))
        .collect();
    let mut listed: Vec<serde_json::Map<String, Value>> = vec![];
    let mut total = 0;
    for category in ["changes", "formula_changes"] {
        for change in report[category].as_array().into_iter().flatten() {
            total += 1;
            if listed.len() == WRITTEN_LISTED {
                continue;
            }
            let mut item = serde_json::Map::new();
            for key in ["sheet", "cell", "shape", "before", "after"] {
                if let Some(value) = change.get(key) {
                    item.insert(key.into(), value.clone());
                }
            }
            if let Some(name) = change["sheet"].as_str().and_then(|name| renamed.get(name)) {
                item.insert("sheet".into(), json!(name));
            }
            if category == "formula_changes" || change["formula"] == true {
                item.insert("formula".into(), json!(true));
            }
            // `cell` is where the original before it held the formula.
            if let Some(cell) = change["final_cell"].as_str() {
                item.insert("cell".into(), json!(cell));
            }
            listed.push(item);
        }
    }
    if total == 0 {
        return None;
    }
    // The place in the list of each formula, by its sheet and cell.
    let formulas: HashMap<(String, String), usize> = (listed.iter().enumerate())
        .filter(|(_, item)| item.contains_key("formula"))
        .filter_map(|(index, item)| {
            let (sheet, cell) = (item["sheet"].as_str()?, item["cell"].as_str()?);
            Some(((sheet.to_owned(), cell.to_owned()), index))
        })
        .collect();
    for sheet in &written.sheets {
        let name = sheet["name"].as_str().unwrap_or_default();
        if !formulas.keys().any(|(sheet, _)| sheet == name) {
            continue;
        }
        for cell in &sheet.cells {
            if let Some(formula) = cell.formula()
                && let Some(&index) = formulas.get(&(name.to_owned(), cell.address().to_owned()))
            {
                listed[index].insert("after".into(), json!(format!("={formula}")));
            }
        }
    }
    let mut result = json!({"changes": listed});
    if total > WRITTEN_LISTED {
        result["more"] = json!(total - WRITTEN_LISTED);
    }
    Some(result)
}

/// How far up and down a column the values a written cell is compared with
/// may lie.
const COLUMN_REACH: u32 = 20;

/// A text written into a cell empty in the original, and the value of its
/// column it is to look like. Places are columns and rows.
struct Beside<'a> {
    sheet: &'a str,
    place: (u32, u32),
    font: Value,
    /// Whether the cell has no format of its own.
    unformatted: bool,
    like: (u32, u32),
    like_font: Value,
}

/// The cells of `written` (by sheet, as [`written_into_empty`] gives them)
/// with the nearest value of their column, where the two nearest agree in
/// font. The values compared lie within [`COLUMN_REACH`] rows, with no row
/// between that holds nothing (a note below a table is none of its
/// records), and are neither written into empty cells themselves nor links,
/// whose look is their own.
fn values_beside<'a>(
    book: &'a excel::Workbook,
    written: &BTreeMap<&str, BTreeSet<(u32, u32)>>,
) -> Vec<Beside<'a>> {
    let mut beside = Vec::new();
    if written.is_empty() {
        return beside;
    }
    for (name, cells) in book.value_fonts() {
        let Some(own) = written.get(name) else {
            continue;
        };
        // The font of each cell holding a value, by column and row, and
        // whether it has no format of its own.
        let fonts: BTreeMap<(u32, u32), (Value, bool)> = cells
            .into_iter()
            .filter_map(|(address, font, unformatted)| {
                Some((excel::coordinate(address).ok()?, (font, unformatted)))
            })
            .collect();
        let filled: HashSet<u32> = fonts.keys().map(|&(_, row)| row).collect();
        let linked = book.links_on(name);
        for &(column, row) in own {
            let Some((font, unformatted)) = fonts.get(&(column, row)) else {
                continue;
            };
            let above = (row.saturating_sub(COLUMN_REACH)..row)
                .rev()
                .take_while(|row| filled.contains(row));
            let below =
                (row + 1..=row.saturating_add(COLUMN_REACH)).take_while(|row| filled.contains(row));
            let mut near: Vec<(u32, u32)> = above
                .chain(below)
                .map(|row| (column, row))
                .filter(|place| {
                    fonts.contains_key(place) && !own.contains(place) && !linked(*place)
                })
                .collect();
            near.sort_by_key(|&(_, r)| (r.abs_diff(row), r));
            let [nearest, next, ..] = near[..] else {
                continue;
            };
            let like_font = &fonts[&nearest].0;
            if fonts[&next].0 != *like_font {
                continue;
            }
            beside.push(Beside {
                sheet: name,
                place: (column, row),
                font: font.clone(),
                unformatted: *unformatted,
                like: nearest,
                like_font: like_font.clone(),
            });
        }
    }
    beside
}

/// The texts of `beside` left without a format of their own in another font
/// than the values of their column: a mark written beside a table in the
/// font of the empty cell, not in that of the marks above and below it. A
/// cell formatted for its value, as the input cells of a form are, is not
/// compared.
fn fonts_unlike_column(beside: &[Beside<'_>]) -> Vec<Value> {
    let address = |(column, row): (u32, u32)| -> Option<String> {
        Some(format!("{}{row}", excel::column_name(column).ok()?))
    };
    (beside.iter())
        .filter(|text| text.unformatted && text.font != text.like_font)
        .filter_map(|text| {
            Some(json!({
                "kind": "font_unlike_column",
                "sheet": text.sheet,
                "cell": address(text.place)?,
                "like_cell": address(text.like)?,
                "font": text.font,
                "like_font": text.like_font,
            }))
        })
        .collect()
}

/// The cells, by sheet, whose value `documents cells copy` wrote last: a block
/// pasted onto itself a row higher or lower is the copy asked for, no row
/// inserted or deleted by hand.
fn pasted_cells(result: &Inspection) -> HashSet<(&str, &str)> {
    let mut pasted = HashSet::default();
    let records = result.mappings["value_edits"].as_array();
    for record in records.into_iter().flatten() {
        let copied = record["actor"] == super::copy_edit::ACTOR;
        for edit in record["edits"].as_array().into_iter().flatten() {
            let (Some(sheet), Some(cell)) = (edit["sheet"].as_str(), edit["cell"].as_str()) else {
                continue;
            };
            if copied {
                pasted.insert((sheet, cell));
            } else {
                pasted.remove(&(sheet, cell));
            }
        }
    }
    pasted
}

/// The text each changed cell of a column held and holds, by row, and whether
/// a copy pasted it.
type Texts<'a> = BTreeMap<u32, (&'a str, &'a str, bool)>;

/// The fewest cells in a column that take the value of the cell next to
/// them for the column to count as shifted by writing values.
const SHIFTED_CELLS: usize = 2;

/// The runs of cells in a column of `changes` that each took the value the
/// cell above (or below) held: records moved down or up by writing their
/// values over the next, which leaves the formats, merges, row heights and
/// whatever lies past the last record where they were. The cells `pasted` took
/// theirs with a copy.
fn shifted_values(changes: &[Value], pasted: &HashSet<(&str, &str)>) -> Result<Vec<Value>> {
    // Sheet and column to row: the text before and after.
    let mut columns: BTreeMap<(&str, u32), Texts<'_>> = BTreeMap::new();
    for change in changes {
        let (Some(sheet), Some(cell)) = (change["sheet"].as_str(), change["cell"].as_str()) else {
            continue;
        };
        if change["inserted"] == true {
            continue;
        }
        let Ok((column, row)) = excel::coordinate(cell) else {
            continue;
        };
        columns.entry((sheet, column)).or_default().insert(
            row,
            (
                change["before"].as_str().unwrap_or(""),
                change["after"].as_str().unwrap_or(""),
                pasted.contains(&(sheet, cell)),
            ),
        );
    }
    let mut shifted = Vec::new();
    for ((sheet, column), rows) in &columns {
        for (kind, down) in [("values_shifted_down", true), ("values_shifted_up", false)] {
            let mut run: Vec<u32> = Vec::new();
            let mut close = |run: &mut Vec<u32>| -> Result<()> {
                if run.len() >= SHIFTED_CELLS {
                    let name = excel::column_name(*column)?;
                    shifted.push(json!({
                        "kind": kind,
                        "sheet": sheet,
                        "cells": format!("{name}{}:{name}{}", run[0], run[run.len() - 1]),
                    }));
                }
                run.clear();
                Ok(())
            };
            for (&row, &(before, after, pasted)) in rows {
                let from = if down {
                    row.checked_sub(1)
                } else {
                    row.checked_add(1)
                };
                let took = !pasted
                    && from
                        .and_then(|from| rows.get(&from))
                        .is_some_and(|&(held, ..)| {
                            !held.is_empty() && held == after && after != before
                        });
                if !took || run.last().is_some_and(|last| last + 1 != row) {
                    close(&mut run)?;
                }
                if took {
                    run.push(row);
                }
            }
            close(&mut run)?;
        }
    }
    Ok(shifted)
}

#[cfg(test)]
mod form_tests {
    use super::super::test_project::{BOOK, Project};
    use super::*;

    #[test]
    fn an_apply_reply_lists_the_first_changes_it_wrote() {
        let project = Project::orders();
        let dir = project.store.document(BOOK).unwrap();
        let inspected = project.store.inspect(&dir, false).unwrap();
        let told = |report: &Value| written_changes(report, inspected.original_extraction());
        let change = |n: usize| json!({"sheet":"S","cell":format!("A{n}"),"field":"f","source_cell":"A1","before":n,"after":n + 1});
        let formula =
            json!([{"sheet":"S","cell":"C1","final_cell":"C2","before":"=B1","after":"=B1*10"}]);
        let changes: Vec<Value> = (1..=12).map(change).collect();
        let written = told(&json!({"changes":changes,"formula_changes":formula})).unwrap();
        let listed = written["changes"].as_array().unwrap();
        assert_eq!(listed.len(), WRITTEN_LISTED);
        assert_eq!(
            listed[0],
            json!({"sheet":"S","cell":"A1","before":1,"after":2})
        );
        assert_eq!(written["more"], 3);
        // A formula as the original written holds it, where it does.
        assert_eq!(
            told(&json!({"changes":[],"formula_changes":formula})).unwrap(),
            json!({"changes":[{"sheet":"S","cell":"C2","before":"=B1","after":"=B2*10","formula":true}]})
        );
        assert!(told(&json!({"changes":[]})).is_none());
    }

    #[test]
    fn values_written_over_the_cells_below_them_are_found() {
        let change = |cell: &str, before: Value, after: &str| json!({"sheet":"S","cell":cell,"before":before,"after":after,"field":"f"});
        let none = HashSet::default();
        // A record written at B3, and the two below it moved down by value.
        let changes = [
            change("B3", json!("い"), "新"),
            change("B4", json!("ろ"), "い"),
            change("B5", json!(null), "ろ"),
            change("D3", json!("x"), "y"),
        ];
        assert_eq!(
            shifted_values(&changes, &none).unwrap(),
            vec![json!({"kind":"values_shifted_down","sheet":"S","cells":"B4:B5"})]
        );
        // One cell that takes its neighbour's value is a value changed.
        assert!(shifted_values(&changes[..2], &none).unwrap().is_empty());
        // A row taken out by moving the ones below it up.
        let up = [
            change("B3", json!("い"), "ろ"),
            change("B4", json!("ろ"), "は"),
            change("B5", json!("は"), ""),
        ];
        assert_eq!(
            shifted_values(&up, &none).unwrap(),
            vec![json!({"kind":"values_shifted_up","sheet":"S","cells":"B3:B4"})]
        );
        // A block pasted onto itself a row higher is a copy.
        let pasted = HashSet::from_iter([("S", "B3"), ("S", "B4")]);
        assert!(shifted_values(&up, &pasted).unwrap().is_empty());
    }
}

#[cfg(test)]
mod efficiency_tests {
    use super::*;

    #[test]
    #[ignore = "manual performance measurement"]
    fn benchmark_deleted_cells() {
        use std::time::Instant;

        let operations: Vec<_> = (0..24)
            .map(|index| excel::StructuralOperation {
                id: format!("op-{index}"),
                sheet: "Sheet1".into(),
                kind: if index % 3 == 0 {
                    excel::OperationKind::DeleteRows
                } else {
                    excel::OperationKind::InsertRows
                },
                at: 400 + index * 4,
                count: 1,
                style_from: None,
                style_rows: 1,
                style_above: false,
                merges: false,
                vba_unchanged: false,
                band: None,
                unmerged: vec![],
            })
            .collect();
        let addresses: Vec<_> = (1..=1000)
            .flat_map(|row| {
                (1..=50)
                    .map(move |column| format!("{}{}", excel::column_name(column).unwrap(), row))
            })
            .collect();

        let start = Instant::now();
        let old: Vec<_> = addresses
            .iter()
            .filter(|address| {
                excel::map_coordinate("Sheet1", address, &operations)
                    .unwrap()
                    .is_none()
            })
            .collect();
        let old_ms = start.elapsed().as_millis();

        let start = Instant::now();
        let mut rows = BTreeMap::new();
        let mut columns = BTreeMap::new();
        let new: Vec<_> = addresses
            .iter()
            .filter(|address| {
                let (column, row) = excel::coordinate(address).unwrap();
                let row_deleted = *rows
                    .entry(row)
                    .or_insert_with(|| excel::axis_deleted(row, &operations, true).unwrap());
                let column_deleted = *columns
                    .entry(column)
                    .or_insert_with(|| excel::axis_deleted(column, &operations, false).unwrap());
                row_deleted || column_deleted
            })
            .collect();
        let new_ms = start.elapsed().as_millis();
        assert_eq!(old, new);
        eprintln!(
            "deleted_cells old_ms={old_ms} new_ms={new_ms} cells={} operations={}",
            addresses.len(),
            operations.len()
        );
    }
}
