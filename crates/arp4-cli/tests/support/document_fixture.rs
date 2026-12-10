//! Grid-oriented fixture builder for writer regression tests. Only tests use
//! this projection; persisted fixtures always use the element contract.
//! Reading-order and topology tests read the actual body with arp4_cli::data.
#![allow(dead_code)]
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

pub fn read(path: &Path, schema: Option<&str>) -> Result<Value> {
    if schema == Some("extraction") {
        return Ok(arp4_cli::extraction::read(path)?.to_value());
    }
    let mut page = arp4_cli::data::read(path, schema)?;
    if page["schema_version"] != "10" || page.get("elements").is_none() {
        return Ok(page);
    }
    let dir = path.parent().unwrap().parent().unwrap();
    let layout = arp4_cli::documents::read_layout(&dir.join("layout.yml"))?;
    let sheet = &layout["sheets"][page["page_id"].as_str().unwrap()];
    let body = page.as_object_mut().unwrap().remove("elements").unwrap();
    let elements = arp4_cli::document_body::join_json(&body, &sheet["element_metadata"])?;
    // Not stored in the layout: every page shows the notes of the extraction.
    let extraction = arp4_cli::extraction::read(&dir.join("extraction.json"))?;
    let note = extraction["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["code"] == "R001")
        .map_or(json!(""), |f| f["message"].clone());
    page["blocks"] = json!({"extraction-notes":{"title":"未抽出・注意事項","text":note}});
    for (block, title) in sheet["block_titles"].as_object().unwrap() {
        page["blocks"][block] = json!({"title":title,"rows":{}});
    }
    let mut put = |id: &str, value: &Value| {
        let (block, row, column) = arp4_cli::documents::element_binding(sheet, id).unwrap();
        let block = block.as_str();
        if page["blocks"][block].is_null() {
            page["blocks"][block] = json!({"title":"図形の文字","rows":{}});
        }
        let rows = &mut page["blocks"][block]["rows"];
        rows[&row][&column] = value.clone();
    };
    for e in elements.as_array().unwrap() {
        match e["type"].as_str().unwrap() {
            "text" => put(e["id"].as_str().unwrap(), &e["text"]),
            "formula" => put(e["id"].as_str().unwrap(), &e["formula"]),
            "table" => {
                for r in e["rows"].as_array().unwrap() {
                    for c in r["cells"].as_array().unwrap() {
                        put(
                            c["id"].as_str().unwrap(),
                            c.get("formula").unwrap_or(&c["value"]),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    for block in page["blocks"].as_object_mut().unwrap().values_mut() {
        if let Some(map) = block.as_object_mut() {
            map.retain(|key, _| key == "rows" || key == "title" || key == "text");
        }
    }
    Ok(page)
}

/// The IDs of the text, formula and table cell elements, which write to the grid.
fn bound_ids(metadata: &Value) -> Vec<String> {
    let mut ids = vec![];
    for e in metadata.as_array().unwrap() {
        match e["type"].as_str().unwrap() {
            "text" | "formula" => ids.push(e["id"].as_str().unwrap().to_owned()),
            "table" => {
                for r in e["rows"].as_array().unwrap() {
                    for c in r["cells"].as_array().unwrap() {
                        ids.push(c["id"].as_str().unwrap().to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    ids
}

pub fn write(path: &Path, value: &Value) -> Result<()> {
    if value["schema_version"] != "10" || value.get("blocks").is_none() {
        return arp4_cli::data::write(path, value);
    }
    let lp = path.parent().unwrap().parent().unwrap().join("layout.yml");
    let mut layout = arp4_cli::documents::read_layout(&lp)?;
    let sheet = &mut layout["sheets"][value["page_id"].as_str().unwrap()];
    // Scalar-only fixture edits preserve the actual element grouping and order.
    let mut original = arp4_cli::data::read(path, None)?;
    original["elements"] =
        arp4_cli::document_body::join_json(&original["elements"], &sheet["element_metadata"])?;
    let mut targets = std::collections::BTreeMap::new();
    for (block, body) in value["blocks"].as_object().unwrap() {
        if let Some(rows) = body["rows"].as_object() {
            for (row, fields) in rows {
                for (column, v) in fields.as_object().unwrap() {
                    targets.insert((block.clone(), row.clone(), column.clone()), v.clone());
                }
            }
        }
    }
    let ids = bound_ids(&sheet["element_metadata"]);
    let mut edits = std::collections::BTreeMap::new();
    for id in &ids {
        if let Some(v) = targets.remove(&arp4_cli::documents::element_binding(sheet, id)?) {
            edits.insert(id.clone(), v);
        }
    }
    if targets.is_empty() && edits.len() == ids.len() {
        fn update(v: &mut Value, edits: &std::collections::BTreeMap<String, Value>) {
            if let Some(id) = v["id"].as_str()
                && let Some(value) = edits.get(id)
            {
                let key = if v.get("formula").is_some() {
                    "formula"
                } else if v.get("text").is_some() {
                    "text"
                } else {
                    "value"
                };
                v[key] = value.clone();
            }
            match v {
                Value::Array(a) => {
                    for v in a {
                        update(v, edits)
                    }
                }
                Value::Object(m) => {
                    for v in m.values_mut() {
                        if v.is_array() || v.is_object() {
                            update(v, edits)
                        }
                    }
                }
                _ => {}
            }
        }
        update(&mut original, &edits);
        original["elements"] = arp4_cli::document_body::split_json(original["elements"].clone())?.0;
        return arp4_cli::data::write(path, &original);
    }
    let mut elements: Vec<_> = original["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e.get("ref").is_some())
        .cloned()
        .collect();
    for (block, body) in value["blocks"].as_object().unwrap() {
        if let Some(rows) = body["rows"].as_object() {
            for (row, fields) in rows {
                for (column, v) in fields.as_object().unwrap() {
                    let id = arp4_cli::documents::element_id(sheet, block, row, column)?;
                    elements.push(if block == "formulas" {
                        json!({"id":id,"type":"formula","formula":v})
                    } else {
                        json!({"id":id,"type":"text","text":v})
                    });
                }
            }
        }
    }
    let (body, metadata) = arp4_cli::document_body::split_json(json!(elements))?;
    sheet["element_metadata"] = metadata;
    sheet["block_titles"] = Value::Object(
        value["blocks"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, b)| b["rows"].is_object())
            .map(|(id, b)| (id.clone(), b["title"].clone()))
            .collect(),
    );
    let mut page = value.clone();
    page.as_object_mut().unwrap().remove("blocks");
    page["elements"] = body;
    arp4_cli::documents::write_layout(&lp, layout)?;
    arp4_cli::data::write(path, &page)
}
