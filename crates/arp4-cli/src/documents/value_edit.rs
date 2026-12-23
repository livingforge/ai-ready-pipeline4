use super::elements::{GridPage, GridValue};
use super::inspection::Kept;
use super::sheet_edit::{base_changed, rejection};
use super::*;
use crate::fonts::FontEdit;
use foldhash::HashMap;
use std::collections::hash_map::Entry;

/// The most edits of a refused request tried one at a time, to name those
/// the original's writer refuses.
const ISOLATED_EDITS: usize = 32;

/// Where an edit writes: a value of the grid of a content page, by its block
/// and the keys of its row and column, and the mapping entry writing it
/// back, none for a cell the content holds no value for yet.
struct Slot {
    page: String,
    file: String,
    block: String,
    row: String,
    column: String,
    entry: Option<usize>,
}

/// The most edits a reply lists of those it wrote.
const WRITTEN_LISTED: usize = 10;

/// What the edits of a request leave: the files to write, the document as
/// they leave it, and what the original's writer reported writing them.
struct PlannedValues {
    planned: Planned,
    /// The document as the edits leave it; none when they change nothing.
    checked: Option<Inspection>,
    verification: Value,
    /// The edits whose text an estimate shows cut off, or growing a row.
    layout_warnings: Vec<Value>,
    unchanged: bool,
    new_cells: usize,
    /// The edits writing text that starts with = into a workbook's cell
    /// holding no formula, which keeps it text.
    formula_texts: Vec<usize>,
    /// The edits that change a value or a font, in the order given.
    changed: Vec<usize>,
}

/// A refusal of the edit at `index` of the request, naming its target.
fn refusal(code: &str, index: usize, edit: &Value, message: impl Into<String>) -> anyhow::Error {
    Rejection(
        json!({"code":code,"message":message.into(),"edit":index,"target":refusal_target(edit)}),
    )
    .into()
}

/// Whether the content value `current` is `expected`, numbers as numbers.
fn same_value(current: &Value, expected: &Value) -> bool {
    current == expected
        || (current.is_number() && expected.is_number() && current.as_f64() == expected.as_f64())
}

/// The text a scalar value reads as: a text itself, a number or a boolean as
/// JSON writes it.
fn read_as(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(_) | Value::Bool(_) => Some(value.to_string()),
        _ => None,
    }
}

/// `request` with the numbers and booleans its edits give as before and after
/// written as the text they read, for a document whose values are all text
/// (Word, PowerPoint, PDF, HTML); none when it gives none.
fn as_text(request: &Value) -> Option<Value> {
    let mut written = request.clone();
    let mut changed = false;
    for edit in written["edits"].as_array_mut()? {
        for key in ["before", "after"] {
            if let Some(value) = edit.get_mut(key)
                && (value.is_number() || value.is_boolean())
            {
                *value = json!(value.to_string());
                changed = true;
            }
        }
    }
    changed.then_some(written)
}

/// Whether `bytes` are those of the file `name` of `dir`, line endings aside.
fn holds(dir: &Path, name: &str, bytes: &[u8]) -> bool {
    fs::read(dir.join(name)).is_ok_and(|current| {
        current == bytes
            || String::from_utf8(current)
                .is_ok_and(|text| text.replace("\r\n", "\n").as_bytes() == bytes)
    })
}

impl Store {
    /// Edits values, formulas, shape texts and fonts of an adopted document,
    /// or of the proposal of `id`, and gives values to workbook cells the
    /// original leaves empty, as the `value-edits` contract describes, with
    /// the operations recorded before them. The request is recorded in
    /// mappings.yml with the content it changes.
    pub fn edit_values(
        &self,
        id: &str,
        proposal: bool,
        request: &Value,
        dry_run: bool,
    ) -> Result<Value> {
        let result = self.edit_values_named(id, proposal, request, dry_run, &[], true);
        self.as_given(id, proposal, request, result)
    }

    /// The refusal of a request an agent wrote naming the target of its edit
    /// as the request does, a cell by its address as shown now. Where the
    /// row and column operations recorded show the cell of that address in
    /// the original elsewhere, a refusal of the value or the target says
    /// where: the address may have been read before them.
    fn as_given(
        &self,
        id: &str,
        proposal: bool,
        request: &Value,
        result: Result<Value>,
    ) -> Result<Value> {
        let mut error = match result {
            Ok(report) => return Ok(report),
            Err(error) => error,
        };
        let Some(Rejection(refusal)) = error.downcast_mut::<Rejection>() else {
            return Err(error);
        };
        let Some(given) = refusal["edit"]
            .as_u64()
            .and_then(|index| request["edits"].get(index as usize))
        else {
            return Err(error);
        };
        let Some(cell) = given["cell"].as_str() else {
            return Err(error);
        };
        let sheet = given["sheet"]
            .as_str()
            .or_else(|| refusal["target"]["sheet"].as_str())
            .map(str::to_owned);
        refusal["target"] = json!({"sheet":sheet,"cell":cell});
        if let Some(sheet) = sheet
            && matches!(
                refusal["code"].as_str(),
                Some("before_mismatch" | "target_not_found")
            )
            && let Ok(dir) = self.structure_dir(id, proposal)
            && let Ok(inspected) = self.inspect(&dir, false)
            && identity::is_excel(&inspected.extraction)
            && let Ok(recorded) = read_mappings(&dir.join("mappings.yml"))
            && let Ok(operations) = excel::parse_operations(
                recorded["operations"].as_array().map_or(&[], Vec::as_slice),
                &inspected.extraction.sheets,
            )
            && operations.iter().any(|operation| operation.sheet == sheet)
            && let Ok(shown) = excel::map_coordinate(&sheet, cell, &operations)
            && shown.as_deref() != Some(cell)
        {
            refusal["moved"] = json!({"shown_at":shown,"hint":format!("cell names the address as the sheet shows it now, after the row and column operations recorded. If {cell} was read before them, the cell that was at {cell} then is shown at shown_at now (null: deleted)")});
        }
        Err(error)
    }

    /// [`Store::edit_values`] recording the sheet `operations` with the
    /// edits, both checked and written together. The commands that build
    /// their edits name the cells of the original by their addresses there
    /// (cell), as the content names them.
    pub(super) fn edit_values_with(
        &self,
        id: &str,
        proposal: bool,
        request: &Value,
        dry_run: bool,
        operations: &[Value],
    ) -> Result<Value> {
        self.edit_values_named(id, proposal, request, dry_run, operations, false)
    }

    /// The edits of a request an agent wrote (`written`) name the cells of
    /// an Excel sheet by their addresses as the sheet shows them now, after
    /// the row, column and cell operations recorded: [`Store::shown_cells`]
    /// reads them as the content names them.
    fn edit_values_named(
        &self,
        id: &str,
        proposal: bool,
        request: &Value,
        dry_run: bool,
        operations: &[Value],
        written: bool,
    ) -> Result<Value> {
        // An edit is placed by its sheet, or by an element alone, which one
        // page holds; told before the contract's error, which names neither.
        // A cell named alone is on the page of a document of one page, or on
        // the one page whose cell there holds the value before names.
        let mut paged = None;
        if request["edits"].as_array().is_some_and(|edits| {
            edits
                .iter()
                .any(|edit| edit.get("sheet").is_none() && edit.get("element").is_none())
        }) {
            let dir = self.structure_dir(id, proposal)?;
            let inspected = self.inspect(&dir, false)?;
            let names: Vec<String> = inspected
                .original_extraction()
                .sheets
                .iter()
                .filter_map(|sheet| sheet["name"].as_str().map(str::to_owned))
                .collect();
            let mut request = request.clone();
            for (index, edit) in request["edits"]
                .as_array_mut()
                .context("edits")?
                .iter_mut()
                .enumerate()
            {
                if edit.get("sheet").is_some() || edit.get("element").is_some() {
                    continue;
                }
                let pages: Vec<&str> = if let [name] = names.as_slice() {
                    vec![name.as_str()]
                } else if let Some(before) = edit.get("before").filter(|before| !before.is_null()) {
                    // The original's cell the edit names on each page: its
                    // cell on any, or where its address is shown now on
                    // each page that has it.
                    let mut cells: Vec<(Option<&str>, Value)> = vec![];
                    if let Some(cell) = edit.get("cell").filter(|_| !written) {
                        cells.push((None, cell.clone()));
                    } else if let Some(cell) = edit.get("cell") {
                        for name in &names {
                            let mut one = edit.clone();
                            one["sheet"] = json!(name);
                            match self.shown_cells(&dir, &json!({"edits":[one]})) {
                                Ok(Some(shown)) => {
                                    if let Some(cell) = shown["edits"][0].get("cell") {
                                        cells.push((Some(name.as_str()), cell.clone()));
                                    }
                                }
                                Ok(None) => cells.push((Some(name.as_str()), cell.clone())),
                                Err(_) => {}
                            }
                        }
                    }
                    let mut pages = vec![];
                    for (entry, mapping) in inspected.entries().enumerate() {
                        if let Some(MappingTarget::Cell { sheet, cell }) = mapping.target()?
                            && cells.iter().any(|(page, named)| {
                                named == cell && page.is_none_or(|page| page == sheet)
                            })
                            && inspected
                                .content
                                .get(entry)
                                .is_some_and(|field| read_as(&field.value) == read_as(before))
                            && !pages.contains(&sheet)
                        {
                            pages.push(sheet);
                        }
                    }
                    pages
                } else {
                    vec![]
                };
                let [page] = pages.as_slice() else {
                    return Err(Rejection(json!({"code":"invalid_request","edit":index,"message":format!(
                        "edit {index} names no sheet: add sheet, the sheet or page its target is on (the name of its page, as elements-read gives it: {}), or name the target by element, which is found by its ID alone",
                        names.join(", "))})).into());
                };
                edit["sheet"] = json!(page);
            }
            paged = Some(request);
        }
        let request = paged.as_ref().unwrap_or(request);
        // Agents gave the value_edit of a reading under its own name.
        if request.get("value_edit").is_some_and(Value::is_object) {
            return Err(rejection(
                "invalid_request",
                "the request holds value_edit: write what value_edit holds (actor, base, source_sha256, reason and edits) as the request itself, without value_edit around it",
            ));
        }
        // Agents wrote the request themselves and left out the versions a
        // reading gives filled in.
        if let Some(key) = ["base", "source_sha256"]
            .into_iter()
            .find(|key| request.get(key).is_none_or(|value| value == ""))
        {
            return Err(rejection(
                "invalid_request",
                format!(
                    "the request gives no {key}: copy value_edit from the reply of documents extraction-read {id} (or elements-read), which has base and source_sha256 filled in, and write its edits"
                ),
            ));
        }
        validate("value-edits", request)
            .map_err(|error| rejection("invalid_request", format!("{error:#}")))?;
        let dir = self.structure_dir(id, proposal)?;
        let placed = self.placed_elements(&dir, request)?;
        let request = placed.as_ref().unwrap_or(request);
        // A cell named where it is shown now is named as the content names
        // it, which the request recorded keeps. The reply names it as given.
        let given = request;
        let shown = if written {
            self.shown_cells(&dir, request)?
        } else {
            None
        };
        let request = shown.as_ref().unwrap_or(request);
        let named = |index: usize, edit: &Value| {
            let mut target = refusal_target(edit);
            if let Some(cell) = given["edits"][index].get("cell")
                && let Some(target) = target.as_object_mut()
            {
                target.remove("element");
                target.insert("cell".to_owned(), cell.clone());
            }
            target
        };
        // The layout the inspection loads is kept, which the edits are placed
        // on, and so are the pages of the sheets they name: each is read once.
        // The inspection loads the layout with the original's sheets, which
        // lacks the fonts of the sheets operations add: a workbook with such
        // operations is read again with them.
        let sheets: Vec<&str> = array(&request["edits"])?
            .iter()
            .filter_map(|edit| edit["sheet"].as_str())
            .collect();
        let keep = inspection::Keep {
            layout: true,
            pages: &sheets,
        };
        let (mut inspected, kept) = self
            .inspect_layout(&dir, false, &Planned::new(), &keep)
            .map_err(|error| {
                rejection(
                    "invalid_document",
                    format!("the document fails check before the edit; fix that first: {error:#}"),
                )
            })?;
        let kept = if inspected.original.is_some() {
            Kept::default()
        } else {
            kept
        };
        if !inspected.source_current {
            return Err(rejection(
                "source_changed",
                "the original changed or is missing; re-import it before editing values",
            ));
        }
        // The values of a document other than a workbook are text, which a
        // number given for them is read as.
        let text = (!identity::is_excel(&inspected.extraction))
            .then(|| as_text(request))
            .flatten();
        let request = text.as_ref().unwrap_or(request);
        let (dated, conversions) = dated(request, &inspected.extraction)?;
        let request = dated.as_ref().unwrap_or(request);
        if request["base"] != inspected.fingerprint.as_str()
            || request["source_sha256"] != inspected.meta["source"]["sha256"]
        {
            // The request sent again after it was written, as after a
            // response that did not arrive: the content changed by the
            // request itself, the last the document records.
            if operations.is_empty()
                && request["source_sha256"] == inspected.meta["source"]["sha256"]
                && read_mappings(&dir.join("mappings.yml"))?["value_edits"]
                    .as_array()
                    .and_then(|recorded| recorded.last())
                    .is_some_and(|last| {
                        last["actor"] == request["actor"]
                            && last["reason"] == request["reason"]
                            && last["edits"] == request["edits"]
                    })
            {
                return Ok(json!({"state":"unchanged","already_recorded":true,
                    "content":inspected.fingerprint,
                    "edits":array(&request["edits"])?.len()}));
            }
            return Err(base_changed(&inspected));
        }
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        let book = Source::open(&source)?;
        if book.parser() == "native-text/1" {
            return Err(rejection(
                "unsupported_format",
                "text documents are edited in the original and imported again",
            ));
        }
        let edits = array(&request["edits"])?;
        let all: Vec<usize> = (0..edits.len()).collect();
        let planned = self.plan_values(
            &dir,
            &mut inspected,
            kept,
            false,
            &book,
            request,
            &all,
            operations,
        );
        let mut plan = match planned {
            Ok(plan) => plan,
            Err(error) => {
                // Name the edits the writer refuses on their own.
                let refused = crate::data::rejection(&error)
                    .is_some_and(|payload| payload["code"] == "writeback_refused");
                if refused && edits.len() > 1 && edits.len() <= ISOLATED_EDITS {
                    // Planning let the content go: it is read again for these.
                    let mut whole = self.inspect(&dir, false)?;
                    let failing: Vec<usize> = all
                        .iter()
                        .copied()
                        .filter(|&index| {
                            self.plan_values(
                                &dir,
                                &mut whole,
                                Kept::default(),
                                true,
                                &book,
                                request,
                                &[index],
                                operations,
                            )
                            .is_err()
                        })
                        .collect();
                    let mut payload = crate::data::rejection(&error).unwrap().clone();
                    payload["edits"] = json!(failing);
                    return Err(Rejection(payload).into());
                }
                return Err(error);
            }
        };
        ensure!(
            hash(&fs::read(&source)?) == request["source_sha256"],
            "source changed during value edit"
        );
        let state = if plan.unchanged {
            "unchanged"
        } else if dry_run {
            "planned"
        } else {
            self.commit(&dir, &plan.planned, &inspected.fingerprint)?;
            "written"
        };
        let content = plan
            .checked
            .as_ref()
            .map_or(&inspected.fingerprint, |checked| &checked.fingerprint);
        let mut result = json!({"state":state,"content":content,"edits":edits.len(),"verification":plan.verification});
        if plan.new_cells > 0 {
            result["new_cells"] = json!(plan.new_cells);
        }
        if !conversions.is_empty() {
            let mut conversions = conversions;
            for conversion in &mut conversions {
                if let Some(index) = conversion["edit"].as_u64() {
                    conversion["target"] = named(index as usize, &edits[index as usize]);
                }
            }
            result["converted"] = json!(conversions);
        }
        // What the edits wrote, as agents read the document again to see it.
        if !plan.changed.is_empty() {
            let listed: Vec<Value> = plan
                .changed
                .iter()
                .take(WRITTEN_LISTED)
                .map(|&index| {
                    let edit = &edits[index];
                    let mut item = json!({"target":named(index, edit)});
                    for key in ["before", "after"] {
                        if let Some(value) = edit.get(key) {
                            item[key] = value.clone();
                        }
                    }
                    if let Some(font) = edit["font"].get("after") {
                        item["font"] = font.clone();
                    }
                    item
                })
                .collect();
            result["written"] = json!({"edits": listed});
            if plan.changed.len() > WRITTEN_LISTED {
                result["written"]["more"] = json!(plan.changed.len() - WRITTEN_LISTED);
            }
        }
        if !plan.formula_texts.is_empty() {
            let named: Vec<Value> = plan
                .formula_texts
                .iter()
                .map(|&index| json!({"edit":index,"target":named(index, &edits[index])}))
                .collect();
            result["formula_texts"] = json!({"edits":named,"message":"these edits wrote text starting with = into a cell holding no formula: the cell holds that text, not a formula. To make it a formula, edit it again with formula: true, the text as before and the formula as after"});
        }
        if !plan.layout_warnings.is_empty() {
            result["layout_warnings"] = json!(plan.layout_warnings);
        }
        // The written content was inspected when planned; its status is made
        // from that inspection rather than by inspecting the document again.
        if state == "written"
            && let Some(checked) = plan.checked.take()
        {
            let row = self.state_of(id, &dir, Ok(checked));
            self.remember_state(id, &dir, &row);
        }
        Ok(result)
    }

    /// Plans the edits at `indices` of `request` on the document in `dir`:
    /// the content pages, layout and mappings they leave, checked like
    /// `check`, and written by the original's writer to a scratch file with
    /// every other pending change, as export writes them. The layout and the
    /// pages `kept` holds are those the inspection read; the others are read.
    /// Unless `keep`, the
    /// content of `inspected` is let go once the edits are planned, before
    /// the document they leave is inspected: the two together took most of
    /// the room a large sheet's edit takes.
    #[allow(clippy::too_many_arguments)]
    fn plan_values(
        &self,
        dir: &Path,
        inspected: &mut Inspection,
        kept: Kept,
        keep: bool,
        book: &Source,
        request: &Value,
        indices: &[usize],
        operations: &[Value],
    ) -> Result<PlannedValues> {
        let edits = array(&request["edits"])?;
        let extraction = &inspected.extraction;
        let workbook = identity::is_excel(extraction);
        let Kept {
            layout: kept_layout,
            pages: mut kept_pages,
        } = kept;
        let mut current = match kept_layout {
            Some(layout) => layout,
            None => identity::load(dir, extraction, &Planned::new())?,
        };
        // Cells past the rows and columns the extraction's cells reach take
        // values too, given the identities they lack.
        if workbook {
            let page_of: BTreeMap<String, String> = current
                .sheets
                .iter()
                .map(|(page, sheet)| Ok((string(&sheet["name"])?.to_owned(), page.clone())))
                .collect::<Result<_>>()?;
            // The rows and columns of each page, read once for all its edits.
            let mut lines_of: HashMap<&str, identity::KeyLines> = HashMap::default();
            for &index in indices {
                let edit = &edits[index];
                let (Some(sheet), Some(cell)) = (edit["sheet"].as_str(), edit["cell"].as_str())
                else {
                    continue;
                };
                let (Some(page), Ok(_)) = (page_of.get(sheet), excel::coordinate(cell)) else {
                    continue;
                };
                let lines = match lines_of.entry(page.as_str()) {
                    Entry::Occupied(lines) => lines.into_mut(),
                    Entry::Vacant(place) => {
                        place.insert(identity::KeyLines::new(current.sheet(page)?))
                    }
                };
                let (column, row) = excel::coordinate(cell)?;
                if lines.get("rows", &format!("r{row}")).is_some()
                    && lines.get("columns", &excel::column_name(column)?).is_some()
                {
                    continue;
                }
                identity::reach_cell(&mut current, page, lines, cell)?;
            }
        }
        let originals: BTreeSet<&str> = extraction
            .sheets
            .iter()
            .filter_map(|sheet| sheet["name"].as_str())
            .collect();
        // The pages by sheet name, and the entries by what they write.
        let mut pages_by_name = BTreeMap::new();
        for (page, sheet) in &current.sheets {
            pages_by_name.insert(string(&sheet["name"])?, page.as_str());
        }
        let mut positioned: HashMap<(&str, &str, &str, &str), usize> = HashMap::default();
        let mut targeted: HashMap<(&str, &str), Vec<usize>> = HashMap::default();
        let mut shaped: HashMap<(&str, &str), usize> = HashMap::default();
        for (index, entry) in inspected.entries().enumerate() {
            if let Some(position) = entry.position()? {
                positioned.insert(
                    (entry.page()?, entry.block()?, position.row, position.column),
                    index,
                );
            }
            match entry.target()? {
                Some(MappingTarget::Cell { sheet, cell }) => {
                    targeted.entry((sheet, cell)).or_default().push(index)
                }
                Some(MappingTarget::Shape { sheet, shape }) if entry.writeback()? == "shape" => {
                    shaped.insert((sheet, shape), index);
                }
                _ => {}
            }
        }
        let extracted: foldhash::HashSet<(&str, &str)> = extraction
            .sheets
            .iter()
            .flat_map(|sheet| {
                let name = sheet["name"].as_str().unwrap_or_default();
                sheet.cells.iter().map(move |cell| (name, cell.address()))
            })
            .collect();
        // The pages the edits change, held typed as the inspection read
        // them: a large sheet as JSON took several times its values.
        let mut pages: BTreeMap<String, EditedPage> = BTreeMap::new();
        let mut written = BTreeSet::new();
        let mut new_cells: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut formula_texts: Vec<usize> = vec![];
        // The formulas given to cells holding none, by page, row and column
        // identity, and those of them cleared, by page and key.
        let mut new_formulas: Vec<(String, String, String)> = vec![];
        let mut dropped_formulas: Vec<(String, String)> = vec![];
        // The formulas given, by page and key, with the operation each is
        // written after.
        let mut framed: Vec<(String, String, Option<String>)> = vec![];
        // The edits changing their value or font, the ones mappings records.
        let mut changing = Vec::new();
        // Where each edit writes, by page, block, row and column.
        let mut places = BTreeMap::new();
        // What the edits look up in each page's layout and each sheet's
        // merges, read once for all of them.
        let mut lookups: HashMap<&str, identity::SheetLookup<'_>> = HashMap::default();
        let mut merged: HashMap<&str, Option<excel::Merges<'_>>> = HashMap::default();
        for &index in indices {
            let edit = &edits[index];
            let sheet = string(&edit["sheet"])?;
            let refuse = |code: &str, message: String| refusal(code, index, edit, message);
            let Some(&page) = pages_by_name.get(sheet) else {
                return Err(Rejection(json!({"code":"sheet_not_found","message":format!("the document has no sheet or page {sheet}"),"edit":index,"sheets":pages_by_name.keys().collect::<Vec<_>>()})).into());
            };
            let layout_sheet = current.sheet(page)?;
            let lookup = lookups
                .entry(page)
                .or_insert_with(|| identity::SheetLookup::new(layout_sheet, page));
            let file = inspected
                .page_files
                .get(page)
                .with_context(|| format!("{sheet} has no content page"))?;
            let slot_of = |block: &str, row: &str, column: &str, entry: Option<usize>| Slot {
                page: page.to_owned(),
                file: file.clone(),
                block: block.to_owned(),
                row: row.to_owned(),
                column: column.to_owned(),
                entry,
            };
            let from_entry = |index: usize| -> Result<Slot> {
                let entry = inspected.entry(index);
                let position = entry.position()?.context("entry without position")?;
                Ok(slot_of(
                    entry.block()?,
                    position.row,
                    position.column,
                    Some(index),
                ))
            };
            let slot = if let Some(cell) = edit["cell"].as_str() {
                let found = targeted
                    .get(&(sheet, cell))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let editable = found.iter().copied().find(|&i| {
                    inspected
                        .entry(i)
                        .writeback()
                        .is_ok_and(|w| matches!(w, "cell" | "formula" | "new_formula"))
                });
                match (editable, found.first()) {
                    (Some(entry), _) => from_entry(entry)?,
                    (None, Some(&entry)) => {
                        return Err(refuse(
                            "not_editable",
                            format!(
                                "{sheet}!{cell} is not written back: {}",
                                inspected.entry(entry).reason()?
                            ),
                        ));
                    }
                    (None, None) => {
                        let (column, row) = excel::coordinate(cell)?;
                        let (row, column) = (format!("r{row}"), excel::column_name(column)?);
                        let known = lookup.identity("rows", &row).is_some()
                            && lookup.identity("columns", &column).is_some();
                        if !workbook || !originals.contains(sheet) || !known {
                            let error = json!({"code":"target_not_found","message":format!(
                                "{sheet}!{cell} holds no value the document can edit: it lies outside the rows and columns of the sheet, an operation deletes it, or the format writes back only the text extracted; name the cells of inserted slides by element, as elements-read gives them"
                            ),"edit":index,"target":refusal_target(edit)});
                            return Err(Rejection(error).into());
                        }
                        if !merged.contains_key(sheet) {
                            let merges = extraction
                                .sheets
                                .iter()
                                .find(|s| s["name"] == sheet)
                                .map(|s| excel::Merges::new(&s["merges"]))
                                .transpose()?;
                            merged.insert(sheet, merges);
                        }
                        if let Some(range) = merged[sheet]
                            .as_ref()
                            .map(|merges| merges.hiding(cell))
                            .transpose()?
                            .flatten()
                        {
                            return Err(refuse(
                                "not_editable",
                                format!(
                                    "{sheet}!{cell} is hidden by the merged range {range}; Excel shows only its top-left cell, so write the value there"
                                ),
                            ));
                        }
                        slot_of("table-1", &row, &column, None)
                    }
                }
            } else if let Some(shape) = edit["shape"].as_str() {
                let entry = shaped.get(&(sheet, shape)).copied().ok_or_else(|| {
                    refuse(
                        "target_not_found",
                        format!("{sheet} has no editable text of shape {shape}: it holds no text, or a row or column deletion takes it with the cells holding it, as Excel does"),
                    )
                })?;
                from_entry(entry)?
            } else {
                let element = string(&edit["element"])?;
                let (block, row, column) = lookup
                    .binding(element)?
                    .map_err(|error| refuse("target_not_found", format!("{error:#}")))?;
                let Some((row_key, column_key)) = lookup.place(&block, &row, &column)? else {
                    return Err(refuse(
                        "target_not_found",
                        format!(
                            "{sheet} has no row or column of element {element}: an operation deletes it, or it names no place of the page"
                        ),
                    ));
                };
                match positioned
                    .get(&(page, block.as_str(), row_key.as_str(), column_key.as_str()))
                    .copied()
                {
                    Some(entry) => from_entry(entry)?,
                    None => {
                        let inserted = row_key.contains('-') || column_key.contains('-');
                        if block != "table-1" || !(workbook || inserted) {
                            return Err(refuse(
                                "target_not_found",
                                format!(
                                    "element {element} of {sheet} holds no text the document can edit"
                                ),
                            ));
                        }
                        slot_of(&block, &row_key, &column_key, None)
                    }
                }
            };
            // A formula given to a cell holding none: the cell becomes a
            // formula of the page, written at its place.
            let mut slot = slot;
            let written_after = edit["written_after"].as_str();
            if let Some(frame) = written_after {
                if edit["formula"] != true && slot.block != "formulas" {
                    return Err(refuse(
                        "invalid_request",
                        "written_after goes with a formula: one given with formula: true, or the edit of an existing formula".into(),
                    ));
                }
                if !current
                    .operations
                    .iter()
                    .any(|operation| operation.id == frame)
                {
                    return Err(refuse(
                        "invalid_request",
                        format!(
                            "written_after {frame} names no row, column or cell operation recorded"
                        ),
                    ));
                }
            }
            // The value a formula given to the cell takes the place of.
            let mut replaced: Option<Value> = None;
            if edit["formula"] == true {
                if !workbook {
                    return Err(refuse(
                        "invalid_request",
                        "formula applies to the cells of an Excel workbook".into(),
                    ));
                }
                let formula = edit["after"].as_str().filter(|text| text.starts_with('='));
                let Some(formula) = formula else {
                    return Err(refuse(
                        "value_type_mismatch",
                        "after must be a formula, text starting with =".into(),
                    ));
                };
                if let Err(error) = excel::check_formula(&formula[1..]) {
                    return Err(refuse("value_type_mismatch", format!("{error:#}")));
                }
                if slot.block == "table-1" {
                    let entry = slot.entry.map(|index| inspected.entry(index));
                    let original = match entry.map(EntryRef::target).transpose()?.flatten() {
                        Some(MappingTarget::Cell { sheet, cell }) => {
                            extracted.contains(&(sheet, cell))
                        }
                        Some(MappingTarget::Shape { .. }) => true,
                        _ => false,
                    };
                    if original {
                        return Err(refuse(
                            "not_editable",
                            "a new formula goes into a cell the original leaves empty, or one an operation inserts; replace an existing formula without formula, and give a value cell its formula in Excel".into(),
                        ));
                    }
                    let (Some(row), Some(column)) = (
                        lookup.identity("rows", &slot.row),
                        lookup.identity("columns", &slot.column),
                    ) else {
                        return Err(refuse(
                            "target_not_found",
                            format!("{sheet} has no row or column identity for the cell"),
                        ));
                    };
                    let key = identity::formula_name(page, &slot.row, &slot.column);
                    new_formulas.push((page.to_owned(), row, column));
                    if !pages.contains_key(&slot.file) {
                        let page = match kept_pages.remove(&slot.page) {
                            Some(page) => page,
                            None => {
                                self.read_content_grid_with(dir, &slot.file, extraction, &current)?
                            }
                        };
                        pages.insert(slot.file.clone(), EditedPage::new(page));
                    }
                    let content = pages.get_mut(&slot.file).unwrap();
                    // A value given to the cell before goes; the formula takes its place.
                    replaced = content.value("table-1", &slot.row, &slot.column).cloned();
                    content.remove("table-1", &slot.row, &slot.column);
                    content.title("formulas", "数式原文");
                    slot.block = "formulas".into();
                    slot.row = key;
                    slot.column = "formula".into();
                    slot.entry = None;
                }
            }
            // A formula edited is written as the cells stand after the
            // operation it names, or as the original's places give them.
            if slot.block == "formulas" && edit.get("after").is_some() {
                framed.push((
                    slot.page.clone(),
                    slot.row.clone(),
                    written_after.map(str::to_owned),
                ));
            }
            places.insert(
                index,
                (
                    slot.page.clone(),
                    slot.block.clone(),
                    slot.row.clone(),
                    slot.column.clone(),
                ),
            );
            if !written.insert((
                slot.page.clone(),
                slot.block.clone(),
                slot.row.clone(),
                slot.column.clone(),
            )) {
                return Err(refuse(
                    "duplicate_target",
                    "another edit of the request names the same value; give its value and its font in one edit".into(),
                ));
            }
            let entry = slot.entry.map(|index| inspected.entry(index));
            let writeback = entry.map(EntryRef::writeback).transpose()?;
            if let (Some(entry), Some("excluded" | "pending")) = (entry, writeback) {
                return Err(refuse(
                    "not_editable",
                    format!("the value is not written back: {}", entry.reason()?),
                ));
            }
            if !pages.contains_key(&slot.file) {
                let page = match kept_pages.remove(&slot.page) {
                    Some(page) => page,
                    None => self.read_content_grid_with(dir, &slot.file, extraction, &current)?,
                };
                pages.insert(slot.file.clone(), EditedPage::new(page));
            }
            let content = pages.get_mut(&slot.file).unwrap();
            // The font the value holds, and whether ranges of its characters
            // are given fonts of their own.
            let held_font = slot
                .entry
                .and_then(|index| inspected.content.get(index))
                .and_then(|field| field.font.as_deref());
            let ranged = held_font.is_some_and(|font| {
                font["ranges"]
                    .as_array()
                    .is_some_and(|ranges| !ranges.is_empty())
            });
            let mut value_changed = false;
            if edit.get("before").is_some() {
                let held = content.value(&slot.block, &slot.row, &slot.column).cloned();
                // A cell given a formula is read as it stood: the value given
                // to it before, which the formula takes the place of.
                let stood = held
                    .clone()
                    .or_else(|| replaced.clone())
                    .unwrap_or_default();
                let present = held.unwrap_or_default();
                // before checks that the value is what was read: written as
                // another JSON type, it reads the same, and after is held to
                // the type of the value.
                let read = read_as(&stood).is_some() && read_as(&stood) == read_as(&edit["before"]);
                // An empty cell is read as null; "" names it too.
                let empty = stood.is_null() && edit["before"] == "";
                if !same_value(&stood, &edit["before"]) && !read && !empty {
                    let error = json!({"code":"before_mismatch","message":"before is not the current value; read the content again","edit":index,"target":refusal_target(edit),"current":stood});
                    return Err(Rejection(error).into());
                }
                let after = &edit["after"];
                if !same_value(&present, after) {
                    changing.push(index);
                    value_changed = true;
                    // The ranges are places in the text as it stands.
                    if ranged && edit["font"]["clear_ranges"] != true {
                        return Err(Rejection(json!({"code":"partial_format","message":"ranges of this text are given fonts of their own (font.ranges), which a changed text would misplace; clear them in the same edit with font {\"clear_ranges\": true}, change the text, and give the ranges again","edit":index,"target":refusal_target(edit),"ranges":held_font.map(|font| font["ranges"].clone())})).into());
                    }
                }
                let expected = match (writeback, entry) {
                    // A new formula is cleared back to an empty cell.
                    (Some("new_formula"), _) if after.is_null() => None,
                    (Some("formula" | "new_formula"), _) => (!after
                        .as_str()
                        .is_some_and(|text| text.starts_with('=')))
                    .then_some(
                        "a formula, text starting with = as the cell's formula is; the cell shows its result",
                    ),
                    (Some("shape"), _) => (!after.is_string()).then_some("text"),
                    _ if !workbook => (!after.is_string()).then_some("text; give \"\" to clear it"),
                    (Some(_), Some(entry)) => {
                        let kind = entry.position()?.context("entry without position")?.kind;
                        (!after.is_null() && super::kind(after) != kind).then_some(match kind {
                            "number" => "a number, as the cell holds",
                            "boolean" => "true or false, as the cell holds",
                            _ => "text, as the cell holds; quote digits to keep them text",
                        })
                    }
                    _ => None,
                };
                if let Some(expected) = expected {
                    return Err(Rejection(json!({"code":"value_type_mismatch","message":format!("after must be {expected}"),"edit":index,"target":refusal_target(edit),"after":after})).into());
                }
                // Agents wrote a formula into an empty cell without formula,
                // and read it back as the formula they meant.
                if workbook
                    && slot.block != "formulas"
                    && after.as_str().is_some_and(|text| text.starts_with('='))
                {
                    formula_texts.push(index);
                }
                // A cell holding no value in the original, or one an operation
                // inserts, is left empty again when its value is cleared.
                let holds_none = match entry.map(EntryRef::target).transpose()?.flatten() {
                    None => true,
                    Some(MappingTarget::Cell { sheet, cell }) => {
                        !extracted.contains(&(sheet, cell))
                    }
                    Some(MappingTarget::Shape { .. }) => false,
                    Some(_) => true,
                };
                if after.is_null() && holds_none && slot.block == "formulas" {
                    // A new formula cleared leaves its cell empty again.
                    dropped_formulas.push((slot.page.clone(), slot.row.clone()));
                }
                if after.is_null() && holds_none {
                    content.remove(&slot.block, &slot.row, &slot.column);
                } else {
                    if slot.entry.is_none() && slot.block == "formulas" {
                        let (row, column) = new_formulas
                            .last()
                            .map(|(_, row, column)| (row.clone(), column.clone()))
                            .context("new formula without its cell")?;
                        new_cells
                            .entry(slot.page.clone())
                            .or_default()
                            .push(elements::cell_id(&row, &column));
                    } else if slot.entry.is_none() {
                        let id = elements::cell_id(
                            &lookup
                                .identity("rows", &slot.row)
                                .unwrap_or_else(|| slot.row.clone()),
                            &lookup
                                .identity("columns", &slot.column)
                                .unwrap_or_else(|| slot.column.clone()),
                        );
                        new_cells.entry(slot.page.clone()).or_default().push(id);
                        content.title(&slot.block, "本文");
                    }
                    content.set(&slot.block, &slot.row, &slot.column, after.clone());
                }
            }
            if edit.get("font").is_some() {
                let target = entry.map(EntryRef::target).transpose()?.flatten();
                let original = match &target {
                    Some(
                        MappingTarget::Cell { sheet, .. } | MappingTarget::Shape { sheet, .. },
                    ) => originals.contains(sheet),
                    _ => false,
                };
                let font = match slot.entry {
                    Some(index) if original && book.font_edits_supported() => inspected
                        .content
                        .get(index)
                        .and_then(|field| field.font.as_deref()),
                    _ => None,
                };
                let Some(font) = font else {
                    // A cell the original leaves empty, a value written to
                    // one, or a cell of a row an operation inserted has no
                    // text of the original to give a font: it takes the
                    // whole format of a cell that looks as wanted.
                    if let (Source::Excel(_), true, Some(cell)) =
                        (&book, book.font_edits_supported(), edit["cell"].as_str())
                    {
                        let sheet = edit["sheet"].as_str().unwrap_or_default();
                        return Err(refuse(
                            "font_unsupported",
                            format!(
                                "{sheet}!{cell} holds no text of the original (it is empty there, or its row was inserted), and values gives fonts to the text the original holds; give the cell the format of a cell that looks as wanted (font, fill, borders, alignment, number format): documents format <document> --sheet {sheet} --range {cell} --from <that cell> --reason <why>, or documents cells copy <document> --sheet {sheet} --range <that cell> --to {cell} --formats-only --reason <why> to take its merge too"
                            ),
                        ));
                    }
                    return Err(refuse(
                        "font_unsupported",
                        "fonts are edited on the cells and shape texts of an Excel original and the paragraphs and table cells of a Word or PowerPoint original; set the fonts of other text in Office".into(),
                    ));
                };
                let request = &edit["font"];
                let cell_font = matches!(book, Source::Excel(_)) && edit.get("shape").is_none();
                if request["clear_ranges"] == true || request.get("range").is_some() {
                    if request.get("before").is_some() {
                        return Err(refuse(
                            "invalid_request",
                            "a font edit of a range gives range and after, without before; clear_ranges stands alone".into(),
                        ));
                    }
                    let mut applied = font.clone();
                    if request["clear_ranges"] == true {
                        if request.get("range").is_some() || request.get("after").is_some() {
                            return Err(refuse(
                                "invalid_request",
                                "clear_ranges stands alone in font; give the ranges again in another request".into(),
                            ));
                        }
                        if let Some(fields) = applied.as_object_mut() {
                            fields.remove("ranges");
                        }
                    } else {
                        if value_changed {
                            return Err(refuse(
                                "invalid_request",
                                "a font edit of a range names characters of the text as it stands; change the text in a request before".into(),
                            ));
                        }
                        let text = content
                            .value(&slot.block, &slot.row, &slot.column)
                            .and_then(Value::as_str)
                            .filter(|_| !matches!(writeback, Some("formula" | "new_formula")))
                            .map(str::to_owned);
                        let Some(text) = text else {
                            return Err(refuse(
                                "font_unsupported",
                                "a range of characters is given a font in a text value; a number, a date or a formula has one font".into(),
                            ));
                        };
                        let range = &request["range"];
                        let wanted = range["text"].as_str().unwrap_or_default();
                        let length = wanted.chars().count();
                        if length == 0 {
                            return Err(refuse(
                                "invalid_request",
                                "font range gives the characters it names as text".into(),
                            ));
                        }
                        let total = text.chars().count();
                        let starts: Vec<usize> = (0..total.saturating_sub(length) + 1)
                            .filter(|&at| {
                                length <= total
                                    && crate::fonts::characters(&text, &(at..at + length)) == wanted
                            })
                            .collect();
                        let start = match range["start"].as_u64() {
                            Some(start) => {
                                let start = usize::try_from(start)?;
                                if !starts.contains(&start) {
                                    return Err(Rejection(json!({"code":"range_mismatch","message":format!("the text does not hold {wanted:?} at {start}; start counts characters from 0"),"edit":index,"target":refusal_target(edit),"text":text,"found_at":starts})).into());
                                }
                                start
                            }
                            None => match starts.as_slice() {
                                [start] => *start,
                                _ => {
                                    return Err(Rejection(json!({"code":"range_mismatch","message":if starts.is_empty() {format!("the text does not hold {wanted:?}")} else {format!("the text holds {wanted:?} more than once; give start, one of found_at")},"edit":index,"target":refusal_target(edit),"text":text,"found_at":starts})).into());
                                }
                            },
                        };
                        if range["end"]
                            .as_u64()
                            .is_some_and(|end| end != (start + length) as u64)
                        {
                            return Err(refuse(
                                "range_mismatch",
                                format!(
                                    "font range end must be {} for the {length} characters of text from {start}",
                                    start + length
                                ),
                            ));
                        }
                        let change = FontEdit::parse_ranged(&request["after"])
                            .map_err(|error| refuse("invalid_request", format!("{error:#}")))?;
                        if cell_font {
                            crate::fonts::excel_name(&change)
                                .map_err(|error| refuse("invalid_request", format!("{error:#}")))?;
                        }
                        // A range given again takes what the edit sets over
                        // what it held.
                        let mut ranges = font["ranges"].as_array().cloned().unwrap_or_default();
                        let mut new = change.json();
                        let place = ranges.iter().position(|held| {
                            held["start"] == json!(start) && held["end"] == json!(start + length)
                        });
                        if let Some(place) = place {
                            let mut held = ranges.remove(place);
                            if let (Some(held), Some(new)) = (held.as_object_mut(), new.as_object())
                            {
                                held.extend(new.clone());
                            }
                            new = held;
                        }
                        new["start"] = json!(start);
                        new["end"] = json!(start + length);
                        ranges.push(new);
                        applied["ranges"] = Value::Array(ranges);
                    }
                    if applied != *font && changing.last() != Some(&index) {
                        changing.push(index);
                    }
                    content.set_font(&slot.block, &slot.row, &slot.column, applied);
                    continue;
                }
                let before = edit["font"]["before"].as_object().context("font before")?;
                let after = edit["font"]["after"].as_object().context("font after")?;
                if let Some(mark) = crate::fonts::MARKS
                    .iter()
                    .find(|mark| after.contains_key(**mark))
                {
                    return Err(refuse(
                        "invalid_request",
                        format!(
                            "font {mark} is set on a range of characters: give font.range with the characters and after, without before; the emphasis of a whole cell is set with documents format"
                        ),
                    ));
                }
                if !before.keys().eq(after.keys()) {
                    return Err(refuse(
                        "invalid_request",
                        "font before must give the current value of each property after changes"
                            .into(),
                    ));
                }
                if let Some(property) = before
                    .iter()
                    .find(|(property, value)| !crate::fonts::same(&font[property.as_str()], value))
                    .map(|(property, _)| property)
                {
                    return Err(Rejection(json!({"code":"before_mismatch","message":format!("font before {property} is not the current font"),"edit":index,"target":refusal_target(edit),"current":font})).into());
                }
                let change = FontEdit::parse(&edit["font"]["after"])
                    .map_err(|error| refuse("invalid_request", format!("{error:#}")))?;
                if matches!(book, Source::Excel(_)) && edit.get("shape").is_none() {
                    crate::fonts::excel_name(&change)
                        .map_err(|error| refuse("invalid_request", format!("{error:#}")))?;
                }
                let applied = change.applied(font);
                if !crate::fonts::same_font(&applied, font) && changing.last() != Some(&index) {
                    changing.push(index);
                }
                content.set_font(&slot.block, &slot.row, &slot.column, applied);
            }
        }
        // The layout the edits were placed on, with the cells they reach.
        let mut layout = current;
        for (page, row, column) in &new_formulas {
            identity::add_formula(&mut layout, page, row, column)?;
        }
        for (page, key, written_after) in &framed {
            if !dropped_formulas.iter().any(|(p, k)| p == page && k == key) {
                identity::frame_formula(&mut layout, page, key, written_after.as_deref())?;
            }
        }
        for (page, key) in &dropped_formulas {
            identity::drop_formula(&mut layout, page, key)?;
        }
        // The groups of the pages that take new cells, by page.
        let mut page_groups = BTreeMap::new();
        for (page, cells) in &new_cells {
            let sheet = layout.sheet(page)?;
            let mut groups = elements::metadata_groups(&sheet.metadata)?;
            elements::adopt_cells(sheet, &mut groups, cells)?;
            page_groups.insert(page.clone(), groups);
        }
        let mut planned = Planned::new();
        for (name, page) in pages {
            let page = page.finish();
            let groups = page_groups.remove(string(&page.fields["page_id"])?);
            let body = elements::encode_runtime(page, &mut layout, groups)?;
            planned.insert(name, Some(elements::content_bytes(&body, &layout)?));
        }
        planned.insert(
            "layout.yml".into(),
            Some(identity::stored(layout, extraction)?),
        );
        let unchanged = operations.is_empty()
            && planned.iter().all(|(name, bytes)| {
                bytes
                    .as_deref()
                    .is_some_and(|bytes| holds(dir, name, bytes))
            });
        if unchanged {
            return Ok(PlannedValues {
                planned,
                checked: None,
                verification: json!({}),
                layout_warnings: vec![],
                unchanged,
                new_cells: 0,
                formula_texts,
                changed: vec![],
            });
        }
        // Edits giving a value or font its current one are not recorded.
        if !changing.is_empty() || !operations.is_empty() {
            let mappings_path = dir.join("mappings.yml");
            let mut mappings = read_mappings(&mappings_path)?;
            if !changing.is_empty() {
                mappings["value_edits"]
                    .as_array_mut()
                    .context("value edits record")?
                    .push(json!({"actor":request["actor"],"reason":request["reason"],
                        "edits":changing.iter().map(|&i| edits[i].clone()).collect::<Vec<_>>()}));
            }
            mappings["operations"]
                .as_array_mut()
                .context("operations record")?
                .extend(operations.iter().cloned());
            planned.insert(
                "mappings.yml".into(),
                Some(stored_mappings(&mappings_path, &mappings)?),
            );
        }
        if !keep {
            inspected.release_content();
        }
        let checked = self
            .inspect_with(dir, false, &planned)
            .map_err(|error| rejection("validation_failed", format!("{error:#}")))?;
        // The original's writer writes the edits with every other pending
        // change, as export will, before any managed file changes.
        let writeback = self
            .writeback(dir, &checked, book)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        let stage = Stage::new_in(&under(&self.arp, "cache/export")?, &self.arp)?;
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        let preview = stage
            .path()
            .join(source.file_name().context("missing filename")?);
        let verification = book
            .patch(&preview, &writeback.edits(&checked)?)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        let layout_warnings = if matches!(book, Source::Excel(_)) {
            // Each changed text at its place in the written workbook: the
            // edit's value, its entry's field, and the change of that field.
            // Only the entries at the places the edits write are kept, of
            // the one a large sheet has for each cell.
            let wanted: foldhash::HashSet<(&str, &str, &str, &str)> = changing
                .iter()
                .filter_map(|index| places.get(index))
                .map(|(page, block, row, column)| {
                    (page.as_str(), block.as_str(), row.as_str(), column.as_str())
                })
                .collect();
            let mut fields = HashMap::default();
            for entry in checked.entries() {
                if let Some(position) = entry.position()? {
                    let place = (entry.page()?, entry.block()?, position.row, position.column);
                    if wanted.contains(&place) {
                        fields.insert(place, entry.field());
                    }
                }
            }
            let changes: HashMap<&str, &Value> = writeback
                .changes
                .iter()
                .filter_map(|change| Some((change["field"].as_str()?, change)))
                .collect();
            let mut targets = vec![];
            for &index in &changing {
                let edit = &edits[index];
                let (Some(after), Some((page, block, row, column))) =
                    (edit["after"].as_str(), places.get(&index))
                else {
                    continue;
                };
                // A formula shows its result, which Excel calculates.
                if block == "formulas" {
                    continue;
                }
                let Some(change) = fields
                    .get(&(page.as_str(), block.as_str(), row.as_str(), column.as_str()))
                    .and_then(|field| *field)
                    .and_then(|field| changes.get(field))
                else {
                    continue;
                };
                let place = match (change["cell"].as_str(), change["shape"].as_str()) {
                    (Some(cell), _) => excel::Place::Cell(cell),
                    (None, Some(shape)) => excel::Place::Shape(shape),
                    (None, None) => continue,
                };
                targets.push(excel::FitTarget {
                    edit: index,
                    sheet: string(&change["sheet"])?,
                    place,
                    before: edit["before"].as_str(),
                    after,
                });
            }
            if targets.is_empty() {
                vec![]
            } else {
                // The estimate reads the written package, not its cells.
                excel::layout_warnings(&excel::Workbook::parts_of(&fs::read(&preview)?)?, &targets)?
            }
        } else {
            vec![]
        };
        Ok(PlannedValues {
            planned,
            checked: Some(checked),
            verification,
            layout_warnings,
            unchanged,
            new_cells: new_cells.values().map(Vec::len).sum(),
            formula_texts,
            changed: changing,
        })
    }
}

/// A page the edits of a request change. The values they add and take out
/// are kept beside the page until all are placed, so that each does not
/// move the values after it; a block holds the rows that hold values.
struct EditedPage {
    page: GridPage,
    /// The values given to places holding none, by block, row and column.
    added: BTreeMap<(String, String, String), (Value, Option<u32>)>,
    /// The places of the page whose values are taken out.
    removed: BTreeSet<(String, String, String)>,
}

impl EditedPage {
    fn new(page: GridPage) -> Self {
        Self {
            page,
            added: BTreeMap::new(),
            removed: BTreeSet::new(),
        }
    }

    fn place(block: &str, row: &str, column: &str) -> (String, String, String) {
        (block.to_owned(), row.to_owned(), column.to_owned())
    }

    /// The value at `row` and `column` of `block`, as the edits so far leave it.
    fn value(&self, block: &str, row: &str, column: &str) -> Option<&Value> {
        let place = Self::place(block, row, column);
        if let Some((value, _)) = self.added.get(&place) {
            return Some(value);
        }
        if self.removed.contains(&place) {
            return None;
        }
        self.page.get(block, row, column).map(|held| &held.value)
    }

    /// Takes out the value at `row` and `column` of `block`, with its font.
    fn remove(&mut self, block: &str, row: &str, column: &str) {
        let place = Self::place(block, row, column);
        self.added.remove(&place);
        if self.page.get(block, row, column).is_some() {
            self.removed.insert(place);
        }
    }

    /// Gives `block` the title `title` when the page has no such block.
    fn title(&mut self, block: &str, title: &str) {
        if !self.page.titles.contains_key(block) {
            self.page.titles.insert(block.to_owned(), json!(title));
        }
    }

    /// Gives `row` and `column` of `block` the value `value`, keeping the
    /// font of one there.
    fn set(&mut self, block: &str, row: &str, column: &str, value: Value) {
        if !self.page.titles.contains_key(block) {
            self.page.titles.insert(block.to_owned(), Value::Null);
        }
        let place = Self::place(block, row, column);
        if !self.removed.contains(&place)
            && let Some(held) = self.page.get_mut(block, row, column)
        {
            held.value = value;
            return;
        }
        self.added.entry(place).or_insert((Value::Null, None)).0 = value;
    }

    /// Gives the value at `row` and `column` of `block` the font `font`,
    /// kept once in the page's font table.
    fn set_font(&mut self, block: &str, row: &str, column: &str, font: Value) {
        if !self.page.font_table.is_array() {
            self.page.font_table = json!([]);
        }
        let table = self.page.font_table.as_array_mut().unwrap();
        let index = table
            .iter()
            .position(|kept| *kept == font)
            .unwrap_or_else(|| {
                table.push(font);
                table.len() - 1
            });
        let index = u32::try_from(index).ok();
        let place = Self::place(block, row, column);
        if let Some((_, held)) = self.added.get_mut(&place) {
            *held = index;
        } else if !self.removed.contains(&place)
            && let Some(held) = self.page.get_mut(block, row, column)
        {
            held.font = index;
        }
    }

    /// The page with the values taken out and those added in their places.
    fn finish(self) -> GridPage {
        let Self {
            mut page,
            added,
            removed,
        } = self;
        if !removed.is_empty() {
            let removed = removed
                .iter()
                .map(|(block, row, column)| (block.as_str(), row.as_str(), column.as_str()))
                .collect();
            page.remove_all(&removed);
        }
        if !added.is_empty() {
            for ((block, row, column), (value, font)) in added {
                page.values.push(GridValue {
                    block: block.into(),
                    row: row.into(),
                    column: column.into(),
                    value,
                    font,
                });
            }
            page.order();
        }
        page
    }
}

/// The request with each date written `YYYY/MM/DD` (or `YYYY-MM-DD`) for a
/// cell of the original holding a number shown as a date given as the
/// date's serial number, as Excel takes a date typed into such a cell; none
/// when no edit gives one. A before written so is read as the serial too: it
/// is the date the cell shows. The conversions of after are listed by edit.
fn dated(request: &Value, extraction: &Extraction) -> Result<(Option<Value>, Vec<Value>)> {
    let date1904 = extraction["date1904"] == true;
    let mut dated = None;
    let mut conversions = vec![];
    for (index, edit) in array(&request["edits"])?.iter().enumerate() {
        let (Some(sheet), Some(cell)) = (edit["sheet"].as_str(), edit["cell"].as_str()) else {
            continue;
        };
        let held = extraction
            .sheets
            .iter()
            .filter(|extracted| extracted["name"] == sheet)
            .flat_map(|extracted| extracted.cells.iter())
            .find(|extracted| extracted.address() == cell);
        let Some(held) = held.filter(|held| {
            held.kind() == CellKind::Number && super::sheet_edit::date_format(held.number_format())
        }) else {
            continue;
        };
        for key in ["before", "after"] {
            let Some(text) = edit[key].as_str() else {
                continue;
            };
            let Some(serial) = super::sheet_edit::date_serial(text, date1904) else {
                continue;
            };
            let request = dated.get_or_insert_with(|| request.clone());
            request["edits"][index][key] = json!(serial);
            if key == "after" {
                conversions.push(json!({"edit":index,"target":refusal_target(edit),"from":text,"to":serial,"number_format":held.number_format()}));
            }
        }
    }
    Ok((dated, conversions))
}

/// The target an edit names, as a refusal gives it.
fn refusal_target(edit: &Value) -> Value {
    let mut target = json!({"sheet":edit["sheet"]});
    for key in ["cell", "shape", "element"] {
        if let Some(value) = edit.get(key) {
            target[key] = value.clone();
        }
    }
    target
}

/// The shapes of each sheet by sheet name and extraction ID.
pub(super) fn shape_drawings(extraction: &Extraction) -> Result<BTreeMap<(&str, &str), &Value>> {
    let mut shapes = BTreeMap::new();
    for sheet in &extraction.sheets {
        for drawing in sheet["drawings"].as_array().into_iter().flatten() {
            shapes.insert((string(&sheet["name"])?, string(&drawing["id"])?), drawing);
        }
    }
    Ok(shapes)
}

impl Store {
    /// `request` with each edit naming a cell of an Excel sheet where the
    /// pending row, column and cell operations show it (`at`) naming it as
    /// the content does: by its address in the original (`cell`), or by its
    /// element where an operation inserted its row or column. None for a
    /// request naming no cell so.
    /// `request` with the sheet of each edit naming an element and no sheet:
    /// the page holding text at that element, or of those, the one whose
    /// value before names; none when every edit names its sheet. Agents
    /// named the element alone, then guessed a page name.
    fn placed_elements(&self, dir: &Path, request: &Value) -> Result<Option<Value>> {
        let edits = array(&request["edits"])?;
        if edits.iter().all(|edit| edit.get("sheet").is_some()) {
            return Ok(None);
        }
        let inspected = self.inspect(dir, false).map_err(|error| {
            rejection(
                "invalid_document",
                format!("the document fails check before the edit; fix that first: {error:#}"),
            )
        })?;
        let layout = identity::load(dir, &inspected.extraction, &Planned::new())?;
        let mut held: HashMap<(&str, &str, &str, &str), usize> = HashMap::default();
        for (index, entry) in inspected.entries().enumerate() {
            if let Some(position) = entry.position()? {
                held.insert(
                    (entry.page()?, entry.block()?, position.row, position.column),
                    index,
                );
            }
        }
        let mut resolved = request.clone();
        for (index, edit) in resolved["edits"]
            .as_array_mut()
            .context("edits")?
            .iter_mut()
            .enumerate()
        {
            if edit.get("sheet").is_some() {
                continue;
            }
            let element = string(&edit["element"])?.to_owned();
            // The pages holding text at the element, with whether it is the
            // value before names.
            let mut found: Vec<(String, bool)> = vec![];
            for page in layout.sheets.keys() {
                let sheet = layout.sheet(page)?;
                let lookup = identity::SheetLookup::new(sheet, page);
                let Ok((block, row, column)) = lookup.binding(&element)? else {
                    continue;
                };
                let Some((row, column)) = lookup.place(&block, &row, &column)? else {
                    continue;
                };
                let Some(&entry) =
                    held.get(&(page.as_str(), block.as_str(), row.as_str(), column.as_str()))
                else {
                    continue;
                };
                let value = inspected.content.get(entry).map(|field| &field.value);
                let named = edit.get("before").is_some_and(|before| {
                    value.is_some_and(|value| read_as(value) == read_as(before))
                });
                found.push((string(&sheet["name"])?.to_owned(), named));
            }
            let named: Vec<&String> = found.iter().filter(|(_, n)| *n).map(|(p, _)| p).collect();
            let pages: Vec<&String> = if named.len() == 1 {
                named
            } else {
                found.iter().map(|(page, _)| page).collect()
            };
            match pages.as_slice() {
                [page] => edit["sheet"] = json!(page),
                [] => {
                    return Err(Rejection(json!({"code":"target_not_found","message":format!(
                        "no page holds text at element {element}: elements-read lists the elements of each page by their IDs"),
                        "edit":index,"target":{"element":element}})).into());
                }
                _ => {
                    return Err(Rejection(json!({"code":"invalid_request","message":format!(
                        "element {element} is on pages {}: add sheet, the page of the one meant",
                        pages.iter().map(|page| page.as_str()).collect::<Vec<_>>().join(", ")),
                        "edit":index,"sheets":pages}))
                    .into());
                }
            }
        }
        Ok(Some(resolved))
    }

    /// `request` with each edit naming a cell of an Excel sheet by its
    /// address as the sheet shows it now, after the row, column and cell
    /// operations recorded, naming it as the content does: by its address in
    /// the original (`cell`), or by its element where an operation inserted
    /// its row or column. None when no operation is recorded, or the
    /// document is no workbook: the addresses are the original's.
    fn shown_cells(&self, dir: &Path, request: &Value) -> Result<Option<Value>> {
        let edits = array(&request["edits"])?;
        let shown = |edit: &Value| edit["cell"].is_string() && edit["sheet"].is_string();
        if !edits.iter().any(shown) {
            return Ok(None);
        }
        let recorded = read_mappings(&dir.join("mappings.yml"))?;
        if recorded["operations"].as_array().is_none_or(Vec::is_empty) {
            return Ok(None);
        }
        let inspected = self.inspect(dir, false).map_err(|error| {
            rejection(
                "invalid_document",
                format!("the document fails check before the edit; fix that first: {error:#}"),
            )
        })?;
        let extraction = &inspected.extraction;
        if !identity::is_excel(extraction) {
            return Ok(None);
        }
        let refuse = |index: usize, edit: &Value, code: &str, message: String| -> anyhow::Error {
            Rejection(json!({"code":code,"message":message,"edit":index,"target":{"sheet":edit["sheet"],"cell":edit["cell"]}})).into()
        };
        let operations =
            excel::parse_operations(array(&recorded["operations"])?, &extraction.sheets)?;
        let layout = identity::load(dir, extraction, &Planned::new())?;
        let mut resolved = request.clone();
        for (index, edit) in resolved["edits"]
            .as_array_mut()
            .context("edits")?
            .iter_mut()
            .enumerate()
        {
            if !shown(edit) {
                continue;
            }
            let at = string(&edit["cell"])?.to_ascii_uppercase();
            let sheet = string(&edit["sheet"])?.to_owned();
            let Some(sheet_index) = extraction
                .sheets
                .iter()
                .position(|candidate| candidate["name"] == sheet.as_str())
            else {
                let names: Vec<_> = extraction
                    .sheets
                    .iter()
                    .map(|s| s["name"].clone())
                    .collect();
                return Err(Rejection(json!({"code":"sheet_not_found","message":format!("the document has no sheet {sheet}"),"edit":index,"sheets":names})).into());
            };
            let page = identity::page_id(&extraction.sheets[sheet_index].fields, sheet_index);
            let own: Vec<excel::StructuralOperation> = operations
                .iter()
                .filter(|operation| operation.sheet == sheet)
                .cloned()
                .collect();
            if own.is_empty() {
                continue;
            }
            let Ok(place) = excel::coordinate(&at) else {
                continue;
            };
            let (row_key, column_key, original) = super::copy_edit::keys_at(&sheet, place, &own)?;
            let target = match original {
                Some(cell) => ("cell", json!(cell)),
                None => {
                    let rows = identity::key_identities(layout.sheet(&page)?, "rows");
                    let columns = identity::key_identities(layout.sheet(&page)?, "columns");
                    match (rows.get(&row_key), columns.get(&column_key)) {
                        (Some(row), Some(column)) => {
                            ("element", json!(elements::cell_id(row, column)))
                        }
                        _ => {
                            return Err(refuse(
                                index,
                                edit,
                                "target_not_found",
                                format!(
                                    "{sheet}!{at} lies outside the rows and columns the sheet uses; add rows or columns for it first (documents rows insert --after last, documents columns insert --after last)"
                                ),
                            ));
                        }
                    }
                }
            };
            // A formula given to a cell named where it is shown reads the
            // cells where they are shown too: it is written as they stand
            // after the last row, column or cell operation.
            let framed = edit["formula"] == true && edit.get("written_after").is_none();
            let fields = edit.as_object_mut().context("edit")?;
            fields.remove("cell");
            fields.insert(target.0.to_owned(), target.1);
            if framed && let Some(last) = operations.last() {
                fields.insert("written_after".to_owned(), json!(last.id));
            }
        }
        Ok(Some(resolved))
    }
}

/// The font changes to write back: each original cell or shape whose current
/// font (that of its content value) differs from the font extracted from the
/// original, with the properties that changed.
pub(super) fn font_changes(inspected: &Inspection) -> Result<Vec<Value>> {
    let (extraction, fields) = (&inspected.extraction, &inspected.content);
    if fields.values().all(|field| field.font.is_none()) {
        return Ok(vec![]);
    }
    let mut cells = BTreeMap::new();
    for sheet in &extraction.sheets {
        for cell in &sheet.cells {
            cells.insert((string(&sheet["name"])?, cell.address()), (sheet, cell));
        }
    }
    let shapes = shape_drawings(extraction)?;
    let originals: BTreeSet<&str> = extraction
        .sheets
        .iter()
        .filter_map(|sheet| sheet["name"].as_str())
        .collect();
    let mut changes = vec![];
    // The entries are read as they are held: the JSON of each took most of
    // the time for a sheet whose fonts are the original's.
    for (index, entry) in inspected.entries().enumerate() {
        if !matches!(entry.writeback(), Ok("cell" | "formula" | "shape")) {
            continue;
        }
        let Some(current) = fields.get(index).and_then(|field| field.font.as_ref()) else {
            continue;
        };
        // A slide copy has no original page; it takes the fonts of the page it
        // copies, which are written before the copy is made.
        let (sheet, original) = match entry.target()? {
            Some(MappingTarget::Cell { sheet, cell }) if originals.contains(sheet) => (sheet, {
                let (sheet, cell) = cells.get(&(sheet, cell)).context("missing cell")?;
                crate::extraction::font(sheet, *cell)?
            }),
            Some(MappingTarget::Shape { sheet, shape }) if originals.contains(sheet) => (
                sheet,
                &shapes
                    .get(&(sheet, shape))
                    .with_context(|| format!("shape {shape} on {sheet} is missing"))?["font"],
            ),
            _ => continue,
        };
        ensure!(
            !original.is_null(),
            "{} has a font the original does not record; re-import the original",
            json!(entry.field())
        );
        let edit = FontEdit::between(original, current)?;
        let target = match entry.target()? {
            Some(MappingTarget::Shape { shape, .. }) => json!({"sheet":sheet,"shape":shape}),
            Some(MappingTarget::Cell { cell, .. }) => json!({"sheet":sheet,"cell":cell}),
            _ => continue,
        };
        if !edit.is_empty() {
            let mut change = target.clone();
            change["before"] = original.clone();
            change["after"] = edit.json();
            change["field"] = json!(entry.field());
            changes.push(change);
        }
        // The ranges of characters given fonts of their own, in the order
        // given: a later one is written over an earlier one.
        for range in current["ranges"].as_array().into_iter().flatten() {
            let ranged = crate::fonts::RangeEdit::parse(range)?;
            let mut change = target.clone();
            change["range"] = json!([ranged.chars.start, ranged.chars.end]);
            change["after"] = ranged.edit.json();
            change["field"] = json!(entry.field());
            changes.push(change);
        }
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::super::test_project::{BOOK, Project, book, cells, code, refused, worksheet};
    use super::*;

    impl Project {
        /// The request of `edits` on the content as it is now.
        fn request(&self, edits: Value) -> Value {
            let (base, sha) = self.store.edit_bases(BOOK, false).unwrap();
            json!({"base":base,"source_sha256":sha,"actor":"test","reason":"test","edits":edits})
        }

        fn edit(&self, request: &Value) -> Result<Value> {
            self.store.edit_values(BOOK, false, request, false)
        }
    }

    #[test]
    fn values_given_for_a_document_of_text_are_read_as_text() {
        let request = json!({"edits":[{"before":5,"after":true},{"before":"a","after":null}]});
        assert_eq!(
            as_text(&request).unwrap()["edits"],
            json!([{"before":"5","after":"true"},{"before":"a","after":null}])
        );
        assert_eq!(as_text(&json!({"edits":[{"after":"x"}]})), None);
        assert!(same_value(&json!(5), &json!(5.0)));
        assert!(!same_value(&json!(5), &json!("5")));
        assert_eq!(read_as(&json!(5)), read_as(&json!("5")));
        assert_eq!(read_as(&json!([5])), None);
    }

    #[test]
    fn edited_values_are_shown_and_listed() {
        let project = Project::orders();
        let report = project
            .values(json!([
                {"sheet":"S","cell":"A2","before":"りんご","after":"もも"},
                {"sheet":"S","cell":"B2","before":2,"after":7},
                {"sheet":"S","cell":"B5","before":null,"after":"新規"}]))
            .unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(report["new_cells"], 1);
        assert_eq!(report["written"]["edits"].as_array().unwrap().len(), 3);
        assert_eq!(report["written"]["edits"][1]["after"], 7);
        let shown = project.shown("S");
        for cell in ["A2=もも", "B2=7", "B5=新規", "C2==B2*10"] {
            assert!(shown.iter().any(|s| s == cell), "{cell}: {shown:?}");
        }
    }

    /// The sheet may be left out where the cell's value tells it.
    #[test]
    fn an_edit_without_a_sheet_is_placed_by_the_value_before() {
        let project = Project::orders();
        project
            .values(json!([{"cell":"A2","before":"りんご","after":"もも"}]))
            .unwrap();
        assert!(project.shown("S").contains(&"A2=もも".to_owned()));
        let refusal = refused(project.values(json!([{"cell":"B9","before":null,"after":1}])));
        assert_eq!(refusal["code"], "invalid_request");
        assert_eq!(refusal["edit"], 0);
        assert!(
            refusal["message"].as_str().unwrap().contains("S, T"),
            "{refusal}"
        );
    }

    #[test]
    fn a_request_not_filled_in_is_told_what_it_lacks() {
        let project = Project::orders();
        let edits = json!([{"sheet":"S","cell":"B2","before":2,"after":7}]);
        let mut without = project.request(edits.clone());
        without["base"] = json!("");
        let refusal = refused(project.edit(&without));
        assert_eq!(refusal["code"], "invalid_request");
        assert!(
            refusal["message"]
                .as_str()
                .unwrap()
                .contains("gives no base")
        );
        let wrapped = json!({"value_edit":project.request(edits)});
        let refusal = refused(project.edit(&wrapped));
        assert!(
            refusal["message"]
                .as_str()
                .unwrap()
                .contains("without value_edit around it")
        );
        let files = project.files();
        assert_eq!(
            code(project.edit(&project.request(json!([])))),
            "invalid_request"
        );
        assert_eq!(project.files(), files);
    }

    /// The same request sent again is told to be recorded; another on the
    /// content it read is refused.
    #[test]
    fn a_request_sent_twice_is_recorded_once() {
        let project = Project::orders();
        let request = project.request(json!([{"sheet":"S","cell":"B2","before":2,"after":7}]));
        project.edit(&request).unwrap();
        let files = project.files();
        let again = project.edit(&request).unwrap();
        assert_eq!(again["state"], "unchanged");
        assert_eq!(again["already_recorded"], true);
        let mut other = request;
        other["edits"][0]["after"] = json!(8);
        let refusal = refused(project.edit(&other));
        assert_eq!(refusal["code"], "base_changed");
        assert_eq!(
            refusal["current"]["base"],
            project.request(json!([]))["base"]
        );
        assert_eq!(project.files(), files);
    }

    #[test]
    fn a_dry_run_and_an_edit_of_nothing_write_nothing() {
        let project = Project::orders();
        let files = project.files();
        let edit = |after: i64| json!([{"sheet":"S","cell":"B2","before":2,"after":after}]);
        let request = project.request(edit(7));
        let planned = project
            .store
            .edit_values(BOOK, false, &request, true)
            .unwrap();
        assert_eq!(planned["state"], "planned");
        assert_eq!(project.values(edit(2)).unwrap()["state"], "unchanged");
        assert_eq!(project.files(), files);
    }

    #[test]
    fn targets_that_take_no_value_are_refused_by_name() {
        let merged = book(&format!(
            r#"{}<mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells>"#,
            cells(&[("A1", "題"), ("A2", "x"), ("B2", "y")])
        ))
        .and_sheet("T", worksheet(&cells(&[("A1", "z")])));
        let project = Project::workbook(&merged);
        let edit = |sheet: &str, cell: &str, before: Value| {
            refused(
                project.values(json!([{"sheet":"T","cell":"A1","before":"z","after":"w"},
                    {"sheet":sheet,"cell":cell,"before":before,"after":"v"}])),
            )
        };
        let hidden = edit("S", "B1", Value::Null);
        assert_eq!(hidden["code"], "not_editable");
        assert_eq!(hidden["target"], json!({"sheet":"S","cell":"B1"}));
        assert_eq!(hidden["edit"], 1);
        assert!(hidden["message"].as_str().unwrap().contains("A1:B1"));
        let unknown = edit("無い", "A1", Value::Null);
        assert_eq!(unknown["code"], "sheet_not_found");
        assert_eq!(unknown["sheets"], json!(["S", "T"]));
        assert_eq!(edit("S", "A2", json!("z"))["code"], "before_mismatch");
        // No edit of a refused request is written.
        assert_eq!(project.shown("T"), ["A1=z"]);
    }

    /// An address read before rows were inserted is told where its cell is
    /// shown now.
    #[test]
    fn a_cell_moved_by_an_operation_is_told_where_it_is() {
        let project = Project::orders();
        project
            .insert_rows("r1", super::super::Position::Before("2".to_owned()), 2)
            .unwrap();
        let refusal = refused(
            project.values(json!([{"sheet":"S","cell":"A2","before":"りんご","after":"もも"}])),
        );
        assert_eq!(refusal["code"], "before_mismatch");
        assert_eq!(refusal["target"], json!({"sheet":"S","cell":"A2"}));
        assert_eq!(refusal["moved"]["shown_at"], "A4");
        project
            .values(json!([{"sheet":"S","cell":"A4","before":"りんご","after":"もも"}]))
            .unwrap();
        assert!(project.shown("S").contains(&"A4=もも".to_owned()));
    }

    const DATED: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="14" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/></cellXfs></styleSheet>"#;

    #[test]
    fn a_date_typed_into_a_date_cell_is_its_serial_number() {
        let project = Project::workbook(
            &book(r#"<sheetData><row r="1"><c r="A1" s="1"><v>45292</v></c><c r="B1"><v>5</v></c></row></sheetData>"#)
                .styles(DATED),
        );
        let report = project
            .values(json!([{"sheet":"S","cell":"A1","before":"2024/1/1","after":"2024-02-01"}]))
            .unwrap();
        assert_eq!(report["converted"][0]["from"], "2024-02-01");
        assert_eq!(report["converted"][0]["to"], 45_323);
        assert_eq!(project.shown("S"), ["A1=45323", "B1=5"]);
        // A cell that shows no date holds a number, which no text is.
        let text = refused(
            project.values(json!([{"sheet":"S","cell":"B1","before":5,"after":"2024/2/1"}])),
        );
        assert_eq!(text["code"], "value_type_mismatch");
        assert_eq!(project.shown("S"), ["A1=45323", "B1=5"]);
    }

    #[test]
    fn a_text_written_as_a_formula_is_told() {
        let project = Project::orders();
        let report = project
            .values(json!([{"sheet":"S","cell":"B5","before":null,"after":"=B2+B3"}]))
            .unwrap();
        assert_eq!(
            report["formula_texts"]["edits"],
            json!([{"edit":0,"target":{"sheet":"S","cell":"B5"}}])
        );
        // One given to a cell holding a formula replaces it.
        let formula = project
            .values(json!([{"sheet":"S","cell":"C2","before":"=B2*10","after":"=B2*20"}]))
            .unwrap();
        assert!(formula.get("formula_texts").is_none(), "{formula}");
        assert!(project.shown("S").contains(&"C2==B2*20".to_owned()));
        let broken = refused(
            project.values(json!([{"sheet":"S","cell":"C3","before":"=B3*10","after":"=SUM(B3"}])),
        );
        assert!(broken["message"].is_string(), "{broken}");
        assert!(project.shown("S").contains(&"C3==B3*10".to_owned()));
    }
}
