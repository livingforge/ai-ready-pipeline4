use super::elements::{GridPage, GridValue};
use super::inspection::Kept;
use super::sheet_edit::{Moment, base_changed, rejection};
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

/// What is recorded beside the value edits of a request.
#[derive(Clone, Copy, Default)]
pub(super) struct Beside<'a> {
    /// The sheet operations checked and written with the edits.
    pub(super) operations: &'a [Value],
    /// For the edits of several commands: where those of each start, the
    /// reason it gives and the operation they belong to. Each is recorded as
    /// its own, and a refusal names no edits tried alone, as the caller finds
    /// the command refused.
    pub(super) commands: &'a [(usize, &'a str, Option<&'a str>)],
    /// The recorded operation the edits belong to, taken back with it.
    pub(super) operation: Option<&'a str>,
    /// Whether the values are those of other cells, as those hold them: a
    /// text that reads as a date stays one.
    pub(super) copied: bool,
    /// The hash of the request an agent sent, recorded with its edits: sent
    /// again, it is told to be recorded ([`Store::already_recorded`]).
    pub(super) sent: Option<&'a str>,
}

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
    /// The edits whose text takes the place of characters in several formats,
    /// with the characters that take the format of the first.
    merged_formats: Vec<(usize, Value)>,
    /// The edits that change a value or a font, in the order given.
    changed: Vec<usize>,
    /// The number formats of the cells the edits asked for are written to.
    formats: HashMap<usize, String>,
}

/// A refusal of the edit at `index` of the request, naming its target.
fn refusal(code: &str, index: usize, edit: &Value, message: impl Into<String>) -> anyhow::Error {
    Rejection(
        json!({"code":code,"message":message.into(),"edit":index,"target":refusal_target(edit)}),
    )
    .into()
}

/// Refuses a control character in what `edit` writes, naming the member.
fn ensure_texts(edit: &Value) -> Result<()> {
    let font = edit["font"]["after"].as_object().into_iter().flatten();
    let written = [("after", &edit["after"])]
        .into_iter()
        .chain(font.map(|(name, value)| (name.as_str(), value)));
    for (name, value) in written {
        if let Some(text) = value.as_str() {
            crate::data::ensure_no_control(text).with_context(|| name.to_owned())?;
        }
    }
    Ok(())
}

/// Whether the content value `current` is `expected`, numbers as numbers.
pub(super) fn same_value(current: &Value, expected: &Value) -> bool {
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

/// Whether an edit's `before` is the value `stood`: written as another JSON
/// type, it reads the same, and an empty cell, read as null, is "" too.
pub(super) fn reads_as(stood: &Value, before: &Value) -> bool {
    same_value(stood, before)
        || read_as(stood).is_some_and(|read| Some(read) == read_as(before))
        || stood.is_null() && before == ""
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
        let sent = crate::data::hash_encoded(request);
        let beside = Beside {
            sent: Some(&sent),
            ..Beside::default()
        };
        let result = self
            .edit_values_named(id, proposal, request, dry_run, &beside, true)
            .or_else(|error| {
                self.already_recorded(id, proposal, request, &sent)
                    .ok_or(error)
            });
        self.as_given(id, proposal, request, result)
    }

    /// [`Store::edit_values`] of edits another command makes of its own, which
    /// belong to the recorded operation `operation`: taking it back puts the
    /// values back.
    pub(super) fn edit_values_of(
        &self,
        id: &str,
        proposal: bool,
        request: &Value,
        dry_run: bool,
        operation: Option<&str>,
    ) -> Result<Value> {
        let beside = Beside {
            operation,
            ..Beside::default()
        };
        let result = self.edit_values_named(id, proposal, request, dry_run, &beside, true);
        self.as_given(id, proposal, request, result)
    }

    /// The reply to a request refused because it is written already, as one
    /// sent again after a response that did not arrive: the last the document
    /// records, whole. It is known by the hash of what was sent, as what is
    /// recorded names the cells and pages the request was found to mean and
    /// leaves out the edits that changed nothing.
    fn already_recorded(
        &self,
        id: &str,
        proposal: bool,
        request: &Value,
        sent: &str,
    ) -> Option<Value> {
        // Not one whose recording failed and could not be taken back at once.
        crate::data::transaction::settle(&self.arp).ok()?;
        let dir = self.structure_dir(id, proposal).ok()?;
        let recorded = read_mappings(&dir.join("mappings.yml")).ok()?;
        if recorded["value_edits"].as_array()?.last()?["request"] != sent {
            return None;
        }
        let (inspected, _) = self.inspect_records(&dir, false, false).ok()?;
        // Whether the original changed since is what the refusal tells.
        inspected.source_current.then(|| {
            json!({"state":"unchanged","already_recorded":true,"content":inspected.fingerprint,
                "edits":request["edits"].as_array().map_or(0, Vec::len)})
        })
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
        // The message names the cell as the content does.
        if let (Some(sheet), Some(held)) = (&sheet, refusal["target"]["cell"].as_str())
            && let Some(message) = refusal["message"].as_str()
        {
            let (held, given) = (format!("{sheet}!{held} "), format!("{sheet}!{cell} "));
            refusal["message"] = json!(message.replacen(&held, &given, 1));
        }
        refusal["target"] = json!({"cell":cell});
        if let Some(sheet) = &sheet {
            refusal["target"]["sheet"] = json!(sheet);
        }
        if let Some(sheet) = sheet
            && matches!(
                refusal["code"].as_str(),
                Some("before_mismatch" | "target_not_found")
            )
            && let Ok(dir) = self.structure_dir(id, proposal)
            && let Ok(inspected) = self.inspect(&dir, false)
            && let Ok(recorded) = read_mappings(&dir.join("mappings.yml"))
            && let Ok(operations) = excel::parse_operations(
                recorded["operations"].as_array().map_or(&[], Vec::as_slice),
                &inspected.operated().sheets,
            )
            && operations.iter().any(|operation| operation.sheet == sheet)
            && let Ok(shown) = excel::map_coordinate(&sheet, cell, &operations)
            && shown.as_deref() != Some(cell)
        {
            refusal["moved"] = json!({"shown_at":shown,"hint":format!("cell names the address as the sheet shows it now, after the row and column operations recorded. If {cell} was read before them, the cell that was at {cell} then is shown at shown_at now (null: deleted)")});
        }
        Err(error)
    }

    /// [`Store::edit_values`] recording what is `beside` the edits with
    /// them, all checked and written together. The commands that build
    /// their edits name the cells of the original by their addresses there
    /// (cell), as the content names them.
    pub(super) fn edit_values_with(
        &self,
        id: &str,
        proposal: bool,
        request: &Value,
        dry_run: bool,
        beside: &Beside<'_>,
    ) -> Result<Value> {
        self.edit_values_named(id, proposal, request, dry_run, beside, false)
    }

    /// The edits of a request an agent wrote (`written`) name the cells of
    /// a sheet or page by their addresses as it shows them now, after
    /// the row, column and cell operations recorded: [`Store::shown_cells`]
    /// reads them as the content names them.
    fn edit_values_named(
        &self,
        id: &str,
        proposal: bool,
        request: &Value,
        dry_run: bool,
        beside: &Beside<'_>,
        written: bool,
    ) -> Result<Value> {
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
                    "the request gives no {key}: copy value_edit from the reply of `{}` (or elements-read), which has base and source_sha256 filled in, and write its edits",
                    suggest("documents extraction-read", &[id], "")
                ),
            ));
        }
        // Told before the contract's error, which names neither the edit nor
        // what it lacks.
        for (index, edit) in request["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            ensure_font_form(index, edit)?;
        }
        validate("value-edits", request)
            .map_err(|error| rejection("invalid_request", format!("{error:#}")))?;
        for name in ["actor", "reason"] {
            if request[name].as_str().is_some_and(crate::data::blank) {
                let message = format!("{name} of the request shows nothing: write it out");
                return Err(rejection("invalid_request", message));
            }
        }
        let dir = self.structure_dir(id, proposal)?;
        let placed = self.on_pages(&dir, request, written)?;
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
            ..Default::default()
        };
        let (mut inspected, kept) = self
            .inspect_layout(&dir, false, &Planned::new(), &keep)
            .map_err(fails_check)?;
        let kept = if inspected.original.is_some() {
            Kept::default()
        } else {
            kept
        };
        self.ensure_request_base(request, &inspected)?;
        self.ensure_editable(&inspected)?;
        // The values of a document other than a workbook are text, which a
        // number given for them is read as.
        let text = (!identity::is_excel(&inspected.extraction))
            .then(|| as_text(request))
            .flatten();
        let request = text.as_ref().unwrap_or(request);
        // The values the targets of some edits hold, the content read once
        // for all of them.
        let held = |indices: &[usize]| -> Result<HashMap<usize, Value>> {
            let loaded;
            let layout = match &kept.layout {
                Some(layout) => layout,
                None => {
                    loaded = identity::load(&dir, &inspected.extraction, &Planned::new())?;
                    &loaded
                }
            };
            held_by_targets(&inspected, layout, array(&request["edits"])?, indices)
        };
        let undated = request;
        let mut as_text = BTreeSet::new();
        let mut dates = dated(request, &inspected, &as_text, beside.copied, held)?;
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        let book = Source::open(&source)?;
        if book.parser() == "native-text/1" {
            return Err(rejection(
                "unsupported_format",
                "text documents are edited in the original and imported again",
            ));
        }
        // Without an operation, the original tells which of the cells it
        // leaves empty show dates, so that a text is not first tried as one.
        let operated = |operations: &Value| operations.as_array().is_some_and(|o| !o.is_empty());
        if !dates.presumed.is_empty()
            && beside.operations.is_empty()
            && !operated(&inspected.mappings["operations"])
            && let Source::Excel(workbook) = &book
        {
            let (indexes, places): (Vec<usize>, Vec<_>) = dates
                .presumed
                .iter()
                .filter_map(|(index, _)| {
                    let edit = &undated["edits"][*index];
                    let cell = excel::coordinate(edit["cell"].as_str()?).ok()?;
                    Some((*index, (edit["sheet"].as_str()?, cell)))
                })
                .unzip();
            let formats: HashMap<usize, String> = indexes
                .into_iter()
                .zip(excel::number_formats_at(&workbook.parts, &places)?)
                .filter_map(|(index, format)| Some((index, format?)))
                .collect();
            as_text = unlike(&dates.presumed, &formats);
            if !as_text.is_empty() {
                dates = dated(undated, &inspected, &as_text, beside.copied, held)?;
            }
        }
        let request = dates.request.as_ref().unwrap_or(undated);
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
            beside,
            &dates.presumed,
        );
        let plan = match planned {
            Ok(plan) => plan,
            Err(error) => {
                // Name the edits the writer refuses on their own.
                let refused = crate::data::rejection(&error)
                    .is_some_and(|payload| payload["code"] == "writeback_refused");
                if refused && beside.commands.is_empty() && edits.len() <= ISOLATED_EDITS {
                    let failing: Vec<usize> = if edits.len() > 1 {
                        // Planning let the content go: it is read again for these.
                        let mut whole = self.inspect(&dir, false)?;
                        // A font range is of the text the edits of its target
                        // before it leave: it is tried after them, and not at
                        // all once one of them is refused.
                        let mut tried: HashMap<String, Option<Vec<usize>>> = HashMap::default();
                        let mut failing = vec![];
                        for &index in &all {
                            let target = named(index, &edits[index]).to_string();
                            let before = tried.entry(target).or_insert_with(|| Some(vec![]));
                            let Some(together) = before else {
                                continue;
                            };
                            together.push(index);
                            let alone = self.plan_values(
                                &dir,
                                &mut whole,
                                Kept::default(),
                                true,
                                &book,
                                request,
                                together,
                                beside,
                                &[],
                            );
                            if alone.is_err() {
                                failing.push(index);
                                *before = None;
                            }
                        }
                        failing
                    } else {
                        all
                    };
                    let mut payload = crate::data::rejection(&error).unwrap().clone();
                    if let ([index], None) = (failing.as_slice(), payload.get("edit")) {
                        payload["edit"] = json!(index);
                        payload["target"] = named(*index, &edits[*index]);
                    }
                    payload["edits"] = json!(failing);
                    return Err(Rejection(payload).into());
                }
                return Err(error);
            }
        };
        // The edits presumed to give a date to a cell that turns out to show
        // none give the text as it is written.
        let unlike = unlike(&dates.presumed, &plan.formats);
        let presumed = plan.formats.clone();
        let again;
        let (mut plan, mut conversions, request) = if unlike.is_empty() {
            (plan, dates.conversions, request)
        } else {
            drop(plan);
            as_text.extend(unlike);
            let mut whole = self.inspect(&dir, false)?;
            again = dated(undated, &whole, &as_text, beside.copied, |indices| {
                let layout = identity::load(&dir, &whole.extraction, &Planned::new())?;
                held_by_targets(&whole, &layout, array(&undated["edits"])?, indices)
            })?;
            let request = again.request.as_ref().unwrap_or(undated);
            let plan = self.plan_values(
                &dir,
                &mut whole,
                Kept::default(),
                false,
                &book,
                request,
                &all,
                beside,
                &[],
            )?;
            (plan, again.conversions.clone(), request)
        };
        let edits = array(&request["edits"])?;
        ensure!(
            crate::data::hash_file(&source, false)? == request["source_sha256"],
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
            for conversion in &mut conversions {
                if let Some(index) = conversion["edit"].as_u64() {
                    if let Some(format) = presumed.get(&(index as usize)) {
                        conversion["number_format"] = json!(format);
                    }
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
                .map(|&index| listed(named(index, &edits[index]), &edits[index]))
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
        if !plan.merged_formats.is_empty() {
            let named: Vec<Value> = plan
                .merged_formats
                .iter()
                .map(|(index, text)| {
                    json!({"edit":index,"target":named(*index, &edits[*index]),"text":text})
                })
                .collect();
            let mut message = "the change goes over characters written in different formats: text was written in another format, and what replaces it takes the format of the characters before it. If part of the new text is to stand out as they did, ".to_owned();
            message.push_str(if book.font_edits_supported() {
                "set its font with font.range"
            } else {
                "set its format in the original"
            });
            result["merged_formats"] = json!({"edits":named,"message":message});
        }
        if !plan.layout_warnings.is_empty() {
            result["layout_warnings"] = json!(plan.layout_warnings);
        }
        if state == "written"
            && let Some(checked) = plan.checked.take()
        {
            self.written(id, &dir, checked);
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
    /// the room a large sheet's edit takes. The formats the cells of the
    /// edits `presumed` to give dates show once written are told.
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
        beside: &Beside<'_>,
        presumed: &[(usize, Moment)],
    ) -> Result<PlannedValues> {
        let operations = beside.operations;
        let edits = array(&request["edits"])?;
        let sheet_names = super::object_edit::sheet_names(inspected);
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
        // Among rows moved, a formula reaching outside may be one that went
        // with its row: the check of the whole document tells it from others.
        let outside = self.external_references()? == crate::project::ExternalReferences::Allow
            || super::move_edit::moves_rows(&current.operations);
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
                let Some(page) = edit["sheet"].as_str().and_then(|s| page_of.get(s)) else {
                    continue;
                };
                let lines = match lines_of.entry(page.as_str()) {
                    Entry::Occupied(lines) => lines.into_mut(),
                    Entry::Vacant(place) => {
                        place.insert(identity::KeyLines::new(current.sheet(page)?))
                    }
                };
                if let Some(element) = edit["element"].as_str() {
                    identity::reach_element(&mut current, page, lines, element)?;
                }
                if let Some(cell) = edit["cell"].as_str()
                    && excel::coordinate(cell).is_ok()
                {
                    identity::reach_cell(&mut current, page, lines, cell)?;
                }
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
        // The places of the formulas of each page as the document holds them,
        // with the operation each is written after.
        let mut formulas_held: HashMap<String, BTreeMap<String, identity::FormulaPlace>> =
            HashMap::default();
        // The edits changing their value or font, the ones mappings records.
        let mut changing = Vec::new();
        // What the cell of an edit held where its before says it otherwise, a
        // number as text or an empty cell as "": taken back, the edit gives
        // the cell what it held, so that is what mappings records.
        let mut held_before: HashMap<usize, Value> = HashMap::default();
        // Where each edit writes, by page, block, row and column.
        let mut places = BTreeMap::new();
        // The original's text whose value each edit changes, by its sheet and
        // its shape or cell.
        let mut targets: HashMap<usize, (String, Option<String>, String)> = HashMap::default();
        // What the edits look up in each page's layout and each sheet's
        // merges, read once for all of them.
        let mut lookups: HashMap<&str, identity::SheetLookup<'_>> = HashMap::default();
        let mut every = array(&inspected.mappings["operations"])?.clone();
        every.extend(operations.iter().cloned());
        let structural = if workbook {
            excel::parse_operations(&every, &extraction.sheets)?
        } else {
            vec![]
        };
        // The recorded operations a font must not come after. The fonts a copy
        // gives its own cells are part of it.
        let recorded = array(&inspected.mappings["operations"])?;
        let (own, formats);
        let format_uses = if !beside.copied
            && beside.operation.is_none()
            && !recorded.is_empty()
            && indices
                .iter()
                .any(|&index| edits[index]["font"].is_object())
        {
            // With the slides copied, whose rows operations insert too.
            let sheets = &inspected.operated().sheets;
            own = excel::parse_operations(recorded, sheets)?;
            formats = excel::parse_format_operations(recorded, sheets)?;
            Some(excel::FormatUses::new(&own, &formats)?)
        } else {
            None
        };
        // The rows of a text document an insertion copies with the fonts of
        // their characters.
        let copied_characters: HashMap<(&str, u64), &str> = recorded
            .iter()
            .filter(|operation| operation["character_fonts"] == true)
            .filter_map(|operation| {
                let row = operation["style_from"].as_u64()?;
                Some((
                    (operation["sheet"].as_str()?, row),
                    operation["id"].as_str()?,
                ))
            })
            .collect();
        let named = indices
            .iter()
            .filter(|&&index| workbook && edits[index]["cell"].is_string())
            .filter_map(|&index| edits[index]["sheet"].as_str())
            .collect();
        let hiding = HidingMerges::new(extraction, &every, &structural, &named)?;
        for &index in indices {
            let edit = &edits[index];
            let sheet = string(&edit["sheet"])?;
            let refuse = |code: &str, message: String| refusal(code, index, edit, message);
            let Some(&page) = pages_by_name.get(sheet) else {
                let mut refusal = missing_sheet(
                    sheet,
                    pages_by_name.keys().map(|name| json!(name)).collect(),
                    array(&inspected.mappings["operations"])?,
                );
                refusal["edit"] = json!(index);
                return Err(Rejection(refusal).into());
            };
            ensure_texts(edit).map_err(|error| refuse("invalid_request", format!("{error:#}")))?;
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
                        let entry = inspected.entry(entry);
                        let mut message =
                            format!("{sheet}!{cell} is not written back: {}", entry.reason()?);
                        // It was hidden with the value it holds.
                        if entry.reason()? == super::mapping::HIDDEN_BY_MERGE
                            && hiding.over(sheet, cell)?.is_none()
                        {
                            message.push_str("; an operation recorded takes that merge apart, so export the document and apply the export (documents apply) first, and then the cell takes a value");
                        }
                        return Err(refuse("not_editable", message));
                    }
                    (None, None) if excel::coordinate(cell).is_err() => {
                        return Err(refuse(
                            "target_not_found",
                            format!(
                                "{sheet}!{cell} lies past XFD1048576, the last cell of a sheet"
                            ),
                        ));
                    }
                    (None, None) => {
                        let (row, column) = match empty_cell_keys(sheet, cell, &current)? {
                            Some(keys) => keys,
                            None => {
                                return Err(refuse(
                                    "target_not_found",
                                    format!("{sheet}!{cell} is a cell an operation deletes"),
                                ));
                            }
                        };
                        let known = lookup.identity("rows", &row).is_some()
                            && lookup.identity("columns", &column).is_some();
                        if !workbook || !originals.contains(sheet) || !known {
                            let error = json!({"code":"target_not_found","message":format!(
                                "{sheet}!{cell} holds no value the document can edit: it lies outside the rows and columns of the sheet, an operation deletes it, or the format writes back only the text extracted"
                            ),"edit":index,"target":refusal_target(edit)});
                            return Err(Rejection(error).into());
                        }
                        if let Some((shown, range)) = hiding.over(sheet, cell)? {
                            return Err(refuse(
                                "not_editable",
                                format!(
                                    "{sheet}!{shown} is hidden by the merged range {range}; Excel shows only its top-left cell, so write the value there"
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
                if let Err(error) = super::inspection::check_formula(&formula[1..], outside) {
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
                    // The layout names a formula by its cell before cells
                    // shift within a band, which one they insert has not.
                    let origin = super::mapping::shown_origin(
                        sheet,
                        &slot.row,
                        &slot.column,
                        &current.operations,
                    )?;
                    if let Some(excel::Origin::Inserted { operation, .. }) = origin
                        && current
                            .operations
                            .iter()
                            .any(|o| o.id == operation && !o.whole())
                    {
                        return Err(refuse(
                            "not_editable",
                            format!(
                                "the cell is one {operation} inserts by shifting cells, which takes a value but no formula; give it its formula in Excel after the export"
                            ),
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
                if edit["before"] != edit["after"]
                    && let Some(formula) = edit["after"].as_str().and_then(|a| a.strip_prefix('='))
                    && excel::check_formula(formula).is_ok()
                    && let Err(error) = sheet_names.check(formula)
                {
                    return Err(refuse("value_type_mismatch", format!("{error:#}")));
                }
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
            // The fonts of ranges of characters go on what the edits before
            // leave: each names one range, and a value takes several.
            let ranges_only = edit.get("before").is_none() && edit["font"].get("range").is_some();
            let first = written.insert((
                slot.page.clone(),
                slot.block.clone(),
                slot.row.clone(),
                slot.column.clone(),
            ));
            if !first && !ranges_only {
                return Err(refuse(
                    "duplicate_target",
                    "another edit of the request names the same value; give its value and its font in one edit, with the edits of its font.range after it".into(),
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
                if !reads_as(&stood, &edit["before"]) {
                    let error = json!({"code":"before_mismatch","message":"before is not the current value, which current gives: check that the edit is still right for it, then give it as before","edit":index,"target":refusal_target(edit),"current":stood});
                    return Err(Rejection(error).into());
                }
                let after = &edit["after"];
                // The same text written after another operation reads other
                // cells: the edit changes the formula, and is taken back.
                let reframed = slot.block == "formulas" && !present.is_null() && {
                    let held = match formulas_held.entry(slot.page.clone()) {
                        Entry::Occupied(held) => held.into_mut(),
                        Entry::Vacant(place) => place.insert(identity::sheet_formula_places(
                            &slot.page,
                            current.sheet(&slot.page)?,
                        )?),
                    };
                    held.get(&slot.row)
                        .is_some_and(|(_, _, frame)| frame.as_deref() != written_after)
                };
                if !same_value(&present, after) || reframed {
                    changing.push(index);
                    value_changed = true;
                    if edit["before"] != stood {
                        held_before.insert(index, stood.clone());
                    }
                    match entry.map(EntryRef::target).transpose()?.flatten() {
                        Some(MappingTarget::Cell { sheet, cell }) => {
                            targets.insert(index, (sheet.to_owned(), None, cell.to_owned()));
                        }
                        Some(MappingTarget::Shape { sheet, shape }) => {
                            let shape = Some(shape.to_owned());
                            targets.insert(index, (sheet.to_owned(), shape, String::new()));
                        }
                        _ => {}
                    }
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
                if let Some(text) = after
                    .as_str()
                    .filter(|_| workbook && slot.block != "formulas")
                {
                    if slot.block == "table-1" {
                        excel::ensure_cell_text(text)
                            .map_err(|error| refuse("writeback_refused", format!("{error:#}")))?;
                    }
                    if text.starts_with('=') {
                        formula_texts.push(index);
                    }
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
                // The slides operations add show text of the original too.
                let original = matches!(
                    target,
                    Some(MappingTarget::Cell { .. } | MappingTarget::Shape { .. })
                );
                // As the edits before leave it, or as the content holds it.
                let font = match slot.entry {
                    Some(index) if original && book.font_edits_supported() => content
                        .font(&slot.block, &slot.row, &slot.column)
                        .or_else(|| {
                            let field = inspected.content.get(index)?;
                            Some(field.font.as_deref()?.clone())
                        }),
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
                        let document = string(&inspected.meta["document_id"])?;
                        let which = if dir.join("proposal.json").is_file() {
                            "--proposal "
                        } else {
                            ""
                        };
                        let on = option("--sheet", sheet);
                        return Err(refuse(
                            "font_unsupported",
                            format!(
                                "{sheet}!{cell} holds no text of the original (it is empty there, or its row was inserted), and values gives fonts to the text the original holds; give the cell the format of a cell that looks as wanted (font, fill, borders, alignment, number format): `{}`, or `{}` to take its merge too",
                                suggest(
                                    "documents format",
                                    &[document],
                                    &format!(
                                        "{which}{on} --range {cell} --from <that cell> --reason <why>"
                                    )
                                ),
                                suggest(
                                    "documents cells copy",
                                    &[document],
                                    &format!(
                                        "{which}{on} --range <that cell> --to {cell} --formats-only --reason <why>"
                                    )
                                )
                            ),
                        ));
                    }
                    if book.font_edits_supported()
                        && matches!(target, Some(MappingTarget::InsertionRow { .. }))
                    {
                        return Err(refuse(
                            "font_unsupported",
                            "an operation inserted this row, which is not in the original yet: it takes the format of the row it was inserted beside. To give its text a font of its own, write the document to the original first (documents export, then documents apply), then set the font".into(),
                        ));
                    }
                    return Err(refuse(
                        "font_unsupported",
                        "fonts are edited on the cells and shape texts of an Excel original and the paragraphs and table cells of a Word or PowerPoint original; set the fonts of other text in Office".into(),
                    ));
                };
                let request = &edit["font"];
                let cell_font = matches!(book, Source::Excel(_)) && edit.get("shape").is_none();
                // What a workbook cannot write is refused by the edit's name.
                let writable = |change: &FontEdit| -> Result<()> {
                    if workbook {
                        crate::fonts::ensure_excel_size(change)
                            .map_err(|error| refuse("writeback_refused", format!("{error:#}")))?;
                    }
                    if cell_font {
                        crate::fonts::excel_name(change)
                            .map_err(|error| refuse("invalid_request", format!("{error:#}")))?;
                    }
                    Ok(())
                };
                // Nor is a font a recorded operation would take along or
                // write over, as it is written after the fonts.
                let free = |whole: bool| -> Result<()> {
                    let (Some(uses), Some(MappingTarget::Cell { sheet, cell })) =
                        (&format_uses, &target)
                    else {
                        return Ok(());
                    };
                    let row = excel::coordinate(cell)?.1;
                    let used = match copied_characters.get(&(*sheet, u64::from(row))) {
                        Some(operation) => Some(*operation),
                        None => uses.first(sheet, cell, whole)?,
                    };
                    match used {
                        Some(operation) => Err(refuse(
                            "font_unsupported",
                            format!(
                                "the operation {operation}, recorded before and not in the original yet, copies the format of this cell or replaces it, and fonts are written before it: the new font would reach other cells too, or be lost. Write the operation to the original first (documents export, then documents apply), then set the font"
                            ),
                        )),
                        None => Ok(()),
                    }
                };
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
                                "clear_ranges stands alone in font; give the ranges again in edits after this one".into(),
                            ));
                        }
                        if let Some(fields) = applied.as_object_mut() {
                            fields.remove("ranges");
                        }
                    } else {
                        if value_changed {
                            return Err(refuse(
                                "invalid_request",
                                "a font edit of a range names characters of the text as the edits before it leave it; change the text in an edit before it".into(),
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
                        let starts = crate::fonts::occurrences(&text, wanted);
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
                        writable(&change)?;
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
                    if applied != font {
                        free(false)?;
                        if changing.last() != Some(&index) {
                            changing.push(index);
                        }
                    }
                    content.set_font(&slot.block, &slot.row, &slot.column, applied);
                    continue;
                }
                let before = request["before"].as_object().context("font before")?;
                let after = request["after"].as_object().context("font after")?;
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
                let change = FontEdit::parse(&request["after"])
                    .map_err(|error| refuse("invalid_request", format!("{error:#}")))?;
                writable(&change)?;
                let applied = change.applied(&font);
                if !crate::fonts::same_font(&applied, &font) {
                    if changing.last() != Some(&index) {
                        changing.push(index);
                    }
                    free(true)?;
                }
                content.set_font(&slot.block, &slot.row, &slot.column, applied);
            }
        }
        // The layout the edits were placed on, with the cells they reach.
        let mut layout = current;
        let mut by_page: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
        for (page, row, column) in &new_formulas {
            by_page.entry(page).or_default().push((row, column));
        }
        for (page, cells) in by_page {
            identity::add_formulas(&mut layout, page, cells)?;
        }
        let mut dropped: BTreeMap<&str, foldhash::HashSet<&str>> = BTreeMap::new();
        for (page, key) in &dropped_formulas {
            dropped.entry(page).or_default().insert(key);
        }
        let mut by_page: BTreeMap<&str, Vec<(&str, Option<&str>)>> = BTreeMap::new();
        for (page, key, written_after) in &framed {
            if !dropped
                .get(page.as_str())
                .is_some_and(|gone| gone.contains(key.as_str()))
            {
                let frames = by_page.entry(page).or_default();
                frames.push((key, written_after.as_deref()));
            }
        }
        for (page, frames) in by_page {
            identity::frame_formulas(&mut layout, page, frames)?;
        }
        for (page, gone) in dropped {
            identity::drop_formulas(&mut layout, page, gone)?;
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
        // An empty cell left empty changes nothing, though the layout reaches it.
        let unchanged = operations.is_empty()
            && (changing.is_empty()
                || planned.iter().all(|(name, bytes)| {
                    bytes
                        .as_deref()
                        .is_some_and(|bytes| holds(dir, name, bytes))
                }));
        if unchanged {
            return Ok(PlannedValues {
                planned,
                checked: None,
                verification: json!({}),
                layout_warnings: vec![],
                unchanged,
                new_cells: 0,
                formula_texts,
                merged_formats: vec![],
                changed: vec![],
                formats: HashMap::default(),
            });
        }
        // Edits giving a value or font its current one are not recorded.
        if !changing.is_empty() || !operations.is_empty() {
            let mappings_path = dir.join("mappings.yml");
            let mut mappings = read_mappings(&mappings_path)?;
            if !changing.is_empty() {
                let records = mappings["value_edits"]
                    .as_array_mut()
                    .context("value edits record")?;
                let mut record = |reason: &Value, operation: Option<&str>, changing: &[usize]| {
                    if !changing.is_empty() {
                        let mut record = json!({"actor":request["actor"],"reason":reason,
                            "edits":changing.iter().map(|&i| {
                                let mut edit = edits[i].clone();
                                if let Some(held) = held_before.get(&i) {
                                    edit["before"] = held.clone();
                                }
                                edit
                            }).collect::<Vec<_>>()});
                        if let Some(operation) = operation {
                            record["operation"] = json!(operation);
                        }
                        if let Some(sent) = beside.sent {
                            record["request"] = json!(sent);
                        }
                        records.push(record);
                    }
                };
                let mut rest = changing.as_slice();
                for (position, (_, reason, operation)) in beside.commands.iter().enumerate() {
                    let end = beside
                        .commands
                        .get(position + 1)
                        .map_or(edits.len(), |(start, _, _)| *start);
                    let (own, after) = rest.split_at(rest.partition_point(|&i| i < end));
                    record(&json!(reason), *operation, own);
                    rest = after;
                }
                record(&request["reason"], beside.operation, rest);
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
        let trial = self.try_writing(dir, &checked, &planned, book, false)?;
        let mut verification = trial.told;
        // Those of the edits recorded before were told with them.
        let merged = match verification.as_object_mut() {
            Some(report) => report.remove("merged_formats"),
            None => None,
        };
        let mut merged_formats = vec![];
        if let Some(Value::Array(merged)) = merged {
            let mut own: HashMap<(&str, &str), usize> = HashMap::default();
            for &index in &changing {
                match targets.get(&index) {
                    Some((sheet, None, cell)) => own.insert((sheet, cell), index),
                    Some((_, Some(shape), _)) => own.insert(("", shape), index),
                    None => None,
                };
            }
            for text in merged {
                let place = match (text["shape"].as_str(), text["sheet"].as_str()) {
                    (Some(shape), _) => ("", shape),
                    (None, Some(sheet)) => (
                        sheet,
                        text["source_cell"]
                            .as_str()
                            .or(text["cell"].as_str())
                            .unwrap_or_default(),
                    ),
                    _ => continue,
                };
                if let Some(&index) = own.get(&place) {
                    merged_formats.push((index, text["text"].clone()));
                }
            }
        }
        let mut formats = HashMap::default();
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
            let changes: HashMap<&str, &Value> = trial
                .writeback
                .changes
                .iter()
                .filter_map(|change| Some((change["field"].as_str()?, change)))
                .collect();
            // Where the edit `index` is written; none for a formula, which
            // shows its result, as Excel calculates it.
            let written_at = |index: usize| -> Option<&Value> {
                let (page, block, row, column) = places.get(&index)?;
                if block == "formulas" {
                    return None;
                }
                let place = (page.as_str(), block.as_str(), row.as_str(), column.as_str());
                changes.get((*fields.get(&place)?)?).copied()
            };
            let mut targets = vec![];
            for &index in &changing {
                let edit = &edits[index];
                let (Some(after), Some(change)) = (edit["after"].as_str(), written_at(index))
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
            let mut dates = vec![];
            for (index, _) in presumed {
                if let Some(change) = written_at(*index)
                    && let (Some(sheet), Some(cell)) =
                        (change["sheet"].as_str(), change["cell"].as_str())
                {
                    dates.push((*index, (sheet, excel::coordinate(cell)?)));
                }
            }
            if targets.is_empty() && dates.is_empty() {
                vec![]
            } else {
                // The estimate reads the written package, not its cells.
                let parts = excel::Workbook::parts_of(&fs::read(&trial.preview)?)?;
                let cells: Vec<_> = dates.iter().map(|(_, place)| *place).collect();
                if !cells.is_empty() {
                    let found = excel::number_formats_at(&parts, &cells)?;
                    formats.extend(dates.iter().zip(found).map(|((index, _), format)| {
                        (*index, format.unwrap_or_else(|| "General".to_owned()))
                    }));
                }
                if targets.is_empty() {
                    vec![]
                } else {
                    excel::layout_warnings(&parts, &targets)?
                }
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
            merged_formats,
            changed: changing,
            formats,
        })
    }
}

/// A page the edits of a request change. The values they add and take out
/// are kept beside the page until all are placed, so that each does not
/// move the values after it; a block holds the rows that hold values.
struct EditedPage {
    page: GridPage,
    /// The values given to places holding none, by block, row and column.
    added: BTreeMap<(String, String, String), Value>,
    /// The places of the page whose values are taken out.
    removed: BTreeSet<(String, String, String)>,
    /// The fonts given, as the last edit of each place leaves them.
    fonts: BTreeMap<(String, String, String), Value>,
}

impl EditedPage {
    fn new(page: GridPage) -> Self {
        Self {
            page,
            added: BTreeMap::new(),
            removed: BTreeSet::new(),
            fonts: BTreeMap::new(),
        }
    }

    fn place(block: &str, row: &str, column: &str) -> (String, String, String) {
        (block.to_owned(), row.to_owned(), column.to_owned())
    }

    /// The value at `row` and `column` of `block`, as the edits so far leave it.
    fn value(&self, block: &str, row: &str, column: &str) -> Option<&Value> {
        let place = Self::place(block, row, column);
        if let Some(value) = self.added.get(&place) {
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
        self.added.insert(place, value);
    }

    /// The font an edit gave the value at `row` and `column` of `block`.
    fn font(&self, block: &str, row: &str, column: &str) -> Option<Value> {
        self.fonts.get(&Self::place(block, row, column)).cloned()
    }

    /// Gives the value at `row` and `column` of `block` the font `font`.
    fn set_font(&mut self, block: &str, row: &str, column: &str, font: Value) {
        self.fonts.insert(Self::place(block, row, column), font);
    }

    /// The page with the values taken out, those added in their places, and
    /// the fonts given, each kept once in the page's font table.
    fn finish(self) -> GridPage {
        let Self {
            mut page,
            added,
            removed,
            fonts,
        } = self;
        if !removed.is_empty() {
            let removed = removed
                .iter()
                .map(|(block, row, column)| (block.as_str(), row.as_str(), column.as_str()))
                .collect();
            page.remove_all(&removed);
        }
        if !added.is_empty() {
            for ((block, row, column), value) in added {
                page.values.push(GridValue {
                    block: block.into(),
                    row: row.into(),
                    column: column.into(),
                    value,
                    font: None,
                });
            }
            page.order();
        }
        if !fonts.is_empty() {
            let mut table = match page.font_table.take() {
                Value::Array(table) => table,
                _ => vec![],
            };
            let mut kept: HashMap<String, usize> = HashMap::default();
            for (index, font) in table.iter().enumerate() {
                kept.entry(font.to_string()).or_insert(index);
            }
            for ((block, row, column), font) in fonts {
                let index = *kept.entry(font.to_string()).or_insert_with(|| {
                    table.push(font);
                    table.len() - 1
                });
                if let Some(held) = page.get_mut(&block, &row, &column) {
                    held.font = u32::try_from(index).ok();
                }
            }
            page.font_table = Value::Array(table);
        }
        page
    }
}

/// A request with the dates and times its edits write given as numbers.
struct Dated {
    /// The request, none when no edit gives one.
    request: Option<Value>,
    /// What became of each `after`, as the reply lists it.
    conversions: Vec<Value>,
    /// The edits taken for dates or times by the text of `after` alone: the
    /// trial write tells whether their cells show such.
    presumed: Vec<(usize, Moment)>,
}

/// The edits of `presumed` whose cells, of the number formats `formats`, show
/// no such date or time.
fn unlike(presumed: &[(usize, Moment)], formats: &HashMap<usize, String>) -> BTreeSet<usize> {
    presumed
        .iter()
        .filter(|(index, moment)| {
            formats
                .get(index)
                .is_some_and(|format| !moment.fits(format))
        })
        .map(|(index, _)| *index)
        .collect()
}

/// The request with each date or time written as text for a cell showing
/// dates or times given as Excel's serial number, as Excel takes one typed
/// into such a cell. A before written so is read as the number too: it is
/// what the cell shows. A cell holding a text keeps one. Whether a cell the
/// original leaves empty, or one an operation inserts or formats, shows a
/// date is known once it is written: its edit is presumed to give one, but
/// for those `as_text`. `held` gives what the targets of edits hold. The
/// values `copied` of other cells are as those hold them.
fn dated(
    request: &Value,
    inspected: &Inspection,
    as_text: &BTreeSet<usize>,
    copied: bool,
    held: impl Fn(&[usize]) -> Result<HashMap<usize, Value>>,
) -> Result<Dated> {
    let extraction = &inspected.extraction;
    let date1904 = extraction["date1904"] == true;
    let mut dated = Dated {
        request: None,
        conversions: vec![],
        presumed: vec![],
    };
    let edits = array(&request["edits"])?;
    let read: Vec<(usize, [Option<Moment>; 2])> = edits
        .iter()
        .enumerate()
        .filter(|(_, edit)| edit["formula"] != true && edit.get("shape").is_none())
        .map(|(index, edit)| {
            let moment = |key: &str| edit[key].as_str().and_then(Moment::of);
            (index, [moment("before"), moment("after")])
        })
        .filter(|(_, moments)| moments.iter().any(Option::is_some))
        .collect();
    if read.is_empty() || !identity::is_excel(extraction) {
        return Ok(dated);
    }
    // The cells of the original given those, looked up in one pass.
    let mut originals: HashMap<(&str, &str), Option<(CellKind, &str)>> = HashMap::default();
    for (index, _) in &read {
        if let (Some(sheet), Some(cell)) = (
            edits[*index]["sheet"].as_str(),
            edits[*index]["cell"].as_str(),
        ) {
            originals.insert((sheet, cell), None);
        }
    }
    for sheet in &extraction.sheets {
        let name = sheet["name"].as_str().unwrap_or_default();
        for cell in &sheet.cells {
            if let Some(found) = originals.get_mut(&(name, cell.address())) {
                *found = Some((cell.kind(), cell.number_format()));
            }
        }
    }
    let operated = inspected.mappings["operations"]
        .as_array()
        .is_some_and(|operations| !operations.is_empty());
    // An operation may have given a cell of the original another format.
    let formatted = !excel::parse_format_operations(
        array(&inspected.mappings["operations"])?,
        &extraction.sheets,
    )?
    .iter()
    .all(|format| {
        format.copy_to.is_none() && format.from.is_none() && format.look.number_format.is_none()
    });
    let original = |index: usize| {
        let edit = &edits[index];
        originals
            .get(&(edit["sheet"].as_str()?, edit["cell"].as_str()?))
            .copied()
            .flatten()
            .filter(|(kind, _)| *kind != CellKind::Null)
    };
    // A before that reads as a date may be the text the cell holds, or how
    // it shows a number.
    let unsure: Vec<usize> = read
        .iter()
        .filter(|(index, [before, _])| before.is_some() && original(*index).is_none())
        .map(|(index, _)| *index)
        .collect();
    let held = if unsure.is_empty() || copied {
        HashMap::default()
    } else {
        held(&unsure)?
    };
    for (index, moments) in read {
        let edit = &edits[index];
        let presumed = match original(index) {
            Some((CellKind::Number, format)) => {
                if moments.iter().flatten().all(|moment| moment.fits(format)) {
                    formatted
                } else if operated {
                    true
                } else {
                    continue;
                }
            }
            Some(_) => continue,
            None => match &edit["before"] {
                Value::Null | Value::Number(_) => true,
                Value::String(before) if before.is_empty() => true,
                Value::String(_) if held.get(&index).is_some_and(Value::is_number) => true,
                _ => continue,
            },
        };
        if presumed && (copied || as_text.contains(&index)) {
            continue;
        }
        for (key, moment) in ["before", "after"].into_iter().zip(moments) {
            let Some((moment, serial)) =
                moment.and_then(|moment| Some((moment.clone(), moment.serial(date1904)?)))
            else {
                continue;
            };
            let request = dated.request.get_or_insert_with(|| request.clone());
            request["edits"][index][key] = serial.clone();
            if key == "after" {
                let format = original(index).map(|(_, format)| format);
                dated.conversions.push(json!({"edit":index,"target":refusal_target(edit),"from":edit[key],"to":serial,"number_format":format}));
                if presumed {
                    dated.presumed.push((index, moment));
                }
            }
        }
    }
    Ok(dated)
}

/// What the targets of the edits at `indices` hold, the elements as `layout`
/// places them; none for one holding nothing.
fn held_by_targets(
    inspected: &Inspection,
    layout: &Layout,
    edits: &[Value],
    indices: &[usize],
) -> Result<HashMap<usize, Value>> {
    let mut pages: HashMap<&str, (&str, identity::SheetLookup<'_>)> = HashMap::default();
    for (page, sheet) in &layout.sheets {
        let lookup = identity::SheetLookup::new(sheet, page);
        pages.insert(string(&sheet["name"])?, (page.as_str(), lookup));
    }
    let mut places: HashMap<(&str, String, String, String), Vec<usize>> = HashMap::default();
    let mut cells: HashMap<(&str, &str), Vec<usize>> = HashMap::default();
    for &index in indices {
        let edit = &edits[index];
        if let (Some(sheet), Some(cell)) = (edit["sheet"].as_str(), edit["cell"].as_str()) {
            cells.entry((sheet, cell)).or_default().push(index);
        }
        let (Some(sheet), Some(element)) = (edit["sheet"].as_str(), edit["element"].as_str())
        else {
            continue;
        };
        let Some((page, lookup)) = pages.get(sheet) else {
            continue;
        };
        let Ok((block, row, column)) = lookup.binding(element)? else {
            continue;
        };
        if let Some((row, column)) = lookup.place(&block, &row, &column)? {
            places
                .entry((*page, block, row, column))
                .or_default()
                .push(index);
        }
    }
    let mut held = HashMap::default();
    if places.is_empty() && cells.is_empty() {
        return Ok(held);
    }
    for (entry, mapping) in inspected.entries().enumerate() {
        if let (Some(MappingTarget::Cell { sheet, cell }), Some(field)) =
            (mapping.target()?, inspected.content.get(entry))
        {
            for index in cells.get(&(sheet, cell)).into_iter().flatten() {
                held.insert(*index, field.value.clone());
            }
        }
        let (Some(position), Some(field)) = (mapping.position()?, inspected.content.get(entry))
        else {
            continue;
        };
        let place = (
            mapping.page()?,
            mapping.block()?.to_owned(),
            position.row.to_owned(),
            position.column.to_owned(),
        );
        for index in places.get(&place).into_iter().flatten() {
            held.insert(*index, field.value.clone());
        }
    }
    Ok(held)
}

/// The merges hiding cells of the sheets edits name, where the operations
/// leave them: a merge taken apart hides none.
struct HidingMerges<'a> {
    coordinates: excel::CoordinateMap<'a>,
    merges: BTreeMap<String, excel::WrittenMerges>,
}

impl<'a> HidingMerges<'a> {
    /// The merges of the sheets `named` of `extraction` after the operations
    /// `values`, of which `structural` move the cells.
    fn new(
        extraction: &Extraction,
        values: &[Value],
        structural: &'a [excel::StructuralOperation],
        named: &BTreeSet<&str>,
    ) -> Result<Self> {
        let mut merges = BTreeMap::new();
        if !named.is_empty() {
            let merging = excel::parse_merge_operations(values, &extraction.sheets)?;
            for sheet in &extraction.sheets {
                let Some(name) = sheet["name"].as_str().filter(|name| named.contains(name)) else {
                    continue;
                };
                let written =
                    excel::WrittenMerges::new(&sheet.fields, structural, &merging, false)?;
                merges.insert(name.to_owned(), written);
            }
        }
        Ok(Self {
            coordinates: excel::CoordinateMap::new(structural),
            merges,
        })
    }

    /// The merge hiding the cell `cell` of the original's `sheet`, with that
    /// cell, both where the operations leave them.
    fn over(&self, sheet: &str, cell: &str) -> Result<Option<(String, &str)>> {
        let Some(merges) = self.merges.get(sheet) else {
            return Ok(None);
        };
        let Some(moved) = self.coordinates.map_point(sheet, cell)? else {
            return Ok(None);
        };
        let Some(range) = merges.hiding(moved) else {
            return Ok(None);
        };
        let shown = format!("{}{}", excel::column_name(moved.0)?, moved.1);
        Ok(Some((shown, range)))
    }
}

/// Refuses the font edit of `edit` that gives neither what one of a whole
/// value takes nor what one of a range of its characters does.
fn ensure_font_form(index: usize, edit: &Value) -> Result<()> {
    let Some(font) = edit.get("font").filter(|font| font.is_object()) else {
        return Ok(());
    };
    let given = |key: &str| font.get(key).is_some();
    if given("clear_ranges") {
        return Ok(());
    }
    if given("range") {
        return if given("after") {
            Ok(())
        } else {
            Err(refusal(
                "invalid_request",
                index,
                edit,
                "the font edit of a range gives range, its characters, and after, what changes of their font",
            ))
        };
    }
    if let Some(mark) = crate::fonts::MARKS
        .iter()
        .find(|mark| font["after"].get(**mark).is_some())
    {
        return Err(refusal(
            "invalid_request",
            index,
            edit,
            format!(
                "font {mark} is set on a range of characters: give font.range with the characters and after, without before; the emphasis of a whole cell is set with documents format"
            ),
        ));
    }
    if given("before") && given("after") {
        return Ok(());
    }
    Err(refusal(
        "invalid_request",
        index,
        edit,
        "the font edit of a whole value gives before and after: after what changes, and before the current value of the same properties, as elements-read gives them in font. For some of its characters, give range and after",
    ))
}

/// An edit as a reply lists it, naming its target `target`.
fn listed(target: Value, edit: &Value) -> Value {
    let mut item = json!({"target":target});
    for key in ["before", "after"] {
        if let Some(value) = edit.get(key) {
            item[key] = value.clone();
        }
    }
    if let Some(font) = edit["font"].get("after") {
        item["font"] = font.clone();
    }
    item
}

/// What `edits`, each changing its value, wrote, as a reply tells it: the
/// first ones, and how many more there are.
pub(super) fn written(edits: &[Value]) -> Value {
    let first = edits.iter().take(WRITTEN_LISTED);
    let mut written = json!({"edits":first
        .map(|edit| listed(refusal_target(edit), edit))
        .collect::<Vec<_>>()});
    if edits.len() > WRITTEN_LISTED {
        written["more"] = json!(edits.len() - WRITTEN_LISTED);
    }
    written
}

/// The target an edit names, as a refusal gives it.
fn refusal_target(edit: &Value) -> Value {
    let mut target = json!({});
    for key in ["sheet", "cell", "shape", "element"] {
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
    /// Refuses a request made on another content or original than those there
    /// are now. Told before what of its targets is not found: they are of the
    /// content it was made on.
    fn ensure_request_base(&self, request: &Value, inspected: &Inspection) -> Result<()> {
        self.ensure_original(inspected)?;
        if request["base"] != inspected.fingerprint.as_str()
            || request["source_sha256"] != inspected.meta["source"]["sha256"]
        {
            return Err(base_changed(inspected));
        }
        Ok(())
    }

    /// `request` with the sheet of each edit naming none, None when every
    /// edit names its own. A document of one page has the target on it. Of
    /// several, a cell is on the page whose cell there, where the page shows
    /// it now for a request `written` by an agent, holds the value before
    /// names; a shape on the page that has it; and an element on the page
    /// holding text at it, or of those, the one whose value before names.
    /// Agents named the target alone, then guessed a page name. Reads every
    /// entry once for all the edits.
    fn on_pages(&self, dir: &Path, request: &Value, written: bool) -> Result<Option<Value>> {
        let edits = array(&request["edits"])?;
        if edits.iter().all(|edit| edit.get("sheet").is_some()) {
            return Ok(None);
        }
        let inspected = self.inspect(dir, false).map_err(fails_check)?;
        self.ensure_request_base(request, &inspected)?;
        let layout = identity::load(dir, &inspected.extraction, &Planned::new())?;
        let names: Vec<&str> = inspected
            .operated()
            .sheets
            .iter()
            .filter_map(|sheet| sheet["name"].as_str())
            .collect();
        let unplaced = |target: &str| {
            edits
                .iter()
                .any(|edit| edit.get("sheet").is_none() && edit.get(target).is_some())
        };
        let recorded = read_mappings(&dir.join("mappings.yml"))?;
        let operations = if written {
            excel::parse_operations(
                array(&recorded["operations"])?,
                &inspected.operated().sheets,
            )?
        } else {
            vec![]
        };
        let coordinates = excel::CoordinateMap::new(&operations);
        let formulas = if operations.is_empty() || !unplaced("cell") {
            HashMap::default()
        } else {
            shown_formulas(dir, &inspected, &operations)?
        };
        // The values each address holds, by page, the pages of each shape, and
        // the entries at each place.
        let mut cells: HashMap<String, Vec<(&str, usize)>> = HashMap::default();
        let mut shapes: HashMap<&str, Vec<&str>> = HashMap::default();
        let mut held: HashMap<(&str, &str, &str, &str), usize> = HashMap::default();
        let (by_cell, by_shape, by_element) =
            (unplaced("cell"), unplaced("shape"), unplaced("element"));
        for (index, entry) in inspected.entries().enumerate() {
            let target = entry.target()?;
            if by_element && let Some(position) = entry.position()? {
                held.insert(
                    (entry.page()?, entry.block()?, position.row, position.column),
                    index,
                );
            }
            match target {
                Some(MappingTarget::Shape { sheet, shape }) if by_shape => {
                    let pages = shapes.entry(shape).or_default();
                    if !pages.contains(&sheet) {
                        pages.push(sheet);
                    }
                }
                Some(MappingTarget::Cell { sheet, cell }) if by_cell => {
                    let address = if operations.is_empty() {
                        Some(cell.to_owned())
                    } else {
                        coordinates.map(sheet, cell)?
                    };
                    if let Some(address) = address {
                        cells.entry(address).or_default().push((sheet, index));
                    }
                }
                Some(
                    target @ (MappingTarget::InsertionRow { sheet, .. }
                    | MappingTarget::InsertionColumn { sheet, .. }),
                ) if by_cell && written => {
                    if let Ok(Some(address)) = target.shown_at(&operations) {
                        cells.entry(address).or_default().push((sheet, index));
                    }
                }
                _ => {}
            }
        }
        let holds = |index: usize, before: Option<&Value>| {
            before.is_some_and(|before| {
                let value = inspected.content.get(index).map(|field| &field.value);
                // A date or time is given as the cell shows it too.
                let moment = || {
                    let moment = Moment::of(before.as_str()?)?;
                    moment.serial(inspected.extraction["date1904"] == true)
                };
                read_as(before).is_some()
                    && (value.and_then(read_as) == read_as(before)
                        || value.is_some_and(|value| value.is_number())
                            && value.cloned() == moment())
            })
        };
        let lookups: Vec<(&str, &str, identity::SheetLookup<'_>)> = layout
            .sheets
            .keys()
            .map(|page| {
                let sheet = layout.sheet(page)?;
                let lookup = identity::SheetLookup::new(sheet, page);
                Ok((page.as_str(), string(&sheet["name"])?, lookup))
            })
            .collect::<Result<_>>()?;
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
            if let [name] = names.as_slice() {
                edit["sheet"] = json!(name);
                continue;
            }
            let before = edit.get("before");
            let mut pages: Vec<&str> = vec![];
            if let Some(element) = edit["element"].as_str() {
                // The pages holding text at the element, with whether it is
                // the value before names.
                let mut found: Vec<(&str, bool)> = vec![];
                for (page, name, lookup) in &lookups {
                    let Ok((block, row, column)) = lookup.binding(element)? else {
                        continue;
                    };
                    let Some((row, column)) = lookup.place(&block, &row, &column)? else {
                        continue;
                    };
                    let place = (*page, block.as_str(), row.as_str(), column.as_str());
                    if let Some(&entry) = held.get(&place) {
                        found.push((name, holds(entry, before)));
                    }
                }
                let named: Vec<&str> = found.iter().filter(|(_, n)| *n).map(|(p, _)| *p).collect();
                pages = if named.len() == 1 {
                    named
                } else {
                    found.iter().map(|(page, _)| *page).collect()
                };
                if pages.is_empty() {
                    return Err(refusal(
                        "target_not_found",
                        index,
                        edit,
                        format!(
                            "no page holds text at element {element}: elements-read lists the elements of each page by their IDs"
                        ),
                    ));
                }
                if pages.len() > 1 {
                    return Err(Rejection(json!({"code":"invalid_request","message":format!(
                        "element {element} is on pages {}: add sheet, the page of the one meant",
                        pages.join(", ")),
                        "edit":index,"target":refusal_target(edit),"sheets":pages}))
                    .into());
                }
            } else if let Some(shape) = edit["shape"].as_str() {
                pages = shapes.get(shape).cloned().unwrap_or_default();
            } else if let Some(cell) = edit["cell"].as_str() {
                let formula = before
                    .and_then(Value::as_str)
                    .and_then(|b| b.strip_prefix('='));
                for &(sheet, entry) in cells.get(cell).into_iter().flatten() {
                    // A formula is given as the cell shows it now too.
                    let shown = || {
                        formula.is_some_and(|formula| {
                            formulas
                                .get(&(sheet.to_owned(), cell.to_owned()))
                                .is_some_and(|shown| shown.now == formula)
                        })
                    };
                    if !pages.contains(&sheet) && (holds(entry, before) || shown()) {
                        pages.push(sheet);
                    }
                }
            }
            let [page] = pages.as_slice() else {
                return Err(refusal(
                    "invalid_request",
                    index,
                    edit,
                    format!(
                        "edit {index} names no sheet: add sheet, the sheet or page its target is on (the name of its page, as elements-read gives it: {})",
                        names.join(", ")
                    ),
                ));
            };
            edit["sheet"] = json!(page);
        }
        Ok(Some(resolved))
    }

    /// `request` with each edit naming a cell of an Excel sheet by its
    /// address as the sheet shows it now, after the row, column and cell
    /// operations recorded, naming it as the content does: by its address in
    /// the original (`cell`), or by its element where an operation inserted
    /// its row or column. The edit of a formula whose `before` is the one the
    /// cell shows now reads the cells where they are shown too, as the
    /// formula given to an empty cell does. None when no operation is
    /// recorded: the addresses are the original's.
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
        let inspected = self.inspect(dir, false).map_err(fails_check)?;
        self.ensure_request_base(request, &inspected)?;
        // With the slides operations add, whose rows they insert too.
        let extraction = inspected.operated();
        let workbook = identity::is_excel(extraction);
        let operations =
            excel::parse_operations(array(&recorded["operations"])?, &extraction.sheets)?;
        if operations.is_empty() {
            return Ok(None);
        }
        let layout = identity::load(dir, &inspected.extraction, &Planned::new())?;
        let pages: BTreeMap<&str, &str> = layout
            .sheets
            .iter()
            .filter_map(|(page, sheet)| Some((sheet["name"].as_str()?, page.as_str())))
            .collect();
        let mut formulas = None;
        // The operations of each sheet, and the identities of its rows and
        // columns, read once for all its edits.
        let mut own_of: HashMap<String, Vec<excel::StructuralOperation>> = HashMap::default();
        let mut lines: HashMap<&str, identity::KeyLines> = HashMap::default();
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
            let Some(&page) = pages.get(sheet.as_str()) else {
                let names = extraction.sheets.iter().map(|s| s["name"].clone());
                let recorded = array(&inspected.mappings["operations"])?;
                let mut refusal = missing_sheet(&sheet, names.collect(), recorded);
                refusal["edit"] = json!(index);
                return Err(Rejection(refusal).into());
            };
            if edit.get("written_after").is_none()
                && edit.get("after").is_some()
                && let Some(before) = edit["before"].as_str().and_then(|b| b.strip_prefix('='))
            {
                let formulas = match &formulas {
                    Some(formulas) => formulas,
                    None => formulas.insert(shown_formulas(dir, &inspected, &operations)?),
                };
                if let Some(formula) = formulas.get(&(sheet.clone(), at.clone()))
                    && formula.now == before
                {
                    edit["before"] = json!(formula.held);
                    // One the operations leave as it is needs no frame.
                    let moved = edit["after"]
                        .as_str()
                        .and_then(|after| after.strip_prefix('='))
                        .is_some_and(|text| {
                            excel::rewrite_formula(text, &sheet, &operations)
                                .is_ok_and(|now| now != text)
                        });
                    if moved && let Some(last) = operations.last() {
                        edit["written_after"] = json!(last.id);
                    }
                }
            }
            let own = own_of.entry(sheet.clone()).or_insert_with(|| {
                let own = operations.iter().filter(|o| o.sheet == sheet);
                own.cloned().collect()
            });
            if own.is_empty() {
                // The cell is where it was, but the cells its formula reads
                // on other sheets may be shown elsewhere.
                let moved = edit["formula"] == true
                    && edit.get("written_after").is_none()
                    && edit["after"]
                        .as_str()
                        .and_then(|after| after.strip_prefix('='))
                        .is_some_and(|text| {
                            excel::rewrite_formula(text, &sheet, &operations)
                                .is_ok_and(|now| now != text)
                        });
                if moved && let Some(last) = operations.last() {
                    edit["written_after"] = json!(last.id);
                }
                continue;
            }
            let Ok(place) = excel::coordinate(&at) else {
                continue;
            };
            let (row_key, column_key, original) = super::copy_edit::keys_at(&sheet, place, own)
                .map_err(|error| match crate::data::rejection(&error) {
                    Some(told) => {
                        let code = told["code"].as_str().unwrap_or("target_not_found");
                        refusal(code, index, edit, crate::data::reason(&error))
                    }
                    None => error,
                })?;
            let target = match original {
                Some(cell) => ("cell", json!(cell)),
                None => {
                    let held = layout.sheet(page)?;
                    let lines = match lines.entry(page) {
                        Entry::Occupied(lines) => lines.into_mut(),
                        Entry::Vacant(place) => place.insert(identity::KeyLines::new(held)),
                    };
                    // A workbook's cells past those the sheet uses take values
                    // too; a page of text has none there.
                    if !workbook
                        && (lines.get("rows", &row_key).is_none()
                            || lines.get("columns", &column_key).is_none())
                    {
                        return Err(refusal(
                            "target_not_found",
                            index,
                            edit,
                            format!(
                                "{sheet}!{at} holds no text the document can edit: it lies outside the rows and columns of the page"
                            ),
                        ));
                    }
                    ("element", json!(lines.cell(held, &row_key, &column_key)))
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

/// The row and column keys a page names the cell `cell` of the original of
/// `sheet` by, one the original leaves empty: those of the row and column it
/// is on after the operations of `layout`, which cells shifted within a band
/// leave their own for. None when an operation deletes it.
fn empty_cell_keys(sheet: &str, cell: &str, layout: &Layout) -> Result<Option<(String, String)>> {
    if !identity::shifts_cells(sheet, &layout.operations) {
        let (column, row) = excel::coordinate(cell)?;
        return Ok(Some((format!("r{row}"), excel::column_name(column)?)));
    }
    let own: Vec<excel::StructuralOperation> = layout
        .operations
        .iter()
        .filter(|operation| operation.sheet == sheet)
        .cloned()
        .collect();
    let Some(shown) = excel::map_coordinate(sheet, cell, &own)? else {
        return Ok(None);
    };
    let (column, row) = excel::coordinate(&shown)?;
    Ok(Some((
        excel::axis_key(row, &own, true)?,
        excel::axis_key(column, &own, false)?,
    )))
}

/// The font changes to write back: each original cell or shape whose current
/// font (that of its content value) differs from the font extracted from the
/// original, with the properties that changed.
pub(super) fn font_changes(inspected: &Inspection) -> Result<Vec<Value>> {
    // The slides operations add take fonts of their own.
    let (extraction, fields) = (inspected.operated(), &inspected.content);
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
        let (sheet, original) = match entry.target()? {
            Some(MappingTarget::Cell { sheet, cell }) => (sheet, {
                let (sheet, cell) = cells.get(&(sheet, cell)).context("missing cell")?;
                crate::extraction::font(sheet, *cell)?
            }),
            Some(MappingTarget::Shape { sheet, shape }) => (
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

    /// A formula given names the cells where they are shown, also when only
    /// the other sheet it reads has rows inserted.
    #[test]
    fn a_formula_reads_the_cells_of_another_sheet_where_they_are_shown() {
        let project = Project::orders();
        project
            .insert_rows("new", super::super::Position::After("1".into()), 1)
            .unwrap();
        project
            .values(json!([
                {"sheet":"T","cell":"A2","before":null,"after":"=S!B4*2","formula":true},
                {"sheet":"T","cell":"A3","before":null,"after":"=A1+1","formula":true}]))
            .unwrap();
        assert_eq!(project.shown("T"), ["A1==S!C4", "A2==S!B4*2", "A3==A1+1"]);
        // Rows inserted after it move what it reads.
        project
            .insert_rows("later", super::super::Position::After("1".into()), 1)
            .unwrap();
        assert_eq!(project.shown("T"), ["A1==S!C5", "A2==S!B5*2", "A3==A1+1"]);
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
        // That the content changed is told first, whatever its targets are
        // on the content as it is now.
        for edit in [
            json!({"cell":"B9","before":null,"after":1}),
            json!({"element":"cell_none","before":1,"after":2}),
            json!({"sheet":"なし","cell":"B2","before":2,"after":7}),
        ] {
            other["edits"] = json!([edit]);
            assert_eq!(code(project.edit(&other)), "base_changed", "{edit}");
        }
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
        // Past the cells the sheet uses, too.
        let nothing = json!([{"sheet":"S","cell":"H20","before":null,"after":null}]);
        assert_eq!(project.values(nothing).unwrap()["state"], "unchanged");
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

    /// A merge a format takes apart hides no cell any more: the cells take
    /// values, also in the rows inserted like its row, until it is made
    /// again.
    #[test]
    fn cells_of_a_merge_taken_apart_take_values() {
        let content = format!(
            r#"{}<mergeCells count="1"><mergeCell ref="A2:C2"/></mergeCells>"#,
            cells(&[("A1", "題"), ("A2", "k"), ("D9", "1")])
        );
        let project = Project::workbook(&book(&content));
        let give = |cell: &str| {
            project.values(json!([{"sheet":"S","cell":cell,"before":null,"after":"v"}]))
        };
        // The refusal names the cell and the merge where the sheet shows them.
        project
            .rows(
                "above",
                EditKind::Insert {
                    position: Position::Before("r1".into()),
                    count: Some(1),
                    style_from: None,
                    no_merges: false,
                    values: None,
                },
            )
            .unwrap();
        let hidden = refused(give("B3"));
        assert_eq!(hidden["code"], "not_editable");
        let told = hidden["message"].as_str().unwrap();
        assert!(
            told.contains("S!B3 is hidden by the merged range A3:C3"),
            "{told}"
        );
        project
            .store
            .remove_operation(BOOK, false, "above", None, false)
            .unwrap();
        assert_eq!(code(give("B2")), "not_editable");
        let apart = FormatRequest {
            sheet: "S".into(),
            range: "A2:C2".into(),
            from: None,
            wrap: None,
            shrink: None,
            horizontal: None,
            vertical: None,
            bold: None,
            italic: None,
            strike: None,
            underline: None,
            fill: None,
            number_format: None,
            borders: vec![],
            row_height: None,
            column_width: None,
            merge: Some(false),
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
        };
        project.store.format_cells(BOOK, false, &apart).unwrap();
        give("B2").unwrap();
        project
            .rows(
                "more",
                EditKind::Insert {
                    position: Position::After("r2".into()),
                    count: None,
                    style_from: None,
                    no_merges: false,
                    values: Some(json!([{"A":"m","B":"n"}])),
                },
            )
            .unwrap();
        assert_eq!(
            project.shown("S"),
            ["A1=題", "A2=k", "B2=v", "A3=m", "B3=n", "D10=1"]
        );
        assert!(
            !project
                .part("xl/worksheets/sheet1.xml")
                .contains("mergeCell ")
        );
    }
}
