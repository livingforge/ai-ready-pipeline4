//! Write selected adversarial Excel sheets as one workbook for visual review.
#[allow(dead_code)]
#[path = "../tests/support/hard_cases.rs"]
mod hard_cases;

use anyhow::{Context, Result, ensure};
use std::{collections::BTreeSet, fs, path::PathBuf};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        args.len() >= 2,
        "usage: export_excel_hard_cases <output.xlsx> <case-id>..."
    );
    let output = PathBuf::from(&args[0]);
    let requested: BTreeSet<_> = args[1..]
        .iter()
        .map(|id| id.to_string_lossy().into_owned())
        .collect();
    ensure!(requested.len() == args.len() - 1, "duplicate case ID");
    let sheets: Vec<_> = hard_cases::cases()
        .into_iter()
        .filter(|case| requested.contains(case.id))
        .map(|case| (case.id.to_owned(), case.sheet))
        .collect();
    ensure!(sheets.len() == requested.len(), "unknown case ID");
    if let Some(parent) = output.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent).context("create output directory")?;
    }
    fs::write(&output, hard_cases::workbook(sheets))?;
    println!("{}", output.display());
    Ok(())
}
