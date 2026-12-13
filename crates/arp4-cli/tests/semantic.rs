use arp4_cli::{
    data::{encoded, hash},
    semantic, specifications as spec,
};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn input(text: &str) -> spec::Input {
    serde_json::from_value(json!({"schema_version":1,"structure_requirements":{"doc":[]},"revisions":{"doc":"a".repeat(64)},"warnings":[],
        "sources":[{"id":hash(&encoded(&json!(["doc","/sheets/0/cells/0/value"]))),"document":"doc","location":"/sheets/0/cells/0/value","text":text,
        "context":{"sheet":"表","cell":"A1","row":1,"column":1,"number_format":"General"}}],
        "merges":{"doc":{"表":["A1:B1"]}}})).unwrap()
}

#[test]
fn exclusions_reject_overlap_before_assembly_and_preserve_unicode_ranges() {
    let input = input("★上限5回");
    let mut response = reply(&input);
    response["exclusions"] =
        json!([{"evidence":{"source":"s1","quote":"★"},"reason":"decorative"}]);
    let errors = arp4_cli::semantic_contract::diagnostics(&input, &response).unwrap();
    let error = errors
        .iter()
        .find(|e| e["code"] == "excluded_span_overlap")
        .unwrap();
    assert_eq!(error["document"], "doc");
    assert_eq!(error["path"], "/exclusions/0/evidence");
    assert_eq!(error["conflicting_item"], "doc/lock");
    assert_eq!(error["span"]["start"], 0);
    assert_eq!(error["span"]["end"], 1);
    // An implicit quantity basis also counts as evidence.
    response["items"][0]["evidence"] = json!([]);
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .iter()
            .any(|e| e["code"] == "excluded_span_overlap")
    );
    response["items"][0]["value"]["basis"] = json!({"source":"s1","quote":"上限5回"});
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    // Adjacent ranges are valid, duplicate exclusions are not.
    response["items"] = json!([]);
    response["exclusions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"evidence":{"source":"s1","quote":"上限5回"},"reason":"reference"}));
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    response["exclusions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"evidence":{"source":"s1","quote":"★"},"reason":"duplicate"}));
    let errors = arp4_cli::semantic_contract::diagnostics(&input, &response).unwrap();
    assert_eq!(errors[0]["conflicting_path"], "/exclusions/0/evidence");
}

#[test]
fn equal_source_aliases_in_different_documents_do_not_overlap() {
    let mut input = input("上限5回");
    let mut other: spec::Source =
        serde_json::from_value(serde_json::to_value(&input.sources[0]).unwrap()).unwrap();
    other.document = "other".into();
    other.id = hash(&encoded(&json!([other.document, other.location])));
    input.revisions.insert("other".into(), "b".repeat(64));
    input.structure_requirements.insert("other".into(), vec![]);
    input.sources.push(other);
    let first = reply(&input);
    let second = json!({"packet":semantic::packet(&input,"other").unwrap()["packet"],
        "document":"other","modules":{},"items":[],"exclusions":[{"evidence":"s1","reason":"reference"}],"open_issues":[]});
    for response in [&first, &second] {
        assert!(
            arp4_cli::semantic_contract::diagnostics(&input, response)
                .unwrap()
                .is_empty()
        );
    }
    let (model, _, _) = semantic::assemble(
        &input,
        vec![
            serde_json::from_value(first).unwrap(),
            serde_json::from_value(second).unwrap(),
        ],
        "test",
    )
    .unwrap();
    assert!(spec::assess(&input, &model).is_ok());
}

#[test]
fn classification_errors_do_not_hide_citation_or_condition_errors() {
    let input = input("上限5回");
    let mut response = reply(&input);
    response["modules"] = json!({});
    response["items"][0]["classification"]["related"] = json!(["absent", "lock"]);
    response["items"][0]["condition"] =
        json!({"basis":"stated","text":"invented","evidence":["s1"]});
    let errors = arp4_cli::semantic_contract::diagnostics(&input, &response).unwrap();
    for message in [
        "unknown module",
        "unknown or self relationship: absent",
        "unknown or self relationship: lock",
        "condition must match an exact source quote",
        // The bare source ID quotes the whole source; the message tells
        // the selector quoting part of it.
        "Its evidence quotes \"上限5回\", not the condition text; a bare source ID",
    ] {
        assert!(
            errors
                .iter()
                .any(|e| e["message"].as_str().unwrap_or("").contains(message)),
            "{errors:?}"
        );
    }
    response["items"][0]["evidence"] = json!(["s999"]);
    let errors = arp4_cli::semantic_contract::diagnostics(&input, &response).unwrap();
    assert!(errors.len() >= 4, "{errors:?}");
}

#[test]
fn batched_diagnostics_retain_all_item_errors_and_do_not_adopt_findings() {
    let input = input("上限5回");
    let mut response = reply(&input);
    let item = response["items"][0].clone();
    response["items"] = json!([item, item, item]);
    for (index, item) in response["items"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        item["key"] = json!(format!("item{index}"));
    }
    // Conflicting/duplicate claims are assembly findings, not malformed items.
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    response["items"][0]["condition"] =
        json!({"basis":"stated","text":"invented","evidence":["s1"]});
    response["items"][1]["value"]["unit_basis"] = json!({"source":"s1","quote":"上限"});
    response["items"][2]["evidence"] = json!(["s999"]);
    let errors = arp4_cli::semantic_contract::diagnostics(&input, &response).unwrap();
    for index in 0..3 {
        assert!(
            errors
                .iter()
                .any(|e| e["path"] == format!("/items/{index}")),
            "{errors:?}"
        );
    }
}

#[test]
fn relationship_contract_distinguishes_missing_empty_and_null() {
    let input = input("上限5回");
    for field in ["requirements", "related"] {
        let mut response = reply(&input);
        response["items"][0]["classification"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(
            arp4_cli::semantic_contract::diagnostics(&input, &response)
                .unwrap()
                .is_empty()
        );
        response["items"][0]["classification"][field] = json!([]);
        assert!(
            arp4_cli::semantic_contract::diagnostics(&input, &response)
                .unwrap()
                .is_empty()
        );
        response["items"][0]["classification"][field] = Value::Null;
        assert!(
            arp4_cli::semantic_contract::diagnostics(&input, &response)
                .unwrap()
                .iter()
                .any(|e| e["code"] == "schema_violation")
        );
    }
}

#[test]
#[ignore = "set ARP4_REPLAY_ROOT to a saved workflow; reads artifacts only, no provider"]
fn replay_saved_extractions_without_provider() {
    let root =
        std::path::PathBuf::from(std::env::var_os("ARP4_REPLAY_ROOT").expect("ARP4_REPLAY_ROOT"));
    let state_bytes = fs::read(root.join("state.json")).unwrap();
    let state: Value = serde_json::from_slice(&state_bytes).unwrap();
    let object = |digest: &Value| -> Value {
        let digest = digest.as_str().unwrap();
        let bytes = fs::read(root.join(format!("objects/{digest}.json"))).unwrap();
        assert_eq!(hash(&bytes), digest);
        serde_json::from_slice(&bytes).unwrap()
    };
    let input: spec::Input = serde_json::from_value(object(&state["input"])).unwrap();
    let start = std::time::Instant::now();
    let mut count = 0;
    for digest in state["replies"].as_object().unwrap().values() {
        let response = object(digest);
        let errors = arp4_cli::semantic_contract::diagnostics(&input, &response).unwrap();
        assert!(errors.is_empty(), "{}: {errors:?}", response["document"]);
        count += response["items"].as_array().unwrap().len();
    }
    eprintln!(
        "offline replay: {count} items, {} sources, {:?}",
        input.sources.len(),
        start.elapsed()
    );
    assert_eq!(fs::read(root.join("state.json")).unwrap(), state_bytes);
}

#[test]
fn composed_conditions_preserve_fragments_and_require_independent_review() {
    let mut input = input("機密区分高");
    let mut second = serde_json::to_value(&input.sources[0]).unwrap();
    second["id"] = json!(hash(b"second-condition-cell"));
    second["location"] = json!("/sheets/0/cells/1/value");
    second["context"]["cell"] = json!("B1");
    second["context"]["column"] = json!(2);
    second["text"] = json!("社外持ち出し禁止");
    input.sources.push(serde_json::from_value(second).unwrap());
    let mut response = reply(&input);
    response["items"][0]["value"] = json!({"kind":"text","text":"禁止"});
    response["items"][0]["evidence"] = json!(["s1", "s2"]);
    response["items"][0]["condition"] = json!({"basis":"composed","text":"機密区分高の資料を社外へ持ち出す場合","operator":"all","evidence":["s1",{"source":"s2","quote":"社外持ち出し"}],"reason":"行見出しと動作欄を組み合わせた適用条件"});
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    let (model, catalog, _) = assemble(&input, response.clone());
    assert!(!spec::assess(&input, &model).unwrap().ready);
    let packet = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    assert!(
        packet["items"][0]["review_risk"]["signals"]
            .as_array()
            .unwrap()
            .contains(&json!("composed_condition_requires_interpretation_review"))
    );
    assert_eq!(
        packet["items"][0]["condition"]["evidence"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    response["items"][0]["condition"]["evidence"][1]["quote"] = json!("invented condition");
    assert!(
        !arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    response["items"][0]["condition"]["evidence"] = json!(["s1"]);
    assert!(
        !arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
}
fn reply(input: &spec::Input) -> Value {
    json!({"packet":semantic::packet(input,"doc").unwrap()["packet"],"document":"doc","modules":{"login":"ログイン"},"open_issues":[],"exclusions":[],"items":[{
        "key":"lock","name":"失敗上限","section":"process","subject":"ログイン","property":"失敗上限","condition":{"basis":"unspecified"},
        "value":{"kind":"quantity","amount":5,"unit":"回","comparison":"lte","interpretation":{"kind":"canonical"},"semantics":"scalar","basis":"s1"},
        "statement":"失敗上限は5回","verification":"上限が5回であることを照合","evidence":["s1"],
        "classification":{"category":"specification","module":"login","requirements":[],"related":[],"reason":"具体的な境界。目的の要件は未記載"}}]})
}

#[test]
fn minimal_reply_unions_evidence_and_generates_only_a_mechanical_statement() {
    let input = input("上限5回");
    let mut response = reply(&input);
    response["items"][0]
        .as_object_mut()
        .unwrap()
        .remove("statement");
    response["items"][0]
        .as_object_mut()
        .unwrap()
        .remove("verification");
    response["items"][0]["classification"]
        .as_object_mut()
        .unwrap()
        .remove("reason");
    response["items"][0]["evidence"] = json!([]);
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    let (model, catalog, _) = semantic::assemble(
        &input,
        vec![serde_json::from_value(response.clone()).unwrap()],
        "test",
    )
    .unwrap();
    assert_eq!(model.items[0].evidence.len(), 1);
    assert_eq!(model.items[0].evidence[0].quote, "上限5回");
    assert!(model.items[0].statement.contains("ログイン"));
    assert!(catalog.entries["doc/lock"].reason.is_none());
    assert!(!spec::assess(&input, &model).unwrap().ready);
    // Duplicate references normalize identically, but missing or invented evidence fails.
    response["items"][0]["evidence"] = json!(["s1"]);
    let (explicit, _, _) = semantic::assemble(
        &input,
        vec![serde_json::from_value(response.clone()).unwrap()],
        "test",
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&explicit).unwrap(),
        serde_json::to_value(&model).unwrap()
    );
    response["items"][0]["evidence"] = json!([]);
    response["items"][0]["value"] = json!({"kind":"text","text":"enabled"});
    assert!(
        !arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    response["items"][0]["value"] = json!({"kind":"quantity","amount":5,"unit":"回","comparison":"lte","interpretation":{"kind":"canonical"},"basis":{"source":"s1","quote":"invented"}});
    assert!(
        !arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn concise_extraction_preserves_absence_without_inventing_rationales_or_tests() {
    let input = input("上限5回");
    let mut response = reply(&input);
    response["items"][0]
        .as_object_mut()
        .unwrap()
        .remove("verification");
    for field in ["reason", "requirements", "related"] {
        response["items"][0]["classification"]
            .as_object_mut()
            .unwrap()
            .remove(field);
    }
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    let (model, catalog, _) = assemble(&input, response.clone());
    assert!(model.items[0].verification.is_none());
    assert!(catalog.entries["doc/lock"].reason.is_none());
    let json_model = serde_json::to_value(&model).unwrap();
    assert!(
        arp4_cli::semantic_contract::errors(&spec::schema(), &json_model)
            .unwrap()
            .is_empty()
    );
    assert!(!spec::assess(&input, &model).unwrap().ready);
    assert!(
        spec::render(&input, &model, true)
            .unwrap()
            .contains("未記載（検証済みを意味しない）")
    );
    for field in ["verification", "reason"] {
        let mut invalid = response.clone();
        if field == "reason" {
            invalid["items"][0]["classification"][field] = json!("");
        } else {
            invalid["items"][0][field] = json!("");
        }
        assert!(
            !arp4_cli::semantic_contract::diagnostics(&input, &invalid)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn original_tables_preserve_cells_and_reject_interpreted_or_partial_claims() {
    let mut input = input("実績（件）");
    input.merges.clear();
    for (cell, row, column, text) in [
        ("B1", 1, 2, "備考"),
        ("A2", 2, 1, "1,234"),
        ("B2", 2, 2, "例外|注記\n未確定"),
    ] {
        let location = format!("/sheets/0/cells/{cell}/value");
        input.sources.push(serde_json::from_value(json!({"id":hash(&encoded(&json!(["doc",location]))),"document":"doc","location":location,"text":text,
            "context":{"sheet":"表","cell":cell,"row":row,"column":column,"number_format":"General"}})).unwrap());
    }
    let mut response = reply(&input);
    response["items"][0]["classification"] = json!({"category":"observation","module":"login"});
    response["items"][0]["value"] =
        json!({"kind":"table","title":[],"description":[],"cells":["s1"],"notes":[]});
    response["items"][0]["statement"] = json!("原資料の実績表");
    response["items"][0]["evidence"] = json!([]);
    response["items"][0]["value"]["cells"] = json!(["s1", "s2", "s3", "s4"]);
    response["items"][0]
        .as_object_mut()
        .unwrap()
        .remove("verification");
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    let (model, catalog, _) = assemble(&input, response.clone());
    let report = spec::assess(&input, &model).unwrap();
    assert!(
        report
            .issues
            .iter()
            .all(|i| i["code"] == "missing_semantic_audit")
    );
    assert!(!report.ready);
    let model_json = serde_json::to_value(&model).unwrap();
    assert!(
        arp4_cli::semantic_contract::errors(&spec::schema(), &model_json)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        model_json["items"][0]["value"]["cells"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let rendered = spec::render(&input, &model, true).unwrap();
    assert!(rendered.contains("| 行 | 列1 | 列2 |"));
    assert!(rendered.contains("| 2 | 1,234 | 例外\\|注記<br>未確定 |"));
    let packet = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    assert_eq!(packet["items"][0]["value"]["cells"][0]["source"], "s1");
    for category in ["observation", "estimate", "reference"] {
        let mut valid = response.clone();
        valid["items"][0]["classification"]["category"] = json!(category);
        assert!(
            arp4_cli::semantic_contract::diagnostics(&input, &valid)
                .unwrap()
                .is_empty()
        );
        let (model, _, _) = assemble(&input, valid);
        assert!(spec::assess(&input, &model).is_ok());
        assert!(
            arp4_cli::semantic_contract::errors(
                &spec::schema(),
                &serde_json::to_value(model).unwrap()
            )
            .unwrap()
            .is_empty()
        );
    }
    for category in ["requirement", "specification"] {
        let mut invalid = response.clone();
        invalid["items"][0]["classification"]["category"] = json!(category);
        assert!(
            !arp4_cli::semantic_contract::diagnostics(&input, &invalid)
                .unwrap()
                .is_empty()
        );
    }
    let mut invalid = response.clone();
    invalid["items"][0]["value"]["cells"][0] = json!({"source":"s1","quote":"実績"});
    assert!(
        !arp4_cli::semantic_contract::diagnostics(&input, &invalid)
            .unwrap()
            .is_empty()
    );
    let mut invalid_model = model_json;
    invalid_model["items"][0]["value"]["cells"][0]["quote"] = json!("改ざん");
    assert!(spec::assess(&input, &serde_json::from_value(invalid_model).unwrap()).is_err());
    input.sources[1].context.as_mut().unwrap().sheet = "別シート".into();
    response["packet"] = semantic::packet(&input, "doc").unwrap()["packet"].clone();
    assert!(
        !arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
}
#[test]
fn table_parts_preserve_context_outside_grid_through_review_and_registry() {
    let mut input = input("部門別の課題");
    input.merges.clear();
    for (cell, row, column, text) in [
        ("A2", 2, 1, "検索では必要な情報に辿り着けない。"),
        ("A4", 4, 1, "No"),
        ("B4", 4, 2, "現状の課題"),
        ("A5", 5, 1, "1"),
        ("B5", 5, 2, "過去事例を探す時間が掛かる"),
        ("A7", 7, 1, "注記|対象部門のみ\n暫定"),
        ("A9", 9, 1, "追加の背景資料"),
    ] {
        let location = format!("/sheets/0/cells/{cell}/value");
        input.sources.push(serde_json::from_value(json!({"id":hash(&encoded(&json!(["doc",location]))),"document":"doc","location":location,"text":text,
            "context":{"sheet":"表","cell":cell,"row":row,"column":column,"number_format":"General"}})).unwrap());
    }
    let mut response = reply(&input);
    response["items"][0]["classification"] = json!({"category":"observation","module":"login"});
    response["items"][0]["value"] = json!({"kind":"table","title":["s1"],"description":["s2"],"cells":["s3","s4","s5","s6"],"notes":["s7"]});
    response["items"][0]["evidence"] = json!(["s8"]);
    response["items"][0]
        .as_object_mut()
        .unwrap()
        .remove("statement");
    assert!(
        arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
    let (model, mut catalog, plan) = assemble(&input, response.clone());
    assert_eq!(model.items[0].evidence.len(), 8);
    let packet = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    for (field, alias) in [
        ("title", "s1"),
        ("description", "s2"),
        ("cells", "s3"),
        ("notes", "s7"),
    ] {
        assert_eq!(packet["items"][0]["value"][field][0]["source"], alias);
    }
    fn check_render(markdown: &str) {
        let title = markdown.find("部門別の課題").unwrap();
        let description = markdown.find("検索では必要な情報に辿り着けない。").unwrap();
        let body = markdown.find("| 4 | No | 現状の課題 |").unwrap();
        let note = markdown.find("注記\\|対象部門のみ<br>暫定").unwrap();
        assert!(title < description && description < body && body < note);
        for row in [1, 2, 7, 9] {
            assert!(
                !markdown
                    .lines()
                    .any(|line| line.starts_with(&format!("| {row} |")))
            );
        }
        assert!(!markdown[title..note].contains("追加の背景資料"));
    }
    check_render(&spec::render(&input, &model, true).unwrap());
    let mut review_responses = reviews(&input, &model, &catalog);
    let mut review = serde_json::to_value(&review_responses[0]).unwrap();
    review["audits"][0]["sources"] = json!(["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8"]);
    review_responses[0] = serde_json::from_value(review).unwrap();
    let model =
        semantic::apply_reviews(&input, model, &catalog, review_responses, "reviewer").unwrap();
    let expected_value = serde_json::to_value(&model.items[0].value).unwrap();
    let (model, ledger) =
        arp4_cli::specification_ids::assign(model, serde_json::from_value(plan).unwrap(), None)
            .unwrap();
    semantic::remap_catalog(&mut catalog, &ledger.history.last().unwrap().aliases).unwrap();
    let registry = arp4_cli::registry::import(
        serde_json::from_value(serde_json::to_value(&input).unwrap()).unwrap(),
        model,
        ledger,
        catalog,
        "test".into(),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let registry_path = temp.path().join("registry");
    arp4_cli::registry::save(&registry, &registry_path).unwrap();
    let registry = arp4_cli::registry::load(&registry_path).unwrap();
    assert_eq!(
        serde_json::to_value(&registry.entries["OBS-000001"].value).unwrap(),
        expected_value
    );
    let output = temp.path().join("rendered");
    arp4_cli::registry::render(&registry, &output).unwrap();
    check_render(&fs::read_to_string(output.join("modules/login.md")).unwrap());

    for (field, invalid) in [
        ("title", json!(["s3"])),
        ("description", json!([{"source":"s2","quote":"検索"}])),
        ("notes", json!(["s7", "s7"])),
        ("cells", json!([])),
    ] {
        let mut invalid_response = response.clone();
        invalid_response["items"][0]["value"][field] = invalid;
        assert!(
            !arp4_cli::semantic_contract::diagnostics(&input, &invalid_response)
                .unwrap()
                .is_empty(),
            "{field}"
        );
    }
    let mut invalid_response = response.clone();
    invalid_response["items"][0]["value"] = json!({"kind":"table"});
    assert!(
        !arp4_cli::semantic_contract::diagnostics(&input, &invalid_response)
            .unwrap()
            .is_empty()
    );
    input.sources[6].context.as_mut().unwrap().sheet = "別シート".into();
    response["packet"] = semantic::packet(&input, "doc").unwrap()["packet"].clone();
    assert!(
        !arp4_cli::semantic_contract::diagnostics(&input, &response)
            .unwrap()
            .is_empty()
    );
}

fn assemble(
    input: &spec::Input,
    reply: Value,
) -> (spec::Model, arp4_cli::registry::Catalog, Value) {
    semantic::assemble(
        input,
        vec![serde_json::from_value(reply).unwrap()],
        "test-author",
    )
    .unwrap()
}

#[test]
fn tables_roundtrip_through_canonical_registry_and_keep_missing_fields() {
    for (category, prefix) in [
        ("reference", "REF"),
        ("estimate", "EST"),
        ("observation", "OBS"),
    ] {
        let input = input("記録値 1,234 件");
        let mut response = reply(&input);
        response["items"][0]["classification"] = json!({"category":category,"module":"login"});
        response["items"][0]["value"] =
            json!({"kind":"table","title":[],"description":[],"cells":["s1"],"notes":[]});
        response["items"][0]
            .as_object_mut()
            .unwrap()
            .remove("verification");
        let (model, mut catalog, plan) = assemble(&input, response);
        let review_responses = reviews(&input, &model, &catalog);
        let model = semantic::apply_reviews(
            &input,
            model,
            &catalog,
            review_responses,
            "fixture-reviewer",
        )
        .unwrap();
        let (model, ledger) =
            arp4_cli::specification_ids::assign(model, serde_json::from_value(plan).unwrap(), None)
                .unwrap();
        semantic::remap_catalog(&mut catalog, &ledger.history.last().unwrap().aliases).unwrap();
        let registry =
            arp4_cli::registry::import(input, model, ledger, catalog, "test".into()).unwrap();
        let record = &registry.entries[&format!("{prefix}-000001")];
        assert_eq!(serde_json::to_value(&record.category).unwrap(), category);
        assert!(record.rationale.is_none());
        assert!(record.verification.is_none());
        let temp = tempfile::tempdir().unwrap();
        let registry_path = temp.path().join("registry");
        arp4_cli::registry::save(&registry, &registry_path).unwrap();
        let registry = arp4_cli::registry::load(&registry_path).unwrap();
        let output = temp.path().join("rendered");
        arp4_cli::registry::render(&registry, &output).unwrap();
        let markdown = fs::read_to_string(output.join("modules/login.md")).unwrap();
        assert!(markdown.contains("| 1 | 記録値 1,234 件 |"));
        assert!(
            fs::read_to_string(output.join("evidence/login.md"))
                .unwrap()
                .contains("未記載")
        );
    }
}
fn reviews(
    input: &spec::Input,
    model: &spec::Model,
    catalog: &arp4_cli::registry::Catalog,
) -> Vec<semantic::Review> {
    [Some("doc"),None].into_iter().map(|doc| serde_json::from_value(json!({
        "packet":semantic::review_packet(input,model,catalog,doc).unwrap()["packet"],"document":doc,
        "audits":if doc.is_some() {json!([{"sources":["s1"],"rationale":"失敗上限の境界と全原文を照合"}])}else{json!([])},"findings":[]})).unwrap()).collect()
}

#[test]
fn review_plan_does_not_turn_omitted_sources_into_audits_or_hide_findings() {
    let input = input("上限5回");
    let (model, catalog, _) = assemble(&input, reply(&input));
    let global = reviews(&input, &model, &catalog).pop().unwrap();
    let mut partial =
        semantic::apply_reviews(&input, model, &catalog, vec![global], "reviewer").unwrap();
    assert!(!spec::assess(&input, &partial).unwrap().ready);
    partial
        .review
        .as_mut()
        .unwrap()
        .plan
        .omitted_sources
        .insert(
            input.sources[0].id.clone(),
            "Explicit limited review budget".into(),
        );
    let report = spec::assess(&input, &partial).unwrap();
    assert!(report.ready);
    assert_eq!(report.coverage["audited_sources"], 0);
    assert_eq!(report.coverage["omitted_review_sources"], 1);
    assert_eq!(report.coverage["matrix"][0]["audited"], false);
    assert!(
        spec::render(&input, &partial, false)
            .unwrap()
            .contains("Explicit limited review budget")
    );
    partial
        .review
        .as_mut()
        .unwrap()
        .findings
        .push(json!({"message":"Unresolved ambiguity","items":[],"action":"manual_triage"}));
    assert!(!spec::assess(&input, &partial).unwrap().ready);
    partial.review.as_mut().unwrap().findings.clear();
    partial
        .review
        .as_mut()
        .unwrap()
        .plan
        .omitted_sources
        .insert(input.sources[0].id.clone(), " ".into());
    assert!(spec::assess(&input, &partial).is_err());
    partial
        .review
        .as_mut()
        .unwrap()
        .plan
        .omitted_sources
        .clear();
    partial
        .review
        .as_mut()
        .unwrap()
        .plan
        .omitted_sources
        .insert("f".repeat(64), "unknown".into());
    assert!(spec::assess(&input, &partial).is_err());
}

#[test]
fn repeated_claims_keep_both_sources_and_exclude_only_non_substantive_spans() {
    let mut input = input("上限5回");
    let mut second = serde_json::to_value(&input.sources[0]).unwrap();
    second["id"] = json!(hash(b"second-source"));
    second["location"] = json!("/sheets/0/cells/1/value");
    second["context"]["row"] = json!(2);
    second["context"]["cell"] = json!("A2");
    second["text"] = json!("上限5回 ★");
    input.sources.push(serde_json::from_value(second).unwrap());
    let mut response = reply(&input);
    response["items"][0]["evidence"] = json!(["s1", {"source":"s2","quote":"上限5回"}]);
    response["exclusions"] = json!([{"evidence":{"source":"s2","quote":"★"},"reason":"Decoration without a design claim"}]);
    let (model, catalog, _) = assemble(&input, response);
    assert_eq!(model.items.len(), 1);
    assert_eq!(model.items[0].evidence.len(), 2);
    let report = spec::assess(&input, &model).unwrap();
    assert_eq!(report.coverage["fully_covered_sources"], 2);
    assert_eq!(report.coverage["audited_sources"], 0);
    let mut replies = reviews(&input, &model, &catalog);
    let mut remainder: semantic::Review =
        serde_json::from_value(serde_json::to_value(&replies[0]).unwrap()).unwrap();
    remainder.audits[0].sources = vec!["s2".into()];
    let model = semantic::apply_reviews(
        &input,
        model,
        &catalog,
        std::mem::take(&mut replies),
        "first-reviewer",
    )
    .unwrap();
    assert!(!spec::assess(&input, &model).unwrap().ready);
    let model =
        semantic::apply_reviews(&input, model, &catalog, vec![remainder], "second-reviewer")
            .unwrap();
    assert!(spec::assess(&input, &model).unwrap().ready);
    assert_eq!(model.audits[0].reviewer, "first-reviewer");
    assert_eq!(model.audits[1].reviewer, "second-reviewer");
    let mut finding = reviews(&input, &model, &catalog).remove(0);
    finding.findings.push(
        serde_json::from_value(
            json!({"message":"Check both occurrences","items":[],"action":"review"}),
        )
        .unwrap(),
    );
    let model =
        semantic::apply_reviews(&input, model, &catalog, vec![finding], "reviewer").unwrap();
    let partial = reviews(&input, &model, &catalog).remove(0);
    let model =
        semantic::apply_reviews(&input, model, &catalog, vec![partial], "reviewer").unwrap();
    assert!(!spec::assess(&input, &model).unwrap().ready);
    let mut complete = reviews(&input, &model, &catalog).remove(0);
    complete.audits[0].sources.push("s2".into());
    let model =
        semantic::apply_reviews(&input, model, &catalog, vec![complete], "reviewer").unwrap();
    assert!(spec::assess(&input, &model).unwrap().ready);
}

#[test]
fn saved_review_is_invalidated_after_model_or_catalog_changes() {
    let input = input("上限5回");
    let (model, mut catalog, _) = assemble(&input, reply(&input));
    let replies = reviews(&input, &model, &catalog);
    let mut reviewed =
        semantic::apply_reviews(&input, model, &catalog, replies, "reviewer").unwrap();
    reviewed.items[0].statement = "Changed statement".into();
    assert!(!spec::assess(&input, &reviewed).unwrap().ready);
    let updated = semantic::apply_reviews(&input, reviewed, &catalog, vec![], "reviewer").unwrap();
    assert!(updated.audits.is_empty());
    assert!(!updated.review.as_ref().unwrap().global);
    let replies = reviews(&input, &updated, &catalog);
    let reviewed = semantic::apply_reviews(&input, updated, &catalog, replies, "reviewer").unwrap();
    catalog.entries.get_mut("doc/lock").unwrap().reason = Some("Changed classification".into());
    let updated = semantic::apply_reviews(&input, reviewed, &catalog, vec![], "reviewer").unwrap();
    assert!(updated.audits.is_empty());
    assert!(!spec::assess(&input, &updated).unwrap().ready);
}

#[test]
fn extraction_warnings_only_invalidate_their_document_or_global_scope() {
    let mut input = input("上限5回");
    input.revisions.insert("other".into(), "b".repeat(64));
    input.structure_requirements.insert("other".into(), vec![]);
    let original = semantic::packet(&input, "doc").unwrap();
    input.warnings.push("other: inspect drawing".into());
    assert_eq!(semantic::packet(&input, "doc").unwrap(), original);
    input.warnings.push("doc: inspect drawing".into());
    assert_ne!(semantic::packet(&input, "doc").unwrap(), original);
    input.warnings = vec!["unscoped warning".into()];
    assert_ne!(semantic::packet(&input, "doc").unwrap(), original);
}

#[test]
fn review_packets_expose_deterministic_risk_and_evidence_clusters() {
    let input = input("上限5回");
    let (model, catalog, _) = assemble(&input, reply(&input));
    let packet = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    assert_eq!(packet["risk_summary"]["medium"], 1);
    assert_eq!(packet["risk_summary"]["low"], Value::Null);
    assert_eq!(packet["evidence_clusters"].as_array().unwrap().len(), 1);
    assert_eq!(
        packet["items"][0]["review_risk"]["purpose"],
        "triage_hint_not_approval"
    );
    assert!(packet["items"][0]["evidence_cluster"].as_str().is_some());
    assert_eq!(packet["evidence_clusters"][0]["items"], json!(["doc/lock"]));
}

#[test]
fn evidence_clusters_include_separate_quantity_unit_sources() {
    let mut input = input("上限5回");
    let mut unit_source = serde_json::to_value(&input.sources[0]).unwrap();
    unit_source["id"] = json!(hash(b"unit-source"));
    unit_source["location"] = json!("/sheets/0/cells/1/value");
    unit_source["text"] = json!("回");
    unit_source["context"]["row"] = json!(2);
    unit_source["context"]["cell"] = json!("A2");
    input
        .sources
        .push(serde_json::from_value(unit_source).unwrap());
    let (model, catalog, _) = assemble(&input, reply(&input));
    let mut model = serde_json::to_value(model).unwrap();
    model["items"][0]["value"]["unit_basis"] =
        json!({"source":input.sources[1].id,"start":0,"end":1,"quote":"回"});
    let unit_basis = model["items"][0]["value"]["unit_basis"].clone();
    model["items"][0]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(unit_basis);
    let model = serde_json::from_value(model).unwrap();
    let packet = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    assert_eq!(
        packet["evidence_clusters"][0]["sources"],
        json!(["s1", "s2"])
    );
}

#[test]
fn explicit_review_regions_bind_shared_context_and_reject_overlapping_aliases() {
    let mut input = input("上限5回");
    let mut note = serde_json::to_value(&input.sources[0]).unwrap();
    note["id"] = json!(hash(b"note"));
    note["text"] = json!("共通の注記");
    note["context"]["row"] = json!(2);
    note["context"]["cell"] = json!("A2");
    input.sources.push(serde_json::from_value(note).unwrap());
    let (mut model, catalog, _) = assemble(&input, reply(&input));
    let scope = semantic::ReviewScope {
        sources: vec!["s1".into()],
        context: vec!["s2".into()],
    };
    let before =
        semantic::review_packet_selected(&input, &model, &catalog, Some("doc"), None, Some(&scope))
            .unwrap();
    assert_eq!(before["sources"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(before["context_sources"]["rows"][0][0], "s2");
    input.sources[1].text = "変更された共通注記".into();
    model.input_hash = hash(&encoded(&serde_json::to_value(&input).unwrap()));
    assert_ne!(
        semantic::review_packet_selected(&input, &model, &catalog, Some("doc"), None, Some(&scope))
            .unwrap(),
        before
    );
    for invalid in [
        semantic::ReviewScope {
            sources: vec!["s1".into()],
            context: vec!["s1".into()],
        },
        semantic::ReviewScope {
            sources: vec!["s99".into()],
            context: vec![],
        },
        semantic::ReviewScope {
            sources: vec![],
            context: vec!["s2".into()],
        },
    ] {
        assert!(
            semantic::review_packet_selected(
                &input,
                &model,
                &catalog,
                Some("doc"),
                None,
                Some(&invalid)
            )
            .is_err()
        );
    }
}

#[test]
fn sheet_reviews_reuse_only_unchanged_dependencies_and_enforce_audit_scope() {
    let mut input = input("上限5回");
    input.sources[0].context.as_mut().unwrap().sheet = "A".into();
    let mut second = serde_json::to_value(&input.sources[0]).unwrap();
    second["id"] = json!(hash(b"second-sheet"));
    second["context"]["sheet"] = json!("B");
    input.sources.push(serde_json::from_value(second).unwrap());
    let mut reply = reply(&input);
    let mut item = reply["items"][0].clone();
    item["key"] = json!("second");
    item["subject"] = json!("other subject");
    item["evidence"] = json!(["s2"]);
    item["value"]["basis"] = json!("s2");
    reply["items"].as_array_mut().unwrap().push(item);
    let (mut model, mut catalog, _) = assemble(&input, reply);
    let a =
        semantic::review_packet_scoped(&input, &model, &catalog, Some("doc"), Some("A")).unwrap();
    let b =
        semantic::review_packet_scoped(&input, &model, &catalog, Some("doc"), Some("B")).unwrap();
    assert_eq!(a["sources"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(b["sources"]["rows"][0][0], "s2");
    let global = semantic::review_packet(&input, &model, &catalog, None).unwrap();
    model.items[1].statement = "changed second claim".into();
    assert_eq!(
        semantic::review_packet_scoped(&input, &model, &catalog, Some("doc"), Some("A")).unwrap(),
        a
    );
    assert_ne!(
        semantic::review_packet_scoped(&input, &model, &catalog, Some("doc"), Some("B")).unwrap(),
        b
    );
    assert_ne!(
        semantic::review_packet(&input, &model, &catalog, None).unwrap(),
        global
    );
    catalog
        .entries
        .get_mut("doc/lock")
        .unwrap()
        .related
        .push("doc/second".into());
    let linked =
        semantic::review_packet_scoped(&input, &model, &catalog, Some("doc"), Some("A")).unwrap();
    assert_eq!(linked["external_sources"][0]["ref"], "doc/s2");
    model.items[1].statement = "changed dependency".into();
    assert_ne!(
        semantic::review_packet_scoped(&input, &model, &catalog, Some("doc"), Some("A")).unwrap(),
        linked
    );
    let make_reviews = || -> Vec<semantic::Review> {
        [(Some("A"), "s1"), (Some("B"), "s2"), (None, "")].into_iter().map(|(sheet, alias)| {
            let document = sheet.map(|_| "doc");
            let packet = semantic::review_packet_scoped(&input, &model, &catalog, document, sheet).unwrap();
            serde_json::from_value(json!({"packet":packet["packet"],"document":document,"sheet":sheet,
                "audits":if sheet.is_some() {json!([{"sources":[alias],"rationale":"Checked complete sheet and dependencies"}])}else{json!([])},
                "findings":[]})).unwrap()
        }).collect()
    };
    let copy_model = || serde_json::from_value(serde_json::to_value(&model).unwrap()).unwrap();
    let reviewed =
        semantic::apply_reviews(&input, copy_model(), &catalog, make_reviews(), "reviewer")
            .unwrap();
    assert!(spec::assess(&input, &reviewed).unwrap().ready);
    let mut invalid = make_reviews();
    invalid[0].audits[0].sources = vec!["s2".into()];
    assert!(semantic::apply_reviews(&input, copy_model(), &catalog, invalid, "reviewer").is_err());
    let mut missing = make_reviews();
    missing.remove(1);
    let partial =
        semantic::apply_reviews(&input, copy_model(), &catalog, missing, "reviewer").unwrap();
    assert!(!spec::assess(&input, &partial).unwrap().ready);
    let remaining = make_reviews().remove(1);
    let completed = semantic::apply_reviews(
        &input,
        partial,
        &catalog,
        vec![remaining],
        "second-reviewer",
    )
    .unwrap();
    assert!(spec::assess(&input, &completed).unwrap().ready);
    let mut stale = make_reviews();
    stale[0].packet = a["packet"].as_str().unwrap().into();
    assert!(semantic::apply_reviews(&input, copy_model(), &catalog, stale, "reviewer").is_err());
    assert!(semantic::review_packet_scoped(&input, &model, &catalog, None, Some("A")).is_err());
}

#[test]
fn diagnostics_route_repairs_separately_from_reviews_and_validator_support() {
    let input = input("上限5回");
    let (mut model, _, _) = assemble(&input, reply(&input));
    model.items[0].condition = spec::Condition::Assumed {
        text: "invented".into(),
        reason: "test".into(),
    };
    let report = spec::assess(&input, &model).unwrap();
    let issue = report
        .issues
        .iter()
        .find(|i| i["code"] == "assumed_condition")
        .unwrap();
    assert_eq!(issue["repair"]["action"], "field_repair");
    assert_eq!(issue["repair"]["items"], json!(["doc/lock"]));
    assert_eq!(issue["repair"]["documents"], json!(["doc"]));
    assert_eq!(
        report
            .issues
            .iter()
            .find(|i| i["code"] == "missing_semantic_audit")
            .unwrap()["repair"]["action"],
        "review"
    );
    let input = self::input("3〜5回");
    let (model, _, _) = assemble(&input, reply(&input));
    assert_eq!(
        spec::assess(&input, &model)
            .unwrap()
            .issues
            .iter()
            .find(|i| i["code"] == "unsupported_quantity_expression")
            .unwrap()["repair"]["action"],
        "validator_support"
    );
}

#[test]
fn compact_review_is_lossless_including_null_and_missing_fields() {
    fn decode(value: &Value, spans: &[Value]) -> Value {
        match value {
            Value::Object(o) if o.len() == 1 && o.contains_key("span_ref") => {
                let row = &spans[o["span_ref"].as_u64().unwrap() as usize];
                json!({"source":row[0],"start":row[1],"end":row[2],"quote":row[3]})
            }
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), decode(v, spans)))
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(|v| decode(v, spans)).collect()),
            _ => value.clone(),
        }
    }
    let input = input("上限5回");
    let (model, catalog, _) = assemble(&input, reply(&input));
    let packet = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    for heterogeneous in [false, true] {
        let mut original = packet.clone();
        if heterogeneous {
            original["items"]
                .as_array_mut()
                .unwrap()
                .push(json!({"optional":null}));
        }
        let mut packed = semantic::compact_review(&original);
        let spans = packed
            .as_object_mut()
            .unwrap()
            .remove("span_table")
            .unwrap();
        packed.as_object_mut().unwrap().remove("encoding");
        if packed["items"].is_object() {
            let columns = packed["items"]["columns"].as_array().unwrap();
            packed["items"] = Value::Array(
                packed["items"]["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| {
                        Value::Object(
                            columns
                                .iter()
                                .zip(row.as_array().unwrap())
                                .map(|(k, v)| (k.as_str().unwrap().into(), v.clone()))
                                .collect(),
                        )
                    })
                    .collect(),
            );
        }
        assert_eq!(decode(&packed, spans["rows"].as_array().unwrap()), original);
    }
}

#[test]
fn review_dependencies_isolate_local_issues_but_include_relationship_targets() {
    let mut input = input("上限5回");
    let mut other = serde_json::to_value(&input.sources[0]).unwrap();
    other["id"] = json!(hash(b"other-source"));
    other["document"] = json!("other");
    input.sources.push(serde_json::from_value(other).unwrap());
    input.revisions.insert("other".into(), "b".repeat(64));
    input.structure_requirements.insert("other".into(), vec![]);
    let other_merges = || [("表".into(), vec!["A1:B1".into()])].into();
    input.merges.insert("other".into(), other_merges());
    let first = reply(&input);
    let mut second = first.clone();
    second["document"] = json!("other");
    second["packet"] = semantic::packet(&input, "other").unwrap()["packet"].clone();
    second["open_issues"] = json!(["other-local issue"]);
    let (mut model, mut catalog, _) = semantic::assemble(
        &input,
        vec![
            serde_json::from_value(first).unwrap(),
            serde_json::from_value(second).unwrap(),
        ],
        "test",
    )
    .unwrap();
    let original = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    let global = semantic::review_packet(&input, &model, &catalog, None).unwrap();
    catalog.open_issues.push("new other issue".into());
    catalog
        .open_issue_documents
        .insert("new other issue".into(), ["other".into()].into());
    assert_eq!(
        semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap(),
        original
    );
    assert_ne!(
        semantic::review_packet(&input, &model, &catalog, None).unwrap(),
        global
    );
    catalog.open_issues.push("global issue".into());
    assert!(semantic::review_packet(&input, &model, &catalog, Some("doc")).is_err());
    catalog
        .open_issue_documents
        .insert("global issue".into(), Default::default());
    assert_ne!(
        semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap(),
        original
    );
    catalog
        .entries
        .get_mut("doc/lock")
        .unwrap()
        .related
        .push("other/lock".into());
    let linked = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    assert_eq!(linked["relationship_targets"].as_array().unwrap().len(), 1);
    assert_eq!(
        linked["relationship_targets"][0]["item"]["evidence"][0]["source"],
        "other/s1"
    );
    assert_eq!(linked["external_sources"][0]["ref"], "other/s1");
    input.merges.remove("other");
    model.input_hash = hash(&encoded(&serde_json::to_value(&input).unwrap()));
    assert_ne!(
        semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap(),
        linked
    );
    input.merges.insert("other".into(), other_merges());
    model.input_hash = hash(&encoded(&serde_json::to_value(&input).unwrap()));
    model
        .items
        .iter_mut()
        .find(|i| i.id == "other/lock")
        .unwrap()
        .statement = "changed target".into();
    assert_ne!(
        semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap(),
        linked
    );
}

#[test]
fn deterministic_expansion_preserves_evidence_and_requires_real_reviews() {
    let input = input("上限5回");
    let (model, catalog, plan) = assemble(&input, reply(&input));
    assert!(model.audits.is_empty());
    assert!(!spec::assess(&input, &model).unwrap().ready);
    assert_eq!(model.items[0].evidence[0].end, 4);
    assert_eq!(model.items[0].evidence[0].source, input.sources[0].id);
    let review = reviews(&input, &model, &catalog);
    let reviewed =
        semantic::apply_reviews(&input, model, &catalog, review, "independent-test").unwrap();
    assert!(spec::assess(&input, &reviewed).unwrap().ready);
    let (assigned, ledger) =
        arp4_cli::specification_ids::assign(reviewed, serde_json::from_value(plan).unwrap(), None)
            .unwrap();
    let mut catalog = catalog;
    semantic::remap_catalog(&mut catalog, &ledger.history[0].aliases).unwrap();
    let registry =
        arp4_cli::registry::import(input, assigned, ledger, catalog, "example".into()).unwrap();
    assert_eq!(registry.entries.len(), 1);
    assert!(
        registry
            .entries
            .values()
            .all(|e| e.status == arp4_cli::registry::Status::Proposed)
    );
}

#[test]
fn exact_unicode_and_overlapping_occurrences_are_resolved_without_guessing() {
    let input = input("😀あああ");
    let mut value = reply(&input);
    value["items"][0]["value"] = json!({"kind":"text","text":"ああ"});
    value["items"][0]["evidence"] = json!([{"source":"s1","quote":"ああ"}]);
    assert!(
        semantic::assemble(
            &input,
            vec![serde_json::from_value(value.clone()).unwrap()],
            "author"
        )
        .is_err()
    );
    value["items"][0]["evidence"][0]["occurrence"] = json!(2);
    let (model, _, _) = assemble(&input, value.clone());
    assert_eq!(
        (
            model.items[0].evidence[0].start,
            model.items[0].evidence[0].end
        ),
        (2, 4)
    );
    assert!(model.exclusions.is_empty());
    assert!(!spec::assess(&input, &model).unwrap().ready); // omitted emoji/character never auto-excluded
    value["items"][0]["evidence"][0]["quote"] = json!("存在しない");
    assert!(
        semantic::assemble(
            &input,
            vec![serde_json::from_value(value).unwrap()],
            "author"
        )
        .is_err()
    );
}

#[test]
fn stale_replies_unknown_refs_and_structural_cheating_are_rejected() {
    let mut input = input("上限5回");
    let value = reply(&input);
    input.sources[0].text = "上限6回".into();
    assert!(
        semantic::assemble(
            &input,
            vec![serde_json::from_value(value).unwrap()],
            "author"
        )
        .is_err()
    );
    for (field, replacement) in [
        ("id", json!("SPEC-000001")),
        ("evidence", json!(["s2"])),
        ("unexpected", json!(true)),
    ] {
        let mut value = reply(&input);
        value["items"][0][field] = replacement;
        assert!(
            semantic::assemble(
                &input,
                vec![serde_json::from_value(value).unwrap()],
                "author"
            )
            .is_err()
        );
    }
    assert!(semantic::assemble(&input, vec![], "author").is_err());
}

#[test]
fn review_findings_and_missing_coverage_save_but_block_readiness() {
    let input = input("上限5回");
    for mode in 0..4 {
        let (model, mut catalog, _) = assemble(&input, reply(&input));
        let mut review = reviews(&input, &model, &catalog);
        match mode {
            0 => {
                review.pop();
            }
            1 => review[0].findings.push(
                serde_json::from_value(json!({
                    "message":"境界が不一致","items":["doc/lock"],"action":"field_repair"
                }))
                .unwrap(),
            ),
            2 => catalog.entries.get_mut("doc/lock").unwrap().reason = Some("changed".into()),
            _ => review[0].audits.clear(),
        }
        let result = semantic::apply_reviews(&input, model, &catalog, review, "test");
        if mode == 2 {
            assert!(result.is_err());
        } else {
            assert!(!spec::assess(&input, &result.unwrap()).unwrap().ready);
        }
    }
}

#[test]
fn packets_keep_all_text_and_table_context_without_long_source_ids() {
    let input = input("上限5回😀");
    let packet = semantic::packet(&input, "doc").unwrap();
    assert_eq!(packet["sources"]["rows"][0][4], input.sources[0].text);
    assert_eq!(packet["sources"]["rows"][0][2], "A1");
    assert_eq!(packet["sources"]["tables"][0]["merges"], json!(["A1:B1"]));
    assert!(!packet.to_string().contains(&input.sources[0].id));
    let mut changed: spec::Input =
        serde_json::from_value(serde_json::to_value(&input).unwrap()).unwrap();
    changed.revisions.insert("unrelated".into(), "b".repeat(64));
    changed
        .structure_requirements
        .insert("unrelated".into(), vec![]);
    assert_eq!(semantic::packet(&changed, "doc").unwrap(), packet);
    changed.merges.clear();
    assert_ne!(semantic::packet(&changed, "doc").unwrap(), packet);
}

#[test]
fn cross_document_evidence_is_quoted_and_changes_do_not_invalidate_unrelated_packets() {
    let mut input = input("上限5回");
    let mut second: spec::Source =
        serde_json::from_value(serde_json::to_value(&input.sources[0]).unwrap()).unwrap();
    second.document = "other".into();
    second.id = hash(&encoded(&json!([second.document, second.location])));
    input.revisions.insert("other".into(), "b".repeat(64));
    input.structure_requirements.insert("other".into(), vec![]);
    input.sources.push(second);
    let other = json!({"packet":semantic::packet(&input,"other").unwrap()["packet"],"document":"other","modules":{},"items":[],"exclusions":[],"open_issues":[]});
    let mut value = reply(&input);
    value["items"][0]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(json!({"source":"other/s1","quote":"上限5回"}));
    let (model, catalog, _) = semantic::assemble(
        &input,
        vec![
            serde_json::from_value(value.clone()).unwrap(),
            serde_json::from_value(other.clone()).unwrap(),
        ],
        "author",
    )
    .unwrap();
    let packet = semantic::review_packet(&input, &model, &catalog, Some("doc")).unwrap();
    assert_eq!(packet["external_sources"][0]["text"], "上限5回");
    value["items"][0]["evidence"][1] = json!("other/s1");
    assert!(
        semantic::assemble(
            &input,
            vec![
                serde_json::from_value(value).unwrap(),
                serde_json::from_value(other).unwrap()
            ],
            "author"
        )
        .is_err()
    );
    let mut after: spec::Input =
        serde_json::from_value(serde_json::to_value(&input).unwrap()).unwrap();
    after.sources[1].text = "上限6回".into();
    let plan = semantic::changes(&input, &after).unwrap();
    assert_eq!(plan["reextract"], json!(["other"]));
    assert_eq!(plan["reusable"], json!(["doc"]));
    assert_eq!(plan["global_review_required"], true);
}

#[test]
fn cli_pipeline_reaches_registry_without_model_authored_offsets_or_persistent_ids() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    arp4_cli::project::init(root, "docs").unwrap();
    let input = input("上限5回");
    fs::write(
        root.join("input.json"),
        encoded(&serde_json::to_value(&input).unwrap()),
    )
    .unwrap();
    fs::write(root.join("reply.json"), encoded(&reply(&input))).unwrap();
    let cli = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    cli(&[
        "spec",
        "semantic",
        "packet",
        "--input",
        "input.json",
        "--document",
        "doc",
        "--out",
        "task.md",
    ]);
    cli(&[
        "spec",
        "semantic",
        "assemble",
        "--input",
        "input.json",
        "--reply",
        "reply.json",
        "--actor",
        "test",
        "--out",
        "assembled",
    ]);
    let model = spec::load_model(&root.join("assembled/model.json")).unwrap();
    let catalog =
        serde_json::from_slice(&fs::read(root.join("assembled/catalog.json")).unwrap()).unwrap();
    // Fixture represents independent review responses, not production synthetic audits.
    for (name, document) in [("doc", Some("doc")), ("global", None)] {
        let packet = semantic::review_packet(&input, &model, &catalog, document).unwrap();
        fs::write(root.join(format!("{name}.json")),encoded(&json!({"packet":packet["packet"],"document":document,"audits":if document.is_some(){json!([{"sources":["s1"],"rationale":"test boundary review"}])}else{json!([])},"findings":[]}))).unwrap();
    }
    cli(&[
        "spec",
        "semantic",
        "review-apply",
        "--input",
        "input.json",
        "--model",
        "assembled/model.json",
        "--catalog",
        "assembled/catalog.json",
        "--review",
        "doc.json",
        "global.json",
        "--reviewer",
        "independent-test",
        "--out",
        "reviewed.json",
    ]);
    // A conflicting bundle must fail before creating the canonical revision.
    fs::create_dir(root.join("conflict")).unwrap();
    fs::write(root.join("conflict/model.json"), b"existing user content").unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(root)
        .args([
            "spec",
            "semantic",
            "finalize",
            "--input",
            "input.json",
            "--model",
            "reviewed.json",
            "--catalog",
            "assembled/catalog.json",
            "--plan",
            "assembled/identity-plan.json",
            "--out",
            "conflict",
            "--registry",
            "--project",
            "test",
        ])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(!root.join("rejected-registry").exists());
    assert_eq!(
        fs::read(root.join("conflict/model.json")).unwrap(),
        b"existing user content"
    );
    cli(&[
        "spec",
        "semantic",
        "finalize",
        "--input",
        "input.json",
        "--model",
        "reviewed.json",
        "--catalog",
        "assembled/catalog.json",
        "--plan",
        "assembled/identity-plan.json",
        "--out",
        "final",
        "--registry",
        "--project",
        "test",
    ]);
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join(".arp/registry/registry.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["project"], "test");
    cli(&[
        "spec",
        "registry",
        "preflight",
        "--input",
        "input.json",
        "--model",
        "final/model.json",
        "--catalog",
        "final/catalog.json",
        "--project",
        "test",
    ]);
    // A preflight that is not ready fails as spec check does.
    let refused = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(root)
        .args([
            "spec",
            "registry",
            "preflight",
            "--input",
            "input.json",
            "--model",
            "final/model.json",
            "--catalog",
            "final/catalog.json",
            "--project",
            "",
        ])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let reply: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["ready"], false, "{reply}");
    cli(&["spec", "registry", "render"]);
    assert!(root.join(".arp/cache/registry/README.md").exists());
}
