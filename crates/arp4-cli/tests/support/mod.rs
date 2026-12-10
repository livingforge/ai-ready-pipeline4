//! Helpers shared by the test modules.
pub mod document_fixture;
pub mod excel_corpus;
pub mod export_confirmation;
pub mod hard_cases;
pub mod office_encryption;
pub mod slide_deck;
pub mod vba_project;

use arp4_cli::extraction::Extraction;
use serde_json::Value;
use std::path::Path;

/// Sets the setting `name` of the configuration of the project at `root`.
pub fn configure(root: &Path, name: &str, value: Value) {
    let path = root.join(".arp/config.yml");
    let mut config = arp4_cli::data::read(&path, None).unwrap();
    config[name] = value;
    arp4_cli::data::write(&path, &config).unwrap();
}

/// The extraction a test holds as JSON, as the library reads it.
pub fn typed(extraction: &Value) -> Extraction {
    Extraction::from_value(extraction.clone()).unwrap()
}
