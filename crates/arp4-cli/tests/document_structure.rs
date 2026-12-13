use crate::support::document_fixture;
use arp4_cli::{
    data::{self, encoded, hash},
    document_structure::{self as structure, Decision, StructureCommand},
    documents::Store,
    semantic, specifications,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Fixture {
    temp: tempfile::TempDir,
    store: Store,
    extraction: PathBuf,
    interpretation: PathBuf,
}

fn edit(f: &Fixture, request: &Value, dry_run: bool) -> anyhow::Result<Value> {
    let input = f.temp.path().join("edit.json");
    data::write(&input, request).unwrap();
    structure::execute(
        f.temp.path(),
        StructureCommand::Edit {
            extraction: f.extraction.clone(),
            structure: f.interpretation.clone(),
            input,
            dry_run,
        },
    )
}

#[test]
fn read_and_edit_tell_cells_without_their_defaults_and_changes_by_what_differs() {
    let f = Fixture::new();
    let stored = f.value();
    let read = structure::execute(
        f.temp.path(),
        StructureCommand::Read {
            extraction: f.extraction.clone(),
            structure: f.interpretation.clone(),
            sheet: vec![],
            range: None,
            whole: true,
        },
    )
    .unwrap();
    // Each sheet holds its elements, and each cell what the original has
    // beside what the interpretation reads of it.
    let told: Vec<Value> = read["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|sheet| {
            let name = sheet["name"].clone();
            sheet["elements"]
                .as_array()
                .unwrap()
                .iter()
                .inspect(move |element| assert_eq!(element["sheet"], name))
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect();
    let kept = stored["elements"].as_array().unwrap();
    assert_eq!(told.len(), kept.len());
    for absent in ["structure", "original_cells", "drawings"] {
        assert!(read.get(absent).is_none(), "{absent}");
    }
    let extraction = f.ext();
    let (mut valued, mut plain) = (0, 0);
    for element in &told {
        let kept = kept
            .iter()
            .find(|kept| kept["id"] == element["id"])
            .unwrap();
        let (index, sheet) = extraction["sheets"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .find(|(_, sheet)| sheet["name"] == element["sheet"])
            .unwrap();
        let default_role = if element["kind"] == "table" {
            "data"
        } else {
            "text"
        };
        for (told, kept) in element["cells"]
            .as_array()
            .unwrap()
            .iter()
            .zip(kept["cells"].as_array().unwrap())
        {
            let address = kept["address"].as_str().unwrap();
            assert_eq!(told["address"], kept["address"]);
            // A member is left out when it has its default.
            assert_eq!(
                told.get("id").is_none(),
                kept["id"] == format!("s{}-{address}", index + 1),
                "{told}"
            );
            assert_eq!(
                told.get("role").is_none(),
                kept["role"] == default_role,
                "{told}"
            );
            assert_eq!(
                told.get("text_state").is_none(),
                kept["text_state"] == "read"
            );
            if let Some(headers) = told.get("headers") {
                assert_eq!(headers, &kept["headers"]);
            }
            if let Some(original) = sheet["cells"]
                .as_array()
                .unwrap()
                .iter()
                .find(|cell| cell["address"] == address)
            {
                assert_eq!(told["value"], original["value"], "{told}");
                valued += 1;
            }
            plain += usize::from(told.get("role").is_none() && told.get("headers").is_none());
        }
    }
    assert!(valued > 0 && plain > 0);
    // The stored view keeps every member.
    assert_eq!(f.value(), stored);
    // Every element given back as read returns it is the element stored: the
    // members left out are the stored ones, headers and all.
    let request = json!({"revision":read["revision"],"elements":{"upsert":told}});
    let same = edit(&f, &request, true).unwrap();
    assert_eq!(same["changes"], json!([]), "{same}");
    assert_eq!(same["revision"], read["revision"]);
    // One sheet is read alone, and a sheet the document lacks names its sheets.
    let name = read["sheets"][0]["name"].as_str().unwrap().to_owned();
    let one = structure::execute(
        f.temp.path(),
        StructureCommand::Read {
            extraction: f.extraction.clone(),
            structure: f.interpretation.clone(),
            sheet: vec![name.clone()],
            range: None,
            whole: false,
        },
    )
    .unwrap();
    assert_eq!(one["sheets"], json!([read["sheets"][0]]));
    assert_eq!(one["revision"], read["revision"]);
    let unknown = structure::execute(
        f.temp.path(),
        StructureCommand::Read {
            extraction: f.extraction.clone(),
            structure: f.interpretation.clone(),
            sheet: vec!["no such sheet".into()],
            range: None,
            whole: false,
        },
    )
    .unwrap_err()
    .to_string();
    assert!(unknown.contains(&name), "{unknown}");

    // An edit takes an element as read returns it, and tells of an element
    // that stays only the cells that differ.
    let mut element = read["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|sheet| sheet["elements"].as_array().unwrap())
        .find(|element| element["id"] == stored["elements"][0]["id"])
        .unwrap()
        .clone();
    let before = element["cells"][0].clone();
    element["cells"][0]["text_state"] = json!("not_examined");
    let request = json!({"revision":read["revision"],"elements":{"upsert":[element.clone()]}});
    let preview = edit(&f, &request, true).unwrap();
    assert_eq!(preview["state"], "planned", "{preview}");
    let mut was = before.clone();
    let mut is = element["cells"][0].clone();
    for cell in [&mut was, &mut is] {
        // The change tells the interpretation's members, not the original's.
        cell.as_object_mut()
            .unwrap()
            .retain(|name, _| ["id", "role", "headers", "text_state"].contains(&name.as_str()));
    }
    assert_eq!(
        preview["changes"],
        json!([{"collection":"elements","id":element["id"],
            "cells":[{"address":before["address"],"before":was,"after":is}]}]),
        "{preview}"
    );
    assert!(preview["unresolved"].is_object(), "{preview}");
    let written = edit(&f, &request, false).unwrap();
    assert_eq!(written["state"], "written");
    // What is stored has every member of every cell.
    let saved = f.value();
    assert_eq!(
        saved["elements"][0]["cells"][0]["text_state"],
        "not_examined"
    );
    assert_eq!(
        saved["elements"][0]["cells"][0]["id"],
        stored["elements"][0]["cells"][0]["id"]
    );
    assert_eq!(
        saved["elements"][0]["cells"][1],
        stored["elements"][0]["cells"][1]
    );
    // A member of the element is told with its values before and after.
    let mut renamed = element.clone();
    renamed["reading"]["reason"] = json!("Read again against the original");
    let request = json!({"revision":written["revision"],"elements":{"upsert":[renamed.clone()]}});
    let preview = edit(&f, &request, true).unwrap();
    assert_eq!(
        preview["changes"][0]["changed"]["reading"],
        json!({"before":element["reading"],"after":renamed["reading"]})
    );
    assert!(preview["changes"][0].get("cells").is_none(), "{preview}");

    // A patch changes the cells it gives of an element that stays, as if the
    // element were given whole with them: the headers left out follow the
    // roles, and the cells whose headers changed with them are named.
    let table = read["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|sheet| sheet["elements"].as_array().unwrap())
        .find(|element| {
            element["kind"] == "table"
                && element["cells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|cell| cell["role"] == "column_header")
        })
        .unwrap()
        .clone();
    let header = table["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cell| cell["role"] == "column_header")
        .unwrap();
    let address = header["address"].clone();
    // The cell as read returns it, with another role.
    let mut given = header.clone();
    given["role"] = json!("note");
    let patch = json!({"revision":read["revision"],"elements":{"patch":[
        {"id":table["id"],"cells":[given]}]}});
    f.save(&stored);
    let patched = edit(&f, &patch, true).unwrap();
    let change = &patched["changes"][0];
    assert_eq!(change["id"], table["id"], "{patched}");
    assert_eq!(
        change["cells"],
        json!([{"address":address,"before":{"role":"column_header"},"after":{"role":"note"}}]),
        "{patched}"
    );
    let followed = change["headers_followed"].as_array().unwrap();
    assert!(
        !followed.is_empty() && !followed.contains(&address),
        "{patched}"
    );
    // The same change by the whole element is the same change.
    let mut whole = table.clone();
    for cell in whole["cells"].as_array_mut().unwrap() {
        if cell["address"] == address {
            cell["role"] = json!("note");
        }
    }
    let upsert = json!({"revision":read["revision"],"elements":{"upsert":[whole]}});
    let upserted = edit(&f, &upsert, true).unwrap();
    assert_eq!(upserted["changes"], patched["changes"]);
    assert_eq!(upserted["revision"], patched["revision"]);
    // A patch names cells the element has.
    let missing = json!({"revision":read["revision"],"elements":{"patch":[
        {"id":table["id"],"cells":[{"address":"ZZ999"}]}]}});
    let error = edit(&f, &missing, true).unwrap_err().to_string();
    assert!(error.contains("ZZ999"), "{error}");
    let unknown = json!({"revision":read["revision"],"elements":{"patch":[
        {"id":"no such element","cells":[{"address":"A1"}]}]}});
    assert!(edit(&f, &unknown, true).is_err());

    // An error names the cell it is about.
    let mut broken = element.clone();
    let cells = broken["cells"].as_array_mut().unwrap();
    let duplicate = cells[0].clone();
    cells.push(duplicate);
    let request = json!({"revision":read["revision"],"elements":{"upsert":[broken]}});
    let error = edit(&f, &request, true).unwrap_err().to_string();
    assert!(
        error.contains(stored["elements"][0]["cells"][0]["id"].as_str().unwrap()),
        "{error}"
    );

    // The edit contract holds the definitions a request is made of.
    let schema = f.temp.path().join("edit-schema.json");
    structure::execute(
        f.temp.path(),
        StructureCommand::Schema {
            out: schema.clone(),
            edit: true,
        },
    )
    .unwrap();
    let schema = data::read(&schema, None).unwrap();
    let defs = schema["$defs"].as_object().unwrap();
    for needed in ["edit", "edit_element", "edit_cell", "visual", "reading"] {
        assert!(defs.contains_key(needed), "{needed}");
    }
    for stored_only in ["correction_journal", "corrected_element", "cell", "element"] {
        assert!(!defs.contains_key(stored_only), "{stored_only}");
    }
}

#[test]
fn batch_structure_split_is_validated_together_and_invalidates_review() {
    let f = Fixture::new();
    f.complete();
    f.review().unwrap();
    let before = f.value();
    let bytes = fs::read(&f.interpretation).unwrap();
    let extraction = fs::read(&f.extraction).unwrap();
    let mut first = before["elements"][0].clone();
    let mut second = first.clone();
    first["id"] = json!("split-first");
    second["id"] = json!("split-second");
    let mut cells = first["cells"].as_array().unwrap().clone();
    assert!(cells.len() > 1);
    let rest = cells.split_off(1);
    first["cells"] = json!(cells);
    second["cells"] = json!(rest);
    let request = json!({"revision":hash(&encoded(&before)),"elements":{
        "remove":[before["elements"][0]["id"]],"upsert":[first,second]}});
    let preview = edit(&f, &request, true).unwrap();
    assert_eq!(preview["state"], "planned");
    assert_eq!(preview["changes"].as_array().unwrap().len(), 3);
    assert_eq!(fs::read(&f.interpretation).unwrap(), bytes);
    let written = edit(&f, &request, false).unwrap();
    assert_eq!(written["revision"], preview["revision"]);
    assert_eq!(f.value()["review"]["status"], "pending");
    assert_eq!(
        f.value()["elements"].as_array().unwrap().len(),
        before["elements"].as_array().unwrap().len() + 1
    );
    assert_eq!(fs::read(&f.extraction).unwrap(), extraction);
    assert!(
        edit(&f, &request, false)
            .unwrap_err()
            .to_string()
            .contains("revision_changed")
    );
    f.review().unwrap();
    let reviewed = f.value();
    f.store
        .save_structure("order.xlsx", &reviewed, false)
        .unwrap();
    let (replayed, _) = f
        .store
        .structure("order.xlsx", false)
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    assert_eq!(replayed["elements"], reviewed["elements"]);
    assert_eq!(replayed["review"], reviewed["review"]);
}

#[test]
fn batch_structure_rejects_invalid_references_and_protected_fields_without_writing() {
    let f = Fixture::new();
    let before = f.value();
    let bytes = fs::read(&f.interpretation).unwrap();
    let mut item = before["elements"][0].clone();
    item["cells"][0]["headers"] = json!(["missing-header"]);
    let mut request = json!({"revision":hash(&encoded(&before)),"elements":{"upsert":[item]}});
    assert!(edit(&f, &request, false).is_err());
    assert_eq!(fs::read(&f.interpretation).unwrap(), bytes);
    request["elements"]["upsert"][0] = before["elements"][0].clone();
    request["source"] = before["source"].clone();
    assert!(edit(&f, &request, false).is_err());
    assert_eq!(fs::read(&f.interpretation).unwrap(), bytes);
    request.as_object_mut().unwrap().remove("source");
    request["elements"]["remove"] = json!([before["elements"][0]["id"]]);
    assert!(
        edit(&f, &request, false)
            .unwrap_err()
            .to_string()
            .contains("duplicate edit target")
    );
    assert_eq!(fs::read(&f.interpretation).unwrap(), bytes);
    request["elements"]["remove"] = json!(["unknown"]);
    assert!(
        edit(&f, &request, false)
            .unwrap_err()
            .to_string()
            .contains("unknown removal target")
    );
    assert_eq!(fs::read(&f.interpretation).unwrap(), bytes);
}

#[test]
fn batch_structure_noop_keeps_review_and_review_changes_make_requests_stale() {
    let f = Fixture::new();
    f.complete();
    let before_review = f.value();
    let stale = json!({"revision":hash(&encoded(&before_review)),"elements":{"upsert":[before_review["elements"][0]]}});
    f.review().unwrap();
    assert!(
        edit(&f, &stale, false)
            .unwrap_err()
            .to_string()
            .contains("revision_changed")
    );
    let before = f.value();
    let bytes = fs::read(&f.interpretation).unwrap();
    let request =
        json!({"revision":hash(&encoded(&before)),"elements":{"upsert":[before["elements"][0]]}});
    let report = edit(&f, &request, false).unwrap();
    assert_eq!(report["state"], "unchanged");
    assert_eq!(report["ready"], true);
    assert_eq!(fs::read(&f.interpretation).unwrap(), bytes);
}

#[test]
fn structure_edit_cli_exposes_revision_and_honors_document_lock() {
    let f = Fixture::new();
    let result = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "structure", "--root"])
        .arg(f.temp.path())
        .args(["read", "--extraction"])
        .arg(&f.extraction)
        .arg("--structure")
        .arg(&f.interpretation)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["revision"], hash(&encoded(&f.value())));
    let input = f.temp.path().join("edit.json");
    data::write(
        &input,
        &json!({"revision":report["revision"],"elements":{"upsert":[f.value()["elements"][0]]}}),
    )
    .unwrap();
    let lock = f.temp.path().join(".arp/rust-documents.lock");
    fs::write(&lock, "another operation").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "structure", "--root"])
        .arg(f.temp.path())
        .args(["edit", "--extraction"])
        .arg(&f.extraction)
        .arg("--structure")
        .arg(&f.interpretation)
        .arg("--input")
        .arg(input)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read_to_string(lock).unwrap(), "another operation");
}
use crate::support::export_confirmation;

#[test]
fn unedited_parser_hypotheses_do_not_enter_correction_journal() {
    let f = Fixture::new();
    let journal = f.corrections();
    assert!(journal["elements"].as_array().unwrap().is_empty());
    assert!(journal["visuals"].as_array().unwrap().is_empty());
    assert!(journal["regions"].as_array().unwrap().is_empty());
}

#[test]
fn rebase_keeps_unchanged_interpretations_and_exact_review() {
    let f = Fixture::new();
    let completed = f.complete();
    f.review().unwrap();
    let corrections = f.corrections();
    let (rebased, report) = structure::replay_corrections(
        f.temp.path(),
        &corrections,
        &crate::support::typed(&f.ext()),
        &structure::Axes::default(),
    )
    .map(|(s, r)| (s.to_value(), r))
    .unwrap();
    assert_eq!(
        report["carried_elements"],
        completed["elements"].as_array().unwrap().len()
    );
    assert_eq!(rebased["elements"], completed["elements"]);
    assert_eq!(rebased["review"]["status"], "accepted");
    assert_eq!(
        structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &rebased).unwrap()["ready"],
        true
    );
}

#[test]
fn rebase_keeps_grouping_and_requires_reading_of_changed_cells() {
    let f = Fixture::new();
    let previous = f.ext();
    let completed = f.complete();
    let corrections = f.corrections();
    let mut current = previous.clone();
    current["sheets"][0]["cells"][0]["value"] = json!("changed cell");
    let original_path = f.temp.path().join("docs/order.xlsx");
    let mut bytes = fs::read(&original_path).unwrap();
    bytes.push(0);
    fs::write(&original_path, &bytes).unwrap();
    current["source"]["sha256"] = json!(hash(&bytes));
    let (rebased, report) = structure::replay_corrections(
        f.temp.path(),
        &corrections,
        &crate::support::typed(&current),
        &structure::Axes::default(),
    )
    .map(|(s, r)| (s.to_value(), r))
    .unwrap();
    assert!(
        report["conflicts"].as_array().unwrap().iter().any(|item| {
            item["kind"] == "element" && item["id"] == completed["elements"][0]["id"]
        })
    );
    assert_eq!(rebased["review"]["status"], "pending");
    assert!(
        rebased["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|element| {
                element["id"] == completed["elements"][0]["id"]
                    && element["cells"].as_array().unwrap().iter().any(|cell| {
                        cell["address"] == current["sheets"][0]["cells"][0]["address"]
                            && cell["text_state"] == "not_examined"
                    })
            })
    );
}

#[test]
fn rebase_does_not_carry_image_evidence_bound_to_previous_version() {
    let f = Fixture::new();
    f.complete();
    f.png();
    f.region().unwrap();
    let old = f.value();
    let corrections = f.corrections();
    let original_path = f.temp.path().join("docs/order.xlsx");
    let mut bytes = fs::read(&original_path).unwrap();
    bytes.push(0);
    fs::write(&original_path, &bytes).unwrap();
    let mut current = f.ext();
    current["source"]["sha256"] = json!(hash(&bytes));
    let (rebased, report) = structure::replay_corrections(
        f.temp.path(),
        &corrections,
        &crate::support::typed(&current),
        &structure::Axes::default(),
    )
    .map(|(s, r)| (s.to_value(), r))
    .unwrap();
    assert!(rebased["regions"].as_array().unwrap().is_empty());
    assert!(report["conflicts"].as_array().unwrap().iter().any(|item| {
        item["id"] == old["elements"][0]["id"]
            && item["reason"] == "image_evidence_requires_new_source_review"
    }));
}

#[test]
fn rebase_retains_image_evidence_for_the_same_original() {
    let f = Fixture::new();
    f.complete();
    f.png();
    f.region().unwrap();
    let corrections = f.corrections();
    let (rebased, _) = structure::replay_corrections(
        f.temp.path(),
        &corrections,
        &crate::support::typed(&f.ext()),
        &structure::Axes::default(),
    )
    .map(|(s, r)| (s.to_value(), r))
    .unwrap();
    assert_eq!(rebased["regions"].as_array().unwrap().len(), 1);
    assert_eq!(rebased["elements"][0]["evidence"], json!(["view-1"]));
    assert_eq!(rebased["review"]["status"], "pending");
}

/// The cells of the elements the carrying touched for `reason`.
fn carried_cells(carried: &Value, reason: &str) -> Vec<String> {
    let mut cells: Vec<String> = carried["affected"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "element" && item["reason"] == reason)
        .flat_map(|item| item["cells"].as_array().unwrap())
        .map(|cell| cell.as_str().unwrap().to_owned())
        .collect();
    cells.sort();
    cells
}

#[test]
fn document_apply_carries_corrections_into_the_new_import_proposal() {
    let f = Fixture::new();
    f.complete();
    f.review().unwrap();
    f.store
        .save_structure("order.xlsx", &f.value(), false)
        .unwrap();
    let content = data::files(&f.store.document("order.xlsx").unwrap())
        .unwrap()
        .into_iter()
        .find(|(name, _)| name.starts_with("content/"))
        .unwrap()
        .1;
    let mut page = document_fixture::read(&content, None).unwrap();
    let (row, column) = page["blocks"]["table-1"]["rows"]
        .as_object()
        .unwrap()
        .iter()
        .find_map(|(row, fields)| {
            fields
                .as_object()
                .unwrap()
                .iter()
                .find_map(|(column, value)| value.as_str().map(|_| (row.clone(), column.clone())))
        })
        .unwrap();
    page["blocks"]["table-1"]["rows"][&row][&column] = json!("revised order");
    document_fixture::write(&content, &page).unwrap();
    f.store.review("order.xlsx", "reviewer").unwrap();
    let applied = export_confirmation::apply(&f.store, "order.xlsx").unwrap();
    let proposal = PathBuf::from(applied["proposal"].as_str().unwrap());
    let inspected = f.store.inspect(&proposal, false).unwrap();
    assert!(
        !inspected.mappings["interpretation"]["elements"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let (interpretation, report) = f
        .store
        .interpretation(&inspected)
        .unwrap()
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    // Apply carried the interpretation onto the new original: the revised
    // cell stays in its element and reads the new value, and the review is
    // needed again to confirm the element still reads it right.
    assert_eq!(interpretation["review"]["status"], "pending");
    assert_eq!(applied["structure"]["review"], "pending");
    assert_eq!(applied["structure"]["by"], "apply");
    let changed = carried_cells(&report["carried"], "changed");
    assert_eq!(changed.len(), 1);
    let (element, cell) = interpretation["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|element| {
            element["cells"]
                .as_array()
                .unwrap()
                .iter()
                .find(|cell| cell["id"] == changed[0])
                .map(|cell| (element, cell))
        })
        .unwrap();
    assert_eq!(cell["text_state"], "read");
    assert!(report["carried"]["affected"].as_array().unwrap().contains(
        &json!({"kind":"element","id":element["id"],"reason":"changed","cells":[changed[0]]})
    ));
}

/// An image region shows the workbook before the writeback. When the cells it
/// shows changed, apply does not carry the interpretation that relies on it.
#[test]
fn document_apply_does_not_carry_image_evidence_of_changed_cells() {
    let f = Fixture::new();
    f.complete();
    f.png();
    f.region().unwrap();
    f.store
        .save_structure("order.xlsx", &f.value(), false)
        .unwrap();
    // A cell on the first sheet, which the region shows.
    let content = data::files(&f.store.document("order.xlsx").unwrap())
        .unwrap()
        .into_iter()
        .find(|(name, path)| {
            name.starts_with("content/")
                && document_fixture::read(path, None).unwrap()["page_id"] == "sheet-1"
        })
        .unwrap()
        .1;
    let mut page = document_fixture::read(&content, None).unwrap();
    let rows = page["blocks"]["table-1"]["rows"].as_object_mut().unwrap();
    let (_, fields) = rows
        .iter_mut()
        .find(|(_, fields)| fields.as_object().unwrap().values().any(Value::is_string))
        .unwrap();
    let (_, value) = fields
        .as_object_mut()
        .unwrap()
        .iter_mut()
        .find(|(_, value)| value.is_string())
        .unwrap();
    *value = json!("revised");
    document_fixture::write(&content, &page).unwrap();
    f.store.review("order.xlsx", "reviewer").unwrap();
    let applied = export_confirmation::apply(&f.store, "order.xlsx").unwrap();
    let reasons = applied["structure"]["reasons"].as_array().unwrap();
    assert!(
        reasons[0].as_str().unwrap().contains("image region view-1"),
        "{applied}"
    );
    let proposal = PathBuf::from(applied["proposal"].as_str().unwrap());
    let inspected = f.store.inspect(&proposal, false).unwrap();
    let (interpretation, _) = f
        .store
        .interpretation(&inspected)
        .unwrap()
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    assert!(interpretation["regions"].as_array().unwrap().is_empty());
    assert_eq!(interpretation["review"]["status"], "pending");
}

/// An apply that changes nothing leaves no proposal and keeps the reviewed
/// interpretation.
#[test]
fn document_apply_without_changes_keeps_the_reviewed_interpretation() {
    let f = Fixture::new();
    f.complete();
    f.review().unwrap();
    f.store
        .save_structure("order.xlsx", &f.value(), false)
        .unwrap();
    f.store.review("order.xlsx", "reviewer").unwrap();
    let applied = export_confirmation::apply(&f.store, "order.xlsx").unwrap();
    assert_eq!(applied["state"], "unchanged", "{applied}");
    assert!(applied.get("proposal").is_none(), "{applied}");
    let document = f.store.document("order.xlsx").unwrap();
    let inspected = f.store.inspect(&document, false).unwrap();
    let (interpretation, report) = f
        .store
        .interpretation(&inspected)
        .unwrap()
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    assert_eq!(interpretation["review"]["status"], "accepted");
    assert_eq!(report["ready"], true);
}

/// An original saved again with the same content, such as one Excel opened
/// and saved, is extracted alike. Its reimport carries the interpretation to
/// the new original as apply carries one with no cell changed: the reviewed
/// interpretation stays reviewed.
#[test]
fn an_original_saved_again_unchanged_keeps_the_reviewed_interpretation() {
    use std::io::{Cursor, Read, Write};
    let f = Fixture::new();
    f.complete();
    f.review().unwrap();
    f.store
        .save_structure("order.xlsx", &f.value(), false)
        .unwrap();
    // The same parts stored without compression: other bytes, same content.
    let path = f.temp.path().join("docs/order.xlsx");
    let mut archive = zip::ZipArchive::new(Cursor::new(fs::read(&path).unwrap())).unwrap();
    let mut writer = zip::ZipWriter::new(Cursor::new(vec![]));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let mut bytes = vec![];
        part.read_to_end(&mut bytes).unwrap();
        writer.start_file(part.name().unwrap(), options).unwrap();
        writer.write_all(&bytes).unwrap();
    }
    let saved = writer.finish().unwrap().into_inner();
    let before = f.store.document("order.xlsx").unwrap();
    assert_ne!(hash(&saved), hash(&fs::read(&path).unwrap()));
    fs::write(&path, &saved).unwrap();

    let imported = f.store.import(&path).unwrap();
    let proposal = PathBuf::from(imported["proposal"].as_str().unwrap());
    assert_eq!(
        document_fixture::read(&proposal.join("document.yml"), Some("document")).unwrap()["extraction"],
        document_fixture::read(&before.join("document.yml"), Some("document")).unwrap()["extraction"],
        "the content is extracted alike"
    );
    let inspected = f.store.inspect(&proposal, false).unwrap();
    assert_eq!(
        inspected.mappings["interpretation"]["source_sha256"],
        hash(&saved)
    );
    let (interpretation, report) = f
        .store
        .interpretation(&inspected)
        .unwrap()
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    assert_eq!(interpretation["review"]["status"], "accepted", "{report}");
    assert_eq!(report["ready"], true, "{report}");
}

/// The roles and headers elements-read gives were classified from the
/// interpretation of the last import or structure save. Status says when the
/// interpretation replayed now, as another version of ARP infers it, differs;
/// saving the structure again classifies the elements from it.
#[test]
fn status_reports_element_metadata_classified_from_another_interpretation() {
    let f = Fixture::new();
    let outdated = |f: &Fixture| {
        f.store.status(Some("order.xlsx"), None, false).unwrap()[0]["structure_outdated"].clone()
    };
    assert_eq!(outdated(&f), false);
    // As an earlier inference would have left it.
    let path = f.store.document("order.xlsx").unwrap().join("layout.yml");
    let mut layout = data::read(&path, Some("document-layout")).unwrap();
    layout["structure_sha256"] = json!(hash(b"an earlier inference"));
    data::write(&path, &layout).unwrap();
    assert_eq!(outdated(&f), true);
    let (structure, _) = f
        .store
        .structure("order.xlsx", false)
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    f.store
        .save_structure("order.xlsx", &structure, false)
        .unwrap();
    assert_eq!(outdated(&f), false);
}

#[test]
fn table_descriptions_remain_separate_and_reach_semantic_packets() {
    let f = Fixture::new();
    let mut value = f.complete();
    let mut description = value["elements"][0].clone();
    let cell = value["elements"][0]["cells"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    description["id"] = json!("table-explanation");
    description["cells"] = json!([cell]);
    value["elements"][0]["kind"] = json!("table");
    value["elements"][0]["descriptions"] = json!(["table-explanation"]);
    value["elements"].as_array_mut().unwrap().push(description);
    f.save(&value);
    assert_eq!(f.review().unwrap()["ready"], true);
    let input = f.capture().unwrap();
    let packet = semantic::packet(&input, "order.xlsx").unwrap();
    let context = &packet["sources"]["tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["sheet"] == value["elements"][0]["sheet"])
        .unwrap()["structure"];
    assert_eq!(
        context["elements"][0]["descriptions"],
        json!(["table-explanation"])
    );
    assert!(
        context["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == "table-explanation" && e["cells"].as_array().unwrap().len() == 1)
    );
    let accepted = f.value();
    for target in ["missing", "sheet-1"] {
        let mut invalid = accepted.clone();
        invalid["elements"][0]["descriptions"] = json!([target]);
        assert!(
            structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &invalid).is_err()
        );
        invalid["review"]["content_hash"] = json!(structure::json_content_hash(&invalid));
        assert!(structure::validate_snapshot("order.xlsx", &invalid).is_err());
    }
    let mut invalid = accepted.clone();
    let i = invalid["elements"].as_array().unwrap().len() - 1;
    invalid["elements"][i]["sheet"] = json!("another-sheet");
    assert!(
        structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &invalid).is_err()
    );
    let mut changed = accepted;
    changed["elements"][0]["descriptions"] = json!([]);
    assert_eq!(
        structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &changed).unwrap()["ready"],
        false
    );
    changed["elements"][0]["kind"] = json!("text");
    assert!(
        structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &changed).is_err()
    );
}

#[test]
fn office_capture_requires_completed_review_and_rejects_removed_snapshot() {
    for extension in ["docx", "pptx", "pdf"] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::init(temp.path(), "docs").unwrap();
        fs::create_dir_all(temp.path().join("docs")).unwrap();
        let relative = format!("docs/order.{extension}");
        let id = format!("order.{extension}");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "tests/support/document-roundtrip/fixtures/order.{extension}"
            )),
            temp.path().join(&relative),
        )
        .unwrap();
        let imported = store.import(Path::new(&relative)).unwrap();
        assert_eq!(imported["document_id"], json!(id));
        let prompt = temp.path().join("prompt.txt");
        fs::write(&prompt, "fixture import").unwrap();
        store
            .record(
                imported["document_id"].as_str().unwrap(),
                "test",
                "fixture",
                &prompt,
            )
            .unwrap();
        store
            .adopt(imported["document_id"].as_str().unwrap())
            .unwrap();
        let extraction = store.document(&id).unwrap().join("extraction.json");
        let ext = document_fixture::read(&extraction, Some("extraction")).unwrap();
        let out = temp.path().join("input.json");
        let capture = |include_document: bool| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_arp4"));
            command
                .args(["spec", "capture", "--root"])
                .arg(temp.path())
                .arg("--extraction")
                .arg(&extraction)
                .arg("--out")
                .arg(&out);
            if include_document {
                command.args(["--document", id.as_str()]);
            }
            command.output().unwrap()
        };
        assert!(!capture(false).status.success());
        assert!(!out.exists());
        let interpretation = temp.path().join("structure.yml");
        let mut value = structure::initialize(temp.path(), &crate::support::typed(&ext))
            .unwrap()
            .to_value();
        document_fixture::write(&interpretation, &value).unwrap();
        assert!(!capture(true).status.success());
        for element in value["elements"].as_array_mut().unwrap() {
            element["reading"] = json!({"method":"human","actor":"fixture-reader","reason":"Read fixture text containers"});
            for cell in element["cells"].as_array_mut().unwrap() {
                cell["role"] = json!("text");
                cell["headers"] = json!([]);
            }
        }
        document_fixture::write(&interpretation, &value).unwrap();
        structure::execute(
            temp.path(),
            StructureCommand::Review {
                extraction: extraction.clone(),
                structure: interpretation.clone(),
                decision: Decision::Accepted,
                actor: "fixture-reviewer".into(),
                reason: "Checked fixture text structure".into(),
            },
        )
        .unwrap();
        store
            .save_structure(
                &id,
                &document_fixture::read(&interpretation, None).unwrap(),
                false,
            )
            .unwrap();
        store.review(&id, "reviewer").unwrap();
        let result = capture(true);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        let mut input = specifications::load_input(&out).unwrap();
        assert_eq!(input.structure_requirements[&id], vec!["office_document"]);
        input.structures.clear();
        document_fixture::write(&out, &serde_json::to_value(&input).unwrap()).unwrap();
        assert!(specifications::load_input(&out).is_err());
    }
}

#[test]
fn render_rejects_invalid_requests_before_starting_excel() {
    let f = Fixture::new();
    let before = f.value();
    for (range, image, element) in [
        ("B2:A1", "evidence/render.png", "sheet-1"),
        ("A1:B2", "../outside.png", "sheet-1"),
        ("A1:B2", ".arp/cache/render.png", "sheet-1"),
        ("A1:B2", "evidence/render.jpg", "sheet-1"),
        ("A1:B2", "evidence/render.png", "missing"),
    ] {
        assert!(
            structure::execute(
                f.temp.path(),
                StructureCommand::Render {
                    extraction: f.extraction.clone(),
                    structure: f.interpretation.clone(),
                    element: element.into(),
                    id: Some("rendered".into()),
                    image: Some(image.into()),
                    range: Some(range.into()),
                    timeout: 30,
                }
            )
            .is_err()
        );
        assert_eq!(f.value(), before);
    }
    f.png();
    assert!(
        structure::execute(
            f.temp.path(),
            StructureCommand::Render {
                extraction: f.extraction.clone(),
                structure: f.interpretation.clone(),
                element: "sheet-1".into(),
                id: Some("rendered".into()),
                image: Some("evidence/sheet.png".into()),
                range: Some("A1:B2".into()),
                timeout: 30,
            }
        )
        .is_err()
    );
    assert_eq!(f.value(), before);
}

#[test]
#[ignore = "requires Windows desktop Excel; invokes native renderer and uses the clipboard"]
fn native_excel_render_registers_range_and_preserves_original() {
    let f = Fixture::new();
    let original = fs::read(f.temp.path().join("docs/order.xlsx")).unwrap();
    let before = f.value();
    let out = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "structure", "--root"])
        .arg(f.temp.path())
        .args(["render", "--extraction"])
        .arg(&f.extraction)
        .arg("--structure")
        .arg(&f.interpretation)
        .args([
            "--element",
            "sheet-1",
            "--id",
            "rendered",
            "--image",
            "evidence/render.png",
            "--range",
            "A1:D8",
            "--timeout",
            "60",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["rendering"]["range"], "A1:D8");
    let value = f.value();
    assert_eq!(value["regions"][0]["sheet"], before["elements"][0]["sheet"]);
    assert_eq!(value["regions"][0]["range"], "A1:D8");
    assert_eq!(value["regions"][0]["bbox"], json!([0.0, 0.0, 1.0, 1.0]));
    assert_eq!(value["review"]["status"], "pending");
    assert_eq!(value["elements"][0]["reading"]["method"], "parser");
    assert_eq!(
        original,
        fs::read(f.temp.path().join("docs/order.xlsx")).unwrap()
    );
    let image = fs::read(f.temp.path().join("evidence/render.png")).unwrap();
    assert_eq!(hash(&image), value["regions"][0]["image_sha256"]);
    let picture_book = f.temp.path().join("docs/with-picture.xlsx");
    let book = arp4_cli::excel::Workbook::from_bytes(original.clone()).unwrap();
    let sheet = before["elements"][0]["sheet"].as_str().unwrap();
    book.patch_with_operations_and_assets(&picture_book,
        &[json!({"id":"picture","sheet":sheet,"reason":"visual render fixture","kind":"add_image","asset":"assets/picture.png","anchor":{"from":{"cell":"B6"},"to":{"cell":"F14"}}})],
        &[], &[], &std::collections::BTreeMap::from([("assets/picture.png".into(),image.clone())])).unwrap();
    let picture_before = fs::read(&picture_book).unwrap();
    let (picture_render, _) = arp4_cli::excel::render(
        &picture_book,
        &arp4_cli::excel::SheetPlace {
            sheet,
            range: Some("A1:G15"),
            rows: None,
            widen: false,
        },
        60,
        false,
    )
    .unwrap();
    assert_eq!(picture_before, fs::read(&picture_book).unwrap());
    assert!(picture_render.len() > image.len());
    if let Some(path) = std::env::var_os("ARP4_RENDER_ARTIFACT") {
        fs::write(
            PathBuf::from(path).with_extension("objects.png"),
            picture_render,
        )
        .unwrap();
    }
    if let Some(path) = std::env::var_os("ARP4_RENDER_ARTIFACT") {
        fs::write(path, &image).unwrap();
    }
    let result = structure::execute(
        f.temp.path(),
        StructureCommand::Render {
            extraction: f.extraction.clone(),
            structure: f.interpretation.clone(),
            element: "sheet-1".into(),
            id: Some("whole-sheet".into()),
            // Without --image the PNG goes to evidence/<document>/<region>.png.
            image: None,
            range: None,
            timeout: 60,
        },
    )
    .unwrap();
    assert!(result["rendering"]["width"].as_u64().unwrap() > 1);
    assert!(
        f.temp
            .path()
            .join("evidence/order.xlsx/whole-sheet.png")
            .is_file(),
        "{result}"
    );
    assert_eq!(
        original,
        fs::read(f.temp.path().join("docs/order.xlsx")).unwrap()
    );
    let render = |name: &str, range: &str, timeout: u64| {
        structure::execute(
            f.temp.path(),
            StructureCommand::Render {
                extraction: f.extraction.clone(),
                structure: f.interpretation.clone(),
                element: "sheet-1".into(),
                id: Some(name.into()),
                image: Some(format!("evidence/{name}.png")),
                range: Some(range.into()),
                timeout,
            },
        )
    };
    let before_failure = f.value();
    // A failed render says what failed and how to recover, and adopts nothing.
    let mut tiles = Vec::new();
    for (name, range, timeout, code) in [
        ("oversized", "A1:XFD1048576", 60, "render_budget_exceeded"),
        ("wide", "A1:ZZ400", 60, "render_budget_exceeded"),
        ("timeout", "A1:D8", 1, "office_render_timeout"),
    ] {
        let error = render(name, range, timeout).unwrap_err();
        let rejection = arp4_cli::data::rejection(&error)
            .unwrap_or_else(|| panic!("{error:#}"))
            .clone();
        assert_eq!(rejection["code"], code, "{rejection}");
        assert!(rejection["recovery"].is_string(), "{rejection}");
        match name {
            // A whole sheet is only counted: it would take far more images than are listed.
            "oversized" => {
                assert_eq!(rejection["tiles"], json!([]), "{rejection}");
                assert!(
                    rejection["tiles_needed"].as_u64().unwrap() > 100,
                    "{rejection}"
                );
                assert_eq!(rejection["stage"], "budget");
            }
            "wide" => {
                tiles = rejection["tiles"].as_array().unwrap().clone();
                assert!(tiles.len() > 1, "{rejection}");
                assert_eq!(rejection["tiles_needed"], tiles.len());
            }
            _ => assert_eq!(rejection["timeout_seconds"], 1),
        }
        assert_eq!(f.value(), before_failure);
        assert!(!f.temp.path().join(format!("evidence/{name}.png")).exists());
    }
    // Each tile renders within the budget and registers its own region.
    let first = tiles[0].as_str().unwrap();
    let result = render("tile-1", first, 60).unwrap();
    assert_eq!(result["rendering"]["range"], first);
    assert_eq!(
        f.value()["regions"].as_array().unwrap().last().unwrap()["range"],
        first
    );
    assert_eq!(
        original,
        fs::read(f.temp.path().join("docs/order.xlsx")).unwrap()
    );
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::init(temp.path(), "docs").unwrap();
        fs::create_dir_all(temp.path().join("docs")).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/support/document-roundtrip/fixtures/order.xlsx"),
            temp.path().join("docs/order.xlsx"),
        )
        .unwrap();
        let imported = store.import(Path::new("docs/order.xlsx")).unwrap();
        let prompt = temp.path().join("prompt.txt");
        fs::write(&prompt, "fixture import").unwrap();
        store
            .record(
                imported["document_id"].as_str().unwrap(),
                "test",
                "fixture",
                &prompt,
            )
            .unwrap();
        store
            .adopt(imported["document_id"].as_str().unwrap())
            .unwrap();
        let extraction = store
            .document("order.xlsx")
            .unwrap()
            .join("extraction.json");
        let interpretation = temp.path().join("interpretations/order.yml");
        structure::execute(
            temp.path(),
            StructureCommand::Init {
                extraction: extraction.clone(),
                out: interpretation.clone(),
            },
        )
        .unwrap();
        Self {
            temp,
            store,
            extraction,
            interpretation,
        }
    }
    fn value(&self) -> Value {
        document_fixture::read(&self.interpretation, None).unwrap()
    }
    fn ext(&self) -> Value {
        document_fixture::read(&self.extraction, Some("extraction")).unwrap()
    }
    fn save(&self, value: &Value) {
        document_fixture::write(&self.interpretation, value).unwrap();
    }
    fn corrections(&self) -> Value {
        structure::record_corrections(
            self.temp.path(),
            &crate::support::typed(&self.ext()),
            &self.value(),
            &structure::Axes::default(),
        )
        .unwrap()
    }
    fn complete(&self) -> Value {
        let mut value = self.value();
        let ext = self.ext();
        // These review tests use a deliberate human regrouping, independent of
        // how the native heuristic initially partitions the fixture.
        value["elements"] = json!(ext["sheets"].as_array().unwrap().iter().enumerate().map(|(i,s)|json!({
            "id":format!("sheet-{}",i+1),"kind":"text","sheet":s["name"],"evidence":[],
            "reading":{"method":"human","actor":"fixture-reader","reason":"Read original cells"},
            "cells":s["cells"].as_array().unwrap().iter().map(|c|json!({"id":format!("s{}-{}",i+1,c["address"].as_str().unwrap()),"address":c["address"],"role":"text","headers":[],"text_state":"not_examined"})).collect::<Vec<_>>()
        })).collect::<Vec<_>>());
        for element in value["elements"].as_array_mut().unwrap() {
            element["reading"] =
                json!({"method":"human","actor":"fixture-reader","reason":"Read original cells"});
            let sheet = ext["sheets"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["name"] == element["sheet"])
                .unwrap();
            for cell in element["cells"].as_array_mut().unwrap() {
                let original = sheet["cells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|c| c["address"] == cell["address"])
                    .unwrap();
                cell["role"] = json!("text");
                cell["text_state"] = json!(if (original["value"].is_null()
                    || original["value"] == "")
                    && !original["formula"].is_string()
                {
                    "empty"
                } else {
                    "read"
                });
            }
        }
        self.save(&value);
        value
    }
    fn review(&self) -> anyhow::Result<Value> {
        structure::execute(
            self.temp.path(),
            StructureCommand::Review {
                extraction: self.extraction.clone(),
                structure: self.interpretation.clone(),
                decision: Decision::Accepted,
                actor: "independent-reviewer".into(),
                reason: "Checked source, structure and image evidence".into(),
            },
        )
    }
    fn capture(&self) -> anyhow::Result<specifications::Input> {
        let mut input = specifications::capture(std::slice::from_ref(&self.extraction), None)?;
        structure::apply(
            self.temp.path(),
            std::slice::from_ref(&self.interpretation),
            std::slice::from_ref(&self.extraction),
            &mut input,
        )?;
        Ok(input)
    }
    fn png(&self) {
        // Valid 1x1 PNG; visual quality is a review responsibility, not a hash property.
        let bytes: Vec<u8> = "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082"
            .as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(),16).unwrap()).collect();
        fs::create_dir_all(self.temp.path().join("evidence")).unwrap();
        fs::write(self.temp.path().join("evidence/sheet.png"), bytes).unwrap();
    }
    fn region(&self) -> anyhow::Result<Value> {
        structure::execute(
            self.temp.path(),
            StructureCommand::Region {
                extraction: self.extraction.clone(),
                structure: self.interpretation.clone(),
                element: "sheet-1".into(),
                id: Some("view-1".into()),
                image: "evidence/sheet.png".into(),
                range: Some("A1:XFD1048576".into()),
                bbox: vec![0.0, 0.0, 1.0, 1.0],
            },
        )
    }
}

#[test]
fn interpretation_changes_invalidate_review_and_packets_but_never_write_back() {
    let f = Fixture::new();
    f.store.review("order.xlsx", "test").unwrap();
    let original = fs::read(f.temp.path().join("docs/order.xlsx")).unwrap();
    let before_files: Vec<_> = data::files(&f.store.document("order.xlsx").unwrap())
        .unwrap()
        .into_iter()
        .map(|(p, f)| (p, fs::read(f).unwrap()))
        .collect();
    assert!(f.capture().is_err());
    assert!(f.review().is_err());
    f.complete();
    assert_eq!(f.review().unwrap()["ready"], true);
    let before = f.capture().unwrap();
    let before_export = f.temp.path().join(".arp/cache/export/before.xlsx");
    f.store
        .export("order.xlsx", Some(&before_export), false)
        .unwrap();
    let mut value = f.value();
    value["elements"][0]["kind"] = json!("table");
    f.save(&value);
    assert!(
        !structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &value).unwrap()["ready"]
            .as_bool()
            .unwrap()
    );
    assert!(f.capture().is_err());
    f.review().unwrap();
    let after = f.capture().unwrap();
    assert_eq!(
        serde_json::to_value(&before.sources).unwrap(),
        serde_json::to_value(&after.sources).unwrap()
    );
    assert_ne!(before.revisions, after.revisions);
    let before_packet = semantic::packet(&before, "order.xlsx").unwrap();
    let after_packet = semantic::packet(&after, "order.xlsx").unwrap();
    assert_ne!(before_packet["packet"], after_packet["packet"]);
    let table = after_packet["sources"]["tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["sheet"] == value["elements"][0]["sheet"])
        .unwrap();
    assert_eq!(table["structure"]["elements"][0]["kind"], "table");
    let changes = semantic::changes(&before, &after).unwrap();
    assert_eq!(changes["reextract"], json!(["order.xlsx"]));
    assert_eq!(changes["global_review_required"], true);
    let input_path = f.temp.path().join("input.json");
    fs::write(&input_path, encoded(&serde_json::to_value(&after).unwrap())).unwrap();
    specifications::load_input(&input_path).unwrap();
    let after_export = f.temp.path().join(".arp/cache/export/after.xlsx");
    f.store
        .export("order.xlsx", Some(&after_export), false)
        .unwrap();
    assert_eq!(
        fs::read(before_export).unwrap(),
        fs::read(after_export).unwrap()
    );
    assert_eq!(
        original,
        fs::read(f.temp.path().join("docs/order.xlsx")).unwrap()
    );
    let after_files: Vec<_> = data::files(&f.store.document("order.xlsx").unwrap())
        .unwrap()
        .into_iter()
        .map(|(p, f)| (p, fs::read(f).unwrap()))
        .collect();
    assert_eq!(before_files, after_files);
}

#[test]
fn vision_regions_bind_original_and_image_versions_and_preserve_reading_states() {
    let f = Fixture::new();
    f.complete();
    f.png();
    f.region().unwrap();
    let region = |element: &str, id: Option<&str>| {
        structure::execute(
            f.temp.path(),
            StructureCommand::Region {
                extraction: f.extraction.clone(),
                structure: f.interpretation.clone(),
                element: element.into(),
                id: id.map(str::to_owned),
                image: "evidence/sheet.png".into(),
                range: Some("A1:B2".into()),
                bbox: vec![0.0, 0.0, 1.0, 1.0],
            },
        )
    };
    let refused = |error: anyhow::Error| arp4_cli::data::rejection(&error).cloned().unwrap();
    // The ID of a region that is there is refused with its image; what is
    // no element is refused with the IDs it could be. Neither changes it.
    let before = f.value();
    let taken = refused(region("sheet-1", Some("view-1")).unwrap_err());
    assert_eq!(taken["code"], "region_exists");
    assert_eq!(taken["region"]["image"], "evidence/sheet.png");
    let unknown = refused(region("table", None).unwrap_err());
    assert_eq!(unknown["code"], "target_not_found");
    assert!(
        unknown["accepted"]
            .as_array()
            .unwrap()
            .contains(&json!("sheet-1"))
    );
    assert_eq!(f.value(), before);
    // Without an ID the region takes the element's with the first unused number.
    let added = region("sheet-1", None).unwrap();
    assert_eq!(added["region"], "sheet-1-region-1");
    // The revision an edit after the region names.
    assert_eq!(added["revision"], hash(&encoded(&f.value())));
    assert_eq!(
        region("sheet-1", None).unwrap()["region"],
        "sheet-1-region-2"
    );
    f.save(&before);
    let mut value = f.value();
    value["elements"][0]["reading"] = json!({"method":"vision","actor":"reader","model":"test-model","reason":"Read the referenced image"});
    f.save(&value);
    f.review().unwrap();
    assert!(f.capture().is_ok());
    let ready = f.value();
    for state in ["not_examined", "unreadable"] {
        let mut value = ready.clone();
        value["elements"][0]["cells"][0]["text_state"] = json!(state);
        f.save(&value);
        let remain = f.review().unwrap_err();
        let remain = arp4_cli::data::rejection(&remain).unwrap();
        assert_eq!(remain["code"], "unresolved_remain");
        assert_eq!(remain["unresolved_total"], 1);
        assert!(remain["unresolved"][state].is_object(), "{remain}");
        assert!(f.capture().is_err());
    }
    f.save(&ready);
    let mut bad = ready.clone();
    bad["regions"][0]["bbox"] = json!([0.9, 0.0, 0.5, 1.0]);
    assert!(structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &bad).is_err());
    let mut bad = ready.clone();
    bad["regions"][0]["range"] = json!("XFD1048576");
    assert!(structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &bad).is_err());
    let mut bad = ready.clone();
    bad["regions"][0]["source_sha256"] = json!("0".repeat(64));
    assert!(structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &bad).is_err());
    let mut bytes = fs::read(f.temp.path().join("evidence/sheet.png")).unwrap();
    bytes.push(0);
    fs::write(f.temp.path().join("evidence/sheet.png"), bytes).unwrap();
    assert!(f.capture().is_err());
    f.png();
    fs::write(f.temp.path().join("docs/order.xlsx"), b"changed original").unwrap();
    assert!(f.capture().is_err());
}

#[test]
fn headers_preserve_multiple_levels_and_reject_cycles_missing_cells_and_false_empty() {
    let f = Fixture::new();
    let mut value = f.complete();
    let cells = value["elements"][0]["cells"].as_array_mut().unwrap();
    assert!(cells.len() >= 3);
    cells[0]["role"] = json!("column_header");
    cells[1]["role"] = json!("column_header");
    let top = cells[0]["id"].clone();
    let sub = cells[1]["id"].clone();
    cells[1]["headers"] = json!([top]);
    cells[2]["headers"] = json!([top, sub]);
    f.save(&value);
    f.review().unwrap();
    let input = f.capture().unwrap();
    let packet = semantic::packet(&input, "order.xlsx").unwrap();
    let table = packet["sources"]["tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["sheet"] == value["elements"][0]["sheet"])
        .unwrap();
    assert_eq!(
        table["structure"]["elements"][0]["cells"][2]["headers"],
        json!([top, sub])
    );
    let refused = |bad: &serde_json::Value, reason: &str| {
        let error =
            structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), bad).unwrap_err();
        assert!(format!("{error:#}").contains(reason), "{error:#}");
    };
    let mut bad = value.clone();
    bad["elements"][0]["cells"][0]["headers"] = json!([sub]);
    refused(&bad, "cyclic header relationship");
    let mut bad = value.clone();
    bad["elements"][0]["cells"][2]["headers"] = json!(["missing"]);
    refused(&bad, "header must reference a cell in the same element");
    let mut bad = value.clone();
    let own = bad["elements"][0]["cells"][2]["id"].clone();
    bad["elements"][0]["cells"][2]["headers"] = json!([own]);
    refused(&bad, "header target is not a header");
    let mut bad = value.clone();
    let mut copy = bad["elements"][0]["cells"][2].clone();
    copy["id"] = json!("copy-of-a-cell");
    bad["elements"][0]["cells"]
        .as_array_mut()
        .unwrap()
        .push(copy);
    refused(&bad, "cell belongs to multiple elements");
    let mut bad = value.clone();
    bad["elements"][0]["cells"][0]["id"] = sub.clone();
    refused(
        &bad,
        &format!("duplicate element/cell ID: {}", sub.as_str().unwrap()),
    );
    let mut bad = value.clone();
    let element = bad["elements"][0]["id"].clone();
    bad["elements"][0]["cells"][2]["id"] = element.clone();
    refused(
        &bad,
        &format!("duplicate element/cell ID: {}", element.as_str().unwrap()),
    );
    let mut bad = value.clone();
    bad["elements"][0]["cells"].as_array_mut().unwrap().pop();
    refused(&bad, "structure omits original cell");
    let mut bad = value.clone();
    bad["elements"][0]["cells"][0]["text_state"] = json!("empty");
    refused(&bad, "empty cell contains original content");
    let mut bad = value.clone();
    bad["elements"][0]["cells"][0]["text"] = json!("invented OCR quote");
    assert!(structure::validate(f.temp.path(), &crate::support::typed(&f.ext()), &bad).is_err());
}

#[test]
fn a_moved_document_keeps_the_review_of_its_structure() {
    let f = Fixture::new();
    f.complete();
    f.review().unwrap();
    let reviewed = f.value();
    f.store
        .save_structure("order.xlsx", &reviewed, false)
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(f.temp.path())
        .args([
            "move",
            "order.xlsx",
            "orders/注文.xlsx",
            "--actor",
            "tester",
            "--reason",
            "renamed",
        ])
        .output()
        .unwrap();
    let moved: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{moved}");
    assert_eq!(moved["moved"][0]["structure_review"], "kept", "{moved}");
    let (structure, report) = f.store.structure("orders/注文.xlsx", false).unwrap();
    let structure = structure.to_value();
    assert_eq!(structure["document"], "orders/注文.xlsx");
    assert_eq!(structure["source"]["path"], "docs/orders/注文.xlsx");
    assert_eq!(structure["review"]["status"], "accepted", "{report}");
    assert_eq!(
        structure["review"]["content_hash"],
        structure::json_content_hash(&structure)
    );
    assert_eq!(structure["elements"], reviewed["elements"]);
}

#[test]
fn structure_save_removes_only_a_successfully_saved_managed_view() {
    let f = Fixture::new();
    let expected = f.complete();
    let managed = f.temp.path().join(".arp/work/structure/order.xlsx.yml");
    fs::create_dir_all(managed.parent().unwrap()).unwrap();
    fs::copy(&f.interpretation, &managed).unwrap();
    let save = |input: &Path| {
        Command::new(env!("CARGO_BIN_EXE_arp4"))
            .args(["documents", "structure-save", "order.xlsx", "--root"])
            .arg(f.temp.path())
            .arg("--input")
            .arg(input)
            .output()
            .unwrap()
    };

    let saved = save(&managed);
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stderr)
    );
    assert!(!managed.exists());
    assert!(!managed.parent().unwrap().exists());
    assert!(f.temp.path().join(".arp").exists());
    assert_eq!(
        f.store.structure("order.xlsx", false).unwrap().0.to_value(),
        expected
    );

    let saved = save(&f.interpretation);
    assert!(saved.status.success());
    assert!(f.interpretation.exists());

    let mut invalid = expected;
    invalid["source"]["sha256"] = json!("wrong source");
    document_fixture::write(&managed, &invalid).unwrap();
    assert!(!save(&managed).status.success());
    assert!(managed.exists());
}

#[test]
fn edited_structure_view_roundtrips_split_merge_and_cell_interpretation() {
    let f = Fixture::new();
    let original = fs::read(f.temp.path().join("docs/order.xlsx")).unwrap();
    let mut initial = f.complete();
    initial["elements"][0]["cells"][0]["text_state"] = json!("not_examined");
    f.store
        .save_structure("order.xlsx", &initial, false)
        .unwrap();
    let managed = f.temp.path().join(".arp/work/structure/order.xlsx.yml");
    fs::create_dir_all(managed.parent().unwrap()).unwrap();
    let run = |command: &str| {
        let mut process = Command::new(env!("CARGO_BIN_EXE_arp4"));
        match command {
            "read" => {
                process
                    .args(["documents", "structure-read", "order.xlsx", "--root"])
                    .arg(f.temp.path())
                    .arg("--out")
                    .arg(&managed);
            }
            "check" | "review" => {
                process
                    .args(["spec", "structure", "--root"])
                    .arg(f.temp.path())
                    .arg(command)
                    .arg("--extraction")
                    .arg(&f.extraction)
                    .arg("--structure")
                    .arg(&managed);
                if command == "review" {
                    process.args([
                        "--decision",
                        "accepted",
                        "--actor",
                        "scenario-reviewer",
                        "--reason",
                        "Checked the edited grouping and original cells",
                    ]);
                }
            }
            "save" => {
                process
                    .args(["documents", "structure-save", "order.xlsx", "--root"])
                    .arg(f.temp.path())
                    .arg("--input")
                    .arg(&managed);
            }
            _ => unreachable!(),
        }
        let output = process.output().unwrap();
        assert!(
            output.status.success(),
            "{command}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };

    run("read");
    let mut split = document_fixture::read(&managed, None).unwrap();
    let cells = split["elements"][0]["cells"].as_array_mut().unwrap();
    assert!(cells.len() >= 4);
    assert_eq!(cells[0]["text_state"], "not_examined");
    let detached = cells.pop().unwrap();
    cells[0]["role"] = json!("column_header");
    cells[0]["text_state"] = json!("read");
    cells[1]["role"] = json!("column_header");
    let top = cells[0]["id"].clone();
    let sub = cells[1]["id"].clone();
    cells[1]["headers"] = json!([top]);
    cells[2]["role"] = json!("data");
    cells[2]["headers"] = json!([top, sub]);
    split["elements"][0]["kind"] = json!("table");
    let mut separated = split["elements"][0].clone();
    separated["id"] = json!("separated-note");
    separated["kind"] = json!("text");
    separated["cells"] = json!([detached]);
    split["elements"].as_array_mut().unwrap().push(separated);
    split["review"] = json!({"status":"pending"});
    document_fixture::write(&managed, &split).unwrap();
    run("check");
    run("review");
    let reviewed_split = document_fixture::read(&managed, None).unwrap();
    run("save");
    assert!(!managed.exists());
    assert_eq!(
        f.store.structure("order.xlsx", false).unwrap().0.to_value(),
        reviewed_split
    );
    run("read");
    assert_eq!(
        document_fixture::read(&managed, None).unwrap(),
        reviewed_split
    );

    let mut merged = document_fixture::read(&managed, None).unwrap();
    let separated = merged["elements"].as_array_mut().unwrap().pop().unwrap();
    merged["elements"][0]["cells"]
        .as_array_mut()
        .unwrap()
        .push(separated["cells"][0].clone());
    merged["elements"][0]["kind"] = json!("text");
    merged["review"] = json!({"status":"pending"});
    document_fixture::write(&managed, &merged).unwrap();
    run("check");
    run("review");
    let reviewed_merge = document_fixture::read(&managed, None).unwrap();
    run("save");
    assert_eq!(
        f.store.structure("order.xlsx", false).unwrap().0.to_value(),
        reviewed_merge
    );
    assert_eq!(
        reviewed_merge["elements"].as_array().unwrap().len(),
        reviewed_split["elements"].as_array().unwrap().len() - 1
    );
    assert_eq!(
        fs::read(f.temp.path().join("docs/order.xlsx")).unwrap(),
        original
    );
}

#[test]
fn cli_exposes_verified_images_and_captures_reviewed_interpretations() {
    let f = Fixture::new();
    f.complete();
    f.png();
    f.region().unwrap();
    f.review().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "structure", "--root"])
        .arg(f.temp.path())
        .args(["read", "--extraction"])
        .arg(&f.extraction)
        .arg("--structure")
        .arg(&f.interpretation)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["ok"], true);
    let image = &result["image_paths"][0];
    assert!(image.get("sha256").is_none());
    assert_eq!(
        image["id"],
        format!("region-{}", image["region"].as_str().unwrap())
    );
    assert_eq!(
        fs::read(image["path"].as_str().unwrap()).unwrap(),
        fs::read(f.temp.path().join("evidence/sheet.png")).unwrap()
    );
    let captured = f.temp.path().join("captured.json");
    let missing_structure = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "capture", "--extraction"])
        .arg(&f.extraction)
        .arg("--out")
        .arg(&captured)
        .output()
        .unwrap();
    assert!(!missing_structure.status.success());
    assert!(!captured.exists());
    let saved = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "structure-save", "order.xlsx", "--root"])
        .arg(f.temp.path())
        .arg("--input")
        .arg(&f.interpretation)
        .output()
        .unwrap();
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stdout)
    );
    let view = f.temp.path().join("derived-structure.yml");
    let loaded = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "structure-read", "order.xlsx", "--root"])
        .arg(f.temp.path())
        .arg("--out")
        .arg(&view)
        .output()
        .unwrap();
    assert!(
        loaded.status.success(),
        "{}",
        String::from_utf8_lossy(&loaded.stdout)
    );
    assert_eq!(document_fixture::read(&view, None).unwrap(), f.value());
    f.store.review("order.xlsx", "reviewer").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "capture", "--root"])
        .arg(f.temp.path())
        .arg("--extraction")
        .arg(&f.extraction)
        .args(["--document", "order.xlsx"])
        .arg("--out")
        .arg(&captured)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        specifications::load_input(&captured)
            .unwrap()
            .structures
            .contains_key("order.xlsx")
    );
    let mut captured_value = document_fixture::read(&captured, None).unwrap();
    assert!(
        captured_value["structure_requirements"]["order.xlsx"]
            .as_array()
            .unwrap()
            .contains(&json!("table"))
    );
    let mut missing_requirements = captured_value.clone();
    missing_requirements
        .as_object_mut()
        .unwrap()
        .remove("structure_requirements");
    fs::write(&captured, encoded(&missing_requirements)).unwrap();
    assert!(specifications::load_input(&captured).is_err());
    captured_value["structures"]["order.xlsx"]["elements"][0]["kind"] = json!("table");
    fs::write(&captured, encoded(&captured_value)).unwrap();
    assert!(specifications::load_input(&captured).is_err());
}
