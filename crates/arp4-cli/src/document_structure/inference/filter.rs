//! The table under the automatic filter of a sheet. Its first row is where the
//! author put the end of the headings, which a sheet of several bands of them
//! over a legend and a title does not show by its looks. A sheet without a
//! filter tells it as well by the rows it keeps in view, where those printed
//! on every page end there too. The tables read from
//! the looks stay as they are where their headings end there too: they tell
//! more, as a table within the records of another or a hierarchy of names.
use super::*;

/// The most headings over one another that a column has. More cells without a
/// gap above a filter are the rows of another table.
const LEVELS: usize = 6;

/// How far above the row of a filter its headings are looked for.
const HEADING_ROWS: u32 = 30;

const BY_FILTER: &str =
    "Header rows ending at the first row of the sheet's automatic filter, over the rows under it";
const BY_FROZEN_ROWS: &str = "Header rows ending at the last of the rows the sheet both freezes and prints on every page, over the rows under it";

/// What a filter tells of the table under it.
pub(super) struct Filtered {
    /// The cells of the table, its headings and its records, in order.
    pub cells: Group,
    /// The first row of its headings, and how many rows they take.
    pub header: (u32, u32),
    /// The heading next to the records of each column that has one.
    leaves: Vec<usize>,
    /// What tells the end of the headings, as the reason of the reading.
    pub told: &'static str,
}

impl Filtered {
    /// Reads the table under the rows of `cells` that end at `end`, the last
    /// one frozen and printed on every page, as under a filter set on the
    /// cells of that row; on those with a border where some have one, as marks
    /// for the printer stand on the row far beside the table.
    pub(super) fn under(cells: &[Cell<'_>], hidden: &BTreeSet<usize>, end: u32) -> Option<Self> {
        let above = cells.partition_point(|c| c.top <= end);
        let on = |c: &&Cell<'_>| c.bottom >= end && c.nonempty();
        let ruled = cells[..above].iter().filter(on).any(Cell::bordered);
        let on = || (cells[..above].iter()).filter(|c| on(c) && (!ruled || c.bordered()));
        let left = on().map(|c| c.left).min()?;
        let right = on().map(|c| c.right).max()?;
        let found = Self::read(cells, hidden, (left, end, right, end))?;
        Some(Self {
            told: BY_FROZEN_ROWS,
            ..found
        })
    }

    /// Reads the table under the filter of `range` among `cells`, those of
    /// the sheet in order: the headings of a column are the cells over it,
    /// from the first row of the filter up to the first gap. A cell alone in
    /// its row above the filter is a title, and those without a border on top
    /// of bordered headings a legend or a note, which head no column. `None`
    /// where no record stands under a heading. The cells that merges hide
    /// (`hidden`) are left out.
    pub(super) fn read(
        cells: &[Cell<'_>],
        hidden: &BTreeSet<usize>,
        (left, first, right, last): Extent,
    ) -> Option<Self> {
        let top = first.saturating_sub(HEADING_ROWS).max(1);
        // The cells with a value that reach the rows of the headings, by each
        // place they cover, and how many start on each of those rows.
        let mut over: HashMap<(u32, u32), usize> = HashMap::default();
        let mut starting: HashMap<u32, usize> = HashMap::default();
        // The headings end where those on the first row of the filter do, as
        // one merged down beside others written on two rows. A cell merged
        // down further goes on beside the records.
        let on_first = |c: &&Cell<'_>| {
            (first..first + LEVELS as u32).contains(&c.bottom)
                && c.nonempty()
                && c.left <= right
                && c.right >= left
        };
        let above = cells.partition_point(|c| c.top <= first);
        let end = (cells[..above].iter().filter(on_first))
            .map(|c| c.bottom)
            .fold(first, u32::max);
        let above = cells.partition_point(|c| c.top <= end);
        for (i, c) in cells[..above].iter().enumerate() {
            if c.bottom < top || !c.nonempty() || hidden.contains(&i) {
                continue;
            }
            *starting.entry(c.top).or_default() += 1;
            for x in c.left..=c.right {
                for y in c.top.max(top)..=c.bottom.min(end) {
                    over.insert((x, y), i);
                }
            }
        }
        // An author may set the filter on some of the columns: the headings
        // go on beside it.
        let heads = |x: u32| over.get(&(x, first)).is_some_and(|i| cells[*i].string());
        let (mut left, mut right) = (left, right);
        if heads(left) {
            while left > 1 && heads(left - 1) {
                left -= 1;
            }
        }
        if heads(right) {
            while heads(right + 1) {
                right += 1;
            }
        }
        let mut headings: BTreeSet<usize> = BTreeSet::new();
        let mut leaves = vec![];
        for x in left..=right {
            let mut own = vec![];
            // A heading may be written over a filter row left blank.
            let mut row = (first - 1..=end)
                .rev()
                .find(|y| over.contains_key(&(x, *y)))
                .unwrap_or(0);
            while let Some(&i) = over.get(&(x, row)) {
                let start = cells[i].top;
                if start < first && row < first && starting[&start] == 1 {
                    break;
                }
                own.push(i);
                row = start - 1;
            }
            if own.first().is_some_and(|i: &usize| cells[*i].bordered()) {
                while own.last().is_some_and(|i| !cells[*i].bordered()) {
                    own.pop();
                }
            }
            if own.len() > LEVELS {
                own.truncate(1);
            }
            leaves.extend(own.first());
            headings.extend(own);
        }
        leaves.dedup();
        // The records go on under the range, which Excel widens only when the
        // filter is applied again, to the first row without a value.
        let start = cells.partition_point(|c| c.top <= end);
        let mut records = vec![];
        let mut reach = end;
        let mut holds = false;
        for row in (start..cells.len())
            .collect::<Vec<_>>()
            .chunk_by(|a, b| cells[*a].top == cells[*b].top)
        {
            let at = cells[row[0]].top;
            let own =
                |i: &&usize| (left..=right).contains(&cells[**i].left) && !hidden.contains(*i);
            let written = |i: &usize| cells[*i].nonempty() || cells[*i].formula();
            if at > last && (at > reach + 1 || !row.iter().filter(own).any(written)) {
                break;
            }
            for &i in row.iter().filter(own) {
                holds |= written(&i);
                reach = reach.max(cells[i].bottom);
                records.push(i);
            }
        }
        if !holds || leaves.is_empty() {
            return None;
        }
        let header_top = headings.iter().map(|i| cells[*i].top).min()?;
        Some(Self {
            cells: headings.into_iter().chain(records).collect(),
            header: (header_top, end - header_top + 1),
            leaves,
            told: BY_FILTER,
        })
    }

    /// Whether the tables read from the looks of the sheet end their headings
    /// where the filter does: the heading next to the records of each column
    /// is one in the same table, and no record is, but where the headings are
    /// written again.
    pub(super) fn told_by(&self, cells: &[Cell<'_>], elements: &[Element]) -> bool {
        let headings: HashSet<&str> = (self.cells.iter())
            .filter(|i| cells[**i].top < self.header.0 + self.header.1)
            .map(|i| cells[*i].text())
            .collect();
        let own: HashMap<&str, usize> = (self.cells.iter())
            .map(|i| (cells[*i].source.address(), *i))
            .collect();
        let leaves: HashSet<usize> = self.leaves.iter().copied().collect();
        let mut table = None;
        let mut found = 0;
        for (at, element) in elements.iter().enumerate() {
            for cell in &element.cells {
                let Some(&i) = own.get(cell.address()) else {
                    continue;
                };
                let heads = cell.role == Role::ColumnHeader;
                if leaves.contains(&i) {
                    if !heads || *table.get_or_insert(at) != at {
                        return false;
                    }
                    found += 1;
                } else if heads
                    && cells[i].top >= self.header.0 + self.header.1
                    && cells[i].nonempty()
                    && !headings.contains(cells[i].text())
                {
                    return false;
                }
            }
        }
        found == leaves.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sheet of `rows` with `filter`, its cells bold where they begin
    /// with `*`.
    fn sheet(rows: &[&[&str]], merges: &[&str], filter: Option<&str>) -> Value {
        let mut cells = vec![];
        for (y, row) in rows.iter().enumerate() {
            for (x, text) in row.iter().enumerate().filter(|(_, text)| !text.is_empty()) {
                let column = crate::excel::column_name(x as u32 + 1).unwrap();
                cells.push(
                    json!({"address":format!("{column}{}", y + 1),"value":text.trim_start_matches('*'),
                    "type":"string","formula":null,"style":{"bold":text.starts_with('*'),"fill":0,"border":0}}),
                );
            }
        }
        let mut sheet = json!({"name":"S","cells":cells,"merges":merges,"tables":[]});
        if let Some(filter) = filter {
            sheet["auto_filter"] = json!(filter);
        }
        sheet
    }

    fn read(sheet: Value) -> Vec<Element> {
        elements(&crate::extraction::sample(json!({"sheets":[sheet]}))).unwrap()
    }

    /// The column headings of the cell at `address`, from the top.
    fn over(found: &[Element], address: &str) -> Vec<String> {
        let element = (found.iter())
            .find(|e| e.cells.iter().any(|c| c.address() == address))
            .unwrap();
        let cell = (element.cells.iter())
            .find(|c| c.address() == address)
            .unwrap();
        (element.cells.iter())
            .filter(|c| c.role == Role::ColumnHeader)
            .filter(|c| cell.headers.iter().any(|id| **id == *c.id()))
            .map(|c| c.address().to_owned())
            .collect()
    }

    /// The tables read by the filter.
    fn by_filter(found: &[Element]) -> usize {
        (found.iter())
            .filter(|e| {
                (e["reading"]["reason"].as_str()).is_some_and(|r| r.contains("automatic filter"))
            })
            .count()
    }

    /// A list under two rows of headings as plain as its records.
    const PLAIN: [&[&str]; 6] = [
        &["項目一覧"],
        &["識別", "", "属性", ""],
        &["ID", "名前", "型", "説明"],
        &["A1", "受注番号", "文字", "受注を表す"],
        &["", "受注日", "日付", "受けた日"],
        &["A2", "得意先", "文字", "売り先"],
    ];

    #[test]
    fn plain_headings_end_at_the_row_of_the_filter() {
        let merges = ["A2:B2", "C2:D2"];
        assert_eq!(by_filter(&read(sheet(&PLAIN, &merges, None))), 0);
        // As Excel leaves the range where the filter was set on the headings,
        // and on some of the columns.
        for filter in ["A3:D6", "A3:D3", "B3:C6"] {
            let found = read(sheet(&PLAIN, &merges, Some(filter)));
            assert_eq!(by_filter(&found), 1, "{filter}");
            assert_eq!(over(&found, "A6"), ["A2", "A3"], "{filter}");
            assert_eq!(over(&found, "D5"), ["C2", "D3"], "{filter}");
            // The title heads nothing, and stays out of the table.
            let title = (found.iter())
                .find(|e| e.cells.iter().any(|c| c.address() == "A1"))
                .unwrap();
            assert_eq!(title["kind"], "text");
        }
    }

    #[test]
    fn tables_whose_headings_end_at_the_filter_stay_as_read() {
        let rows: [&[&str]; 4] = [
            &["*ID", "*名前", "*説明"],
            &["A1", "受注番号", "受注を表す"],
            &["A2", "受注日", "受けた日"],
            &["A3", "得意先", "売り先"],
        ];
        for filter in ["A1:C4", "A1:C1", "B1:B4"] {
            let plain = read(sheet(&rows, &[], None));
            let found = read(sheet(&rows, &[], Some(filter)));
            assert_eq!(by_filter(&found), 0, "{filter}");
            let values = |e: &[Element]| e.iter().map(Element::to_value).collect::<Vec<_>>();
            assert_eq!(values(&found), values(&plain), "{filter}");
        }
    }

    #[test]
    fn headings_merged_down_past_the_filter_take_the_row_beside_them() {
        let rows: [&[&str]; 5] = [
            &["ID", "属性", ""],
            &["", "型", "説明"],
            &["A1", "文字", "受注を表す"],
            &["A2", "日付", "受けた日"],
            &["A3", "文字", "売り先"],
        ];
        let found = read(sheet(&rows, &["A1:A2", "B1:C1"], Some("A1:C5")));
        assert_eq!(over(&found, "A3"), ["A1"]);
        assert_eq!(over(&found, "C4"), ["B1", "C2"]);
    }

    #[test]
    fn records_merged_down_go_on_under_the_range_of_the_filter() {
        let rows: [&[&str]; 8] = [
            &["区分", "名前", "説明"],
            &["国内", "通常", "倉庫から送る"],
            &["", "", ""],
            &["海外", "急ぎ", "空路で送る"],
            &["", "", ""],
            &["", "", ""],
            &["注記", "別の表", "続かない"],
            &["甲", "乙", "丙"],
        ];
        let merges = ["A2:A3", "B2:B3", "C2:C3", "A4:A5", "B4:B5", "C4:C5"];
        let found = read(sheet(&rows, &merges, Some("A1:C1")));
        assert_eq!(over(&found, "C4"), ["C1"]);
        assert!(over(&found, "C7").is_empty());
    }

    #[test]
    fn what_merges_hide_and_a_note_beside_the_records_leave_the_headings() {
        // B4 is hidden by a merge, and the note goes down beside the records.
        let rows: [&[&str]; 5] = [
            &["識別", "", "注記"],
            &["ID", "名前", ""],
            &["A1", "受注番号", ""],
            &["A2", "受注日", ""],
            &["A3", "得意先", ""],
        ];
        let merges = ["A1:B1", "A4:B4", "C1:C12"];
        let found = read(sheet(&rows, &merges, Some("A2:B5")));
        assert_eq!(by_filter(&found), 1);
        assert_eq!(over(&found, "A3"), ["A1", "A2"]);
        assert_eq!(over(&found, "B5"), ["A1", "B2"]);
    }

    #[test]
    fn a_legend_right_over_ruled_headings_heads_nothing() {
        let rows: [&[&str]; 6] = [
            &["灰色：対象", "水色：単位", ""],
            &["識別", "", "属性"],
            &["ID", "名前", "型"],
            &["A1", "受注番号", "文字"],
            &["A2", "受注日", "日付"],
            &["A3", "得意先", "文字"],
        ];
        let mut ruled = sheet(&rows, &["A2:B2"], Some("A3:C6"));
        for cell in ruled["cells"].as_array_mut().unwrap() {
            if !cell["address"].as_str().unwrap().ends_with('1') {
                cell["style"]["border"] = json!(4);
            }
        }
        let found = read(ruled.clone());
        assert_eq!(over(&found, "A5"), ["A2", "A3"]);
        assert_eq!(over(&found, "B6"), ["A2", "B3"]);
        // A heading left without a border among others is one still.
        for cell in ruled["cells"].as_array_mut().unwrap() {
            let border = if cell["address"] == "A2" { 0 } else { 4 };
            cell["style"]["border"] = json!(border);
        }
        assert_eq!(over(&read(ruled), "A5"), ["A1", "A2", "A3"]);
    }

    #[test]
    fn a_filter_over_no_record_or_no_heading_tells_nothing() {
        for filter in ["A6:D6", "F9:H20", "XFA9:XFD1048576"] {
            assert_eq!(by_filter(&read(sheet(&PLAIN, &[], Some(filter)))), 0);
        }
    }

    /// [`sheet`] whose rows are frozen and printed on every page to `end`.
    fn frozen(rows: &[&[&str]], merges: &[&str], end: u32) -> Value {
        let mut sheet = sheet(rows, merges, None);
        sheet["heading_end"] = json!(end);
        sheet
    }

    fn by_frozen_rows(found: &[Element]) -> usize {
        (found.iter())
            .filter(|e| (e["reading"]["reason"].as_str()).is_some_and(|r| r.contains("freezes")))
            .count()
    }

    #[test]
    fn rows_frozen_and_printed_tell_the_headings_where_there_is_no_filter() {
        let merges = ["A2:B2", "C2:D2"];
        let found = read(frozen(&PLAIN, &merges, 3));
        assert_eq!((by_frozen_rows(&found), by_filter(&found)), (1, 0));
        assert_eq!(over(&found, "A6"), ["A2", "A3"]);
        assert_eq!(over(&found, "D5"), ["C2", "D3"]);
        // A filter goes before them.
        let mut both = frozen(&PLAIN, &merges, 2);
        both["auto_filter"] = json!("A3:D6");
        let found = read(both);
        assert_eq!((by_frozen_rows(&found), by_filter(&found)), (0, 1));
        // Rows that hold a title alone, or nothing, tell nothing.
        for end in [6, 7, 1_048_576] {
            assert_eq!(by_frozen_rows(&read(frozen(&PLAIN, &merges, end))), 0);
        }
    }

    #[test]
    fn headings_the_looks_end_at_the_frozen_rows_stay_as_they_are() {
        let rows: [&[&str]; 4] = [
            &["*ID", "*名前", "*型"],
            &["A1", "受注番号", "文字"],
            &["A2", "受注日", "日付"],
            &["A3", "得意先", "文字"],
        ];
        assert_eq!(by_frozen_rows(&read(frozen(&rows, &[], 1))), 0);
        // Nor do marks far beside the ruled table draw it wider.
        let marked = rows.map(|row| [row, &["", "", "", "■"]].concat());
        let marked: Vec<&[&str]> = marked.iter().map(Vec::as_slice).collect();
        let mut marked = frozen(&marked, &[], 1);
        for cell in marked["cells"].as_array_mut().unwrap() {
            if cell["value"] != "■" {
                cell["style"]["border"] = json!(4);
            }
        }
        let found = read(marked);
        assert_eq!(by_frozen_rows(&found), 0);
        assert_eq!(over(&found, "C3"), ["C1"]);
    }

    /// Records of an ID, a code and a name on most rows, grouped by a row of
    /// more fields, with a mark for the printer down the right edge.
    #[test]
    fn a_mark_on_every_row_makes_no_hierarchy_of_the_fields_before_it() {
        let rows: [&[&str]; 9] = [
            &["*連携ID", "*機能", "*項目ID", "*番号", "*項目名", "*■"],
            &["o01", "送信", "-", "（情報）", "-", "■"],
            &["", "", "028", "00161", "宛名番号", "■"],
            &["", "", "028", "00162", "個人番号", "■"],
            &["", "", "028", "00163", "氏名", "■"],
            &["o02", "照会", "-", "（情報）", "-", "■"],
            &["", "", "028", "00170", "住所", "■"],
            &["", "", "028", "00171", "方書", "■"],
            &["", "", "028", "00172", "郵便番号", "■"],
        ];
        let found = read(sheet(&rows, &[], None));
        assert!(found.iter().all(|e| {
            !(e["reading"]["reason"].as_str()).is_some_and(|r| r.contains("hierarchy of names"))
        }));
        assert_eq!(over(&found, "E4"), ["E1"]);
        assert_eq!(over(&found, "D8"), ["D1"]);
    }
}
