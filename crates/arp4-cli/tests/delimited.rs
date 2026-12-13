use arp4_cli::{document_source::Source, documents::Store, specifications};
use serde_json::json;
use std::{fs, path::Path};

#[test]
fn csv_and_tsv_keep_strings_empty_fields_quoted_newlines_and_byte_positions() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    for (ext, delimiter) in [("CSV", ','), ("tsv", '\t')] {
        let raw = format!(
            "\u{feff}id{delimiter}description{delimiter}empty\r\n001{delimiter}\"日本語{delimiter}😀\r\n\"\"quoted\"\"\"{delimiter}\r\n\r\n002{delimiter}=SUM(A1){delimiter}false"
        );
        let filename = format!("items.{ext}");
        let path = root.join("docs").join(&filename);
        fs::write(&path, &raw).unwrap();
        let imported = store.import(Path::new(&filename)).unwrap();
        let extraction = Path::new(imported["proposal"].as_str().unwrap()).join("extraction.json");
        let doc = arp4_cli::extraction::read(&extraction).unwrap().to_value();
        let cells = doc["sheets"][0]["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 9);
        assert_eq!(cells[3]["value"], "001");
        assert_eq!(
            cells[4]["value"],
            format!("日本語{delimiter}😀\r\n\"quoted\"")
        );
        assert_eq!(cells[5]["value"], "");
        assert_eq!(cells[7]["value"], "=SUM(A1)");
        assert_eq!(cells[8]["value"], "false");
        assert!(
            cells
                .iter()
                .all(|c| c["type"] == "string" && c["formula"].is_null())
        );
        let pos = &cells[4]["position"];
        assert_eq!(pos["record"], 2);
        assert_eq!(pos["column"], 2);
        assert_eq!(pos["line_start"], 2);
        assert_eq!(pos["line_end"], 3);
        assert_eq!(cells[6]["position"]["line_start"], 5);
        let span = &raw[pos["byte_start"].as_u64().unwrap() as usize
            ..pos["byte_end"].as_u64().unwrap() as usize];
        assert_eq!(span, format!("\"日本語{delimiter}😀\r\n\"\"quoted\"\"\""));
        let input = specifications::capture(&[extraction], None).unwrap();
        assert!(input.sources.iter().any(|s| s.text == "id")); // No guessed header or type.
        assert!(
            input
                .sources
                .iter()
                .any(|s| s.text == "001" && s.context.as_ref().unwrap().row == 2)
        );
        assert_eq!(fs::read(&path).unwrap(), raw.as_bytes());
    }
}

#[test]
fn malformed_quotes_and_inconsistent_columns_are_rejected_without_a_proposal() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let path = root.join("docs/invalid.csv");
    for raw in [
        "a,b\n1\n",
        "\"unterminated",
        "a\"b,c",
        "\"a\"x,b",
        "a,b\n1,2,3",
    ] {
        fs::write(&path, raw).unwrap();
        assert!(store.import(&path).is_err(), "{raw}");
        assert!(!root.join(".arp/changes/invalid.csv").exists());
    }
}

#[test]
fn headerless_single_empty_records_and_cr_terminators_are_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("source.csv");
    fs::write(&path, "\"\"\r001\r\n\r\n002\r").unwrap();
    let source = Source::open(&path).unwrap();
    let sheets = source.sheets();
    let cells = sheets[0]["cells"].as_array().unwrap();
    assert_eq!(
        cells.iter().map(|c| c["value"].clone()).collect::<Vec<_>>(),
        vec![json!(""), json!("001"), json!("002")]
    );
    assert_eq!(cells[0]["position"]["byte_start"], 0);
    assert_eq!(cells[1]["position"]["line_start"], 2);
    assert_eq!(cells[2]["position"]["line_start"], 4);
}
