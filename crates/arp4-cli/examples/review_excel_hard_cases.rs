//! Write every adversarial Excel case with what the inference reads from it,
//! for a person to judge whether the reading and the case's expectations are
//! right: each sheet's cells with their values, merges, fills, borders and
//! sizes, the elements inferred for it with each cell's role and headers,
//! and the case's checks with whether the reading meets them.
#[allow(dead_code)]
#[path = "../tests/support/hard_cases.rs"]
mod hard_cases;

use anyhow::{Context, Result, ensure};
use arp4_cli::{document_source::Source, document_structure, documents::Store, excel};
use hard_cases::{Check, Status, bounds};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn filled(cell: &Value) -> bool {
    !cell["value"].is_null() && cell["value"] != ""
}

/// A check as the page lists it: its kind, its terms and the reading's verdict
/// on it, `null` where it is a fact this tool does not judge.
fn check_json(check: &Check, reading: &Reading<'_>) -> Value {
    let (kind, terms): (&str, Value) = match check {
        Check::Table(range) => ("table", json!({"range":range})),
        Check::TableExcept(range, except) => ("table", json!({"range":range,"except":except})),
        Check::Outside(address) => ("outside", json!({"cell":address})),
        Check::Present(address) => ("present", json!({"cell":address})),
        Check::Title(address) => ("title", json!({"cell":address})),
        Check::Role(address, role) => ("role", json!({"cell":address,"role":role})),
        Check::Headers(address, headers) => ("headers", json!({"cell":address,"headers":headers})),
        Check::HeadersAllowed(address, required, optional) => (
            "headers_allowed",
            json!({"cell":address,"headers":required,"optional":optional}),
        ),
        Check::Describes(address, holder) => {
            ("describes", json!({"cell":address,"table_of":holder}))
        }
        Check::Nested(range, holder, context) => (
            "nested",
            json!({"range":range,"holder":holder,"context":context}),
        ),
        Check::Fact(name) => ("fact", json!({"fact":name})),
    };
    let failure = reading.failure(check);
    json!({"kind":kind,"terms":terms,
        "met":failure.as_ref().map(|f| Value::Bool(f.is_none())).unwrap_or(Value::Null),
        "detail":failure.flatten()})
}

/// One case's sheet in the extraction and the elements inferred for it.
struct Reading<'a> {
    cells: BTreeMap<&'a str, &'a Value>,
    elements: Vec<&'a Value>,
    placed: BTreeMap<&'a str, (bool, &'a Value)>,
    addresses: BTreeMap<&'a str, &'a str>,
}

impl<'a> Reading<'a> {
    fn tables(&self) -> impl Iterator<Item = &&'a Value> {
        self.elements.iter().filter(|e| e["kind"] == "table")
    }

    fn filled_in(&self, range: &str, excluded: &[&str]) -> Vec<&'a str> {
        let (left, top, right, bottom) = bounds(range);
        self.cells
            .iter()
            .filter(|(a, c)| {
                let (column, row, _, _) = bounds(a);
                (left..=right).contains(&column)
                    && (top..=bottom).contains(&row)
                    && filled(c)
                    && !excluded.contains(a)
            })
            .map(|(a, _)| *a)
            .collect()
    }

    /// `None` for a check this tool does not judge, else `None` inside when it
    /// holds or what was read instead.
    fn failure(&self, check: &Check) -> Option<Option<String>> {
        let role = |address: &str| {
            self.placed
                .get(address)
                .map_or("(not extracted)", |(_, c)| c["role"].as_str().unwrap_or(""))
        };
        Some(match check {
            Check::Table(range) | Check::TableExcept(range, _) => {
                let excluded = match check {
                    Check::TableExcept(_, addresses) => *addresses,
                    _ => &[],
                };
                let expected = self.filled_in(range, excluded);
                let found = self.tables().any(|table| {
                    let mut members: Vec<_> = list(&table["cells"])
                        .iter()
                        .filter_map(|c| c["address"].as_str())
                        .filter(|a| self.cells.get(a).is_some_and(|c| filled(c)))
                        .collect();
                    members.sort_unstable();
                    members == expected
                });
                (!found).then(|| format!("{range} の値は1つの表になっていない"))
            }
            Check::Outside(address) => self
                .placed
                .get(address)
                .is_some_and(|(table, _)| *table)
                .then(|| format!("{address} は表の {}", role(address))),
            Check::Present(address) => (!self.cells.contains_key(address)
                || !self.placed.contains_key(address))
            .then(|| format!("{address} が抽出・構造にない")),
            Check::Title(address) => {
                let in_table = self.placed.get(address).is_some_and(|(table, _)| *table);
                (in_table && role(address) != "text")
                    .then(|| format!("{address} は表の {}", role(address)))
            }
            Check::Role(address, expected) => {
                (role(address) != *expected).then(|| format!("{address} は {}", role(address)))
            }
            Check::Headers(address, expected) | Check::HeadersAllowed(address, expected, _) => {
                let mut actual: Vec<&str> = self
                    .placed
                    .get(address)
                    .map(|(_, c)| {
                        list(&c["headers"])
                            .iter()
                            .filter_map(|h| self.addresses.get(h.as_str()?).copied())
                            .collect()
                    })
                    .unwrap_or_default();
                actual.sort_unstable();
                let mut wanted = expected.to_vec();
                wanted.sort_unstable();
                let matches = match check {
                    Check::HeadersAllowed(_, required, optional) => {
                        required.iter().all(|h| actual.contains(h))
                            && actual
                                .iter()
                                .all(|h| required.contains(h) || optional.contains(h))
                    }
                    _ => actual == wanted,
                };
                (!matches).then(|| format!("{address} の見出しは {actual:?}"))
            }
            _ => return None,
        })
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        args.len() == 1,
        "usage: review_excel_hard_cases <new-output-directory>"
    );
    let out = PathBuf::from(&args[0]);
    ensure!(!out.exists(), "use a new output directory");
    fs::create_dir_all(out.join("docs"))?;
    let root = dunce::canonicalize(&out)?;
    let cases = hard_cases::cases();
    let sheets: Vec<_> = cases
        .iter()
        .map(|case| (case.id.to_owned(), case.sheet.clone()))
        .collect();
    let path = root.join("docs/hard-cases.xlsx");
    fs::write(&path, hard_cases::workbook(sheets))?;
    let store = Store::init(&root, "docs")?;
    let imported = store.import(&path)?;
    let proposal = PathBuf::from(imported["proposal"].as_str().context("proposal")?);
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json"))?;
    let structure = document_structure::initialize(&root, &extraction)?.to_value();
    let Source::Excel(book) = Source::open(&path)? else {
        anyhow::bail!("not a workbook");
    };
    let looks = excel::sheet_looks(&book)?;
    let mut written = vec![];
    for case in &cases {
        let sheet = extraction
            .sheets
            .iter()
            .find(|s| s["name"] == case.id)
            .with_context(|| format!("sheet {}", case.id))?;
        let view = arp4_cli::extraction::sheet_view(sheet)?;
        let look = &looks[case.id];
        let elements: Vec<&Value> = list(&structure["elements"])
            .iter()
            .filter(|e| e["sheet"] == case.id)
            .collect();
        let mut placed = BTreeMap::new();
        let mut addresses = BTreeMap::new();
        for element in &elements {
            for cell in list(&element["cells"]) {
                if let (Some(address), Some(id)) = (cell["address"].as_str(), cell["id"].as_str()) {
                    placed.insert(address, (element["kind"] == "table", cell));
                    addresses.insert(id, address);
                }
            }
        }
        let cells: BTreeMap<&str, &Value> = list(&view["cells"])
            .iter()
            .filter_map(|c| Some((c["address"].as_str()?, c)))
            .collect();
        let reading = Reading {
            cells: cells.clone(),
            elements: elements.clone(),
            placed,
            addresses: addresses.clone(),
        };
        // The grid the page draws: through every cell, merge and painted cell.
        let (mut columns, mut rows) = (1, 1);
        let mut reach = |c: u32, r: u32| {
            columns = columns.max(c);
            rows = rows.max(r);
        };
        for address in cells.keys() {
            let (c, r) = excel::coordinate(address)?;
            reach(c, r);
        }
        for range in list(&sheet["merges"]).iter().filter_map(Value::as_str) {
            let (_, _, c, r) = bounds(range);
            reach(c, r);
        }
        for (c, r) in look.painted() {
            reach(c, r);
        }
        let mut grid_cells = vec![];
        let mut seen = BTreeSet::new();
        let mut places: Vec<(u32, u32)> = look.painted().collect();
        for address in cells.keys() {
            places.push(excel::coordinate(address)?);
        }
        places.sort_unstable();
        for (c, r) in places {
            if !seen.insert((c, r)) {
                continue;
            }
            let address = format!("{}{r}", excel::column_name(c)?);
            let format = look.cell(c, r).cloned().unwrap_or_default();
            let cell = cells.get(address.as_str());
            let text = match cell.map(|c| &c["value"]) {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Null) | None => String::new(),
                Some(value @ Value::Number(_)) => excel::number_format::display(
                    value,
                    cell.and_then(|c| c["number_format"].as_str())
                        .unwrap_or("General"),
                    book.date1904,
                ),
                Some(other) => other.to_string(),
            };
            let borders: Vec<Value> = format
                .borders
                .iter()
                .map(|b| b.as_ref().map_or(Value::Null, |b| json!(b.style)))
                .collect();
            grid_cells.push(json!({"a":address,"v":text,
                "bold":cell.is_some_and(|c| c["style"]["bold"] == true || c["font"]["bold"] == true),
                "fill":format.fill,"borders":borders,"align":format.horizontal,"wrap":format.wrap,
                "formula":cell.and_then(|c| c["formula"].as_str())}));
        }
        let widths: Vec<f64> = (1..=columns + 1).map(|c| look.width(c)).collect();
        // Hidden rows and columns, which the page draws narrow but visible.
        let hidden_columns: Vec<u32> = list(&sheet["hidden_columns"])
            .iter()
            .filter_map(Value::as_str)
            .map(|name| excel::coordinate(&format!("{name}1")).map(|(c, _)| c))
            .collect::<Result<_>>()?;
        let heights: Vec<f64> = (1..=rows + 1).map(|r| look.height(r)).collect();
        let read: Vec<Value> = elements
            .iter()
            .map(|e| {
                let cells: Vec<Value> = list(&e["cells"])
                    .iter()
                    .map(|c| {
                        let headers: Vec<&str> = list(&c["headers"])
                            .iter()
                            .filter_map(|h| addresses.get(h.as_str()?).copied())
                            .collect();
                        json!({"a":c["address"],"role":c["role"],"headers":headers})
                    })
                    .collect();
                json!({"id":e["id"],"kind":e["kind"],"reason":e["reading"]["reason"],
                    "descriptions":e.get("descriptions").cloned().unwrap_or_else(|| json!([])),
                    "cells":cells})
            })
            .collect();
        let (status, reason) = match &case.status {
            Status::Reads => ("reads", ""),
            Status::Limit(reason) => ("limit", *reason),
            Status::Ambiguous(reason) => ("ambiguous", *reason),
        };
        let checks: Vec<Value> = case
            .checks
            .iter()
            .map(|c| check_json(c, &reading))
            .collect();
        written.push(
            json!({"id":case.id,"title":case.title,"status":status,"status_reason":reason,
            "grid":{"columns":columns + 1,"rows":rows + 1,"widths":widths,"heights":heights,
                "cells":grid_cells,"merges":sheet["merges"],
                "hidden":{"columns":hidden_columns,"rows":sheet["hidden_rows"]}},
            "elements":read,"checks":checks}),
        );
    }
    let data = json!({"generated":"hard cases of tests/support/hard_cases.rs","program":env!("CARGO_PKG_VERSION"),
        "cases":written});
    fs::write(out.join("cases.json"), serde_json::to_vec(&data)?)?;
    println!("{}", out.join("cases.json").display());
    Ok(())
}
