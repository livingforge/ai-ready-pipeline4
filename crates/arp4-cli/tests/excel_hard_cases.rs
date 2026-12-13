//! Sheets that a layout-only reader is likely to misjudge. `Reads` requires a
//! clear interpretation, `Limit` records missing capability, and `Ambiguous`
//! checks only facts shared by defensible interpretations.
use crate::support::hard_cases;

use arp4_cli::{document_structure, documents::Store};
use hard_cases::{Check, Status, bounds, column_name, coordinate};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

/// One case's sheet in the extraction and the elements inferred for it.
struct Reading<'a> {
    sheet: &'a Value,
    cells: BTreeMap<&'a str, &'a Value>,
    elements: Vec<&'a Value>,
    /// Inferred cell by address, with whether its element is a table.
    placed: BTreeMap<&'a str, (bool, &'a Value)>,
    addresses: BTreeMap<&'a str, &'a str>,
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn filled(cell: &Value) -> bool {
    !cell["value"].is_null() && cell["value"] != ""
}

impl<'a> Reading<'a> {
    fn new(extraction: &'a Value, structure: &'a Value, name: &str) -> Self {
        let sheet = list(&extraction["sheets"])
            .iter()
            .find(|s| s["name"] == name)
            .unwrap();
        let elements: Vec<_> = list(&structure["elements"])
            .iter()
            .filter(|e| e["sheet"] == name)
            .collect();
        let inferred = || {
            elements.iter().flat_map(|e| {
                list(&e["cells"])
                    .iter()
                    .map(move |c| (e["kind"] == "table", c))
            })
        };
        Self {
            sheet,
            cells: list(&sheet["cells"])
                .iter()
                .map(|c| (c["address"].as_str().unwrap(), c))
                .collect(),
            placed: inferred()
                .map(|(table, c)| (c["address"].as_str().unwrap(), (table, c)))
                .collect(),
            addresses: inferred()
                .map(|(_, c)| (c["id"].as_str().unwrap(), c["address"].as_str().unwrap()))
                .collect(),
            elements,
        }
    }

    fn tables(&self) -> impl Iterator<Item = &&'a Value> {
        self.elements.iter().filter(|e| e["kind"] == "table")
    }

    /// The IDs of the tables listing the text element holding `address` as
    /// a description.
    fn explained(&self, address: &str) -> Vec<&'a str> {
        let Some(text) = self.elements.iter().find(|e| {
            e["kind"] == "text"
                && list(&e["cells"])
                    .iter()
                    .any(|cell| cell["address"] == address)
        }) else {
            return vec![];
        };
        self.tables()
            .filter(|table| list(&table["descriptions"]).contains(&text["id"]))
            .filter_map(|table| table["id"].as_str())
            .collect()
    }

    fn drawings(&self) -> &'a [Value] {
        list(&self.sheet["drawings"])
    }

    /// Connectors whose both ends name a shape.
    fn attached(&self) -> impl Iterator<Item = &'a Value> {
        self.drawings()
            .iter()
            .filter(|d| list(&d["connections"]).len() == 2)
    }

    /// Whether the extraction holds the named fact.
    fn fact(&self, name: &str) -> bool {
        let cell = |address: &str| self.cells[address];
        match name {
            "A5 に取り消し線がある" => {
                cell("A5")["style"]["strike"] == true && cell("A4")["style"]["strike"] == false
            }
            "C5 と C6 の塗りつぶしを区別できる" => {
                cell("C5")["style"]["fill"] != cell("C6")["style"]["fill"]
            }
            "C5 の色が黄色と分かる" => cell("C5").to_string().contains("FFFF00"),
            "B3 が「令和8年9月1日」と表示されると分かる" => {
                cell("B3").to_string().contains("令和8年9月1日")
            }
            "5 行目と D 列が非表示と分かる" => {
                self.sheet["hidden_rows"] == json!([5])
                    && self.sheet["hidden_columns"] == json!(["D"])
            }
            "B7 が白文字で見えないと分かる" => cell("B7")["font"]["color"] == "FFFFFF",
            "表の候補がある" => self.tables().next().is_some(),
            "メモの文字を取得" => list(&self.sheet["comments"])
                .iter()
                .any(|c| c["text"] == "この金額は暫定。9/15に確定する。"),
            "B4 がエラーと分かる" => cell("B4")["type"] == "error",
            "金額 123450 が 1 つの値として得られる" => self
                .cells
                .values()
                .any(|c| c["value"] == 123450 || c["value"] == "123450"),
            "B3 の値が「東京都」" => cell("B3")["value"] == "東京都",
            "B6 の値が 100" => cell("B6")["value"] == 100,
            "先頭ゼロを含むコードを区別できる" => {
                cell("A5")["value"] == "0013" && cell("A6")["value"] == "12"
            }
            "接続先が分かるコネクタが 2 本" => self.attached().count() == 2,
            "分岐の接続先を区別できる" => {
                let targets = |id: &str| {
                    self.drawings()
                        .iter()
                        .find(|d| d["id"].as_str().is_some_and(|v| v.ends_with(id)))
                        .map(|d| {
                            list(&d["connections"])
                                .iter()
                                .filter_map(|c| c["target"].as_str())
                                .map(|v| v.rsplit('#').next().unwrap())
                                .collect::<Vec<_>>()
                        })
                };
                targets("#5") == Some(vec!["2", "3"])
                    && targets("#6") == Some(vec!["2", "4"])
                    && targets("#7") == Some(vec![])
            }
            "グループ内のコネクタの接続先が分かる" => {
                self.attached().any(|d| d["group"].is_string())
            }
            "図形の文字「りんご」を取得" => {
                self.drawings().iter().any(|d| d["text"] == "りんご")
            }
            "画面遷移図の図形8個と接続6本を取得" => {
                self.drawings()
                    .iter()
                    .filter(|d| d["kind"] == "shape")
                    .count()
                    == 8
                    && self.attached().count() == 6
                    && self.drawings().iter().any(|d| d["text"] == "認証")
            }
            "SmartArt の文字「企画」「設計」「開発」を取得" => self
                .drawings()
                .iter()
                .any(|d| d["kind"] == "graphic" && d["text"] == "企画\n設計\n開発"),
            "チェックボックスのオン・オフが分かる" => {
                let states: Vec<_> = self
                    .drawings()
                    .iter()
                    .map(|d| d["control"]["checked"].clone())
                    .collect();
                states == [json!(true), json!(false)]
            }
            // No field of the extraction carries these; the checks record the gap.
            "選ばれた選択肢が分かる" | "5 行目の取り消しが分かる" => false,
            _ => panic!("unknown fact: {name}"),
        }
    }

    /// The addresses in `range` with a value, except `excluded`, in order.
    fn filled_in(&self, range: &str, excluded: &[&str]) -> Vec<&'a str> {
        let (left, top, right, bottom) = bounds(range);
        let inside = |address: &str| {
            let (column, row, _, _) = bounds(address);
            (left..=right).contains(&column) && (top..=bottom).contains(&row)
        };
        self.cells
            .iter()
            .filter(|(a, c)| inside(a) && filled(c) && !excluded.contains(a))
            .map(|(a, _)| *a)
            .collect()
    }

    /// The table whose cells with a value are exactly those in `range`, except `excluded`.
    fn table_of(&self, range: &str, excluded: &[&str]) -> Option<&&'a Value> {
        let expected = self.filled_in(range, excluded);
        self.tables().find(|table| {
            let mut members: Vec<_> = list(&table["cells"])
                .iter()
                .map(|c| c["address"].as_str().unwrap())
                .filter(|a| self.cells.get(a).is_some_and(|c| filled(c)))
                .collect();
            members.sort_unstable();
            members == expected
        })
    }

    /// The table holding the cells with a value in `range`, apart from cells of
    /// the tables nested in it, at any depth.
    fn nesting_table(&self, range: &str) -> Option<&&'a Value> {
        let expected: BTreeSet<_> = self.filled_in(range, &[]).into_iter().collect();
        let owner = |address: &str| {
            self.tables()
                .find(|t| list(&t["cells"]).iter().any(|c| c["address"] == address))
        };
        let descends = |table: &Value, ancestor: &Value| {
            let mut current = table;
            while let Some(parent) = current["parent"]["element"].as_str() {
                if parent == ancestor["id"] {
                    return true;
                }
                match self.tables().find(|t| t["id"] == parent) {
                    Some(next) => current = next,
                    None => break,
                }
            }
            false
        };
        self.tables().find(|table| {
            let members: BTreeSet<_> = list(&table["cells"])
                .iter()
                .map(|c| c["address"].as_str().unwrap())
                .filter(|a| self.cells.get(a).is_some_and(|c| filled(c)))
                .collect();
            members.is_subset(&expected)
                && !members.is_empty()
                && expected
                    .difference(&members)
                    .all(|a| owner(a).is_some_and(|t| descends(t, table)))
        })
    }

    /// `None` when the check holds, otherwise what was read instead.
    fn failure(&self, check: &Check) -> Option<String> {
        let role = |address: &str| {
            self.placed
                .get(address)
                .map_or("(not extracted)", |(_, c)| c["role"].as_str().unwrap())
        };
        match check {
            Check::Nested(range, holder, context) => {
                let Some(child) = self.nesting_table(range) else {
                    return Some(format!("{range} is not one table"));
                };
                let parent = self.tables().find(|table| {
                    list(&table["cells"])
                        .iter()
                        .any(|cell| cell["address"] == *holder)
                });
                let Some(parent) = parent else {
                    return Some(format!("{holder} is in no table"));
                };
                if child["parent"]["element"] != parent["id"] {
                    return Some(format!(
                        "{range} is nested in {}, not in {}",
                        child["parent"]["element"], parent["id"]
                    ));
                }
                let mut actual: Vec<_> = list(&child["parent"]["context"])
                    .iter()
                    .map(|id| self.addresses[id.as_str().unwrap()])
                    .collect();
                let mut expected = context.to_vec();
                actual.sort_unstable();
                expected.sort_unstable();
                (actual != expected)
                    .then(|| format!("{range} has context {actual:?}, expected {expected:?}"))
            }
            Check::Table(range) | Check::TableExcept(range, _) => {
                let excluded = match check {
                    Check::TableExcept(_, addresses) => *addresses,
                    _ => &[],
                };
                self.table_of(range, excluded).is_none().then(|| {
                    let reasons: Vec<_> = self
                        .tables()
                        .map(|t| t["reading"]["reason"].as_str().unwrap())
                        .collect();
                    format!("{range} is not one table; tables: {reasons:?}")
                })
            }
            Check::Outside(address) => self
                .placed
                .get(address)
                .is_some_and(|(table, _)| *table)
                .then(|| format!("{address} is in a table as {}", role(address))),
            Check::Present(address) => (!self.cells.contains_key(address)
                || !self.placed.contains_key(address))
            .then(|| format!("{address} is missing from extraction or structure")),
            Check::Title(address) => {
                if self.placed.get(address).is_some_and(|(table, _)| *table) {
                    (role(address) != "text")
                        .then(|| format!("{address} is {}, not a title", role(address)))
                } else {
                    self.explained(address)
                        .is_empty()
                        .then(|| format!("{address} is a description of no table"))
                }
            }
            Check::Describes(address, holder) => {
                let explained = self.explained(address);
                let holding = self.tables().find(|table| {
                    list(&table["cells"])
                        .iter()
                        .any(|cell| cell["address"] == *holder)
                });
                match holding {
                    None => Some(format!("{holder} is in no table")),
                    Some(table) => (!explained.contains(&table["id"].as_str().unwrap()))
                        .then(|| format!("{address} describes {explained:?}, not {}", table["id"])),
                }
            }
            Check::Role(address, expected) => (role(address) != *expected)
                .then(|| format!("{address} is {}, not {expected}", role(address))),
            Check::Headers(address, expected) | Check::HeadersAllowed(address, expected, _) => {
                let mut actual: Vec<_> = self
                    .placed
                    .get(address)
                    .map(|(_, c)| {
                        list(&c["headers"])
                            .iter()
                            .map(|h| self.addresses[h.as_str().unwrap()])
                            .collect()
                    })
                    .unwrap_or_default();
                let mut expected = expected.to_vec();
                actual.sort_unstable();
                expected.sort_unstable();
                let matches = match check {
                    Check::Headers(_, _) => actual == expected,
                    Check::HeadersAllowed(_, required, optional) => {
                        required.iter().all(|header| actual.contains(header))
                            && actual.iter().all(|header| {
                                required.contains(header) || optional.contains(header)
                            })
                    }
                    _ => unreachable!(),
                };
                (!matches)
                    .then(|| format!("{address} has headers {actual:?}, expected {expected:?}"))
            }
            Check::Fact(name) => (!self.fact(name)).then(|| format!("not extracted: {name}")),
        }
    }
}

/// Imports a workbook as `documents import` does and infers its structure.
fn read(root: &Path, workbook: Vec<u8>) -> (Value, Value) {
    let store = Store::init(root, "docs").unwrap();
    let path = root.join("docs/hard-cases.xlsx");
    fs::write(&path, workbook).unwrap();
    let imported = store.import(&path).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    let structure = document_structure::initialize(root, &extraction)
        .unwrap()
        .to_value();
    // Checked cell by cell with each cell's font and style in place.
    let mut view = extraction.fields.clone();
    view["sheets"] = extraction
        .sheets
        .iter()
        .map(|sheet| arp4_cli::extraction::sheet_view(sheet).unwrap())
        .collect();
    (view, structure)
}

#[test]
#[ignore = "manual performance measurement"]
fn benchmark_large_tree_readings() {
    for groups in [100, 200, 400, 800] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path(), "docs").unwrap();
        let path = dir.path().join("docs/tree.xlsx");
        let book = hard_cases::workbook(vec![(
            "Tree".to_owned(),
            hard_cases::large_machine_tree(groups),
        )]);
        // Kept for timing whole commands: ARP_TREE_OUT=<folder>.
        if let Ok(out) = std::env::var("ARP_TREE_OUT") {
            fs::write(
                Path::new(&out).join(format!("tree-{}.xlsx", groups * 10)),
                &book,
            )
            .unwrap();
        }
        fs::write(&path, book).unwrap();
        let imported = store.import(&path).unwrap();
        let proposal = Path::new(imported["proposal"].as_str().unwrap());
        let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
        // Inferred anew, not read from the cache the import filled.
        let _ = fs::remove_dir_all(dir.path().join(".arp/cache/structure"));
        let started = std::time::Instant::now();
        let structure = document_structure::initialize(dir.path(), &extraction)
            .unwrap()
            .to_value();
        eprintln!(
            "tree rows={} trees={} infer_s={:.2}",
            groups * 10,
            trees(&structure).len(),
            started.elapsed().as_secs_f64()
        );
    }
}

#[test]
fn hard_cases_preserve_clear_readings_and_mark_ambiguity() {
    let cases = hard_cases::cases();
    let dir = tempfile::tempdir().unwrap();
    let (extraction, structure) = read(
        dir.path(),
        hard_cases::workbook(
            hard_cases::cases()
                .into_iter()
                .map(|c| (c.id.to_owned(), c.sheet))
                .collect(),
        ),
    );
    let mut wrong = vec![];
    for case in &cases {
        let reading = Reading::new(&extraction, &structure, case.id);
        let failures: Vec<_> = case
            .checks
            .iter()
            .enumerate()
            .filter_map(|(i, c)| reading.failure(c).map(|message| (i, message)))
            .collect();
        if std::env::var_os("ARP_HARD_CASE_DIAGNOSTICS").is_some() {
            eprintln!("{} {}: {:?}", case.id, case.title, failures);
            if matches!(case.status, Status::Ambiguous(_)) {
                let tables: Vec<_> = reading
                    .tables()
                    .map(|table| {
                        let addresses: Vec<_> = list(&table["cells"])
                            .iter()
                            .filter_map(|cell| cell["address"].as_str())
                            .collect();
                        json!({"id":table["id"],"first":addresses.first(),"last":addresses.last(),
                            "cells":addresses.len(),"reason":table["reading"]["reason"]})
                    })
                    .collect();
                eprintln!("{} inferred tables: {}", case.id, json!(tables));
            }
        }
        match &case.status {
            Status::Reads if !failures.is_empty() => {
                wrong.push(format!(
                    "{} {}: {}",
                    case.id,
                    case.title,
                    failures
                        .iter()
                        .map(|(i, message)| format!("check {i}: {message}"))
                        .collect::<Vec<_>>()
                        .join("; ")
                ));
            }
            Status::Ambiguous(reason) if !failures.is_empty() => wrong.push(format!(
                "{} {}: common facts failed ({reason}): {failures:?}",
                case.id, case.title
            )),
            Status::Limit(reason) if failures.is_empty() => wrong.push(format!(
                "{} {}: is now read as a person reads it; mark it `Reads` (was: {reason})",
                case.id, case.title
            )),
            _ => {}
        }
    }
    let table_cells = |name: &str| {
        let reading = Reading::new(&extraction, &structure, name);
        reading
            .tables()
            .map(|table| {
                list(&table["cells"])
                    .iter()
                    .filter_map(|cell| cell["address"].as_str())
                    .filter(|address| reading.cells.get(address).is_some_and(|cell| filled(cell)))
                    .collect::<std::collections::BTreeSet<_>>()
            })
            .collect::<Vec<_>>()
    };
    for variant in ["F11", "F12", "F13"] {
        assert_eq!(
            table_cells("F10"),
            table_cells(variant),
            "{variant} changed table ownership"
        );
    }
    let print_xml: Vec<_> = list(&extraction["print_settings"])
        .iter()
        .filter_map(|setting| setting["xml"].as_str())
        .collect();
    assert!(print_xml.iter().any(|xml| xml.contains("'F12'!$A$1:$W$24")));
    assert!(print_xml.iter().any(|xml| xml.contains("'F13'!$A$1:$W$40")));
    assert!(print_xml.iter().any(|xml| xml.contains("fitToPage=\"1\"")));
    assert!(print_xml.iter().any(|xml| xml.contains("<rowBreaks")));
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn inferred_structure_of_the_hard_cases_is_valid() {
    let dir = tempfile::tempdir().unwrap();
    let (extraction, structure) = read(
        dir.path(),
        hard_cases::workbook(
            hard_cases::cases()
                .into_iter()
                .filter(|c| c.id != "E01")
                .map(|c| (c.id.to_owned(), c.sheet))
                .collect(),
        ),
    );
    let validation =
        document_structure::validate(dir.path(), &crate::support::typed(&extraction), &structure)
            .unwrap();
    assert_eq!(validation["valid"], true, "{validation}");
}

/// The tables of a reading that the inference read as a hierarchy of names,
/// with their sheets.
fn trees(structure: &Value) -> Vec<(&str, &Value)> {
    list(&structure["elements"])
        .iter()
        .filter(|e| {
            e["kind"] == "table"
                && e["reading"]["reason"]
                    .as_str()
                    .is_some_and(|r| r.starts_with("A hierarchy of names"))
        })
        .map(|e| (e["sheet"].as_str().unwrap(), e))
        .collect()
}

/// The address of each cell ID of a table.
fn addresses(table: &Value) -> BTreeMap<&str, &str> {
    list(&table["cells"])
        .iter()
        .map(|c| (c["id"].as_str().unwrap(), c["address"].as_str().unwrap()))
        .collect()
}

/// Variants the reading does not yet keep, with the reason.
const VARIANT_LIMITS: &[(&str, &str)] = &[
    (
        "F07+L2",
        "the unmerged blank line inserted under records with merged cells joins neither record, so the records after it make a table of their own",
    ),
    ("F08+L2", "as F07+L2"),
    ("F09+L2", "as F07+L2"),
    (
        "F07+Rb",
        "the columns before the new note column hold no cells on most records, so a note on a later record reaches no value through ruled blanks and stands apart",
    ),
    ("F08+Rb", "as F07+Rb"),
    ("F09+Rb", "as F07+Rb"),
    (
        "T18+MR",
        "the empty ruled row joining the tree loses its lines, and an empty row without lines parts tables",
    ),
];

/// A change of the ruling of a sheet.
type Ruling<'a> = dyn Fn(&mut hard_cases::Sheet) + 'a;

/// A cell a variant adds, and how it must read: its role, the heading over
/// it, and, for a value on a second line of a record, the line whose record
/// it belongs to.
struct Added {
    address: String,
    role: &'static str,
    heading: String,
    record: Option<u32>,
}

/// A tree case with columns or a row inserted: before which columns and row
/// of the case, and the cells it adds.
struct Variant<'a> {
    name: String,
    columns: Vec<u32>,
    row: Option<u32>,
    table: &'a Value,
    added: Vec<Added>,
}

impl Variant<'_> {
    /// Where a cell of the case stands in the variant.
    fn moved(&self, address: &str) -> String {
        let (column, row) = coordinate(address);
        let column = column + self.columns.iter().filter(|&&x| column >= x).count() as u32;
        let row = row + u32::from(self.row.is_some_and(|y| row >= y));
        format!("{}{row}", column_name(column))
    }

    /// Whether a cell of the variant stands in a column it inserts.
    fn inserted(&self, address: &str) -> bool {
        let (column, _) = coordinate(address);
        let mut at: Vec<u32> = self.columns.clone();
        at.sort_unstable();
        at.iter().enumerate().any(|(k, &x)| column == x + k as u32)
    }
}

/// A tree keeps its reading beside a column that groups its rows on the left,
/// beside a column of one note on the right, and with a second line under its
/// first record holding a value of that record: each cell of the tree keeps
/// its role, its headers gain only cells of the new columns, and the new
/// cells read as what they are.
#[test]
fn tree_readings_survive_columns_beside_them() {
    tree_readings_survive(Change::Columns);
}

/// A tree keeps its reading with a line left out of its ruling: the left or
/// right edge, the lines of one row in the middle, or the lines between the
/// columns.
#[test]
fn tree_readings_survive_lines_left_out() {
    tree_readings_survive(Change::Lines);
}

/// The changes of a tree case [`tree_readings_survive`] reads, each a test of
/// its own: the variants of both take as long to read as the other tests of
/// this file together.
#[derive(PartialEq)]
enum Change {
    Columns,
    Lines,
}

fn tree_readings_survive(change: Change) {
    let cases = hard_cases::cases();
    let dir = tempfile::tempdir().unwrap();
    // Each sheet is read on its own, so the large table, which is no tree,
    // is left out.
    let (_, structure) = read(
        dir.path(),
        hard_cases::workbook(
            cases
                .iter()
                .filter(|c| c.id != "E01")
                .map(|c| (c.id.to_owned(), c.sheet.clone()))
                .collect(),
        ),
    );
    let trees_read = trees(&structure);
    let mut variants = vec![];
    let mut sheets = vec![];
    for case in &cases {
        let owned: Vec<_> = trees_read.iter().filter(|(s, _)| *s == case.id).collect();
        let [(_, table)] = owned.as_slice() else {
            continue;
        };
        let cells = list(&table["cells"]);
        let at = |c: &Value| coordinate(c["address"].as_str().unwrap());
        let headings: BTreeSet<u32> = cells
            .iter()
            .filter(|c| c["role"] == "column_header")
            .map(|c| at(c).1)
            .collect();
        // Trees under one heading row only; others have no column to head.
        let [heading] = headings.into_iter().collect::<Vec<_>>()[..] else {
            continue;
        };
        // A title over the whole width heads the new column too, as a heading
        // over the names, when it no longer reaches the whole width.
        if cells
            .iter()
            .any(|c| c["role"] == "text" && at(c).1 < heading)
        {
            continue;
        }
        let bottom = cells.iter().map(|c| at(c).1).max().unwrap();
        // The edges of the rows as drawn, blank cells of their bands included.
        let (left, right) = case.sheet.columns(heading, bottom).unwrap();
        let machine = |sheet: &mut hard_cases::Sheet, rows: std::ops::RangeInclusive<u32>| {
            let like = format!("{}{heading}", column_name(left + 1));
            sheet.label(
                &format!("{}{heading}", column_name(left)),
                "マシン名",
                Some(&like),
            );
            for row in rows {
                sheet.label(&format!("{}{row}", column_name(left)), "X", None);
            }
        };
        let machines = |rows: std::ops::RangeInclusive<u32>| -> Vec<Added> {
            rows.map(|row| Added {
                address: format!("{}{row}", column_name(left)),
                role: "row_header",
                heading: format!("{}{heading}", column_name(left)),
                record: None,
            })
            .collect()
        };
        let columns = change == Change::Columns;
        if let Some(mut sheet) = case.sheet.with_column(left).filter(|_| columns) {
            machine(&mut sheet, heading + 1..=bottom);
            let name = format!("{}+L", case.id);
            variants.push(Variant {
                name: name.clone(),
                columns: vec![left],
                row: None,
                table,
                added: machines(heading + 1..=bottom),
            });
            sheets.push((name, sheet));
        }
        if let Some(mut sheet) = case.sheet.with_column(right + 1).filter(|_| columns) {
            let column = column_name(right + 1);
            let like = format!("{}{heading}", column_name(right));
            sheet.label(&format!("{column}{heading}"), "備考", Some(&like));
            let note = format!("{column}{}", heading + 1);
            sheet.label(&note, "注記", None);
            let name = format!("{}+R", case.id);
            variants.push(Variant {
                name: name.clone(),
                columns: vec![right + 1],
                row: None,
                table,
                added: vec![Added {
                    address: note.clone(),
                    role: "data",
                    heading: format!("{column}{heading}"),
                    record: None,
                }],
            });
            sheets.push((name, sheet.clone()));
            // A second note above the last row, and the last row left open
            // at the bottom: the notes are no table of their own beside it.
            // The note column is ruled down the whole table, and the tree is
            // tall enough for two notes to stay sparse.
            let second = format!("{column}{}", heading + 3);
            if heading + 6 <= bottom {
                for row in heading + 2..=bottom {
                    if row != heading + 3 {
                        sheet.label(&format!("{column}{row}"), "", None);
                    }
                }
                sheet.label(&second, "注記", None);
                sheet.open_bottom(bottom);
                let name = format!("{}+Rb", case.id);
                variants.push(Variant {
                    name: name.clone(),
                    columns: vec![right + 1],
                    row: None,
                    table,
                    added: [note, second]
                        .into_iter()
                        .map(|address| Added {
                            address,
                            role: "data",
                            heading: format!("{column}{heading}"),
                            record: None,
                        })
                        .collect(),
                });
                sheets.push((name, sheet));
            }
        }
        // A second line under the first record, drawn in its box, holding
        // only the machine and a note of that record.
        let second = heading + 2;
        if let Some(mut sheet) = case
            .sheet
            .with_column(left)
            .filter(|_| columns)
            .and_then(|s| s.with_column(right + 2))
            .and_then(|s| s.with_row(second))
        {
            machine(&mut sheet, heading + 1..=bottom + 1);
            sheet.blank_like(heading + 1, second, (left + 1, right + 1));
            let column = column_name(right + 2);
            let like = format!("{}{heading}", column_name(right + 1));
            sheet.label(&format!("{column}{heading}"), "備考", Some(&like));
            sheet.label(&format!("{column}{}", heading + 1), "", None);
            let note = format!("{column}{second}");
            sheet.label(&note, "注記", None);
            let name = format!("{}+L2", case.id);
            let mut added = machines(heading + 1..=bottom + 1);
            added.push(Added {
                address: note,
                role: "data",
                heading: format!("{column}{heading}"),
                record: Some(heading + 1),
            });
            variants.push(Variant {
                name: name.clone(),
                columns: vec![left, right + 1],
                row: Some(second),
                table,
                added,
            });
            sheets.push((name, sheet));
        }
        if columns {
            continue;
        }
        // A line left out of the ruling: the left or right edge, the lines
        // of one row in the middle, or the lines between the columns.
        let middle = (heading + 1 + bottom) / 2;
        let rulings: [(&str, &Ruling<'_>); 5] = [
            ("+OL", &|s| {
                for row in heading..=bottom {
                    s.drop_line(row, left, 0);
                }
            }),
            ("+OR", &|s| {
                for row in heading..=bottom {
                    s.drop_line(row, right, 1);
                }
            }),
            ("+MR", &|s| {
                if heading + 1 < middle && middle < bottom {
                    for column in left..=right {
                        s.drop_line(middle, column, 2);
                        s.drop_line(middle, column, 3);
                    }
                }
            }),
            ("+NV", &|s| {
                for row in heading..=bottom {
                    for column in left..right {
                        s.drop_line(row, column, 1);
                    }
                }
            }),
            ("+NH", &|s| {
                for row in heading + 1..bottom {
                    for column in left..=right {
                        s.drop_line(row, column, 3);
                    }
                }
            }),
        ];
        for (suffix, change) in rulings {
            let mut sheet = case.sheet.clone();
            change(&mut sheet);
            let name = format!("{}{suffix}", case.id);
            variants.push(Variant {
                name: name.clone(),
                columns: vec![],
                row: None,
                table,
                added: vec![],
            });
            sheets.push((name, sheet));
        }
    }
    assert!(variants.len() >= 200, "only {} variants", variants.len());
    let dir = tempfile::tempdir().unwrap();
    let (_, changed) = read(dir.path(), hard_cases::workbook(sheets));
    let changed_trees = trees(&changed);
    let mut wrong = vec![];
    let mut limited: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for variant in &variants {
        let name = &variant.name;
        let check = || -> Vec<String> {
            let mut wrong = vec![];
            let owned: Vec<_> = changed_trees.iter().filter(|(s, _)| s == name).collect();
            let [(_, now)] = owned.as_slice() else {
                wrong.push(format!("{name}: {} tables read as a tree", owned.len()));
                return wrong;
            };
            let (before, after) = (addresses(variant.table), addresses(now));
            let headers = |c: &Value, ids: &BTreeMap<&str, &str>| -> BTreeSet<String> {
                list(&c["headers"])
                    .iter()
                    .map(|h| ids[h.as_str().unwrap()].to_owned())
                    .collect()
            };
            let cells: BTreeMap<&str, &Value> = list(&now["cells"])
                .iter()
                .map(|c| (c["address"].as_str().unwrap(), c))
                .collect();
            // A name heading a new value comes to head something on its row.
            let mut noted = BTreeSet::new();
            for added in &variant.added {
                let Some(cell) = cells.get(added.address.as_str()) else {
                    wrong.push(format!("{name}: new {} left the tree", added.address));
                    continue;
                };
                let is = headers(cell, &after);
                // A value of a record on its second line belongs to a cell of the
                // record's first line, not of the new columns.
                let owned = added.record.is_none_or(|row| {
                    is.iter()
                        .any(|a| coordinate(a).1 == row && !variant.inserted(a))
                });
                if cell["role"] != added.role || !is.contains(&added.heading) || !owned {
                    wrong.push(format!(
                        "{name}: new {} is {} with headers {is:?}",
                        added.address, cell["role"]
                    ));
                }
                if added.role == "data" {
                    noted.extend(is);
                }
            }
            for cell in list(&variant.table["cells"]) {
                let address = variant.moved(cell["address"].as_str().unwrap());
                let Some(now) = cells.get(address.as_str()) else {
                    wrong.push(format!("{name}: {address} left the tree"));
                    continue;
                };
                let heads_note = noted.contains(&address) && now["role"] == "row_header";
                if now["role"] != cell["role"] && !heads_note {
                    wrong.push(format!(
                        "{name}: {address} is {}, was {}",
                        now["role"], cell["role"]
                    ));
                }
                let was: BTreeSet<String> = headers(cell, &before)
                    .iter()
                    .map(|a| variant.moved(a))
                    .collect();
                let is = headers(now, &after);
                let gained_new = is.difference(&was).all(|a| variant.inserted(a));
                if !was.is_subset(&is) || !gained_new {
                    wrong.push(format!("{name}: {address} has headers {is:?}, was {was:?}"));
                }
            }
            wrong
        };
        let found = check();
        if VARIANT_LIMITS.iter().any(|(id, _)| id == name) {
            limited.insert(name.as_str(), found);
        } else {
            wrong.extend(found);
        }
    }
    for (id, reason) in VARIANT_LIMITS
        .iter()
        .filter(|(id, _)| variants.iter().any(|v| v.name == *id))
    {
        if limited.get(id).is_some_and(Vec::is_empty) {
            wrong.push(format!(
                "{id} now reads as its case does; remove it from VARIANT_LIMITS (was: {reason})"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "
{}",
        wrong.join(
            "
"
        )
    );
}
