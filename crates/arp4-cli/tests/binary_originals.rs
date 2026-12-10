//! Import leaves binary Office originals (.xls, .doc, .ppt and their kin)
//! alone. `documents convert`, or import where the project lets it, has
//! desktop Office save them as Open XML in their place.
use anyhow::bail;
use arp4_cli::{documents::Store, office_conversion::Converted};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// A binary Office fixture (see support/binary/make_binary.ps1).
fn binary(name: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/binary")
            .join(name),
    )
    .unwrap()
}

fn plain(name: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures")
            .join(name),
    )
    .unwrap()
}

fn project() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    (temp, store)
}

fn original(store: &Store, name: &str) -> PathBuf {
    store.root.join("docs").join(name)
}

/// Office saving a workbook without macros.
fn office_saves_a_workbook(original: &Path, stage: &Path) -> anyhow::Result<Converted> {
    assert!(stage.is_dir() && stage.parent().unwrap().ends_with(".arp/work"));
    assert_eq!(fs::read(original)?, binary("order.xls"));
    Ok(Converted {
        bytes: plain("order.xlsx"),
        format: "xlsx".into(),
        macros: false,
    })
}

/// Office saving a workbook that holds macros as the macro-enabled format.
fn office_saves_a_macro_workbook(_: &Path, _: &Path) -> anyhow::Result<Converted> {
    Ok(Converted {
        bytes: plain("order.xlsx"),
        format: "xlsm".into(),
        macros: true,
    })
}

fn office_refuses(_: &Path, _: &Path) -> anyhow::Result<Converted> {
    bail!("Excel could not convert the file: the file is corrupt")
}

fn office_saves_no_package(_: &Path, _: &Path) -> anyhow::Result<Converted> {
    Ok(Converted {
        bytes: binary("order.xls"),
        format: "xlsx".into(),
        macros: false,
    })
}

#[test]
fn import_leaves_binary_originals_alone() {
    let (_temp, store) = project();
    let path = original(&store, "order.xls");
    fs::write(&path, binary("order.xls")).unwrap();
    let error = store
        .import(Path::new("order.xls"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("binary_originals"), "{error}");
    assert!(error.contains("documents convert"), "{error}");
    let folder = store
        .import_folder(Path::new("docs"), false, &Default::default())
        .unwrap();
    assert_eq!(folder["skipped"][0]["document_id"], "order.xls");
    assert_eq!(folder["converted"], json!([]));
    assert_eq!(fs::read(&path).unwrap(), binary("order.xls"));
    assert!(store.ids("changes", None).unwrap().is_empty());
}

#[test]
fn convert_saves_an_approved_original_as_open_xml_in_its_place() {
    let (_temp, store) = project();
    fs::create_dir_all(original(&store, "orders")).unwrap();
    let path = original(&store, "orders/order.xls");
    fs::write(&path, binary("order.xls")).unwrap();
    let result = store
        .convert_with(Path::new("orders/order.xls"), office_saves_a_workbook, None)
        .unwrap();
    assert_eq!(
        result,
        json!({"converted":[{"document_id":"orders/order.xlsx","from":"orders/order.xls","format":"xlsx","macros":false}],
            "failed":[]})
    );
    // The binary file is not kept.
    assert!(!path.exists());
    assert_eq!(
        fs::read(original(&store, "orders/order.xlsx")).unwrap(),
        plain("order.xlsx")
    );
    assert!(!store.arp.join("work").exists());
    let imported = store.import(Path::new("orders/order.xlsx")).unwrap();
    assert_eq!(imported["document_id"], "orders/order.xlsx");
    let error = store
        .convert_with(
            Path::new("orders/order.xlsx"),
            office_saves_a_workbook,
            None,
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("is neither a binary Office file"), "{error}");
}

#[test]
fn an_original_with_macros_becomes_the_macro_enabled_format() {
    let (_temp, store) = project();
    let path = original(&store, "tool.XLS");
    fs::write(&path, binary("macro-sheet.xls")).unwrap();
    let result = store
        .convert_with(Path::new("tool.XLS"), office_saves_a_macro_workbook, None)
        .unwrap();
    assert_eq!(
        result["converted"],
        json!([{"document_id":"tool.xlsm","from":"tool.XLS","format":"xlsm","macros":true}])
    );
    assert!(!path.exists());
    assert!(original(&store, "tool.xlsm").is_file());
}

#[test]
fn convert_of_a_folder_keeps_what_it_cannot_convert() {
    let (_temp, store) = project();
    fs::create_dir_all(original(&store, "orders")).unwrap();
    for name in ["orders/a.xls", "orders/taken.xls"] {
        fs::write(original(&store, name), binary("order.xls")).unwrap();
    }
    fs::write(original(&store, "orders/taken.xlsx"), b"kept").unwrap();
    fs::write(original(&store, "orders/plain.docx"), plain("order.docx")).unwrap();
    let result = store
        .convert_with(Path::new("orders"), office_saves_a_workbook, None)
        .unwrap();
    assert_eq!(result["converted"][0]["document_id"], "orders/a.xlsx");
    assert_eq!(result["converted"].as_array().unwrap().len(), 1);
    assert_eq!(result["failed"][0]["document_id"], "orders/taken.xls");
    let reason = result["failed"][0]["reason"].as_str().unwrap();
    assert!(
        reason.contains("orders/taken.xlsx already exists"),
        "{reason}"
    );
    assert_eq!(
        fs::read(original(&store, "orders/taken.xls")).unwrap(),
        binary("order.xls")
    );
    assert_eq!(
        fs::read(original(&store, "orders/taken.xlsx")).unwrap(),
        b"kept"
    );
    assert_eq!(
        fs::read(original(&store, "orders/plain.docx")).unwrap(),
        plain("order.docx")
    );
    assert!(!store.arp.join("work").exists());
}

#[test]
fn conversion_failures_leave_the_original_as_it_was() {
    let (_temp, store) = project();
    let path = original(&store, "order.xls");
    fs::write(&path, binary("order.xls")).unwrap();
    for (converter, expected) in [
        (
            office_refuses as arp4_cli::documents::Converter,
            "the file is corrupt",
        ),
        (office_saves_no_package, "not an Open XML package"),
    ] {
        let error = format!(
            "{:#}",
            store
                .convert_with(Path::new("order.xls"), converter, None)
                .unwrap_err()
        );
        assert!(error.contains(expected), "{expected}: {error}");
        assert_eq!(fs::read(&path).unwrap(), binary("order.xls"));
        assert!(!original(&store, "order.xlsx").exists());
        assert!(!store.arp.join("work").exists());
    }
}

#[test]
fn a_converted_original_does_not_take_an_excluded_name() {
    let (temp, store) = project();
    crate::support::configure(temp.path(), "exclude", json!(["\\.xlsx$"]));
    let path = original(&store, "order.xls");
    fs::write(&path, binary("order.xls")).unwrap();
    let error = format!(
        "{:#}",
        store
            .convert_with(Path::new("order.xls"), office_saves_a_workbook, None)
            .unwrap_err()
    );
    assert!(error.contains("order.xlsx"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), binary("order.xls"));
    assert!(!original(&store, "order.xlsx").exists());
}

fn cli(root: &Path, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{args:?}: stdout={}, stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(output.status.success(), success, "{args:?}: {result}");
    result
}

fn message(result: &Value) -> &str {
    result["error"]["message"].as_str().unwrap()
}

#[test]
fn cli_refuses_binary_originals_until_their_conversion_is_approved() {
    let (temp, store) = project();
    let path = original(&store, "order.xls");
    fs::write(&path, binary("order.xls")).unwrap();
    let config = fs::read_to_string(temp.path().join(".arp/config.yml")).unwrap();
    assert!(config.contains("binary_originals: skip"), "{config}");
    let refused = cli(&store.root, &["import", "order.xls"], false);
    assert!(
        message(&refused).contains("documents convert --approved-by"),
        "{refused}"
    );
    let folder = cli(&store.root, &["import", "docs"], true);
    assert_eq!(folder["skipped"][0]["document_id"], "order.xls");
    let unnamed = cli(
        &store.root,
        &["convert", "order.xls", "--approved-by", " "],
        false,
    );
    assert!(message(&unnamed).contains("--approved-by"), "{unnamed}");
    let other = original(&store, "order.docx");
    fs::write(&other, plain("order.docx")).unwrap();
    let not_binary = cli(
        &store.root,
        &["convert", "order.docx", "--approved-by", "Sato"],
        false,
    );
    assert!(
        message(&not_binary).contains("is neither a binary Office file"),
        "{not_binary}"
    );
    assert_eq!(fs::read(&path).unwrap(), binary("order.xls"));
}

/// Converts the binary fixtures with desktop Office: a workbook, a document
/// and a presentation become .xlsx, .docx and .pptx, a workbook holding a
/// macro sheet .xlsm, each in place of its binary file, and import reads
/// them. Then import converts where the project lets it.
#[test]
#[ignore = "requires Windows with desktop Excel, Word and PowerPoint"]
fn native_office_converts_binary_originals_in_their_place() {
    let (temp, store) = project();
    for name in ["order.xls", "macro-sheet.xls", "order.doc", "order.ppt"] {
        fs::write(original(&store, name), binary(name)).unwrap();
    }
    let converted = cli(
        &store.root,
        &["convert", "docs", "--approved-by", "Sato"],
        true,
    );
    assert_eq!(converted["state"], "converted");
    assert_eq!(converted["approved_by"], "Sato");
    assert_eq!(
        converted["converted"],
        json!([
            {"document_id":"macro-sheet.xlsm","from":"macro-sheet.xls","format":"xlsm","macros":true},
            {"document_id":"order.docx","from":"order.doc","format":"docx","macros":false},
            {"document_id":"order.pptx","from":"order.ppt","format":"pptx","macros":false},
            {"document_id":"order.xlsx","from":"order.xls","format":"xlsx","macros":false},
        ])
    );
    for name in ["order.xls", "macro-sheet.xls", "order.doc", "order.ppt"] {
        assert!(!original(&store, name).exists(), "{name}");
    }
    let imported = store
        .import_folder(Path::new("docs"), false, &Default::default())
        .unwrap();
    assert_eq!(
        imported["imported"],
        json!(["macro-sheet.xlsm", "order.docx", "order.pptx", "order.xlsx"])
    );
    assert_eq!(imported["failed"], json!([]));

    crate::support::configure(temp.path(), "binary_originals", json!("convert"));
    fs::create_dir_all(original(&store, "later")).unwrap();
    fs::write(original(&store, "later/a.xls"), binary("order.xls")).unwrap();
    fs::write(original(&store, "later/b.doc"), binary("order.doc")).unwrap();
    let one = store.import(Path::new("later/a.xls")).unwrap();
    assert_eq!(one["document_id"], "later/a.xlsx");
    assert_eq!(
        one["converted"],
        json!({"document_id":"later/a.xlsx","from":"later/a.xls","format":"xlsx","macros":false})
    );
    let folder = store
        .import_folder(Path::new("later"), false, &Default::default())
        .unwrap();
    assert_eq!(folder["converted"][0]["document_id"], "later/b.docx");
    assert_eq!(folder["imported"], json!(["later/b.docx"]));
    assert_eq!(folder["skipped"], json!([]));
    assert!(!original(&store, "later/b.doc").exists());
    assert!(!store.arp.join("work").exists());
}
