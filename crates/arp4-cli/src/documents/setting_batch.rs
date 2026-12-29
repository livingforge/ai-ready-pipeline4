//! Edits of an Excel sheet recorded together: those that change no content
//! (formats, links, notes, validations, conditional formats and tables made
//! of cells), and cells copied to another place.
//! Recording one inspects the whole document and writes every pending change
//! once to try it; a script or a plan that gives hundreds of them to one
//! workbook has that done once for all.
use super::copy_edit::{ACTOR, CopiedCells, CopyPlaces, PastedEdits, bounds};
use super::format_edit::{MergeWidths, SheetOperation, merge_widths, wider_than};
use super::object_edit::sheet_names;
use super::sheet_edit::rejection;
use super::value_edit::{Beside, written};
use super::*;

/// An edit that can be recorded together with others.
pub enum CellSetting {
    Format(Box<FormatRequest>),
    Object(Box<ObjectRequest>),
    Copy(Box<CopyRequest>),
}

impl CellSetting {
    fn header(&self) -> SheetOperation<'_> {
        match self {
            CellSetting::Format(edit) => edit.header(),
            CellSetting::Object(edit) => edit.header(),
            CellSetting::Copy(edit) => edit.header(),
        }
    }

    /// Whether the edit is recorded as the document stands when it is given:
    /// one of a --base, or one only planned, does not wait for others.
    pub fn waits(&self) -> bool {
        let header = self.header();
        header.base.is_none() && !header.dry_run
    }

    /// Whether the edit depends on the values of its cells, so that values
    /// given before it are recorded before it and those given after it
    /// after: one that merges cells or takes a merge apart, that makes a
    /// table of cells, or that copies values.
    pub fn reads(&self) -> bool {
        match self {
            CellSetting::Format(edit) => edit.merge.is_some(),
            CellSetting::Object(edit) => edit.kind == "make_table",
            CellSetting::Copy(edit) => edit.values,
        }
    }

    /// Whether the merges of the sheet decide what the edit is of.
    fn meets_merges(&self) -> bool {
        match self {
            CellSetting::Format(edit) => edit.takes_whole_merges(),
            CellSetting::Object(edit) => edit.kind != "make_table",
            CellSetting::Copy(_) => true,
        }
    }

    /// Whether the edit gives cells values.
    pub fn pastes(&self) -> bool {
        matches!(self, CellSetting::Copy(edit) if edit.values)
    }

    /// Writes what the edit sets into its operation; a copy sets the place
    /// it is found to be of.
    fn settings(&self, operation: &mut Value, sheets: &excel::SheetNames) -> Result<()> {
        match self {
            CellSetting::Format(edit) => edit.settings(operation),
            CellSetting::Object(edit) => return edit.settings(operation, sheets),
            CellSetting::Copy(edit) => edit.mark(operation),
        }
        Ok(())
    }
}

/// Checks that the operations `values`, of the worksheets `sheets`, are read.
fn parsed(values: &[Value], sheets: &[impl crate::extraction::Fields]) -> Result<()> {
    excel::parse_format_operations(values, sheets)?;
    excel::parse_cell_object_operations(values, sheets)?;
    Ok(())
}

/// Edits of one workbook waiting to be recorded together.
pub struct SettingBatch {
    id: String,
    proposal: bool,
    /// Each worksheet, by name, as the operations read it.
    sheets: HashMap<String, Value>,
    /// The names of the worksheets in the order of the workbook.
    names: Vec<Value>,
    /// The sheets a formula or a link can name.
    named: excel::SheetNames,
    widths: MergeWidths,
    /// Every operation by its ID, recorded before or waiting.
    known: HashMap<String, Value>,
    /// The number the last operation ID made for each prefix ends in.
    numbered: HashMap<String, usize>,
    /// What the copies read of each sheet they are of.
    places: HashMap<String, CopyPlaces>,
    cells: HashMap<String, CopiedCells>,
    waiting: Vec<Waiting>,
    reads: bool,
    pastes: bool,
}

/// What an edit waiting records.
struct Waiting {
    operation: Option<Value>,
    /// The value edits of a copy.
    pasted: PastedEdits,
    reason: String,
}

/// The cells given values that are not recorded yet, each by its sheet and
/// its row and column.
pub type Unwritten = BTreeMap<(String, (u32, u32)), usize>;

/// Whether `cells` are given one of the `sheet` that lies in the `range`,
/// or may lie in it.
fn gives(cells: &Unwritten, sheet: &str, range: &str) -> bool {
    if cells.is_empty() {
        return false;
    }
    let Ok((columns, rows)) = bounds(range) else {
        return true;
    };
    let at = |row, column| (sheet.to_owned(), (row, column));
    cells
        .range(at(rows.0, 0)..=at(rows.1, u32::MAX))
        .any(|((_, (_, column)), _)| (columns.0..=columns.1).contains(column))
}

impl SettingBatch {
    /// An empty batch for the document `id`, or its proposal, as `inspected`
    /// found it.
    pub(super) fn of(id: &str, proposal: bool, inspected: &Inspection) -> Result<Self> {
        let sheets = &inspected.extraction.sheets;
        let names: Vec<Value> = sheets.iter().map(|sheet| sheet["name"].clone()).collect();
        Ok(SettingBatch {
            id: id.to_owned(),
            proposal,
            sheets: names
                .iter()
                .map(|name| Ok((string(name)?.to_owned(), json!({"name":name}))))
                .collect::<Result<_>>()?,
            names,
            named: sheet_names(inspected),
            widths: merge_widths(inspected)?,
            known: array(&inspected.mappings["operations"])?
                .iter()
                .filter_map(|operation| {
                    Some((operation["id"].as_str()?.to_owned(), operation.clone()))
                })
                .collect(),
            numbered: HashMap::default(),
            places: HashMap::default(),
            cells: HashMap::default(),
            waiting: vec![],
            reads: false,
            pastes: false,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Whether an edit given depends on the values of its cells
    /// ([`CellSetting::reads`]): values given from here on are recorded
    /// after the batch, not before it.
    pub fn reads(&self) -> bool {
        self.reads
    }

    /// Whether an edit waiting gives cells values.
    pub fn pastes(&self) -> bool {
        self.pastes
    }

    /// What the copies waiting left in the cell at `place` of `sheet`.
    pub fn left_at(&self, sheet: &str, place: (u32, u32)) -> Left<'_> {
        self.cells
            .get(sheet)
            .map_or(Left::Nothing, |cells| cells.left_at(place))
    }

    /// Reads for the copies of `sheet` the document in `dir` as `inspected`
    /// found it: its places, and its cells where `values` are copied.
    fn read(
        &mut self,
        dir: &Path,
        inspected: &Inspection,
        sheet: &str,
        values: bool,
    ) -> Result<()> {
        let mut places = CopyPlaces::new(inspected, sheet)?;
        for operation in self.waiting.iter().filter_map(|w| w.operation.as_ref()) {
            if operation["sheet"] == sheet {
                places.record(operation, std::slice::from_ref(&self.sheets[sheet]))?;
            }
        }
        self.places.insert(sheet.to_owned(), places);
        if values {
            let cells = CopiedCells::new(dir, inspected, sheet)?;
            self.cells.insert(sheet.to_owned(), cells);
            // Values recorded from here on would leave what was read old.
            self.reads = true;
        }
        Ok(())
    }

    /// Adds `edit` to those waiting and reports it as recorded. What its
    /// operation says is checked here; the trial write waits for
    /// [`Store::record_batch`]. None where those waiting, and the values
    /// `unwritten`, are to be recorded first, as the edit is of cells they
    /// give values.
    pub fn add(
        &mut self,
        store: &Store,
        edit: &CellSetting,
        unwritten: &Unwritten,
    ) -> Result<Option<Value>> {
        let header = edit.header();
        if let CellSetting::Copy(copy) = edit {
            copy.copies()?;
        }
        if crate::data::blank(header.reason) {
            return Err(rejection("invalid_reason", "--reason must not be empty"));
        }
        if !self.sheets.contains_key(header.sheet) {
            let names = self.names.clone();
            return Err(Rejection(missing_sheet(header.sheet, names, self.known.values())).into());
        }
        let mut number = self.numbered.get(header.prefix).copied().unwrap_or(0);
        let op_id = match header.id {
            Some(op) => format_edit::given_id(op)?,
            None => loop {
                number += 1;
                let op = format!("{}-{number}", header.prefix);
                if !self.known.contains_key(&op) {
                    break op;
                }
            },
        };
        let mut operation = header.operation(&op_id);
        edit.settings(&mut operation, &self.named)?;
        let mut place = None;
        let mut widened = None;
        if let CellSetting::Copy(copy) = edit {
            if !self.places.contains_key(header.sheet)
                || (copy.values && !self.cells.contains_key(header.sheet))
            {
                let dir = store.structure_dir(&self.id, self.proposal)?;
                let inspected = store.open_for_operations(&dir, header.kind, None)?;
                self.read(&dir, &inspected, header.sheet, copy.values)?;
                store.leave(&dir, inspected);
            }
            let found = self.places[header.sheet].place(copy)?;
            operation["range"] = json!(found.range);
            operation["to"] = json!(found.to);
            place = Some(found);
        } else if edit.meets_merges() {
            if !self.places.contains_key(header.sheet) {
                let dir = store.structure_dir(&self.id, self.proposal)?;
                let inspected = store.open_for_operations(&dir, header.kind, None)?;
                self.read(&dir, &inspected, header.sheet, false)?;
                store.leave(&dir, inspected);
            }
            let places = &self.places[header.sheet];
            let existing = self.known.get(&op_id);
            match edit {
                CellSetting::Format(format) => {
                    widened = format_edit::widen(format, &mut operation, existing, places)?;
                }
                CellSetting::Object(object) => object.ensure_shown(&operation, existing, places)?,
                CellSetting::Copy(_) => {}
            }
        }
        if !matches!(edit, CellSetting::Copy(_))
            && edit.reads()
            && gives(
                unwritten,
                header.sheet,
                operation["range"].as_str().unwrap_or_default(),
            )
        {
            return Ok(None);
        }
        if let Some(existing) = self.known.get(&op_id) {
            return format_edit::recorded_again(existing, &operation).map(Some);
        }
        let sheet = &self.sheets[header.sheet];
        validate_operation(&operation)
            .and_then(|()| {
                parsed(
                    std::slice::from_ref(&operation),
                    std::slice::from_ref(sheet),
                )
            })
            .map_err(|error| rejection("invalid_operation", format!("{error:#}")))?;
        let mut report = json!({"operation":operation,"state":"written"});
        if let CellSetting::Format(edit) = edit
            && let Some(warning) = wider_than(&self.widths, edit)?
        {
            report["warnings"] = json!([warning]);
        }
        if let Some(widened) = widened {
            report["range_widened"] = widened;
        }
        let mut waiting = Waiting {
            operation: Some(operation),
            pasted: PastedEdits::default(),
            reason: header.reason.to_owned(),
        };
        if let (CellSetting::Copy(copy), Some(place)) = (edit, place) {
            let mut pasted = PastedEdits::default();
            if copy.values {
                let pairs = place.pairs();
                let cells = self.cells.get_mut(header.sheet).context("cells read")?;
                let given = |(column, row): (u32, u32)| {
                    !unwritten.is_empty()
                        && unwritten.contains_key(&(header.sheet.to_owned(), (row, column)))
                };
                if cells.waits(&pairs) || pairs.iter().any(|(a, b)| given(*a) || given(*b)) {
                    return Ok(None);
                }
                pasted = match cells.paste(&pairs) {
                    Ok(pasted) => pasted,
                    // The values waiting may give the sheet the row or
                    // column a cell is refused for lacking.
                    Err(_) if self.pastes || !unwritten.is_empty() => return Ok(None),
                    Err(error) => return Err(error),
                };
            }
            report["values"] = json!(pasted.edits.len());
            if !pasted.edits.is_empty() {
                report["written"] = written(&pasted.edits);
                pasted.name_shown(&mut report["written"]);
            }
            waiting.pasted = pasted;
            if !copy.formats {
                waiting.operation = None;
                if waiting.pasted.edits.is_empty() {
                    let operation = &report["operation"];
                    return Ok(Some(json!({"state":"unchanged","operation":operation})));
                }
                report
                    .as_object_mut()
                    .map(|report| report.remove("operation"));
            }
            if let Some(widened) = place.widened {
                report["range_widened"] = widened;
            }
        }
        self.reads |= edit.reads();
        self.pastes |= !waiting.pasted.edits.is_empty();
        if let Some(operation) = &waiting.operation {
            self.known.insert(op_id, operation.clone());
            self.numbered.insert(header.prefix.to_owned(), number);
            if let Some(places) = self.places.get_mut(header.sheet) {
                places.record(operation, std::slice::from_ref(&self.sheets[header.sheet]))?;
            }
        }
        self.waiting.push(waiting);
        Ok(Some(report))
    }

    /// The operations waiting.
    pub(super) fn operations(&self) -> Vec<Value> {
        operations(&self.waiting)
    }
}

/// The operations of `waiting`, in the order given.
fn operations(waiting: &[Waiting]) -> Vec<Value> {
    waiting
        .iter()
        .filter_map(|edit| edit.operation.clone())
        .collect()
}

/// What only the trial write tells of the edits of a request: the texts it
/// estimates cut off, the dates written as numbers, the formulas kept as
/// text and the formats merged.
const NOTICES: [&str; 4] = [
    "layout_warnings",
    "converted",
    "formula_texts",
    "merged_formats",
];

/// Gives the notices of `report` on the edits of several commands, whose
/// edits start at `commands`, to the command each is of, by its place in the
/// batch.
fn notices(report: &Value, commands: &[(usize, usize)]) -> Vec<(usize, Value)> {
    let mut told: BTreeMap<usize, Value> = BTreeMap::new();
    for key in NOTICES {
        let listed = match &report[key] {
            Value::Object(texts) => &texts["edits"],
            listed => listed,
        };
        for notice in listed.as_array().into_iter().flatten() {
            let Some(edit) = notice["edit"].as_u64().map(|edit| edit as usize) else {
                continue;
            };
            let of = commands.partition_point(|(start, _)| *start <= edit);
            let Some(&(start, command)) = of.checked_sub(1).map(|of| &commands[of]) else {
                continue;
            };
            let mut notice = notice.clone();
            notice["edit"] = json!(edit - start);
            let own = &mut told.entry(command).or_insert_with(|| json!({}))[key];
            if report[key].is_object() {
                own["message"] = report[key]["message"].clone();
                match own["edits"].as_array_mut() {
                    Some(edits) => edits.push(notice),
                    None => own["edits"] = json!([notice]),
                }
            } else {
                match own.as_array_mut() {
                    Some(notices) => notices.push(notice),
                    None => *own = json!([notice]),
                }
            }
        }
    }
    told.into_iter().collect()
}

/// Why edits given together were not recorded.
pub struct BatchRefusal {
    /// The place among them of the edit refused, when one of them is the
    /// reason: those before it are taken, and with it they are not.
    pub edit: Option<usize>,
    pub error: anyhow::Error,
}

impl Store {
    /// A batch for edits of the adopted workbook `id`, or of its proposal.
    /// It inspects the document.
    pub fn setting_batch(
        &self,
        id: &str,
        proposal: bool,
        first: &CellSetting,
    ) -> Result<SettingBatch> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.open_for_operations(&dir, first.header().kind, None)?;
        let mut batch = SettingBatch::of(id, proposal, &inspected)?;
        if let CellSetting::Copy(copy) = first
            && batch.sheets.contains_key(&copy.sheet)
        {
            batch.read(&dir, &inspected, &copy.sheet, copy.values)?;
        }
        self.leave(&dir, inspected);
        Ok(batch)
    }

    /// Records the edits of `batch` after one trial write of every pending
    /// change with all of them, and gives what the trial write tells of each
    /// edit it tells something of, by its place in the batch. Where the write
    /// is refused, the first edits it is refused with are searched for, each
    /// try with half as many left, and nothing is recorded.
    pub fn record_batch(&self, batch: &SettingBatch) -> Result<Vec<(usize, Value)>, BatchRefusal> {
        let waiting = &batch.waiting;
        if waiting.is_empty() {
            return Ok(vec![]);
        }
        let mut error = match self.record_waiting(batch, waiting.len(), false) {
            Ok(told) => return Ok(told),
            Err(error) => error,
        };
        // An error that is no refusal is not of the edits.
        if error.downcast_ref::<Rejection>().is_none() {
            return Err(BatchRefusal { edit: None, error });
        }
        // Those up to `taken` are written, those up to `refused` not.
        let (mut taken, mut refused) = (0, waiting.len());
        while refused - taken > 1 {
            let middle = taken + (refused - taken) / 2;
            match self.record_waiting(batch, middle, true) {
                Ok(_) => taken = middle,
                Err(earlier) => (refused, error) = (middle, earlier),
            }
        }
        // The edit refused is told by its place in its own command.
        let before: usize = waiting[..refused - 1]
            .iter()
            .map(|w| w.pasted.edits.len())
            .sum();
        if let Some(Rejection(payload)) = error.downcast_mut::<Rejection>()
            && let Some(edit) = payload["edit"].as_u64()
        {
            payload["edit"] = json!((edit as usize).saturating_sub(before));
        }
        Err(BatchRefusal {
            edit: Some(refused - 1),
            error: waiting[refused - 1].pasted.refusal(error),
        })
    }

    /// Records the first `count` edits of `batch`, or only tries them
    /// (`dry_run`): one inspection and one trial write of the document.
    fn record_waiting(
        &self,
        batch: &SettingBatch,
        count: usize,
        dry_run: bool,
    ) -> Result<Vec<(usize, Value)>> {
        let waiting = &batch.waiting[..count];
        let added = operations(waiting);
        let dir = self.structure_dir(&batch.id, batch.proposal)?;
        let kind = added
            .first()
            .and_then(|operation| operation["kind"].as_str())
            .unwrap_or("copy_cells");
        let inspected = self.open_for_operations(&dir, kind, None)?;
        let mappings_path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&mappings_path)?;
        let mut values = array(&mappings["operations"])?.clone();
        values.extend(added.iter().cloned());
        validate(
            "mappings",
            &json!({"schema_version":"1","operations":values}),
        )
        .and_then(|()| parsed(&values, &inspected.extraction.sheets))
        .map_err(|error| rejection("invalid_operation", format!("{error:#}")))?;
        // The edits of every command as one request, and where those of
        // each start.
        let mut edits: Vec<Value> = vec![];
        let (mut starts, mut commands) = (vec![], vec![]);
        for (index, edit) in waiting.iter().enumerate() {
            if !edit.pasted.edits.is_empty() {
                let operation = edit.operation.as_ref().and_then(|o| o["id"].as_str());
                starts.push((edits.len(), edit.reason.as_str(), operation));
                commands.push((edits.len(), index));
                edits.extend(edit.pasted.edits.iter().cloned());
            }
        }
        if let Some((_, reason, _)) = starts.first() {
            let request = json!({"base":inspected.fingerprint,
                "source_sha256":inspected.meta["source"]["sha256"],"actor":ACTOR,
                "reason":reason,"edits":edits});
            // The content of a large sheet is not held twice.
            drop(inspected);
            let beside = Beside {
                operations: &added,
                commands: &starts,
                copied: true,
                ..Beside::default()
            };
            let report =
                self.edit_values_with(&batch.id, batch.proposal, &request, dry_run, &beside)?;
            return Ok(notices(&report, &commands));
        }
        mappings["operations"] = Value::Array(values);
        let mut planned = Planned::new();
        planned.insert(
            "mappings.yml".to_owned(),
            Some(stored_mappings(&mappings_path, &mappings)?),
        );
        let checked = self.try_operations(&dir, &planned)?;
        if !dry_run {
            self.commit(&dir, &planned, &inspected.fingerprint)?;
            self.written(&batch.id, &dir, checked);
        }
        Ok(vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn copy(range: &str, to: &str, (formats, values): (bool, bool)) -> CellSetting {
        CellSetting::Copy(Box::new(CopyRequest {
            sheet: "S".into(),
            range: range.into(),
            to: to.into(),
            formats,
            values,
            objects: true,
            id: None,
            reason: format!("{range} → {to}"),
            base: None,
            dry_run: false,
        }))
    }

    /// Records `edits` in batches, as a script does, but for those `without`:
    /// what is told of each, or the place of the one a trial write refuses.
    fn together(
        store: &Store,
        edits: &[CellSetting],
        without: &BTreeMap<usize, String>,
    ) -> Result<Vec<String>, (usize, String)> {
        let mut told = vec![];
        let mut batch: Option<SettingBatch> = None;
        let mut given = vec![];
        let record = |batch: &mut Option<SettingBatch>, given: &mut Vec<usize>| {
            let places = std::mem::take(given);
            let Some(batch) = batch.take() else {
                return Ok(());
            };
            store.record_batch(&batch).map(|_| ()).map_err(|refusal| {
                let place = places[refusal.edit.unwrap()];
                (place, code(Err(refusal.error)))
            })
        };
        for (index, edit) in edits.iter().enumerate() {
            if let Some(code) = without.get(&index) {
                told.push(code.clone());
                continue;
            }
            let added = loop {
                let waiting = match &mut batch {
                    Some(batch) => batch,
                    none => none.insert(store.setting_batch(BOOK, false, edit).unwrap()),
                };
                match waiting.add(store, edit, &Unwritten::new()) {
                    Ok(None) => record(&mut batch, &mut given)?,
                    Ok(Some(report)) => break Ok(report),
                    Err(error) => break Err(error),
                }
            };
            if added
                .as_ref()
                .is_ok_and(|report| report["state"] == "written")
            {
                given.push(index);
            }
            told.push(summary(added));
        }
        record(&mut batch, &mut given)?;
        Ok(told)
    }

    /// What a report tells that does not depend on when it is recorded.
    fn summary(report: Result<Value>) -> String {
        match report {
            Ok(report) => ["state", "operation", "values", "written", "range_widened"]
                .map(|key| report[key].to_string())
                .join(" ")
                .replace(" 0 ", " null "),
            Err(error) => code(Err(error)),
        }
    }

    /// Copies recorded together leave the files, and are told as, copies
    /// recorded one at a time: chained ones, those over cells pasted before
    /// and those refused.
    #[test]
    fn copies_recorded_together_leave_what_one_at_a_time_does() {
        let mut state = 11u32;
        let mut pick = |below: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) % below
        };
        let book = book(&format!(
            r#"{}<mergeCells count="1"><mergeCell ref="E2:F2"/></mergeCells>"#,
            cells(&[
                ("A1", "品名"),
                ("B1", "2026/01/02"),
                ("A2", "りんご"),
                ("B2", "2"),
                ("C2", "=B2*10"),
                ("A3", "みかん"),
                ("B3", "3"),
                ("C3", "=$B$3*B2"),
                ("E2", "結合"),
                ("A5", "備考"),
                ("H12", "端"),
            ])
        ));
        let (mut chained, mut refusals) = (0, 0);
        for round in 0..14 {
            let edits: Vec<CellSetting> = (0..7)
                .map(|_| {
                    let (column, row) = (pick(5) + 1, pick(8) + 1);
                    let (last, below) = (column + pick(2), row + pick(2));
                    let name = |column| excel::column_name(column).unwrap();
                    let what = [(true, true), (true, true), (true, false), (false, true)];
                    copy(
                        &format!("{}{row}:{}{below}", name(column), name(last)),
                        &format!("{}{}", name(pick(6) + 1), pick(10) + 1),
                        what[pick(4) as usize],
                    )
                })
                .collect();
            let begun = || {
                let project = Project::workbook(&book);
                if round % 3 == 0 {
                    project
                        .insert_rows("rows", Position::After("r2".into()), 2)
                        .unwrap();
                }
                project
            };
            let apart = begun();
            let one_by_one: Vec<String> = edits
                .iter()
                .map(|edit| {
                    let CellSetting::Copy(edit) = edit else {
                        unreachable!()
                    };
                    summary(apart.store.copy_cells(BOOK, false, edit))
                })
                .collect();
            // Those a trial write refuses are left out in turn, as a script
            // that catches the refusal is run again.
            let batched = begun();
            let mut without = BTreeMap::new();
            let told = loop {
                let mut refused = None;
                let told = batched.store.edits_as_one(BOOK, false, false, |_| {
                    together(&batched.store, &edits, &without).map_err(|(place, code)| {
                        refused = Some((place, code.clone()));
                        anyhow::anyhow!(code)
                    })
                });
                match refused {
                    None => break told.unwrap(),
                    Some((place, code)) => {
                        assert!(without.insert(place, code).is_none());
                    }
                }
            };
            assert_eq!(told, one_by_one, "round {round}");
            let text = |project: &Project| -> BTreeMap<String, String> {
                project
                    .files()
                    .into_iter()
                    .map(|(name, bytes)| (name, String::from_utf8(bytes).unwrap()))
                    .collect()
            };
            assert_eq!(text(&batched), text(&apart), "round {round}");
            chained += told.iter().filter(|told| told.contains("written")).count();
            refusals += without.len();
        }
        assert!(chained > 20 && refusals > 0, "{chained} {refusals}");
    }

    /// A copy over a cell pasted before, or of cells given values that are
    /// not recorded yet, waits for those to be recorded.
    #[test]
    fn an_edit_of_cells_given_values_before_waits_for_them() {
        let project = Project::orders();
        let first = copy("A2:C2", "A7", (true, true));
        let mut batch = project.store.setting_batch(BOOK, false, &first).unwrap();
        let mut add = |edit: &CellSetting, unwritten: &Unwritten| {
            batch.add(&project.store, edit, unwritten).unwrap()
        };
        let none = Unwritten::new();
        assert!(add(&first, &none).is_some());
        // What the first copy left is copied on without waiting.
        let next = add(&copy("A7:C7", "A8", (true, true)), &none).unwrap();
        assert_eq!(next["written"]["edits"][2]["after"], "=B8*10");
        assert!(add(&copy("A3", "A7", (true, true)), &none).is_none());
        let unwritten = Unwritten::from([(("S".to_owned(), (3, 2)), 0)]);
        assert!(add(&copy("B3", "E3", (true, true)), &unwritten).is_none());
        assert!(add(&copy("A3", "E4", (true, true)), &unwritten).is_some());
        assert!(add(&copy("B3", "E5", (true, false)), &unwritten).is_some());
        let table = |range: &str| {
            CellSetting::Object(Box::new(ObjectRequest {
                sheet: "S".into(),
                range: range.into(),
                kind: "make_table".into(),
                settings: json!({}),
                id: None,
                reason: "test".into(),
                base: None,
                dry_run: false,
            }))
        };
        assert!(add(&table("A1:C3"), &unwritten).is_none());
        assert!(add(&table("A1:C3"), &none).is_some());
    }

    /// What the trial write tells of an edit is told of the command that
    /// gave it, counted from the first edit of that command.
    #[test]
    fn notices_go_to_the_command_of_their_edit() {
        let report = json!({
            "layout_warnings":[{"edit":1,"code":"a"},{"edit":4,"code":"b"},{"edit":5,"code":"c"}],
            "formula_texts":{"message":"m","edits":[{"edit":3}]},
        });
        assert_eq!(
            notices(&report, &[(0, 0), (3, 2)]),
            [
                (0, json!({"layout_warnings":[{"edit":1,"code":"a"}]})),
                (
                    2,
                    json!({"layout_warnings":[{"edit":1,"code":"b"},{"edit":2,"code":"c"}],
                        "formula_texts":{"message":"m","edits":[{"edit":0}]}})
                ),
            ]
        );
    }

    /// Lines recorded together with the merge before them go around the whole
    /// of it, as lines recorded one at a time do.
    #[test]
    fn lines_see_the_merges_waiting_before_them() {
        let format = |range: &str, borders: &[&str], merge| {
            CellSetting::Format(Box::new(FormatRequest {
                sheet: "S".into(),
                range: range.into(),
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
                borders: borders
                    .iter()
                    .map(|b| option_values::border(b).unwrap())
                    .collect(),
                row_height: None,
                column_width: None,
                merge,
                id: None,
                reason: "test".into(),
                base: None,
                dry_run: false,
            }))
        };
        let edits = [
            format("E2:G2", &[], Some(true)),
            format("F2", &["all:thin"], None),
            format("E2:G2", &[], Some(false)),
            format("F2", &["all:thick"], None),
        ];
        let project = Project::orders();
        let told = together(&project.store, &edits, &BTreeMap::new()).unwrap();
        let widened = told
            .iter()
            .map(|told| told.contains("\"formatted\":\"E2:G2\""));
        assert_eq!(widened.collect::<Vec<_>>(), [false, true, false, false]);
        let ranges: Vec<Value> = project
            .store
            .operations(BOOK, false)
            .unwrap()
            .iter()
            .map(|operation| operation["range"].clone())
            .collect();
        assert_eq!(ranges, ["E2:G2", "E2:G2", "E2:G2", "F2"]);
    }
}
