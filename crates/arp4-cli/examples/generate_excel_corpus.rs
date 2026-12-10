//! Generate synthetic Japanese design documents without Excel or Python.
#[path = "../tests/support/excel_corpus/mod.rs"]
mod excel_corpus;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    let edges = first.as_deref() == Some(std::ffi::OsStr::new("--edge"));
    let mixed = first.as_deref() == Some(std::ffi::OsStr::new("--mixed"));
    let output = (if edges || mixed { args.next() } else { first })
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(if mixed {
                "test_data/excel-mixed-corpus"
            } else if edges {
                "test_data/excel-edge-corpus"
            } else {
                "test_data/excel-design-corpus"
            })
        });
    let report = if mixed {
        excel_corpus::generate_mixed(&output)?
    } else if edges {
        excel_corpus::generate_edges(&output)?
    } else {
        excel_corpus::generate(&output)?
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
