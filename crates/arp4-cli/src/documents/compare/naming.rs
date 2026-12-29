//! What names a cell and a row where a change is told: the headings over the
//! cell, and the group the row is in, as the record a list writes once over
//! the rows of its items.
//!
//! The headings are those of the tables inferred from the sheet, as an import
//! reads them.
use super::*;
use foldhash::HashSet;

/// The names of what is on a sheet.
struct Names {
    /// The headings of each cell, by its address.
    cells: BTreeMap<String, Heading>,
    /// The headings each row of headings gives the cells of a column below.
    columns: HashMap<(u32, u32), String>,
    /// The rows with a cell headed by another row, each with the last one
    /// that does, the rows heading others, and those with a text.
    headed: HashMap<u32, u32>,
    heading: HashSet<u32>,
    filled: HashSet<u32>,
    rows: Groups,
}

/// What heads a cell: the texts, from the widest heading to its own, and the
/// row of that one.
#[derive(Clone)]
pub(super) struct Heading {
    pub(super) text: String,
    pub(super) row: u32,
}

/// The groups the rows of a sheet are in.
#[derive(Default)]
struct Groups {
    /// The labels: each cell with its text and the label of the wider group
    /// it is in.
    labels: Vec<(String, String, Option<usize>)>,
    /// The first column of each row in a group, and its innermost label.
    of: HashMap<u32, (u32, usize)>,
}

/// Reads the headings and the groups of a version, each sheet inferred once,
/// when a change on it is first told.
pub(super) struct Headings<'a> {
    version: &'a Version,
    sheets: BTreeMap<usize, Names>,
}

impl<'a> Headings<'a> {
    pub(super) fn new(version: &'a Version) -> Self {
        Self {
            version,
            sheets: BTreeMap::new(),
        }
    }

    fn names(&mut self, sheet: usize) -> Result<&Names> {
        Ok(match self.sheets.entry(sheet) {
            Entry::Occupied(read) => read.into_mut(),
            Entry::Vacant(unread) => unread.insert(Names::read(self.version, sheet)?),
        })
    }

    /// The headings of the cell at `address`.
    pub(super) fn of(&mut self, sheet: usize, address: &str) -> Result<Option<&Heading>> {
        Ok(self.names(sheet)?.cells.get(address))
    }

    /// The headings a cell left blank has as the others of its row do.
    pub(super) fn blank(
        &mut self,
        (sheet, row): (usize, u32),
        column: u32,
    ) -> Result<Option<Heading>> {
        let names = self.names(sheet)?;
        Ok(names.headed.get(&row).and_then(|&row| {
            let text = names.columns.get(&(column, row))?.clone();
            Some(Heading { text, row })
        }))
    }

    /// Whether the row holds a record of a table: other rows head it, and it
    /// heads none.
    pub(super) fn record(&mut self, (sheet, row): (usize, u32)) -> Result<bool> {
        let names = self.names(sheet)?;
        Ok(names.headed.contains_key(&row) && !names.heading.contains(&row))
    }

    /// Whether the row right above one holds no text.
    pub(super) fn apart(&mut self, (sheet, row): (usize, u32)) -> Result<bool> {
        Ok(!self.names(sheet)?.filled.contains(&row.wrapping_sub(1)))
    }

    /// The labels of the groups a row is in, from the widest, as pairs of
    /// address and text.
    pub(super) fn group(&mut self, row: &Row<'_>) -> Result<Option<Value>> {
        let rows = &self.names(row.sheet)?.rows;
        let Some(&(first, label)) = rows.of.get(&row.row) else {
            return Ok(None);
        };
        // The row of a table beside others is named by what is in that table.
        if row.cells.first().is_none_or(|(column, _)| *column != first) {
            return Ok(None);
        }
        let mut labels = vec![];
        let mut next = Some(label);
        while let Some(at) = next {
            let (address, text, wider) = &rows.labels[at];
            labels.push(json!([address, text]));
            next = *wider;
        }
        labels.reverse();
        Ok(Some(json!(labels)))
    }
}

impl Names {
    fn read(version: &Version, sheet: usize) -> Result<Self> {
        let read = &version.sheets[sheet];
        let texts: HashMap<&str, String> = read
            .cells
            .iter()
            .map(|cell| (cell.address(), version.shown(cell)))
            .filter(|(_, text)| !text.is_empty())
            .collect();
        let found = headings(read)?;
        let rows = Groups::read(read, &texts, &found)?;
        let row_of = |address: &str| excel::coordinate(address).map(|(_, row)| row);
        let (mut headed, mut heading) = (HashMap::default(), HashSet::default());
        for (address, headings) in &found {
            let row = row_of(address)?;
            for above in headings {
                let above = row_of(above)?;
                if above != row {
                    let last: &mut u32 = headed.entry(row).or_default();
                    *last = above.max(*last);
                    heading.insert(above);
                }
            }
        }
        let filled = texts.keys().map(|address| row_of(address));
        let filled = filled.collect::<Result<_>>()?;
        let cells: BTreeMap<String, Heading> = found
            .into_iter()
            .map(|(address, headings)| {
                let row = headings.last().map_or(Ok(0), |own| row_of(own))?;
                let mut texts: Vec<&str> = headings
                    .iter()
                    .filter_map(|heading| texts.get(heading.as_str()))
                    .map(String::as_str)
                    .collect();
                texts.dedup();
                let text = texts.join(" / ");
                Ok((address, Heading { text, row }))
            })
            .filter(|named| named.as_ref().map_or(true, |(_, own)| !own.text.is_empty()))
            .collect::<Result<_>>()?;
        let mut columns = HashMap::default();
        for (address, own) in &cells {
            let (column, row) = excel::coordinate(address)?;
            if own.row != row {
                columns
                    .entry((column, own.row))
                    .or_insert_with(|| own.text.clone());
            }
        }
        Ok(Self {
            cells,
            columns,
            headed,
            heading,
            filled,
            rows,
        })
    }
}

/// A row holding a text: its cells with one, by column.
type Written<'t> = (u32, Vec<(u32, &'t str, &'t str)>);

impl Groups {
    /// The rows that leave the first columns of their table blank under a row
    /// that fills them are in the group that row begins, such as the items of
    /// an interface under the line with its ID.
    fn read(
        sheet: &Sheet,
        texts: &HashMap<&str, String>,
        found: &BTreeMap<String, Vec<String>>,
    ) -> Result<Self> {
        let mut rows: BTreeMap<u32, Vec<(u32, &str, &str)>> = BTreeMap::new();
        let mut heading_rows: HashSet<u32> = HashSet::default();
        // The columns of the tables, blank or not.
        let mut columns: BTreeSet<u32> = BTreeSet::new();
        for cell in &sheet.cells {
            let address = cell.address();
            let (column, row) = excel::coordinate(address)?;
            let headings = found.get(address);
            if headings.is_some() {
                columns.insert(column);
            }
            if let Some(text) = texts.get(address) {
                rows.entry(row).or_default().push((column, address, text));
                for heading in headings.into_iter().flatten() {
                    heading_rows.insert(excel::coordinate(heading)?.1);
                }
            }
        }
        let mut groups = Self::default();
        let mut records: Vec<Written<'_>> = vec![];
        for (row, mut cells) in rows {
            if heading_rows.contains(&row) {
                groups.add(&std::mem::take(&mut records), found, &columns);
                continue;
            }
            cells.sort_unstable_by_key(|(column, ..)| *column);
            // Text around the tables is in no group.
            if found.contains_key(cells[0].1) {
                records.push((row, cells));
            }
        }
        groups.add(&records, found, &columns);
        Ok(groups)
    }

    /// Adds the groups of the `records` between two rows of headings.
    fn add(
        &mut self,
        records: &[Written<'_>],
        found: &BTreeMap<String, Vec<String>>,
        columns: &BTreeSet<u32>,
    ) {
        let Some((_, first)) = records.first() else {
            return;
        };
        // A column of labels has one on the first record. One that marks are
        // written in, such as 削除, mostly has the same again after a gap.
        let mut last: HashMap<u32, (usize, &str)> = HashMap::default();
        let mut gaps: HashMap<u32, (usize, usize)> = HashMap::default();
        for (at, (_, cells)) in records.iter().enumerate() {
            for (column, _, text) in cells {
                if let Some((before, earlier)) = last.insert(*column, (at, *text))
                    && at - before > 1
                {
                    let (count, same) = gaps.entry(*column).or_default();
                    *count += 1;
                    *same += usize::from(earlier == *text);
                }
            }
        }
        let marks = |column: &u32| {
            gaps.get(column)
                .is_some_and(|(count, same)| same * 2 >= *count)
        };
        let labels: HashSet<u32> = first
            .iter()
            .filter(|(column, address, _)| !marks(column) && found.contains_key(*address))
            .map(|(column, ..)| *column)
            .collect();
        // Beyond a column no table has is another table.
        let mut tables: HashMap<u32, usize> = HashMap::default();
        let mut before = None;
        for column in columns {
            let apart = before.is_some_and(|before| column - before > 1);
            let own = before.map_or(0, |before| tables[&before]) + usize::from(apart);
            tables.insert(*column, own);
            before = Some(*column);
        }
        let mut open: Vec<(u32, usize)> = vec![];
        for (row, cells) in records {
            let (column, address, text) = cells[0];
            while open.last().is_some_and(|(wider, _)| *wider >= column) {
                open.pop();
            }
            let within = (open.last())
                .filter(|(wider, _)| tables.get(wider) == tables.get(&column))
                .map(|(_, label)| *label);
            if let Some(label) = within {
                self.of.insert(*row, (column, label));
            }
            if labels.contains(&column) {
                open.push((column, self.labels.len()));
                self.labels
                    .push((address.to_owned(), text.to_owned(), within));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_workbook::Package;

    /// The names on a sheet of `rows`, with the ranges merged and that of its
    /// filter, as read from a workbook.
    fn names(rows: &[&[&str]], merges: &[&str], filter: Option<&str>) -> Names {
        let mut content = "<sheetData>".to_owned();
        for (y, row) in rows.iter().enumerate() {
            content += &format!(r#"<row r="{}">"#, y + 1);
            for (x, text) in row.iter().enumerate().filter(|(_, text)| !text.is_empty()) {
                let column = excel::column_name(x as u32 + 1).unwrap();
                content += &format!(
                    r#"<c r="{column}{}" t="inlineStr"><is><t>{text}</t></is></c>"#,
                    y + 1
                );
            }
            content += "</row>";
        }
        content += "</sheetData>";
        if let Some(filter) = filter {
            content += &format!(r#"<autoFilter ref="{filter}"/>"#);
        }
        if !merges.is_empty() {
            let merged = merges
                .iter()
                .map(|range| format!(r#"<mergeCell ref="{range}"/>"#));
            let merged = merged.collect::<String>();
            content += &format!("<mergeCells>{merged}</mergeCells>");
        }
        let limits = crate::project::AssetLimits::default();
        let raw = Package::content(&content).bytes();
        let version = read_version(Path::new("S.xlsx"), raw, &limits).unwrap();
        Names::read(&version, 0).unwrap()
    }

    fn heading<'n>(names: &'n Names, address: &str) -> Option<&'n str> {
        names
            .cells
            .get(address)
            .map(|heading| heading.text.as_str())
    }

    /// The labels of the group a row is in, from the innermost.
    fn group(names: &Names, row: u32) -> Vec<&str> {
        let mut next = names.rows.of.get(&row).map(|(_, label)| *label);
        let mut out = vec![];
        while let Some(at) = next {
            out.push(names.rows.labels[at].0.as_str());
            next = names.rows.labels[at].2;
        }
        out
    }

    /// Interfaces and the systems they join: the headings of the systems are
    /// in rows above those of the interfaces, beside a title and a legend.
    const INTERFACES: [&[&str]; 11] = [
        &["連携仕様（受注）", "", "", "", "社内", "", "社外"],
        &["", "", "", "", "001", "002", "003"],
        &["", "", "", "", "在庫", "請求", "倉庫"],
        &["水色：連携の単位"],
        &[],
        &["連携ID", "機能", "データ", "", "連携の方向"],
        &["", "", "番号", "項目名"],
        &["IF-01", "受注を送る", "", "", "O", "", "O"],
        &["", "", "001", "受注番号", "O"],
        &["", "", "002", "受注日", "O"],
        &["IF-02", "取消を送る", "", "", "", "O"],
    ];
    const MERGED: [&str; 8] = [
        "E1:F1", "E3:E5", "F3:F5", "G3:G5", "A6:A7", "B6:B7", "C6:D6", "E6:G7",
    ];

    #[test]
    fn the_headings_end_at_the_row_of_the_filter_and_go_up_to_a_gap() {
        // As Excel leaves the range where the filter was set on the headings.
        for filter in ["A7:G11", "A7:G7"] {
            let names = names(&INTERFACES, &MERGED, Some(filter));
            for (address, expected) in [
                ("A8", "連携ID"),
                ("B11", "機能"),
                ("C9", "データ / 番号"),
                ("D10", "データ / 項目名"),
                ("E9", "社内 / 001 / 在庫 / 連携の方向"),
                ("F11", "社内 / 002 / 請求 / 連携の方向"),
                ("G8", "社外 / 003 / 倉庫 / 連携の方向"),
            ] {
                assert_eq!(heading(&names, address), Some(expected), "{address}");
            }
        }
    }

    #[test]
    fn a_title_over_the_headings_heads_no_column() {
        let rows: [&[&str]; 4] = [
            &["項目一覧"],
            &["項目", "型"],
            &["受注番号", "文字"],
            &["受注日", "日付"],
        ];
        let names = names(&rows, &[], Some("A2:B4"));
        assert_eq!(heading(&names, "A3"), Some("項目"));
        assert_eq!(heading(&names, "B4"), Some("型"));
    }

    #[test]
    fn the_rows_of_a_table_right_over_a_filter_head_no_column() {
        let rows: Vec<Vec<String>> = (0..12)
            .map(|at| vec![format!("値{at}"), format!("説明{at}")])
            .collect();
        let rows: Vec<Vec<&str>> = (rows.iter())
            .map(|row| row.iter().map(String::as_str).collect())
            .collect();
        let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
        let names = names(&rows, &[], Some("A10:B12"));
        assert_eq!(heading(&names, "A11"), Some("値9"));
    }

    #[test]
    fn a_row_is_in_the_group_begun_over_it() {
        let names = names(&INTERFACES, &MERGED, Some("A7:G11"));
        assert_eq!(group(&names, 9), ["A8"]);
        assert_eq!(group(&names, 10), ["A8"]);
        assert!(group(&names, 8).is_empty());
        assert!(group(&names, 11).is_empty());
        let codes: [&[&str]; 7] = [
            &["区分", "種別", "値", "意味"],
            &["国内", "通常", "0", "倉庫から送る"],
            &["", "", "1", "店から送る"],
            &["", "急ぎ", "2", "当日に送る"],
            &["", "", "3", "翌朝に送る"],
            &["海外", "通常", "0", "船で送る"],
            &["", "", "1", "空路で送る"],
        ];
        let names = self::names(&codes, &[], Some("A1:D7"));
        assert_eq!(group(&names, 3), ["A2"]);
        assert_eq!(group(&names, 4), ["A2"]);
        assert_eq!(group(&names, 5), ["B4", "A2"]);
        assert_eq!(group(&names, 7), ["A6"]);
    }

    #[test]
    fn a_mark_and_a_table_beside_begin_no_group() {
        let marked: [&[&str]; 6] = [
            &["状態", "番号", "項目"],
            &["削除", "1", "受注番号"],
            &["", "2", "受注日"],
            &["削除", "3", "得意先"],
            &["", "4", "金額"],
            &["削除", "5", "備考"],
        ];
        let read = names(&marked, &[], Some("A1:C6"));
        assert!(read.rows.of.is_empty());
        let beside: [&[&str]; 5] = [
            &["項目", "型", "", "値", "意味"],
            &["受注番号", "文字", "", "0", "通常"],
            &["受注日", "日付", "", "1", "急ぎ"],
            &["", "", "", "2", "取消"],
            &["", "", "", "3", "保留"],
        ];
        let read = names(&beside, &[], Some("A1:B3"));
        assert!(read.rows.of.is_empty(), "{:?}", read.rows.of);
    }
}
