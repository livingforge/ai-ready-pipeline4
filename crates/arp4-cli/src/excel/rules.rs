//! Conditional formats and data validations of a sheet whose operations
//! shift cells within a band. Such a rule's cells may move apart from the
//! cells its relative formulas name, so each operation splits its ranges
//! into the parts that stay, move or are inserted, as Excel does: the parts
//! whose formulas still read alike stay one rule, and a moved part whose
//! formulas would name other cells becomes a rule of its own, its formulas
//! written as seen from its new place. A rule element is then written once
//! for each rule.
use super::carried::Placed;
use super::*;

/// A rule's ranges, and its formulas as seen from the top left of the first.
#[derive(Clone)]
struct Rule {
    areas: Vec<Area>,
    formulas: Vec<String>,
}

/// The parts of a range one operation shifting cells in a band makes: those
/// staying, those moving (from, to) and those inserted beside them.
#[derive(Default)]
struct Parts {
    stay: Vec<Area>,
    moved: Vec<(Area, Area)>,
    inserted: Vec<Area>,
}

fn top_left(area: Area) -> (u32, u32) {
    (area.first_column(), area.first_row())
}

/// The first cell (column, row) of `area` that `operation`, shifting cells
/// within a band, does not delete; none when it deletes them all.
fn first_left(area: Area, operation: &StructuralOperation) -> Option<(u32, u32)> {
    let corner = top_left(area);
    let Some((first, last)) = operation.band.filter(|_| !operation.insertion()) else {
        return Some(corner);
    };
    let gone = (operation.at, operation.at + operation.count - 1);
    let (columns, rows) = if operation.row_operation() {
        ((first, last), gone)
    } else {
        (gone, (first, last))
    };
    let deleted = |(column, row): (u32, u32)| {
        (columns.0..=columns.1).contains(&column) && (rows.0..=rows.1).contains(&row)
    };
    if !deleted(corner) {
        return Some(corner);
    }
    let after = |range: Option<(u32, u32)>, last: u32| range.is_none_or(|(_, end)| last < end);
    if after(area.rows, rows.1) {
        Some((corner.0, rows.1 + 1))
    } else if after(area.columns, columns.1) {
        Some((columns.1 + 1, corner.1))
    } else {
        None
    }
}

/// Splits `area` by the band operation `operation`.
fn parts(area: Area, operation: &StructuralOperation) -> Result<Parts> {
    let (first, last) = operation.band.context("parts of a band operation")?;
    let rows = operation.row_operation();
    let make = |along: (u32, u32), across: (u32, u32)| {
        if rows {
            Area {
                rows: Some(along),
                columns: Some(across),
            }
        } else {
            Area {
                columns: Some(along),
                rows: Some(across),
            }
        }
    };
    let (along, across) = if rows {
        (area.rows, area.columns)
    } else {
        (area.columns, area.rows)
    };
    let mut result = Parts::default();
    let Some((start, end)) = along else {
        result.stay.push(area);
        return Ok(result);
    };
    let max = if rows { MAX_COLUMN } else { MAX_ROW };
    let (low, high) = across.unwrap_or((1, max));
    let (at, count) = (operation.at, operation.count);
    let insertion = operation.insertion();
    let reached = end >= at || insertion && end.saturating_add(1) == at;
    if !reached || high < first || low > last {
        result.stay.push(area);
        return Ok(result);
    }
    let inside = first <= low && high <= last;
    let middle = (low.max(first), high.min(last));
    let before = (start < at).then(|| (start, end.min(at - 1)));
    let (mut moved, mut deleted) = (None, None);
    if insertion {
        if end >= at {
            let from = (start.max(at), end);
            moved = Some((from, (from.0 + count, from.1 + count)));
        }
        // Inserted cells take the format of the cells before them.
        if start < at && at - 1 <= end {
            result.inserted.push(make((at, at + count - 1), middle));
        }
    } else {
        let gone = at + count - 1;
        if start <= gone && end >= at {
            deleted = Some((start.max(at), end.min(gone)));
        }
        if end > gone {
            let from = (start.max(gone + 1), end);
            moved = Some((from, (from.0 - count, from.1 - count)));
        }
    }
    // A range the band reaches part of keeps what it does not move: the
    // cells the band deletes stay covered, but for those the cells moved
    // fill, which bring the rule as they read it.
    if !inside && moved.is_none() {
        result.stay.push(area);
        return Ok(result);
    }
    if low < first {
        result.stay.push(make((start, end), (low, first - 1)));
    }
    if high > last {
        result.stay.push(make((start, end), (last + 1, high)));
    }
    if let Some(before) = before {
        result.stay.push(make(before, middle));
    }
    if let (Some((first, last)), false) = (deleted, inside) {
        let first = moved.map_or(first, |(_, (_, filled))| first.max(filled + 1));
        if first <= last {
            result.stay.push(make((first, last), middle));
        }
    }
    if let Some((from, to)) = moved {
        result.moved.push((make(from, middle), make(to, middle)));
    }
    Ok(result)
}

/// Applies one operation of `sheet` to a rule, giving the rules it becomes.
fn through(rule: Rule, operation: &StructuralOperation, sheet: &str) -> Result<Vec<Rule>> {
    let single = std::slice::from_ref(operation);
    let rewrite = |formula: &str| rewrite_references(formula, Some(sheet), single);
    let anchor = top_left(*rule.areas.first().context("rule without ranges")?);
    if let OperationKind::MoveColumns { to } = operation.kind {
        return moved_columns(rule, operation, to, sheet);
    }
    if operation.whole() {
        let sqref = rule
            .areas
            .iter()
            .map(|area| area.render())
            .collect::<Result<Vec<_>>>()?
            .join(" ");
        let shift = anchor_shift(&sqref, &[operation])?;
        let Some(mapped) = map_sqref(&sqref, &[operation], true)? else {
            return Ok(vec![]);
        };
        let formulas = rule
            .formulas
            .iter()
            .map(|formula| rewrite(&shift_relative(formula, shift.0, shift.1)?))
            .collect::<Result<_>>()?;
        return Ok(vec![Rule {
            areas: mapped
                .split_whitespace()
                .map(Area::parse)
                .collect::<Result<_>>()?,
            formulas,
        }]);
    }
    // Each part's formulas as seen from its place after the operation, its
    // cells having been at `from` before it.
    let seen_from = |from: (u32, u32)| -> Result<Vec<String>> {
        rule.formulas
            .iter()
            .map(|formula| {
                rewrite(&shift_relative(
                    formula,
                    i64::from(from.1) - i64::from(anchor.1),
                    i64::from(from.0) - i64::from(anchor.0),
                )?)
            })
            .collect()
    };
    let mut stay = vec![];
    let mut moved = vec![];
    let mut inserted = vec![];
    for &area in &rule.areas {
        let mut split = parts(area, operation)?;
        // A range the band holds across that moves alike as a whole is
        // mapped as one, the way whole rows or columns map it.
        if split.inserted.len() + split.moved.len() + split.stay.len() > 1
            && area_held(area, operation)
        {
            let whole = StructuralOperation {
                band: None,
                ..operation.clone()
            };
            if let Some(mapped) = map_area_with_formatting(area, &whole)? {
                // The cell of the range's top left is the one at the mapped
                // range's top left; each moved part must read as it does.
                let corner = top_left(mapped);
                let formulas = seen_from(top_left(area))?;
                let mut alike = true;
                for (from, to) in &split.moved {
                    let (to, from) = (top_left(*to), top_left(*from));
                    let shifted = formulas
                        .iter()
                        .map(|formula| {
                            shift_relative(
                                formula,
                                i64::from(to.1) - i64::from(corner.1),
                                i64::from(to.0) - i64::from(corner.0),
                            )
                        })
                        .collect::<Result<Vec<_>>>();
                    alike &=
                        shifted.is_ok_and(|shifted| shifted == seen_from(from).unwrap_or_default());
                }
                if alike {
                    split = Parts {
                        stay: vec![],
                        moved: vec![(area, mapped)],
                        inserted: vec![],
                    };
                }
            }
        }
        stay.extend(split.stay);
        moved.extend(split.moved);
        inserted.extend(split.inserted);
    }
    // The rule the staying parts keep, or the first moved part takes.
    let (main_areas, main_formulas, rest) = match stay.first() {
        Some(&first) => {
            // Read from a cell the operation leaves: the first of the range
            // may be one it deletes, whose own references go with it while
            // those of the cells after it hold.
            let corner = top_left(first);
            let cell = stay
                .iter()
                .find_map(|&area| first_left(area, operation))
                .unwrap_or(corner);
            let formulas = seen_from(cell)?
                .iter()
                .map(|formula| {
                    shift_relative(
                        formula,
                        i64::from(corner.1) - i64::from(cell.1),
                        i64::from(corner.0) - i64::from(cell.0),
                    )
                })
                .collect::<Result<_>>()?;
            (stay.clone(), formulas, moved)
        }
        None => match moved.split_first() {
            Some((&(from, to), rest)) => (vec![to], seen_from(top_left(from))?, rest.to_vec()),
            None if !inserted.is_empty() => {
                return Ok(vec![Rule {
                    areas: inserted,
                    formulas: rule.formulas,
                }]);
            }
            None => return Ok(vec![]),
        },
    };
    let mut rules = vec![Rule {
        areas: main_areas,
        formulas: main_formulas,
    }];
    for (from, to) in rest {
        let formulas = seen_from(top_left(from))?;
        let place = top_left(to);
        let joins = |rule: &Rule| -> Result<bool> {
            let origin = top_left(rule.areas[0]);
            let shifted = rule
                .formulas
                .iter()
                .map(|formula| {
                    shift_relative(
                        formula,
                        i64::from(place.1) - i64::from(origin.1),
                        i64::from(place.0) - i64::from(origin.0),
                    )
                })
                .collect::<Result<Vec<_>>>();
            Ok(shifted.is_ok_and(|shifted| shifted == formulas))
        };
        match rules.iter().position(|rule| joins(rule).unwrap_or(false)) {
            Some(index) => rules[index].areas.push(to),
            None => rules.push(Rule {
                areas: vec![to],
                formulas,
            }),
        }
    }
    rules[0].areas.extend(inserted);
    Ok(rules)
}

/// [`through`] for each of `rules`, giving them as they would be written and
/// read again before the next operation: which cells the formulas are seen
/// from says what they read once rows or columns come between.
fn all_through(
    rules: Vec<Rule>,
    operation: &StructuralOperation,
    sheet: &str,
) -> Result<Vec<Rule>> {
    let mut next = vec![];
    for rule in rules {
        for Rule { areas, formulas } in through(rule, operation, sheet)? {
            let base = top_left(*areas.first().context("rule without ranges")?);
            let written = from_corner(areas, formulas, base)?;
            next.extend(
                written
                    .into_iter()
                    .map(|(areas, formulas)| Rule { areas, formulas }),
            );
        }
    }
    Ok(next)
}

/// [`through`] for columns moved before the column `to`: the ranges and
/// columns whose formulas still read alike stay one rule, as those of a color
/// scale or of duplicate values are judged together.
fn moved_columns(
    rule: Rule,
    operation: &StructuralOperation,
    to: u32,
    sheet: &str,
) -> Result<Vec<Rule>> {
    let single = std::slice::from_ref(operation);
    let base = top_left(*rule.areas.first().context("rule without ranges")?);
    let mut rules: Vec<Rule> = vec![];
    for area in rule.areas {
        // The range moves as one, or the move is refused.
        let whole = map_area(area, &[operation])?.context("moved range lost")?;
        let columns = area.columns.filter(|_| !rule.formulas.is_empty());
        let Some((first, last)) = columns else {
            let formulas = rule
                .formulas
                .iter()
                .map(|formula| rewrite_references(formula, Some(sheet), single))
                .collect::<Result<_>>()?;
            join_alike(&mut rules, whole, formulas)?;
            continue;
        };
        for column in first..=last {
            let place = moved_column(column, operation.at, operation.count, to);
            let formulas = rule
                .formulas
                .iter()
                .map(|formula| {
                    let seen = shift_relative(
                        formula,
                        i64::from(area.first_row()) - i64::from(base.1),
                        i64::from(column) - i64::from(base.0),
                    )?;
                    rewrite_references(&seen, Some(sheet), single)
                })
                .collect::<Result<Vec<_>>>()?;
            let moved = Area {
                columns: Some((place, place)),
                rows: area.rows,
            };
            join_alike(&mut rules, moved, formulas)?;
        }
    }
    Ok(rules)
}

/// Adds `area`, whose `formulas` are seen from its top left, to the one of
/// `rules` whose formulas read alike there, beside its last range if it lies
/// there, or as a rule of its own. A move makes few of them, however many
/// ranges there are: one for each side of it that a reference reads.
fn join_alike(rules: &mut Vec<Rule>, area: Area, formulas: Vec<String>) -> Result<()> {
    let place = top_left(area);
    for rule in rules.iter_mut() {
        let origin = top_left(rule.areas[0]);
        let mut alike = true;
        for (held, formula) in rule.formulas.iter().zip(&formulas) {
            alike = alike
                && shift_relative(
                    held,
                    i64::from(place.1) - i64::from(origin.1),
                    i64::from(place.0) - i64::from(origin.0),
                )? == *formula;
        }
        if !alike {
            continue;
        }
        if let Some(last) = rule.areas.last_mut()
            && last.rows == area.rows
            && let (Some(held), Some((first, end))) = (last.columns.as_mut(), area.columns)
            && held.1 + 1 == first
        {
            held.1 = end;
        } else {
            rule.areas.push(area);
        }
        return Ok(());
    }
    rules.push(Rule {
        areas: vec![area],
        formulas,
    });
    Ok(())
}

/// Whether the band of `operation` holds `area` across.
fn area_held(area: Area, operation: &StructuralOperation) -> bool {
    let Some((first, last)) = operation.band else {
        return true;
    };
    let across = if operation.row_operation() {
        area.columns
    } else {
        area.rows
    };
    across.is_some_and(|(low, high)| first <= low && high <= last)
}

fn map_area_with_formatting(area: Area, operation: &StructuralOperation) -> Result<Option<Area>> {
    let sqref = area.render()?;
    map_sqref(&sqref, &[operation], true)?
        .map(|mapped| Area::parse(&mapped))
        .transpose()
}

/// The texts of a rule element its formulas are written in: formula
/// elements, and thresholds that are not plain numbers.
pub(super) fn formula_places<'a>(
    element: Node<'a, 'a>,
) -> Vec<(std::ops::Range<usize>, String, bool)> {
    let mut places = vec![];
    for node in element.descendants().filter(Node::is_element) {
        let name = node.tag_name().name();
        let formula = matches!(
            (node.tag_name().namespace(), name),
            (Some(NS), "formula" | "formula1" | "formula2") | (Some(XM), "f")
        );
        if formula
            && let (Some(text), Some(text_node)) =
                (node.text(), node.children().find(Node::is_text))
        {
            places.push((text_node.range(), text.to_owned(), false));
        }
        if name == "cfvo"
            && let Some(value) = node.attribute("val")
            && value.parse::<f64>().is_err()
            && let Some(attribute) = node.attributes().find(|a| a.name() == "val")
        {
            places.push((attribute.range_value(), value.to_owned(), true));
        }
    }
    places
}

/// The rules writing the one over `areas` whose `formulas` are seen from the
/// cell `base` (column, row): each a list of ranges and the formulas as seen
/// from the top left of the first. A program may read relative formulas from
/// the first range or from the top left of all of them, so the two are made
/// the same cell; where no range starts there, each range is written as its
/// own rule.
pub(super) fn from_corner(
    mut areas: Vec<Area>,
    formulas: Vec<String>,
    base: (u32, u32),
) -> Result<Vec<(Vec<Area>, Vec<String>)>> {
    let seen_from = |cell: (u32, u32)| -> Result<Vec<String>> {
        formulas
            .iter()
            .map(|formula| {
                shift_relative(
                    formula,
                    i64::from(cell.1) - i64::from(base.1),
                    i64::from(cell.0) - i64::from(base.0),
                )
            })
            .collect()
    };
    let Some(first) = areas.first().map(|area| top_left(*area)) else {
        return Ok(vec![]);
    };
    let corner = areas.iter().fold(first, |corner, area| {
        let (column, row) = top_left(*area);
        (corner.0.min(column), corner.1.min(row))
    });
    if let Some(at) = areas.iter().position(|area| top_left(*area) == corner) {
        areas[..=at].rotate_right(1);
        return Ok(vec![(areas, seen_from(corner)?)]);
    }
    // Formulas alike from every cell are alike from any of them.
    let mut alike = true;
    for formula in &formulas {
        alike &= shift_relative(formula, 1, 1)? == *formula;
    }
    if alike {
        return Ok(vec![(areas, formulas)]);
    }
    areas
        .into_iter()
        .map(|area| Ok((vec![area], seen_from(top_left(area))?)))
        .collect()
}

/// A rule as it was read or given at one time, followed over the operations
/// of the workbook recorded since: what it reads from a cell at any time, also
/// where a later deletion takes the cells it read.
#[derive(Clone)]
pub(super) struct Course {
    rules: Vec<Rule>,
    /// How many of the operations it is after.
    at: usize,
    /// Its ranges as they are now, each with the place of its rule in `rules`.
    places: Option<(Placed, Vec<(Area, usize)>)>,
}

impl Course {
    /// The rule over `areas` whose `formulas` are seen from the top left cell
    /// of the first, after `at` of the operations.
    pub(super) fn new(areas: Vec<Area>, formulas: Vec<String>, at: usize) -> Self {
        Self {
            rules: vec![Rule { areas, formulas }],
            at,
            places: None,
        }
    }

    /// Goes on to be after `to` of `operations`, those of the workbook, as a
    /// rule of `sheet`.
    fn go(&mut self, to: usize, sheet: &str, operations: &[StructuralOperation]) -> Result<()> {
        let run = &operations[self.at.min(to)..to];
        self.at = self.at.max(to);
        if run.is_empty() {
            return Ok(());
        }
        self.places = None;
        // Those of other sheets move what the formulas name there alone.
        for run in run.chunk_by(|one, next| (one.sheet == sheet) == (next.sheet == sheet)) {
            if run[0].sheet != sheet {
                for formula in self.rules.iter_mut().flat_map(|rule| &mut rule.formulas) {
                    *formula = rewrite_references(formula, Some(sheet), run)?;
                }
                continue;
            }
            for operation in run {
                self.rules = all_through(std::mem::take(&mut self.rules), operation, sheet)?;
            }
        }
        Ok(())
    }

    /// The formulas as the cell at (column, row) reads them once `to` of
    /// `operations` are applied, no fewer than were asked for before; none
    /// where the rule does not cover the cell.
    pub(super) fn read_from(
        &mut self,
        cell: (u32, u32),
        to: usize,
        sheet: &str,
        operations: &[StructuralOperation],
    ) -> Result<Option<Vec<String>>> {
        self.go(to, sheet, operations)?;
        let rules = &self.rules;
        let (placed, areas) = self.places.get_or_insert_with(|| {
            let mut placed = Placed::default();
            let areas: Vec<(Area, usize)> = rules
                .iter()
                .enumerate()
                .flat_map(|(index, rule)| rule.areas.iter().map(move |area| (*area, index)))
                .collect();
            for (id, (area, _)) in areas.iter().enumerate() {
                placed.add(id, *area);
            }
            (placed, areas)
        });
        let single = Area {
            columns: Some((cell.0, cell.0)),
            rows: Some((cell.1, cell.1)),
        };
        let Some(&id) = placed.meeting(single).first() else {
            return Ok(None);
        };
        let rule = &rules[areas[id].1];
        let base = top_left(*rule.areas.first().context("rule without ranges")?);
        rule.formulas
            .iter()
            .map(|formula| {
                shift_relative(
                    formula,
                    i64::from(cell.1) - i64::from(base.1),
                    i64::from(cell.0) - i64::from(base.0),
                )
            })
            .collect::<Result<_>>()
            .map(Some)
    }

    /// Whether the rule covers no cell once all of `operations` are applied.
    pub(super) fn ends(mut self, sheet: &str, operations: &[StructuralOperation]) -> Result<bool> {
        self.go(operations.len(), sheet, operations)?;
        Ok(self.rules.is_empty())
    }

    /// The ranges and formulas of each rule it is written as once all of
    /// `operations` are applied, none when its cells are deleted.
    pub(super) fn written(
        mut self,
        sheet: &str,
        operations: &[StructuralOperation],
    ) -> Result<Vec<(Vec<Area>, Vec<String>)>> {
        self.go(operations.len(), sheet, operations)?;
        let mut written = vec![];
        for rule in self.rules {
            let base = top_left(*rule.areas.first().context("rule without ranges")?);
            written.extend(from_corner(rule.areas, rule.formulas, base)?);
        }
        Ok(written)
    }
}

/// The rule element `element` of `sheet` (a conditional format or data
/// validation, its ranges in the `sqref` attribute or an `xm:sqref`
/// element) as `operations` leave it: one element for each rule it becomes,
/// or none when its cells are deleted.
pub(super) fn relocate_rule(
    original: &str,
    element: Node<'_, '_>,
    sheet: &str,
    operations: &[&StructuralOperation],
    others: &[StructuralOperation],
) -> Result<String> {
    let sqref_node = element.children().find(|n| n.has_tag_name((XM, "sqref")));
    let sqref = match sqref_node {
        Some(node) => node.text().unwrap_or_default().to_owned(),
        None => element
            .attribute("sqref")
            .context("rule without sqref")?
            .to_owned(),
    };
    let places = formula_places(element);
    let mut rules = vec![Rule {
        areas: sqref
            .split_whitespace()
            .map(Area::parse)
            .collect::<Result<_>>()?,
        formulas: places.iter().map(|(_, text, _)| text.clone()).collect(),
    }];
    for operation in operations {
        rules = all_through(rules, operation, sheet)?;
    }
    let start = element.range().start;
    let raw = &original[element.range()];
    let local = |range: &std::ops::Range<usize>| range.start - start..range.end - start;
    let mut output = String::new();
    let mut written = vec![];
    for rule in rules {
        match rule.areas.first().map(|area| top_left(*area)) {
            Some(base) => written.extend(from_corner(rule.areas, rule.formulas, base)?),
            None => written.push((rule.areas, rule.formulas)),
        }
    }
    for (areas, formulas) in written {
        let sqref = areas
            .iter()
            .map(|area| area.render())
            .collect::<Result<Vec<_>>>()?
            .join(" ");
        let mut edits = vec![];
        match sqref_node {
            Some(node) => {
                let text = node.children().find(Node::is_text).context("empty sqref")?;
                edits.push((local(&text.range()), sqref));
            }
            None => {
                let (opening, _) = xml_opening(raw)?;
                edits.push((
                    0..opening.len(),
                    replace_xml_attribute(opening, "sqref", &sqref)?,
                ));
            }
        }
        for ((range, _, _), formula) in places.iter().zip(&formulas) {
            // References to other sheets follow their operations too.
            let formula = rewrite_references(formula, Some(sheet), others)?;
            edits.push((local(range), xml_attr(&formula)));
        }
        output.push_str(&splice(raw, edits, "rule")?);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cells of the columns (rows) `band` shifted down (right) or up (left)
    /// on sheet `S`; no band for whole rows or columns.
    fn shift(
        kind: OperationKind,
        at: u32,
        count: u32,
        band: Option<(u32, u32)>,
    ) -> StructuralOperation {
        StructuralOperation {
            id: "op".into(),
            sheet: "S".into(),
            kind,
            at,
            count,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band,
            unmerged: vec![],
        }
    }

    fn area(text: &str) -> Area {
        Area::parse(text).unwrap()
    }

    fn rendered(areas: &[Area]) -> Vec<String> {
        areas.iter().map(|area| area.render().unwrap()).collect()
    }

    /// The parts of `range` as (staying, moved from -> to, inserted).
    fn split(
        range: &str,
        operation: &StructuralOperation,
    ) -> (Vec<String>, Vec<String>, Vec<String>) {
        let parts = parts(area(range), operation).unwrap();
        let moved = parts
            .moved
            .iter()
            .map(|(from, to)| format!("{}->{}", from.render().unwrap(), to.render().unwrap()))
            .collect();
        (rendered(&parts.stay), moved, rendered(&parts.inserted))
    }

    #[test]
    fn a_range_the_band_does_not_reach_stays_whole() {
        let insert = shift(OperationKind::InsertRows, 5, 2, Some((2, 3)));
        // Beside the band, above it, and whole columns along the shift.
        for range in ["E5:E8", "B1:C3", "B:C"] {
            assert_eq!(
                split(range, &insert),
                (vec![range.to_owned()], vec![], vec![]),
                "{range}"
            );
        }
        // A deletion does not reach the range ending just before it.
        let delete = shift(OperationKind::DeleteRows, 5, 2, Some((2, 3)));
        assert_eq!(
            split("B2:C4", &delete),
            (vec!["B2:C4".to_owned()], vec![], vec![])
        );
    }

    /// Inserted cells take the format of the cells before them, so a range
    /// ending just above an insertion reaches over the inserted cells.
    #[test]
    fn cells_inserted_just_after_a_range_take_its_format() {
        let insert = shift(OperationKind::InsertRows, 5, 2, Some((2, 3)));
        assert_eq!(
            split("B2:C4", &insert),
            (vec!["B2:C4".to_owned()], vec![], vec!["B5:C6".to_owned()])
        );
    }

    #[test]
    fn a_range_the_band_holds_splits_at_the_insertion() {
        let insert = shift(OperationKind::InsertRows, 5, 2, Some((2, 3)));
        assert_eq!(
            split("B3:C8", &insert),
            (
                vec!["B3:C4".to_owned()],
                vec!["B5:C8->B7:C10".to_owned()],
                vec!["B5:C6".to_owned()]
            )
        );
        // Columns shifted right in the rows 2 to 4.
        let right = shift(OperationKind::InsertColumns, 3, 1, Some((2, 4)));
        assert_eq!(
            split("B2:D4", &right),
            (
                vec!["B2:B4".to_owned()],
                vec!["C2:D4->D2:E4".to_owned()],
                vec!["C2:C4".to_owned()]
            )
        );
    }

    #[test]
    fn a_range_wider_than_the_band_keeps_what_lies_beside_it() {
        let insert = shift(OperationKind::InsertRows, 5, 1, Some((2, 3)));
        assert_eq!(
            split("B5:E8", &insert),
            (
                vec!["D5:E8".to_owned()],
                vec!["B5:C8->B6:C9".to_owned()],
                vec![]
            )
        );
        // Whole rows reach to the last column of the sheet on both sides.
        let insert = shift(OperationKind::InsertRows, 5, 2, Some((2, 3)));
        assert_eq!(
            split("3:8", &insert),
            (
                vec!["A3:A8".to_owned(), "D3:XFD8".to_owned(), "B3:C4".to_owned()],
                vec!["B5:C8->B7:C10".to_owned()],
                vec!["B5:C6".to_owned()]
            )
        );
    }

    #[test]
    fn deleted_cells_leave_a_range_the_band_holds() {
        let delete = shift(OperationKind::DeleteRows, 5, 2, Some((2, 3)));
        assert_eq!(
            split("B3:C8", &delete),
            (
                vec!["B3:C4".to_owned()],
                vec!["B7:C8->B5:C6".to_owned()],
                vec![]
            )
        );
        // All its cells deleted, nothing of the range is left.
        assert_eq!(split("B5:C6", &delete), (vec![], vec![], vec![]));
    }

    /// The cells after the deleted ones fill them, so a range the band
    /// reaches only part of across keeps covering them.
    #[test]
    fn a_range_the_band_reaches_part_of_keeps_its_deleted_cells() {
        let delete = shift(OperationKind::DeleteRows, 5, 2, Some((2, 3)));
        assert_eq!(
            split("A5:E6", &delete),
            (vec!["A5:E6".to_owned()], vec![], vec![])
        );
        // With cells after the deletion, those move and the rest stays.
        assert_eq!(
            split("A4:E8", &delete),
            (
                vec!["A4:A8".to_owned(), "D4:E8".to_owned(), "B4:C4".to_owned()],
                vec!["B7:C8->B5:C6".to_owned()],
                vec![]
            )
        );
        // The cells moved fill some of those deleted, which are theirs.
        assert_eq!(
            split("A5:E7", &delete),
            (
                vec!["A5:A7".to_owned(), "D5:E7".to_owned(), "B6:C6".to_owned()],
                vec!["B7:C7->B5:C5".to_owned()],
                vec![]
            )
        );
    }

    #[test]
    fn whole_rows_have_no_parts() {
        let whole = shift(OperationKind::InsertRows, 5, 2, None);
        let error = parts(area("B3:C8"), &whole).err().unwrap().to_string();
        assert!(error.contains("band"), "{error}");
    }

    #[test]
    fn a_band_holds_a_range_only_across_all_of_it() {
        let rows = shift(OperationKind::InsertRows, 5, 1, Some((2, 4)));
        assert!(area_held(area("B1:D9"), &rows));
        assert!(area_held(area("C7"), &rows));
        assert!(!area_held(area("A1:D9"), &rows));
        assert!(!area_held(area("B1:E9"), &rows));
        assert!(!area_held(area("3:9"), &rows));
        // The band of columns shifted is rows.
        let columns = shift(OperationKind::DeleteColumns, 5, 1, Some((2, 4)));
        assert!(area_held(area("A2:Z4"), &columns));
        assert!(!area_held(area("A2:Z5"), &columns));
        assert!(area_held(
            area("A1:Z9"),
            &shift(OperationKind::InsertRows, 5, 1, None)
        ));
    }

    #[test]
    fn a_formatted_range_takes_in_rows_inserted_just_after_it() {
        let insert = shift(OperationKind::InsertRows, 5, 2, None);
        let mapped = |range: &str, operation: &StructuralOperation| {
            map_area_with_formatting(area(range), operation)
                .unwrap()
                .map(|area| area.render().unwrap())
        };
        assert_eq!(mapped("A3:A4", &insert).as_deref(), Some("A3:A6"));
        assert_eq!(mapped("A5:A6", &insert).as_deref(), Some("A7:A8"));
        let delete = shift(OperationKind::DeleteRows, 5, 2, None);
        assert_eq!(mapped("A5:B6", &delete), None);
        assert_eq!(mapped("A4:B8", &delete).as_deref(), Some("A4:B6"));
    }

    /// The rule elements `element` of the sheet XML `sheet` becomes.
    fn relocated(
        sheet: &str,
        operations: &[StructuralOperation],
        others: &[StructuralOperation],
    ) -> String {
        let doc = Document::parse(sheet).unwrap();
        let element = doc.root_element().first_element_child().unwrap();
        let operations: Vec<&StructuralOperation> = operations.iter().collect();
        relocate_rule(sheet, element, "S", &operations, others).unwrap()
    }

    fn format(sqref: &str, formula: &str) -> String {
        format!(
            r#"<conditionalFormatting sqref="{sqref}"><cfRule type="expression" priority="1"><formula>{formula}</formula></cfRule></conditionalFormatting>"#
        )
    }

    fn sheet_of(rules: &str) -> String {
        format!(r#"<worksheet xmlns="{NS}">{rules}</worksheet>"#)
    }

    /// A range the band holds across whose formulas read alike after the
    /// shift moves as whole rows would move it, one rule still.
    #[test]
    fn a_rule_the_band_holds_moves_as_one() {
        let insert = shift(OperationKind::InsertRows, 5, 2, Some((2, 3)));
        assert_eq!(
            relocated(&sheet_of(&format("B3:C8", "B3&gt;0")), &[insert], &[]),
            format("B3:C10", "B3>0")
        );
    }

    /// A formula naming a cell beside the band reads another cell for the
    /// moved part, which becomes a rule of its own, written from its place.
    #[test]
    fn a_moved_part_whose_formulas_would_differ_becomes_its_own_rule() {
        let insert = shift(OperationKind::InsertRows, 5, 2, Some((2, 2)));
        assert_eq!(
            relocated(&sheet_of(&format("B3:B8", "B3&gt;D3")), &[insert], &[]),
            format!(
                "{}{}",
                format("B3:B4 B5:B6", "B3>D3"),
                format("B7:B10", "B7>D5")
            )
        );
    }

    /// A rule an operation gave follows the rows and columns recorded after
    /// it, as one the workbook held.
    #[test]
    fn a_recorded_rule_follows_the_operations_after_it() {
        use OperationKind::*;
        let other = |operation: StructuralOperation| StructuralOperation {
            sheet: "T".into(),
            ..operation
        };
        let move_to = |to: u32, at: u32| shift(MoveColumns { to }, at, 1, None);
        for (range, formula, later, expected) in [
            // The rows above move the cells named, on both sheets.
            (
                "B2:B3",
                "$B2>T!$A$1",
                vec![
                    shift(InsertRows, 1, 2, None),
                    other(shift(InsertRows, 1, 3, None)),
                ],
                vec![("B4:B5", "$B4>T!$A$4")],
            ),
            // The first row is deleted, and a cell named.
            (
                "B2:B4",
                "B2>$D$1",
                vec![shift(DeleteRows, 1, 2, None)],
                vec![("B1:B2", "B1>#REF!")],
            ),
            // Rows inserted after it take the rule on.
            (
                "B2:B3",
                "B2>0",
                vec![shift(InsertRows, 4, 1, None)],
                vec![("B2:B4", "B2>0")],
            ),
            ("B2", "B2>0", vec![shift(DeleteRows, 2, 1, None)], vec![]),
            // Cells shifted in a band move away from the cells beside them.
            (
                "B3:B8",
                "B3>D3",
                vec![shift(InsertRows, 5, 2, Some((2, 2)))],
                vec![("B3:B4 B5:B6", "B3>D3"), ("B7:B10", "B7>D5")],
            ),
            // The column named moves, and the column of the rule.
            (
                "B2:B4",
                "A2>0",
                vec![move_to(5, 1)],
                vec![("A2:A4", "E2>0")],
            ),
            (
                "B2:C4",
                "A2>0",
                vec![move_to(5, 1)],
                vec![("A2:A4", "E2>0"), ("B2:B4", "A2>0")],
            ),
            (
                "B2:C4",
                "B2>$A2",
                vec![move_to(5, 1)],
                vec![("A2:B4", "A2>$E2")],
            ),
            // Ranges apart stay one rule, whose cells are judged together.
            (
                "B2:B4 D2:D4",
                "$F$1",
                vec![move_to(9, 7)],
                vec![("B2:B4 D2:D4", "$F$1")],
            ),
            (
                "B2:B4 D2:D4",
                "A2>0",
                vec![move_to(3, 1)],
                vec![("A2:A4", "C2>0"), ("D2:D4", "B2>0")],
            ),
        ] {
            let areas = range.split_whitespace().map(area).collect();
            let rules: Vec<(String, Vec<String>)> = Course::new(areas, vec![formula.to_owned()], 0)
                .written("S", &later)
                .unwrap()
                .into_iter()
                .map(|(areas, formulas)| (rendered(&areas).join(" "), formulas))
                .collect();
            let expected: Vec<(String, Vec<String>)> = expected
                .into_iter()
                .map(|(range, formula)| (range.to_owned(), vec![formula.to_owned()]))
                .collect();
            assert_eq!(rules, expected, "{range} {formula}");
        }
    }

    /// Both readings of a rule over several ranges, from its first range and
    /// from the top left of all, come to the same cell.
    #[test]
    fn a_rule_over_several_ranges_is_written_from_the_corner_of_them() {
        let written = |ranges: &str, formula: &str| -> Vec<(String, String)> {
            let areas = ranges.split_whitespace().map(area).collect();
            from_corner(areas, vec![formula.to_owned()], (3, 5))
                .unwrap()
                .into_iter()
                .map(|(areas, formulas)| (rendered(&areas).join(" "), formulas[0].clone()))
                .collect()
        };
        let one = |ranges: &str, formula: &str| vec![(ranges.to_owned(), formula.to_owned())];
        assert_eq!(written("C5 B4 E9", "C5>1"), one("B4 C5 E9", "B4>1"));
        assert_eq!(written("C5 B6", "$A$1>1"), one("C5 B6", "$A$1>1"));
        assert_eq!(
            written("C5 B6", "C$5>1"),
            [one("C5", "C$5>1"), one("B6", "B$5>1")].concat()
        );
    }

    /// Lines inserted into the range of a rule may be what it begins with
    /// once those before them are deleted: it still tests each cell by itself.
    #[test]
    fn a_rule_beginning_with_lines_inserted_tests_each_cell_by_itself() {
        use OperationKind::*;
        let moved = |operations: &[StructuralOperation], sqref: &str| {
            let moves = Moves::new(operations, BTreeMap::new());
            let text = sheet_of(&format(sqref, "E3&gt;5"));
            rewrite_sheet_references(&text, "S", &moves, true).unwrap()
        };
        for (insert, delete, sqref, expected) in [
            (shift(InsertRows, 4, 2, None), DeleteRows, "E3:E7", "E3:E8"),
            // Nothing of the original range is left but the cells inserted.
            (
                shift(InsertColumns, 6, 2, None),
                DeleteColumns,
                "E3:E7",
                "E3:F7",
            ),
        ] {
            let at = if delete == DeleteRows { 3 } else { 5 };
            assert_eq!(
                moved(&[insert, shift(delete, at, 1, None)], sqref),
                sheet_of(&format(expected, "E3>5"))
            );
        }
    }

    /// Lines deleted are read from the cell the rule is written from at the
    /// time: not from a cell that is first only once later ones go, whose own
    /// references went before.
    #[test]
    fn a_rule_reads_lines_deleted_one_after_another() {
        use OperationKind::*;
        let operations = [shift(DeleteRows, 6, 2, None), shift(DeleteRows, 3, 2, None)];
        let moves = Moves::new(&operations, BTreeMap::new());
        let text = sheet_of(&format("C4:E5", "C5=5"));
        assert_eq!(
            rewrite_sheet_references(&text, "S", &moves, true).unwrap(),
            sheet_of(&format("C3:E3", "C4=5"))
        );
        // Cells moved before others of the rule make it read from them.
        let operations = [
            shift(DeleteColumns, 1, 2, Some((6, 7))),
            shift(InsertColumns, 3, 2, None),
        ];
        assert_eq!(
            relocated(
                &sheet_of(&format("D6:E8", "E6&lt;&gt;D6")),
                &operations,
                &[]
            ),
            format("B6:E7 F8:G8", "E6&lt;>B6")
        );
    }

    /// A rule whose first cell is deleted keeps reading, from the cells left,
    /// what each of them read.
    #[test]
    fn a_rule_whose_first_cell_is_deleted_reads_from_those_left() {
        use OperationKind::*;
        for (delete, formula) in [
            (shift(DeleteColumns, 5, 1, Some((3, 3))), "E3>5"),
            (shift(DeleteColumns, 4, 2, Some((3, 4))), "D3>5"),
            (shift(DeleteColumns, 4, 2, Some((3, 3))), "E3>$D4"),
        ] {
            let was = formula.replace('>', "&gt;");
            assert_eq!(
                relocated(&sheet_of(&format("E3:E7", &was)), &[delete], &[]),
                format("E3:E7", formula)
            );
        }
        // Of a wider range the cells right of the deleted ones are left.
        let delete = shift(DeleteRows, 3, 2, Some((5, 5)));
        assert_eq!(
            relocated(&sheet_of(&format("E3:G4", "E3&gt;$H$1")), &[delete], &[]),
            format("E3:G4", "E3>$H$1")
        );
    }

    #[test]
    fn a_rule_whose_cells_are_all_deleted_is_left_out() {
        let delete = shift(OperationKind::DeleteRows, 5, 2, Some((2, 3)));
        assert_eq!(
            relocated(&sheet_of(&format("B5:C6", "B5&gt;0")), &[delete], &[]),
            ""
        );
    }

    #[test]
    fn inserting_then_deleting_the_same_cells_restores_a_rule() {
        let operations = [
            shift(OperationKind::InsertRows, 5, 2, Some((2, 3))),
            shift(OperationKind::DeleteRows, 5, 2, Some((2, 3))),
        ];
        let original = format("B3:C8", "B3&gt;0");
        assert_eq!(
            relocated(&sheet_of(&original), &operations, &[]),
            format("B3:C8", "B3>0")
        );
    }

    /// Data validations of the x14 extension keep their ranges in an
    /// `xm:sqref` element and their formulas in `xm:f`; references to other
    /// sheets follow those sheets' operations.
    #[test]
    fn an_extension_validation_moves_its_sqref_element_and_formulas() {
        let validation = |sqref: &str, formula: &str| {
            format!(
                r#"<x14:dataValidation type="list"><x14:formula1><xm:f>{formula}</xm:f></x14:formula1><xm:sqref>{sqref}</xm:sqref></x14:dataValidation>"#
            )
        };
        let sheet = format!(
            r#"<worksheet xmlns="{NS}" xmlns:x14="{X14}" xmlns:xm="{XM}">{}</worksheet>"#,
            validation("B5:C5", "T!$A$5:$A$9")
        );
        let insert = shift(OperationKind::InsertRows, 2, 1, Some((2, 3)));
        let other = StructuralOperation {
            sheet: "T".into(),
            ..shift(OperationKind::InsertRows, 1, 3, None)
        };
        assert_eq!(
            relocated(&sheet, &[insert], &[other]),
            validation("B6:C6", "T!$A$8:$A$12")
        );
    }

    /// Thresholds that are formulas move with the cells; plain numbers stay.
    #[test]
    fn thresholds_that_are_not_numbers_are_formulas_of_the_rule() {
        let scale = |sqref: &str, threshold: &str| {
            format!(
                r#"<conditionalFormatting sqref="{sqref}"><cfRule type="colorScale" priority="1"><colorScale><cfvo type="num" val="5"/><cfvo type="formula" val="{threshold}"/><color rgb="FFFF0000"/><color rgb="FF00FF00"/></colorScale></cfRule></conditionalFormatting>"#
            )
        };
        let delete = shift(OperationKind::DeleteRows, 2, 1, Some((1, 4)));
        assert_eq!(
            relocated(&sheet_of(&scale("B5:B9", "$B$9")), &[delete], &[]),
            scale("B4:B8", "$B$8")
        );
    }
}
