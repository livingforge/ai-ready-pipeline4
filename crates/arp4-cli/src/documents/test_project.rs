//! A project in a temporary folder for the tests of the document modules:
//! small workbooks imported and adopted as the commands do, edited in
//! process, and read back as every pending change writes them.

use super::*;
use crate::excel::test_workbook::Package;

/// The ID of the document [`Project::workbook`] adopts.
pub(super) const BOOK: &str = "book.xlsx";

pub(super) struct Project {
    pub(super) store: Store,
    pub(super) temp: tempfile::TempDir,
}

/// The cells of a worksheet: texts as strings, formulas as `=…`, numbers
/// and booleans as JSON writes them.
pub(super) fn cells(rows: &[(&str, &str)]) -> String {
    let mut by_row: BTreeMap<u32, BTreeMap<u32, String>> = BTreeMap::new();
    for (address, value) in rows {
        let (column, row) = excel::coordinate(address).unwrap();
        let cell = if let Some(formula) = value.strip_prefix('=') {
            format!(r#"<c r="{address}"><f>{formula}</f><v>0</v></c>"#)
        } else if value.parse::<f64>().is_ok() {
            format!(r#"<c r="{address}"><v>{value}</v></c>"#)
        } else {
            format!(r#"<c r="{address}" t="inlineStr"><is><t>{value}</t></is></c>"#)
        };
        by_row.entry(row).or_default().insert(column, cell);
    }
    let rows: String = by_row
        .into_iter()
        .map(|(row, cells)| {
            let cells: String = cells.into_values().collect();
            format!(r#"<row r="{row}">{cells}</row>"#)
        })
        .collect();
    format!("<sheetData>{rows}</sheetData>")
}

/// A worksheet part holding `content`.
pub(super) fn worksheet(content: &str) -> String {
    format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{content}</worksheet>"#
    )
}

const STYLES: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs></styleSheet>"#;

/// A workbook of the sheet `S`, whose worksheet holds `content`.
pub(super) fn book(content: &str) -> Package {
    Package::content(content).styles(STYLES)
}

/// The order table of most tests: headings in row 1, two records with a
/// formula each, a note apart from them in row 5, and a sheet `T` reading
/// the amount of the second record.
pub(super) fn orders() -> Package {
    book(&cells(&[
        ("A1", "品名"),
        ("B1", "数量"),
        ("C1", "金額"),
        ("A2", "りんご"),
        ("B2", "2"),
        ("C2", "=B2*10"),
        ("A3", "みかん"),
        ("B3", "3"),
        ("C3", "=B3*10"),
        ("A5", "備考"),
    ]))
    .and_sheet("T", worksheet(&cells(&[("A1", "=S!C3")])))
}

/// A worksheet of an array formula beside others: `B2:B3` doubles `A2:A3`,
/// and `C2` and `C3` each read their row, all with results. The rows of the
/// spill in `E2:E4` hold nothing else from the fourth on.
pub(super) fn arrays() -> Package {
    book(
        r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>数量</t></is></c><c r="B1" t="inlineStr"><is><t>倍</t></is></c><c r="C1" t="inlineStr"><is><t>判定</t></is></c></row><row r="2"><c r="A2"><v>5</v></c><c r="B2"><f t="array" ref="B2:B3">A2:A3*2</f><v>10</v></c><c r="C2" t="str"><f>IF(A2&gt;3,"要","不要")</f><v>要</v></c><c r="E2"><f t="array" ref="E2:E4">{1;2;3}</f><v>71</v></c></row><row r="3"><c r="A3"><v>7</v></c><c r="B3"><v>14</v></c><c r="C3" t="str"><f>IF(A3&gt;3,"要","不要")</f><v>要</v></c><c r="E3"><v>72</v></c></row><row r="4"><c r="E4"><v>73</v></c></row><row r="6"><c r="A6" t="inlineStr"><is><t>備考</t></is></c></row></sheetData>"#,
    )
}

impl Project {
    /// An empty project whose originals are in `docs`.
    pub(super) fn empty() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("docs")).unwrap();
        let store = Store::init(temp.path(), "docs").unwrap();
        Self { store, temp }
    }

    /// A project whose one document, [`BOOK`], is `package`, adopted as
    /// import extracted it.
    pub(super) fn workbook(package: &Package) -> Self {
        let project = Self::empty();
        project.adopt(BOOK, &package.bytes());
        project
    }

    /// The project of [`orders`].
    pub(super) fn orders() -> Self {
        Self::workbook(&orders())
    }

    pub(super) fn original(&self, id: &str) -> PathBuf {
        self.store.sources().unwrap().join(id)
    }

    /// Writes the original `id` and imports it as a proposal.
    pub(super) fn import(&self, id: &str, bytes: &[u8]) -> Value {
        let path = self.original(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        self.store.import(&path).unwrap()
    }

    /// Writes the original `id`, imports it and adopts it as extracted.
    pub(super) fn adopt(&self, id: &str, bytes: &[u8]) {
        self.import(id, bytes);
        self.store.adopt(id).unwrap();
    }

    pub(super) fn content(&self) -> String {
        self.store.content_of(BOOK, false).unwrap()
    }

    /// The files of the adopted [`BOOK`], to find that an edit wrote none.
    pub(super) fn files(&self) -> BTreeMap<String, Vec<u8>> {
        self.store.document_files(BOOK, false).unwrap()
    }

    /// The cells of `sheet` as every pending change writes them, in the
    /// order of their rows: `A1=text`, and `C2==B2*10` for a formula.
    pub(super) fn shown(&self, sheet: &str) -> Vec<String> {
        listed(&self.store.shown_sheets(BOOK, false).unwrap(), sheet)
    }

    /// [`BOOK`] as every pending change writes it.
    pub(super) fn written(&self) -> excel::Workbook {
        let dir = self.store.structure_dir(BOOK, false).unwrap();
        let inspected = self.store.inspect(&dir, false).unwrap();
        self.store.written_workbook(&dir, &inspected).unwrap()
    }

    /// The part `name` of [`BOOK`] as every pending change writes it.
    pub(super) fn part(&self, name: &str) -> String {
        String::from_utf8(self.written().parts[name].clone()).unwrap()
    }

    /// The cells of `sheet` as [`Store::extraction_view`] reads them, as
    /// [`Project::shown`] gives them.
    pub(super) fn read(&self, sheet: &str) -> Vec<String> {
        let (reading, _) = self.store.extraction_view(BOOK, false, &[]).unwrap();
        listed(array(&reading["sheets"]).unwrap(), sheet)
    }

    /// The IDs of the pending operations of [`BOOK`], in order.
    pub(super) fn operation_ids(&self) -> Vec<String> {
        self.store
            .operations(BOOK, false)
            .unwrap()
            .iter()
            .map(|operation| operation["id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Records `edits` of values of [`BOOK`] as `documents values` does.
    pub(super) fn values(&self, edits: Value) -> Result<Value> {
        let (base, sha) = self.store.edit_bases(BOOK, false)?;
        self.store.edit_values(
            BOOK,
            false,
            &json!({"base":base,"source_sha256":sha,"actor":"test","reason":"test","edits":edits}),
            false,
        )
    }

    /// Inserts `count` rows on `S` as the operation `id`.
    pub(super) fn insert_rows(&self, id: &str, position: Position, count: u32) -> Result<Value> {
        self.rows(
            id,
            EditKind::Insert {
                position,
                count: Some(count),
                style_from: None,
                no_merges: false,
                values: None,
            },
        )
    }

    /// Deletes `count` rows of `S` from `from` as the operation `id`.
    pub(super) fn delete_rows(&self, id: &str, from: &str, count: u32) -> Result<Value> {
        self.rows(
            id,
            EditKind::Delete {
                from: from.to_owned(),
                count,
            },
        )
    }

    pub(super) fn rows(&self, id: &str, kind: EditKind) -> Result<Value> {
        self.store
            .edit_sheet(BOOK, false, &sheet_edit(id, Axis::Rows, kind))
    }
}

/// The cells of the sheet `name` of `sheets`, as [`Project::shown`] gives
/// them.
fn listed(sheets: &[Value], name: &str) -> Vec<String> {
    let sheet = sheets.iter().find(|s| s["name"] == name).unwrap();
    let mut shown: Vec<((u32, u32), String)> = vec![];
    for cell in array(&sheet["cells"]).unwrap() {
        let address = string(&cell["address"]).unwrap();
        let (column, row) = excel::coordinate(address).unwrap();
        let text = match (&cell["formula"], &cell["value"]) {
            (Value::String(formula), _) => format!("={formula}"),
            (_, Value::Null) => continue,
            (_, Value::String(text)) => text.clone(),
            (_, value) => value.to_string(),
        };
        shown.push(((row, column), format!("{address}={text}")));
    }
    shown.sort();
    shown.into_iter().map(|(_, cell)| cell).collect()
}

/// An edit of the rows or columns of `S` as the operation `id`.
pub(super) fn sheet_edit(id: &str, axis: Axis, kind: EditKind) -> SheetEdit {
    SheetEdit {
        axis,
        kind,
        sheet: "S".into(),
        id: Some(id.to_owned()),
        reason: "test".into(),
        base: None,
        dry_run: false,
        vba_unchanged: false,
    }
}

/// The refusal `result` ends in: a machine-readable rejection, not another
/// error.
pub(super) fn refused(result: Result<Value>) -> Value {
    let error = result.expect_err("the edit was not refused");
    crate::data::rejection(&error)
        .unwrap_or_else(|| panic!("no rejection: {error:#}"))
        .clone()
}

/// The code of the refusal `result` ends in.
pub(super) fn code(result: Result<Value>) -> String {
    refused(result)["code"].as_str().unwrap().to_owned()
}

mod tests {
    use super::*;

    #[test]
    fn a_project_shows_the_cells_of_its_workbook() {
        let project = Project::orders();
        assert_eq!(
            project.shown("S"),
            [
                "A1=品名",
                "B1=数量",
                "C1=金額",
                "A2=りんご",
                "B2=2",
                "C2==B2*10",
                "A3=みかん",
                "B3=3",
                "C3==B3*10",
                "A5=備考"
            ]
        );
        assert_eq!(project.shown("T"), ["A1==S!C3"]);
        assert!(project.operation_ids().is_empty());
    }
}
