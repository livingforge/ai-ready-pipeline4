//! Header and totals labels of the columns of Excel tables. The table
//! definition repeats them as column names and totals labels, and structured
//! references name the columns, so an edit to the cell changes all of them.
use super::*;
use crate::extraction::Fields;

/// Excel's limit on the length of a table column name.
const MAX_COLUMN_NAME: usize = 255;

/// The table whose header (`true`) or totals row (`false`) holds the cell at
/// `column`, `row` of `sheet`, as the extraction records its tables.
pub fn table_label(sheet: &impl Fields, column: u32, row: u32) -> Result<Option<(String, bool)>> {
    for table in sheet.tables() {
        let area = Area::parse(string(&table["range"])?)?;
        let (Some((first_column, last_column)), Some((first_row, last_row))) =
            (area.columns, area.rows)
        else {
            continue;
        };
        if !(first_column..=last_column).contains(&column) {
            continue;
        }
        let header_rows = u32::try_from(table["header_rows"].as_u64().unwrap_or(1))?;
        let totals_rows = u32::try_from(table["totals_rows"].as_u64().unwrap_or(0))?;
        let name = string(&table["name"])?;
        if (first_row..first_row + header_rows).contains(&row) {
            return Ok(Some((name.to_owned(), true)));
        }
        if totals_rows > 0 && (last_row + 1 - totals_rows..=last_row).contains(&row) {
            return Ok(Some((name.to_owned(), false)));
        }
    }
    Ok(None)
}

/// Checks a value written to a table's header (a column name) or totals row
/// (a totals label).
pub(super) fn check_label(value: &Value, header: bool) -> Result<&str> {
    let what = if header {
        "a table column name"
    } else {
        "a table totals label"
    };
    let text = value
        .as_str()
        .with_context(|| format!("{what} must be text"))?;
    if header {
        ensure!(!text.trim().is_empty(), "{what} cannot be empty");
        ensure!(
            text.chars().count() <= MAX_COLUMN_NAME,
            "{what} has at most {MAX_COLUMN_NAME} characters"
        );
    }
    ensure!(
        !text.chars().any(char::is_control),
        "{what} cannot contain line breaks, tabs or other control characters; edit it in Excel"
    );
    Ok(text)
}

/// Checks `value` written to the cell at `column`, `row` of `sheet` when the
/// cell is a header or totals label of one of its tables.
pub fn ensure_table_label_edit(
    sheet: &impl Fields,
    column: u32,
    row: u32,
    value: &Value,
) -> Result<()> {
    if let Some((table, header)) = table_label(sheet, column, row)? {
        check_label(value, header).with_context(|| {
            format!(
                "{}!{}{row} is a {} cell of table {table}",
                string(&sheet.fields()["name"]).unwrap_or(""),
                column_name(column).unwrap_or_default(),
                if header { "header" } else { "totals" }
            )
        })?;
    }
    Ok(())
}

/// Rejects two columns of one of `sheet`'s tables with the same name, as
/// Excel compares them (ignoring case), where `value_at` gives the value of
/// each header cell by address.
pub fn ensure_unique_table_headers(
    sheet: &impl Fields,
    value_at: impl Fn(&str) -> Option<Value>,
) -> Result<()> {
    for table in sheet.tables() {
        let area = Area::parse(string(&table["range"])?)?;
        let (Some((first_column, last_column)), Some((first_row, _))) = (area.columns, area.rows)
        else {
            continue;
        };
        if table["header_rows"].as_u64().unwrap_or(1) == 0 {
            continue;
        }
        let mut names = BTreeSet::new();
        for column in first_column..=last_column {
            let name = match value_at(&format!("{}{first_row}", column_name(column)?)) {
                Some(Value::String(text)) => text,
                Some(Value::Null) | None => continue,
                Some(other) => other.to_string(),
            };
            ensure!(
                names.insert(name.to_lowercase()),
                "table {} would have two columns named {name}; Excel requires distinct column names",
                string(&table["name"])?
            );
        }
    }
    Ok(())
}

/// The cell of the original `row`, `column` of `sheet` after `own` operations
/// and the value `changes` write there, if any.
fn written<'c>(
    changes: &'c BTreeMap<(String, u32, u32), Value>,
    own: &[&StructuralOperation],
    sheet: &str,
    row: u32,
    column: u32,
) -> Result<Option<(String, &'c Value)>> {
    let (Some((row, _)), Some((column, _))) = (
        map_span(row, row, own, true)?,
        map_span(column, column, own, false)?,
    ) else {
        return Ok(None);
    };
    let Some(value) = changes.get(&(sheet.to_owned(), row, column)) else {
        return Ok(None);
    };
    Ok(Some((
        format!("{sheet}!{}{row}", column_name(column)?),
        value,
    )))
}

/// The table definitions with the new labels that `changes` (keyed by sheet,
/// final row and final column) write over existing columns, and the renamed
/// columns for structured references.
#[derive(Default)]
pub(super) struct LabelEdits {
    /// Table part -> its XML with the new names and labels.
    pub(super) parts: BTreeMap<String, String>,
    /// Lowercase table name -> lowercase old column name -> new column name.
    pub(super) renamed: BTreeMap<String, BTreeMap<String, String>>,
}

impl LabelEdits {
    pub(super) fn new(
        parts: &BTreeMap<String, Vec<u8>>,
        sheets: &[Value],
        operations: &[StructuralOperation],
        changes: &BTreeMap<(String, u32, u32), Value>,
    ) -> Result<Self> {
        let mut edits = Self::default();
        for sheet in sheets {
            let sheet_name = string(&sheet["name"])?;
            let own = sheet_operations(sheet_name, operations);
            for part in related_parts(parts, string(&sheet["part"])?, "/table")? {
                let original = std::str::from_utf8(&parts[&part])?;
                let doc = xml(original.as_bytes())?;
                let root = doc.root_element();
                let table = root
                    .attribute("displayName")
                    .or_else(|| root.attribute("name"))
                    .context("table without name")?;
                let area = Area::parse(root.attribute("ref").context("table without ref")?)?;
                let (Some((first_column, _)), Some((first_row, last_row))) =
                    (area.columns, area.rows)
                else {
                    continue;
                };
                let header_rows: u32 = root.attribute("headerRowCount").unwrap_or("1").parse()?;
                let totals_rows: u32 = root.attribute("totalsRowCount").unwrap_or("0").parse()?;
                let columns = child(root, "tableColumns").context("table without tableColumns")?;
                let written = |row, column| written(changes, &own, sheet_name, row, column);
                let mut xml_edits = vec![];
                let mut names = BTreeSet::new();
                for (offset, node) in columns.children().filter(Node::is_element).enumerate() {
                    let column = first_column + offset as u32;
                    let old = node
                        .attribute("name")
                        .context("table column without name")?;
                    let mut name = old;
                    let mut opening = original[opening_range(original, node)?].to_owned();
                    if header_rows > 0
                        && let Some((cell, value)) = written(first_row, column)?
                    {
                        let new = check_label(value, true).with_context(|| {
                            format!("{cell} is the header of column {old} in table {table}")
                        })?;
                        if new != old {
                            opening = set_xml_attribute(
                                &opening,
                                "name",
                                &xml_attr(&encode_xstring(new)),
                            )?;
                            edits
                                .renamed
                                .entry(table.to_lowercase())
                                .or_default()
                                .insert(old.to_lowercase(), new.to_owned());
                            name = new;
                        }
                    }
                    if totals_rows > 0
                        && let Some((cell, value)) = written(last_row, column)?
                    {
                        ensure!(
                            node.attribute("totalsRowFunction")
                                .is_none_or(|function| function == "none"),
                            "{cell} shows the totals function of column {old} in table {table}; change it in Excel"
                        );
                        let label = check_label(value, false).with_context(|| {
                            format!("{cell} is the totals label of column {old} in table {table}")
                        })?;
                        if node.attribute("totalsRowLabel") != Some(label) {
                            opening = set_xml_attribute(
                                &opening,
                                "totalsRowLabel",
                                &xml_attr(&encode_xstring(label)),
                            )?;
                        }
                    }
                    ensure!(
                        names.insert(name.to_lowercase()),
                        "table {table} would have two columns named {name}; Excel requires distinct column names"
                    );
                    let range = opening_range(original, node)?;
                    if opening != original[range.clone()] {
                        xml_edits.push((range, opening));
                    }
                }
                if !xml_edits.is_empty() {
                    edits
                        .parts
                        .insert(part, apply_edits(original, xml_edits, vec![])?);
                }
            }
        }
        Ok(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sheet `S` with the table `Sales` over B2:D6, its header in row 2
    /// and two totals rows, and `Plain` over F1:F3 without a header.
    fn sheet() -> Value {
        json!({"name":"S","part":"xl/worksheets/sheet1.xml","tables":[
            {"name":"Sales","range":"B2:D6","header_rows":1,"totals_rows":2},
            {"name":"Plain","range":"F1:F3","header_rows":0},
        ]})
    }

    #[test]
    fn a_label_cell_is_one_of_the_header_or_totals_rows_of_a_table() {
        let sheet = sheet();
        let label = |address: &str| {
            let (column, row) = coordinate(address).unwrap();
            table_label(&sheet, column, row).unwrap()
        };
        assert_eq!(label("B2"), Some(("Sales".to_owned(), true)));
        assert_eq!(label("D2"), Some(("Sales".to_owned(), true)));
        assert_eq!(label("C3"), None);
        assert_eq!(label("C4"), None);
        assert_eq!(label("C5"), Some(("Sales".to_owned(), false)));
        assert_eq!(label("D6"), Some(("Sales".to_owned(), false)));
        // Beside and below the table.
        assert_eq!(label("A2"), None);
        assert_eq!(label("E2"), None);
        assert_eq!(label("B7"), None);
        // A table without a header row has data in its first row.
        assert_eq!(label("F1"), None);
        assert_eq!(table_label(&json!({"name":"S"}), 1, 1).unwrap(), None);
    }

    #[test]
    fn a_column_name_is_nonempty_text_of_at_most_255_characters() {
        assert_eq!(check_label(&json!("Amount"), true).unwrap(), "Amount");
        // Counted in characters, not bytes.
        let longest = "売".repeat(MAX_COLUMN_NAME);
        assert!(check_label(&json!(longest), true).is_ok());
        let longer = "a".repeat(MAX_COLUMN_NAME + 1);
        for (value, problem) in [
            (json!(longer), "at most 255"),
            (json!(""), "cannot be empty"),
            (json!("  "), "cannot be empty"),
            (json!(12), "must be text"),
            (json!(null), "must be text"),
            (json!("a\nb"), "line breaks"),
            (json!("a\tb"), "line breaks"),
        ] {
            let error = check_label(&value, true).unwrap_err().to_string();
            assert!(error.contains(problem), "{value}: {error}");
            assert!(error.starts_with("a table column name"), "{error}");
        }
    }

    /// A totals label may be empty or long; it names no column.
    #[test]
    fn a_totals_label_is_any_text_on_one_line() {
        assert_eq!(check_label(&json!(""), false).unwrap(), "");
        let long = "a".repeat(MAX_COLUMN_NAME + 1);
        assert!(check_label(&json!(long), false).is_ok());
        let error = check_label(&json!("Total\r"), false)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("a table totals label"), "{error}");
        assert!(check_label(&json!(3), false).is_err());
    }

    #[test]
    fn an_edit_of_a_label_cell_is_checked_and_names_the_cell() {
        let sheet = sheet();
        ensure_table_label_edit(&sheet, 2, 2, &json!("Region")).unwrap();
        // Values of the data rows are not labels.
        ensure_table_label_edit(&sheet, 2, 3, &json!("")).unwrap();
        ensure_table_label_edit(&sheet, 2, 3, &json!(5)).unwrap();
        let error = format!(
            "{:#}",
            ensure_table_label_edit(&sheet, 3, 2, &json!("")).unwrap_err()
        );
        assert!(
            error.contains("S!C2 is a header cell of table Sales"),
            "{error}"
        );
        assert!(error.contains("cannot be empty"), "{error}");
        let error = format!(
            "{:#}",
            ensure_table_label_edit(&sheet, 4, 6, &json!(1)).unwrap_err()
        );
        assert!(
            error.contains("S!D6 is a totals cell of table Sales"),
            "{error}"
        );
    }

    #[test]
    fn two_header_cells_naming_one_column_alike_are_refused() {
        let sheet = sheet();
        let headers = |values: &[(&str, Value)]| {
            let values: BTreeMap<String, Value> = values
                .iter()
                .map(|(address, value)| ((*address).to_owned(), value.clone()))
                .collect();
            ensure_unique_table_headers(&sheet, |address| values.get(address).cloned())
        };
        headers(&[
            ("B2", json!("Region")),
            ("C2", json!("Amount")),
            ("D2", json!("Date")),
        ])
        .unwrap();
        // Excel ignores case.
        let error = headers(&[("B2", json!("Amount")), ("D2", json!("AMOUNT"))])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("table Sales would have two columns named AMOUNT"),
            "{error}"
        );
        // A number is compared as its text.
        assert!(headers(&[("B2", json!(2024)), ("C2", json!("2024"))]).is_err());
        // Empty headers are not compared.
        headers(&[("B2", json!(null)), ("C2", json!(null))]).unwrap();
        // The cells of a table without a header row are data.
        headers(&[("F1", json!("x")), ("F2", json!("x")), ("F3", json!("X"))]).unwrap();
    }

    /// The parts of a workbook whose sheet `S` holds the table `table` (its
    /// XML), and the sheet as the extraction records it.
    fn table_parts(table: &str) -> (BTreeMap<String, Vec<u8>>, Vec<Value>) {
        let parts = BTreeMap::from([
            (
                "xl/worksheets/_rels/sheet1.xml.rels".to_owned(),
                format!(
                    r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="t" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#
                )
                .into_bytes(),
            ),
            ("xl/tables/table1.xml".to_owned(), table.as_bytes().to_vec()),
        ]);
        (parts, vec![sheet()])
    }

    fn table(totals: &str) -> String {
        format!(
            r#"<table xmlns="{NS}" id="1" name="Sales" displayName="Sales" ref="B2:D6" totalsRowCount="2"><tableColumns count="3"><tableColumn id="1" name="Region"{totals}/><tableColumn id="2" name="Amount" totalsRowFunction="sum"/><tableColumn id="3" name="Date"/></tableColumns></table>"#
        )
    }

    fn changes(values: &[(u32, u32, Value)]) -> BTreeMap<(String, u32, u32), Value> {
        values
            .iter()
            .map(|(row, column, value)| (("S".to_owned(), *row, *column), value.clone()))
            .collect()
    }

    #[test]
    fn a_new_header_renames_its_column_and_a_totals_cell_sets_its_label() {
        let (parts, sheets) = table_parts(&table(r#" totalsRowLabel="Sum""#));
        let edits = LabelEdits::new(
            &parts,
            &sheets,
            &[],
            &changes(&[
                (2, 2, json!("Area & zone")),
                (6, 2, json!("Total")),
                (2, 4, json!("Date")),
            ]),
        )
        .unwrap();
        assert_eq!(
            edits.parts["xl/tables/table1.xml"],
            table(r#" totalsRowLabel="Total""#)
                .replace(r#"name="Region""#, r#"name="Area &amp; zone""#)
        );
        // The header written as it was renames nothing.
        assert_eq!(
            edits.renamed,
            BTreeMap::from([(
                "sales".to_owned(),
                BTreeMap::from([("region".to_owned(), "Area & zone".to_owned())])
            )])
        );
    }

    #[test]
    fn labels_left_as_they_are_change_no_part() {
        let (parts, sheets) = table_parts(&table(r#" totalsRowLabel="Sum""#));
        let edits = LabelEdits::new(
            &parts,
            &sheets,
            &[],
            &changes(&[
                (2, 3, json!("Amount")),
                (6, 2, json!("Sum")),
                (4, 2, json!("x")),
            ]),
        )
        .unwrap();
        assert!(edits.parts.is_empty());
        assert!(edits.renamed.is_empty());
    }

    #[test]
    fn label_edits_are_refused_where_excel_would_refuse_them() {
        let (parts, sheets) = table_parts(&table(""));
        let refusal = |values: &[(u32, u32, Value)]| {
            format!(
                "{:#}",
                LabelEdits::new(&parts, &sheets, &[], &changes(values))
                    .err()
                    .unwrap()
            )
        };
        let error = refusal(&[(6, 3, json!("Total"))]);
        assert!(
            error.contains("S!C6 shows the totals function of column Amount"),
            "{error}"
        );
        let error = refusal(&[(2, 4, json!("region"))]);
        assert!(error.contains("two columns named region"), "{error}");
        let error = refusal(&[(2, 3, json!(" "))]);
        assert!(
            error.contains("S!C2 is the header of column Amount in table Sales"),
            "{error}"
        );
    }

    /// Changes are keyed by where the cells end; the table's own cells are
    /// found there after the sheet's rows and columns move.
    #[test]
    fn labels_are_read_where_the_sheets_operations_leave_the_cells() {
        let (parts, sheets) = table_parts(&table(""));
        let operation = |sheet: &str, kind| StructuralOperation {
            id: "op".into(),
            sheet: sheet.into(),
            kind,
            at: 1,
            count: 1,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        };
        let operations = [
            operation("S", OperationKind::InsertRows),
            operation("S", OperationKind::InsertColumns),
            // Another sheet's operation moves none of these cells.
            operation("T", OperationKind::InsertRows),
        ];
        let edits = LabelEdits::new(
            &parts,
            &sheets,
            &operations,
            &changes(&[(3, 3, json!("Area")), (2, 2, json!("Ignored"))]),
        )
        .unwrap();
        assert_eq!(edits.renamed["sales"]["region"], "Area");
        assert!(!edits.parts["xl/tables/table1.xml"].contains("Ignored"));
    }
}
