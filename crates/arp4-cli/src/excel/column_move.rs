//! Column permutations on plain worksheets. Positional features that do not
//! have a proven permutation writer are refused before the operation is saved.
use super::*;

impl Workbook {
    pub(super) fn ensure_column_moves_supported(
        &self,
        operations: &[StructuralOperation],
    ) -> Result<()> {
        self.ensure_structural_parts_supported(operations)?;
        ensure!(
            operations
                .iter()
                .all(|o| matches!(o.kind, OperationKind::MoveColumns { .. })),
            "apply other structural operations before moving columns"
        );
        self.ensure_move_parts()?;
        for sheet in &self.sheets {
            let source = std::str::from_utf8(&self.parts[string(&sheet["part"])?])?;
            let doc = Document::parse(source)?;
            for node in doc.root_element().children().filter(Node::is_element) {
                ensure!(
                    matches!(
                        node.tag_name().name(),
                        "sheetPr"
                            | "dimension"
                            | "sheetViews"
                            | "sheetFormatPr"
                            | "cols"
                            | "sheetData"
                            | "pageMargins"
                            | "pageSetup"
                            | "printOptions"
                            | "headerFooter"
                    ),
                    "column move is not supported with worksheet feature {}; edit in Excel",
                    node.tag_name().name()
                );
            }
            for cell in doc.descendants().filter(|n| n.has_tag_name((NS, "c"))) {
                if let Some(formula) = child(cell, "f") {
                    ensure!(
                        formula.attributes().len() == 0,
                        "column move requires ordinary formulas, not shared/array formulas"
                    );
                    let text = formula.text().unwrap_or("");
                    ensure!(
                        !text.to_ascii_uppercase().contains("INDIRECT(")
                            && !text.to_ascii_uppercase().contains("OFFSET("),
                        "column move cannot prove dynamic references"
                    );
                    rewrite_references(text, Some(string(&sheet["name"])?), operations)?;
                }
            }
        }
        Ok(())
    }

    fn ensure_move_parts(&self) -> Result<()> {
        ensure!(
            !self.parts.keys().any(|p| p.starts_with("_xmlsignatures/")
                || p.starts_with("xl/calcChain")
                || p.starts_with("xl/tables/")
                || p.starts_with("xl/pivot")
                || p.starts_with("xl/drawings/")
                || p.starts_with("xl/charts/")
                || p.starts_with("xl/comments")
                || p.starts_with("xl/threadedComments/")
                || p.starts_with("xl/activeX/")),
            "column move with positional objects or calculation chain is unsupported; edit in Excel"
        );
        let doc = xml(&self.parts["xl/workbook.xml"])?;
        ensure!(
            !doc.descendants()
                .any(|n| n.has_tag_name((NS, "definedName"))),
            "column move with defined names is unsupported; edit in Excel"
        );
        Ok(())
    }

    /// Writes the column moves of `operations`, then `changes` into the cells
    /// where they are after them, as into any workbook: also into a cell the
    /// original holds nothing for.
    pub(super) fn patch_moved_columns(
        &self,
        destination: &Path,
        operations: &[StructuralOperation],
        changes: &[Value],
        formulas: &[Value],
        shapes: &[Value],
    ) -> Result<Value> {
        ensure!(shapes.is_empty(), "column move with shapes is unsupported");
        if changes.is_empty() {
            return self.patch_column_moves(destination, operations, formulas);
        }
        let mut changes = changes.to_vec();
        for change in changes.iter_mut().filter(|c| c["formula"] == true) {
            // A new formula reads the cells as they stand after the operation
            // it names, or as the original holds them.
            let after = match change["written_after"].as_str() {
                Some(frame) => {
                    operations
                        .iter()
                        .position(|o| o.id == frame)
                        .with_context(|| {
                            format!("a formula is written after the operation {frame}, which is not recorded")
                        })?
                        + 1
                }
                None => 0,
            };
            let sheet = string(&change["sheet"])?;
            let text = string(&change["after"])?
                .strip_prefix('=')
                .context("a formula must start with =")?;
            let moved = rewrite_references(text, Some(sheet), &operations[after..])?;
            change["after"] = json!(format!("={moved}"));
            change["written_after"] = Value::Null;
        }
        let staged = destination.with_extension(format!(
            "moved.{}",
            destination
                .extension()
                .context("workbook without an extension")?
                .to_string_lossy()
        ));
        let mut report = self.patch_column_moves(&staged, operations, formulas)?;
        let book = Workbook::open(&staged);
        fs::remove_file(&staged)?;
        let written = book?.patch_with_operations(destination, &[], &changes)?;
        let parts: BTreeSet<&str> = [&report, &written]
            .iter()
            .flat_map(|report| report["changed_parts"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        report["changed_parts"] = json!(parts);
        Ok(report)
    }

    fn patch_column_moves(
        &self,
        destination: &Path,
        operations: &[StructuralOperation],
        formulas: &[Value],
    ) -> Result<Value> {
        self.ensure_column_moves_supported(operations)?;
        let edits = self.formula_edits(formulas)?;
        let mut patched = BTreeMap::new();
        for sheet in &self.sheets {
            let name = string(&sheet["name"])?;
            let part = string(&sheet["part"])?;
            let source = std::str::from_utf8(&self.parts[part])?;
            let doc = Document::parse(source)?;
            let mut replacements = vec![];
            for row in doc.descendants().filter(|n| n.has_tag_name((NS, "row"))) {
                let mut cells = vec![];
                let mut row_changed = false;
                for cell in row.children().filter(Node::is_element) {
                    ensure!(
                        cell.has_tag_name((NS, "c")),
                        "unsupported row feature during column move"
                    );
                    let old = cell.attribute("r").context("cell address missing")?;
                    let address =
                        map_coordinate(name, old, operations)?.context("move deleted a cell")?;
                    row_changed |= address != old;
                    let mut raw = if address == old {
                        source[cell.range()].to_owned()
                    } else {
                        let raw = &source[cell.range()];
                        let (opening, _) = xml_opening(raw)?;
                        format!(
                            "{}{}",
                            replace_xml_attribute(opening, "r", &address)?,
                            &raw[opening.len()..]
                        )
                    };
                    if let Some(formula) = child(cell, "f") {
                        let original = edits
                            .get(name)
                            .and_then(|v| v.get(old))
                            .map(String::as_str)
                            .unwrap_or(formula.text().unwrap_or(""));
                        let rewritten = rewrite_references(original, Some(name), operations)?;
                        row_changed |= rewritten != formula.text().unwrap_or("");
                        let raw_doc_text = format!(
                            "<root {}>{raw}</root>",
                            doc.root_element()
                                .namespaces()
                                .map(|n| match n.name() {
                                    Some(prefix) =>
                                        format!("xmlns:{prefix}=\"{}\"", xml_attr(n.uri())),
                                    None => format!("xmlns=\"{}\"", xml_attr(n.uri())),
                                })
                                .collect::<Vec<_>>()
                                .join(" ")
                        );
                        let raw_doc = Document::parse(&raw_doc_text)?;
                        let f = raw_doc
                            .descendants()
                            .find(|n| n.has_tag_name((NS, "f")))
                            .context("formula disappeared")?;
                        let prefix_length =
                            raw_doc_text.find('>').context("root opening missing")? + 1;
                        let old_xml = &raw_doc_text[f.range()];
                        let (opening, _) = xml_opening(old_xml)?;
                        let tag = f.tag_name().name();
                        let qualified = opening
                            .trim_start_matches('<')
                            .split([' ', '>'])
                            .next()
                            .unwrap_or(tag);
                        raw.replace_range(
                            f.range().start - prefix_length..f.range().end - prefix_length,
                            &format!(
                                "{opening}{}</{}>",
                                crate::document_source::xml_text(&rewritten)?,
                                qualified
                            ),
                        );
                    }
                    cells.push((coordinate(&address)?.0, raw));
                }
                cells.sort_by_key(|(column, _)| *column);
                let original = &source[row.range()];
                let (opening, _) = xml_opening(original)?;
                if row_changed && !cells.is_empty() {
                    let closing = original.rfind("</").context("row closing missing")?;
                    replacements.push((
                        row.range(),
                        format!(
                            "{}{}{}",
                            opening,
                            cells.into_iter().map(|(_, s)| s).collect::<String>(),
                            &original[closing..]
                        ),
                    ));
                }
            }
            let own = sheet_operations(name, operations);
            if !own.is_empty()
                && let Some(cols) = child(doc.root_element(), "cols")
            {
                let mut moved = vec![];
                for col in cols.children().filter(Node::is_element) {
                    let first: u32 = col
                        .attribute("min")
                        .context("column min missing")?
                        .parse()?;
                    let last: u32 = col
                        .attribute("max")
                        .context("column max missing")?
                        .parse()?;
                    ensure!(last <= 16384 && first <= last, "invalid column span");
                    for column in first..=last {
                        let address = map_coordinate(
                            name,
                            &format!("{}1", column_name(column)?),
                            operations,
                        )?
                        .context("move deleted column")?;
                        let target = coordinate(&address)?.0;
                        let raw = &source[col.range()];
                        let raw = replace_xml_attribute(raw, "min", &target.to_string())?;
                        moved.push((
                            target,
                            replace_xml_attribute(&raw, "max", &target.to_string())?,
                        ));
                    }
                }
                moved.sort_by_key(|(column, _)| *column);
                let raw = &source[cols.range()];
                let (opening, _) = xml_opening(raw)?;
                if !moved.is_empty() {
                    replacements.push((
                        cols.range(),
                        format!(
                            "{}{}{}",
                            opening,
                            moved.into_iter().map(|(_, s)| s).collect::<String>(),
                            &raw[raw.rfind("</").context("cols closing missing")?..]
                        ),
                    ));
                }
            }
            if let Some(dimension) = child(doc.root_element(), "dimension") {
                let mut bounds: Option<(u32, u32, u32, u32)> = None;
                for cell in doc.descendants().filter(|n| n.has_tag_name((NS, "c"))) {
                    let address = map_coordinate(
                        name,
                        cell.attribute("r").context("cell address missing")?,
                        operations,
                    )?
                    .context("move deleted cell")?;
                    let (column, row) = coordinate(&address)?;
                    bounds = Some(match bounds {
                        Some((c1, r1, c2, r2)) => {
                            (c1.min(column), r1.min(row), c2.max(column), r2.max(row))
                        }
                        None => (column, row, column, row),
                    });
                }
                if let Some((c1, r1, c2, r2)) = bounds {
                    let from = format!("{}{r1}", column_name(c1)?);
                    let to = format!("{}{r2}", column_name(c2)?);
                    let range = if from == to {
                        from
                    } else {
                        format!("{from}:{to}")
                    };
                    if dimension.attribute("ref") != Some(range.as_str()) {
                        replacements.push((
                            dimension.range(),
                            replace_xml_attribute(&source[dimension.range()], "ref", &range)?,
                        ));
                    }
                }
            }
            if !replacements.is_empty() {
                patched.insert(
                    part.to_owned(),
                    splice(source, replacements, "column move")?.into_bytes(),
                );
            }
        }
        patched.insert(
            "xl/workbook.xml".to_owned(),
            super::writeback::request_full_calculation(std::str::from_utf8(
                &self.parts["xl/workbook.xml"],
            )?)?
            .into_bytes(),
        );
        write_archive(&self.raw, destination, &patched)?;
        let reread = Workbook::open(destination)?;
        ensure!(
            self.parts.len() == reread.parts.len(),
            "column move changed package part count"
        );
        for (part, before) in &self.parts {
            ensure!(
                reread.parts.get(part) == Some(patched.get(part).unwrap_or(before)),
                "column move package preservation failed: {part}"
            );
        }
        let moved = super::writeback::cells_by_address(&reread);
        for (sheet_index, sheet) in self.sheets.iter().enumerate() {
            let name = string(&sheet["name"])?;
            ensure!(
                self.cells[sheet_index].len() == reread.cells[sheet_index].len(),
                "column move cell count changed"
            );
            for cell in &self.cells[sheet_index] {
                let address = map_coordinate(name, &cell.address, operations)?
                    .context("move deleted cell")?;
                let written = moved
                    .get(&(name, address.as_str()))
                    .context("moved cell missing")?;
                if let Some(formula) = &cell.formula {
                    let original = edits
                        .get(name)
                        .and_then(|v| v.get(&*cell.address))
                        .map_or(&**formula, String::as_str);
                    ensure!(
                        written.formula.as_deref()
                            == Some(rewrite_references(original, Some(name), operations)?.as_str()),
                        "moved formula mismatch"
                    );
                } else {
                    ensure!(written.value == cell.value, "moved cell value mismatch");
                }
            }
        }
        Ok(
            json!({"changed_parts":patched.keys().collect::<Vec<_>>(),"layout_review_required":true,"requires_excel_recalculation":true,"identity_writeback_verified":true}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_workbook::Package;

    /// A workbook of one sheet `S` whose worksheet holds `content`, with the
    /// workbook part's own `content` and other `parts`.
    fn workbook_with(content: &str, workbook: &str, parts: &[(&str, &str)]) -> Workbook {
        parts
            .iter()
            .fold(
                Package::sheet(format!(r#"<worksheet xmlns="{NS}">{content}</worksheet>"#))
                    .workbook_content(workbook),
                |package, (name, text)| package.part(name, *text),
            )
            .workbook()
    }

    fn workbook(content: &str) -> Workbook {
        workbook_with(content, "", &[])
    }

    fn operation(kind: OperationKind, at: u32, count: u32) -> StructuralOperation {
        StructuralOperation {
            id: "op".into(),
            sheet: "S".into(),
            kind,
            at,
            count,
            style_from: None,
            style_rows: 1,
            merges: false,
            vba_unchanged: false,
            band: None,
        }
    }

    /// Column A moved after column B.
    fn swap() -> StructuralOperation {
        operation(OperationKind::MoveColumns { to: 2 }, 1, 1)
    }

    const DATA: &str = r#"<dimension ref="A1:C1"/><cols><col min="1" max="1" width="5" customWidth="1"/><col min="2" max="2" width="20" customWidth="1"/></cols><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c><c r="C1"><f>A1*10+B1</f><v>12</v></c></row></sheetData><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>"#;

    fn refusal(book: &Workbook, operations: &[StructuralOperation]) -> String {
        book.ensure_column_moves_supported(operations)
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn a_plain_sheet_with_ordinary_formulas_may_move_columns() {
        workbook(DATA)
            .ensure_column_moves_supported(&[swap()])
            .unwrap();
    }

    #[test]
    fn a_column_move_is_recorded_apart_from_other_operations() {
        let error = refusal(
            &workbook(DATA),
            &[swap(), operation(OperationKind::InsertRows, 2, 1)],
        );
        assert!(
            error.contains("apply other structural operations before moving columns"),
            "{error}"
        );
    }

    #[test]
    fn worksheet_features_without_a_permutation_writer_are_refused() {
        for (feature, xml) in [
            (
                "mergeCells",
                r#"<mergeCells count="1"><mergeCell ref="A2:B2"/></mergeCells>"#,
            ),
            (
                "conditionalFormatting",
                r#"<conditionalFormatting sqref="A1"><cfRule type="expression" priority="1"><formula>A1&gt;0</formula></cfRule></conditionalFormatting>"#,
            ),
            ("autoFilter", r#"<autoFilter ref="A1:C1"/>"#),
        ] {
            let sheet = DATA.replace("<pageMargins", &format!("{xml}<pageMargins"));
            let error = refusal(&workbook(&sheet), &[swap()]);
            assert!(
                error.contains(&format!("worksheet feature {feature}")),
                "{error}"
            );
        }
    }

    #[test]
    fn formulas_whose_references_cannot_be_proved_are_refused() {
        for (formula, problem) in [
            (
                r#"<f t="shared" ref="C1:C2" si="0">A1</f>"#,
                "not shared/array formulas",
            ),
            (
                r#"<f t="array" ref="C1">A1:B1</f>"#,
                "not shared/array formulas",
            ),
            ("<f>indirect(\"A1\")</f>", "dynamic references"),
            ("<f>SUM(Offset(A1,0,1))</f>", "dynamic references"),
        ] {
            let sheet = DATA.replace("<f>A1*10+B1</f>", formula);
            let error = refusal(&workbook(&sheet), &[swap()]);
            assert!(error.contains(problem), "{formula}: {error}");
        }
    }

    #[test]
    fn positional_parts_and_defined_names_are_refused() {
        for part in [
            "xl/calcChain.xml",
            "xl/tables/table1.xml",
            "xl/drawings/drawing1.xml",
            "xl/comments1.xml",
            "xl/pivotTables/pivotTable1.xml",
        ] {
            let book = workbook_with(DATA, "", &[(part, "<x/>")]);
            let error = refusal(&book, &[swap()]);
            assert!(
                error.contains("positional objects or calculation chain"),
                "{part}: {error}"
            );
        }
        let book = workbook_with(
            DATA,
            r#"<definedNames><definedName name="Rate">S!$A$1</definedName></definedNames>"#,
            &[],
        );
        assert!(refusal(&book, &[swap()]).contains("defined names"));
    }

    /// The cells, their formulas, the column widths and the dimension move
    /// with the columns; values written land where the cells end.
    #[test]
    fn moved_columns_carry_their_cells_formulas_and_widths() {
        let book = workbook(DATA);
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("moved.xlsx");
        let report = book
            .patch_moved_columns(
                &destination,
                &[swap()],
                &[
                    json!({"sheet":"S","cell":"A1","before":2,"after":5}),
                    // Cells the original holds nothing for, one on a new row.
                    json!({"sheet":"S","cell":"D1","before":null,"after":"added"}),
                    json!({"sheet":"S","cell":"B4","before":null,"after":"=A1+C1","formula":true}),
                    json!({"sheet":"S","cell":"C4","before":null,"after":"=A1+C1","formula":true,
                        "written_after":"op"}),
                ],
                &[],
                &[],
            )
            .unwrap();
        assert_eq!(report["identity_writeback_verified"], true);
        let written = Workbook::open(&destination).unwrap();
        let sheet = std::str::from_utf8(&written.parts["xl/worksheets/sheet1.xml"]).unwrap();
        assert!(
            sheet.contains(r#"<cols><col min="1" max="1" width="20" customWidth="1"/><col min="2" max="2" width="5" customWidth="1"/></cols>"#),
            "{sheet}"
        );
        assert!(sheet.contains(r#"<f>B1*10+A1</f>"#), "{sheet}");
        let values: Vec<(String, Value)> = written.sheet_values()[0]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|cell| {
                (
                    string(&cell["address"]).unwrap().to_owned(),
                    cell["value"].clone(),
                )
            })
            .collect();
        assert_eq!(values[0], ("A1".to_owned(), json!(5)));
        assert_eq!(values[1], ("B1".to_owned(), json!(1)));
        assert_eq!(values[2].0, "C1");
        assert_eq!(values[3], ("D1".to_owned(), json!("added")));
        assert!(sheet.contains("<f>B1+C1</f>"), "{sheet}");
        assert!(sheet.contains("<f>A1+C1</f>"), "{sheet}");
        // Excel calculates the moved formulas again on opening.
        let book_part = std::str::from_utf8(&written.parts["xl/workbook.xml"]).unwrap();
        assert!(book_part.contains("fullCalcOnLoad=\"1\""), "{book_part}");
    }

    /// Every cell is checked against the cell written where it moved, over
    /// rows whose cells stand in another order than before.
    #[test]
    fn the_cells_of_every_row_are_checked_where_they_moved() {
        let rows: String = (1..=50)
            .map(|r| format!(r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="B{r}"><v>{}</v></c><c r="C{r}"><f>A{r}+B{r}</f><v>0</v></c></row>"#, r * 100))
            .collect();
        let book = workbook(&format!("<sheetData>{rows}</sheetData>"));
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("moved.xlsx");
        let changes = [json!({"sheet":"S","cell":"B50","before":50,"after":7})];
        book.patch_moved_columns(&destination, &[swap()], &changes, &[], &[])
            .unwrap();
        let written = Workbook::open(&destination).unwrap();
        let cells = crate::excel::writeback::cells_by_address(&written);
        assert_eq!(cells[&("S", "A50")].value, json!(5000));
        assert_eq!(cells[&("S", "B49")].value, json!(49));
        assert_eq!(cells[&("S", "B50")].value, json!(7));
        assert_eq!(cells[&("S", "C50")].formula.as_deref(), Some("B50+A50"));
    }

    #[test]
    fn a_column_move_with_shapes_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let error = workbook(DATA)
            .patch_moved_columns(
                &dir.path().join("moved.xlsx"),
                &[swap()],
                &[],
                &[],
                &[json!({"shape":"x"})],
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("shapes"), "{error}");
        assert!(!dir.path().join("moved.xlsx").exists());
    }
}
