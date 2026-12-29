//! New formula text for cells that already hold a formula. The text is the
//! file's own notation, as the extraction shows it: English function names,
//! commas between arguments and `_xlfn.` before functions newer than Excel 2007.
use super::*;

/// Replaces the formula of each cell of `edits` (address to formula text
/// without `=`) and drops its cached result. Shared formulas on the sheet are
/// expanded first, since the edited cell may be the one others derive from.
/// Writes the formulas `framed` give existing formula cells into the
/// workbook at `path`, which the other edits wrote: each written as the
/// cells stand after the operation it names (`written_after`), moved with
/// the row and column operations of `structural` recorded after that one,
/// into the cell the operations leave it in (`final_cell`).
pub(super) fn apply_framed_formulas(
    path: &Path,
    structural: &[StructuralOperation],
    framed: &[Value],
) -> Result<Vec<String>> {
    if framed.is_empty() {
        return Ok(vec![]);
    }
    let book = Workbook::open(path)?;
    let mut by_sheet: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for edit in framed {
        let sheet = string(&edit["sheet"])?;
        let cell = edit["final_cell"].as_str().with_context(|| {
            format!(
                "{sheet}!{} is deleted by a delete_rows/delete_columns operation, so its formula cannot be edited",
                edit["cell"]
            )
        })?;
        let frame = string(&edit["written_after"])?;
        let at = structural
            .iter()
            .position(|operation| operation.id == frame)
            .with_context(|| {
                format!("the formula of {sheet}!{cell} is written after the operation {frame}, which is not recorded")
            })?;
        let text = string(&edit["after"])?
            .strip_prefix('=')
            .with_context(|| format!("the formula of {sheet}!{cell} must start with ="))?;
        let moved = rewrite_references(text, Some(sheet), &structural[at + 1..])?;
        check_formula(&moved).with_context(|| format!("formula of {sheet}!{cell}"))?;
        by_sheet
            .entry(sheet.to_owned())
            .or_default()
            .insert(cell.to_owned(), moved);
    }
    let mut patched = BTreeMap::new();
    for (sheet, edits) in &by_sheet {
        let part = book
            .sheets
            .iter()
            .find(|s| s["name"] == sheet.as_str())
            .map(|s| string(&s["part"]))
            .transpose()?
            .with_context(|| format!("sheet {sheet} is missing"))?;
        let text = std::str::from_utf8(&book.parts[part])?;
        patched.insert(
            part.to_owned(),
            edit_formulas(text, sheet, edits)?.into_bytes(),
        );
    }
    let staged = path.with_extension(format!(
        "framed.{}",
        path.extension()
            .context("workbook without an extension")?
            .to_string_lossy()
    ));
    write_archive_without(&book.raw, &staged, &patched, &BTreeSet::new())?;
    let read = Workbook::open(&staged)?;
    for (sheet, edits) in &by_sheet {
        let index = read
            .sheets
            .iter()
            .position(|s| s["name"] == sheet.as_str())
            .context("sheet missing")?;
        for (cell, formula) in edits {
            let found = read.cells[index]
                .iter()
                .find(|c| &*c.address == cell.as_str())
                .and_then(|c| c.formula.as_deref());
            ensure!(
                found == Some(formula.as_str()),
                "Excel formula read-back failed for {sheet}!{cell}: expected {formula}, found {found:?}"
            );
        }
    }
    fs::rename(&staged, path)?;
    Ok(patched.into_keys().collect())
}

pub(super) fn edit_formulas(
    source: &str,
    sheet: &str,
    edits: &BTreeMap<String, String>,
) -> Result<String> {
    let cells = |doc: &Document<'_>| -> Vec<(String, bool)> {
        doc.descendants()
            .filter(|n| n.has_tag_name((NS, "c")))
            .filter_map(|c| {
                let address = c.attribute("r")?;
                edits.contains_key(address).then(|| {
                    (
                        address.to_owned(),
                        child(c, "f").is_some_and(|f| f.attribute("t") == Some("shared")),
                    )
                })
            })
            .collect()
    };
    let shared = cells(&xml(source.as_bytes())?)
        .iter()
        .any(|(_, shared)| *shared);
    let unshared = if shared {
        unshare_formulas(source, sheet, &Moves::new(&[], BTreeMap::new()), true)?
    } else {
        None
    };
    let text = unshared.as_deref().unwrap_or(source);
    let doc = xml(text.as_bytes())?;
    let type_attribute = attribute_pattern("t")?;
    let mut replacements = vec![];
    for cell in doc.descendants().filter(|n| {
        n.has_tag_name((NS, "c")) && n.parent().is_some_and(|p| p.has_tag_name((NS, "row")))
    }) {
        let address = cell.attribute("r").context("missing cell address")?;
        let Some(formula) = edits.get(address) else {
            continue;
        };
        let current = child(cell, "f").with_context(|| {
            format!("{sheet}!{address} holds no formula; only existing formulas can be replaced")
        })?;
        ensure!(
            !matches!(current.attribute("t"), Some("array" | "dataTable"))
                && cell.attribute("cm").is_none(),
            "{sheet}!{address} holds an array formula, spill or data table, whose range Excel keeps with the formula; edit it in Excel"
        );
        let (opening, _) = xml_opening(&text[cell.range()])?;
        let tag = element_tag(opening)?;
        let prefix = tag.strip_suffix('c').context("invalid cell tag")?;
        let opening = type_attribute
            .replace_all(opening.trim_end_matches('>'), "")
            .into_owned();
        replacements.push((
            cell.range(),
            format!(
                "{opening}><{prefix}f>{}</{prefix}f></{tag}>",
                xml_attr(formula)
            ),
        ));
    }
    ensure!(
        replacements.len() == edits.len(),
        "a formula cell to edit is missing on {sheet}"
    );
    splice(text, replacements, "formula")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_cells_lose_their_cache_and_shared_groups_are_expanded() {
        let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1" s="3" t="str"><f t="shared" ref="B1:C1" si="0">A1*2</f><v>2</v></c><c r="C1"><f t="shared" si="0"/><v>4</v></c><c r="D1"><f ca="1">NOW()</f><v>1</v></c></row></sheetData></worksheet>"#;
        let edits = BTreeMap::from([
            ("B1".to_owned(), "A1*3&\"<\"".to_owned()),
            ("D1".to_owned(), "TODAY()".to_owned()),
        ]);
        let edited = edit_formulas(sheet, "S", &edits).unwrap();
        assert!(
            edited.contains(r#"<c r="B1" s="3"><f>A1*3&amp;&quot;&lt;&quot;</f></c>"#),
            "{edited}"
        );
        // The member of the master's group keeps the formula it derived.
        assert!(
            edited.contains(r#"<c r="C1"><f>B1*2</f><v>4</v></c>"#),
            "{edited}"
        );
        assert!(
            edited.contains(r#"<c r="D1"><f>TODAY()</f></c>"#),
            "{edited}"
        );

        let array = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><f t="array" ref="A1:A2">B1:B2</f><v>1</v></c><c r="B1"><v>1</v></c></row></sheetData></worksheet>"#;
        for (address, message) in [("A1", "array formula"), ("B1", "holds no formula")] {
            let edits = BTreeMap::from([(address.to_owned(), "1".to_owned())]);
            let error = edit_formulas(array, "S", &edits).unwrap_err().to_string();
            assert!(error.contains(message), "{address}: {error}");
        }
    }

    use super::super::test_workbook::Package;

    fn inserted(id: &str, at: u32) -> StructuralOperation {
        StructuralOperation {
            id: id.to_owned(),
            sheet: "S".to_owned(),
            kind: OperationKind::InsertRows,
            at,
            count: 1,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        }
    }

    /// The formula of A3 once `framed` is written into a workbook whose
    /// A3 holds `B1`, or why it is not.
    fn framed(framed: Value) -> Result<String> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("book.xlsx");
        let package = Package::content(
            r#"<sheetData><row r="3"><c r="A3"><f>B1</f><v>1</v></c></row></sheetData>"#,
        );
        fs::write(&path, package.bytes()).unwrap();
        let result =
            apply_framed_formulas(&path, &[inserted("o1", 1), inserted("o2", 2)], &[framed]);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        assert_eq!(result?, ["xl/worksheets/sheet1.xml"]);
        let book = Workbook::open(&path)?;
        Ok(book.cells[0][0].formula.as_deref().unwrap().to_owned())
    }

    /// A formula written after an operation is moved by those after it.
    #[test]
    fn a_framed_formula_is_moved_by_the_operations_after_its_own() {
        let edit = |after_operation: &str| json!({"sheet":"S","cell":"A1","final_cell":"A3","written_after":after_operation,"after":"=B1+B2"});
        assert_eq!(framed(edit("o1")).unwrap(), "B1+B3");
        assert_eq!(framed(edit("o2")).unwrap(), "B1+B2");
        let path = Path::new("missing.xlsx");
        assert!(apply_framed_formulas(path, &[], &[]).unwrap().is_empty());
    }

    #[test]
    fn framed_formulas_that_cannot_be_written_are_refused() {
        for (edit, message) in [
            (
                json!({"sheet":"S","cell":"A1","final_cell":null,"written_after":"o1","after":"=B1"}),
                "is deleted",
            ),
            (
                json!({"sheet":"S","cell":"A1","final_cell":"A3","written_after":"o9","after":"=B1"}),
                "not recorded",
            ),
            (
                json!({"sheet":"S","cell":"A1","final_cell":"A3","written_after":"o1","after":"B1"}),
                "must start with =",
            ),
            (
                json!({"sheet":"S","cell":"A1","final_cell":"A3","written_after":"o1","after":"=SUM(B1"}),
                "not closed",
            ),
            (
                json!({"sheet":"X","cell":"A1","final_cell":"A3","written_after":"o1","after":"=B1"}),
                "sheet X is missing",
            ),
        ] {
            let error = format!("{:#}", framed(edit).unwrap_err());
            assert!(error.contains(message), "{message}: {error}");
        }
    }
}
