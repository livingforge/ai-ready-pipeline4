//! A range of Excel cells copied to another place of its sheet, as Excel
//! pastes it: the values and formulas, those relative references move by the
//! distance pasted, as value edits, and the formats and merges as a
//! `copy_cells` operation written on export, recorded together.
use super::format_edit::{SheetOperation, given_id, recorded_again, unchanged_content};
use super::sheet_edit::{base_changed, rejection};
use super::value_edit::Beside;
use super::*;

pub struct CopyRequest {
    pub sheet: String,
    /// The cells copied, as the operations recorded before leave them.
    pub range: String,
    /// The top left cell of the place pasted to, as the operations recorded
    /// before leave it, or the range of the place, of the size of `range`.
    pub to: String,
    /// Copy the formats and merges.
    pub formats: bool,
    /// Copy the values and formulas.
    pub values: bool,
    /// With the formats, copy the links, notes and validations too.
    pub objects: bool,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
}

/// A cell and the cell it is pasted to, each its column and row.
pub(super) type Pasted = ((u32, u32), (u32, u32));

/// The keys a page names the cell at final (`column`, `row`) of `sheet` by,
/// with its original address when it is a cell of the original. A cell
/// shifted within a band is on the row or column it is moved to, whose key
/// the page names it by.
pub(super) fn keys_at(
    sheet: &str,
    (column, row): (u32, u32),
    operations: &[excel::StructuralOperation],
) -> Result<(String, String, Option<String>)> {
    let original = match excel::origin_of(sheet, (column, row), operations)? {
        excel::Origin::Original(address) => Some(address),
        excel::Origin::Inserted { .. } => None,
    };
    Ok((
        excel::axis_key(row, operations, true)?,
        excel::axis_key(column, operations, false)?,
        original,
    ))
}

/// The first and last columns and rows of the range `text`.
pub(super) fn bounds(text: &str) -> Result<Bounds> {
    let (start, end) = text.split_once(':').unwrap_or((text, text));
    let (a, b) = (excel::coordinate(start), excel::coordinate(end));
    let (Ok((c0, r0)), Ok((c1, r1))) = (a, b) else {
        return Err(rejection(
            "invalid_range",
            format!("{text} is no range of cells, such as B5:F8"),
        ));
    };
    Ok(((c0.min(c1), c0.max(c1)), (r0.min(r1), r0.max(r1))))
}

/// The first and last columns of a range, and its first and last rows.
pub(super) type Bounds = ((u32, u32), (u32, u32));

/// Where the copies of a sheet go: its merges as the operations recorded
/// leave them, read once for every copy.
pub(super) struct CopyPlaces(excel::WrittenMerges);

/// The cells a copy takes and the place it puts them.
pub(super) struct CopyPlace {
    /// The cells copied, and their top left cell where they are pasted.
    pub(super) cells: Bounds,
    pub(super) to_cell: (u32, u32),
    /// The two as the operation records them.
    pub(super) range: String,
    pub(super) to: String,
    /// What is told of a range widened to whole merges.
    pub(super) widened: Option<Value>,
}

impl CopyPlace {
    /// Each cell copied with the cell it is pasted to.
    pub(super) fn pairs(&self) -> Vec<Pasted> {
        let ((left, right), (top, bottom)) = self.cells;
        let (column, row) = self.to_cell;
        (0..=bottom - top)
            .flat_map(|down| {
                (0..=right - left)
                    .map(move |across| ((left + across, top + down), (column + across, row + down)))
            })
            .collect()
    }
}

/// The worksheet `sheet` in the workbook of `inspected`.
fn sheet_index(inspected: &Inspection, sheet: &str) -> Result<usize> {
    let sheets = &inspected.extraction.sheets;
    sheets
        .iter()
        .position(|candidate| candidate["name"] == sheet)
        .ok_or_else(|| sheet_not_found(sheet, sheets, &inspected.mappings["operations"]))
}

impl CopyPlaces {
    pub(super) fn new(inspected: &Inspection, sheet: &str) -> Result<Self> {
        let extraction = &inspected.extraction;
        let index = sheet_index(inspected, sheet)?;
        let recorded = array(&inspected.mappings["operations"])?;
        let operations = excel::parse_operations(recorded, &extraction.sheets)?;
        let merging = excel::parse_merge_operations(recorded, &extraction.sheets)?;
        Ok(Self(excel::WrittenMerges::new(
            &extraction.sheets[index].fields,
            &operations,
            &merging,
            true,
        )?))
    }

    /// Takes in the merges of `operation`, recorded after all the others.
    pub(super) fn record(
        &mut self,
        operation: &Value,
        sheets: &[impl crate::extraction::Fields],
    ) -> Result<()> {
        for format in excel::parse_merge_operations(std::slice::from_ref(operation), sheets)? {
            self.0.apply(&format, &[])?;
        }
        Ok(())
    }

    /// The merge the cells of `text` are all in without its top left cell, or
    /// with `first` the merge hiding the first of them: what such cells carry
    /// is not of the cell the merge shows. None of what is no range.
    pub(super) fn hiding(&self, text: &str, first: bool) -> Option<Bounds> {
        let (columns, rows) = bounds(text).ok()?;
        let corner = (columns.0, rows.0);
        self.0.hiding(corner)?;
        let merge = self.0.widened((corner.0, corner.0), (corner.1, corner.1));
        let within = columns.1 <= merge.0.1 && rows.1 <= merge.1.1;
        (first || within).then_some(merge)
    }

    /// The range `text` with the whole of every merge it takes part of; none
    /// for one that takes part of none.
    pub(super) fn widened(&self, text: &str) -> Result<Option<String>> {
        let given = bounds(text)?;
        let (columns, rows) = self.0.widened(given.0, given.1);
        if given == (columns, rows) {
            return Ok(None);
        }
        Ok(Some(format!(
            "{}{}:{}{}",
            excel::column_name(columns.0)?,
            rows.0,
            excel::column_name(columns.1)?,
            rows.1
        )))
    }

    /// Where `edit` copies from and to. A range taking part of a merge takes
    /// the whole merge, as Excel selects a merged cell whole: agents gave
    /// the first cell of a merged margin mark.
    pub(super) fn place(&self, edit: &CopyRequest) -> Result<CopyPlace> {
        let invalid = |message: String| rejection("invalid_range", message);
        let given = bounds(&edit.range)?;
        let (columns, rows) = self.0.widened(given.0, given.1);
        let range = format!(
            "{}{}:{}{}",
            excel::column_name(columns.0)?,
            rows.0,
            excel::column_name(columns.1)?,
            rows.1
        );
        let widened = (given != (columns, rows)).then(|| {
            json!({"given":edit.range,"copied":range,
                "detail":format!("{} takes part of a merged range, so the whole merge is copied, as Excel selects a merged cell whole", edit.range)})
        });
        let range = if widened.is_some() {
            range
        } else {
            edit.range.clone()
        };
        // A range given as the place is taken as Excel takes a selection of
        // the copied cells' size: from its top left cell.
        let to_cell = if edit.to.contains(':') {
            let (to_columns, to_rows) = bounds(&edit.to)?;
            let first = format!("{}{}", excel::column_name(to_columns.0)?, to_rows.0);
            if (to_columns.1 - to_columns.0, to_rows.1 - to_rows.0)
                != (columns.1 - columns.0, rows.1 - rows.0)
            {
                return Err(invalid(format!(
                    "--to {} is not of the size of the copied cells {range}: give the top left cell the copy goes to, --to {first}",
                    edit.to
                )));
            }
            (to_columns.0, to_rows.0)
        } else {
            excel::coordinate(&edit.to)
                .map_err(|_| invalid(format!("--to {} is no cell, such as B20", edit.to)))?
        };
        Ok(CopyPlace {
            cells: (columns, rows),
            to_cell,
            range,
            // The place is recorded as its top left cell.
            to: format!("{}{}", excel::column_name(to_cell.0)?, to_cell.1),
            widened,
        })
    }
}

/// What a cell holds, and how a value edit names it.
#[derive(Clone)]
struct Held {
    formula: Value,
    value: Value,
    target: Value,
    /// For a formula given to a cell the original leaves empty, the
    /// operation it is written after.
    given: Option<Option<String>>,
    /// Whether the cell holds this once the edit is recorded: a text that
    /// reads as a date may be written as the date's number.
    settled: bool,
}

/// What the copies waiting left in a cell.
pub enum Left<'a> {
    /// None of them pasted over it.
    Nothing,
    Holds(&'a Value),
    /// It is known once they are recorded.
    Unsettled,
}

/// The cells of a sheet as values are copied between them: what each holds,
/// read once for every copy, and what the copies before left in those they
/// pasted over.
pub(super) struct CopiedCells {
    sheet: String,
    page: String,
    /// The row, column and cell operations of the workbook, and those of the
    /// sheet.
    all_operations: Vec<excel::StructuralOperation>,
    operations: Vec<excel::StructuralOperation>,
    /// The content's values and formulas of the sheet, by place.
    values: HashMap<(String, String, String), Value>,
    /// The sheet's rows and columns, which name its cells.
    layout: LayoutSheet,
    lines: identity::KeyLines,
    places: BTreeMap<String, (String, String, Option<String>)>,
    /// The cells the original gives a value.
    original: foldhash::HashSet<String>,
    /// The cells one formula fills.
    filled: excel::FilledRanges,
    pasted: HashMap<(u32, u32), Held>,
}

/// The value edits that paste cells, each with the address the sheet shows
/// its cell at: an edit names a cell as the original or its operation does.
#[derive(Default)]
pub(super) struct PastedEdits {
    pub(super) edits: Vec<Value>,
    shown: Vec<String>,
}

impl PastedEdits {
    /// Leaves out the edits `left` is true of.
    fn leave(&mut self, left: impl Fn(&Value) -> bool) {
        let mut shown = std::mem::take(&mut self.shown).into_iter();
        self.edits.retain(|edit| {
            let address = shown.next().unwrap_or_default();
            let keep = !left(edit);
            if keep {
                self.shown.push(address);
            }
            keep
        });
    }

    /// The refusal of these edits, its cell named by the address shown.
    pub(super) fn refusal(&self, mut error: anyhow::Error) -> anyhow::Error {
        if let Some(Rejection(refusal)) = error.downcast_mut::<Rejection>()
            && let Some(at) = refusal["edit"].as_u64()
            && let Some((edit, address)) = self.edits.iter().zip(&self.shown).nth(at as usize)
            && refusal["target"].is_object()
        {
            refusal["target"] = json!({"sheet":edit["sheet"],"cell":address});
            // It speaks of an edit's after, which a copy has none of.
            if refusal["code"] == "value_type_mismatch"
                && let Some(expected) = refusal["message"]
                    .as_str()
                    .and_then(|message| message.strip_prefix("after must be "))
                    .and_then(|expected| expected.split([',', ';']).next())
            {
                refusal["message"] = json!(format!(
                    "the copy writes {} into {}!{address}, which takes {expected} as the original holds it; leave the cell out of the range and the target, copy only the formats there (--formats-only), or copy it in Excel",
                    edit["after"],
                    edit["sheet"].as_str().unwrap_or_default(),
                ));
            }
        }
        error
    }

    /// Names the cells of `written`, what a reply lists of these edits, by
    /// the addresses the sheet shows them at, as the reply of values does.
    pub(super) fn name_shown(&self, written: &mut Value) {
        let Some(listed) = written["edits"].as_array_mut() else {
            return;
        };
        // They are listed in the order given.
        let mut edits = self.edits.iter().zip(&self.shown);
        for item in listed {
            let of = |edit: &Value| {
                ["cell", "element"]
                    .iter()
                    .all(|key| edit.get(*key) == item["target"].get(*key))
            };
            if let Some((edit, address)) = edits.find(|(edit, _)| of(edit)) {
                item["target"] = json!({"sheet":edit["sheet"],"cell":address});
            }
        }
    }
}

impl CopiedCells {
    /// Reads the sheet `sheet` of the document in `dir`: every cell of it.
    pub(super) fn new(dir: &Path, inspected: &Inspection, sheet: &str) -> Result<Self> {
        let extraction = &inspected.extraction;
        let index = sheet_index(inspected, sheet)?;
        let page = identity::page_id(&extraction.sheets[index].fields, index);
        let recorded = array(&inspected.mappings["operations"])?;
        let all_operations = excel::parse_operations(recorded, &extraction.sheets)?;
        let mut values = HashMap::default();
        for (entry_index, entry) in inspected.entries().enumerate() {
            if entry.page()? != page {
                continue;
            }
            if let (Some(position), Some(field)) =
                (entry.position()?, inspected.content.get(entry_index))
            {
                values.insert(
                    (
                        entry.block()?.to_owned(),
                        position.row.to_owned(),
                        position.column.to_owned(),
                    ),
                    field.value.clone(),
                );
            }
        }
        let layout = identity::load(dir, extraction, &Planned::new())?;
        Ok(Self {
            filled: excel::FilledRanges::new(&extraction.sheets[index].fields, &all_operations)?,
            sheet: sheet.to_owned(),
            operations: all_operations
                .iter()
                .filter(|operation| operation.sheet == sheet)
                .cloned()
                .collect(),
            all_operations,
            values,
            lines: identity::KeyLines::new(layout.sheet(&page)?),
            layout: layout.sheet(&page)?.clone(),
            places: identity::formula_places(&layout)?
                .remove(&page)
                .unwrap_or_default(),
            original: extraction.sheets[index]
                .cells
                .iter()
                .filter(|cell| !cell.value().is_null())
                .map(|cell| cell.address().to_owned())
                .collect(),
            page,
            pasted: HashMap::default(),
        })
    }

    /// What the cell at `place` holds.
    fn held(&self, place: (u32, u32)) -> Result<Held> {
        if let Some(held) = self.pasted.get(&place) {
            return Ok(held.clone());
        }
        let (row_key, column_key, original) = keys_at(&self.sheet, place, &self.operations)?;
        let key = identity::formula_name(&self.page, &row_key, &column_key);
        // A cell is named by its original address, else by element.
        let target = match original {
            Some(address) => json!({"cell":address}),
            None => json!({"element":self.lines.cell(&self.layout, &row_key, &column_key)}),
        };
        let given = self
            .places
            .get(&key)
            .map(|(_, _, written_after)| written_after.clone());
        let of = |block: &str, row: String, column: String| {
            self.values
                .get(&(block.to_owned(), row, column))
                .cloned()
                .unwrap_or(Value::Null)
        };
        Ok(Held {
            formula: of("formulas", key, "formula".to_owned()),
            value: of("table-1", row_key, column_key),
            target,
            given,
            settled: true,
        })
    }

    /// Whether the copies before are to be recorded before `pairs` are
    /// pasted: one of them pasted over a cell these paste over too, which is
    /// then checked against what that cell holds, or left in a cell these
    /// take what only the cell recorded tells.
    pub(super) fn waits(&self, pairs: &[Pasted]) -> bool {
        !self.pasted.is_empty()
            && pairs.iter().any(|(source, target)| {
                self.pasted.contains_key(target)
                    || self.pasted.get(source).is_some_and(|held| !held.settled)
            })
    }

    /// What a copy before left in the cell at `place`, as a reading shows
    /// it: its formula, or else its value.
    pub(super) fn left_at(&self, place: (u32, u32)) -> Left<'_> {
        match self.pasted.get(&place) {
            None => Left::Nothing,
            Some(held) if !held.settled => Left::Unsettled,
            Some(held) if held.formula.is_null() => Left::Holds(&held.value),
            Some(held) => Left::Holds(&held.formula),
        }
    }

    /// The value edits that paste each cell of `pairs` (a cell and the cell
    /// it is pasted to, both as the operations recorded leave them), as
    /// Excel pastes a cell: its value, or its formula with its relative
    /// references moved by the distance pasted, written as the cells stand
    /// after the last row, column or cell operation. A cell pasted over what
    /// it would replace wrongly is refused, and so is one a formula fills
    /// with others, whose copy would be no such formula. The copies after
    /// take the cells as these edits leave them.
    pub(super) fn paste(&mut self, pairs: &[Pasted]) -> Result<PastedEdits> {
        // Formulas pasted are written as the cells stand after the last row,
        // column or cell operation.
        let frame = self
            .all_operations
            .last()
            .map(|operation| operation.id.clone());
        // Where the operations a formula moves with start.
        let moving_from = |written_after: &Option<String>| -> usize {
            written_after
                .as_deref()
                .and_then(|frame| self.all_operations.iter().position(|o| o.id == frame))
                .map_or(0, |at| at + 1)
        };
        let mut pasted = PastedEdits::default();
        let mut left = vec![];
        for &(source, target) in pairs {
            if let Some((kind, range)) = self.filled.at(source) {
                return Err(rejection(
                    "not_editable",
                    format!(
                        "{}{} is filled by {kind} over {range}, whose copy would hold its results as plain values and formulas; copy it in Excel, copy cells outside {range}, or copy the formats alone (--formats-only)",
                        excel::column_name(source.0)?,
                        source.1
                    ),
                ));
            }
            let (down, right) = (
                i64::from(target.1) - i64::from(source.1),
                i64::from(target.0) - i64::from(source.0),
            );
            let from = self.held(source)?;
            let present = self.held(target)?;
            let place_name = format!("{}{}", excel::column_name(target.0)?, target.1);
            // The formula is given to a cell the original leaves empty.
            let mut new_formula = false;
            let (before, after) = match (from.formula.as_str(), present.formula.is_null()) {
                (Some(text), empty) => {
                    // The formula as the cells stand now, moved by the
                    // distance pasted.
                    let now = excel::rewrite_formula(
                        text.trim_start_matches('='),
                        &self.sheet,
                        &self.all_operations[moving_from(&from.given.flatten())..],
                    )?;
                    let moved = excel::shift_relative(&now, down, right)?;
                    if present.given.is_none() && !empty && frame.is_some() {
                        return Err(rejection(
                            "not_editable",
                            format!(
                                "{place_name} holds a formula of the original, written as the original's places give it, which a formula pasted after rows, columns or cells are inserted or deleted cannot replace; edit it in Excel"
                            ),
                        ));
                    }
                    new_formula = empty || present.given.is_some();
                    if new_formula && !present.value.is_null() {
                        // A cell the original gives a value takes no
                        // formula, cleared or not.
                        let of_original = present.target["cell"]
                            .as_str()
                            .is_some_and(|address| self.original.contains(address));
                        let way = if of_original {
                            "the original gives it, so edit it in Excel"
                        } else {
                            "clear it with documents values first"
                        };
                        return Err(rejection(
                            "not_editable",
                            format!(
                                "{place_name} holds a value, which a copied formula would replace; {way}"
                            ),
                        ));
                    }
                    (&present.formula, json!(format!("={moved}")))
                }
                (None, false) => {
                    return Err(rejection(
                        "not_editable",
                        format!(
                            "{place_name} holds a formula, which a copied value would replace; edit it in Excel"
                        ),
                    ));
                }
                (None, true) => (&present.value, from.value),
            };
            if *before == after {
                continue;
            }
            let mut edit = json!({"sheet":self.sheet,"before":before,"after":after});
            for (key, value) in present.target.as_object().into_iter().flatten() {
                edit[key] = value.clone();
            }
            if new_formula {
                edit["formula"] = json!(true);
                if let Some(frame) = &frame {
                    edit["written_after"] = json!(frame);
                }
            }
            pasted.edits.push(edit);
            pasted.shown.push(place_name);
            left.push((
                target,
                if from.formula.is_null() {
                    Held {
                        settled: after.as_str().is_none_or(|text| {
                            super::sheet_edit::date_serial(text, false).is_none()
                        }),
                        value: after,
                        ..present
                    }
                } else {
                    Held {
                        formula: after,
                        given: if new_formula {
                            Some(frame.clone())
                        } else {
                            present.given
                        },
                        ..present
                    }
                },
            ));
        }
        self.pasted.extend(left);
        Ok(pasted)
    }
}

impl CopyRequest {
    pub(super) fn header(&self) -> SheetOperation<'_> {
        SheetOperation {
            sheet: &self.sheet,
            kind: "copy_cells",
            prefix: "copy",
            id: self.id.as_deref(),
            reason: &self.reason,
            base: self.base.as_deref(),
            dry_run: self.dry_run,
        }
    }

    /// Tells in the `operation` recorded that it copies formats alone.
    pub(super) fn mark(&self, operation: &mut Value) {
        if self.formats && !self.objects {
            operation["formats_only"] = json!(true);
        }
    }

    /// Refuses a request that copies nothing.
    pub(super) fn copies(&self) -> Result<()> {
        if !self.formats && !self.values {
            return Err(rejection(
                "invalid_arguments",
                "copy the values, the formats or both",
            ));
        }
        Ok(())
    }
}

/// Who a copy's value edits are recorded as made by.
pub(super) const ACTOR: &str = "documents cells copy";

impl Store {
    /// Copies a range of cells of an adopted workbook, or of the proposal of
    /// `id`, to another place of its sheet: its values and formulas as value
    /// edits, its formats and merges as a `copy_cells` operation, checked
    /// and written together.
    pub fn copy_cells(&self, id: &str, proposal: bool, edit: &CopyRequest) -> Result<Value> {
        self.copy_cells_but(id, proposal, edit, |_| false)
    }

    /// [`Store::copy_cells`] without the value edits `left` is true of.
    pub(super) fn copy_cells_but(
        &self,
        id: &str,
        proposal: bool,
        edit: &CopyRequest,
        left: impl Fn(&Value) -> bool,
    ) -> Result<Value> {
        edit.copies()?;
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false).map_err(fails_check)?;
        if let Some(base) = &edit.base
            && *base != inspected.fingerprint
        {
            return Err(base_changed(&inspected));
        }
        if !identity::is_excel(&inspected.extraction) {
            return Err(rejection(
                "unsupported_format",
                "cells are copied in Excel workbooks only",
            ));
        }
        let place = CopyPlaces::new(&inspected, &edit.sheet)?.place(edit)?;
        if crate::data::blank(&edit.reason) {
            return Err(rejection("invalid_reason", "--reason must not be empty"));
        }
        let recorded = array(&inspected.mappings["operations"])?;
        let op_id = match &edit.id {
            Some(op) => given_id(op)?,
            None => next_operation_id(recorded, "copy"),
        };
        let mut operation = edit.header().operation(&op_id);
        operation["range"] = json!(place.range);
        operation["to"] = json!(place.to);
        edit.mark(&mut operation);
        if let Some(existing) = recorded.iter().find(|o| o["id"] == op_id.as_str()) {
            let mut report = recorded_again(existing, &operation)?;
            report["content"] = json!(inspected.fingerprint);
            return Ok(report);
        }
        let mut pasted = PastedEdits::default();
        if edit.values {
            pasted = CopiedCells::new(&dir, &inspected, &edit.sheet)?.paste(&place.pairs())?;
            pasted.leave(left);
        }
        if pasted.edits.is_empty() {
            if !edit.formats {
                return Ok(
                    json!({"state":"unchanged","operation":operation,"content":inspected.fingerprint}),
                );
            }
            let mut header = edit.header();
            header.id = Some(&op_id);
            let mut report = self.record_sheet_operation(
                id,
                proposal,
                &header,
                |_, operation| {
                    operation["range"] = json!(place.range);
                    operation["to"] = json!(place.to);
                    edit.mark(operation);
                    Ok(())
                },
                |values, inspected| {
                    excel::parse_format_operations(values, &inspected.extraction.sheets).map(|_| ())
                },
                unchanged_content,
            )?;
            report["values"] = json!(0);
            if let Some(widened) = place.widened {
                report["range_widened"] = widened;
            }
            return Ok(report);
        }
        let request = json!({"base":inspected.fingerprint,
            "source_sha256":inspected.meta["source"]["sha256"],"actor":ACTOR,
            "reason":edit.reason,"edits":pasted.edits});
        let added: &[Value] = if edit.formats {
            std::slice::from_ref(&operation)
        } else {
            &[]
        };
        let beside = Beside {
            operations: added,
            // The values go with the operation when it is taken back.
            operation: edit.formats.then_some(op_id.as_str()),
            copied: true,
            ..Beside::default()
        };
        let mut report = self
            .edit_values_with(id, proposal, &request, edit.dry_run, &beside)
            .map_err(|error| pasted.refusal(error))?;
        if edit.formats {
            report["operation"] = operation;
        }
        report["values"] = json!(pasted.edits.len());
        if let Some(written) = report.get_mut("written") {
            pasted.name_shown(written);
        }
        if let Some(widened) = place.widened {
            report["range_widened"] = widened;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::super::sheet_edit::{Axis, EditKind, Position};
    use super::super::test_project::*;
    use super::*;

    fn copy(range: &str, to: &str) -> CopyRequest {
        CopyRequest {
            sheet: "S".into(),
            range: range.into(),
            to: to.into(),
            formats: true,
            values: true,
            objects: true,
            id: Some("c".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
        }
    }

    #[test]
    fn cells_are_keyed_by_the_original_or_the_operation_that_added_them() {
        let inserted = |kind, at| excel::StructuralOperation {
            sheet: "S".into(),
            id: "new".into(),
            kind,
            at,
            count: 2,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        let key = |place, operations: &[_]| keys_at("S", place, operations).unwrap();
        let rows = [inserted(excel::OperationKind::InsertRows, 3)];
        let original = |row: &str, column: &str, address: &str| {
            (row.to_owned(), column.to_owned(), Some(address.to_owned()))
        };
        assert_eq!(key((2, 2), &rows), original("r2", "B", "B2"));
        assert_eq!(key((2, 4), &rows), ("new-2".into(), "B".into(), None));
        assert_eq!(key((2, 5), &rows), original("r3", "B", "B3"));
        let columns = [inserted(excel::OperationKind::InsertColumns, 1)];
        assert_eq!(key((1, 4), &columns), ("r4".into(), "new-1".into(), None));
        assert_eq!(key((3, 4), &columns), original("r4", "A", "A4"));
    }

    /// Cells inserted within a band move those below them: what is copied is
    /// what is shown at the range, and what it is pasted over too.
    #[test]
    fn cells_shifted_before_are_copied_from_where_they_are_shown() {
        let project = Project::orders();
        let shift = CellRequest {
            sheet: "S".into(),
            range: "A2:C2".into(),
            insertion: true,
            shift: "down".into(),
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        };
        project.store.shift_cells(BOOK, false, &shift).unwrap();
        project
            .store
            .copy_cells(BOOK, false, &copy("A3:B3", "A2"))
            .unwrap();
        let mut again = copy("A4:C4", "A5");
        again.id = Some("again".into());
        project.store.copy_cells(BOOK, false, &again).unwrap();
        assert_eq!(
            project.shown("S")[3..],
            [
                "A2=りんご",
                "B2=2",
                "A3=りんご",
                "B3=2",
                "C3==B3*10",
                "A4=みかん",
                "B4=3",
                "C4==B4*10",
                "A5=みかん",
                "B5=3",
                "C5==B5*10",
                "A6=備考"
            ]
        );
        assert_eq!(project.read("S"), project.shown("S"));
    }

    /// Columns are not moved apart that a pending copy is of, or that a
    /// pending formula reads: the refusal names it.
    #[test]
    fn a_column_move_parting_what_a_copy_took_is_refused_by_its_name() {
        let text = cells(&[("A1", "1"), ("B1", "2"), ("C1", "3"), ("D1", "4")]);
        let move_a_after = |project: &Project, column: &str| {
            let moved = EditKind::Move {
                from: "A".into(),
                count: 1,
                position: Position::After(column.into()),
            };
            let edit = sheet_edit("moved", Axis::Columns, moved);
            project.store.edit_sheet(BOOK, false, &edit)
        };
        let project = Project::workbook(&book(&text));
        project
            .store
            .copy_cells(BOOK, false, &copy("A1:B1", "A5"))
            .unwrap();
        let before = project.files();
        let refusal = refused(move_a_after(&project, "C"));
        assert_eq!(refusal["code"], "structural_edit_unsupported");
        let message = refusal["message"].as_str().unwrap();
        assert!(
            message.contains("the cells A1:B1 of the pending operation c;"),
            "{message}"
        );
        assert!(project.files() == before);
        let project = Project::workbook(&book(&text));
        project
            .values(json!([{"sheet":"S","cell":"E1","before":null,"after":"=SUM(A1:B1)","formula":true}]))
            .unwrap();
        let refusal = refused(move_a_after(&project, "C"));
        assert_eq!(refusal["code"], "structural_edit_unsupported");
        let message = refusal["message"].as_str().unwrap();
        assert!(message.contains("the new formula of S!E1"), "{message}");
        // A copy of one column goes with it.
        let project = Project::workbook(&book(&text));
        project
            .store
            .copy_cells(BOOK, false, &copy("A1", "A5"))
            .unwrap();
        move_a_after(&project, "C").unwrap();
    }

    #[test]
    fn values_and_formulas_are_pasted_with_relative_references_moved() {
        let project = Project::orders();
        let report = project
            .store
            .copy_cells(BOOK, false, &copy("A3:C3", "A4"))
            .unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(report["values"], 3);
        assert_eq!(report["operation"]["to"], "A4");
        assert_eq!(
            project.shown("S")[6..],
            [
                "A3=みかん",
                "B3=3",
                "C3==B3*10",
                "A4=みかん",
                "B4=3",
                "C4==B4*10",
                "A5=備考"
            ]
        );
    }

    #[test]
    fn formats_alone_leave_the_values_and_values_alone_record_no_operation() {
        let project = Project::orders();
        let shown = project.shown("S");
        let mut edit = copy("A2:B2", "A4");
        edit.values = false;
        let report = project.store.copy_cells(BOOK, false, &edit).unwrap();
        assert_eq!(report["values"], 0);
        assert_eq!(project.shown("S"), shown);
        assert_eq!(project.operation_ids(), ["c"]);
        let mut edit = copy("A2", "A4");
        (edit.formats, edit.id) = (false, None);
        project.store.copy_cells(BOOK, false, &edit).unwrap();
        assert_eq!(project.operation_ids(), ["c"]);
        assert!(project.shown("S").contains(&"A4=りんご".to_owned()));
        // The same values again are there already.
        let again = project.store.copy_cells(BOOK, false, &edit).unwrap();
        assert_eq!(again["state"], "unchanged");
    }

    #[test]
    fn a_range_cutting_a_merge_takes_the_whole_merge() {
        let content = format!(
            r#"{}<mergeCells count="2"><mergeCell ref="A1:B2"/><mergeCell ref="B3:C3"/></mergeCells>"#,
            cells(&[("A1", "見出し"), ("A3", "左"), ("B3", "右"), ("H9", "終")])
        );
        let project = Project::workbook(&book(&content));
        let report = project
            .store
            .copy_cells(BOOK, false, &copy("A2:A3", "E1"))
            .unwrap();
        // A1:B2 first, which then reaches the column of B3:C3.
        assert_eq!(report["range_widened"]["given"], "A2:A3");
        assert_eq!(report["range_widened"]["copied"], "A1:C3");
        assert_eq!(report["operation"]["range"], "A1:C3");
    }

    #[test]
    fn a_formula_and_a_value_do_not_replace_each_other() {
        let project = Project::orders();
        let before = project.files();
        let edit = copy("B2", "C3");
        let refusal = refused(project.store.copy_cells(BOOK, false, &edit));
        assert_eq!(refusal["code"], "not_editable");
        let message = refusal["message"].as_str().unwrap();
        assert!(message.contains("C3 holds a formula"), "{message}");
        let edit = copy("C2", "B3");
        let refusal = refused(project.store.copy_cells(BOOK, false, &edit));
        assert_eq!(refusal["code"], "not_editable");
        let message = refusal["message"].as_str().unwrap();
        assert!(message.contains("B3 holds a value"), "{message}");
        assert!(message.contains("edit it in Excel"), "{message}");
        // A text does not go onto a number either, and is told of as a copy.
        let refusal = refused(project.store.copy_cells(BOOK, false, &copy("A2", "B3")));
        assert_eq!(refusal["code"], "value_type_mismatch");
        let message = refusal["message"].as_str().unwrap();
        assert!(
            message.contains("writes \"りんご\" into S!B3, which takes a number"),
            "{message}"
        );
        assert!(message.contains("--formats-only"), "{message}");
        assert!(project.files() == before);
        // A value given to a cell the original leaves empty is cleared, and
        // the formula then taken.
        let set = |before: Value, after: Value| {
            let edit = json!([{"sheet":"S","cell":"C4","before":before,"after":after}]);
            project.values(edit).unwrap();
        };
        set(Value::Null, json!("仮"));
        let edit = copy("C2", "C4");
        let refusal = refused(project.store.copy_cells(BOOK, false, &edit));
        let message = refusal["message"].as_str().unwrap();
        assert!(
            message.contains("clear it with documents values"),
            "{message}"
        );
        set(json!("仮"), Value::Null);
        project.store.copy_cells(BOOK, false, &edit).unwrap();
        assert!(project.shown("S").contains(&"C4==B4*10".to_owned()));
    }

    #[test]
    fn a_copy_under_a_recorded_id_is_the_same_one_or_refused() {
        let project = Project::orders();
        let paste = |range| project.store.copy_cells(BOOK, false, &copy(range, "A4"));
        paste("A2").unwrap();
        assert_eq!(paste("A2").unwrap()["state"], "unchanged");
        let refusal = refused(paste("A3"));
        assert_eq!(refusal["code"], "operation_id_conflict");
        assert_eq!(refusal["recorded"]["range"], "A2");
    }

    #[test]
    fn copies_that_name_no_place_are_refused() {
        let project = Project::orders();
        let before = project.files();
        type Change = fn(&mut CopyRequest);
        let cases: [(&str, Change); 8] = [
            ("invalid_arguments", |c| {
                (c.formats, c.values) = (false, false);
            }),
            ("sheet_not_found", |c| c.sheet = "無い".into()),
            ("base_changed", |c| c.base = Some("0".repeat(64))),
            ("invalid_range", |c| c.range = "表".into()),
            ("invalid_range", |c| c.to = "下".into()),
            // The place named is of another size than the cells copied.
            ("invalid_range", |c| c.to = "A7:B9".into()),
            ("invalid_reason", |c| c.reason = "\t".into()),
            ("invalid_operation_id", |c| c.id = Some("a/b".into())),
        ];
        for (number, (expected, change)) in cases.into_iter().enumerate() {
            let mut edit = copy("A2:B2", "A4");
            change(&mut edit);
            let got = code(project.store.copy_cells(BOOK, false, &edit));
            assert_eq!(got, expected, "case {number}");
        }
        assert!(project.files() == before);
    }
}
