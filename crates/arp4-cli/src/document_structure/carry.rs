//! Carries an interpretation onto a new version of its original. `documents
//! apply` knows every row and column operation it wrote with its position and
//! count; for an original edited outside ARP, the operations come from
//! aligning the two extractions. Cells, their IDs and header links move with
//! them, rows or columns inserted into a table take the shape of their style
//! row or neighbour, and readings of drawings and images follow what they
//! show. The result is recorded as corrections of the new extraction, so
//! replay reproduces it.
use super::corrections::SourceCell;
use super::*;
use crate::excel::{MergeState, Merges, StructuralOperation};
use anyhow::bail;

/// A cell being carried: its interpretation, the address it had in the old
/// extraction (none for a cell an insertion added) and, while it moves, the
/// same fields the interpretation keeps.
struct Carried {
    value: Value,
    origin: Option<String>,
}

fn referenced_regions<'a>(elements: &'a [Value], visuals: &'a [Value]) -> BTreeSet<&'a str> {
    elements
        .iter()
        .chain(visuals.iter())
        .flat_map(|item| item["evidence"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect()
}

#[cfg(test)]
mod visual_performance_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore = "manual performance measurement"]
    fn benchmark_carry_visuals() {
        let drawings: Vec<_> = (0..800)
            .map(|i| json!({"kind":"picture","text":format!("picture {i}")}))
            .collect();
        let before = crate::extraction::sample(
            json!({"source":{"path":"docs/images.xlsx"},"sheets":[{"name":"S","drawings":drawings}],"assets":[]}),
        );
        let structure = json!({"visuals":policy::visuals(&before).unwrap()});
        let mut elapsed = Vec::new();
        for _ in 0..5 {
            let mut reasons = Vec::new();
            let mut affected = Vec::new();
            let started = Instant::now();
            let carried =
                carry_visuals(&structure, &before, &before, &mut reasons, &mut affected).unwrap();
            elapsed.push(started.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(carried.len(), 800);
            assert!(reasons.is_empty() && affected.is_empty());
        }
        elapsed.sort_by(f64::total_cmp);
        eprintln!("carry_visuals_median_ms={:.2}", elapsed[2]);
    }

    #[test]
    #[ignore = "manual performance measurement"]
    fn benchmark_region_references() {
        let elements: Vec<_> = (0..1000)
            .map(|i| json!({"evidence":[format!("region-{i}")]}))
            .collect();
        let visuals: Vec<Value> = vec![];
        let ids: Vec<_> = (0..1000).map(|i| format!("region-{i}")).collect();
        let mut scanned = Vec::new();
        let mut indexed = Vec::new();
        for _ in 0..5 {
            let now = Instant::now();
            let old: Vec<_> = ids
                .iter()
                .map(|id| {
                    elements.iter().any(|element| {
                        element["evidence"]
                            .as_array()
                            .is_some_and(|e| e.contains(&json!(id)))
                    })
                })
                .collect();
            scanned.push(now.elapsed().as_secs_f64() * 1000.0);
            let now = Instant::now();
            let references = referenced_regions(&elements, &visuals);
            let new: Vec<_> = ids
                .iter()
                .map(|id| references.contains(id.as_str()))
                .collect();
            indexed.push(now.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(old, new);
        }
        scanned.sort_by(f64::total_cmp);
        indexed.sort_by(f64::total_cmp);
        eprintln!(
            "regions_scan_ms={:.2} indexed_ms={:.2}",
            scanned[2], indexed[2]
        );
    }

    #[test]
    #[ignore = "manual performance measurement"]
    fn benchmark_carry_hotspots() {
        use std::hint::black_box;
        let cell = |column: u32, row: u32| {
            let address = format!("{}{row}", crate::excel::column_name(column).unwrap());
            json!({"id":format!("s1-{address}"),"address":address,"value":"v",
                "role":"data","headers":["s1-A1"],"text_state":"read"})
        };
        let values: Vec<_> = (1..=2_000)
            .flat_map(|row| (1..=10).map(move |column| cell(column, row)))
            .collect();
        let extraction = crate::extraction::sample(json!({"sheets":[{"name":"S","cells":values
            .iter()
            .map(|value| json!({"address":value["address"],"value":value["value"]}))
            .collect::<Vec<_>>()}]}));
        let sheet = &extraction.sheets[0];
        let indexed_cells: BTreeMap<_, _> = sheet
            .cells
            .iter()
            .map(|cell| (("S".to_owned(), cell.address().to_string()), (sheet, cell)))
            .collect();
        let started = Instant::now();
        let coordinate_cells = coordinate_cells(&indexed_cells).unwrap();
        for row in (1..=1_000).step_by(10) {
            let shown = format!("A{row}:J{}", row + 9);
            black_box(moved_range("S", &shown, &[], &coordinate_cells, &coordinate_cells).unwrap());
        }
        eprintln!(
            "region_100_ms={:.2}",
            started.elapsed().as_secs_f64() * 1000.0
        );

        let existing = (1..=200)
            .flat_map(|row| {
                (1..=if row == 1 || row == 200 { 10 } else { 9 }).map(move |column| Carried {
                    value: cell(column, row),
                    origin: None,
                })
            })
            .collect();
        let mut elements = vec![Element {
            value: json!({"id":"table","kind":"table","sheet":"S"}),
            cells: existing,
        }];
        let inferred: Vec<_> = (2..200)
            .map(|row| json!({"kind":"text","sheet":"S","cells":[cell(10,row)]}))
            .collect();
        let mut owned = elements[0]
            .cells
            .iter()
            .map(|cell| {
                (
                    "S".to_owned(),
                    string(&cell.value["address"]).unwrap().to_owned(),
                )
            })
            .collect();
        let started = Instant::now();
        black_box(join_new_cells(&mut elements, &inferred, &mut owned).unwrap());
        eprintln!(
            "join_198_ms={:.2}",
            started.elapsed().as_secs_f64() * 1000.0
        );

        let mut element = Element {
            value: json!({"id":"table","kind":"table","sheet":"S"}),
            cells: (1..=200)
                .flat_map(|row| {
                    (1..=10).map(move |column| Carried {
                        value: cell(column, row),
                        origin: None,
                    })
                })
                .collect(),
        };
        let empty = json!([]);
        let merges = Merges::new(&empty).unwrap();
        let started = Instant::now();
        extend(&mut element, "s1-", true, (200, 1), 201, 10, &merges).unwrap();
        black_box(&element);
        eprintln!(
            "extend_100_ms={:.2}",
            started.elapsed().as_secs_f64() * 1000.0
        );

        let header = "s1-J200";
        let started = Instant::now();
        for _ in 0..1_000 {
            black_box(
                element
                    .cells
                    .iter()
                    .find(|cell| cell.value["id"] == header)
                    .unwrap(),
            );
        }
        eprintln!(
            "header_linear_1000_ms={:.2}",
            started.elapsed().as_secs_f64() * 1000.0
        );
        let started = Instant::now();
        let by_id: BTreeMap<_, _> = element
            .cells
            .iter()
            .enumerate()
            .map(|(index, cell)| (string(&cell.value["id"]).unwrap(), index))
            .collect();
        for _ in 0..1_000 {
            black_box(&element.cells[*by_id.get(header).unwrap()]);
        }
        eprintln!(
            "header_indexed_1000_ms={:.2}",
            started.elapsed().as_secs_f64() * 1000.0
        );

        let sheet = json!({"name":"S","merges":(1..=100)
            .map(|row| format!("A{row}:B{row}")).collect::<Vec<_>>()});
        let operations: Vec<_> = (0..100)
            .map(|i| StructuralOperation {
                id: format!("op{i}"),
                sheet: "S".to_owned(),
                kind: crate::excel::OperationKind::InsertRows,
                at: 101 + i,
                count: 1,
                style_from: None,
                style_rows: 1,
                merges: false,
                vba_unchanged: false,
                band: None,
            })
            .collect();
        let started = Instant::now();
        let mut state = MergeState::new(&sheet).unwrap();
        for operation in &operations {
            state.apply(operation).unwrap();
            black_box(state.visible().unwrap());
        }
        eprintln!(
            "merges_100_ms={:.2}",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

struct Element {
    value: Value,
    cells: Vec<Carried>,
}

fn point(cell: &Value) -> Result<(u32, u32)> {
    crate::excel::coordinate(string(&cell["address"])?)
}

fn line((column, row): (u32, u32), rows: bool) -> u32 {
    if rows { row } else { column }
}

fn across((column, row): (u32, u32), rows: bool) -> u32 {
    if rows { column } else { row }
}

fn address(line: u32, across: u32, rows: bool) -> Result<String> {
    let (column, row) = if rows { (across, line) } else { (line, across) };
    Ok(format!("{}{row}", crate::excel::column_name(column)?))
}

/// An extraction cell's content, with its font and style in place and without
/// the position its ID and address hold.
fn content((sheet, cell): SourceCell<'_>) -> Result<Value> {
    let mut content = crate::extraction::cell(sheet, cell)?;
    if let Some(fields) = content.as_object_mut() {
        fields.remove("id");
        fields.remove("address");
    }
    Ok(content)
}

/// The cells of each sheet by address, with the sheet they are on.
fn sheet_cells(extraction: &Extraction) -> Result<BTreeMap<(String, String), SourceCell<'_>>> {
    let mut cells = BTreeMap::new();
    for sheet in &extraction.sheets {
        let name = string(&sheet["name"])?;
        for cell in &sheet.cells {
            cells.insert((name.to_owned(), cell.address().to_string()), (sheet, cell));
        }
    }
    Ok(cells)
}

/// A numeric index for checking image regions without parsing and scanning all
/// extraction cells for each region.
type CoordinateCells<'a> = BTreeMap<String, BTreeMap<(u32, u32), SourceCell<'a>>>;

fn coordinate_cells<'a>(
    cells: &BTreeMap<(String, String), SourceCell<'a>>,
) -> Result<CoordinateCells<'a>> {
    let mut indexed: CoordinateCells<'a> = BTreeMap::new();
    for ((sheet, address), cell) in cells {
        let (column, row) = crate::excel::coordinate(address)?;
        indexed
            .entry(sheet.clone())
            .or_default()
            .insert((row, column), *cell);
    }
    Ok(indexed)
}

/// Carries `structure`, the interpretation of `before`, onto `after`, the
/// extraction of the original changed by `operations`. Returns the correction
/// journal for `after` and the record of what was carried.
pub(super) fn carry(
    root: &Path,
    structure: &Structure,
    before: &Extraction,
    after: &Extraction,
    operations: &[StructuralOperation],
    carrier: Carrier,
    axes: &super::grid::Axes,
) -> Result<(Value, Value)> {
    let names: Vec<&str> = before
        .sheets
        .iter()
        .map(|s| s["name"].as_str().unwrap_or(""))
        .collect();
    let after_names: Vec<&str> = after
        .sheets
        .iter()
        .map(|s| s["name"].as_str().unwrap_or(""))
        .collect();
    ensure!(names == after_names, "the sheets changed");
    // Carried as JSON: an interpretation is carried only onto a changed
    // original, as apply and a re-import of an edited original do.
    let structure = &structure.to_value();
    let reviewed = structure["review"]["status"] == "accepted"
        && structure["review"]["content_hash"] == json_content_hash(structure);
    let mut reasons: Vec<String> = vec![];
    let mut moved = 0usize;
    let mut changed = 0usize;
    // What happened to each element's cells, by element ID and kind of change.
    let mut effects: Effects = BTreeMap::new();
    let mut affected: Vec<Value> = vec![];

    let mut elements: Vec<Element> = array(&structure["elements"])?
        .iter()
        .map(|element| {
            let mut value = element.clone();
            let cells = value["cells"]
                .as_array_mut()
                .map(std::mem::take)
                .unwrap_or_default()
                .into_iter()
                .map(|cell| Carried {
                    origin: cell["address"].as_str().map(str::to_owned),
                    value: cell,
                })
                .collect();
            Element { value, cells }
        })
        .collect();

    move_cells(
        &mut elements,
        &names,
        before,
        operations,
        &mut effects,
        &mut moved,
    )?;
    // Settle every carried cell against the new extraction. A cell whose value
    // changed keeps its place in the element; whether it holds text is read
    // from the new value, as the parser reads any cell, unless a reader had
    // found it unreadable or left it unexamined.
    let before_cells = sheet_cells(before)?;
    let after_cells = sheet_cells(after)?;
    let mut owned = BTreeSet::new();
    for element in &mut elements {
        let sheet = string(&element.value["sheet"])?.to_owned();
        let element_id = string(&element.value["id"])?.to_owned();
        let mut dropped = BTreeSet::new();
        let mut settled = Vec::with_capacity(element.cells.len());
        for mut cell in std::mem::take(&mut element.cells) {
            let key = (sheet.clone(), string(&cell.value["address"])?.to_owned());
            let id = string(&cell.value["id"])?.to_owned();
            let now = after_cells.get(&key);
            match &cell.origin {
                None => {
                    let Some(now) = now else {
                        dropped.insert(id);
                        continue;
                    };
                    cell.value["text_state"] = json!(corrections::text_state(Some(now.1)));
                    effect(&mut effects, &element_id, "added", &id);
                }
                Some(origin) => {
                    let then = before_cells.get(&(sheet.clone(), origin.clone()));
                    match (then, now) {
                        (None, None) => {}
                        (Some(&then), Some(&now)) if content(then)? == content(now)? => {}
                        (Some(_), None) => {
                            effect(&mut effects, &element_id, "changed", &id);
                            changed += 1;
                            dropped.insert(id);
                            continue;
                        }
                        (_, Some(now)) => {
                            let examined = ["read", "empty"]
                                .contains(&cell.value["text_state"].as_str().unwrap_or(""));
                            cell.value["text_state"] = if examined {
                                json!(corrections::text_state(Some(now.1)))
                            } else {
                                json!("not_examined")
                            };
                            effect(&mut effects, &element_id, "changed", &id);
                            changed += 1;
                        }
                    }
                }
            }
            owned.insert(key);
            settled.push(cell);
        }
        for cell in &mut settled {
            relink(&mut cell.value, &BTreeMap::new(), &dropped)?;
        }
        element.cells = settled;
    }
    // An element left without cells is removed with every cell it lost.
    for element in &elements {
        if element.cells.is_empty() {
            let id = string(&element.value["id"])?;
            let cells: BTreeSet<&String> = effects
                .get(id)
                .into_iter()
                .flat_map(|kinds| kinds.values().flatten())
                .collect();
            affected.push(json!({"kind":"element","id":id,"reason":"removed","cells":cells}));
        }
    }
    elements.retain(|element| !element.cells.is_empty());

    // New cells join the element around them, so a correction also holds
    // for what the new version adds inside it.
    // Inferred as replay infers it, and kept for the replay below.
    let after_hash = crate::extraction::hash(after)?;
    let inferred: Vec<Value> = super::inferred(root, after, &after_hash)?
        .elements
        .iter()
        .map(super::Element::to_value)
        .collect();
    let joined = join_new_cells(&mut elements, &inferred, &mut owned)?;
    if !joined.is_empty() {
        reasons.push(format!(
            "{} new cells joined the elements around them with the roles of their neighbours; check them",
            joined.len()
        ));
    }
    for (element, cell) in joined {
        effect(&mut effects, &element, "added", &cell);
    }
    let kept_ids: BTreeSet<String> = elements
        .iter()
        .map(|element| string(&element.value["id"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    for (id, kinds) in &effects {
        if !kept_ids.contains(id) {
            continue;
        }
        for (reason, cells) in kinds {
            let mut item = json!({"kind":"element","id":id,"reason":reason});
            if *reason != "moved" {
                item["cells"] = json!(cells);
            }
            affected.push(item);
        }
    }
    let mut carried: Vec<Value> = elements
        .into_iter()
        .map(|mut element| {
            let mut cells: Vec<Value> = element.cells.into_iter().map(|cell| cell.value).collect();
            // A link copied onto a new line can reach a cell that is no header there.
            let headers: BTreeSet<String> = cells
                .iter()
                .filter(|cell| cell["role"] == "row_header" || cell["role"] == "column_header")
                .map(|cell| cell["id"].as_str().unwrap_or("").to_owned())
                .collect();
            for cell in &mut cells {
                let id = cell["id"].as_str().unwrap_or("").to_owned();
                if let Some(links) = cell["headers"].as_array_mut() {
                    links.retain(|link| {
                        link.as_str()
                            .is_some_and(|link| link != id && headers.contains(link))
                    });
                }
            }
            // Cells stay in reading order, as inference lists them.
            cells.sort_by_key(|cell| {
                point(cell)
                    .map(|(column, row)| (row, column))
                    .unwrap_or_default()
            });
            element.value["cells"] = json!(cells);
            if let Some(descriptions) = element
                .value
                .get_mut("descriptions")
                .and_then(Value::as_array_mut)
            {
                descriptions.retain(|id| id.as_str().is_some_and(|id| kept_ids.contains(id)));
                if descriptions.is_empty() {
                    element
                        .value
                        .as_object_mut()
                        .unwrap()
                        .remove("descriptions");
                }
            }
            element.value
        })
        .collect();

    // Cells no carried element holds take the parser's hypothesis, as a
    // re-import does, and need review.
    let leftover: BTreeSet<(String, String)> = after_cells
        .keys()
        .filter(|key| !owned.contains(*key))
        .cloned()
        .collect();
    if !leftover.is_empty() {
        reasons.push(format!(
            "{} new cells lie outside the carried elements and take the parser's hypothesis",
            leftover.len()
        ));
        let mut used: HashSet<Box<str>> = kept_ids.iter().map(|id| id.as_str().into()).collect();
        let mut renamed: BTreeMap<String, Value> = BTreeMap::new();
        let mut fresh = vec![];
        for mut element in inferred {
            let sheet = string(&element["sheet"])?.to_owned();
            element["cells"].as_array_mut().unwrap().retain(|cell| {
                leftover.contains(&(
                    sheet.clone(),
                    cell["address"].as_str().unwrap_or("").to_owned(),
                ))
            });
            if element["cells"].as_array().unwrap().is_empty() {
                continue;
            }
            let local: BTreeSet<String> = element["cells"]
                .as_array()
                .unwrap()
                .iter()
                .map(|cell| cell["id"].as_str().unwrap_or("").to_owned())
                .collect();
            for cell in element["cells"].as_array_mut().unwrap() {
                cell["headers"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|header| local.contains(header.as_str().unwrap_or("")));
            }
            let inferred_id = string(&element["id"])?.to_owned();
            element["id"] = json!(rebase::fresh_id(&mut used, &inferred_id));
            renamed.insert(inferred_id, element["id"].clone());
            affected.push(
                json!({"kind":"element","id":element["id"],"reason":"inferred","cells":local}),
            );
            fresh.push(element);
        }
        // A parser table nested in another parser table follows that table's new ID.
        for mut element in fresh {
            if let Some(parent) = element.get_mut("parent")
                && let Some(id) = parent["element"].as_str().and_then(|id| renamed.get(id))
            {
                parent["element"] = id.clone();
            }
            carried.push(element);
        }
    }
    let orphans = super::relations::prune_parents(&mut carried);
    if !orphans.is_empty() {
        reasons.push(format!(
            "{} tables lost the table they were nested in; check whether they still belong to another table",
            orphans.len()
        ));
    }
    for id in orphans {
        affected.push(json!({"kind":"element","id":id,"reason":"parent_removed"}));
    }

    // A reading of a drawing or an image belongs to what it shows. It follows
    // the drawing wherever it moved, even when drawings before it were added
    // or removed; one whose content changed is read again.
    let visuals = carry_visuals(structure, before, after, &mut reasons, &mut affected)?;

    // Image regions show the old version. One is still true where the
    // operations moved its range whole and left the cells it shows as they were.
    let referenced_regions = referenced_regions(&carried, &visuals);
    let source_regions = array(&structure["regions"])?;
    let (before_coordinates, after_coordinates) = if source_regions.is_empty() {
        (BTreeMap::new(), BTreeMap::new())
    } else {
        (
            coordinate_cells(&before_cells)?,
            coordinate_cells(&after_cells)?,
        )
    };
    let mut regions = vec![];
    for region in source_regions {
        let id = string(&region["id"])?;
        let used = referenced_regions.contains(id);
        // An image of a visual not on a sheet shows that picture, so it holds
        // for as long as the visual citing it is carried with its reading.
        if region.get("sheet").is_none() {
            if used {
                let mut region = region.clone();
                region["source_sha256"] = after["source"]["sha256"].clone();
                regions.push(region);
            } else {
                affected.push(json!({"kind":"region","id":id,"reason":"removed"}));
            }
            continue;
        }
        let moved_to = moved_range(
            string(&region["sheet"])?,
            string(&region["range"])?,
            operations,
            &before_coordinates,
            &after_coordinates,
        )?;
        if let Some(range) = moved_to {
            let mut region = region.clone();
            region["range"] = json!(range);
            region["source_sha256"] = after["source"]["sha256"].clone();
            regions.push(region);
        } else if used {
            bail!("image region {id} shows cells that moved or changed; render it again");
        } else {
            affected.push(json!({"kind":"region","id":id,"reason":"removed"}));
        }
    }

    let order: BTreeMap<String, usize> = array(&structure["elements"])?
        .iter()
        .enumerate()
        .map(|(index, element)| Ok((string(&element["id"])?.to_owned(), index)))
        .collect::<Result<_>>()?;
    carried.sort_by_key(|element| {
        order
            .get(element["id"].as_str().unwrap_or(""))
            .copied()
            .unwrap_or(usize::MAX)
    });
    let mut result = json!({"schema_version":1,"document":after["document_id"],
        "source":{"path":after["source"]["path"],"sha256":after["source"]["sha256"]},
        "extraction_hash":after_hash,"regions":regions,"visuals":visuals,
        "review":{"status":"pending"}});
    result["elements"] = Value::Array(carried);
    if changed > 0 {
        reasons.push(format!(
            "{changed} cells changed in value; check that their elements still read them right"
        ));
    }
    // Recorded operations are facts; aligned ones are a reading of the two
    // versions, which a review confirms.
    if carrier == Carrier::Alignment && !operations.is_empty() {
        reasons.push(format!(
            "{} row or column insertions and deletions were found by aligning the two versions; check the moved elements",
            operations.len()
        ));
    }
    let review = if !reviewed {
        "not_reviewed"
    } else if reasons.is_empty() {
        let mut review = structure["review"].clone();
        review["content_hash"] = json!(json_content_hash(&result));
        result["review"] = review;
        "kept"
    } else {
        "pending"
    };
    let mut journal = corrections::record(root, after, &result, axes)?;
    let (replayed, _) = rebase::rebase(root, &journal, after, &after_hash, true, axes)?;
    ensure!(
        replayed.to_value() == result,
        "the carried interpretation does not replay from its corrections"
    );
    let ids: Vec<&str> = operations.iter().map(|o| o.id.as_str()).collect();
    let record = json!({"by":carrier.name(),"operations":ids,"moved":moved,"review":review,
        "reasons":reasons,"affected":affected});
    journal["carried"] = record.clone();
    corrections::validate_journal(&journal)?;
    Ok((journal, record))
}

/// What happened to each element's cells, by element ID and kind of change.
type Effects = BTreeMap<String, BTreeMap<&'static str, BTreeSet<String>>>;

/// The first and last (column, row) its cells cover, none for no cells.
fn extent(element: &Element) -> Result<Option<Corners>> {
    let mut found: Option<Corners> = None;
    for cell in &element.cells {
        let (column, row) = point(&cell.value)?;
        found = Some(match found {
            None => ((column, row), (column, row)),
            Some((low, high)) => (
                (low.0.min(column), low.1.min(row)),
                (high.0.max(column), high.1.max(row)),
            ),
        });
    }
    Ok(found)
}

/// The first and last line of `element` on the axis of `rows`, from its
/// range when `known`, read and kept otherwise.
fn lines_of(
    known: &mut Option<Option<Corners>>,
    element: &Element,
    rows: bool,
) -> Result<Option<(u32, u32)>> {
    let found = match *known {
        Some(found) => found,
        None => *known.insert(extent(element)?),
    };
    Ok(found.map(|(low, high)| (line(low, rows), line(high, rows))))
}

/// Moves the cells of `elements`, the interpretation of `before`, as
/// `operations` move their rows and columns, renaming the cells their
/// positions name and dropping those deleted, and extends tables with the
/// lines inserted into them.
fn move_cells(
    elements: &mut [Element],
    names: &[&str],
    before: &Extraction,
    operations: &[StructuralOperation],
    effects: &mut Effects,
    moved: &mut usize,
) -> Result<()> {
    let mut merge_states = before
        .sheets
        .iter()
        .map(|sheet| MergeState::new(&sheet.fields))
        .collect::<Result<Vec<_>>>()?;
    // The range each element covers, kept until an operation changes its
    // cells: most operations leave most elements where they are, and an
    // element ending before the lines an operation inserts or deletes is
    // passed over without reading its cells.
    let mut extents: Vec<Option<Option<Corners>>> = vec![None; elements.len()];
    for (index, operation) in operations.iter().enumerate() {
        let rows = operation.row_operation();
        let insert = operation.insertion();
        let (at, count) = (operation.at, operation.count);
        let sheet_index = names
            .iter()
            .position(|name| *name == operation.sheet)
            .context("operation sheet missing")?;
        let prefix = format!("s{}-", sheet_index + 1);
        merge_states[sheet_index].apply(operation)?;
        let merges = merge_states[sheet_index].visible()?;
        let merges = Merges::new(&merges)?;
        // The style row where the operation's own coordinates, those after the
        // operations before it, place it.
        let style_line = match operation.style_from {
            Some(row) => crate::excel::map_coordinate(
                &operation.sheet,
                &format!("A{row}"),
                &operations[..index],
            )?
            .map(|address| crate::excel::coordinate(&address).map(|(_, row)| row))
            .transpose()?,
            None => None,
        };
        // A table nested in another takes the new cells of its own columns
        // when it extends; its parent leaves those columns to it.
        let mut reserved: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
        for (number, element) in elements.iter().enumerate() {
            if !(insert
                && element.value["sheet"] == operation.sheet.as_str()
                && element.value["kind"] == "table")
            {
                continue;
            }
            let Some(parent) = element.value["parent"]["element"].as_str() else {
                continue;
            };
            // Only a table the insertion reaches can extend.
            let Some((first, last)) = lines_of(&mut extents[number], element, rows)? else {
                continue;
            };
            if !((at > first && at <= last) || (rows && at == last + 1)) {
                continue;
            }
            let positions: Vec<(u32, u32)> = element
                .cells
                .iter()
                .map(|cell| point(&cell.value))
                .collect::<Result<_>>()?;
            let style_in = style_line
                .is_some_and(|line_at| positions.iter().any(|p| line(*p, rows) == line_at));
            if (at > first && at <= last) || (rows && at == last + 1 && style_in) {
                reserved
                    .entry(parent.to_owned())
                    .or_default()
                    .extend(positions.iter().map(|p| across(*p, rows)));
            }
        }
        for (number, element) in elements.iter_mut().enumerate() {
            if element.value["sheet"] != operation.sheet.as_str() {
                continue;
            }
            let Some((first, last)) = lines_of(&mut extents[number], element, rows)? else {
                continue;
            };
            let table = element.value["kind"] == "table";
            // Before the lines, an element neither moves nor loses a cell,
            // and only a table the insertion follows takes new ones.
            if last < at && !(insert && table && rows && at == last + 1) {
                continue;
            }
            extents[number] = None;
            let element_id = string(&element.value["id"])?.to_owned();
            // The lines it held before the operation, for the line the new
            // ones copy.
            let lines: BTreeSet<u32> = if insert && table {
                element
                    .cells
                    .iter()
                    .map(|cell| point(&cell.value).map(|p| line(p, rows)))
                    .collect::<Result<_>>()?
            } else {
                BTreeSet::new()
            };
            let mut renamed = BTreeMap::new();
            let mut gone = BTreeSet::new();
            let mut kept = Vec::with_capacity(element.cells.len());
            for mut cell in std::mem::take(&mut element.cells) {
                let position = point(&cell.value)?;
                let old = line(position, rows);
                let new = if insert {
                    if old >= at { old + count } else { old }
                } else if (at..at + count).contains(&old) {
                    let id = string(&cell.value["id"])?.to_owned();
                    if cell.origin.is_some() {
                        effect(effects, &element_id, "removed", &id);
                    }
                    gone.insert(id);
                    continue;
                } else if old >= at + count {
                    old - count
                } else {
                    old
                };
                if new != old {
                    let old_address = string(&cell.value["address"])?.to_owned();
                    let new_address = address(new, across(position, rows), rows)?;
                    if cell.value["id"] == format!("{prefix}{old_address}").as_str() {
                        let id = format!("{prefix}{new_address}");
                        renamed.insert(format!("{prefix}{old_address}"), id.clone());
                        cell.value["id"] = json!(id);
                    }
                    cell.value["address"] = json!(new_address);
                    *moved += 1;
                    effects
                        .entry(element_id.clone())
                        .or_default()
                        .entry("moved")
                        .or_default();
                }
                kept.push(cell);
            }
            // Links to no renamed or removed cell stay; the settling below
            // drops their repeats as it does every cell's.
            if !renamed.is_empty() || !gone.is_empty() {
                for cell in &mut kept {
                    let untouched = cell.value["headers"].as_array().is_some_and(|links| {
                        links.iter().all(|link| {
                            link.as_str()
                                .is_some_and(|id| !renamed.contains_key(id) && !gone.contains(id))
                        })
                    });
                    if !untouched {
                        relink(&mut cell.value, &renamed, &gone)?;
                    }
                }
            }
            element.cells = kept;
            if !insert || !table {
                continue;
            }
            let style_in = style_line.is_some_and(|line| lines.contains(&line));
            let inside = at > first && at <= last;
            let below = rows && at == last + 1 && style_in;
            if !(inside || below) {
                continue;
            }
            // The line the new ones copy, where it stands after the insertion.
            let template = if rows && style_in {
                style_line.unwrap()
            } else if lines.contains(&(at - 1)) {
                at - 1
            } else {
                at
            };
            let template = if template >= at {
                template + count
            } else {
                template
            };
            let existing = element.cells.len();
            // Style rows a group of new rows takes in turn stand together.
            let height = if rows && style_in {
                operation.style_rows.max(1)
            } else {
                1
            };
            extend(
                element,
                &prefix,
                rows,
                (template, height),
                at,
                count,
                &merges,
            )?;
            if let Some(skip) = reserved.get(element.value["id"].as_str().unwrap_or("")) {
                let mut index = 0;
                let mut kept = Ok(());
                element.cells.retain(|cell| {
                    index += 1;
                    index <= existing
                        || match point(&cell.value) {
                            Ok(position) => !skip.contains(&across(position, rows)),
                            Err(error) => {
                                kept = Err(error);
                                true
                            }
                        }
                });
                kept?;
            }
        }
    }
    Ok(())
}

fn effect(effects: &mut Effects, element: &str, kind: &'static str, cell: &str) {
    effects
        .entry(element.to_owned())
        .or_default()
        .entry(kind)
        .or_default()
        .insert(cell.to_owned());
}

/// The top-left and bottom-right (column, row) of a range.
type Corners = ((u32, u32), (u32, u32));

/// Joins the new cells, which no carried element holds, to the element around
/// them and returns each as (element ID, cell ID). A group of cells the parser
/// forms with old cells of one element joins that element, so a table a
/// reader corrected to text takes a row added to it instead of becoming a
/// table again. Otherwise each cell joins the smallest element whose range
/// covers it, unless the parser finds its group a table of new cells only,
/// which is a new table and stays the parser's. A joined cell takes the role
/// of its nearest cell in the element, in its column above, else in its row
/// to the left, and the header links of that cell moved onto its own line.
fn join_new_cells(
    elements: &mut [Element],
    inferred: &[Value],
    owned: &mut BTreeSet<(String, String)>,
) -> Result<Vec<(String, String)>> {
    let mut owner: BTreeMap<(String, String), usize> = BTreeMap::new();
    // Each element's sheet and the corners of the range its cells cover.
    let mut ranges: BTreeMap<String, Vec<(Corners, u64, usize, u32)>> = BTreeMap::new();
    for (index, element) in elements.iter().enumerate() {
        let sheet = string(&element.value["sheet"])?.to_owned();
        let mut low = (u32::MAX, u32::MAX);
        let mut high = (0, 0);
        for cell in &element.cells {
            let (column, row) = point(&cell.value)?;
            low = (low.0.min(column), low.1.min(row));
            high = (high.0.max(column), high.1.max(row));
            owner.insert(
                (sheet.clone(), string(&cell.value["address"])?.to_owned()),
                index,
            );
        }
        if element.cells.is_empty() {
            continue;
        }
        let area = u64::from(high.0 - low.0 + 1) * u64::from(high.1 - low.1 + 1);
        ranges
            .entry(sheet)
            .or_default()
            .push(((low, high), area, index, 0));
    }
    for entries in ranges.values_mut() {
        entries.sort_unstable_by_key(|((low, _), _, _, _)| low.1);
        let mut reach = 0;
        for ((_, high), _, _, max_row) in entries {
            reach = reach.max(high.1);
            *max_row = reach;
        }
    }
    let around = |sheet: &str, (column, row): (u32, u32)| -> Option<usize> {
        let entries = ranges.get(sheet)?;
        let end = entries.partition_point(|((low, _), _, _, _)| low.1 <= row);
        let mut best: Option<(u64, usize)> = None;
        let mut tied = false;
        for ((low, high), area, index, _) in entries[..end]
            .iter()
            .rev()
            .take_while(|(_, _, _, reach)| *reach >= row)
        {
            if !(low.0..=high.0).contains(&column) || row > high.1 {
                continue;
            }
            match best {
                Some((smallest, _)) if *area > smallest => {}
                Some((smallest, _)) if *area == smallest => tied = true,
                _ => {
                    best = Some((*area, *index));
                    tied = false;
                }
            }
        }
        best.and_then(|(_, index)| (!tied).then_some(index))
    };
    // The new cells of each element, as the parser gives them.
    let mut joining: BTreeMap<usize, Vec<Value>> = BTreeMap::new();
    for group in inferred {
        let sheet = string(&group["sheet"])?;
        let mut owners = BTreeSet::new();
        let mut new = vec![];
        for cell in array(&group["cells"])? {
            let key = (sheet.to_owned(), string(&cell["address"])?.to_owned());
            match owner.get(&key) {
                Some(index) => {
                    owners.insert(*index);
                }
                None if !owned.contains(&key) => new.push(cell),
                None => {}
            }
        }
        if new.is_empty() {
            continue;
        }
        if owners.len() == 1 {
            let index = *owners.first().unwrap();
            joining
                .entry(index)
                .or_default()
                .extend(new.into_iter().cloned());
            continue;
        }
        if owners.is_empty() && group["kind"] == "table" {
            continue;
        }
        for cell in new {
            if let Some(index) = around(sheet, point(cell)?) {
                joining.entry(index).or_default().push(cell.clone());
            }
        }
    }

    let mut joined = vec![];
    for (index, mut cells) in joining {
        let element = &mut elements[index];
        let sheet = string(&element.value["sheet"])?.to_owned();
        let existing: Vec<Value> = element
            .cells
            .iter()
            .map(|cell| cell.value.clone())
            .collect();
        let points: Vec<(u32, u32)> = existing.iter().map(point).collect::<Result<_>>()?;
        let mut by_column: BTreeMap<u32, BTreeMap<u32, usize>> = BTreeMap::new();
        let mut by_row: BTreeMap<u32, BTreeMap<u32, usize>> = BTreeMap::new();
        for (index, &(column, row)) in points.iter().enumerate() {
            by_column.entry(column).or_default().insert(row, index);
            by_row.entry(row).or_default().insert(column, index);
        }
        cells.sort_by_key(|cell| point(cell).map(|(c, r)| (r, c)).unwrap_or_default());
        let first_at = first_cells(&points);
        // The nearest cell above in the column, else left in the row, else any.
        let template = |(column, row): (u32, u32)| -> usize {
            by_column
                .get(&column)
                .and_then(|rows| rows.range(..row).next_back().map(|(_, &index)| index))
                .or_else(|| {
                    by_row.get(&row).and_then(|columns| {
                        columns.range(..column).next_back().map(|(_, &index)| index)
                    })
                })
                .or_else(|| nearest(&first_at, (column, row)))
                .unwrap_or(0)
        };
        let mut added: Vec<(Value, usize)> = vec![];
        for cell in &cells {
            let from = template(point(cell)?);
            added.push((
                json!({"id":cell["id"],"address":cell["address"],"role":existing[from]["role"],
                    "headers":[],"text_state":cell["text_state"]}),
                from,
            ));
        }
        // Header links of the template, moved onto the joined cell's line.
        let by_address: BTreeMap<(u32, u32), String> = existing
            .iter()
            .chain(added.iter().map(|(cell, _)| cell))
            .map(|cell| Ok((point(cell)?, string(&cell["id"])?.to_owned())))
            .collect::<Result<_>>()?;
        let by_id: BTreeMap<&str, (u32, u32)> = existing
            .iter()
            .zip(&points)
            .map(|(cell, p)| (cell["id"].as_str().unwrap_or(""), *p))
            .collect();
        for (cell, from) in &mut added {
            let (column, row) = point(cell)?;
            let (from_column, from_row) = points[*from];
            let mut links = vec![];
            for header in array(&existing[*from]["headers"])? {
                let Some(&(header_column, header_row)) = by_id.get(string(header)?) else {
                    continue;
                };
                let link = if from_column == column && header_row == from_row {
                    by_address.get(&(header_column, row)).cloned()
                } else if from_row == row && header_column == from_column {
                    by_address.get(&(column, header_row)).cloned()
                } else {
                    Some(string(header)?.to_owned())
                };
                if let Some(link) = link
                    && !links.contains(&json!(link))
                {
                    links.push(json!(link));
                }
            }
            cell["headers"] = json!(links);
        }
        let element_id = string(&element.value["id"])?.to_owned();
        for (cell, _) in added {
            owned.insert((sheet.clone(), string(&cell["address"])?.to_owned()));
            joined.push((element_id.clone(), string(&cell["id"])?.to_owned()));
            element.cells.push(Carried {
                value: cell,
                origin: None,
            });
        }
    }
    Ok(joined)
}

/// The first of some points at each place they hold, by the lines of the
/// axis with fewer lines and then by their place along those lines.
struct Places {
    /// Whether the lines are columns.
    columns: bool,
    lines: BTreeMap<u32, BTreeMap<u32, usize>>,
}

fn first_cells(points: &[(u32, u32)]) -> Places {
    let columns: BTreeSet<u32> = points.iter().map(|p| p.0).collect();
    let rows: BTreeSet<u32> = points.iter().map(|p| p.1).collect();
    let columns = columns.len() <= rows.len();
    let mut lines: BTreeMap<u32, BTreeMap<u32, usize>> = BTreeMap::new();
    for (index, &(column, row)) in points.iter().enumerate() {
        let (line, along) = if columns {
            (column, row)
        } else {
            (row, column)
        };
        lines.entry(line).or_default().entry(along).or_insert(index);
    }
    Places { columns, lines }
}

/// The first of the points of `places` nearest `(column, row)`, by the
/// columns and rows between them, as a scan of all of them finds it: on each
/// line only the places on either side of it can be nearest.
fn nearest(places: &Places, (column, row): (u32, u32)) -> Option<usize> {
    let (target, along) = if places.columns {
        (column, row)
    } else {
        (row, column)
    };
    let mut best: Option<(u32, usize)> = None;
    for (&line, on_line) in &places.lines {
        let apart = line.abs_diff(target);
        if best.is_some_and(|(distance, _)| apart > distance) {
            if line > target {
                break;
            }
            continue;
        }
        let before = on_line.range(..=along).next_back();
        let after = on_line.range(along..).next();
        for (&at, &index) in before.into_iter().chain(after) {
            let distance = apart + at.abs_diff(along);
            if best.is_none_or(|(least, first)| {
                distance < least || (distance == least && index < first)
            }) {
                best = Some((distance, index));
            }
        }
    }
    best.map(|(_, index)| index)
}

/// A drawing or an image asset as a reading of it depends on it: what it
/// shows, without where it is placed or how the package names its parts,
/// which change when rows move or other drawings are added.
fn identity(object: &Value) -> Value {
    let mut object = object.clone();
    let Some(fields) = object.as_object_mut() else {
        return object;
    };
    for key in ["anchor", "id", "part", "group", "path", "ocr"] {
        fields.remove(key);
    }
    if let Some(image) = fields.get_mut("image").and_then(Value::as_object_mut) {
        image.remove("part");
        image.remove("asset");
    }
    if let Some(transform) = fields.get_mut("transform").and_then(Value::as_object_mut) {
        transform.remove("off");
        transform.remove("chOff");
    }
    if let Some(connections) = fields.get_mut("connections").and_then(Value::as_array_mut) {
        for connection in connections {
            let target = connection["target"].as_str().map(|target| {
                target
                    .rsplit_once('#')
                    .map_or(target, |(_, id)| id)
                    .to_owned()
            });
            if let Some(target) = target {
                connection["target"] = json!(target);
            }
        }
    }
    object
}

/// The visuals of `after`, each carrying the reading of the visual of
/// `structure` that shows the same objects, with the pointers of its evidence
/// and graph moved to where those objects are now. A visual that was read or
/// edited and matches none is reported to be read again.
fn carry_visuals(
    structure: &Value,
    before: &Extraction,
    after: &Extraction,
    reasons: &mut Vec<String>,
    affected: &mut Vec<Value>,
) -> Result<Vec<Value>> {
    struct Candidates {
        order: std::collections::VecDeque<usize>,
        by_id: BTreeMap<String, std::collections::VecDeque<usize>>,
    }
    let shows = |extraction: &Extraction, visual: &Value| -> Option<Vec<Value>> {
        visual["sources"]
            .as_array()?
            .iter()
            .map(|pointer| extraction.pointer(pointer.as_str()?).map(identity))
            .collect()
    };
    let previous = array(&structure["visuals"])?;
    let mut candidates: BTreeMap<Vec<u8>, Candidates> = BTreeMap::new();
    for (index, old) in previous.iter().enumerate() {
        if let Some(shown) = shows(before, old) {
            let key = serde_json::to_vec(&json!([old["kind"], old["sheet"], shown]))?;
            let bucket = candidates.entry(key).or_insert_with(|| Candidates {
                order: Default::default(),
                by_id: BTreeMap::new(),
            });
            bucket.order.push_back(index);
            bucket
                .by_id
                .entry(string(&old["id"])?.to_owned())
                .or_default()
                .push_back(index);
        }
    }
    let mut taken = vec![false; previous.len()];
    let mut visuals = policy::visuals(after)?;
    for visual in &mut visuals {
        let Some(now) = shows(after, visual) else {
            continue;
        };
        let key = serde_json::to_vec(&json!([visual["kind"], visual["sheet"], now]))?;
        let Some(bucket) = candidates.get_mut(&key) else {
            continue;
        };
        let matching_id = bucket
            .by_id
            .get_mut(string(&visual["id"])?)
            .and_then(|indices| {
                while let Some(index) = indices.pop_front() {
                    if !taken[index] {
                        return Some(index);
                    }
                }
                None
            });
        let index = match matching_id {
            Some(index) => index,
            None => {
                let mut first = None;
                while let Some(index) = bucket.order.pop_front() {
                    if !taken[index] {
                        first = Some(index);
                        break;
                    }
                }
                let Some(index) = first else {
                    continue;
                };
                index
            }
        };
        taken[index] = true;
        let old = &previous[index];
        let moves: BTreeMap<&str, &Value> = array(&old["sources"])?
            .iter()
            .filter_map(Value::as_str)
            .zip(array(&visual["sources"])?)
            .collect();
        let mut carried = old.clone();
        carried["id"] = visual["id"].clone();
        carried["sources"] = visual["sources"].clone();
        let repoint = |references: &mut Value| {
            if let Some(references) = references.as_array_mut() {
                for reference in references {
                    if let Some(new) = reference.as_str().and_then(|old| moves.get(old)) {
                        *reference = (*new).clone();
                    }
                }
            }
        };
        repoint(&mut carried["evidence"]);
        if let Some(graph) = carried.get_mut("graph") {
            for kind in ["nodes", "edges"] {
                if let Some(items) = graph[kind].as_array_mut() {
                    for item in items {
                        repoint(&mut item["sources"]);
                    }
                }
            }
        }
        *visual = carried;
    }
    let unread: BTreeSet<_> = policy::visuals(before)?
        .iter()
        .map(serde_json::to_vec)
        .collect::<serde_json::Result<_>>()?;
    for (index, old) in previous.iter().enumerate() {
        if taken[index] || unread.contains(&serde_json::to_vec(old)?) {
            continue;
        }
        let id = string(&old["id"])?;
        reasons.push(format!("visual {id} changed and needs reading again"));
        affected.push(json!({"kind":"visual","id":id,"reason":"changed"}));
    }
    Ok(visuals)
}

/// Where the range an image region shows lies after `operations`, when they
/// moved it whole and left every cell it shows as it was; None when they
/// inserted or deleted lines inside it or changed a cell it shows.
fn moved_range(
    sheet: &str,
    shown: &str,
    operations: &[StructuralOperation],
    before_cells: &CoordinateCells<'_>,
    after_cells: &CoordinateCells<'_>,
) -> Result<Option<String>> {
    let ((left, top), (right, bottom)) = range(shown)?;
    let corner = |column: u32, row: u32| -> Option<(u32, u32)> {
        let address = format!("{}{row}", crate::excel::column_name(column).ok()?);
        let mapped = crate::excel::map_coordinate(sheet, &address, operations).ok()??;
        crate::excel::coordinate(&mapped).ok()
    };
    let (Some((new_left, new_top)), Some((new_right, new_bottom))) =
        (corner(left, top), corner(right, bottom))
    else {
        return Ok(None);
    };
    if new_right.checked_sub(new_left) != Some(right - left)
        || new_bottom.checked_sub(new_top) != Some(bottom - top)
    {
        return Ok(None);
    }
    // The cells of each range by their place in it.
    let shown_cells =
        |cells: &CoordinateCells<'_>, left: u32, top: u32, right: u32, bottom: u32| {
            cells
                .get(sheet)
                .into_iter()
                .flat_map(|sheet_cells| sheet_cells.range((top, 0)..=(bottom, u32::MAX)))
                .filter(|&(&(row, column), _)| {
                    (left..=right).contains(&column) && (top..=bottom).contains(&row)
                })
                .map(|(&(row, column), &cell)| Ok(((column - left, row - top), content(cell)?)))
                .collect::<Result<BTreeMap<_, _>>>()
        };
    if shown_cells(before_cells, left, top, right, bottom)?
        != shown_cells(after_cells, new_left, new_top, new_right, new_bottom)?
    {
        return Ok(None);
    }
    let name = |column: u32, row: u32| -> Result<String> {
        Ok(format!("{}{row}", crate::excel::column_name(column)?))
    };
    Ok(Some(if shown.contains(':') {
        format!(
            "{}:{}",
            name(new_left, new_top)?,
            name(new_right, new_bottom)?
        )
    } else {
        name(new_left, new_top)?
    }))
}

/// Renames header links and drops those to cells that are gone.
fn relink(
    cell: &mut Value,
    renamed: &BTreeMap<String, String>,
    gone: &BTreeSet<String>,
) -> Result<()> {
    let headers = cell["headers"]
        .as_array_mut()
        .context("cell headers missing")?;
    let mut links = vec![];
    for header in headers.iter() {
        let id = string(header)?;
        let id = renamed.get(id).map_or(id, String::as_str);
        if !gone.contains(id) && !links.iter().any(|link: &Value| link == id) {
            links.push(json!(id));
        }
    }
    *headers = links;
    Ok(())
}

/// Adds the cells of `count` lines inserted at `at` to a table, shaped like
/// its line `template` (already moved by the insertion). Each across position
/// copies the template cell there, or the nearest earlier one on that
/// position, so a label merged down over the template row still applies.
/// A header whose merge grows over the new line, and a header across the
/// other axis, stay; any other header moves to the new line's own cell at its
/// position. Cells the writeback left empty, and links to them, are dropped
/// later.
fn extend(
    element: &mut Element,
    prefix: &str,
    rows: bool,
    (template, height): (u32, u32),
    at: u32,
    count: u32,
    merges: &Merges<'_>,
) -> Result<()> {
    let across_kind = if rows { "column_header" } else { "row_header" };
    let mut by_position: BTreeMap<u32, BTreeMap<u32, usize>> = BTreeMap::new();
    for (index, cell) in element.cells.iter().enumerate() {
        let position = point(&cell.value)?;
        by_position
            .entry(across(position, rows))
            .or_default()
            .insert(line(position, rows), index);
    }
    let headers_by_id: BTreeMap<String, ((u32, u32), usize)> = element
        .cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            Ok((
                string(&cell.value["id"])?.to_owned(),
                (point(&cell.value)?, index),
            ))
        })
        .collect::<Result<_>>()?;
    let mut new_cells = vec![];
    for new_line in at..at + count {
        let template = template + (new_line - at) % height;
        for (position, cells) in &by_position {
            let Some((_, &index)) = cells.range(..=template).next_back() else {
                continue;
            };
            let source = &element.cells[index].value;
            let mut headers = vec![];
            for header in array(&source["headers"])? {
                let id = string(header)?;
                let Some(&(header_point, header_index)) = headers_by_id.get(id) else {
                    continue;
                };
                let header_cell = &element.cells[header_index];
                let own = format!(
                    "{prefix}{}",
                    address(new_line, across(header_point, rows), rows)?
                );
                let header_address = string(&header_cell.value["address"])?;
                // A header across the lines stays. The new line's own cell
                // heads it, unless a merge hides that cell: then the merge's
                // first cell does, the header itself when it is that merge's,
                // as a merge copied over the new lines is the new header.
                let hiding =
                    merges.hiding(&address(new_line, across(header_point, rows), rows)?)?;
                let link = match hiding.and_then(|merge| merge.split(':').next()) {
                    _ if header_cell.value["role"] == across_kind => id.to_owned(),
                    Some(first) if first == header_address => id.to_owned(),
                    Some(first) => format!("{prefix}{first}"),
                    None => own,
                };
                if !headers.contains(&json!(link)) {
                    headers.push(json!(link));
                }
            }
            let cell_address = address(new_line, *position, rows)?;
            new_cells.push(Carried {
                value: json!({"id":format!("{prefix}{cell_address}"),"address":cell_address,
                    "role":source["role"],"headers":headers,"text_state":"not_examined"}),
                origin: None,
            });
        }
    }
    element.cells.extend(new_cells);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_region_compares_only_its_sheet_and_range() {
        let before_doc = crate::extraction::sample(json!({"sheets":[
            {"name":"S","cells":[
                {"address":"A1","value":"same"},
                {"address":"B2","value":"same"},
                {"address":"C3","value":"outside"}]},
            {"name":"Other","cells":[{"address":"A1","value":"before"}]}
        ]}));
        let after_doc = crate::extraction::sample(json!({"sheets":[
            {"name":"S","cells":[
                {"address":"A1","value":"same"},
                {"address":"B2","value":"same"},
                {"address":"C3","value":"changed"}]},
            {"name":"Other","cells":[{"address":"A1","value":"after"}]}
        ]}));
        let before = coordinate_cells(&sheet_cells(&before_doc).unwrap()).unwrap();
        let after = coordinate_cells(&sheet_cells(&after_doc).unwrap()).unwrap();
        assert_eq!(
            moved_range("S", "A1:B2", &[], &before, &after).unwrap(),
            Some("A1:B2".into())
        );
        assert_eq!(
            moved_range("S", "A1:C3", &[], &before, &after).unwrap(),
            None
        );
    }

    fn cell(address: &str, role: &str, headers: &[&str]) -> Value {
        json!({"id":format!("s1-{address}"),"address":address,"role":role,
            "headers":headers.iter().map(|h| format!("s1-{h}")).collect::<Vec<_>>(),"text_state":"read"})
    }

    fn element(id: &str, kind: &str, cells: Vec<Value>) -> Element {
        Element {
            value: json!({"id":id,"kind":kind,"sheet":"S"}),
            cells: cells
                .into_iter()
                .map(|value| Carried {
                    origin: value["address"].as_str().map(str::to_owned),
                    value,
                })
                .collect(),
        }
    }

    fn group(kind: &str, addresses: &[&str]) -> Value {
        json!({"kind":kind,"sheet":"S","cells":addresses.iter().map(|a| cell(a, "data", &[])).collect::<Vec<_>>()})
    }

    fn held<'a>(element: &'a Element, address: &str) -> Option<&'a Value> {
        element
            .cells
            .iter()
            .map(|c| &c.value)
            .find(|c| c["address"] == address)
    }

    #[test]
    fn new_cells_join_the_element_around_them_but_a_new_table_does_not() {
        let mut elements = vec![
            element(
                "table",
                "table",
                vec![
                    cell("A1", "column_header", &[]),
                    cell("B1", "column_header", &[]),
                    cell("A2", "row_header", &["A1"]),
                    cell("B2", "data", &["B1", "A2"]),
                ],
            ),
            element(
                "notes",
                "text",
                vec![cell("D1", "note", &[]), cell("H10", "note", &[])],
            ),
        ];
        let mut owned: BTreeSet<(String, String)> = ["A1", "B1", "A2", "B2", "D1", "H10"]
            .iter()
            .map(|a| ("S".to_owned(), (*a).to_owned()))
            .collect();
        let inferred = [
            // The parser takes the new row 3 into the table.
            group("table", &["A1", "B1", "A2", "B2", "A3", "B3"]),
            // A table of new cells only, inside the range of the notes.
            group("table", &["E3", "F3", "E4", "F4"]),
            // The parser's leftover text: old cells of both elements, a new
            // cell inside the notes' range and one outside every range.
            group("text", &["B2", "D1", "G8", "Z50"]),
        ];
        let joined = join_new_cells(&mut elements, &inferred, &mut owned).unwrap();
        assert_eq!(
            joined,
            [
                ("table".to_owned(), "s1-A3".to_owned()),
                ("table".to_owned(), "s1-B3".to_owned()),
                ("notes".to_owned(), "s1-G8".to_owned()),
            ]
        );
        // The new row takes the roles of the row above, and its header links
        // move onto its own row; column headers stay.
        let a3 = held(&elements[0], "A3").unwrap();
        assert_eq!(a3["role"], "row_header");
        assert_eq!(a3["headers"], json!(["s1-A1"]));
        let b3 = held(&elements[0], "B3").unwrap();
        assert_eq!(b3["role"], "data");
        assert_eq!(b3["headers"], json!(["s1-B1", "s1-A3"]));
        assert_eq!(held(&elements[1], "G8").unwrap()["role"], "note");
        for address in ["E3", "F3", "E4", "F4", "Z50"] {
            assert!(elements.iter().all(|e| held(e, address).is_none()));
            assert!(!owned.contains(&("S".to_owned(), address.to_owned())));
        }
        assert!(owned.contains(&("S".to_owned(), "G8".to_owned())));
    }

    #[test]
    fn rows_inserted_between_tables_move_only_the_lower_one() {
        let mut elements = vec![
            element(
                "upper",
                "table",
                vec![
                    cell("A1", "column_header", &[]),
                    cell("A2", "data", &["A1"]),
                ],
            ),
            element(
                "lower",
                "table",
                vec![
                    cell("A5", "column_header", &[]),
                    cell("B5", "column_header", &[]),
                    cell("A6", "row_header", &["A5"]),
                    cell("B6", "data", &["B5", "A6"]),
                ],
            ),
        ];
        let before =
            crate::extraction::sample(json!({"sheets":[{"name":"S","cells":[],"merges":[]}]}));
        let operations = [StructuralOperation {
            id: "op".into(),
            sheet: "S".into(),
            kind: crate::excel::OperationKind::InsertRows,
            at: 4,
            count: 2,
            style_from: None,
            style_rows: 1,
            merges: false,
            vba_unchanged: false,
            band: None,
        }];
        let (mut effects, mut moved) = (Effects::new(), 0);
        move_cells(
            &mut elements,
            &["S"],
            &before,
            &operations,
            &mut effects,
            &mut moved,
        )
        .unwrap();
        assert_eq!(moved, 4);
        assert_eq!(effects.keys().collect::<Vec<_>>(), ["lower"]);
        assert_eq!(
            held(&elements[0], "A2").unwrap()["headers"],
            json!(["s1-A1"])
        );
        let b8 = held(&elements[1], "B8").unwrap();
        assert_eq!(b8["id"], "s1-B8");
        assert_eq!(b8["headers"], json!(["s1-B7", "s1-A8"]));
        assert!(held(&elements[1], "B6").is_none());
    }

    #[test]
    fn the_nearest_cell_is_the_first_a_scan_finds() {
        // Points with repeats and ties, on grids wider and taller than long.
        let mut seed = 7u64;
        let mut next = |bound: u32| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % u64::from(bound)) as u32 + 1
        };
        for (width, height) in [(3, 40), (40, 3), (12, 12)] {
            for size in [1, 2, 7, 30] {
                let points: Vec<_> = (0..size).map(|_| (next(width), next(height))).collect();
                let places = first_cells(&points);
                for column in 1..=width + 2 {
                    for row in 1..=height + 2 {
                        let scan = points
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, p)| p.0.abs_diff(column) + p.1.abs_diff(row))
                            .map(|(index, _)| index);
                        assert_eq!(nearest(&places, (column, row)), scan, "{points:?}");
                    }
                }
            }
        }
        assert_eq!(nearest(&first_cells(&[]), (1, 1)), None);
    }

    #[test]
    fn a_cell_two_equally_small_ranges_cover_stays_the_parsers() {
        // A1:C3 and B1:D3 both cover the new C2, and neither is smaller.
        let mut elements = vec![
            element(
                "left",
                "text",
                vec![cell("A1", "text", &[]), cell("C3", "text", &[])],
            ),
            element(
                "right",
                "text",
                vec![cell("B1", "text", &[]), cell("D3", "text", &[])],
            ),
        ];
        let mut owned: BTreeSet<(String, String)> = ["A1", "C3", "B1", "D3"]
            .iter()
            .map(|a| ("S".to_owned(), (*a).to_owned()))
            .collect();
        let inferred = [group("text", &["A1", "B1", "C2"])];
        let joined = join_new_cells(&mut elements, &inferred, &mut owned).unwrap();
        assert!(joined.is_empty(), "{joined:?}");
        assert!(elements.iter().all(|e| held(e, "C2").is_none()));
    }
}
