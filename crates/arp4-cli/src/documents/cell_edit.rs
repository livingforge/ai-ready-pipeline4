//! Cells of an Excel worksheet inserted or deleted, the cells beside them
//! shifted down, right, up or left within the rows or columns of the range,
//! as Excel's Insert and Delete do. The `insert_cells` or `delete_cells`
//! operation in mappings.yml and the content values it moves or removes are
//! written together after a trial write and the same validation as check: a
//! value is shown where its cell ends, and an inserted cell is empty, ready
//! for a value.
use super::sheet_edit::rejection;
use super::*;
use crate::excel::StructuralOperation;

pub struct CellRequest {
    pub sheet: String,
    /// The cells, as the operations recorded before leave them.
    pub range: String,
    /// Insert cells, or delete them.
    pub insertion: bool,
    /// down or right for an insertion, up or left for a deletion.
    pub shift: String,
    pub id: Option<String>,
    pub reason: String,
    /// The content fingerprint the edit was planned against.
    pub base: Option<String>,
    pub dry_run: bool,
    /// The person editing accepted that the workbook's VBA code keeps the
    /// cell addresses it holds.
    pub vba_unchanged: bool,
}

impl Store {
    /// Inserts or deletes cells of an adopted workbook, or of the proposal of
    /// `id`, shifting the cells beside them, once a trial write of every
    /// pending change with it succeeds.
    pub fn shift_cells(&self, id: &str, proposal: bool, edit: &CellRequest) -> Result<Value> {
        let kind = if edit.insertion {
            "insert_cells"
        } else {
            "delete_cells"
        };
        let header = format_edit::SheetOperation {
            sheet: &edit.sheet,
            kind,
            prefix: if edit.insertion {
                "cells-in"
            } else {
                "cells-out"
            },
            id: edit.id.as_deref(),
            reason: &edit.reason,
            base: edit.base.as_deref(),
            dry_run: edit.dry_run,
        };
        let settings = |_: &Inspection, operation: &mut Value| -> Result<()> {
            operation["range"] = json!(edit.range);
            operation["shift"] = json!(edit.shift);
            if edit.vba_unchanged {
                operation["vba_unchanged"] = json!(true);
            }
            Ok(())
        };
        let parse = |values: &[Value], inspected: &Inspection| {
            excel::parse_operations(values, &inspected.extraction.sheets).map(|_| ())
        };
        let content = |dir: &Path,
                       inspected: &Inspection,
                       values: &[Value],
                       mappings: &mut Value,
                       planned: &mut Planned| {
            // A shift Excel would refuse, or take a merge apart for, is
            // found as the cells are placed, before the trial write.
            self.shifted_content(
                dir,
                inspected,
                values,
                (id, &edit.sheet),
                (mappings, planned),
            )
            .map_err(|error| {
                if error.downcast_ref::<Rejection>().is_some() {
                    error
                } else {
                    rejection("writeback_refused", format!("{error:#}"))
                }
            })
        };
        self.record_sheet_operation(id, proposal, &header, settings, parse, content)
    }

    /// Writes into `planned` the content page of `sheet` and the layout as
    /// the last of the operations `values`, which shifts cells, leaves them:
    /// each value of a cell it moves at the row and column the cell ends in,
    /// and those of the cells it deletes removed, which the report lists
    /// with what the shift does to the drawings of `sheet` of `document`.
    /// Those the original does not hold are kept in `mappings`.
    fn shifted_content(
        &self,
        dir: &Path,
        inspected: &Inspection,
        values: &[Value],
        (document, sheet): (&str, &str),
        (mappings, planned): (&mut Value, &mut Planned),
    ) -> Result<Value> {
        let extraction = &inspected.extraction;
        let sheets = &extraction.sheets;
        super::sheet_edit::ensure_made_tables_kept(document, values, sheets, &|_, _| false)?;
        let operations = excel::parse_operations(values, sheets)?;
        let prior = excel::parse_operations(&values[..values.len() - 1], sheets)?;
        let operation = operations.last().context("the operation recorded")?;
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        Source::open(&source)?
            .ensure_row_edits_supported(&operations, values, &Default::default())
            .map_err(|error| {
                if error.downcast_ref::<excel::VbaNotUpdated>().is_some() {
                    let vba = Source::open(&source)
                        .ok()
                        .and_then(|book| book.vba_report());
                    Rejection(
                        json!({"code":"vba_not_updated","message":format!("{error:#}"),"vba":vba}),
                    )
                    .into()
                } else {
                    rejection("structural_edit_unsupported", format!("{error:#}"))
                }
            })?;
        let index = sheets
            .iter()
            .position(|s| s["name"] == sheet)
            .context("no such worksheet")?;
        let page_id = identity::page_id(&sheets[index].fields, index);
        let page_name = inspected
            .page_files
            .get(&page_id)
            .cloned()
            .context("the sheet has no content page")?;
        let mut layout = identity::load(dir, extraction, &Planned::new())?;
        let mut page = self.read_content_grid_with(dir, &page_name, extraction, &layout)?;
        let before = layout.sheet(&page_id)?.clone();
        identity::arrange(&mut layout, extraction, &operations)?;
        let (moved, deleted) = shift_values(
            &mut page,
            sheet,
            &page_id,
            (&before, layout.sheet_mut(&page_id)?),
            (&prior, &operations),
            operation,
        )?;
        let formulas = identity::sheet_formula_places(&page_id, &before)?;
        let mut origins = vec![];
        for value in &deleted {
            let place = formulas
                .get(&*value.row)
                .filter(|_| &*value.block == "formulas");
            let (row, column) = place.map_or((&*value.row, &*value.column), |(row, column, _)| {
                (row.as_str(), column.as_str())
            });
            origins.push(
                match super::mapping::shown_origin(sheet, row, column, &prior)? {
                    Some(excel::Origin::Original(address)) => Some(address),
                    _ => None,
                },
            );
        }
        super::deleted_values::keep(
            mappings,
            &operation.id,
            sheet,
            super::deleted_values::beyond_original(
                &page.font_table,
                (&page_id, &before),
                &sheets[index],
                (values, &prior),
                deleted.iter().zip(origins.iter().map(Option::as_deref)),
            )?,
        );
        let after = layout.sheet(&page_id)?;
        let mut groups = elements::metadata_groups(&after.metadata)?;
        carry_tables(&mut groups, (&before, after), &moved);
        let body = elements::encode_runtime(page, &mut layout, Some(groups))?;
        planned.insert(page_name, Some(elements::content_bytes(&body, &layout)?));
        planned.insert(
            "layout.yml".into(),
            Some(identity::stored(layout, extraction)?),
        );
        let deleted: Vec<Value> = deleted
            .iter()
            .map(|gone| json!({"block":&*gone.block,"row":&*gone.row,"column":&*gone.column,"value":gone.value}))
            .collect();
        let mut report = json!({"moved_values":moved.len(),"deleted":deleted});
        let recorded = &values[..values.len() - 1];
        if let Some(changes) =
            super::visual_elements::drawing_changes(sheets, sheet, recorded, values)?
        {
            if let Some(warning) = super::visual_elements::deleted_drawings_warning(
                &changes,
                document,
                sheet,
                string(&values[values.len() - 1]["id"])?,
            ) {
                super::sheet_edit::push_warning(&mut report, warning);
            }
            report["drawings"] = changes;
        }
        Ok(report)
    }
}

/// The operation that takes the cells `operation` shifts back where they
/// were: a deletion of the cells it inserts, or an insertion of those it
/// deletes.
pub(super) fn inverse(operation: &StructuralOperation) -> StructuralOperation {
    use excel::OperationKind::*;
    let kind = match operation.kind {
        InsertRows => DeleteRows,
        DeleteRows => InsertRows,
        InsertColumns => DeleteColumns,
        DeleteColumns => InsertColumns,
        ref other => other.clone(),
    };
    StructuralOperation {
        kind,
        ..operation.clone()
    }
}

/// The row and column keys of a place on a content page.
type Place = (String, String);

/// The places a value moved from and to.
type Move = (Place, Place);

/// Moves the values of the content `page` of `sheet` (page `page_id`) as
/// `shift` moves their cells: read with the layout sheet `before` the
/// operations `prior` leave, and placed in the layout sheet `after` the
/// operations `following` leave, which gains the rows and columns the cells
/// reach that it has none for. Gives the places (row and column keys) each
/// value that moved left and took, and the values of the cells `shift`
/// deletes, which leave the page.
pub(super) fn shift_values(
    page: &mut elements::GridPage,
    sheet: &str,
    page_id: &str,
    (before, after): (&LayoutSheet, &mut LayoutSheet),
    (prior, following): (&[StructuralOperation], &[StructuralOperation]),
    shift: &StructuralOperation,
) -> Result<(Vec<Move>, Vec<elements::GridValue>)> {
    let renames = identity::formula_renames(before, after, page_id)?;
    // The cached results of formulas, at the places of their cells, are not
    // the content's: a deleted one goes with its formula.
    let caches: foldhash::HashSet<(&str, &str)> = before["formulas"]
        .as_object()
        .context("layout formulas missing")?
        .values()
        .filter_map(|target| {
            Some((
                before.rows.key(target["row"].as_str()?)?,
                before.columns.key(target["column"].as_str()?)?,
            ))
        })
        .collect();
    let own: Vec<StructuralOperation> = following
        .iter()
        .filter(|o| o.sheet == sheet)
        .cloned()
        .collect();
    let shifted = std::slice::from_ref(shift);
    let mut lines = identity::KeyLines::new(after);
    let mut deleted = vec![];
    let mut moved: Vec<Move> = vec![];
    let mut renamed = vec![];
    let mut kept = Vec::with_capacity(page.values.len());
    for mut value in std::mem::take(&mut page.values) {
        match &*value.block {
            "table-1" => {
                let (Some(row), Some(column)) = (
                    excel::key_position(sheet, &value.row, prior, true),
                    excel::key_position(sheet, &value.column, prior, false),
                ) else {
                    kept.push(value);
                    continue;
                };
                if !shift.moves_cell(column, row) {
                    kept.push(value);
                    continue;
                }
                let address = format!("{}{row}", excel::column_name(column)?);
                let Some(mapped) = excel::map_coordinate(sheet, &address, shifted)? else {
                    if !caches.contains(&(&*value.row, &*value.column)) {
                        deleted.push(value);
                    }
                    continue;
                };
                let (column, row) = excel::coordinate(&mapped)?;
                let row_key = excel::axis_key(row, &own, true)?;
                let column_key = excel::axis_key(column, &own, false)?;
                lines.line(after, "rows", &row_key, row);
                lines.line(after, "columns", &column_key, column);
                if *value.row != *row_key || *value.column != *column_key {
                    moved.push((
                        (value.row.to_string(), value.column.to_string()),
                        (row_key.clone(), column_key.clone()),
                    ));
                }
                value.row = row_key.into();
                value.column = column_key.into();
                kept.push(value);
            }
            "formulas" => match renames.get(&*value.row) {
                Some(key) => {
                    if *value.row != **key {
                        renamed.push((value.row.to_string(), key.clone()));
                    }
                    value.row = key.as_str().into();
                    kept.push(value);
                }
                None => deleted.push(value),
            },
            _ => kept.push(value),
        }
    }
    // A formula with no cached result, as one given since the import, has
    // moved without a value at its place.
    if !renamed.is_empty() {
        let places = [before, &*after].map(|sheet| identity::sheet_formula_places(page_id, sheet));
        let [from, to] = places;
        let (from, to) = (from?, to?);
        let known: foldhash::HashSet<Place> = moved.iter().map(|(from, _)| from.clone()).collect();
        for (old, new) in renamed {
            if let (Some((row, column, _)), Some((new_row, new_column, _))) =
                (from.get(&old), to.get(&new))
            {
                let place = (row.clone(), column.clone());
                if !known.contains(&place) {
                    moved.push((place, (new_row.clone(), new_column.clone())));
                }
            }
        }
    }
    page.values = kept;
    page.order();
    Ok((moved, deleted))
}

/// Carries the table of each cell `moves` moves, from its place (row and
/// column keys) in the layout sheet `before` to its place in `after`, into
/// `groups`, those of `after`: a cell moved to a place no table holds stays in
/// the table it was in, as the table Excel finds there takes it in, and one
/// moved into a table's place is in that table. A place left empty is in none.
pub(super) fn carry_tables(
    groups: &mut elements::Groups,
    (before, after): (&LayoutSheet, &LayoutSheet),
    moves: &[(Place, Place)],
) {
    let identities =
        |sheet: &LayoutSheet| ["rows", "columns"].map(|axis| identity::key_identities(sheet, axis));
    let (from, to) = (identities(before), identities(after));
    let place = |identities: &[HashMap<String, String>; 2], (row, column): &Place| {
        Some((
            identities[0].get(row)?.clone(),
            identities[1].get(column)?.clone(),
        ))
    };
    let tables: Vec<_> = moves
        .iter()
        .map(|(old, _)| {
            let (row, column) = place(&from, old)?;
            groups.get_at(&row, &column)?.table.clone()
        })
        .collect();
    let taken: foldhash::HashSet<&Place> = moves.iter().map(|(_, new)| new).collect();
    for (old, _) in moves.iter().filter(|(old, _)| !taken.contains(old)) {
        if let Some((row, column)) = place(&from, old) {
            groups.remove(&elements::cell_id(&row, &column));
        }
    }
    for ((_, new), table) in moves.iter().zip(tables) {
        let (Some(table), Some((row, column))) = (table, place(&to, new)) else {
            continue;
        };
        if groups.get_at(&row, &column).is_none() {
            groups.insert_at(
                &row,
                &column,
                elements::Group {
                    table: Some(table),
                    ..elements::Group::default()
                },
            );
        }
    }
}

/// Gives the cells the cell insertion `insertion` adds to `page` of `sheet`
/// (page `page_id`) the values and fonts of the cells of the `source` sheet
/// they come from under the operations `following`, as import gives them:
/// those of the cells a deletion taken back restores. Placed in the layout
/// sheet `after` those operations leave; gives the row and column keys of the
/// values given.
pub(super) fn restore_cells(
    page: &mut elements::GridPage,
    sheet: &str,
    page_id: &str,
    source: &crate::extraction::Sheet,
    after: &mut LayoutSheet,
    following: &[StructuralOperation],
    insertion: &StructuralOperation,
) -> Result<Vec<Place>> {
    let (first, last) = insertion.band.context("cells shifted within a band")?;
    let own: Vec<StructuralOperation> = following
        .iter()
        .filter(|o| o.sheet == sheet)
        .cloned()
        .collect();
    let cells: HashMap<&str, Cell<'_>> = source.cells.iter().map(|c| (c.address(), c)).collect();
    let mut font_table = std::mem::take(&mut page.font_table);
    let mut font_of = |font: Value| -> Result<Option<u32>> {
        if font.is_null() {
            return Ok(None);
        }
        if !font_table.is_array() {
            font_table = json!([]);
        }
        let table = font_table.as_array_mut().context("font table")?;
        let index = match table.iter().position(|kept| *kept == font) {
            Some(index) => index,
            None => {
                table.push(font);
                table.len() - 1
            }
        };
        Ok(Some(u32::try_from(index)?))
    };
    let mut places = vec![];
    let formulas = identity::formula_keys(after, page_id, false)?;
    let named: foldhash::HashSet<&str> = formulas.keys().map(String::as_str).collect();
    let mut lines = identity::KeyLines::new(after);
    let mut restored = vec![];
    for along in insertion.at..insertion.at + insertion.count {
        for across in first..=last {
            let (column, row) = if insertion.row_operation() {
                (across, along)
            } else {
                (along, across)
            };
            let excel::Origin::Original(address) =
                excel::origin_of(sheet, (column, row), following)?
            else {
                continue;
            };
            let Some(cell) = cells.get(address.as_str()) else {
                continue;
            };
            let row_key = excel::axis_key(row, &own, true)?;
            let column_key = excel::axis_key(column, &own, false)?;
            lines.line(after, "rows", &row_key, row);
            lines.line(after, "columns", &column_key, column);
            let font = font_of(crate::extraction::font(source, *cell)?.clone())?;
            let formula = cell.kind() == CellKind::Formula;
            restored.push(elements::GridValue {
                block: "table-1".into(),
                row: row_key.as_str().into(),
                column: column_key.as_str().into(),
                value: cell.value().to_json(),
                font: if formula { None } else { font },
            });
            if formula {
                let key = identity::formula_name(page_id, &row_key, &column_key);
                // A copied sheet names its formulas by IDs of its own.
                if !named.contains(key.as_str()) {
                    let place = |axis: &str, key: &str| -> Result<String> {
                        let id = lines
                            .get(axis, key)
                            .context("a restored cell has a place")?;
                        Ok(id.to_owned())
                    };
                    let (row, column) = (place("rows", &row_key)?, place("columns", &column_key)?);
                    after["formulas"]
                        .as_object_mut()
                        .context("layout formulas missing")?
                        .insert(
                            elements::token("formula", &[&row, &column]),
                            json!({"row":row,"column":column}),
                        );
                }
                restored.push(elements::GridValue {
                    block: "formulas".into(),
                    row: key.as_str().into(),
                    column: "formula".into(),
                    value: json!(format!(
                        "={}",
                        cell.formula().context("formula cell without formula")?
                    )),
                    font,
                });
            }
            places.push((row_key, column_key));
        }
    }
    page.font_table = font_table;
    for (block, title) in [("table-1", "本文"), ("formulas", "数式原文")] {
        if restored.iter().any(|value| &*value.block == block) && !page.titles.contains_key(block) {
            page.titles.insert(block.to_owned(), json!(title));
        }
    }
    page.values.extend(restored);
    page.order();
    Ok(places)
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn request(range: &str, shift: &str) -> CellRequest {
        CellRequest {
            sheet: "S".into(),
            range: range.into(),
            insertion: ["down", "right"].contains(&shift),
            shift: shift.into(),
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
            vba_unchanged: false,
        }
    }

    /// A grid of three rows and columns, each cell holding its address.
    fn grid() -> Project {
        Project::workbook(&book(&cells(&[
            ("A1", "a1"),
            ("B1", "b1"),
            ("C1", "c1"),
            ("A2", "a2"),
            ("B2", "b2"),
            ("C2", "c2"),
            ("A3", "a3"),
            ("B3", "b3"),
            ("C3", "c3"),
        ])))
    }

    fn shift(project: &Project, range: &str, direction: &str) -> Value {
        project
            .store
            .shift_cells(BOOK, false, &request(range, direction))
            .unwrap()
    }

    #[test]
    fn cells_inserted_move_those_below_or_beside_them_alone() {
        let project = grid();
        let report = shift(&project, "B1:B2", "down");
        assert_eq!(report["operation"]["id"], "cells-in-1");
        assert_eq!(report["operation"]["kind"], "insert_cells");
        assert_eq!(report["moved_values"], 3);
        assert_eq!(
            project.shown("S"),
            [
                "A1=a1", "C1=c1", "A2=a2", "C2=c2", "A3=a3", "B3=b1", "C3=c3", "B4=b2", "B5=b3"
            ]
        );
        let project = grid();
        shift(&project, "A2", "right");
        assert_eq!(
            project.shown("S")[3..],
            ["B2=a2", "C2=b2", "D2=c2", "A3=a3", "B3=b3", "C3=c3"]
        );
    }

    #[test]
    fn cells_deleted_are_reported_and_those_past_them_close_the_gap() {
        let project = grid();
        let report = shift(&project, "B1", "up");
        assert_eq!(report["operation"]["id"], "cells-out-1");
        assert!(report["deleted"].to_string().contains("b1"), "{report}");
        assert_eq!(
            project.shown("S"),
            [
                "A1=a1", "B1=b2", "C1=c1", "A2=a2", "B2=b3", "C2=c2", "A3=a3", "C3=c3"
            ]
        );
        let project = grid();
        shift(&project, "A2:B2", "left");
        assert_eq!(
            project.shown("S"),
            [
                "A1=a1", "B1=b1", "C1=c1", "A2=c2", "A3=a3", "B3=b3", "C3=c3"
            ]
        );
    }

    /// The cells of a row inserted are moved off that row, whose key then
    /// names the cells that took their place.
    #[test]
    fn values_of_an_inserted_row_or_column_move_with_the_cells_shifted() {
        let project = grid();
        let after = |at: &str| super::super::sheet_edit::Position::After(at.into());
        project.insert_rows("new", after("1"), 1).unwrap();
        project
            .values(json!([
                {"sheet":"S","cell":"A2","before":null,"after":"na"},
                {"sheet":"S","cell":"B2","before":null,"after":"nb"},
            ]))
            .unwrap();
        shift(&project, "B1", "down");
        let below = [
            "A1=a1", "C1=c1", "A2=na", "B2=b1", "A3=a2", "B3=nb", "C3=c2", "A4=a3", "B4=b2",
            "C4=c3", "B5=b3",
        ];
        assert_eq!(project.shown("S"), below);
        assert_eq!(project.read("S"), below);
        // The cell moved is edited where it is now.
        project
            .values(json!([{"sheet":"S","cell":"B3","before":"nb","after":"改"}]))
            .unwrap();
        assert!(project.shown("S").contains(&"B3=改".to_owned()));
        shift(&project, "A2", "right");
        assert!(project.shown("S").contains(&"C2=b1".to_owned()));
        assert!(project.shown("S").contains(&"B2=na".to_owned()));
    }

    /// Empty cells are given values and formulas where they are shown after
    /// the shift: the cells it inserts, and those it moves.
    #[test]
    fn empty_cells_are_given_values_where_the_shift_leaves_them() {
        let project = Project::orders();
        shift(&project, "B2:C2", "down");
        project
            .values(json!([
                {"sheet":"S","cell":"B2","before":null,"after":"新"},
                {"sheet":"S","cell":"B5","before":null,"after":"空"},
                {"sheet":"S","cell":"C5","before":null,"after":"=B3+B4","formula":true},
            ]))
            .unwrap();
        let shown = project.shown("S");
        for cell in ["B2=新", "C3==B3*10", "C4==B4*10", "B5=空", "C5==B3+B4"] {
            assert!(shown.iter().any(|held| held == cell), "{cell}: {shown:?}");
        }
        assert_eq!(project.read("S"), shown);
        let formula = json!([{"sheet":"S","cell":"C2","before":null,"after":"=B3","formula":true}]);
        assert_eq!(code(project.values(formula)), "not_editable");
        assert_eq!(project.shown("S"), shown);
    }

    /// A formula of a row inserted moves with its cell, and back.
    #[test]
    fn formulas_of_an_inserted_row_move_with_the_cells_shifted() {
        let project = Project::orders();
        let after = super::super::sheet_edit::Position::After("2".into());
        project.insert_rows("new", after, 1).unwrap();
        project
            .values(json!([
                {"sheet":"S","cell":"B3","before":null,"after":9},
                {"sheet":"S","cell":"C3","before":null,"after":"=B3*10","formula":true},
            ]))
            .unwrap();
        let before = project.shown("S");
        shift(&project, "B2:C2", "down");
        let shown = project.shown("S");
        for cell in [
            "B3=2",
            "C3==B3*10",
            "B4=9",
            "C4==B4*10",
            "B5=3",
            "C5==B5*10",
        ] {
            assert!(shown.iter().any(|held| held == cell), "{cell}: {shown:?}");
        }
        assert_eq!(project.read("S"), shown);
        project
            .values(json!([{"sheet":"S","cell":"C4","before":"=B4*10","after":"=B4*11"}]))
            .unwrap();
        assert!(project.shown("S").contains(&"C4==B4*11".to_owned()));
        project
            .values(json!([{"sheet":"S","cell":"C4","before":"=B4*11","after":"=B4*10"}]))
            .unwrap();
        let out = CellRequest {
            insertion: false,
            ..request("B2:C2", "up")
        };
        project.store.shift_cells(BOOK, false, &out).unwrap();
        assert_eq!(project.shown("S"), before);
        assert_eq!(project.read("S"), before);
    }

    #[test]
    fn formulas_follow_the_cells_shifted() {
        let project = Project::orders();
        shift(&project, "B3:C3", "down");
        assert!(project.shown("S").contains(&"C4==B4*10".to_owned()));
        assert_eq!(project.shown("T"), ["A1==S!C4"]);
    }

    #[test]
    fn a_shift_taking_a_merge_apart_is_refused() {
        let content = format!(
            r#"{}<mergeCells count="1"><mergeCell ref="A2:B2"/></mergeCells>"#,
            cells(&[("A1", "a"), ("A2", "結合"), ("A3", "c")])
        );
        let project = Project::workbook(&book(&content));
        let before = project.files();
        let edit = request("A1", "down");
        let refusal = refused(project.store.shift_cells(BOOK, false, &edit));
        assert!(
            ["writeback_refused", "structural_edit_unsupported"]
                .contains(&refusal["code"].as_str().unwrap()),
            "{refusal}"
        );
        assert!(project.files() == before);
    }

    #[test]
    fn a_direction_the_edit_does_not_take_is_refused() {
        let project = grid();
        let mut edit = request("A1", "up");
        edit.insertion = true;
        assert_eq!(
            code(project.store.shift_cells(BOOK, false, &edit)),
            "invalid_operation"
        );
    }

    #[test]
    fn an_inverse_turns_only_what_adds_and_removes() {
        use excel::OperationKind::*;
        let of = |kind| StructuralOperation {
            sheet: "S".into(),
            id: "x".into(),
            kind,
            at: 2,
            count: 3,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: Some((1, 2)),
            unmerged: vec![],
        };
        for (kind, back) in [
            (InsertRows, DeleteRows),
            (DeleteRows, InsertRows),
            (InsertColumns, DeleteColumns),
            (DeleteColumns, InsertColumns),
        ] {
            let inverse = inverse(&of(kind));
            assert!(inverse.kind == back);
            assert_eq!(
                (inverse.at, inverse.count, inverse.band),
                (2, 3, Some((1, 2)))
            );
        }
        assert!(matches!(
            inverse(&of(MoveColumns { to: 5 })).kind,
            MoveColumns { to: 5 }
        ));
    }
}
