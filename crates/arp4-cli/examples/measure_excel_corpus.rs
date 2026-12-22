//! Measure native import and optional independently produced structure interpretations.
use anyhow::{Context, Result, ensure};
use arp4_cli::{data, document_structure, documents::Store, excel};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn string(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn inside(address: &str, range: &str) -> bool {
    let (a, b) = range.split_once(':').unwrap_or((range, range));
    let (Ok(p), Ok(a), Ok(b)) = (
        excel::coordinate(address),
        excel::coordinate(a),
        excel::coordinate(b),
    ) else {
        return false;
    };
    p.0 >= a.0 && p.0 <= b.0 && p.1 >= a.1 && p.1 <= b.1
}
fn metric(hit: usize, total: usize) -> Value {
    json!({"correct":hit,"total":total,"percent":if total == 0 {None} else {Some(hit as f64*100.0/total as f64)}})
}

fn expected_members(sheet: &Value, table: &Value) -> BTreeSet<String> {
    let mut result: BTreeSet<_> = array(&table["records"])
        .iter()
        .flat_map(|r| array(&r["fields"]))
        .map(|f| string(&f["anchor"]).to_owned())
        .collect();
    result.insert(
        string(&table["range"])
            .split(':')
            .next()
            .unwrap()
            .to_owned(),
    );
    for region in array(&table["header_regions"])
        .iter()
        .chain(array(&table["repeated_headers"]))
    {
        let text = string(region);
        let (a, b) = text.split_once(':').unwrap_or((text, text));
        let a = excel::coordinate(a).unwrap();
        let b = excel::coordinate(b).unwrap();
        for row in a.1..=b.1 {
            for column in a.0..=b.0 {
                let address = format!("{}{row}", excel::column_name(column).unwrap());
                let covered = array(&sheet["merges"]).iter().any(|m| {
                    inside(&address, string(m))
                        && string(m).split(':').next() != Some(address.as_str())
                });
                if !covered {
                    result.insert(address);
                }
            }
        }
    }
    result
}

fn score(gold: &Value, extraction: &Value, structure: &Value) -> Value {
    let mut details = vec![];
    let (mut values, mut fields, mut headers, mut exact, mut tables, mut merges, mut merge_total) =
        (0, 0, 0, 0, 0, 0, 0);
    let mut predicted_count = 0;
    let mut body_exact = 0;
    for sheet in array(&gold["sheets"]) {
        let actual = array(&extraction["sheets"])
            .iter()
            .find(|s| s["name"] == sheet["name"])
            .unwrap();
        let cells: BTreeMap<_, _> = array(&actual["cells"])
            .iter()
            .map(|c| (string(&c["address"]), c))
            .collect();
        for m in array(&sheet["merges"]) {
            merge_total += 1;
            if array(&actual["merges"]).contains(m) {
                merges += 1;
            }
        }
        let predictions: Vec<_> = array(&structure["elements"])
            .iter()
            .filter(|e| e["sheet"] == sheet["name"] && e["kind"] == "table")
            .collect();
        predicted_count += predictions.len();
        let all_anchors: BTreeSet<_> = array(&sheet["tables"])
            .iter()
            .flat_map(|t| array(&t["records"]))
            .flat_map(|r| array(&r["fields"]))
            .map(|f| string(&f["anchor"]))
            .collect();
        for table in array(&sheet["tables"]) {
            tables += 1;
            let fields_in_table: Vec<_> = array(&table["records"])
                .iter()
                .flat_map(|r| array(&r["fields"]))
                .collect();
            // Blank decorative cells are ignored; labeled blank data anchors are required.
            // Derive required title/header anchors from the gold layout, never from extraction.
            let expected = expected_members(sheet, table);
            let sets: Vec<BTreeSet<String>> = predictions
                .iter()
                .map(|e| {
                    array(&e["cells"])
                        .iter()
                        .filter(|c| {
                            let a = string(&c["address"]);
                            cells.get(a).is_some_and(|v| v["value"] != "")
                                || all_anchors.contains(a)
                        })
                        .map(|c| string(&c["address"]).to_owned())
                        .collect()
                })
                .collect();
            let matched = sets.iter().position(|p| p == &expected);
            if matched.is_some() {
                exact += 1;
            }
            // Supplementary diagnostic: a caption may legitimately be a separate text element.
            // The strict metric above remains unchanged.
            let title = string(&table["range"]).split(':').next().unwrap();
            let mut expected_body = expected.clone();
            expected_body.remove(title);
            let body_match = sets.iter().any(|p| {
                let mut body = p.clone();
                body.remove(title);
                body == expected_body
            });
            if body_match {
                body_exact += 1;
            }
            let mut value_hits = 0;
            let mut header_hits = 0;
            for field in &fields_in_table {
                fields += 1;
                let a = string(&field["anchor"]);
                if cells.get(a).is_some_and(|c| c["value"] == field["value"]) {
                    values += 1;
                    value_hits += 1;
                }
                let owner = predictions
                    .iter()
                    .find(|e| array(&e["cells"]).iter().any(|c| c["address"] == a));
                if let Some(owner) = owner {
                    let local: BTreeMap<_, _> = array(&owner["cells"])
                        .iter()
                        .map(|c| (string(&c["id"]), c))
                        .collect();
                    let cell = array(&owner["cells"])
                        .iter()
                        .find(|c| c["address"] == a)
                        .unwrap();
                    // A repeated leaf header is equivalent only in this table's header ranges.
                    let correct = array(&cell["headers"])
                        .iter()
                        .filter_map(|h| local.get(string(h)))
                        .any(|h| {
                            let ha = string(&h["address"]);
                            let same_column =
                                excel::coordinate(ha).unwrap().0 == excel::coordinate(a).unwrap().0;
                            let in_header = array(&table["header_regions"])
                                .iter()
                                .chain(array(&table["repeated_headers"]))
                                .any(|r| inside(ha, string(r)));
                            same_column
                                && in_header
                                && cells.get(ha).is_some_and(|v| v["value"] == field["header"])
                        });
                    if correct {
                        headers += 1;
                        header_hits += 1;
                    }
                }
            }
            let closest = sets.iter().enumerate().max_by_key(|(_,p)|p.intersection(&expected).count()).map(|(i,p)|json!({
                "element":predictions[i]["id"],"missing":expected.difference(p).collect::<Vec<_>>(),"extra":p.difference(&expected).collect::<Vec<_>>() }));
            details.push(json!({"sheet":sheet["name"],"table":table["id"],"range":table["range"],"features":table["features"],
                "exact_membership":matched.is_some(),"body_membership":body_match,"values":metric(value_hits,fields_in_table.len()),"leaf_headers":metric(header_hits,fields_in_table.len()),"closest":closest}));
        }
    }
    json!({"file":gold["file"],"values":metric(values,fields),"merges":metric(merges,merge_total),"leaf_headers":metric(headers,fields),
        "table_recall":metric(exact,tables),"table_precision":metric(exact,predicted_count),
        "body_recall":metric(body_exact,tables),"body_precision":metric(body_exact,predicted_count),"tables":details})
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        (2..=4).contains(&args.len()),
        "usage: measure_excel_corpus <corpus> <new-run-root> [interpretations-directory] [report-path]"
    );
    let corpus = fs::canonicalize(PathBuf::from(&args[0]))?;
    let root = PathBuf::from(&args[1]);
    let gold: Value = serde_json::from_slice(&fs::read(corpus.join("expected.json"))?)?;
    if args.len() == 2 {
        ensure!(!root.exists(), "use a new run directory");
        fs::create_dir_all(&root)?;
        let root = fs::canonicalize(&root)?;
        let store = Store::init(&root, "sources")?;
        fs::create_dir_all(root.join("sources"))?;
        fs::create_dir_all(root.join("baseline"))?;
        fs::create_dir_all(root.join("extractions"))?;
        for (i, book) in array(&gold["books"]).iter().enumerate() {
            let filename = string(&book["file"]);
            let source = root.join("sources").join(filename);
            fs::copy(corpus.join(filename), &source)?;
            let id = format!("book-{}", i + 1);
            let imported = store.import(&source)?;
            // The stored extraction and the document.yml that names it and
            // its original, kept as the import keeps them in a project.
            let proposal = PathBuf::from(imported["proposal"].as_str().context("proposal path")?);
            let kept = root.join("kept/.arp/documents").join(&id);
            fs::create_dir_all(&kept)?;
            fs::copy(proposal.join("document.yml"), kept.join("document.yml"))?;
            let stored = arp4_cli::extraction::file_of(&proposal)?;
            let store = root.join("kept/.arp").join(arp4_cli::extraction::STORE);
            fs::create_dir_all(&store)?;
            fs::copy(
                &stored,
                store.join(stored.file_name().context("extraction name")?),
            )?;
            let extraction = arp4_cli::extraction::read(&kept)?;
            let structure = document_structure::initialize(&root, &extraction)?.to_value();
            data::write(
                &root.join("baseline").join(format!("{id}.json")),
                &structure,
            )?;
        }
    }
    let root = fs::canonicalize(root)?;
    let interpretations = if args.len() > 2 {
        PathBuf::from(&args[2])
    } else {
        root.join("baseline")
    };
    let mut results = vec![];
    let mut checks = vec![];
    for (i, book) in array(&gold["books"]).iter().enumerate() {
        let id = format!("book-{}", i + 1);
        let extraction = arp4_cli::extraction::read(&root.join("kept/.arp/documents").join(&id))?;
        let structure = data::read(&interpretations.join(format!("{id}.json")), None)?;
        checks.push(document_structure::validate(
            &root,
            &extraction,
            &structure,
        )?);
        let extraction = extraction.to_value();
        let mut result = score(book, &extraction, &structure);
        result["source_sha256"] = extraction["source"]["sha256"].clone();
        result["structure_hash"] = json!(document_structure::json_content_hash(&structure));
        results.push(result);
    }
    let mut summary = json!({});
    for key in [
        "values",
        "merges",
        "leaf_headers",
        "table_recall",
        "table_precision",
        "body_recall",
        "body_precision",
    ] {
        let correct = results
            .iter()
            .map(|r| r[key]["correct"].as_u64().unwrap() as usize)
            .sum();
        let total = results
            .iter()
            .map(|r| r[key]["total"].as_u64().unwrap() as usize)
            .sum();
        summary[key] = metric(correct, total);
    }
    let mut features = json!({});
    let feature_names: BTreeSet<_> = results
        .iter()
        .flat_map(|b| array(&b["tables"]))
        .filter_map(|t| t["features"].as_object())
        .flat_map(|f| f.keys().cloned())
        .collect();
    for feature in feature_names {
        let selected: Vec<_> = results
            .iter()
            .flat_map(|b| array(&b["tables"]))
            .filter(|t| t["features"][&feature] == true)
            .collect();
        features[&feature] = json!({
            "strict":metric(selected.iter().filter(|t|t["exact_membership"]==true).count(),selected.len()),
            "body":metric(selected.iter().filter(|t|t["body_membership"]==true).count(),selected.len())});
    }
    let report = json!({"package_version":env!("CARGO_PKG_VERSION"),"oracle_sha256":data::hash(&fs::read(corpus.join("expected.json"))?),"interpretations":interpretations,"summary":summary,"feature_table_recall":features,"books":results,"validation":checks,
        "limitations":["Synthetic corpus; this report scores one interpretation. Partition and repetition protocol are recorded separately.","Exact table membership includes title and header cells; ignores unlabelled empty decoration.","Body metrics were introduced after the first 2026-09-23 corpus evaluation; they allow separately classified titles while retaining strict metrics.","Leaf header recall requires a local header anchor in the same physical column; it does not measure full hierarchy or false-positive links.","Cross-sheet continuation, logical row order, note semantics, rendered number formats and print metadata are not scored."]});
    let name = if fs::canonicalize(&interpretations)? == fs::canonicalize(root.join("baseline"))? {
        "baseline-report.json"
    } else {
        "agent-report.json"
    };
    let report_path = if args.len() == 4 {
        PathBuf::from(&args[3])
    } else {
        root.join(name)
    };
    data::write(&report_path, &report)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"report":report_path,"summary":summary}))?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Value, Value, Value) {
        let gold = json!({"file":"example.xlsx","sheets":[{"name":"S","merges":[],"tables":[
            {"id":"t","range":"A1:A3","header_regions":["A2:A2"],"repeated_headers":[],"records":[{"fields":[{"anchor":"A3","value":"v","header":"H"}]}]}
        ]}]});
        let extraction = json!({"sheets":[{"name":"S","merges":[],"cells":[{"address":"A1","value":"Title"},{"address":"A2","value":"H"},{"address":"A3","value":"v"},{"address":"A5","value":"outside"}]}]});
        let structure = json!({"elements":[{"id":"t","sheet":"S","kind":"table","cells":[
            {"id":"title","address":"A1","headers":[]},{"id":"h","address":"A2","headers":[]},{"id":"v","address":"A3","headers":["h"]}
        ]}]});
        (gold, extraction, structure)
    }

    #[test]
    fn scores_exact_match_without_using_element_names() {
        let (g, e, mut s) = fixture();
        s["elements"][0]["id"] = json!("unrelated-name");
        let r = score(&g, &e, &s);
        assert_eq!(r["table_recall"]["correct"], 1);
        assert_eq!(r["table_precision"]["correct"], 1);
        assert_eq!(r["leaf_headers"]["correct"], 1);
    }

    #[test]
    fn rejects_undersegmentation_and_wrong_header_but_preserves_value_score() {
        let (g, e, mut s) = fixture();
        s["elements"][0]["cells"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"other","address":"A5","headers":[]}));
        s["elements"][0]["cells"][2]["headers"] = json!(["other"]);
        let r = score(&g, &e, &s);
        assert_eq!(r["table_recall"]["correct"], 0);
        assert_eq!(r["leaf_headers"]["correct"], 0);
        assert_eq!(r["values"]["correct"], 1);
    }

    #[test]
    fn no_table_predictions_has_undefined_precision_and_zero_recall() {
        let (g, e, mut s) = fixture();
        s["elements"][0]["kind"] = json!("text");
        let r = score(&g, &e, &s);
        assert_eq!(r["table_recall"]["percent"], 0.0);
        assert!(r["table_precision"]["percent"].is_null());
    }

    #[test]
    fn missing_empty_data_anchor_is_not_counted_as_preserved() {
        let (mut g, mut e, s) = fixture();
        g["sheets"][0]["tables"][0]["records"][0]["fields"][0]["value"] = json!("");
        e["sheets"][0]["cells"].as_array_mut().unwrap().remove(2);
        assert_eq!(score(&g, &e, &s)["values"]["correct"], 0);
    }

    #[test]
    fn missing_title_cannot_shrink_the_gold_table() {
        let (g, mut e, mut s) = fixture();
        e["sheets"][0]["cells"].as_array_mut().unwrap().remove(0);
        s["elements"][0]["cells"].as_array_mut().unwrap().remove(0);
        assert_eq!(score(&g, &e, &s)["table_recall"]["correct"], 0);
    }

    #[test]
    fn separate_title_only_passes_the_supplementary_body_metric() {
        let (g, e, mut s) = fixture();
        s["elements"][0]["cells"].as_array_mut().unwrap().remove(0);
        let r = score(&g, &e, &s);
        assert_eq!(r["table_recall"]["correct"], 0);
        assert_eq!(r["body_recall"]["correct"], 1);
        s["elements"][0]["cells"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"other","address":"A5","headers":[]}));
        assert_eq!(score(&g, &e, &s)["body_recall"]["correct"], 0);
    }
}
