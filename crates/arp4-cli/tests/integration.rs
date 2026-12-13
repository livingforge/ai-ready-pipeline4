//! Integration tests, built as one binary: one link and one process start
//! instead of one per file, and the tests of all files run in parallel.
//! Each file in this folder is a module here.

mod agent_edits;
mod agent_read_format;
mod binary_originals;
mod contracts;
mod delimited;
mod diagram_bodies;
mod document_batches;
mod document_lifecycle_scenarios;
mod document_paths;
mod document_relocation;
mod document_roundtrip;
mod document_search;
mod document_structure;
mod document_transform;
mod document_views;
mod element_body;
mod encrypted_originals;
mod excel;
mod excel_corpus;
mod excel_hard_cases;
mod font_edits;
mod hostile_originals;
mod html_documents;
mod identity_yaml;
mod installation;
mod markdown;
mod native_text;
mod office_images;
mod operation_log;
mod picture_structure;
mod registry;
mod script_edits;
mod semantic;
mod sheet_edits;
mod slide_drawings;
mod slide_fonts;
mod slide_order;
mod slide_shapes;
mod source_impact;
mod specifications;
mod structure_carry;
mod structure_realign;
mod support;
mod text_encodings;
mod text_formats;
mod value_edits;
mod word_fonts;
mod workflow;
mod workflow_scenarios;
mod workspace;

#[test]
fn every_test_file_is_a_module() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let modules = include_str!("integration.rs");
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let Some(name) = path
            .extension()
            .filter(|ext| *ext == "rs")
            .and(path.file_stem())
            .and_then(|stem| stem.to_str())
        else {
            continue;
        };
        assert!(
            name == "integration" || modules.contains(&format!("\nmod {name};")),
            "tests/{name}.rs is not run; add `mod {name};` to tests/integration.rs"
        );
    }
}
