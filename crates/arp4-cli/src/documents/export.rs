use super::*;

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
}

impl Writeback {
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
    /// The [`Writeback`] of the inspected document in `dir`, whose original
    /// `book` holds. Row, column and slide operations its original cannot take
    /// are refused here, before any output is written.
    pub(super) fn writeback(
        &self,
        dir: &Path,
        result: &Inspection,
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
        book.ensure_row_edits_supported(&operations, array(&result.mappings["operations"])?)?;
        book.ensure_slide_edits_supported(array(&result.mappings["operations"])?)?;
        let image_operations = excel::parse_image_operations(
            array(&result.mappings["operations"])?,
            &operated.sheets,
        )?;
        let shape_operations =
            crate::document_source::parse_shape_operations(array(&result.mappings["operations"])?)?;
        let assets: Vec<String> = image_operations
            .iter()
            .map(|o| o.asset.clone())
            .chain(
                shape_operations
                    .iter()
                    .filter_map(|o| o.asset().map(str::to_owned)),
            )
            .chain(
                excel::parse_picture_operations(
                    array(&result.mappings["operations"])?,
                    &operated.sheets,
                )?
                .into_iter()
                .filter_map(|o| o.asset),
            )
            .collect();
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
                        MappingTarget::InsertionRow {
                            sheet,
                            insertion,
                            offset,
                            column,
                        } => {
                            if !new.is_null() {
                                let cell = excel::resolve_insertion(
                                    sheet,
                                    insertion,
                                    offset,
                                    Some(column),
                                    None,
                                    &operations,
                                )?;
                                changes.push(json!({"sheet":sheet,"cell":cell,"before":Value::Null,"after":new,"field":e["field"],"inserted":true,"insertion":insertion,"offset":offset,"column":column}));
                            }
                        }
                        MappingTarget::InsertionColumn {
                            sheet,
                            insertion,
                            offset,
                            row,
                        } => {
                            if !new.is_null() {
                                let cell = excel::resolve_insertion(
                                    sheet,
                                    insertion,
                                    offset,
                                    None,
                                    Some(row),
                                    &operations,
                                )?;
                                changes.push(json!({"sheet":sheet,"cell":cell,"before":Value::Null,"after":new,"field":e["field"],"inserted":true}));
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
                        MappingTarget::InsertionRow {
                            sheet,
                            insertion,
                            offset,
                            column,
                        } => (
                            sheet,
                            excel::resolve_insertion(
                                sheet,
                                insertion,
                                offset,
                                Some(column),
                                None,
                                &operations,
                            )?,
                            None,
                        ),
                        MappingTarget::InsertionColumn {
                            sheet,
                            insertion,
                            offset,
                            row,
                        } => (
                            sheet,
                            excel::resolve_insertion(
                                sheet,
                                insertion,
                                offset,
                                None,
                                Some(row),
                                &operations,
                            )?,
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
                    if *new != before {
                        let mapped = excel::map_coordinate(sheet, cell, sheet_operations(sheet))?;
                        let mut edit = json!({"sheet":sheet,"cell":cell,"final_cell":mapped,"before":before,"after":new,"field":e["field"]});
                        // A formula written as the cells stand after an operation.
                        let layout = match &layout {
                            Some(layout) => layout,
                            None => layout.insert(identity::formula_places(&identity::load(
                                dir,
                                &result.extraction,
                                &Planned::new(),
                            )?)?),
                        };
                        if let (Some(page), Some(key)) =
                            (e["page"].as_str(), e["position"]["row"].as_str())
                            && let Some((_, _, Some(frame))) =
                                layout.get(page).and_then(|p| p.get(key))
                        {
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
    /// export with that output would: to check it before a change the
    /// export is to follow.
    pub fn check_export_output(&self, id: &str, output: &Path) -> Result<()> {
        self.document(id)?;
        let source = under(&self.root, &self.source_path(id)?)?;
        self.output_of(&source, output, "--export").map(|_| ())
    }

    /// Plans the export of the document `id`, or with `output` writes it
    /// there; with `calculate` desktop Excel calculates the formulas of a
    /// workbook and their results are written in. Only an output asks for a
    /// review: a plan writes nothing, and tells what an export would write
    /// before the review of what it changes.
    pub fn export(&self, id: &str, output: Option<&Path>, calculate: bool) -> Result<Value> {
        let dir = self.document(id)?;
        let result = self.inspect(&dir, output.is_some())?;
        ensure!(
            result.source_current,
            "source changed/missing; re-import before export"
        );
        let source = under(&self.root, string(&result.meta["source"]["path"])?)?;
        let book = Source::open(&source)?;
        ensure!(
            book.parser() != "native-text/1",
            "text documents use direct editing; edit the original and re-import with the same document ID (export/apply is not supported)"
        );
        ensure!(
            !calculate
                || crate::document_source::is_excel(
                    &source
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_ascii_lowercase()
                ),
            "--calculate applies to Excel workbooks"
        );
        let mut plan = self.writeback(&dir, &result, &book)?;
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
        let differences = form_differences(&result, &staged, array(&report["changes"])?)?;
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
/// the original, as far as the files say without a look at them: values
/// written over the cells below or above them, in place of a row inserted or
/// deleted, inserted rows that no longer look like the rows they took their
/// formats from, and text written into empty cells in another font than the
/// values of their column around them.
fn form_differences(
    result: &Inspection,
    candidate: &Path,
    changes: &[Value],
) -> Result<Vec<Value>> {
    let mut differences = shifted_values(changes)?;
    let operations = array(&result.mappings["operations"])?;
    let workbook = candidate
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("xlsx") || extension.eq_ignore_ascii_case("xlsm")
        });
    let written = written_into_empty(changes);
    if workbook && (!operations.is_empty() || !written.is_empty()) {
        let book = excel::Workbook::open(candidate)?;
        if !operations.is_empty() {
            differences
                .extend(book.inserted_row_differences(operations, &result.extraction.sheets)?);
        }
        if !written.is_empty() {
            differences.extend(fonts_unlike_column(&book, &written));
        }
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

/// How far up and down a column the values a written cell is compared with
/// may lie.
const COLUMN_REACH: u32 = 20;

/// The cells of `written` (by sheet, as [`written_into_empty`] gives them)
/// left without a format of their own whose text is in another font than
/// the two values of their column nearest them, which agree: a mark written
/// beside a table in the font of the empty cell, not in that of the marks
/// above and below it. The values compared lie within [`COLUMN_REACH`] rows
/// and are not written into empty cells themselves. A cell formatted for
/// its value, as the input cells of a form are, is not compared.
fn fonts_unlike_column(
    book: &excel::Workbook,
    written: &BTreeMap<&str, BTreeSet<(u32, u32)>>,
) -> Vec<Value> {
    let mut differences = Vec::new();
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
        for &(column, row) in own {
            let Some((font, true)) = fonts.get(&(column, row)) else {
                continue;
            };
            let mut near: Vec<(u32, u32)> = fonts
                .keys()
                .filter(|&&(c, r)| {
                    c == column
                        && r != row
                        && r.abs_diff(row) <= COLUMN_REACH
                        && !own.contains(&(c, r))
                })
                .copied()
                .collect();
            near.sort_by_key(|&(_, r)| (r.abs_diff(row), r));
            let [nearest, next, ..] = near[..] else {
                continue;
            };
            let like = &fonts[&nearest].0;
            if fonts[&next].0 != *like || font == like {
                continue;
            }
            let address = |(column, row): (u32, u32)| -> Option<String> {
                Some(format!("{}{row}", excel::column_name(column).ok()?))
            };
            let (Some(cell), Some(like_cell)) = (address((column, row)), address(nearest)) else {
                continue;
            };
            differences.push(json!({
                "kind": "font_unlike_column",
                "sheet": name,
                "cell": cell,
                "like_cell": like_cell,
                "font": font,
                "like_font": like,
            }));
        }
    }
    differences
}

/// The text each changed cell of a column held and holds, by row.
type Texts<'a> = BTreeMap<u32, (&'a str, &'a str)>;

/// The fewest cells in a column that take the value of the cell next to
/// them for the column to count as shifted by writing values.
const SHIFTED_CELLS: usize = 2;

/// The runs of cells in a column of `changes` that each took the value the
/// cell above (or below) held: records moved down or up by writing their
/// values over the next, which leaves the formats, merges, row heights and
/// whatever lies past the last record where they were.
fn shifted_values(changes: &[Value]) -> Result<Vec<Value>> {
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
            for (&row, &(before, after)) in rows {
                let from = if down {
                    row.checked_sub(1)
                } else {
                    row.checked_add(1)
                };
                let took = from
                    .and_then(|from| rows.get(&from))
                    .is_some_and(|&(held, _)| !held.is_empty() && held == after && after != before);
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
    use super::*;

    #[test]
    fn values_written_over_the_cells_below_them_are_found() {
        let change = |cell: &str, before: Value, after: &str| json!({"sheet":"S","cell":cell,"before":before,"after":after,"field":"f"});
        // A record written at B3, and the two below it moved down by value.
        let changes = [
            change("B3", json!("い"), "新"),
            change("B4", json!("ろ"), "い"),
            change("B5", json!(null), "ろ"),
            change("D3", json!("x"), "y"),
        ];
        assert_eq!(
            shifted_values(&changes).unwrap(),
            vec![json!({"kind":"values_shifted_down","sheet":"S","cells":"B4:B5"})]
        );
        // One cell that takes its neighbour's value is a value changed.
        assert!(shifted_values(&changes[..2]).unwrap().is_empty());
        // A row taken out by moving the ones below it up.
        let up = [
            change("B3", json!("い"), "ろ"),
            change("B4", json!("ろ"), "は"),
            change("B5", json!("は"), ""),
        ];
        assert_eq!(
            shifted_values(&up).unwrap(),
            vec![json!({"kind":"values_shifted_up","sheet":"S","cells":"B3:B4"})]
        );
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
                merges: false,
                vba_unchanged: false,
                band: None,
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
