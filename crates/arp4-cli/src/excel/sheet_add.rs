//! Worksheets added to a workbook: an empty one, as Insert Sheet makes it,
//! or a copy of another, as Move or Copy with Create a copy makes it. A new
//! sheet takes the name its operation gives and goes after or before a
//! sheet, or last. Its page is named by the operation ID (`sheet-<ID>`), its
//! part `xl/worksheets/sheet-<ID>.xml` and its cells `c-<ID>-<address>`.
//!
//! A copy holds the cells, formats, rows and columns, merges, rules, links,
//! notes, drawings and print settings of the sheet copied, as the original
//! holds them; its formulas, rules and names naming the sheet copied name
//! the copy, and the workbook's names referring to that sheet are given to
//! the copy too, as Excel copies them. Its tables take names of their own,
//! as Excel names them, which its formulas name, and its charts parts of
//! their own, whose series name the copy. Sheets with pivot tables,
//! threaded comments, controls or embedded objects are not copied.
use super::cell_objects::Writing;
use super::sheet_objects::xml_unescape;
use super::*;
use crate::extraction::Fields;

const KINDS: [&str; 4] = ["add_sheet", "copy_sheet", "delete_sheet", "rename_sheet"];
const WORKSHEET: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
/// The relationships of a worksheet a copy shares with the sheet copied.
const SHARED: [&str; 2] = ["/hyperlink", "/image"];

pub fn is_sheet_operation(value: &Value) -> bool {
    value["kind"]
        .as_str()
        .is_some_and(|kind| KINDS.contains(&kind))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetOperation {
    pub id: String,
    pub name: String,
    /// The sheet copied; none for an empty sheet.
    pub from: Option<String>,
    /// The sheet the new one goes next to, and whether after it; none for last.
    pub next_to: Option<(String, bool)>,
}

/// A worksheet of the original deleted, or renamed (`name`), which export
/// does after every other edit: the other edits name the sheet by its name
/// in the original.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetChange {
    pub id: String,
    pub sheet: String,
    /// The new name; none for a deletion.
    pub name: Option<String>,
}

impl SheetChange {
    /// The name the sheet had, and the one it is given, none when it goes.
    fn given(&self) -> (&str, Option<&str>) {
        (&self.sheet, self.name.as_deref())
    }
}

/// The page of the sheet the operation `id` adds.
pub fn sheet_page(id: &str) -> String {
    format!("sheet-{id}")
}

/// The part the sheet the operation `id` adds is written in.
pub fn sheet_part(id: &str) -> String {
    format!("xl/worksheets/sheet-{id}.xml")
}

/// The drawing part of the drawings of the copy the operation `id` makes.
pub fn copied_drawing_part(id: &str) -> String {
    format!("xl/drawings/drawing-{id}.xml")
}

/// The part a chart, or a part of a chart, `part` of the sheet the
/// operation `id` copies is copied to: beside it, named for the operation.
pub fn copied_chart_part(id: &str, part: &str) -> String {
    match part.rsplit_once('.') {
        Some((stem, extension)) => format!("{stem}-{id}.{extension}"),
        None => format!("{part}-{id}"),
    }
}

/// The chart parts of the extraction (`chart_parts`, each with its part,
/// formulas and XML) the copies `operations` make of the sheets `sheets`
/// add: those of the charts the sheets copied hold, their series naming
/// the copies.
pub fn copied_charts(
    chart_parts: &[Value],
    sheets: &[impl Fields],
    operations: &[SheetOperation],
) -> Result<Vec<Value>> {
    let mut added = vec![];
    for operation in operations {
        let Some(from) = &operation.from else {
            continue;
        };
        let Some(source) = sheets
            .iter()
            .map(Fields::fields)
            .find(|fields| fields["name"] == from.as_str() && fields["added_by"].is_null())
        else {
            continue;
        };
        for part in source["drawings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|drawing| drawing["chart_part"].as_str())
        {
            let Some(chart) = chart_parts.iter().find(|chart| chart["part"] == part) else {
                continue;
            };
            let rename = |formula: &str| copied_sheet_formula(formula, from, &operation.name);
            let formulas = chart["formulas"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(rename)
                .collect::<Result<Vec<_>>>()?;
            let text = rewrite_texts(string(&chart["xml"])?, &["f"], rename)?;
            added.push(json!({"part":copied_chart_part(&operation.id, part),"formulas":formulas,"xml":text}));
        }
    }
    Ok(added)
}

/// The most characters of a sheet's name, those it cannot hold, and the name
/// Excel keeps for itself.
const MOST_NAME: usize = 31;
const NOT_IN_NAMES: &str = ":\\/?*[]";
const KEPT_NAME: &str = "History";

/// Why Excel does not take `name` as a sheet's name, if it does not.
pub fn sheet_name_problem(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("a sheet name holds a character other than spaces")
    } else if name.chars().count() > MOST_NAME {
        Some("a sheet name is at most 31 characters")
    } else if name.contains(|c| NOT_IN_NAMES.contains(c)) {
        Some("a sheet name holds none of : \\ / ? * [ ]")
    } else if name.starts_with('\'') || name.ends_with('\'') {
        Some("a sheet name neither starts nor ends with '")
    } else if name.eq_ignore_ascii_case(KEPT_NAME) {
        Some("Excel keeps the name History for itself")
    } else {
        None
    }
}

/// Whether `a` and `b` name the same sheet, as Excel compares names.
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The sheet operations of `values` that add sheets, in the order recorded,
/// checked against the worksheets `sheets` of the extraction (the sheets
/// they add left out) with the others ([`parse_sheet_changes`]).
pub fn parse_sheet_operations(
    values: &[Value],
    sheets: &[impl Fields],
) -> Result<Vec<SheetOperation>> {
    Ok(parse_all(values, sheets)?.0)
}

/// The sheet operations of `values` that delete or rename sheets of the
/// original, in the order recorded.
pub fn parse_sheet_changes(values: &[Value], sheets: &[impl Fields]) -> Result<Vec<SheetChange>> {
    Ok(parse_all(values, sheets)?.1)
}

/// The sheet operations of `values`: those that add sheets and those that
/// delete or rename sheets of the original. A name a sheet of the original
/// has, or one an operation gives, is given to no other sheet: export adds
/// sheets before it deletes and renames them.
fn parse_all(
    values: &[Value],
    sheets: &[impl Fields],
) -> Result<(Vec<SheetOperation>, Vec<SheetChange>)> {
    let originals: Vec<&Value> = sheets
        .iter()
        .map(Fields::fields)
        .filter(|fields| fields["added_by"].is_null())
        .collect();
    // The sheets there are as the operations come, by their names in the
    // original or as added, and every name taken.
    let mut names: Vec<String> = originals
        .iter()
        .map(|fields| string(&fields["name"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    // A view of the extraction the operations leave (its sheets have their
    // pages) lacks the sheets they delete already.
    let view = sheets.iter().any(|sheet| !sheet.fields()["page"].is_null());
    let mut gone = BTreeSet::new();
    if view {
        for value in values
            .iter()
            .filter(|value| value["kind"] == "delete_sheet")
        {
            let sheet = string(&value["sheet"])?;
            if !names.iter().any(|name| name == sheet) {
                names.push(sheet.to_owned());
                gone.insert(sheet.to_owned());
            }
        }
    }
    let mut taken = names.clone();
    let mut deleted: BTreeSet<String> = BTreeSet::new();
    let mut visible = originals
        .iter()
        .filter(|fields| {
            fields["state"]
                .as_str()
                .is_none_or(|state| state == "visible")
        })
        .count();
    let mut operations = vec![];
    let mut changes = vec![];
    for value in values.iter().filter(|value| is_sheet_operation(value)) {
        let id = string(&value["id"])?;
        identifier(id)?;
        ensure!(
            !crate::data::blank(string(&value["reason"])?),
            "operation reason required"
        );
        let kind = value["kind"].as_str().unwrap_or_default();
        // The part and the page of an added sheet are named by the ID.
        if matches!(kind, "add_sheet" | "copy_sheet") {
            ensure!(
                sheet_id_free(id, sheets),
                "{kind} {id}: the workbook has a sheet written as the operation {id} would write one; choose another ID, one not made of digits alone"
            );
        }
        let new_name = |name: &str, taken: &[String]| -> Result<()> {
            if let Some(problem) = sheet_name_problem(name) {
                bail!("{kind} {id}: {problem}");
            }
            ensure!(
                !taken.iter().any(|other| same_name(other, name)),
                "{kind} {id}: the workbook has, or an operation gives, a sheet the name {name}; a name the pending operations free is given to no other sheet before export"
            );
            Ok(())
        };
        if matches!(kind, "delete_sheet" | "rename_sheet") {
            let sheet = string(&value["sheet"])?;
            ensure!(
                !deleted.contains(sheet),
                "{kind} {id}: {sheet} is deleted by an earlier operation"
            );
            if kind == "delete_sheet" && gone.contains(sheet) {
                deleted.insert(sheet.to_owned());
                names.retain(|other| other != sheet);
                changes.push(SheetChange {
                    id: id.to_owned(),
                    sheet: sheet.to_owned(),
                    name: None,
                });
                continue;
            }
            let original = originals
                .iter()
                .find(|fields| fields["name"] == sheet)
                .with_context(|| format!("{kind} {id}: {sheet} is no worksheet of the original"))?;
            if let Some(change) = changes.iter().find(|c: &&SheetChange| c.sheet == sheet) {
                bail!(
                    "{kind} {id}: {sheet} is renamed by the earlier operation {}, which is to be removed first",
                    change.id
                );
            }
            let name = if kind == "rename_sheet" {
                let name = string(&value["name"])?;
                ensure!(name != sheet, "{kind} {id}: {sheet} has that name already");
                // Its own name written with other letters is free to it.
                let others: Vec<String> = taken
                    .iter()
                    .filter(|other| *other != sheet)
                    .cloned()
                    .collect();
                new_name(name, &others)?;
                taken.push(name.to_owned());
                Some(name.to_owned())
            } else {
                if original["state"]
                    .as_str()
                    .is_none_or(|state| state == "visible")
                {
                    ensure!(
                        visible > 1,
                        "{kind} {id}: {sheet} is the last visible sheet; a workbook keeps one"
                    );
                    visible -= 1;
                }
                deleted.insert(sheet.to_owned());
                names.retain(|other| other != sheet);
                None
            };
            changes.push(SheetChange {
                id: id.to_owned(),
                sheet: sheet.to_owned(),
                name,
            });
            continue;
        }
        let name = string(&value["name"])?;
        new_name(name, &taken)?;
        taken.push(name.to_owned());
        visible += 1;
        let from = match value["kind"].as_str() {
            Some("copy_sheet") => {
                let from = string(&value["from"])?;
                ensure!(
                    !deleted.contains(from),
                    "copy_sheet {id}: {from} is deleted by an earlier operation"
                );
                if !gone.contains(from) {
                    let source = originals
                        .iter()
                        .find(|fields| fields["name"] == from)
                        .with_context(|| {
                            format!("copy_sheet {id}: {from} is no worksheet of the original")
                        })?;
                    ensure!(
                        source["comments"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .all(|comment| comment["kind"] == "note"),
                        "copy_sheet {id}: {from} holds threaded comments, which ARP does not copy; copy it in Excel"
                    );
                }
                Some(from.to_owned())
            }
            _ => None,
        };
        let next_to = match (value["after"].as_str(), value["before"].as_str()) {
            (Some(after), None) => Some((after.to_owned(), true)),
            (None, Some(before)) => Some((before.to_owned(), false)),
            (None, None) => None,
            _ => bail!("{} {id} takes one of after and before", value["kind"]),
        };
        if let Some((sheet, _)) = &next_to {
            ensure!(
                names.iter().any(|other| other == sheet),
                "{} {id}: {sheet} is no sheet of the workbook",
                value["kind"]
            );
        }
        names.push(name.to_owned());
        operations.push(SheetOperation {
            id: id.to_owned(),
            name: name.to_owned(),
            from,
            next_to,
        });
    }
    Ok((operations, changes))
}

/// The tables each copy `operations` make takes, by operation ID: the
/// table's name and the copy's. As Excel names a table it copies, the copy
/// is named by the table's name and the number of tables in the workbook
/// and 2, after `_` where the two would read as a cell, the number counting
/// up while another table has the name.
pub fn copied_tables(
    sheets: &[impl Fields],
    operations: &[SheetOperation],
) -> Result<BTreeMap<String, Vec<(String, String)>>> {
    let originals: Vec<_> = sheets
        .iter()
        .filter(|sheet| sheet.fields()["added_by"].is_null())
        .collect();
    let mut taken: BTreeSet<String> = originals
        .iter()
        .flat_map(|sheet| sheet.tables())
        .filter_map(|table| table["name"].as_str().map(str::to_lowercase))
        .collect();
    let mut copied = BTreeMap::new();
    for operation in operations {
        let Some(from) = &operation.from else {
            continue;
        };
        // A sheet a later operation deletes is not in a view; its copy is.
        let Some(source) = originals
            .iter()
            .find(|sheet| sheet.fields()["name"] == from.as_str())
        else {
            continue;
        };
        let mut names = vec![];
        for table in source.tables() {
            let name = string(&table["name"])?;
            let count = u32::try_from(taken.len())?;
            let new = (count + 2..)
                .map(|n| {
                    let plain = format!("{name}{n}");
                    if reads_as_reference(&plain) {
                        format!("{name}_{n}")
                    } else {
                        plain
                    }
                })
                .find(|candidate| !taken.contains(&candidate.to_lowercase()))
                .expect("a free table name");
            taken.insert(new.to_lowercase());
            names.push((name.to_owned(), new));
        }
        copied.insert(operation.id.clone(), names);
    }
    Ok(copied)
}

/// `formula` of the copy of the sheet `from` named `to`, whose tables take
/// the names `tables` give them: naming the copy and its tables where it
/// names the sheet and its tables.
pub fn copied_formula(
    formula: &str,
    from: &str,
    to: &str,
    tables: &[(String, String)],
) -> Result<String> {
    let renamed: BTreeMap<String, String> = tables
        .iter()
        .map(|(old, new)| (old.to_lowercase(), new.clone()))
        .collect();
    Ok(rename_tables(
        &copied_sheet_formula(formula, from, to)?,
        &renamed,
    ))
}

/// An empty sheet, as an extraction holds one, without its name and place.
fn empty_sheet<S: Fields>() -> Result<S> {
    S::with_cells(
        json!({"state":"visible","hidden_rows":[],"hidden_columns":[],"merges":[],
            "drawings":[],"tables":[],"comments":[],"links":[],"validations":[],
            "conditional_formats":[],"computed":[]}),
        &json!([]),
    )
}

/// The worksheets `sheets` with those `operations` add after them, each
/// with its page: an empty sheet, or a copy of the cells and the other
/// members of the sheet it copies, its formulas naming the copy where they
/// name that sheet. A sheet already in `sheets` is not added again.
pub fn sheet_view<S: Fields>(sheets: &[S], operations: &[SheetOperation]) -> Result<Vec<S>> {
    let tables = copied_tables(sheets, operations)?;
    let mut view: Vec<S> = vec![];
    for (index, sheet) in sheets.iter().enumerate() {
        let mut sheet = sheet.clone();
        if sheet.fields()["page"].is_null() {
            sheet.fields_mut()["page"] = json!(format!("sheet-{}", index + 1));
        }
        view.push(sheet);
    }
    for operation in operations {
        let page = sheet_page(&operation.id);
        if view
            .iter()
            .any(|sheet| sheet.fields()["page"] == page.as_str())
        {
            continue;
        }
        let mut sheet = match &operation.from {
            Some(from) => {
                let source = view
                    .iter()
                    .find(|sheet| {
                        sheet.fields()["name"] == from.as_str()
                            && sheet.fields()["added_by"].is_null()
                    })
                    .with_context(|| format!("{from} is no worksheet of the original"))?;
                let names = tables.get(&operation.id).map_or(&[][..], Vec::as_slice);
                let mut copy = source.copied(&operation.id, &|formula| {
                    copied_formula(formula, from, &operation.name, names)
                })?;
                let mut tables: Vec<Value> =
                    copy.tables().map(std::borrow::Cow::into_owned).collect();
                if !tables.is_empty() {
                    for (table, (_, new)) in tables.iter_mut().zip(names) {
                        table["name"] = json!(new);
                    }
                    copy.set_tables(tables);
                }
                // The drawings and charts are the copy's own.
                for drawing in copy.fields_mut()["drawings"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                {
                    if let Some(chart) = drawing["chart_part"].as_str() {
                        drawing["chart_part"] = json!(copied_chart_part(&operation.id, chart));
                    }
                }
                let drawings = &copy.fields()["drawings"];
                if let Some(part) = drawings[0]["part"].as_str() {
                    let text = serde_json::to_string(drawings)?
                        .replace(
                            &format!("\"{part}#"),
                            &format!("\"{}#", copied_drawing_part(&operation.id)),
                        )
                        .replace(
                            &format!("\"{part}\""),
                            &format!("\"{}\"", copied_drawing_part(&operation.id)),
                        );
                    copy.fields_mut()["drawings"] = serde_json::from_str(&text)?;
                }
                copy
            }
            None => empty_sheet()?,
        };
        let fields = sheet.fields_mut();
        fields["name"] = json!(operation.name);
        fields["part"] = json!(sheet_part(&operation.id));
        fields["page"] = json!(page);
        fields["added_by"] = json!(operation.id);
        if fields["state"] != "visible" {
            fields["state"] = json!("visible");
        }
        view.push(sheet);
    }
    Ok(view)
}

/// Whether the operation `id` may add a sheet to a workbook of `sheets`: its
/// part and its page are named by it, and a sheet of the original may have
/// come of an operation of that ID applied before.
pub fn sheet_id_free(id: &str, sheets: &[impl Fields]) -> bool {
    let part = sheet_part(id);
    !id.bytes().all(|b| b.is_ascii_digit())
        && !sheets
            .iter()
            .map(Fields::fields)
            .filter(|fields| fields["added_by"].is_null())
            .filter_map(|fields| fields["part"].as_str())
            .any(|other| other.eq_ignore_ascii_case(&part))
}

/// A worksheet of the workbook the sheet operations leave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenSheet {
    /// Its page before: by its place in the original, or by the operation
    /// adding it.
    pub page: String,
    /// The name the edits recorded call it by.
    pub called: String,
    /// The name it is written by.
    pub name: String,
    /// Its place in the original; none for an added sheet.
    pub original: Option<usize>,
}

/// The worksheets export leaves of `sheets`, those of the original, in the
/// order it writes them: with those `operations` add, and those `changes`
/// delete and rename.
pub fn written_sheets(
    sheets: &[impl Fields],
    operations: &[SheetOperation],
    changes: &[SheetChange],
) -> Result<Vec<WrittenSheet>> {
    let mut order = added_order(sheets, operations)?;
    let deleted: BTreeSet<&str> = changes
        .iter()
        .filter(|change| change.name.is_none())
        .map(|change| change.sheet.as_str())
        .collect();
    order.retain(|sheet| !deleted.contains(sheet.called.as_str()));
    let names: BTreeMap<&str, &String> = changes
        .iter()
        .filter_map(|change| Some((change.sheet.as_str(), change.name.as_ref()?)))
        .collect();
    for sheet in &mut order {
        if let Some(name) = names.get(sheet.called.as_str()) {
            sheet.name = (*name).clone();
        }
    }
    Ok(order)
}

/// The worksheets `sheets` of the original with those `operations` add, in
/// order, before any is deleted or renamed.
fn added_order(sheets: &[impl Fields], operations: &[SheetOperation]) -> Result<Vec<WrittenSheet>> {
    let mut order: Vec<WrittenSheet> = sheets
        .iter()
        .enumerate()
        .map(|(index, sheet)| {
            let name = string(&sheet.fields()["name"])?;
            Ok(WrittenSheet {
                page: format!("sheet-{}", index + 1),
                called: name.to_owned(),
                name: name.to_owned(),
                original: Some(index),
            })
        })
        .collect::<Result<_>>()?;
    for operation in operations {
        let at = match &operation.next_to {
            Some((sheet, after)) => order
                .iter()
                .position(|other| other.called == *sheet)
                .map_or(order.len(), |at| at + usize::from(*after)),
            None => order.len(),
        };
        order.insert(
            at,
            WrittenSheet {
                page: sheet_page(&operation.id),
                called: operation.name.clone(),
                name: operation.name.clone(),
                original: None,
            },
        );
    }
    Ok(order)
}

/// The worksheets of the original `sheets` as the workbook export writes
/// holds them ([`written_sheets`]) before any of their rows, columns and
/// cells are changed: by the names they are written by, their formulas
/// naming the sheets so. A sheet the operations add stands empty.
pub fn sheets_as_written(
    sheets: &[crate::extraction::Sheet],
    operations: &[SheetOperation],
    changes: &[SheetChange],
) -> Result<Vec<crate::extraction::Sheet>> {
    let order = added_order(sheets, operations)?;
    let deleted: BTreeSet<&str> = changes
        .iter()
        .filter(|change| change.name.is_none())
        .map(|change| change.sheet.as_str())
        .collect();
    let tables = sheets
        .iter()
        .filter(|sheet| {
            sheet["name"]
                .as_str()
                .is_some_and(|name| deleted.contains(name))
        })
        .flat_map(Fields::tables)
        .filter_map(|table| table["name"].as_str().map(str::to_lowercase))
        .collect();
    let followed = SheetsFollowed::new(
        order.iter().map(|sheet| sheet.called.as_str()),
        changes.iter().map(SheetChange::given),
        tables,
    );
    written_sheets(sheets, operations, changes)?
        .into_iter()
        .map(|written| {
            let Some(index) = written.original else {
                let mut added: crate::extraction::Sheet = empty_sheet()?;
                added.fields["name"] = json!(written.name);
                return Ok(added);
            };
            let page = (index + 1).to_string();
            let mut sheet = sheets[index].copied(&page, &|formula| followed.formula(formula))?;
            sheet.fields["name"] = json!(written.name);
            Ok(sheet)
        })
        .collect()
}

/// The content type the package `writing` gives `part`.
fn content_type_of(writing: &Writing<'_>, part: &str) -> Result<Option<String>> {
    let types = writing
        .text("[Content_Types].xml")?
        .context("package without content types")?;
    let doc = xml(types.as_bytes())?;
    let name = format!("/{part}");
    let extension = part.rsplit_once('.').map(|(_, e)| e);
    let mut by_extension = None;
    for node in doc.root_element().children().filter(Node::is_element) {
        if node.has_tag_name((CONTENT_TYPES, "Override"))
            && node.attribute("PartName") == Some(&name)
        {
            return Ok(node.attribute("ContentType").map(str::to_owned));
        }
        if node.has_tag_name((CONTENT_TYPES, "Default"))
            && node
                .attribute("Extension")
                .zip(extension)
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            by_extension = node.attribute("ContentType").map(str::to_owned);
        }
    }
    Ok(by_extension)
}

/// Writes `bytes` as the new part `part` with the content type of `like`.
fn add_part(writing: &mut Writing<'_>, part: &str, bytes: Vec<u8>, like: &str) -> Result<()> {
    ensure!(!writing.exists(part), "part {part} exists already");
    let declared = |writing: &Writing<'_>| content_type_of(writing, part);
    let wanted =
        content_type_of(writing, like)?.with_context(|| format!("{like} has no content type"))?;
    if declared(writing)?.as_deref() != Some(&wanted) {
        let extension = part.rsplit_once('.').map_or("", |(_, e)| e).to_owned();
        writing.content_type(&extension, &wanted, Some(&format!("/{part}")))?;
    }
    writing.removed.remove(part);
    writing.patched.insert(part.to_owned(), bytes);
    Ok(())
}

/// The first `{directory}/{prefix}{n}.{extension}` the package lacks.
fn free_part(writing: &Writing<'_>, directory: &str, prefix: &str, extension: &str) -> String {
    (1u32..)
        .map(|n| format!("{directory}/{prefix}{n}.{extension}"))
        .find(|part| !writing.exists(part))
        .expect("a free part name")
}

/// `text` with the content of every element named in `names` rewritten by
/// `rewrite`.
fn rewrite_texts(
    text: &str,
    names: &[&str],
    rewrite: impl Fn(&str) -> Result<String>,
) -> Result<String> {
    rewrite_named(text, names, &[], rewrite)
}

/// `text` with the content of every element named in `names`, and the value
/// of every attribute named in `attributes`, rewritten by `rewrite`.
fn rewrite_named(
    text: &str,
    names: &[&str],
    attributes: &[&str],
    rewrite: impl Fn(&str) -> Result<String>,
) -> Result<String> {
    let doc = xml(text.as_bytes())?;
    let mut edits: Vec<(std::ops::Range<usize>, String)> = vec![];
    for node in doc.descendants().filter(Node::is_element) {
        let mut tag = None;
        for name in attributes {
            let before = node.attribute(*name).unwrap_or_default();
            if before.is_empty() {
                continue;
            }
            let after = rewrite(before)?;
            if after != before {
                let opening = opening_range(text, node)?;
                let now = tag.unwrap_or_else(|| (opening.clone(), text[opening].to_owned()));
                tag = Some((now.0, set_xml_attribute(&now.1, name, &xml_attr(&after))?));
            }
        }
        edits.extend(tag);
        if !names.contains(&node.tag_name().name()) {
            continue;
        }
        for child in node.children().filter(Node::is_text) {
            let before = child.text().unwrap_or_default();
            let after = rewrite(before)?;
            if after != before {
                edits.push((child.range(), xml_text(&after)));
            }
        }
    }
    // Found in the order of the text: a document has many formulas.
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, replacement) in edits {
        out.push_str(&text[at..range.start]);
        out.push_str(&replacement);
        at = range.end;
    }
    out.push_str(&text[at..]);
    Ok(out)
}

/// The VML drawing `text`, read as text since Excel writes HTML-like markup
/// into it, with the cells and ranges its controls are linked to rewritten
/// by `rewrite`.
fn rewrite_vml_links(text: &str, rewrite: impl Fn(&str) -> Result<String>) -> Result<String> {
    static LINK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(<x:Fmla(?:Link|Range|Txbx|Group|Pict)>)([^<]*)</").unwrap()
    });
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for link in LINK.captures_iter(text) {
        let formula = link.get(2).expect("a group of the pattern");
        let before = xml_unescape(formula.as_str());
        let after = rewrite(&before)?;
        if after != before {
            out.push_str(&text[at..formula.start()]);
            out.push_str(&xml_text(&after));
            at = formula.end();
        }
    }
    out.push_str(&text[at..]);
    Ok(out)
}

fn xml_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The VML drawing `text` with its shapes renumbered into the block `block`
/// of shape IDs, as Excel numbers the notes of each sheet apart.
fn renumbered_vml(text: &str, block: u32) -> Result<String> {
    static IDMAP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(<o:idmap\b[^>]*\bdata=")[^"]*""#).unwrap()
    });
    static SHAPE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"_x0000_s(\d+)").unwrap());
    let text = IDMAP.replace_all(text, format!("${{1}}{block}\""));
    let mut failed = None;
    let text = SHAPE.replace_all(&text, |captures: &regex::Captures<'_>| {
        match captures[1].parse::<u32>() {
            Ok(number) => format!("_x0000_s{}", block * 1024 + number % 1024),
            Err(error) => {
                failed = Some(error);
                captures[0].to_owned()
            }
        }
    });
    if let Some(error) = failed {
        bail!("invalid VML shape ID: {error}");
    }
    Ok(text.into_owned())
}

/// The highest block of shape IDs the VML drawings of the package use.
fn vml_block(writing: &Writing<'_>) -> Result<u32> {
    static DATA: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"<o:idmap\b[^>]*\bdata="([^"]*)""#).unwrap()
    });
    let mut parts: BTreeSet<&String> = writing.book.parts.keys().collect();
    parts.extend(writing.patched.keys());
    let mut highest = 0;
    for part in parts {
        if !part.to_ascii_lowercase().ends_with(".vml") {
            continue;
        }
        let Some(text) = writing.text(part)? else {
            continue;
        };
        for captures in DATA.captures_iter(&text) {
            for number in captures[1].split(',') {
                if let Ok(number) = number.trim().parse::<u32>() {
                    highest = highest.max(number);
                }
            }
        }
    }
    Ok(highest)
}

/// The worksheet part `text` copied for the sheet `name` from the sheet
/// `from`: not selected, its formulas, rules and validations naming the copy
/// and its tables (`tables`) where they name the sheet copied and its.
fn copied_worksheet(
    text: &str,
    from: &str,
    name: &str,
    tables: &[(String, String)],
) -> Result<String> {
    static SELECTED: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"\s+tabSelected="(1|true)""#).unwrap());
    static UID: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"\s+xr:uid="[^"]*""#).unwrap());
    let text = SELECTED.replace_all(text, "");
    let text = UID.replace_all(&text, "");
    rewrite_texts(
        &text,
        &["f", "formula", "formula1", "formula2"],
        |formula| copied_formula(formula, from, name, tables),
    )
}

/// The refusal of a copy of a sheet for a part of the relationship type
/// `kind` that `holder` holds.
fn not_copied(holder: &str, kind: &str) -> anyhow::Error {
    let part = match kind.rsplit('/').next().unwrap_or(kind) {
        "ctrlProp" => "a form control",
        "control" => "an ActiveX control",
        "oleObject" | "package" => "an embedded object",
        "pivotTable" => "a pivot table",
        "threadedComment" => "a threaded comment",
        "queryTable" => "a query table",
        "diagramData" | "diagramLayout" | "diagramQuickStyle" | "diagramColors" => "SmartArt",
        "slicer" => "a slicer",
        "timeline" => "a timeline",
        other => {
            return anyhow::anyhow!(
                "{holder} holds a part ({other}) ARP does not copy; copy the sheet in Excel and import the original again"
            );
        }
    };
    anyhow::anyhow!(
        "{holder} holds {part}, which ARP does not copy; copy the sheet in Excel and import the original again"
    )
}

/// The relationships of the copy of the worksheet part `source`, written as
/// `part`, with the parts they target copied for it: comments, notes,
/// drawings, tables (named as `tables` names them) and printer settings.
/// Links and images are shared.
fn copy_relationships(
    writing: &mut Writing<'_>,
    source: &str,
    part: &str,
    id: &str,
    tables: &[(String, String)],
    sheets: (&str, &str),
) -> Result<()> {
    let Some(rels) = writing.text(&relationships_part(source)?)? else {
        return Ok(());
    };
    let doc = xml(rels.as_bytes())?;
    let mut copied = rels.clone();
    let mut edits = vec![];
    for rel in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
    {
        let kind = rel.attribute("Type").context("relationship type missing")?;
        let target = rel
            .attribute("Target")
            .context("relationship target missing")?;
        if rel.attribute("TargetMode") == Some("External")
            || SHARED.iter().any(|s| kind.ends_with(s))
        {
            continue;
        }
        let target_part = relationship_target(source, target)?;
        let bytes = writing
            .book
            .parts
            .get(&target_part)
            .with_context(|| format!("{target_part} is missing"))?
            .clone();
        let new_part = if kind.ends_with("/comments") {
            free_part(writing, "xl", "comments", "xml")
        } else if kind.ends_with("/vmlDrawing") {
            free_part(writing, "xl/drawings", "vmlDrawing", "vml")
        } else if kind.ends_with("/printerSettings") {
            let extension = target_part.rsplit_once('.').map_or("bin", |(_, e)| e);
            free_part(writing, "xl/printerSettings", "printerSettings", extension)
        } else if kind.ends_with("/drawing") {
            copied_drawing_part(id)
        } else if kind.ends_with("/table") {
            free_part(writing, "xl/tables", "table", "xml")
        } else {
            return Err(not_copied("the sheet", kind));
        };
        let bytes = if kind.ends_with("/vmlDrawing") {
            let block = vml_block(writing)? + 1;
            renumbered_vml(std::str::from_utf8(&bytes)?, block)?.into_bytes()
        } else if kind.ends_with("/table") {
            copied_table(writing, std::str::from_utf8(&bytes)?, tables, sheets)?.into_bytes()
        } else if kind.ends_with("/drawing") {
            copied_shapes(&bytes, sheets)?
        } else {
            bytes
        };
        if kind.ends_with("/drawing") {
            copy_drawing_relationships(writing, &target_part, &new_part, id, sheets)?;
        }
        add_part(writing, &new_part, bytes, &target_part)?;
        let opening = opening_range(&rels, rel)?;
        let relative = relative_target(part, &new_part)?;
        edits.push((
            opening.clone(),
            set_xml_attribute(&rels[opening], "Target", &relative)?,
        ));
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, replacement) in edits {
        copied.replace_range(range, &replacement);
    }
    writing.set(&relationships_part(part)?, copied);
    Ok(())
}

/// The drawing part `bytes` of the sheet `sheets.0` copied for its copy
/// `sheets.1`: the shapes showing a cell of the sheet show the copy's.
fn copied_shapes(bytes: &[u8], (from, name): (&str, &str)) -> Result<Vec<u8>> {
    let text = rewrite_named(std::str::from_utf8(bytes)?, &[], &SHOWN_CELLS, |formula| {
        copied_sheet_formula(formula, from, name)
    })?;
    Ok(text.into_bytes())
}

/// The table part `text` copied with the name `tables` give it, an ID no
/// table of the package has, and its formulas naming the copy `sheets.1`
/// where they name the sheet `sheets.0` copied.
fn copied_table(
    writing: &Writing<'_>,
    text: &str,
    tables: &[(String, String)],
    sheets: (&str, &str),
) -> Result<String> {
    static UID: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"\s+xr\d*:uid="[^"]*""#).unwrap());
    let doc = xml(text.as_bytes())?;
    let root = doc.root_element();
    let name = root
        .attribute("displayName")
        .context("table without its name")?;
    let new = tables
        .iter()
        .find(|(old, _)| old.eq_ignore_ascii_case(name))
        .map(|(_, new)| new)
        .with_context(|| format!("no name for the copy of the table {name}"))?;
    let mut highest = 0u64;
    let mut parts: BTreeSet<&String> = writing.book.parts.keys().collect();
    parts.extend(writing.patched.keys());
    for part in parts {
        if !part.starts_with("xl/tables/") || !part.ends_with(".xml") {
            continue;
        }
        if let Some(other) = writing.text(part)?
            && let Ok(other) = xml(other.as_bytes())
            && let Some(id) = other
                .root_element()
                .attribute("id")
                .and_then(|id| id.parse().ok())
        {
            highest = highest.max(id);
        }
    }
    let opening = opening_range(text, root)?;
    let mut tag = text[opening.clone()].to_owned();
    tag = set_xml_attribute(&tag, "id", &(highest + 1).to_string())?;
    tag = set_xml_attribute(&tag, "name", new)?;
    tag = set_xml_attribute(&tag, "displayName", new)?;
    let mut out = text.to_owned();
    out.replace_range(opening, &tag);
    let out = UID.replace_all(&out, "");
    rewrite_texts(&out, &TABLE_FORMULAS, |formula| {
        copied_formula(formula, sheets.0, sheets.1, tables)
    })
}

/// The relationships of the drawing part `source` given to its copy `part`
/// for the copy the operation `id` makes of the sheet `sheets.0` named
/// `sheets.1`: images and links shared, charts copied.
fn copy_drawing_relationships(
    writing: &mut Writing<'_>,
    source: &str,
    part: &str,
    id: &str,
    sheets: (&str, &str),
) -> Result<()> {
    let Some(rels) = writing.text(&relationships_part(source)?)? else {
        return Ok(());
    };
    let doc = xml(rels.as_bytes())?;
    let mut edits = vec![];
    for rel in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
    {
        let kind = rel.attribute("Type").context("relationship type missing")?;
        if rel.attribute("TargetMode") == Some("External")
            || SHARED.iter().any(|s| kind.ends_with(s))
        {
            continue;
        }
        if !kind.ends_with("/chart") {
            return Err(not_copied("the sheet's drawing", kind));
        }
        let target = rel
            .attribute("Target")
            .context("relationship target missing")?;
        let chart = relationship_target(source, target)?;
        let copied = copied_chart_part(id, &chart);
        copy_chart(writing, &chart, &copied, id, sheets)?;
        let opening = opening_range(&rels, rel)?;
        edits.push((
            opening.clone(),
            set_xml_attribute(&rels[opening], "Target", &relative_target(part, &copied)?)?,
        ));
    }
    let mut copied = rels.clone();
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, replacement) in edits {
        copied.replace_range(range, &replacement);
    }
    writing.set(&relationships_part(part)?, copied);
    Ok(())
}

/// The chart part `source` copied as `part` for the copy the operation `id`
/// makes of the sheet `sheets.0` named `sheets.1`, its series naming the
/// copy, with its style, colors and shapes beside it; its pictures and links
/// are shared.
fn copy_chart(
    writing: &mut Writing<'_>,
    source: &str,
    part: &str,
    id: &str,
    (from, name): (&str, &str),
) -> Result<()> {
    let text = writing
        .text(source)?
        .with_context(|| format!("{source} is missing"))?;
    let text = rewrite_texts(&text, &["f"], |formula| {
        copied_sheet_formula(formula, from, name)
    })?;
    add_part(writing, part, text.into_bytes(), source)?;
    let Some(rels) = writing.text(&relationships_part(source)?)? else {
        return Ok(());
    };
    let doc = xml(rels.as_bytes())?;
    let mut edits = vec![];
    for rel in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
    {
        let kind = rel.attribute("Type").context("relationship type missing")?;
        if rel.attribute("TargetMode") == Some("External")
            || SHARED.iter().any(|s| kind.ends_with(s))
        {
            continue;
        }
        let own = [
            "/chartStyle",
            "/chartColorStyle",
            "/chartUserShapes",
            "/themeOverride",
        ];
        if !own.iter().any(|own| kind.ends_with(own)) {
            return Err(not_copied("the sheet's chart", kind));
        }
        let target = rel
            .attribute("Target")
            .context("relationship target missing")?;
        let target = relationship_target(source, target)?;
        let copied = copied_chart_part(id, &target);
        let mut bytes = writing
            .book
            .parts
            .get(&target)
            .with_context(|| format!("{target} is missing"))?
            .clone();
        if kind.ends_with("/chartUserShapes") {
            bytes = copied_shapes(&bytes, (from, name))?;
            copy_drawing_relationships(writing, &target, &copied, id, (from, name))?;
        }
        add_part(writing, &copied, bytes, &target)?;
        let opening = opening_range(&rels, rel)?;
        edits.push((
            opening.clone(),
            set_xml_attribute(&rels[opening], "Target", &relative_target(part, &copied)?)?,
        ));
    }
    let mut copied = rels.clone();
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, replacement) in edits {
        copied.replace_range(range, &replacement);
    }
    writing.set(&relationships_part(part)?, copied);
    Ok(())
}

/// The defined names of the workbook `text` for a sheet put at `index`: the
/// sheets' own names from there on moved one place, and for a copy of the
/// sheet at `source` (its place before), its own names and the workbook's
/// names referring to it, given to the copy and naming it.
fn names_for(text: &str, index: usize, copy: Option<(usize, &str, &str)>) -> Result<String> {
    let doc = xml(text.as_bytes())?;
    let Some(list) = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name((NS, "definedNames")))
    else {
        return Ok(text.to_owned());
    };
    let mut edits = vec![];
    let mut added = String::new();
    let names: Vec<Node<'_, '_>> = list
        .children()
        .filter(|n| n.has_tag_name((NS, "definedName")))
        .collect();
    let local = |node: &Node<'_, '_>| {
        node.attribute("localSheetId")
            .and_then(|id| id.parse::<usize>().ok())
    };
    for node in &names {
        if let Some(sheet) = local(node)
            && sheet >= index
        {
            let opening = opening_range(text, *node)?;
            edits.push((
                opening.clone(),
                set_xml_attribute(&text[opening], "localSheetId", &(sheet + 1).to_string())?,
            ));
        }
    }
    if let Some((source, from, name)) = copy {
        let raw = |node: &Node<'_, '_>| &text[node.range()];
        for node in &names {
            let formula = node.text().unwrap_or_default();
            let renamed = copied_sheet_formula(formula, from, name)?;
            let label = node.attribute("name").unwrap_or_default();
            let own = local(node) == Some(source);
            let referring = local(node).is_none()
                && renamed != formula
                && !names.iter().any(|other| {
                    local(other) == Some(source) && other.attribute("name") == Some(label)
                });
            if !own && !referring {
                continue;
            }
            let element = raw(node);
            let (opening, _) = xml_opening(element)?;
            let opening = set_xml_attribute(opening, "localSheetId", &index.to_string())?;
            let tag = element_tag(&opening)?;
            added.push_str(&format!("{opening}{}</{tag}>", xml_text(&renamed)));
        }
    }
    edits.sort_by_key(|(range, _): &(std::ops::Range<usize>, String)| {
        std::cmp::Reverse(range.start)
    });
    let mut out = text.to_owned();
    for (range, replacement) in edits {
        out.replace_range(range, &replacement);
    }
    if !added.is_empty() {
        let doc = xml(out.as_bytes())?;
        let list = doc
            .root_element()
            .children()
            .find(|n| n.has_tag_name((NS, "definedNames")))
            .context("defined names missing")?;
        let raw = &out[list.range()];
        let close = list.range().start + raw.rfind("</").context("invalid definedNames")?;
        out.insert_str(close, &added);
    }
    Ok(out)
}

/// Parts written by name, and parts removed.
type Parts = (BTreeMap<String, Vec<u8>>, BTreeSet<String>);

/// The parts of the workbook `book` with the sheets `operations` add: their
/// worksheet parts and what those relate to, and the workbook's list of
/// sheets, names and relationships.
pub(super) fn add_sheets(book: &Workbook, operations: &[SheetOperation]) -> Result<Parts> {
    static ROW_HEIGHT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"<(?:\w+:)?sheetFormatPr\b[^>]*\bdefaultRowHeight="([^"]+)""#).unwrap()
    });
    let tables = copied_tables(&book.sheets, operations)?;
    let mut writing = Writing {
        book,
        patched: BTreeMap::new(),
        removed: BTreeSet::new(),
    };
    let workbook_part = "xl/workbook.xml";
    for operation in operations {
        let part = sheet_part(&operation.id);
        let text = writing
            .text(workbook_part)?
            .context("workbook part missing")?;
        let doc = xml(text.as_bytes())?;
        let sheets_node = doc
            .root_element()
            .children()
            .find(|n| n.has_tag_name((NS, "sheets")))
            .context("workbook without sheets")?;
        let listed: Vec<Node<'_, '_>> = sheets_node
            .children()
            .filter(|n| n.has_tag_name((NS, "sheet")))
            .collect();
        let named = |name: &str| {
            listed.iter().position(|n| {
                n.attribute("name")
                    .is_some_and(|other| same_name(other, name))
            })
        };
        ensure!(
            named(&operation.name).is_none(),
            "the workbook has a sheet named {} already",
            operation.name
        );
        let index = match &operation.next_to {
            Some((sheet, after)) => {
                named(sheet).with_context(|| format!("{sheet} is no sheet of the workbook"))?
                    + usize::from(*after)
            }
            None => listed.len(),
        };
        let sheet_id = listed
            .iter()
            .filter_map(|n| n.attribute("sheetId").and_then(|id| id.parse::<u64>().ok()))
            .max()
            .unwrap_or(0)
            + 1;
        // The worksheet part.
        let first_part = book
            .sheets
            .first()
            .map(|sheet| string(&sheet["part"]))
            .transpose()?
            .context("workbook without worksheets")?
            .to_owned();
        let copy = match &operation.from {
            Some(from) => {
                let source = book
                    .sheets
                    .iter()
                    .position(|sheet| sheet["name"] == from.as_str())
                    .with_context(|| format!("{from} is no worksheet of the workbook"))?;
                let source_part = string(&book.sheets[source]["part"])?.to_owned();
                let source_text = writing.text(&source_part)?.context("worksheet missing")?;
                let names = tables.get(&operation.id).map_or(&[][..], Vec::as_slice);
                let copied = copied_worksheet(&source_text, from, &operation.name, names)?;
                copy_relationships(
                    &mut writing,
                    &source_part,
                    &part,
                    &operation.id,
                    names,
                    (from, &operation.name),
                )?;
                add_part(&mut writing, &part, copied.into_bytes(), &source_part)?;
                let source_index = named(from).context("copied sheet missing")?;
                Some((source_index, from.as_str()))
            }
            None => {
                let first = writing.text(&first_part)?.context("worksheet missing")?;
                let height = ROW_HEIGHT
                    .captures(&first)
                    .map(|c| c[1].to_owned())
                    .unwrap_or_else(|| "15".to_owned());
                let empty = format!(
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{NS}" xmlns:r="{REL}"><dimension ref="A1"/><sheetViews><sheetView workbookViewId="0"/></sheetViews><sheetFormatPr defaultRowHeight="{height}"/><sheetData/><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>"#
                );
                add_part(&mut writing, &part, empty.into_bytes(), &first_part)?;
                if content_type_of(&writing, &part)?.is_none() {
                    writing.content_type("xml", WORKSHEET, Some(&format!("/{part}")))?;
                }
                None
            }
        };
        // The workbook's relationship to it, its place among the sheets and
        // its names.
        let relationship = writing.relate(
            workbook_part,
            &format!("{REL}/worksheet"),
            &relative_target(workbook_part, &part)?,
            false,
        )?;
        let text = writing
            .text(workbook_part)?
            .context("workbook part missing")?;
        let doc = xml(text.as_bytes())?;
        let sheets_node = doc
            .root_element()
            .children()
            .find(|n| n.has_tag_name((NS, "sheets")))
            .context("workbook without sheets")?;
        let listed: Vec<Node<'_, '_>> = sheets_node
            .children()
            .filter(|n| n.has_tag_name((NS, "sheet")))
            .collect();
        let prefix = element_tag(&text[sheets_node.range()])?
            .strip_suffix("sheets")
            .context("invalid sheets tag")?
            .to_owned();
        let element = format!(
            r#"<{prefix}sheet name="{}" sheetId="{sheet_id}" xmlns:r="{REL}" r:id="{}"/>"#,
            xml_attr(&operation.name),
            xml_attr(&relationship)
        );
        let at = match listed.get(index) {
            Some(next) => next.range().start,
            None => {
                let raw = &text[sheets_node.range()];
                sheets_node.range().start + raw.rfind("</").context("invalid sheets")?
            }
        };
        let mut updated = text.clone();
        updated.insert_str(at, &element);
        // The views count sheets by place.
        let doc = xml(updated.as_bytes())?;
        let mut edits = vec![];
        for view in doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "workbookView")))
        {
            let opening = opening_range(&updated, view)?;
            let mut tag = updated[opening.clone()].to_owned();
            for attribute in ["activeTab", "firstSheet"] {
                if let Some(place) = view
                    .attribute(attribute)
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|place| *place >= index)
                {
                    tag = set_xml_attribute(&tag, attribute, &(place + 1).to_string())?;
                }
            }
            edits.push((opening, tag));
        }
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, replacement) in edits {
            updated.replace_range(range, &replacement);
        }
        let copy = copy.map(|(source, from)| (source, from, operation.name.as_str()));
        let updated = names_for(&updated, index, copy)?;
        writing.set(workbook_part, updated);
    }
    let Writing {
        patched, removed, ..
    } = writing;
    Ok((patched, removed))
}

/// Refuses the sheets `operations` add to the workbook `book` when one is the
/// copy of a sheet holding what is not copied.
pub fn ensure_sheets_copied(book: &Workbook, operations: &[SheetOperation]) -> Result<()> {
    add_sheets(book, operations).map(|_| ())
}

/// A sheet the workbook part lists.
struct ListedSheet {
    name: String,
    /// The part it is written in.
    part: String,
    /// Whether it is a worksheet, and no chart sheet.
    worksheet: bool,
}

/// The workbook part's sheets, in order.
fn listed_sheets(writing: &Writing<'_>) -> Result<Vec<ListedSheet>> {
    let workbook = "xl/workbook.xml";
    let text = writing.text(workbook)?.context("workbook part missing")?;
    let rels = writing
        .text(&relationships_part(workbook)?)?
        .context("workbook relationships missing")?;
    let rels = xml(rels.as_bytes())?;
    let rels = Relationships::new(&rels);
    let doc = xml(text.as_bytes())?;
    let mut listed = vec![];
    for sheet in doc.descendants().filter(|n| n.has_tag_name((NS, "sheet"))) {
        let id = sheet
            .attribute((REL, "id"))
            .context("sheet without its part")?;
        let (kind, target) = rels.get(id)?.context("sheet relationship missing")?;
        listed.push(ListedSheet {
            name: sheet
                .attribute("name")
                .context("sheet without its name")?
                .to_owned(),
            part: relationship_target(workbook, target)?,
            worksheet: kind.ends_with("/worksheet"),
        });
    }
    Ok(listed)
}

/// The members of a table part holding formulas.
const TABLE_FORMULAS: [&str; 2] = ["calculatedColumnFormula", "totalsRowFormula"];
/// The members of a worksheet or chart part holding formulas.
const FORMULAS: [&str; 4] = ["f", "formula", "formula1", "formula2"];

/// Every part of the package `writing` holding formulas that may name a
/// sheet: the worksheets, the charts, the tables, the drawings, the form
/// controls and the data connections.
fn formula_parts(writing: &Writing<'_>) -> Result<Vec<String>> {
    let mut parts: Vec<String> = listed_sheets(writing)?
        .into_iter()
        .map(|sheet| sheet.part)
        .collect();
    let mut all: BTreeSet<&String> = writing.book.parts.keys().collect();
    all.extend(writing.patched.keys());
    parts.extend(
        all.into_iter()
            .filter(|part| {
                [
                    "xl/charts/chart",
                    "xl/tables/",
                    "xl/drawings/",
                    "xl/ctrlProps/",
                    "xl/connections.xml",
                ]
                .iter()
                .any(|start| part.starts_with(start))
                    && (part.ends_with(".xml") || part.ends_with(".vml"))
            })
            .filter(|part| !writing.removed.contains(*part))
            .cloned(),
    );
    Ok(parts)
}

/// Rewrites the formulas of the parts of the package `writing`
/// ([`formula_parts`]) and its defined names as `followed` leaves them.
fn rewrite_workbook_formulas(writing: &mut Writing<'_>, followed: &SheetsFollowed) -> Result<()> {
    let rewrite = &|formula: &str| followed.formula(formula);
    for part in formula_parts(writing)? {
        let Some(text) = writing.text(&part)? else {
            continue;
        };
        let updated = if part.ends_with(".vml") {
            rewrite_vml_links(&text, rewrite)?
        } else {
            let (names, attributes): (&[&str], &[&str]) = if part.starts_with("xl/charts/") {
                (&["f"], &[])
            } else if part.starts_with("xl/tables/") {
                (&TABLE_FORMULAS, &[])
            } else if part.starts_with("xl/drawings/") {
                (&[], &SHOWN_CELLS)
            } else if part.starts_with("xl/ctrlProps/") {
                (&[], &LINKED_CELLS)
            } else if part == "xl/connections.xml" {
                // The cells their parameters read.
                (&[], &["cell"])
            } else {
                (&FORMULAS, &CONTROLLED_CELLS)
            };
            rewrite_named(&text, names, attributes, rewrite)?
        };
        if updated != text {
            writing.set(&part, updated);
        }
    }
    let workbook = "xl/workbook.xml";
    let text = writing.text(workbook)?.context("workbook part missing")?;
    let updated = rewrite_texts(&text, &["definedName"], rewrite)?;
    if updated != text {
        writing.set(workbook, updated);
    }
    Ok(())
}

/// Refuses the changes `changed` (by the names of the sheets in lowercase) of
/// a sheet a pivot cache reads from.
fn ensure_no_pivot_source(
    writing: &Writing<'_>,
    changed: &BTreeMap<String, &SheetChange>,
) -> Result<()> {
    let mut all: BTreeSet<&String> = writing.book.parts.keys().collect();
    all.extend(writing.patched.keys());
    for part in all {
        if !part.starts_with("xl/pivotCache/") || !part.ends_with(".xml") {
            continue;
        }
        let Some(text) = writing.text(part)? else {
            continue;
        };
        let doc = xml(text.as_bytes())?;
        for source in doc
            .descendants()
            .filter(|n| n.tag_name().name() == "worksheetSource")
            .filter_map(|n| n.attribute("sheet"))
        {
            if let Some(change) = changed.get(&source.to_lowercase()) {
                bail!(
                    "a pivot table reads from {}; rename or delete it in Excel",
                    change.sheet
                );
            }
        }
    }
    Ok(())
}

/// The names in lowercase of the tables the worksheet part `part` holds.
fn tables_of(writing: &Writing<'_>, part: &str) -> Result<Vec<String>> {
    let Some(rels) = writing.text(&relationships_part(part)?)? else {
        return Ok(vec![]);
    };
    let doc = xml(rels.as_bytes())?;
    let mut tables = vec![];
    for rel in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
        .filter(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/table")))
    {
        let target = relationship_target(part, rel.attribute("Target").unwrap_or_default())?;
        if let Some(table) = writing.text(&target)? {
            let table = xml(table.as_bytes())?;
            if let Some(name) = table.root_element().attribute("displayName") {
                tables.push(name.to_lowercase());
            }
        }
    }
    Ok(tables)
}

/// Renames and deletes the sheets `changes` name in the package `writing`, as
/// Excel does: the formulas, validations, conditional formats, chart series,
/// shapes, controls, connections and names naming a renamed sheet name it so, and those
/// naming a deleted one, or its tables, read `#REF!` ([`SheetsFollowed`]). The
/// names of a deleted sheet and the parts only it uses go, and what counts
/// the sheets by place is moved. Links are left as they are, as Excel leaves
/// them.
fn change_in(writing: &mut Writing<'_>, changes: &[SheetChange]) -> Result<()> {
    let workbook = "xl/workbook.xml";
    let changed: BTreeMap<String, &SheetChange> = changes
        .iter()
        .map(|change| (change.sheet.to_lowercase(), change))
        .collect();
    ensure_no_pivot_source(writing, &changed)?;
    let listed = listed_sheets(writing)?;
    let known: BTreeSet<String> = listed
        .iter()
        .map(|sheet| sheet.name.to_lowercase())
        .collect();
    for (name, change) in &changed {
        ensure!(
            known.contains(name),
            "{} is no sheet of the workbook",
            change.sheet
        );
    }
    let deleted: Vec<bool> = listed
        .iter()
        .map(|sheet| {
            changed
                .get(&sheet.name.to_lowercase())
                .is_some_and(|change| change.name.is_none())
        })
        .collect();
    let gone = || listed.iter().zip(&deleted).filter(|(_, gone)| **gone);
    let mut tables = BTreeSet::new();
    for (sheet, _) in gone() {
        tables.extend(tables_of(writing, &sheet.part)?);
    }
    let relationships = change_workbook(writing, &changed, &deleted)?;
    if deleted.contains(&true) {
        let mut parts: BTreeSet<String> = gone().map(|(sheet, _)| sheet.part.clone()).collect();
        // The order in which cells are calculated is made again by Excel.
        let rels_part = relationships_part(workbook)?;
        let rels = writing
            .text(&rels_part)?
            .context("workbook relationships missing")?;
        let doc = xml(rels.as_bytes())?;
        let mut edits = vec![];
        for rel in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
        {
            let calc_chain = rel
                .attribute("Type")
                .is_some_and(|t| t.ends_with("/calcChain"));
            if calc_chain {
                parts.insert("xl/calcChain.xml".to_owned());
            }
            if calc_chain
                || rel
                    .attribute("Id")
                    .is_some_and(|id| relationships.contains(id))
            {
                edits.push((rel.range(), String::new()));
            }
        }
        let updated = splice(&rels, edits, "relationship")?;
        writing.set(&rels_part, updated);
        // The parts only they use, those only these use, and so on.
        let referred = referrers(writing)?;
        loop {
            let more: Vec<String> = referred
                .iter()
                .filter(|(target, from)| {
                    !parts.contains(*target) && from.iter().all(|from| parts.contains(from))
                })
                .map(|(target, _)| target.clone())
                .collect();
            if more.is_empty() {
                break;
            }
            parts.extend(more);
        }
        remove_parts(writing, &parts)?;
    }
    let followed = SheetsFollowed::new(
        listed
            .iter()
            .filter(|sheet| sheet.worksheet)
            .map(|sheet| sheet.name.as_str()),
        changes.iter().map(SheetChange::given),
        tables,
    );
    rewrite_workbook_formulas(writing, &followed)
}

/// The workbook part of the package `writing` with the sheets `changed` (by
/// their names in lowercase) renamed and deleted, `deleted` telling of each
/// sheet in order whether it goes: their entries, their own names, and the
/// places of the others in the names and the views. Returns the IDs of the
/// relationships of the sheets deleted.
fn change_workbook(
    writing: &mut Writing<'_>,
    changed: &BTreeMap<String, &SheetChange>,
    deleted: &[bool],
) -> Result<BTreeSet<String>> {
    let workbook = "xl/workbook.xml";
    let text = writing.text(workbook)?.context("workbook part missing")?;
    let doc = xml(text.as_bytes())?;
    // How many sheets are kept before each place.
    let mut kept = 0;
    let places: Vec<usize> = deleted
        .iter()
        .map(|gone| {
            let place = kept;
            kept += usize::from(!gone);
            place
        })
        .collect();
    let place_of = |node: Node<'_, '_>, attribute: &str| {
        node.attribute(attribute)
            .and_then(|place| place.parse::<usize>().ok())
            .filter(|place| *place < places.len())
    };
    let mut edits = vec![];
    let mut relationships = BTreeSet::new();
    for node in doc.descendants().filter(Node::is_element) {
        if node.has_tag_name((NS, "sheet")) {
            let change = node
                .attribute("name")
                .and_then(|name| changed.get(&name.to_lowercase()));
            match change.map(|change| &change.name) {
                None => {}
                Some(None) => {
                    relationships.extend(node.attribute((REL, "id")).map(str::to_owned));
                    edits.push((node.range(), String::new()));
                }
                Some(Some(name)) => {
                    let opening = opening_range(&text, node)?;
                    let tag = set_xml_attribute(&text[opening.clone()], "name", &xml_attr(name))?;
                    edits.push((opening, tag));
                }
            }
        } else if node.has_tag_name((NS, "definedName")) {
            let Some(local) = place_of(node, "localSheetId") else {
                continue;
            };
            if deleted[local] {
                edits.push((node.range(), String::new()));
            } else if places[local] != local {
                let opening = opening_range(&text, node)?;
                let place = places[local].to_string();
                let tag = set_xml_attribute(&text[opening.clone()], "localSheetId", &place)?;
                edits.push((opening, tag));
            }
        } else if node.has_tag_name((NS, "workbookView")) {
            let opening = opening_range(&text, node)?;
            let mut tag = text[opening.clone()].to_owned();
            for attribute in ["activeTab", "firstSheet"] {
                // The sheet after a deleted one takes its place.
                if let Some(place) = place_of(node, attribute)
                    && let now = places[place].min(kept.saturating_sub(1))
                    && now != place
                {
                    tag = set_xml_attribute(&tag, attribute, &now.to_string())?;
                }
            }
            edits.push((opening, tag));
        }
    }
    let updated = splice(&text, edits, "workbook")?;
    writing.set(workbook, updated);
    Ok(relationships)
}

/// The internal parts each relationship part of the package `writing`
/// targets, with the parts relating to them.
fn referrers(writing: &Writing<'_>) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut all: BTreeSet<&String> = writing.book.parts.keys().collect();
    all.extend(writing.patched.keys());
    let mut referred: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for rels_part in all.into_iter().filter(|p| p.ends_with(".rels")) {
        let Some(rels) = writing.text(rels_part)? else {
            continue;
        };
        // The part these relationships are of: `dir/_rels/name.rels` → `dir/name`.
        let Some((directory, file)) = rels_part.rsplit_once("_rels/") else {
            continue;
        };
        let source = format!("{directory}{}", file.trim_end_matches(".rels"));
        let doc = xml(rels.as_bytes())?;
        for rel in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
            .filter(|n| n.attribute("TargetMode") != Some("External"))
        {
            let target = rel.attribute("Target").unwrap_or_default();
            if let Ok(target) = relationship_target(&source, target) {
                referred.entry(target).or_default().insert(source.clone());
            }
        }
    }
    Ok(referred)
}

/// Takes the parts `parts` out of the package `writing`, with their
/// relationships and content types.
fn remove_parts(writing: &mut Writing<'_>, parts: &BTreeSet<String>) -> Result<()> {
    let mut names = BTreeSet::new();
    for part in parts {
        for part in [part.clone(), relationships_part(part)?] {
            writing.patched.remove(&part);
            names.insert(format!("/{part}"));
            if writing.book.parts.contains_key(&part) {
                writing.removed.insert(part);
            }
        }
    }
    let types = writing
        .text("[Content_Types].xml")?
        .context("package without content types")?;
    let doc = xml(types.as_bytes())?;
    let edits: Vec<_> = doc
        .root_element()
        .children()
        .filter(|n| {
            n.has_tag_name((CONTENT_TYPES, "Override"))
                && n.attribute("PartName")
                    .is_some_and(|name| names.contains(name))
        })
        .map(|node| (node.range(), String::new()))
        .collect();
    if !edits.is_empty() {
        writing.set(
            "[Content_Types].xml",
            splice(&types, edits, "content type")?,
        );
    }
    Ok(())
}

impl Workbook {
    /// Whether a formula of a cell holds a 3-D reference.
    pub(super) fn formula_spans_sheets(&self) -> Result<bool> {
        let named = (self.cells.iter().flatten())
            .filter_map(|cell| cell.formula.as_deref())
            .filter(|formula| formula.contains('!'));
        for formula in named {
            if super::references::spans_sheets(formula)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Takes the results of the formulas of the package `writing` away and has
/// Excel calculate them when it opens the workbook.
fn take_results(writing: &mut Writing<'_>) -> Result<()> {
    let book = writing.book;
    for (index, sheet) in book.sheets.iter().enumerate() {
        let part = string(&sheet["part"])?;
        if !book.sheet_has_formulas(index) {
            continue;
        }
        if let Some(text) = writing.text(part)?
            && let Some(text) = super::writeback::without_results(&text)?
        {
            writing.set(part, text);
        }
    }
    let workbook = "xl/workbook.xml";
    let text = writing.text(workbook)?.context("workbook part missing")?;
    let updated = super::writeback::request_full_calculation(&text)?;
    if updated != text {
        writing.set(workbook, updated);
    }
    Ok(())
}

/// Deletes and renames the sheets `changes` name in the workbook at `path`,
/// which the other edits wrote, and takes the results of its formulas away
/// when they are `stale`, returning the parts changed and removed.
pub(super) fn change_sheets(
    path: &Path,
    changes: &[SheetChange],
    stale: bool,
) -> Result<Vec<String>> {
    if changes.is_empty() && !stale {
        return Ok(vec![]);
    }
    let book = Workbook::open(path)?;
    let mut writing = Writing {
        book: &book,
        patched: BTreeMap::new(),
        removed: BTreeSet::new(),
    };
    if !changes.is_empty() {
        change_in(&mut writing, changes)?;
    }
    if stale {
        take_results(&mut writing)?;
    }
    let Writing {
        patched, removed, ..
    } = writing;
    let staged = path.with_extension(format!(
        "changed.{}",
        path.extension()
            .context("workbook without an extension")?
            .to_string_lossy()
    ));
    write_archive_without(&book.raw, &staged, &patched, &removed)?;
    let read = Workbook::open(&staged)?;
    let names: BTreeSet<&str> = read
        .sheets
        .iter()
        .filter_map(|sheet| sheet["name"].as_str())
        .collect();
    for change in changes {
        let present = |name: &str| names.contains(name);
        match &change.name {
            Some(name) => ensure!(present(name), "the sheet {} was not renamed", change.sheet),
            None => ensure!(
                !present(&change.sheet),
                "the sheet {} was not deleted",
                change.sheet
            ),
        }
    }
    fs::rename(&staged, path)?;
    let mut parts: Vec<String> = patched.into_keys().collect();
    parts.extend(removed);
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_names_follow_excel() {
        assert!(sheet_name_problem("一覧 (2)").is_none());
        assert!(sheet_name_problem("a/b").is_some());
        assert!(sheet_name_problem("'a").is_some());
        assert!(sheet_name_problem(&"x".repeat(32)).is_some());
        assert!(sheet_name_problem("history").is_some());
    }

    #[test]
    fn copies_name_themselves_where_formulas_name_the_sheet_copied() {
        assert_eq!(
            copied_sheet_formula("Src!A1*2+Other!B2+'src'!C3", "Src", "Src (2)").unwrap(),
            "'Src (2)'!A1*2+Other!B2+'Src (2)'!C3"
        );
        assert_eq!(
            copied_sheet_formula("A1+一覧!B2", "一覧", "一覧2").unwrap(),
            "A1+一覧2!B2"
        );
    }

    #[test]
    fn copied_tables_are_named_as_excel_names_them() {
        let sheet = |name: &str, tables: &[&str]| json!({"name":name,"tables":tables.iter().map(|t| json!({"name":t})).collect::<Vec<_>>()});
        let copy = |id: &str| SheetOperation {
            id: id.to_owned(),
            name: format!("copy {id}"),
            from: Some("S".to_owned()),
            next_to: None,
        };
        let names = |tables: &[&str]| {
            copied_tables(&[sheet("S", tables)], &[copy("a"), copy("b")]).unwrap()
        };
        let pairs = |list: &[(&str, &str)]| {
            list.iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect::<Vec<_>>()
        };
        let data = names(&["Data", "Other"]);
        assert_eq!(data["a"], pairs(&[("Data", "Data4"), ("Other", "Other5")]));
        assert_eq!(data["b"], pairs(&[("Data", "Data6"), ("Other", "Other7")]));
        assert_eq!(names(&["Tab1"])["a"], pairs(&[("Tab1", "Tab1_3")]));
        assert_eq!(names(&["Data2"])["a"], pairs(&[("Data2", "Data23")]));
    }

    #[test]
    fn notes_of_a_copy_take_their_own_shape_ids() {
        let vml = r#"<o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout><v:shape id="_x0000_s1025" o:spid="_x0000_s1026"/>"#;
        assert_eq!(
            renumbered_vml(vml, 3).unwrap(),
            r#"<o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="3"/></o:shapelayout><v:shape id="_x0000_s3073" o:spid="_x0000_s3074"/>"#
        );
    }

    use super::super::test_workbook::Package;

    const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
    const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

    /// A relationship part of `(Id, type, target)`.
    fn related(items: &[(&str, &str, &str)]) -> String {
        let items: String = items
            .iter()
            .map(|(id, kind, target)| {
                format!(r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"/>"#)
            })
            .collect();
        format!(r#"<Relationships xmlns="{PKG_REL}">{items}</Relationships>"#)
    }

    fn worksheet(content: &str) -> String {
        format!(r#"<worksheet xmlns="{NS}" xmlns:r="{REL}">{content}</worksheet>"#)
    }

    /// Sheets `S` and `T`, each naming the other; `S` holds a table, a note,
    /// and a drawing with a chart (of its own style) and a picture.
    fn package() -> Package {
        Package::sheet(worksheet(
            r#"<sheetViews><sheetView tabSelected="1" workbookViewId="0"/></sheetViews><sheetData><row r="1"><c r="A1"><f>S!B1+T!A1+SUM(Data[x])</f></c></row></sheetData><drawing r:id="d"/><legacyDrawing r:id="v"/><tableParts count="1"><tablePart r:id="t"/></tableParts>"#,
        ))
        .and_sheet(
            "T",
            worksheet(r#"<sheetData><row r="1"><c r="A1"><f>S!A1*2+SUM(Data[x])</f></c><c r="B1"><f>A1+1</f></c></row></sheetData>"#),
        )
        .workbook_content(
            r#"<bookViews><workbookView activeTab="1" firstSheet="0"/></bookViews><definedNames><definedName name="all">S!$A$1</definedName><definedName name="own" localSheetId="0">S!$B$1</definedName><definedName name="other" localSheetId="1">T!$A$1</definedName></definedNames>"#,
        )
        .part(
            "[Content_Types].xml",
            format!(r#"<Types xmlns="{CONTENT_TYPES}"><Default Extension="xml" ContentType="application/xml"/><Default Extension="vml" ContentType="application/vnd.vml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/xl/tables/table1.xml" ContentType="application/table"/><Override PartName="/xl/charts/chart1.xml" ContentType="application/chart"/></Types>"#),
        )
        .part(
            "xl/worksheets/_rels/sheet1.xml.rels",
            related(&[
                ("d", "drawing", "../drawings/drawing1.xml"),
                ("v", "vmlDrawing", "../drawings/vmlDrawing1.vml"),
                ("c", "comments", "../comments1.xml"),
                ("t", "table", "../tables/table1.xml"),
            ]),
        )
        .part(
            "xl/tables/table1.xml",
            format!(r#"<table xmlns="{NS}" id="4" name="Data" displayName="Data" ref="D1:D3"><tableColumns count="1"><tableColumn id="1" name="x"/></tableColumns></table>"#),
        )
        .part(
            "xl/comments1.xml",
            format!(r#"<comments xmlns="{NS}"><authors><author>a</author></authors><commentList/></comments>"#),
        )
        .part(
            "xl/drawings/vmlDrawing1.vml",
            r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><o:shapelayout><o:idmap v:ext="edit" data="1,5"/></o:shapelayout><v:shape id="_x0000_s1025"/></xml>"#,
        )
        .part(
            "xl/drawings/drawing1.xml",
            format!(r#"<xdr:wsDr xmlns:xdr="{XDR}"/>"#),
        )
        .part(
            "xl/drawings/_rels/drawing1.xml.rels",
            related(&[
                ("c", "chart", "../charts/chart1.xml"),
                ("i", "image", "../media/image1.png"),
            ]),
        )
        .part("xl/media/image1.png", "png")
        .part(
            "xl/charts/chart1.xml",
            format!(r#"<c:chartSpace xmlns:c="{CHART}"><c:chart><c:plotArea><c:barChart><c:ser><c:val><c:numRef><c:f>S!$A$1:$A$3</c:f></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#),
        )
        .part(
            "xl/charts/_rels/chart1.xml.rels",
            related(&[("s", "chartStyle", "style1.xml")]),
        )
        .part("xl/charts/style1.xml", "<style/>")
    }

    fn copy_of(from: &str, name: &str, next_to: Option<(&str, bool)>) -> SheetOperation {
        SheetOperation {
            id: "op1".to_owned(),
            name: name.to_owned(),
            from: (!from.is_empty()).then(|| from.to_owned()),
            next_to: next_to.map(|(sheet, after)| (sheet.to_owned(), after)),
        }
    }

    fn text<'a>(parts: &'a BTreeMap<String, Vec<u8>>, part: &str) -> &'a str {
        let bytes = parts
            .get(part)
            .unwrap_or_else(|| panic!("{part} is not among {:?}", parts.keys()));
        std::str::from_utf8(bytes).unwrap()
    }

    /// The attribute `name` of each element `element` of `text`, in order.
    fn attributes(text: &str, element: &str, name: &str) -> Vec<String> {
        xml(text.as_bytes())
            .unwrap()
            .descendants()
            .filter(|n| n.tag_name().name() == element)
            .map(|n| n.attribute(name).unwrap_or("-").to_owned())
            .collect()
    }

    #[test]
    fn a_copy_takes_the_parts_of_its_sheet_with_names_of_its_own() {
        let book = package().workbook();
        let (parts, removed) =
            add_sheets(&book, &[copy_of("S", "S 2", Some(("S", true)))]).unwrap();
        assert!(removed.is_empty());
        let sheet = text(&parts, "xl/worksheets/sheet-op1.xml");
        assert!(
            sheet.contains("<f>'S 2'!B1+T!A1+SUM(Data3[x])</f>"),
            "{sheet}"
        );
        assert!(!sheet.contains("tabSelected"), "{sheet}");
        // The table, the note's shapes and the drawing are numbered past
        // those there.
        let table = text(&parts, "xl/tables/table2.xml");
        assert_eq!(attributes(table, "table", "displayName"), ["Data3"]);
        assert_eq!(attributes(table, "table", "name"), ["Data3"]);
        assert_eq!(attributes(table, "table", "id"), ["5"]);
        let vml = text(&parts, "xl/drawings/vmlDrawing2.vml");
        assert!(
            vml.contains(r#"data="6""#) && vml.contains("_x0000_s6145"),
            "{vml}"
        );
        assert!(parts.contains_key("xl/comments2.xml"));
        assert_eq!(
            attributes(
                text(&parts, "xl/worksheets/_rels/sheet-op1.xml.rels"),
                "Relationship",
                "Target"
            ),
            [
                "../drawings/drawing-op1.xml",
                "../drawings/vmlDrawing2.vml",
                "../comments2.xml",
                "../tables/table2.xml"
            ]
        );
        let types = text(&parts, "[Content_Types].xml");
        for (part, kind) in [
            ("/xl/tables/table2.xml", "application/table"),
            ("/xl/charts/chart1-op1.xml", "application/chart"),
        ] {
            assert!(
                types.contains(&format!(r#"PartName="{part}" ContentType="{kind}""#)),
                "{types}"
            );
        }
    }

    /// The copy's chart reads the copy's cells; its style is its own, and the
    /// picture beside it is shared.
    #[test]
    fn a_copys_charts_read_the_copy_and_its_pictures_are_shared() {
        let book = package().workbook();
        let (parts, _) = add_sheets(&book, &[copy_of("S", "S 2", None)]).unwrap();
        assert!(text(&parts, "xl/charts/chart1-op1.xml").contains("<c:f>'S 2'!$A$1:$A$3</c:f>"));
        assert_eq!(text(&parts, "xl/charts/style1-op1.xml"), "<style/>");
        assert_eq!(
            attributes(
                text(&parts, "xl/charts/_rels/chart1-op1.xml.rels"),
                "Relationship",
                "Target"
            ),
            ["style1-op1.xml"]
        );
        assert_eq!(
            attributes(
                text(&parts, "xl/drawings/_rels/drawing-op1.xml.rels"),
                "Relationship",
                "Target"
            ),
            ["../charts/chart1-op1.xml", "../media/image1.png"]
        );
    }

    /// The sheets after the new one move one place, and so do their names
    /// and the views; the copy takes the names of its sheet.
    #[test]
    fn the_workbook_counts_the_sheet_put_between_its_sheets() {
        let book = package().workbook();
        let (parts, _) = add_sheets(&book, &[copy_of("S", "S 2", Some(("T", false)))]).unwrap();
        let workbook = text(&parts, "xl/workbook.xml");
        assert_eq!(attributes(workbook, "sheet", "name"), ["S", "S 2", "T"]);
        assert_eq!(attributes(workbook, "sheet", "sheetId"), ["1", "3", "2"]);
        assert_eq!(attributes(workbook, "workbookView", "activeTab"), ["2"]);
        assert_eq!(attributes(workbook, "workbookView", "firstSheet"), ["0"]);
        let doc = xml(workbook.as_bytes()).unwrap();
        let names: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "definedName")))
            .map(|n| {
                (
                    n.attribute("name").unwrap(),
                    n.attribute("localSheetId"),
                    n.text().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("all", None, "S!$A$1"),
                ("own", Some("0"), "S!$B$1"),
                ("other", Some("2"), "T!$A$1"),
                ("all", Some("1"), "'S 2'!$A$1"),
                ("own", Some("1"), "'S 2'!$B$1"),
            ]
        );
    }

    #[test]
    fn an_empty_sheet_is_added_last_with_the_row_height_of_the_first() {
        let book =
            Package::content(r#"<sheetFormatPr defaultRowHeight="18.75"/><sheetData/>"#).workbook();
        let (parts, _) = add_sheets(&book, &[copy_of("", "新規 & 追加", None)]).unwrap();
        let sheet = text(&parts, "xl/worksheets/sheet-op1.xml");
        assert_eq!(
            attributes(sheet, "sheetFormatPr", "defaultRowHeight"),
            ["18.75"]
        );
        assert_eq!(
            attributes(text(&parts, "xl/workbook.xml"), "sheet", "name"),
            ["S", "新規 & 追加"]
        );
        let taken = add_sheets(&book, &[copy_of("", "s", None)]).unwrap_err();
        assert!(taken.to_string().contains("already"), "{taken}");
        let nowhere = add_sheets(&book, &[copy_of("", "x", Some(("無い", true)))]).unwrap_err();
        assert!(nowhere.to_string().contains("no sheet"), "{nowhere}");
    }

    #[test]
    fn a_sheet_with_parts_arp_does_not_copy_is_refused() {
        for (rels, target, kind, named) in [
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                "xl/ctrlProps/p.xml",
                "ctrlProp",
                "a form control",
            ),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                "xl/diagrams/p.xml",
                "diagramData",
                "SmartArt",
            ),
            (
                "xl/charts/_rels/chart1.xml.rels",
                "xl/embeddings/p.xml",
                "package",
                "an embedded object",
            ),
        ] {
            let book = package().workbook();
            let one = related(&[("x", kind, &format!("/{target}"))]);
            let start = one.find("<Relationship ").unwrap();
            let with_one = text(&book.parts, rels).replace("</Relationships>", &one[start..]);
            let book = package()
                .part(target, "<x/>")
                .part(rels, with_one)
                .workbook();
            let error = add_sheets(&book, &[copy_of("S", "S 2", None)])
                .err()
                .unwrap_or_else(|| panic!("{kind} was copied"));
            assert!(error.to_string().contains(named), "{error}");
        }
    }

    /// Changes the sheets of `package` in a file and opens what it leaves.
    fn changed(package: &Package, changes: &[(&str, Option<&str>)]) -> Result<Workbook> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("book.xlsx");
        fs::write(&path, package.bytes()).unwrap();
        let changes: Vec<SheetChange> = changes
            .iter()
            .enumerate()
            .map(|(index, (sheet, name))| SheetChange {
                id: format!("c{index}"),
                sheet: (*sheet).to_owned(),
                name: name.map(str::to_owned),
            })
            .collect();
        let result = change_sheets(&path, &changes, false);
        let files = fs::read_dir(folder.path()).unwrap().count();
        match result {
            Ok(_) => {
                assert_eq!(files, 1, "the staged file is left");
                Workbook::open(&path)
            }
            Err(error) => {
                assert_eq!(fs::read(&path).unwrap(), package.bytes());
                Err(error)
            }
        }
    }

    #[test]
    fn a_renamed_sheet_is_named_so_everywhere() {
        let book = changed(&package(), &[("S", Some("売上 1"))]).unwrap();
        let workbook = text(&book.parts, "xl/workbook.xml");
        assert_eq!(attributes(workbook, "sheet", "name"), ["売上 1", "T"]);
        assert!(workbook.contains("'売上 1'!$A$1"), "{workbook}");
        assert!(
            text(&book.parts, "xl/worksheets/sheet2.xml")
                .contains("<f>'売上 1'!A1*2+SUM(Data[x])</f>")
        );
        assert!(text(&book.parts, "xl/charts/chart1.xml").contains("'売上 1'!$A$1:$A$3"));
    }

    /// A deleted sheet goes with the parts only it uses; formulas reading it
    /// or its table read `#REF!`, and the sheets after it move one place.
    #[test]
    fn a_deleted_sheet_takes_its_parts_and_names_along() {
        let book = changed(&package(), &[("S", None)]).unwrap();
        let workbook = text(&book.parts, "xl/workbook.xml");
        assert_eq!(attributes(workbook, "sheet", "name"), ["T"]);
        assert_eq!(attributes(workbook, "workbookView", "activeTab"), ["0"]);
        assert_eq!(
            attributes(workbook, "definedName", "name"),
            ["all", "other"]
        );
        assert_eq!(
            attributes(workbook, "definedName", "localSheetId"),
            ["-", "0"]
        );
        assert!(workbook.contains(">#REF!</definedName>"), "{workbook}");
        let sheet = text(&book.parts, "xl/worksheets/sheet2.xml");
        assert!(sheet.contains("<f>#REF!*2+SUM(#REF!)</f>"), "{sheet}");
        assert!(sheet.contains("<f>A1+1</f>"), "{sheet}");
        let left: Vec<&String> = book
            .parts
            .keys()
            .filter(|part| {
                [
                    "tables", "charts", "drawings", "media", "comments", "sheet1",
                ]
                .iter()
                .any(|name| part.contains(name))
            })
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let types = text(&book.parts, "[Content_Types].xml");
        assert!(
            !types.contains("table1") && !types.contains("chart1"),
            "{types}"
        );
    }

    /// A part another sheet uses too stays when one of them is deleted.
    #[test]
    fn a_part_shared_with_another_sheet_stays() {
        let shared = package().part(
            "xl/worksheets/_rels/sheet2.xml.rels",
            related(&[("i", "image", "../media/image1.png")]),
        );
        let book = changed(&shared, &[("S", None)]).unwrap();
        assert!(book.parts.contains_key("xl/media/image1.png"));
        assert!(!book.parts.contains_key("xl/charts/chart1.xml"));
    }

    #[test]
    fn the_calculation_chain_goes_with_a_deleted_sheet() {
        let mut rels = related(&[
            ("r1", "worksheet", "worksheets/sheet1.xml"),
            ("r2", "worksheet", "worksheets/sheet2.xml"),
        ]);
        rels = rels.replace(
            "</Relationships>",
            &format!(r#"<Relationship Id="r3" Type="{REL}/calcChain" Target="calcChain.xml"/></Relationships>"#),
        );
        let chained = package().part("xl/_rels/workbook.xml.rels", rels).part(
            "xl/calcChain.xml",
            format!(r#"<calcChain xmlns="{NS}"><c r="A1" i="1"/></calcChain>"#),
        );
        let book = changed(&chained, &[("S", None)]).unwrap();
        assert!(!book.parts.contains_key("xl/calcChain.xml"));
        assert!(!text(&book.parts, "xl/_rels/workbook.xml.rels").contains("calcChain"));
    }

    #[test]
    fn a_sheet_a_pivot_table_reads_is_neither_renamed_nor_deleted() {
        let pivot = package().part(
            "xl/pivotCache/pivotCacheDefinition1.xml",
            format!(r#"<pivotCacheDefinition xmlns="{NS}"><cacheSource type="worksheet"><worksheetSource ref="A1:B3" sheet="S"/></cacheSource></pivotCacheDefinition>"#),
        );
        for change in [("S", None), ("S", Some("x"))] {
            let error = changed(&pivot, &[change]).err().expect("refused");
            assert!(
                error.to_string().contains("pivot table reads from S"),
                "{error}"
            );
        }
        // Another sheet is.
        assert!(changed(&pivot, &[("T", Some("x"))]).is_ok());
        let unknown = changed(&package(), &[("無い", None)])
            .err()
            .expect("refused");
        assert!(unknown.to_string().contains("no sheet"), "{unknown}");
    }

    /// The formulas of a table, the cell a shape shows and the cells a form
    /// control is linked to name the sheets too, and no text beside them.
    fn linked() -> Package {
        package()
            .part(
                "xl/tables/table1.xml",
                format!(r#"<table xmlns="{NS}" id="4" name="Data" displayName="Data" ref="D1:D3"><tableColumns count="1"><tableColumn id="1" name="x"><calculatedColumnFormula>S!B1+T!A1</calculatedColumnFormula><totalsRowFormula>SUM(S!B1:B3)</totalsRowFormula></tableColumn></tableColumns></table>"#),
            )
            .part(
                "xl/drawings/drawing1.xml",
                format!(r#"<xdr:wsDr xmlns:xdr="{XDR}"><xdr:sp macro="" textlink="S!$B$1"/><xdr:sp macro="" textlink=""/><xdr:pic><a14:cameraTool xmlns:a14="urn:a14" cellRange="S!$A$1:$B$3"/></xdr:pic></xdr:wsDr>"#),
            )
            .part(
                "xl/worksheets/sheet2.xml",
                worksheet(r#"<sheetData/><controls><control r:id="x"><controlPr linkedCell="S!A1" listFillRange="T!B1:B3"/></control></controls>"#),
            )
            .part(
                "xl/ctrlProps/ctrlProp1.xml",
                r#"<formControlPr objectType="Drop" fmlaLink="S!$A$1" fmlaRange="T!$A$1:$A$3"/>"#,
            )
            .part(
                "xl/drawings/vmlDrawing2.vml",
                r#"<xml xmlns:x="urn:schemas-microsoft-com:office:excel"><font>S!$A$1<br></font><x:FmlaLink>S!$A$1</x:FmlaLink><x:FmlaRange>T!$A$1</x:FmlaRange><x:FmlaPict>S!$A$1:$B$2</x:FmlaPict></xml>"#,
            )
            .part(
                "xl/connections.xml",
                format!(r#"<connections xmlns="{NS}"><connection id="1" name="S!A1"><parameters count="2"><parameter parameterType="cell" cell="S!$B$1"/><parameter parameterType="cell" cell="T!$A$1"/></parameters></connection></connections>"#),
            )
    }

    #[test]
    fn tables_shapes_and_controls_follow_the_sheets_they_name() {
        let shown = |book: &Workbook| -> Vec<String> {
            let read = |part: &str| text(&book.parts, part).to_owned();
            [
                attributes(&read("xl/drawings/drawing1.xml"), "sp", "textlink"),
                attributes(
                    &read("xl/ctrlProps/ctrlProp1.xml"),
                    "formControlPr",
                    "fmlaLink",
                ),
                attributes(
                    &read("xl/ctrlProps/ctrlProp1.xml"),
                    "formControlPr",
                    "fmlaRange",
                ),
                attributes(&read("xl/drawings/drawing1.xml"), "cameraTool", "cellRange"),
                attributes(&read("xl/connections.xml"), "parameter", "cell"),
            ]
            .concat()
        };
        let renamed = changed(&linked(), &[("S", Some("売上 1"))]).unwrap();
        let table = text(&renamed.parts, "xl/tables/table1.xml");
        assert!(
            table.contains("<calculatedColumnFormula>'売上 1'!B1+T!A1</calculatedColumnFormula>")
                && table.contains("<totalsRowFormula>SUM('売上 1'!B1:B3)</totalsRowFormula>"),
            "{table}"
        );
        assert_eq!(
            shown(&renamed),
            [
                "'売上 1'!$B$1",
                "",
                "'売上 1'!$A$1",
                "T!$A$1:$A$3",
                "'売上 1'!$A$1:$B$3",
                "'売上 1'!$B$1",
                "T!$A$1"
            ]
        );
        let sheet = text(&renamed.parts, "xl/worksheets/sheet2.xml");
        assert_eq!(
            attributes(sheet, "controlPr", "linkedCell"),
            ["'売上 1'!A1"]
        );
        assert_eq!(attributes(sheet, "controlPr", "listFillRange"), ["T!B1:B3"]);
        let vml = text(&renamed.parts, "xl/drawings/vmlDrawing2.vml");
        assert!(
            vml.contains(
                "<font>S!$A$1<br></font><x:FmlaLink>'売上 1'!$A$1</x:FmlaLink><x:FmlaRange>T!$A$1</x:FmlaRange><x:FmlaPict>'売上 1'!$A$1:$B$2<"
            ),
            "{vml}"
        );
        // The sheet the table and the shape are on stays; the one they read
        // goes.
        let deleted = changed(&linked(), &[("T", None)]).unwrap();
        let table = text(&deleted.parts, "xl/tables/table1.xml");
        assert!(table.contains(">S!B1+#REF!</calculated"), "{table}");
        assert_eq!(
            shown(&deleted),
            [
                "S!$B$1",
                "",
                "S!$A$1",
                "#REF!",
                "S!$A$1:$B$3",
                "S!$B$1",
                "#REF!"
            ]
        );
        // A copy's name the copy.
        let (parts, _) = add_sheets(&linked().workbook(), &[copy_of("S", "S 2", None)]).unwrap();
        let table = text(&parts, "xl/tables/table2.xml");
        assert!(
            table.contains(">'S 2'!B1+T!A1<") && table.contains(">SUM('S 2'!B1:B3)<"),
            "{table}"
        );
        assert_eq!(
            attributes(
                text(&parts, "xl/drawings/drawing-op1.xml"),
                "sp",
                "textlink"
            ),
            ["'S 2'!$B$1", ""]
        );
    }

    /// A name takes the characters XML gives a meaning, wherever it stands.
    #[test]
    fn a_name_is_written_with_any_character_a_sheet_takes() {
        let name = r#"R&D <1> "x""#;
        let renamed = changed(&linked(), &[("S", Some(name))]).unwrap();
        assert_eq!(renamed.sheets[0]["name"], name);
        let drawing = text(&renamed.parts, "xl/drawings/drawing1.xml");
        assert_eq!(
            attributes(drawing, "sp", "textlink"),
            [&format!("'{name}'!$B$1"), ""]
        );
        // Another sheet is renamed beside a sheet of such a name.
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("book.xlsx");
        fs::write(&path, renamed.raw.as_slice()).unwrap();
        let next = SheetChange {
            id: "c".into(),
            sheet: name.into(),
            name: Some("A&B".into()),
        };
        change_sheets(&path, &[next], false).unwrap();
        assert_eq!(Workbook::open(&path).unwrap().sheets[0]["name"], "A&B");
    }

    /// Sheets are renamed and deleted together, those left taking the places
    /// before them; a chart sheet is no end of a 3-D reference.
    #[test]
    fn sheets_are_changed_together_and_a_chart_sheet_is_no_end_of_a_reference() {
        let formula = r#"<sheetData><row r="1"><c r="A1"><f>SUM(S:U!A1)</f></c><c r="B1"><f>SUM(S:T!A1)+SUM(Data[x])</f></c></row></sheetData>"#;
        let sheet =
            |name: &str, id: u32| format!(r#"<sheet name="{name}" sheetId="{id}" r:id="r{id}"/>"#);
        let sheets: String = ["S", "グラフ", "T", "U"]
            .iter()
            .zip(1..)
            .map(|(name, id)| sheet(name, id))
            .collect();
        let book = package()
            .part("xl/worksheets/sheet3.xml", worksheet(formula))
            .part("xl/chartsheets/sheet1.xml", format!(r#"<chartsheet xmlns="{NS}"/>"#))
            .part(
                "xl/_rels/workbook.xml.rels",
                related(&[
                    ("r1", "worksheet", "worksheets/sheet1.xml"),
                    ("r2", "chartsheet", "chartsheets/sheet1.xml"),
                    ("r3", "worksheet", "worksheets/sheet2.xml"),
                    ("r4", "worksheet", "worksheets/sheet3.xml"),
                ]),
            )
            .part(
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><bookViews><workbookView activeTab="3" firstSheet="0"/></bookViews><sheets>{sheets}</sheets><definedNames><definedName name="a" localSheetId="0">S!$A$1</definedName><definedName name="b" localSheetId="1">1</definedName><definedName name="d" localSheetId="3">U!$A$1</definedName></definedNames></workbook>"#
                ),
            );
        let one = changed(&book, &[("S", None)]).unwrap();
        let formulas = |book: &Workbook| {
            let text = text(&book.parts, "xl/worksheets/sheet3.xml").to_owned();
            let doc = xml(text.as_bytes()).unwrap();
            doc.descendants()
                .filter(|n| n.tag_name().name() == "f")
                .map(|n| n.text().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(formulas(&one), ["SUM(T:U!A1)", "SUM(T!A1)+SUM(#REF!)"]);
        let both = changed(&book, &[("T", None), ("U", Some("末")), ("S", None)]).unwrap();
        assert_eq!(formulas(&both), ["SUM(末!A1)", "SUM(#REF!)+SUM(#REF!)"]);
        let workbook = text(&both.parts, "xl/workbook.xml");
        assert_eq!(attributes(workbook, "sheet", "name"), ["グラフ", "末"]);
        assert_eq!(attributes(workbook, "workbookView", "activeTab"), ["1"]);
        assert_eq!(attributes(workbook, "definedName", "name"), ["b", "d"]);
        assert_eq!(
            attributes(workbook, "definedName", "localSheetId"),
            ["0", "1"]
        );
        assert!(workbook.contains("末!$A$1"), "{workbook}");
    }

    /// The rules of a list of operations, wherever it is read.
    #[test]
    fn operations_no_workbook_can_hold_are_refused() {
        let sheets = [
            json!({"name":"S","state":"visible","part":"xl/worksheets/sheet-old.xml"}),
            json!({"name":"T","state":"visible"}),
        ];
        let of = |items: &[(&str, &str, Value)]| {
            let values: Vec<Value> = items
                .iter()
                .map(|(kind, id, members)| {
                    let mut value = json!({"kind":kind,"id":id,"reason":"r"});
                    for (name, member) in members.as_object().unwrap() {
                        value[name] = member.clone();
                    }
                    value
                })
                .collect();
            parse_all(&values, &sheets)
        };
        let rename = |sheet: &str, name: &str| json!({"sheet":sheet,"name":name});
        // Its own name in other letters is a new name for a sheet.
        let (_, changes) = of(&[("rename_sheet", "a", rename("S", "s"))]).unwrap();
        assert_eq!(changes[0].name.as_deref(), Some("s"));
        let add = json!({"name":"新"});
        for (items, expected) in [
            (
                vec![("rename_sheet", "a", rename("S", "S"))],
                "has that name already",
            ),
            (
                vec![("rename_sheet", "a", rename("S", "t"))],
                "has, or an operation gives",
            ),
            (
                vec![
                    ("rename_sheet", "a", rename("S", "X")),
                    ("rename_sheet", "b", rename("S", "Y")),
                ],
                "renamed by the earlier operation a",
            ),
            (
                vec![
                    ("rename_sheet", "a", rename("S", "X")),
                    ("delete_sheet", "b", json!({"sheet":"S"})),
                ],
                "renamed by the earlier operation a",
            ),
            (vec![("add_sheet", "2", add.clone())], "choose another ID"),
            (vec![("add_sheet", "old", add.clone())], "choose another ID"),
        ] {
            let error = of(&items).err().unwrap_or_else(|| panic!("{items:?}"));
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn the_sheets_written_are_listed_by_every_name_they_go_by() {
        let sheets = ["S", "T", "U"].map(|name| json!({"name":name}));
        let changes = [("S", None), ("T", Some("先頭"))].map(|(sheet, name)| SheetChange {
            id: "c".into(),
            sheet: sheet.into(),
            name: name.map(str::to_owned),
        });
        let written = written_sheets(
            &sheets,
            &[copy_of("S", "写し", Some(("T", true)))],
            &changes,
        )
        .unwrap();
        let listed: Vec<_> = written
            .iter()
            .map(|sheet| {
                (
                    sheet.page.as_str(),
                    sheet.called.as_str(),
                    sheet.name.as_str(),
                    sheet.original,
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                ("sheet-2", "T", "先頭", Some(1)),
                ("sheet-op1", "写し", "写し", None),
                ("sheet-3", "U", "U", Some(2)),
            ]
        );
    }

    #[test]
    fn the_charts_of_a_copy_are_listed_naming_it() {
        let sheets = [
            json!({"name":"S","drawings":[{"chart_part":"xl/charts/chart1.xml"},{"chart_part":"xl/charts/lost.xml"},{}]}),
        ];
        let charts = [
            json!({"part":"xl/charts/chart1.xml","formulas":["S!$A$1","T!$A$1"],"xml":"<c><f>S!$A$1</f><v>S!$A$1</v></c>"}),
        ];
        let copied = copied_charts(
            &charts,
            &sheets,
            &[copy_of("S", "写し", None), copy_of("", "空", None)],
        )
        .unwrap();
        assert_eq!(
            copied,
            [
                json!({"part":"xl/charts/chart1-op1.xml","formulas":["写し!$A$1","T!$A$1"],"xml":"<c><f>写し!$A$1</f><v>S!$A$1</v></c>"})
            ]
        );
    }
}
