//! Measure paging of a fixed JSON snapshot without running an agent or workflow.
use agent_format::AgentFormat;
use anyhow::{Context, Result, ensure};
use arp4_cli::{agent_format, data, suggested};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[path = "../src/workflow/paging.rs"]
mod paging;

fn leaves(value: &Value, path: &str, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (key, value) in fields {
                leaves(
                    value,
                    &format!("{path}/{}", key.replace('~', "~0").replace('/', "~1")),
                    out,
                );
            }
        }
        Value::Array(rows) if !rows.is_empty() => {
            for (index, value) in rows.iter().enumerate() {
                leaves(value, &format!("{path}/{index}"), out);
            }
        }
        _ => {
            assert!(out.insert(path.into(), value.clone()).is_none());
        }
    }
}

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .context("usage: measure_read_pages SNAPSHOT.json")?;
    let raw = std::fs::read(path)?;
    let snapshot = json!({"snapshot":serde_json::from_slice::<Value>(&raw)?});
    let mut expected = BTreeMap::new();
    leaves(&snapshot, "", &mut expected);
    let mut measurements = Vec::new();
    for (format, max_bytes) in
        [AgentFormat::Toon, AgentFormat::Json]
            .into_iter()
            .flat_map(|format| {
                [12000, 24000, 36000, paging::READ_PAGE_BYTES].map(|budget| (format, budget))
            })
    {
        let (mut offset, mut pages, mut wire_bytes) = (0, 0, 0);
        let mut revision = None;
        let mut restored = BTreeMap::new();
        let mut strings: BTreeMap<String, String> = BTreeMap::new();
        loop {
            let options = paging::ReadOptions {
                format,
                pointer: "",
                offset,
                limit: 10000,
                max_bytes,
                revision: revision.as_deref(),
            };
            let layout = paging::layout(&snapshot, &["snapshot"], &options)?;
            let mut result = paging::select(
                "snapshot",
                &layout.view,
                |range| Ok(layout.fragments[range].to_vec()),
                &options,
            )?;
            result["ok"] = json!(true);
            let size = format.encode(&result)?.len() + 1;
            ensure!(size <= max_bytes, "response exceeds byte budget");
            pages += 1;
            wire_bytes += size;
            for entry in result["entries"].as_array().context("entries")? {
                let pointer = entry["pointer"].as_str().context("pointer")?;
                if let Some(start) = entry["string_offset"].as_u64() {
                    let text = strings.entry(pointer.into()).or_default();
                    ensure!(
                        text.len() == start as usize,
                        "missing or overlapping string fragment"
                    );
                    text.push_str(entry["value"].as_str().context("text")?);
                } else if let Some(start) = entry["array_offset"].as_u64() {
                    for (i, value) in entry["value"]
                        .as_array()
                        .context("array")?
                        .iter()
                        .enumerate()
                    {
                        leaves(
                            value,
                            &format!("{pointer}/{}", start as usize + i),
                            &mut restored,
                        );
                    }
                } else {
                    leaves(&entry["value"], pointer, &mut restored);
                }
            }
            revision = Some(
                result["page"]["revision"]
                    .as_str()
                    .context("revision")?
                    .to_owned(),
            );
            match result["page"]["next_offset"].as_u64() {
                Some(next) => {
                    ensure!(next as usize > offset, "no progress");
                    offset = next as usize;
                }
                None => {
                    ensure!(result["page"]["complete"] == true, "incomplete");
                    break;
                }
            }
        }
        for (path, text) in strings {
            ensure!(
                restored.insert(path, json!(text)).is_none(),
                "duplicate string"
            );
        }
        ensure!(
            restored == expected,
            "snapshot content changed during paging"
        );
        measurements.push(
            json!({"format":format,"max_bytes":max_bytes,"pages":pages,"wire_bytes":wire_bytes,"lossless":true}),
        );
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "snapshot_sha256":data::hash(&raw),"snapshot_bytes":raw.len(),
            "scope":"CLI TOON/JSON paging only; no model, token pricing or host truncation measurement",
            "measurements":measurements
        }))?
    );
    Ok(())
}
