use arp4_cli::{data::Stage, documents::Store};
use std::path::Path;

/// Exports the document `id` to a candidate in .arp/cache/export, which apply
/// writes to the original while the returned stage holds it.
pub fn prepare(root: &Path, id: &str) -> Stage {
    let store = Store::open(root).unwrap();
    let stage = Stage::new_in(&root.join(".arp/cache/export"), &root.join(".arp")).unwrap();
    let candidate = stage.path().join(Path::new(id).file_name().unwrap());
    store.export(id, Some(&candidate), false).unwrap();
    stage
}

/// Exports and applies the document `id`, with a synthetic fixture
/// attestation for protocol tests, not a visual review.
#[allow(dead_code)]
pub fn apply(store: &Store, id: &str) -> anyhow::Result<serde_json::Value> {
    let _candidate = prepare(&store.root, id);
    store.apply(
        id,
        "fixture",
        "Synthetic protocol test; no visual review performed",
        true,
        false,
    )
}
