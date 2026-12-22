//! Export native import and rule-based structure hypotheses without an LLM.
use anyhow::{Context, Result, ensure};
use arp4_cli::{data, document_structure, documents::Store, extraction};
use std::{fs, path::PathBuf};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        args.len() == 2,
        "usage: export_excel_native <xlsx> <new-output-directory>"
    );
    let source = fs::canonicalize(PathBuf::from(&args[0]))?;
    let root = PathBuf::from(&args[1]);
    ensure!(!root.exists(), "use a new output directory");
    fs::create_dir_all(root.join("sources"))?;
    let root = dunce::canonicalize(root)?;
    let destination = root
        .join("sources")
        .join(source.file_name().context("filename")?);
    fs::copy(source, &destination)?;
    let store = Store::init(&root, "sources")?;
    let imported = store.import(&destination)?;
    let extraction = extraction::read(&PathBuf::from(
        imported["proposal"].as_str().context("proposal")?,
    ))?;
    let structure = document_structure::initialize(&root, &extraction)?.to_value();
    let proposal = PathBuf::from(imported["proposal"].as_str().context("proposal")?);
    fs::create_dir_all(root.join("assets"))?;
    for asset in extraction["assets"].as_array().context("assets")? {
        let name = asset["path"].as_str().context("asset path")?;
        // As the picture: a metafile is kept compressed.
        fs::write(
            root.join("assets").join(name),
            arp4_cli::asset_files::read_stored(&arp4_cli::asset_files::file(
                &proposal.join("assets"),
                name,
            ))?,
        )?;
    }
    data::write(&root.join("extraction.json"), &extraction.to_value())?;
    data::write(&root.join("structure.json"), &structure)?;
    data::write(
        &root.join("validation.json"),
        &document_structure::validate(&root, &extraction, &structure)?,
    )?;
    println!("{}", root.display());
    Ok(())
}
