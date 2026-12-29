//! What the cells a deletion takes out of a document held beyond the
//! original, kept in mappings.yml with the operation (`deleted_values`) for as
//! long as it is pending: the values given to empty cells, those of inserted
//! rows and columns, the formulas and the fonts edited. Taken back, the
//! deletion gives the original's cells back from the extraction and these from
//! here, so the cells hold again what they held, however they came to.
use super::elements::GridValue;
use super::sheet_edit::rejection;
use super::*;
use crate::extraction::Sheet;
use foldhash::{HashMap, HashSet};

/// The list of mappings.yml that keeps them.
pub(super) const LIST: &str = "deleted_values";

/// What the values `gone` of a page (`page_id`, laid out by `layout`, with
/// the font table `fonts`) hold beyond the original: each with the address
/// of its cell in the `source` sheet, none for a cell an operation inserts.
/// Those the extraction gives back as they are are left out. Refused where an
/// insertion among the operations `recorded` (`insertions` their structural
/// ones) copies a font edited in one of them: fonts are written to the cells
/// that are left, and the cells inserted would lose it.
pub(super) fn beyond_original<'g>(
    fonts: &Value,
    (page_id, layout): (&str, &LayoutSheet),
    source: &Sheet,
    (recorded, insertions): (&[Value], &[excel::StructuralOperation]),
    gone: impl IntoIterator<Item = (&'g GridValue, Option<&'g str>)>,
) -> Result<Vec<Value>> {
    let copied = CopiedFonts::new(string(&source["name"])?, recorded, insertions)?;
    let cells: HashMap<&str, Cell<'_>> = source.cells.iter().map(|c| (c.address(), c)).collect();
    let mut shapes = None;
    let mut formulas = None;
    let mut kept = vec![];
    for (held, cell) in gone {
        let font = elements::indexed_font(fonts, held.font)?;
        let cell = cell.and_then(|cell| cells.get(cell));
        let (mut value, same, font_then) = match &*held.block {
            "shapes" => {
                let shapes = match &shapes {
                    Some(shapes) => shapes,
                    None => shapes.insert(
                        super::mapping::shape_texts(&source.fields)?
                            .into_iter()
                            .collect::<HashMap<_, _>>(),
                    ),
                };
                let drawing = shapes.get(&*held.row);
                (
                    json!({"shape":&*held.row,"text":held.value}),
                    drawing.is_some_and(|drawing| drawing["text"] == held.value),
                    drawing.map_or(&Value::Null, |drawing| &drawing["font"]),
                )
            }
            "formulas" => {
                let places = match &formulas {
                    Some(places) => places,
                    None => formulas.insert(identity::sheet_formula_places(page_id, layout)?),
                };
                let (row, column, written_after) = places
                    .get(&*held.row)
                    .with_context(|| format!("formula {} has no cell", &*held.row))?;
                let mut value = json!({"row":row,"column":column,"formula":held.value});
                if let Some(frame) = written_after {
                    value["written_after"] = json!(frame);
                }
                let formula = cell.and_then(|cell| cell.formula());
                (
                    value,
                    written_after.is_none()
                        && formula.is_some_and(|formula| {
                            held.value.as_str().and_then(|text| text.strip_prefix('='))
                                == Some(formula)
                        }),
                    match cell {
                        Some(cell) => crate::extraction::font(source, *cell)?,
                        None => &Value::Null,
                    },
                )
            }
            _ => {
                // The cached result of a formula is not the content's.
                if cell.is_some_and(|cell| cell.kind() == CellKind::Formula) {
                    continue;
                }
                (
                    json!({"row":&*held.row,"column":&*held.column,"value":held.value}),
                    cell.is_some_and(|cell| cell.value().to_json() == held.value),
                    match cell {
                        Some(cell) => crate::extraction::font(source, *cell)?,
                        None => &Value::Null,
                    },
                )
            }
        };
        let font_same = font == font_then || font.is_null();
        if same && font_same {
            continue;
        }
        if !font_same {
            if let Some(cell) = cell {
                copied.ensure_not(cell.address(), font_then, font)?;
            }
            value["font"] = font.clone();
        }
        kept.push(value);
    }
    Ok(kept)
}

/// What the page (`page_id`, laid out by `layout`) of the `source` sheet
/// holds beyond the original in the original's own cells and shapes, as
/// [`beyond_original`] gives it, each under the keys of its place in the
/// original: the sheet comes back without its `operations`. Left out is what
/// needs those: the cells they insert, and the formulas written after one.
pub(super) fn of_sheet(
    page: &elements::GridPage,
    (page_id, layout): (&str, &LayoutSheet),
    source: &Sheet,
    operations: &[excel::StructuralOperation],
) -> Result<Vec<Value>> {
    let sheet = string(&source["name"])?;
    let formulas = identity::sheet_formula_places(page_id, layout)?;
    let shapes: HashSet<String> = super::mapping::shape_texts(&source.fields)?
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    let shifted = operations.iter().any(|o| o.sheet == sheet && !o.whole());
    let mut held = vec![];
    // Where the original has the cells shifted since, by their keys now.
    let mut origins: HashMap<(&str, &str), (u32, u32)> = HashMap::default();
    for value in &page.values {
        let (row, column) = match &*value.block {
            "shapes" => {
                if shapes.contains(&*value.row) {
                    held.push((value, None));
                }
                continue;
            }
            "table-1" => (&*value.row, &*value.column),
            "formulas" => match formulas.get(&*value.row) {
                Some((row, column, None)) => (row.as_str(), column.as_str()),
                _ => continue,
            },
            _ => continue,
        };
        let origin = if shifted {
            match super::mapping::shown_origin(sheet, row, column, operations)? {
                Some(excel::Origin::Original(address)) => Some(excel::coordinate(&address)?),
                _ => None,
            }
        } else {
            excel::original_line(column, false).zip(excel::original_line(row, true))
        };
        let Some((x, y)) = origin else {
            continue;
        };
        if shifted {
            origins.insert((row, column), (x, y));
        }
        held.push((value, Some(format!("{}{y}", excel::column_name(x)?))));
    }
    let gone = held.iter().map(|(value, cell)| (*value, cell.as_deref()));
    let mut kept = beyond_original(
        &page.font_table,
        (page_id, layout),
        source,
        (&[], &[]),
        gone,
    )?;
    for value in &mut kept {
        let place = value["row"].as_str().zip(value["column"].as_str());
        if let Some(&(x, y)) = place.and_then(|place| origins.get(&place)) {
            value["row"] = json!(format!("r{y}"));
            value["column"] = json!(excel::column_name(x)?);
        }
    }
    Ok(kept)
}

/// The insertions recorded that copy the format of cells of `sheet`.
struct CopiedFonts<'a> {
    sheet: &'a str,
    uses: excel::FormatUses<'a>,
    /// The rows of a text document copied with the fonts of their characters.
    characters: HashMap<u64, &'a str>,
}

impl<'a> CopiedFonts<'a> {
    fn new(
        sheet: &'a str,
        recorded: &'a [Value],
        insertions: &'a [excel::StructuralOperation],
    ) -> Result<Self> {
        let characters = recorded.iter().filter(|operation| {
            operation["character_fonts"] == true && operation["sheet"] == sheet
        });
        Ok(Self {
            sheet,
            uses: excel::FormatUses::new(insertions, &[])?,
            characters: characters
                .filter_map(|o| Some((o["style_from"].as_u64()?, o["id"].as_str()?)))
                .collect(),
        })
    }

    /// Refuses where the font `now` of the original cell `address`, which has
    /// `then` in the original, is copied.
    fn ensure_not(&self, address: &str, then: &Value, now: &Value) -> Result<()> {
        let whole = |font: &Value| {
            let mut font = font.clone();
            if let Some(fields) = font.as_object_mut() {
                fields.remove("ranges");
            }
            font
        };
        let row = u64::from(excel::coordinate(address)?.1);
        let operation = if whole(then) != whole(now) {
            self.uses.first(self.sheet, address, true)?
        } else {
            None
        };
        let characters = now["ranges"].as_array().is_some_and(|r| !r.is_empty());
        let Some(operation) =
            operation.or_else(|| self.characters.get(&row).copied().filter(|_| characters))
        else {
            return Ok(());
        };
        let sheet = self.sheet;
        Err(rejection(
            "structural_edit_unsupported",
            format!(
                "{sheet}!{address} (as the original numbers it) was given a font that is not in the original yet, and the operation {operation}, recorded before, copies it: with the cell deleted, the cells inserted would lose the font. Write the document to the original first (documents export, then documents apply), then delete the cell"
            ),
        ))
    }
}

/// Keeps `values`, which the deletion `operation` took out of `sheet`, in
/// `mappings`.
pub(super) fn keep(mappings: &mut Value, operation: &str, sheet: &str, values: Vec<Value>) {
    if values.is_empty() {
        return;
    }
    let record = json!({"operation":operation,"sheet":sheet,"values":values});
    match mappings[LIST].as_array_mut() {
        Some(records) => records.push(record),
        None => mappings[LIST] = json!([record]),
    }
}

/// The keys of the rows and columns of the cells the deletions of `sheet`
/// keep values of: they come back there.
pub(super) fn places<'m>(
    mappings: &'m Value,
    sheet: &str,
) -> impl Iterator<Item = (&'m str, &'m str)> {
    mappings[LIST]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |record| record["sheet"] == sheet)
        .flat_map(|record| record["values"].as_array().into_iter().flatten())
        .filter_map(|value| Some((value["row"].as_str()?, value["column"].as_str()?)))
}

/// The values `mappings` keeps of the deletion `operation`.
pub(super) fn of<'m>(mappings: &'m Value, operation: &str) -> &'m [Value] {
    mappings[LIST]
        .as_array()
        .into_iter()
        .flatten()
        .find(|record| record["operation"] == operation)
        .and_then(|record| record["values"].as_array())
        .map_or(&[], Vec::as_slice)
}

/// The deletions `mappings` keeps formulas of that are written as the cells
/// stand after an operation `after` holds for, with the sheet of each.
pub(super) fn written_after(mappings: &Value, after: impl Fn(&str) -> bool) -> Vec<(&str, &str)> {
    mappings[LIST]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| {
            let values = record["values"].as_array().into_iter().flatten();
            values
                .filter_map(|value| value["written_after"].as_str())
                .any(&after)
        })
        .filter_map(|record| Some((record["operation"].as_str()?, record["sheet"].as_str()?)))
        .collect()
}

/// Leaves out of `mappings` what is kept of deletions no longer among its
/// operations.
pub(super) fn drop_done(mappings: &mut serde_json::Map<String, Value>) {
    let Some(mut records) = mappings.remove(LIST) else {
        return;
    };
    if let Some(records) = records.as_array_mut() {
        let pending: HashSet<&str> = mappings
            .get("operations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|operation| operation["id"].as_str())
            .collect();
        records.retain(|record| {
            record["operation"]
                .as_str()
                .is_some_and(|operation| pending.contains(operation))
        });
    }
    mappings.insert(LIST.to_owned(), records);
}

/// Leaves the content `page` without a value in the row and the column with
/// the keys `row` and `column`.
fn clear(page: &mut Value, row: &str, column: &str) {
    let Some(rows) = page
        .pointer_mut("/blocks/table-1/rows")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if let Some(cells) = rows.get_mut(row).and_then(Value::as_object_mut) {
        cells.remove(column);
        if cells.is_empty() {
            rows.remove(row);
        }
    }
}

/// What cells are given again on a page ([`Given::write`]): a value, or a
/// formula with the operation it is written after.
#[derive(Default)]
pub(super) struct Given {
    /// By the keys of the row and the column: the value, or none for a cell
    /// that holds nothing in the original either.
    pub(super) values: Vec<((String, String), Option<Value>)>,
    pub(super) formulas: Vec<((String, String), Value, Option<String>)>,
}

impl Given {
    /// Writes them into the content `page` of `sheet` (page `page_id` of
    /// `layout`) as the `operations` leave its rows and columns: a cell given
    /// a value holds no formula, and the other way round. Gives the IDs of
    /// the cells of the original's rows and columns the page held nothing for,
    /// which belong to the tables around them ([`elements::adopt_cells`]).
    pub(super) fn write(
        self,
        page: &mut Value,
        layout: &mut Layout,
        page_id: &str,
        (sheet, operations): (&str, &[excel::StructuralOperation]),
    ) -> Result<Vec<String>> {
        let mut adopted = vec![];
        let mut identified = vec![];
        {
            let sheet_layout = layout.sheet_mut(page_id)?;
            let mut lines = identity::KeyLines::new(sheet_layout);
            let places = self
                .values
                .iter()
                .map(|(place, _)| place)
                .chain(self.formulas.iter().map(|(place, _, _)| place));
            for (row, column) in places {
                let mut identity = |axis: &str, key: &str, rows: bool| -> Result<String> {
                    if let Some(identity) = lines.get(axis, key) {
                        return Ok(identity.to_owned());
                    }
                    let position = excel::key_position(sheet, key, operations, rows)
                        .with_context(|| format!("{key} is no row or column of {sheet}"))?;
                    Ok(lines.line(sheet_layout, axis, key, position))
                };
                let row_id = identity("rows", row, true)?;
                let column_id = identity("columns", column, false)?;
                let held = {
                    let blocks = &page["blocks"];
                    let formula = identity::formula_name(page_id, row, column);
                    !blocks["table-1"]["rows"][row][column].is_null()
                        || !blocks["formulas"]["rows"][&formula].is_null()
                };
                if !row.contains('-') && !column.contains('-') && !held {
                    adopted.push(elements::cell_id(&row_id, &column_id));
                }
                identified.push((row_id, column_id));
            }
        }
        let title = |page: &mut Value, block: &str, title: &str| {
            if page["blocks"][block]["title"].is_null() {
                page["blocks"][block]["title"] = json!(title);
            }
        };
        let valued = self.values.len();
        let mut dropped = vec![];
        for ((row, column), value) in self.values {
            let key = identity::formula_name(page_id, &row, &column);
            if let Some(formulas) = page
                .pointer_mut("/blocks/formulas/rows")
                .and_then(Value::as_object_mut)
                && formulas.remove(&key).is_some()
            {
                dropped.push(key);
            }
            match value {
                Some(value) => {
                    page["blocks"]["table-1"]["rows"][&row][&column] = value;
                    title(page, "table-1", "本文");
                }
                None => clear(page, &row, &column),
            }
        }
        identity::drop_formulas(layout, page_id, dropped.iter().map(String::as_str))?;
        identity::add_formulas(
            layout,
            page_id,
            identified[valued..]
                .iter()
                .map(|(row, column)| (row.as_str(), column.as_str())),
        )?;
        let mut frames = vec![];
        for ((row, column), formula, written_after) in self.formulas {
            let key = identity::formula_name(page_id, &row, &column);
            clear(page, &row, &column);
            page["blocks"]["formulas"]["rows"][&key]["formula"] = formula;
            title(page, "formulas", "数式原文");
            frames.push((key, written_after));
        }
        identity::frame_formulas(
            layout,
            page_id,
            frames
                .iter()
                .map(|(key, frame)| (key.as_str(), frame.as_deref())),
        )?;
        Ok(adopted)
    }
}

/// Gives the cells a deletion taken back restored what they held beyond the
/// original (`values`, see [`beyond_original`]), as [`Given::write`] does.
pub(super) fn give_back(
    values: &[Value],
    page: &mut Value,
    layout: &mut Layout,
    page_id: &str,
    operated: (&str, &[excel::StructuralOperation]),
) -> Result<Vec<String>> {
    let mut given = Given::default();
    let mut fonts: Vec<(&str, String, &str, &Value)> = vec![];
    for value in values {
        let font = &value["font"];
        if let Some(shape) = value["shape"].as_str() {
            page["blocks"]["shapes"]["rows"][shape]["text"] = value["text"].clone();
            fonts.push(("shapes", shape.to_owned(), "text", font));
            continue;
        }
        let (row, column) = (string(&value["row"])?, string(&value["column"])?);
        let place = (row.to_owned(), column.to_owned());
        if value.get("formula").is_some() {
            let written_after = value["written_after"].as_str().map(str::to_owned);
            let formula = value["formula"].clone();
            given.formulas.push((place, formula, written_after));
            let key = identity::formula_name(page_id, row, column);
            fonts.push(("formulas", key, "formula", font));
        } else {
            given.values.push((place, Some(value["value"].clone())));
            fonts.push(("table-1", row.to_owned(), column, font));
        }
    }
    let adopted = given.write(page, layout, page_id, operated)?;
    for (block, row, column, font) in fonts {
        if !font.is_null() {
            elements::set_grid_font(page, block, &row, column, font.clone());
        }
    }
    Ok(adopted)
}
