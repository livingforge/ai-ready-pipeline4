//! Diagnostic decomposition of the warm integrity I/O path on a frozen index.
//! Run while no writer is active. This is not an alternative search command.
use anyhow::{Context, Result};
use arp4_cli::{data, documents::Store};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

fn measured<T>(time: &mut Duration, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = f();
    *time += start.elapsed();
    result
}

fn main() -> Result<()> {
    let root = std::env::args()
        .nth(1)
        .context("expected frozen project root")?;
    let store = Store::open(Path::new(&root))?;
    let db = rusqlite::Connection::open_with_flags(
        store.arp.join("cache/search/index.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut query = db.prepare("SELECT id,refs FROM documents ORDER BY id")?;
    let references = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut runs = vec![];
    for _ in 0..3 {
        let started = Instant::now();
        let mut enumeration = Duration::ZERO;
        let mut paths = Duration::ZERO;
        let mut reads = Duration::ZERO;
        let mut hashes = Duration::ZERO;
        let mut bytes = 0u64;
        let mut files = 0usize;
        let ids = measured(&mut enumeration, || store.ids("documents", None))?;
        let base = data::under(&store.arp, "documents")?;
        for (id, refs) in &references {
            let refs: Value = serde_json::from_str(refs)?;
            let dir = measured(&mut paths, || data::under(&base, id))?;
            let mut inputs: Vec<_> = measured(&mut enumeration, || data::files(&dir))?
                .into_values()
                .collect();
            if let Some(source) = measured(&mut paths, || {
                store.original(data::string(&refs["source"])?)
            })? {
                inputs.push(source);
            }
            for image in data::array(&refs["images"])? {
                inputs.push(measured(&mut paths, || {
                    data::under(&store.root, data::string(image)?)
                })?);
            }
            for path in inputs {
                let raw = measured(&mut reads, || Ok(fs::read(path)?))?;
                bytes += raw.len() as u64;
                files += 1;
                std::hint::black_box(measured(&mut hashes, || Ok(data::hash(&raw)))?);
            }
        }
        let total = started.elapsed();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        runs.push(json!({"documents":ids.len(),"files":files,"bytes":bytes,
            "enumeration_ms":ms(enumeration),"path_validation_ms":ms(paths),
            "read_ms":ms(reads),"hash_ms":ms(hashes),
            "other_ms":ms(total.saturating_sub(enumeration+paths+reads+hashes)),"total_ms":ms(total)}));
    }
    println!(
        "{}",
        json!({"runs":runs,"note":"Sequential warm I/O diagnostic; excludes SQL, document inspection, descriptor/revision hashes and CLI response. Enumeration includes link checks; read includes open/close. OS cache not evicted."})
    );
    Ok(())
}
