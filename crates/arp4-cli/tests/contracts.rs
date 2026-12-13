use arp4_cli::{data::*, excel};
use serde_json::json;

#[test]
fn strict_values_reject_duplicates_nonfinite_nonstring_keys_and_anchors() {
    for text in [
        "a: 1\na: 2",
        "1: value",
        "a: .inf",
        "a: &x 1\nb: *x",
        "a: &x 1",
    ] {
        assert!(parse(text, false).is_err(), "accepted {text}");
    }
    for text in [r#"{"a":1,"a":2}"#, r#"{"a":1e999}"#] {
        assert!(parse(text, true).is_err());
    }
}
#[test]
fn canonical_number_and_unicode_encoding() {
    let value = json!({"日本語":[1e-7,1e16,1.0,-0.0,true,null],"a":{}});
    assert_eq!(
        String::from_utf8(encoded(&value)).unwrap(),
        "{\n  \"a\": {},\n  \"日本語\": [\n    1e-07,\n    1e+16,\n    1.0,\n    -0.0,\n    true,\n    null\n  ]\n}\n"
    );
}
#[test]
fn portable_sheet_names_and_excel_bounds() {
    for (input, expected) in [
        ("CON", "%43ON.yml"),
        ("assets", "%61ssets.yml"),
        ("末尾. ", "末尾%2E%20.yml"),
        ("a%22b", "a%2522b.yml"),
    ] {
        assert_eq!(excel::filename(input), expected);
    }
    assert_eq!(excel::coordinate("XFD1048576").unwrap(), (16384, 1048576));
    for bad in [
        "XFE1",
        "A0",
        "A01",
        "A1048577",
        "a1",
        "A1x",
        "99999999999999999999999",
    ] {
        assert!(excel::coordinate(bad).is_err(), "{bad}");
    }
}

#[test]
fn v1_inputs_models_and_document_schemas_reject_other_versions() {
    use arp4_cli::specifications;
    let temp = tempfile::tempdir().unwrap();
    let example =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/specification-demo");
    let mut input = read(&example.join("input.json"), None).unwrap();
    let mut model = read(&example.join("model.yml"), None).unwrap();
    for version in [1, 0, 2, 3, 4] {
        input["schema_version"] = json!(version);
        model["schema_version"] = json!(version);
        std::fs::write(temp.path().join("input.json"), encoded(&input)).unwrap();
        std::fs::write(temp.path().join("model.json"), encoded(&model)).unwrap();
        assert_eq!(
            specifications::load_input(&temp.path().join("input.json")).is_ok(),
            version == 1
        );
        assert_eq!(
            specifications::load_model(&temp.path().join("model.json")).is_ok(),
            version == 1
        );
    }
    let schemas = arp4_cli::schemas();
    for (name, schema) in schemas.as_object().unwrap() {
        if let Some(version) = schema["properties"].get("schema_version") {
            match name.as_str() {
                "document-layout" => assert_eq!(version["const"], "14"),
                "extraction" | "extraction-view" => assert_eq!(version["const"], "7"),
                "content" => assert_eq!(version["const"], "10"),
                "review" => assert_eq!(version["const"], "2"),
                _ => assert_eq!(version["const"], "1"),
            }
        }
    }
}

#[test]
fn reviews_require_structured_findings_and_catalogs_require_issue_scopes() {
    let schema = arp4_cli::semantic_contract::review_schema();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut review = json!({"packet":"packet","document":null,"audits":[],
        "findings":[{"message":"inspect the source","items":[],"action":"manual_triage"}]});
    assert!(validator.is_valid(&review));
    assert!(serde_json::from_value::<arp4_cli::semantic::Review>(review.clone()).is_ok());
    review["findings"] = json!(["inspect the source"]);
    assert!(!validator.is_valid(&review));
    assert!(serde_json::from_value::<arp4_cli::semantic::Review>(review).is_err());
    let mut catalog = json!({"actor":"test","reason":"test","modules":{},
        "open_issues":[],"entries":{}});
    assert!(serde_json::from_value::<arp4_cli::registry::Catalog>(catalog.clone()).is_err());
    catalog["open_issue_documents"] = json!({});
    assert!(serde_json::from_value::<arp4_cli::registry::Catalog>(catalog).is_ok());
}
