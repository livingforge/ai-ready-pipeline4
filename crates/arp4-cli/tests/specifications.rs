use arp4_cli::{
    data::{encoded, hash, read},
    specifications::*,
};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn fixture() -> (Input, Value) {
    let location = "/sheets/0/cells/0/value";
    let source = hash(&encoded(&json!(["doc", location])));
    let input: Input = serde_json::from_value(json!({"schema_version":1,"structure_requirements":{"doc":[]},"revisions":{"doc":"a".repeat(64)},"sources":[{"id":source,"document":"doc","location":location,"text":"上限5回😀"}],"warnings":["図形未抽出"]})).unwrap();
    let model = json!({"schema_version":1,"input_hash":hash(&encoded(&serde_json::to_value(&input).unwrap())),"items":[{
        "id":"S1","kind":"specification","subject":"ログイン","property":"失敗上限","condition":{"basis":"unspecified"},"value":{"kind":"quantity","amount":5,"unit":"回","comparison":"lte","interpretation":{"kind":"canonical"},"basis":{"source":source,"start":0,"end":4,"quote":"上限5回"}},"statement":"5回失敗でロック","verification":"4回で許可、5回でロック","requirements":[],"evidence":[{"source":source,"start":0,"end":5,"quote":"上限5回😀"}]
    }],"exclusions":[],"audits":[{"source":source,"reviewer":"test-reviewer","rationale":"S1 の境界値と原文を照合"}],"decisions":[]});
    (input, model)
}
fn model(value: Value) -> Model {
    serde_json::from_value(value).unwrap()
}

fn repeated_validation_fixture(count: usize, conflicts: bool) -> (Input, Model) {
    let (mut input, mut value) = fixture();
    input.sources[0].text = if conflicts {
        "文😀".to_owned()
    } else {
        "文😀".repeat(count * 10)
    };
    value["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&input).unwrap())));
    let mut items = Vec::new();
    let mut decisions = Vec::new();
    for group in 0..count {
        for choice in 0..if conflicts { 2 } else { 1 } {
            let mut item = value["items"][0].clone();
            item["id"] = json!(format!("S{group}-{choice}"));
            item["subject"] = json!(format!("subject-{group}"));
            item["property"] = json!("rule");
            item["statement"] = json!("rule");
            item["verification"] = json!("review");
            item["value"] =
                json!({"kind":"text","text":if choice == 0 { "alpha" } else { "beta" }});
            item["evidence"] =
                json!([{"source":input.sources[0].id,"start":0,"end":2,"quote":"文😀"}]);
            items.push(item);
        }
        if conflicts {
            decisions.push(json!({"candidates":[format!("S{group}-0"),format!("S{group}-1")],"selected":format!("S{group}-0"),"reviewer":"owner","rationale":"approved"}));
        }
    }
    value["items"] = json!(items);
    value["decisions"] = json!(decisions);
    (input, model(value))
}

#[test]
#[ignore = "manual specification identity assignment performance measurement"]
fn measure_identity_assignment() {
    for count in [1_000, 4_000, 16_000] {
        let (_, mut model) = repeated_validation_fixture(count, false);
        for item in &mut model.items {
            item.name = Some(item.id.clone());
        }
        let value = serde_json::to_value(model).unwrap();
        let actions: serde_json::Map<String, Value> = value["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["id"].as_str().unwrap().to_owned(),
                    json!({"action":"new","reason":"bench"}),
                )
            })
            .collect();
        let plan = json!({"reviewer":"bench","items":actions});
        let mut times = vec![];
        let mut digest = String::new();
        for _ in 0..5 {
            let model = serde_json::from_value(value.clone()).unwrap();
            let plan = serde_json::from_value(plan.clone()).unwrap();
            let start = std::time::Instant::now();
            let (assigned, ledger) =
                arp4_cli::specification_ids::assign(model, plan, None).unwrap();
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(assigned.items.len(), count);
            digest = hash(&encoded(&json!([assigned, ledger])));
        }
        times.sort_by(f64::total_cmp);
        eprintln!(
            "identity_assignment count={count} median_ms={:.3} sha256={digest}",
            times[2]
        );
    }
}

#[test]
#[ignore = "manual specification validation performance measurement"]
fn measure_repeated_validation() {
    use std::time::Instant;

    for conflicts in [false, true] {
        for count in [500, 2_000] {
            let (input, model) = repeated_validation_fixture(count, conflicts);
            assess(&input, &model).unwrap();
            let mut durations = Vec::new();
            for _ in 0..5 {
                let start = Instant::now();
                let report = assess(&input, &model).unwrap();
                assert!(
                    !report
                        .issues
                        .iter()
                        .any(|issue| issue["code"] == "conflict")
                );
                durations.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            durations.sort_by(f64::total_cmp);
            eprintln!(
                "repeated_validation conflicts={conflicts} count={count} median_ms={:.3}",
                durations[2]
            );
        }
    }
}

#[test]
#[ignore = "manual specification render performance measurement"]
fn measure_render_lookups() {
    use std::time::Instant;
    for conflicts in [false, true] {
        for count in [500, 2_000] {
            let (mut input, mut model) = repeated_validation_fixture(count, conflicts);
            if !conflicts {
                input.sources.clear();
                model.audits.clear();
                for (index, item) in model.items.iter_mut().enumerate() {
                    let id = hash(index.to_string().as_bytes());
                    input.sources.push(Source {
                        id: id.clone(),
                        document: "doc".into(),
                        location: format!("/cell/{index}"),
                        text: "文😀".into(),
                        context: None,
                    });
                    item.evidence[0].source = id;
                }
                model.input_hash = hash(&encoded(&serde_json::to_value(&input).unwrap()));
            }
            let expected = render(&input, &model, true).unwrap();
            let mut durations = Vec::new();
            for _ in 0..5 {
                let start = Instant::now();
                let rendered = render(&input, &model, true).unwrap();
                durations.push(start.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(rendered, expected);
            }
            durations.sort_by(f64::total_cmp);
            eprintln!(
                "render_lookups conflicts={conflicts} count={count} median_ms={:.3} sha256={}",
                durations[2],
                hash(expected.as_bytes())
            );
        }
    }
}

#[test]
fn rendering_marks_each_rejected_candidate_only() {
    let (input, model) = repeated_validation_fixture(3, true);
    let output = render(&input, &model, false).unwrap();
    assert_eq!(output.matches("（不採用・出典保持）").count(), 3);
    for group in 0..3 {
        assert!(output.contains(&format!("### S{group}\\-0\n")));
        assert!(output.contains(&format!("### S{group}\\-1（不採用・出典保持）")));
    }
}

#[test]
fn decisions_reject_mixed_partial_duplicate_and_nonconflicting_groups() {
    let (input, valid) = repeated_validation_fixture(3, true);
    assert!(assess(&input, &valid).unwrap().ready);
    let value = serde_json::to_value(&valid).unwrap();
    for candidates in [
        json!(["S0-0", "S1-1"]),
        json!(["S0-0", "S0-1", "S1-1"]),
        json!(["S0-0", "S0-1", "S0-1"]),
    ] {
        let mut invalid = value.clone();
        invalid["decisions"][0]["candidates"] = candidates;
        assert!(assess(&input, &model(invalid)).is_err());
    }
    let mut invalid = value.clone();
    let mut third = invalid["items"][0].clone();
    third["id"] = json!("S0-2");
    third["value"]["text"] = json!("gamma");
    invalid["items"].as_array_mut().unwrap().push(third);
    assert!(assess(&input, &model(invalid)).is_err());
    let mut invalid = value.clone();
    invalid["decisions"][0]["candidates"] = json!(["S0-0", "unknown"]);
    invalid["decisions"][0]["selected"] = json!("unknown");
    assert!(assess(&input, &model(invalid)).is_err());
    let mut invalid = value.clone();
    let decision = invalid["decisions"][0].clone();
    invalid["decisions"].as_array_mut().unwrap().push(decision);
    assert!(assess(&input, &model(invalid)).is_err());
    let mut invalid = value;
    invalid["items"][1]["value"] = invalid["items"][0]["value"].clone();
    assert!(assess(&input, &model(invalid)).is_err());
}

#[test]
fn repeated_unicode_spans_keep_source_and_quote_checks() {
    let (mut input, draft) = repeated_validation_fixture(2, false);
    let mut value = serde_json::to_value(draft).unwrap();
    let other = hash(b"other source");
    input.sources.push(Source {
        id: other.clone(),
        document: "doc".into(),
        location: "/other".into(),
        text: "別😀文".into(),
        context: None,
    });
    value["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&input).unwrap())));
    value["items"][1]["evidence"] = json!([
        {"source":input.sources[0].id,"start":1,"end":2,"quote":"😀"},
        {"source":other,"start":0,"end":2,"quote":"別😀"}
    ]);
    assert!(assess(&input, &model(value.clone())).is_ok());
    value["items"][1]["evidence"][1]["quote"] = json!("文😀");
    assert!(
        assess(&input, &model(value))
            .unwrap_err()
            .to_string()
            .contains("evidence quote mismatch")
    );
}

fn quantity_fixture(
    text: &str,
    amount: Value,
    unit: &str,
    comparison: &str,
    semantics: &str,
) -> (Input, Value) {
    let (mut input, mut value) = fixture();
    input.sources[0].text = text.into();
    value["schema_version"] = json!(1);
    value["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&input).unwrap())));
    let span =
        json!({"source":input.sources[0].id,"start":0,"end":text.chars().count(),"quote":text});
    value["items"][0]["evidence"] = json!([span.clone()]);
    value["items"][0]["value"] = json!({"kind":"quantity","amount":amount,"unit":unit,"comparison":comparison,"interpretation":{"kind":"canonical"},"semantics":semantics,"basis":span});
    (input, value)
}

#[test]
fn business_units_compound_units_and_scales_preserve_numeric_checks() {
    for (text, amount, unit) in [
        ("512 トークン", json!(512), "トークン"),
        ("44 円", json!(44), "円"),
        ("2.5 倍", json!(2.5), "倍"),
        ("4KB/チャンク", json!(4), "KB/チャンク"),
        ("32 件/回", json!(32), "件/回"),
        ("1024 次元", json!(1024), "次元"),
        ("200 問", json!(200), "問"),
        ("1 枚", json!(1), "枚"),
        ("3,850 万円", json!(3850), "万円"),
        ("3,850 万円", json!(38500000), "円"),
        ("40 万チャンク", json!(40), "万チャンク"),
        ("40 万チャンク", json!(400000), "チャンク"),
    ] {
        let (input, value) = quantity_fixture(text, amount, unit, "eq", "scalar");
        assert!(
            assess(&input, &model(value.clone())).unwrap().ready,
            "{text}"
        );
        for (field, replacement) in [
            ("amount", json!(99)),
            ("unit", json!("不正")),
            ("comparison", json!("gte")),
            ("semantics", json!("period")),
        ] {
            let mut bad = value.clone();
            bad["items"][0]["value"][field] = replacement;
            assert!(
                !assess(&input, &model(bad)).unwrap().ready,
                "{text}: {field}"
            );
        }
    }
}

#[test]
fn source_bound_opaque_units_and_reviewed_lexical_quantities_are_supported() {
    fn add_unit_basis(input: &mut Input, value: &mut Value, text: &str, unit: &str) {
        let start = text.find(unit).unwrap();
        let start = text[..start].chars().count();
        let span = json!({
            "source": input.sources[0].id,
            "start": start,
            "end": start + unit.chars().count(),
            "quote": unit
        });
        value["items"][0]["value"]["unit_basis"] = span.clone();
        value["items"][0]["evidence"]
            .as_array_mut()
            .unwrap()
            .push(span);
    }

    for (text, amount, unit) in [
        ("5モデル", json!(5), "モデル"),
        ("40問", json!(40), "問"),
        ("40 問", json!(40), "問"),
        ("512トークン", json!(512), "トークン"),
        ("512 トークン", json!(512), "トークン"),
        ("2.5倍", json!(2.5), "倍"),
        ("2.5 倍", json!(2.5), "倍"),
        ("42,000チャンク", json!(42000), "チャンク"),
        ("42,000 チャンク", json!(42000), "チャンク"),
        ("5 モデル", json!(5), "モデル"),
        ("4 バイト", json!(4), "バイト"),
        ("700 文字（平均）", json!(700), "文字"),
    ] {
        let (mut input, mut value) = quantity_fixture(text, amount, unit, "eq", "scalar");
        value["items"][0]["value"]["interpretation"] = json!({"kind":"opaque_unit"});
        if text.contains("平均") {
            value["items"][0]["value"]["semantics"] = json!("mean");
        }
        add_unit_basis(&mut input, &mut value, text, unit);
        assert!(
            assess(&input, &model(value.clone())).unwrap().ready,
            "{text}"
        );

        let mut wrong = value;
        wrong["items"][0]["value"]["amount"] = json!(99);
        assert!(!assess(&input, &model(wrong)).unwrap().ready, "{text}");
    }

    for (text, unit, normalization, semantics) in [
        ("一度だけ", "回", "once", "scalar"),
        ("四半期ごと", "四半期", "quarterly", "period"),
    ] {
        let (input, mut value) = quantity_fixture(text, json!(1), unit, "eq", semantics);
        value["items"][0]["value"]["interpretation"] =
            json!({"kind":"reviewed_lexical", "rule":normalization});
        assert!(
            assess(&input, &model(value.clone())).unwrap().ready,
            "{text}"
        );

        let mut wrong = value;
        wrong["items"][0]["value"]["unit"] = json!("日");
        assert!(!assess(&input, &model(wrong)).unwrap().ready, "{text}");
    }
}

#[test]
fn opaque_quantities_require_unit_evidence_and_reject_unknown_compounds() {
    let (input, mut value) = quantity_fixture("4 バイト", json!(4), "バイト", "eq", "scalar");
    value["items"][0]["value"]["interpretation"] = json!({"kind":"opaque_unit"});
    assert!(assess(&input, &model(value.clone())).is_err());

    let (input, mut value) = quantity_fixture("4 バイト/未知", json!(4), "バイト", "eq", "scalar");
    value["items"][0]["value"]["interpretation"] = json!({"kind":"opaque_unit"});
    let start = "4 バイト/未知".find("バイト").unwrap();
    let start = "4 バイト/未知"[..start].chars().count();
    let span = json!({
        "source": input.sources[0].id,
        "start": start,
        "end": start + "バイト".chars().count(),
        "quote": "バイト"
    });
    value["items"][0]["value"]["unit_basis"] = span.clone();
    value["items"][0]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(span);
    let report = assess(&input, &model(value)).unwrap();
    assert!(
        report
            .issues
            .iter()
            .any(|issue| issue["code"] == "unsupported_quantity_unit")
    );
}

#[test]
fn opaque_and_lexical_quantities_cannot_be_hidden_as_text() {
    for text in ["4 バイト", "一度だけ", "四半期ごと"] {
        let (input, mut value) = quantity_fixture(text, json!(1), "回", "eq", "scalar");
        value["items"][0]["value"] = json!({"kind":"text", "text":text});
        let report = assess(&input, &model(value)).unwrap();
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue["code"] == "quantity_in_text"),
            "{text}"
        );
    }
}

#[test]
fn opaque_unit_boundaries_do_not_accept_partial_numbers_or_units() {
    for (text, amount, unit) in [
        ("40問", json!(4), "0問"),
        ("2.5倍", json!(2), ".5倍"),
        ("4KBps", json!(4), "KB"),
        ("40モデル", json!(40), "デル"),
        ("4バイト/未知", json!(4), "バイト"),
        ("32件ずつ", json!(32), "件"),
    ] {
        let (input, mut value) = quantity_fixture(text, amount, unit, "eq", "scalar");
        let start = text[..text.find(unit).unwrap()].chars().count();
        let span = json!({"source":input.sources[0].id,"start":start,
            "end":start + unit.chars().count(),"quote":unit});
        value["items"][0]["value"]["interpretation"] = json!({"kind":"opaque_unit"});
        value["items"][0]["value"]["unit_basis"] = span.clone();
        value["items"][0]["evidence"]
            .as_array_mut()
            .unwrap()
            .push(span);
        let report = assess(&input, &model(value)).unwrap();
        assert!(
            report.issues.iter().any(|i| matches!(
                i["code"].as_str(),
                Some("unsupported_quantity_unit" | "unsupported_quantity_expression")
            )),
            "{text}: {:?}",
            report.issues
        );
    }
}

#[test]
fn unresolved_quantity_expression_preserves_source_without_faking_a_value() {
    let (input, mut value) = quantity_fixture("三〜五モデル", json!(3), "モデル", "eq", "scalar");
    let span = value["items"][0]["value"]["basis"].clone();
    value["items"][0]["value"] = json!({
        "kind": "quantity_expression",
        "basis": span
    });
    let report = assess(&input, &model(value)).unwrap();
    let issue = report
        .issues
        .iter()
        .find(|issue| issue["code"] == "quantity_interpretation_required")
        .unwrap();
    assert_eq!(issue["repair"]["action"], "manual_triage");
    assert!(!report.ready);
}

#[test]
fn quantity_basis_diagnostics_distinguish_selection_from_unsupported_grammar() {
    for (text, amount, unit, comparison, code, action) in [
        (
            "本文 700 文字",
            json!(700),
            "文字",
            "eq",
            "quantity_basis_mismatch",
            "field_repair",
        ),
        (
            "p95 で 800ms 以内",
            json!(800),
            "ms",
            "lte",
            "quantity_basis_mismatch",
            "field_repair",
        ),
        (
            "総額の 10% を上限",
            json!(10),
            "%",
            "lte",
            "quantity_basis_mismatch",
            "field_repair",
        ),
        (
            "99.5%（平日 8:00-20:00）",
            json!(99.5),
            "%",
            "gte",
            "quantity_basis_mismatch",
            "field_repair",
        ),
        (
            "18 分 → 12 分",
            json!(12),
            "分",
            "eq",
            "ambiguous_quantity_basis",
            "field_repair",
        ),
        (
            "3〜5回",
            json!(5),
            "回",
            "eq",
            "unsupported_quantity_expression",
            "validator_support",
        ),
    ] {
        let (input, value) = quantity_fixture(text, amount, unit, comparison, "scalar");
        let report = assess(&input, &model(value)).unwrap();
        let finding = report
            .issues
            .iter()
            .find(|v| v["code"] == code)
            .unwrap_or_else(|| panic!("{text}: {:?}", report.issues));
        assert_eq!(finding["repair"]["action"], action);
        assert!(
            finding["candidates"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        );
        assert!(finding["message"].is_string());
    }
    for (text, amount, unit, comparison, semantics) in [
        ("5 年", json!(5), "年", "eq", "period"),
        ("12 時間以内", json!(12), "時間", "lte", "period"),
        ("99.5%", json!(99.5), "%", "gte", "scalar"),
    ] {
        let (input, value) = quantity_fixture(text, amount, unit, comparison, semantics);
        assert!(
            assess(&input, &model(value))
                .unwrap()
                .issues
                .iter()
                .any(|v| v["code"] == "quantity_source_mismatch")
        );
    }
}

#[test]
fn date_text_is_not_a_duration_and_unit_prefixes_cannot_be_truncated() {
    for text in [
        "2025/12/15 - 2026/01/30",
        "2025/12/15 - 2026/01/30 の計画で5年保持",
        "2025-12-31 までに開始",
        "2025年12月31日に開始",
        "第 1.0 版",
        "第1.0版",
        "第 1.4 版の計画で5年保持",
        "開始日は 2026/02/03",
        "2026年度の計画",
        "2026年4月1日に開始",
        "2026年度の計画で5年保持",
    ] {
        let (input, mut value) = quantity_fixture(text, json!(1), "年", "eq", "scalar");
        value["items"][0]["value"] = json!({"kind":"text","text":text});
        let report = assess(&input, &model(value)).unwrap();
        assert_eq!(
            report
                .issues
                .iter()
                .any(|v| v["code"] == "quantity_in_text"),
            text.ends_with("5年保持"),
            "{text}"
        );
    }
    for text in ["4KB/未知", "4KBps"] {
        let (input, mut value) = quantity_fixture(text, json!(4), "KB", "eq", "scalar");
        value["items"][0]["value"]["basis"]["end"] = json!(3);
        value["items"][0]["value"]["basis"]["quote"] = json!("4KB");
        assert!(
            assess(&input, &model(value))
                .unwrap()
                .issues
                .iter()
                .any(|v| v["code"] == "unsupported_quantity_unit")
        );
    }
}

#[test]
fn rule_based_non_quantities_in_text_are_exempted_and_reported() {
    for (text, exempt) in [
        (
            "2025/12/15 - 2026/01/30 まで",
            json!([
                ["2025/12/15", "calendar_date"],
                ["2026/01/30", "calendar_date"]
            ]),
        ),
        ("第 1.0 版", json!([["第 1.0 版", "version"]])),
        ("2026/05 に導入", json!([["2026/05", "calendar_date"]])),
        ("6/3 に完了", json!([["6/3", "calendar_date"]])),
        ("2026 年度の計画", json!([["2026年度", "calendar_date"]])),
        (
            "voyage-4 と rerank-2.5 を採用",
            json!([["rerank-2.5", "identifier"], ["voyage-4", "identifier"]]),
        ),
        ("SHA-256 でハッシュ化", json!([["SHA-256", "identifier"]])),
        ("v1.2 以降に対応", json!([["v1.2", "version"]])),
        ("Windows x64 と Linux x64", json!([["x64", "identifier"]])),
        (
            "x86 と ARM64 で動作",
            json!([["ARM64", "identifier"], ["x86", "identifier"]]),
        ),
    ] {
        let (input, mut value) = quantity_fixture(text, json!(1), "回", "eq", "scalar");
        value["items"][0]["value"] = json!({"kind":"text","text":text});
        let report = assess(&input, &model(value)).unwrap();
        assert!(
            report
                .issues
                .iter()
                .all(|v| v["code"] != "quantity_in_text"),
            "{text}: {:?}",
            report.issues
        );
        let mut found: Vec<_> = report
            .quantity_exemptions
            .iter()
            .map(|e| json!([e["quote"], e["reason"]]))
            .collect();
        found.sort_by_key(|v| v.to_string());
        assert_eq!(json!(found), exempt, "{text}");
        assert!(report.quantity_exemptions.iter().all(|e| e["item"] == "S1"));
    }
    // Exemptions never hide a real quantity in the same or an adjacent position.
    for text in [
        "3/4 の賛成",
        "Top-5件を表示",
        "Top-5 件を表示",
        "GPU x4 台",
        "GPU x4 ノード",
        "x64 3 ノード",
        "SHA-256 で 3 回再試行",
        "第 1.0 版で 5 モデルを使用",
        "voyage-4 3 ノード",
        "5 ノードを 2026/05 に導入",
        "batch日次",
    ] {
        let (input, mut value) = quantity_fixture(text, json!(1), "回", "eq", "scalar");
        value["items"][0]["value"] = json!({"kind":"text","text":text});
        let report = assess(&input, &model(value)).unwrap();
        assert!(
            report
                .issues
                .iter()
                .any(|v| v["code"] == "quantity_in_text"),
            "{text}"
        );
    }
}

#[test]
fn quantity_exemptions_are_listed_in_the_design() {
    let text = "SHA-256 でハッシュ化";
    let (input, mut value) = quantity_fixture(text, json!(1), "回", "eq", "scalar");
    value["items"][0]["value"] = json!({"kind":"text","text":text});
    let design = render(&input, &model(value), false).unwrap();
    assert!(design.contains("## 数量照合の対象外とした数字"));
    assert!(design.contains(r"- S1: SHA\-256（識別子）"));
}

#[test]
fn source_bound_quantities_reject_known_semantic_mutations() {
    for (text, amount, unit, comparison, semantics) in [
        ("7世代", json!(7), "世代", "eq", "scalar"),
        ("90 日ごと", json!(90), "日", "eq", "period"),
        ("平均 4 明細", json!(4), "明細", "eq", "mean"),
        ("99.5% 以上", json!(99.5), "%", "gte", "scalar"),
        ("約 5,000 件", json!(5000), "件", "approx", "scalar"),
        ("40 万件", json!(400000), "件", "eq", "scalar"),
        ("日次", json!(1), "日", "eq", "period"),
        ("800ms 以内", json!(800), "ms", "lte", "scalar"),
        ("1,500ms 以内", json!(1500), "ms", "lte", "scalar"),
        ("10% を上限", json!(10), "%", "lte", "scalar"),
        ("3 部門を超えた", json!(3), "部門", "gt", "scalar"),
        ("3 部門を超える", json!(3), "部門", "gt", "scalar"),
        ("1,200,000 件/年", json!(1200000), "件/年", "eq", "scalar"),
        (
            "9007199254740993件",
            json!(9007199254740993_u64),
            "件",
            "eq",
            "scalar",
        ),
    ] {
        let (input, value) = quantity_fixture(text, amount, unit, comparison, semantics);
        assert!(
            assess(&input, &model(value.clone())).unwrap().ready,
            "{text}"
        );
        for (field, replacement) in [
            ("amount", json!(123)),
            ("unit", json!("不正")),
            (
                "comparison",
                json!(if comparison == "gte" { "eq" } else { "gte" }),
            ),
            (
                "semantics",
                json!(if semantics == "scalar" {
                    "mean"
                } else {
                    "scalar"
                }),
            ),
        ] {
            let mut bad = value.clone();
            bad["items"][0]["value"][field] = replacement;
            let report = assess(&input, &model(bad)).unwrap();
            assert!(
                report
                    .issues
                    .iter()
                    .any(|i| i["code"] == "quantity_source_mismatch"),
                "{text}: {field}"
            );
        }
    }
}

#[test]
fn quantities_cannot_hide_qualifiers_or_escape_into_text() {
    let (input, mut value) = quantity_fixture("約5,000件", json!(5000), "件", "approx", "scalar");
    value["items"][0]["name"] = json!("受注件数の1日あたり平均");
    assert!(
        assess(&input, &model(value))
            .unwrap()
            .issues
            .iter()
            .any(|i| i["code"] == "quantity_semantics_in_name")
    );
    let (input, mut value) = quantity_fixture("約5,000件", json!(5000), "件", "approx", "scalar");
    value["items"][0]["property"] = json!("1日あたり平均");
    assert!(
        assess(&input, &model(value))
            .unwrap()
            .issues
            .iter()
            .any(|i| i["code"] == "quantity_semantics_in_property")
    );
    let (input, mut value) = quantity_fixture("平均4明細", json!(4), "明細", "eq", "mean");
    value["items"][0]["value"]["basis"]["start"] = json!(2);
    value["items"][0]["value"]["basis"]["quote"] = json!("4明細");
    value["items"][0]["value"]["semantics"] = json!("scalar");
    assert!(!assess(&input, &model(value.clone())).unwrap().ready);
    value["items"][0]["value"] = json!({"kind":"text","text":"平均4明細"});
    assert!(
        assess(&input, &model(value))
            .unwrap()
            .issues
            .iter()
            .any(|i| i["code"] == "quantity_in_text")
    );
    let (input, mut value) = quantity_fixture("7世代", json!(7), "世代", "eq", "scalar");
    value["items"][0]["value"]
        .as_object_mut()
        .unwrap()
        .remove("basis");
    let report = assess(&input, &model(value.clone())).unwrap();
    assert!(!report.ready);
    assert_eq!(report.assurance["semantic_completeness_proven"], false);
    value["schema_version"] = json!(99);
    assert!(assess(&input, &model(value)).is_err());
}

#[test]
fn quantities_without_units_require_separate_exact_unit_evidence() {
    let (mut input, mut value) = quantity_fixture("120", json!(120), "名", "eq", "scalar");
    assert!(!assess(&input, &model(value.clone())).unwrap().ready);
    let mut unit_source = serde_json::to_value(&input.sources[0]).unwrap();
    unit_source["id"] = json!("b".repeat(64));
    unit_source["text"] = json!("名");
    input
        .sources
        .push(serde_json::from_value(unit_source).unwrap());
    value["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&input).unwrap())));
    let span = json!({"source":"b".repeat(64),"start":0,"end":1,"quote":"名"});
    value["items"][0]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(span.clone());
    value["items"][0]["value"]["unit_basis"] = span;
    value["audits"]
        .as_array_mut()
        .unwrap()
        .push(json!({"source":"b".repeat(64),"reviewer":"test","rationale":"unit"}));
    assert!(assess(&input, &model(value.clone())).unwrap().ready);
    value["items"][0]["value"]["unit"] = json!("件");
    assert!(assess(&input, &model(value)).is_err());
}

#[test]
fn device_counts_require_unit_evidence_and_preserve_model_numbers() {
    for text in ["A100 x2", "A100 × 2"] {
        let (mut input, mut value) = quantity_fixture(text, json!(2), "枚", "eq", "scalar");
        assert!(
            assess(&input, &model(value.clone()))
                .unwrap()
                .issues
                .iter()
                .any(|v| v["code"] == "missing_quantity_unit_basis")
        );
        let mut unit: Source =
            serde_json::from_value(serde_json::to_value(&input.sources[0]).unwrap()).unwrap();
        unit.id = "b".repeat(64);
        unit.text = "枚".into();
        input.sources.push(unit);
        value["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&input).unwrap())));
        let span = json!({"source":"b".repeat(64),"start":0,"end":1,"quote":"枚"});
        value["items"][0]["value"]["unit_basis"] = span.clone();
        value["items"][0]["evidence"]
            .as_array_mut()
            .unwrap()
            .push(span);
        value["audits"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source":"b".repeat(64),"reviewer":"test","rationale":"unit"}));
        assert!(
            assess(&input, &model(value.clone())).unwrap().ready,
            "{text}"
        );
        value["items"][0]["value"]["amount"] = json!(100);
        assert!(!assess(&input, &model(value)).unwrap().ready);
    }
}

#[test]
fn separate_mean_labels_require_exact_related_evidence() {
    let (mut input, mut value) = quantity_fixture("700 文字", json!(700), "文字", "eq", "mean");
    input.sources[0].context = Some(
        serde_json::from_value(json!({
            "sheet":"前提", "cell":"C5", "row":5, "column":3, "number_format":"General"
        }))
        .unwrap(),
    );
    let mut label = serde_json::to_value(&input.sources[0]).unwrap();
    label["id"] = json!("b".repeat(64));
    label["text"] = json!("平均");
    label["context"]["cell"] = json!("B5");
    label["context"]["column"] = json!(2);
    input.sources.push(serde_json::from_value(label).unwrap());
    value["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&input).unwrap())));
    let span = json!({"source":"b".repeat(64),"start":0,"end":2,"quote":"平均"});
    value["items"][0]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(span.clone());
    value["audits"]
        .as_array_mut()
        .unwrap()
        .push(json!({"source":"b".repeat(64),"reviewer":"test","rationale":"mean label"}));
    assert!(!assess(&input, &model(value.clone())).unwrap().ready);
    value["items"][0]["value"]["semantics_basis"] = span;
    assert!(assess(&input, &model(value.clone())).unwrap().ready);

    for mutation in ["scalar", "quote", "range", "evidence", "missing_source"] {
        let mut bad = value.clone();
        match mutation {
            "scalar" => bad["items"][0]["value"]["semantics"] = json!("scalar"),
            "quote" => bad["items"][0]["value"]["semantics_basis"]["quote"] = json!("最大"),
            "range" => bad["items"][0]["value"]["semantics_basis"]["end"] = json!(1),
            "evidence" => {
                bad["items"][0]["evidence"].as_array_mut().unwrap().pop();
            }
            _ => bad["items"][0]["value"]["semantics_basis"]["source"] = json!("c".repeat(64)),
        }
        assert!(
            assess(&input, &model(bad)).map_or(true, |r| !r.ready),
            "{mutation}"
        );
    }
    for mutation in [
        "document",
        "sheet",
        "unrelated",
        "below",
        "no_context",
        "heading",
    ] {
        let mut changed = serde_json::to_value(&input).unwrap();
        match mutation {
            "document" => changed["sources"][1]["document"] = json!("another"),
            "sheet" => changed["sources"][1]["context"]["sheet"] = json!("another"),
            "unrelated" => changed["sources"][1]["context"]["row"] = json!(4),
            "below" => {
                changed["sources"][1]["context"]["row"] = json!(6);
                changed["sources"][1]["context"]["column"] = json!(3);
            }
            "no_context" => changed["sources"][1]["context"] = Value::Null,
            _ => {
                changed["sources"][1]["context"]["row"] = json!(4);
                changed["sources"][1]["context"]["column"] = json!(3);
            }
        }
        let changed: Input = serde_json::from_value(changed).unwrap();
        let mut candidate = value.clone();
        candidate["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&changed).unwrap())));
        assert_eq!(
            assess(&changed, &model(candidate)).is_ok_and(|r| r.ready),
            mutation == "heading",
            "{mutation}"
        );
    }
}

#[test]
fn newly_supported_comparisons_cannot_be_truncated_or_hidden() {
    for (text, fragment, amount, unit) in [
        ("800ms 以内", "800ms", 800, "ms"),
        ("10% を上限", "10%", 10, "%"),
        ("3 部門を超えた", "3 部門", 3, "部門"),
    ] {
        let (input, mut value) = quantity_fixture(text, json!(amount), unit, "eq", "scalar");
        value["items"][0]["value"]["basis"]["end"] = json!(fragment.chars().count());
        value["items"][0]["value"]["basis"]["quote"] = json!(fragment);
        assert!(!assess(&input, &model(value.clone())).unwrap().ready);
        value["items"][0]["value"] = json!({"kind":"text", "text":text});
        assert!(!assess(&input, &model(value)).unwrap().ready);
    }
}

#[test]
fn fixed_time_units_are_compared_without_calendar_or_statistic_conflation() {
    let (input, mut value) = fixture();
    let mut second = value["items"][0].clone();
    second["id"] = json!("S2");
    value["items"][0]["value"] = json!({"kind":"quantity","amount":1,"unit":"分","comparison":"eq","interpretation":{"kind":"canonical"}});
    second["value"] = json!({"kind":"quantity","amount":60,"unit":"秒","comparison":"eq","interpretation":{"kind":"canonical"}});
    value["items"].as_array_mut().unwrap().push(second);
    let report = assess(&input, &model(value.clone())).unwrap();
    assert_eq!(report.summary.get("duplicate_claim"), Some(&1));
    assert!(!report.summary.contains_key("conflict"));
    let mut milliseconds = value.clone();
    milliseconds["items"][1]["value"]["amount"] = json!(60000);
    milliseconds["items"][1]["value"]["unit"] = json!("ms");
    assert_eq!(
        assess(&input, &model(milliseconds))
            .unwrap()
            .summary
            .get("duplicate_claim"),
        Some(&1)
    );
    value["items"][1]["value"]["amount"] = json!(61);
    assert!(
        assess(&input, &model(value.clone()))
            .unwrap()
            .summary
            .contains_key("conflict")
    );
    value["items"][0]["value"] = json!({"kind":"quantity","amount":1,"unit":"月","comparison":"eq","interpretation":{"kind":"canonical"}});
    value["items"][1]["value"] = json!({"kind":"quantity","amount":30,"unit":"日","comparison":"eq","interpretation":{"kind":"canonical"}});
    assert!(
        assess(&input, &model(value.clone()))
            .unwrap()
            .summary
            .contains_key("conflict")
    );
    value["items"][1]["value"] = value["items"][0]["value"].clone();
    value["items"][1]["value"]["semantics"] = json!("mean");
    assert!(
        !assess(&input, &model(value))
            .unwrap()
            .summary
            .contains_key("duplicate_claim")
    );
}

#[test]
fn unsupported_number_fragments_stay_blocked_and_sections_are_rendered() {
    for (text, start, end) in [("7世代, 保管", 0, 3), ("保管,7世代", 3, 6)] {
        let (input, mut value) = quantity_fixture(text, json!(7), "世代", "eq", "scalar");
        value["items"][0]["value"]["basis"]["start"] = json!(start);
        value["items"][0]["value"]["basis"]["end"] = json!(end);
        value["items"][0]["value"]["basis"]["quote"] = json!("7世代");
        assert!(assess(&input, &model(value)).unwrap().ready);
    }
    for (text, start, quote) in [
        ("平均約7世代", 2, "約7世代"),
        ("- 7世代", 2, "7世代"),
        ("-7世代", 1, "7世代"),
        ("1～7世代", 2, "7世代"),
        ("12,34件", 3, "34件"),
    ] {
        let (input, mut value) = quantity_fixture(text, json!(7), "世代", "eq", "scalar");
        value["items"][0]["value"]["basis"]["start"] = json!(start);
        value["items"][0]["value"]["basis"]["quote"] = json!(quote);
        assert!(!assess(&input, &model(value)).unwrap().ready);
    }
    let (input, mut value) = quantity_fixture("7世代", json!(7), "世代", "eq", "scalar");
    value["items"][0]["section"] = json!("nonfunctional");
    let output = render(&input, &model(value), false).unwrap();
    assert!(output.contains("## 非機能要件"));
    assert!(output.contains("数量原文照合: 有効"));
}

#[test]
fn unicode_evidence_and_rendering_preserve_provenance_and_warnings() {
    let (input, value) = fixture();
    let model = model(value);
    assert!(assess(&input, &model).unwrap().ready);
    let text = render(&input, &model, false).unwrap();
    for expected in [
        "上限5回😀",
        "図形未抽出",
        "/sheets/0/cells/0/value",
        "検証:",
    ] {
        assert!(text.contains(expected));
    }
}

#[test]
fn missing_text_and_missing_review_block_final_but_allow_draft() {
    let (input, mut value) = fixture();
    value["items"][0]["evidence"][0]["end"] = json!(2);
    value["items"][0]["evidence"][0]["quote"] = json!("上限");
    value["items"][0]["value"] = json!({"kind":"text","text":"上限"});
    value["audits"] = json!([]);
    let model = model(value);
    let report = assess(&input, &model).unwrap();
    assert!(!report.ready);
    assert!(report.issues.iter().any(|i| i["code"] == "uncovered_text"));
    assert!(
        report
            .issues
            .iter()
            .any(|i| i["code"] == "missing_semantic_audit")
    );
    assert!(render(&input, &model, false).is_err());
    assert!(render(&input, &model, true).unwrap().contains("草稿"));
}

#[test]
fn contradictory_claims_require_complete_explicit_decision() {
    let (mut input, mut value) = fixture();
    let location = "/sheets/0/cells/1/value";
    let id = hash(&encoded(&json!(["doc", location])));
    input.sources.push(Source {
        id: id.clone(),
        document: "doc".into(),
        location: location.into(),
        text: "上限3回".into(),
        context: None,
    });
    value["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&input).unwrap())));
    let mut other = value["items"][0].clone();
    other["id"] = json!("S2");
    other["value"]["amount"] = json!(3);
    other["value"]["basis"] = json!({"source":id,"start":0,"end":4,"quote":"上限3回"});
    other["statement"] = json!("3回失敗でロック");
    other["evidence"] = json!([{"source":id,"start":0,"end":4,"quote":"上限3回"}]);
    value["items"].as_array_mut().unwrap().push(other);
    value["audits"]
        .as_array_mut()
        .unwrap()
        .push(json!({"source":id,"reviewer":"test-reviewer","rationale":"S2 と S1 の矛盾を確認"}));
    assert!(
        assess(&input, &model(value.clone()))
            .unwrap()
            .issues
            .iter()
            .any(|i| i["code"] == "conflict")
    );
    value["decisions"] = json!([{"candidates":["S1","S2"],"selected":"S2","reviewer":"owner","rationale":"承認済み変更票に基づく"}]);
    assert!(assess(&input, &model(value.clone())).unwrap().ready);
    assert!(
        render(&input, &model(value.clone()), false)
            .unwrap()
            .contains("不採用・出典保持")
    );
    value["decisions"][0]["candidates"] = json!(["S1", "S2", "unknown"]);
    assert!(assess(&input, &model(value)).is_err());
}

#[test]
fn malformed_and_forged_models_are_rejected() {
    let (input, value) = fixture();
    for (pointer, replacement) in [
        ("/items/0/evidence/0/quote", json!("捏造")),
        ("/items/0/evidence/0/end", json!(99)),
        ("/items/0/evidence/0/source", json!("b".repeat(64))),
        ("/items/0/verification", json!(" ")),
        ("/items/0/requirements", json!(["missing"])),
        ("/items/0/requirements", json!(["S1"])),
        ("/input_hash", json!("0".repeat(64))),
        ("/schema_version", json!(99)),
    ] {
        let mut bad = value.clone();
        *bad.pointer_mut(pointer).unwrap() = replacement;
        assert!(assess(&input, &model(bad)).is_err(), "accepted {pointer}");
    }
    for (pointer, replacement) in [
        ("/items/0/kind", json!("function")),
        ("/items/0/evidence/0/start", json!(-1)),
        ("/items/0/value", json!(5)),
    ] {
        let mut bad = value.clone();
        *bad.pointer_mut(pointer).unwrap() = replacement;
        assert!(serde_json::from_value::<Model>(bad).is_err());
    }
    let mut bad = value.clone();
    bad["items"][0]["extra"] = json!(true);
    assert!(serde_json::from_value::<Model>(bad).is_err());
    let mut bad = value;
    bad.as_object_mut().unwrap().remove("audits");
    assert!(serde_json::from_value::<Model>(bad).is_err());
}

#[test]
fn duplicate_claims_and_overlapping_exclusions_are_not_coverage() {
    let (input, value) = fixture();
    let mut duplicate = value.clone();
    let mut item = value["items"][0].clone();
    item["id"] = json!("S2");
    duplicate["items"].as_array_mut().unwrap().push(item);
    assert!(
        assess(&input, &model(duplicate))
            .unwrap()
            .issues
            .iter()
            .any(|i| i["code"] == "duplicate_claim")
    );
    let mut overlap = value.clone();
    overlap["exclusions"] =
        json!([{"evidence":value["items"][0]["evidence"][0],"reason":"対象外"}]);
    assert!(assess(&input, &model(overlap)).is_err());
}

#[test]
fn conditions_must_be_quoted_or_explicitly_unknown_and_assumptions_block() {
    let (input, mut value) = fixture();
    let quote = value["items"][0]["evidence"][0].clone();
    value["items"][0]["condition"] =
        json!({"basis":"stated","text":"パスワード発行日から","evidence":[quote]});
    assert!(
        assess(&input, &model(value.clone()))
            .unwrap_err()
            .to_string()
            .contains("condition must match")
    );
    value["items"][0]["condition"]["text"] = json!("上限 5回😀");
    assert!(assess(&input, &model(value.clone())).unwrap().ready);
    let mut conflicting = value.clone();
    let mut other = conflicting["items"][0].clone();
    other["id"] = json!("S2");
    other["condition"]["text"] = json!("上限5回😀");
    other["value"]["amount"] = json!(6);
    conflicting["items"].as_array_mut().unwrap().push(other);
    assert_eq!(
        assess(&input, &model(conflicting)).unwrap().summary["conflict"],
        1
    );
    value["items"][0]["condition"] = json!({"basis":"assumed","text":"パスワード発行日から","reason":"原文に起算日がなく確認待ち"});
    let report = assess(&input, &model(value.clone())).unwrap();
    assert_eq!(report.summary["assumed_condition"], 1);
    assert!(render(&input, &model(value.clone()), false).is_err());
    assert!(
        render(&input, &model(value), true)
            .unwrap()
            .contains("未確認の推測条件")
    );
}

#[test]
fn quantities_cannot_contain_breakdowns_and_case_sensitive_values_are_distinct() {
    let (input, value) = fixture();
    let mut bad = value.clone();
    bad["items"][0]["value"]["amount"] = json!("500名（営業120名）");
    assert!(serde_json::from_value::<Model>(bad).is_err());
    let mut numeric = value.clone();
    let mut second = value["items"][0].clone();
    second["id"] = json!("S2");
    second["value"]["amount"] = json!(5.0);
    numeric["items"].as_array_mut().unwrap().push(second);
    assert_eq!(
        assess(&input, &model(numeric.clone())).unwrap().summary["duplicate_claim"],
        1
    );
    numeric["items"][0]["value"] = json!({"kind":"text","text":"ABC"});
    numeric["items"][1]["value"] = json!({"kind":"text","text":"abc"});
    assert_eq!(
        assess(&input, &model(numeric)).unwrap().summary["conflict"],
        1
    );
}

#[test]
fn diagnostics_use_ranges_and_drafts_remain_compact_for_large_missing_sources() {
    let (mut input, mut value) = fixture();
    input.sources[0].text = "長".repeat(100_000);
    value["input_hash"] = json!(hash(&encoded(&serde_json::to_value(&input).unwrap())));
    value["items"][0]["evidence"][0]["end"] = json!(1);
    value["items"][0]["evidence"][0]["quote"] = json!("長");
    value["items"][0]["value"] = json!({"kind":"text","text":"長"});
    let model = model(value);
    let report = assess(&input, &model).unwrap();
    assert_eq!(report.issues[0]["ranges"], json!([[1, 100_000]]));
    assert_eq!(report.coverage["covered_characters"], 1);
    assert_eq!(report.coverage["fully_covered_sources"], 0);
    assert_eq!(report.coverage["matrix"].as_array().unwrap().len(), 1);
    assert_eq!(report.coverage["matrix"][0]["audited"], true);
    assert_eq!(
        report.coverage["matrix"][0]["status"],
        "partially_covered_and_audited"
    );
    assert_eq!(
        report.coverage["matrix"][0]["uncovered_ranges"],
        json!([[1, 100_000]])
    );
    assert!(render(&input, &model, true).unwrap().len() < 2500);
}

#[test]
fn cli_capture_check_render_and_no_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_arp4"))
            .current_dir(temp.path())
            .args(args)
            .output()
            .unwrap()
    };
    let mut extraction = json!({"schema_version":"7","document_id":"doc","source":{"path":"test.xlsx","sha256":"a".repeat(64)},"parser":"test","sheets":[{"name":"設定","part":"xl/worksheets/sheet1.xml","state":"visible","merges":["A1:B1"],"cells":[{"id":"c1","address":"A1","type":"string","value":"上限5回😀","formula":null,"cached":null,"number_format":"General"}]}],"findings":[],"assets":[]});
    for (id, address) in [("c2", "A10"), ("c3", "B2")] {
        let mut cell = extraction["sheets"][0]["cells"][0].clone();
        cell["id"] = json!(id);
        cell["address"] = json!(address);
        extraction["sheets"][0]["cells"]
            .as_array_mut()
            .unwrap()
            .push(cell);
    }
    fs::write(
        temp.path().join("extraction.json"),
        arp4_cli::extraction::stored(&crate::support::typed(&extraction)).unwrap(),
    )
    .unwrap();
    fs::write(
        temp.path().join("document.yml"),
        encoded(
            &json!({"schema_version":"1","document_id":"doc","source":extraction["source"],
            "extraction":arp4_cli::extraction::hash(&crate::support::typed(&extraction)).unwrap()}),
        ),
    )
    .unwrap();
    let captured = run(&[
        "spec",
        "capture",
        "--extraction",
        "extraction.json",
        "--out",
        "captured.json",
    ]);
    assert!(
        captured.status.success(),
        "{}",
        String::from_utf8_lossy(&captured.stdout)
    );
    let captured = load_input(&temp.path().join("captured.json")).unwrap();
    assert_eq!(captured.sources.len(), 3);
    assert_eq!(captured.sources[1].context.as_ref().unwrap().cell, "B2");
    // The sheet's merges are recorded once for the sheet, not with each cell.
    assert_eq!(captured.sheet_merges("doc", "設定"), ["A1:B1"]);
    let text = fs::read_to_string(temp.path().join("captured.json")).unwrap();
    assert_eq!(text.matches("A1:B1").count(), 1);
    assert_eq!(captured.sources[2].context.as_ref().unwrap().cell, "A10");
    assert_eq!(captured.sources[0].text, "上限5回😀");
    assert_eq!(captured.sources[0].context.as_ref().unwrap().sheet, "設定");
    assert_eq!(captured.sources[0].context.as_ref().unwrap().cell, "A1");
    assert!(
        run(&[
            "spec",
            "sources",
            "--input",
            "captured.json",
            "--document",
            "doc",
            "--out",
            "sources.md"
        ])
        .status
        .success()
    );
    let view = fs::read_to_string(temp.path().join("sources.md")).unwrap();
    assert!(view.contains("設定") && view.contains("A1") && view.contains("上限5回😀"));
    assert!(view.find("B2").unwrap() < view.find("A10").unwrap());
    assert!(
        capture(
            &[
                temp.path().join("extraction.json"),
                temp.path().join("extraction.json")
            ],
            None
        )
        .is_err()
    );
    let (input, value) = fixture();
    fs::write(
        temp.path().join("input.json"),
        encoded(&serde_json::to_value(&input).unwrap()),
    )
    .unwrap();
    fs::write(temp.path().join("model.json"), encoded(&value)).unwrap();
    assert!(
        run(&[
            "spec",
            "check",
            "--input",
            "input.json",
            "--model",
            "model.json"
        ])
        .status
        .success()
    );
    assert!(
        run(&[
            "spec",
            "render",
            "--input",
            "input.json",
            "--model",
            "model.json",
            "--out",
            "design.md"
        ])
        .status
        .success()
    );
    fs::write(temp.path().join("design.md"), "user edits").unwrap();
    assert!(
        read(&temp.path().join("design.md.report.json"), None).unwrap()["validation"]["ready"]
            .as_bool()
            .unwrap()
    );
    assert!(
        !run(&[
            "spec",
            "render",
            "--input",
            "input.json",
            "--model",
            "model.json",
            "--out",
            "design.md"
        ])
        .status
        .success()
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("design.md")).unwrap(),
        "user edits"
    );
    assert!(
        run(&["spec", "schema", "--out", "schema.json"])
            .status
            .success()
    );
    assert_eq!(
        read(&temp.path().join("schema.json"), None).unwrap(),
        schema()
    );
    assert!(
        run(&["spec", "prompt", "--out", "prompt.md"])
            .status
            .success()
    );
    let mut blocked = value;
    blocked["audits"] = json!([]);
    fs::write(temp.path().join("model.json"), encoded(&blocked)).unwrap();
    let saved = run(&[
        "spec",
        "check",
        "--input",
        "input.json",
        "--model",
        "model.json",
        "--out",
        "check.json",
    ]);
    assert_eq!(saved.status.code(), Some(2));
    let saved: Value = serde_json::from_slice(&saved.stdout).unwrap();
    assert_eq!(saved["summary"]["missing_semantic_audit"], 1);
    let persisted = read(&temp.path().join("check.json"), None).unwrap();
    assert_eq!(persisted["ready"], false);
    assert_eq!(persisted["issues"].as_array().unwrap().len(), 1);
    assert_eq!(
        run(&[
            "spec",
            "check",
            "--input",
            "input.json",
            "--model",
            "model.json"
        ])
        .status
        .code(),
        Some(2)
    );
}

#[test]
fn assigned_ids_survive_renaming_and_track_split_merge_and_retirement() {
    use arp4_cli::specification_ids::{Plan, assign};
    let (_, mut value) = fixture();
    value["items"][0]["name"] = json!("失敗回数の上限");
    let plan = |v: Value| serde_json::from_value::<Plan>(v).unwrap();
    let (first, ledger) = assign(
        model(value.clone()),
        plan(json!({"reviewer":"reviewer","items":{"S1":{"action":"new","reason":"初回抽出"}}})),
        None,
    )
    .unwrap();
    assert_eq!(first.items[0].id, "SPEC-000001");
    assert_eq!(first.items[0].name.as_deref(), Some("失敗回数の上限"));
    value["items"][0]["name"] = json!("ログイン試行上限");
    let (renamed, ledger) = assign(model(value.clone()), plan(json!({"reviewer":"reviewer","items":{"S1":{"action":"retain","id":"SPEC-000001","reason":"名称のみ修正"}}})), Some((first, ledger))).unwrap();
    assert_eq!(renamed.items[0].id, "SPEC-000001");
    let mut other = value["items"][0].clone();
    other["id"] = json!("S2");
    value["items"].as_array_mut().unwrap().push(other);
    let split = json!({"reviewer":"reviewer","items":{
        "S1":{"action":"replace","predecessors":["SPEC-000001"],"reason":"二項目に分割"},
        "S2":{"action":"replace","predecessors":["SPEC-000001"],"reason":"二項目に分割"}}});
    let (split_model, ledger) =
        assign(model(value.clone()), plan(split), Some((renamed, ledger))).unwrap();
    assert_eq!(split_model.items[0].id, "SPEC-000002");
    assert_eq!(split_model.items[1].id, "SPEC-000003");
    value["items"].as_array_mut().unwrap().pop();
    let (merged, ledger) = assign(model(value.clone()), plan(json!({"reviewer":"reviewer","items":{"S1":{"action":"replace","predecessors":["SPEC-000002","SPEC-000003"],"reason":"再統合"}}})), Some((split_model, ledger))).unwrap();
    assert_eq!(merged.items[0].id, "SPEC-000004");
    assert_eq!(ledger.entries["SPEC-000004"].predecessors.len(), 2);
    assert_eq!(ledger.history.len(), 4);
    // Omitting the existing item cannot silently discard its identity.
    let bad = assign(
        model(value.clone()),
        plan(json!({"reviewer":"reviewer","items":{"S1":{"action":"new","reason":"新規"}}})),
        Some((merged, ledger)),
    );
    assert!(bad.is_err());
}

#[test]
fn assignment_rewrites_structured_references_and_checks_previous_snapshot() {
    use arp4_cli::specification_ids::assign;
    let (_, mut value) = fixture();
    value["items"][0]["name"] = json!("仕様");
    let mut req = value["items"][0].clone();
    req["id"] = json!("R1");
    req["kind"] = json!("requirement");
    req["name"] = json!("要件");
    value["items"][0]["requirements"] = json!(["R1"]);
    value["items"].as_array_mut().unwrap().push(req);
    value["decisions"] = json!([{"candidates":["R1","S1"],"selected":"R1","reviewer":"owner","rationale":"reference test"}]);
    let plan = json!({"reviewer":"owner","items":{"R1":{"action":"new","reason":"new"},"S1":{"action":"new","reason":"new"}}});
    let (mut assigned, ledger) =
        assign(model(value), serde_json::from_value(plan).unwrap(), None).unwrap();
    assert_eq!(assigned.items[0].requirements, ["REQ-000001"]);
    assert_eq!(assigned.decisions[0].selected, "REQ-000001");
    assert_eq!(ledger.history[0].aliases["S1"], "SPEC-000001");
    assigned.items[0].name = Some("tampered".into());
    assert!(ledger.verify(&assigned).is_err());
}

#[test]
fn cli_assignment_preserves_files_retires_ids_and_never_recycles_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let p = |name: &str| dir.path().join(name);
    let (input, mut value) = fixture();
    value["items"][0]["name"] = json!("失敗上限");
    fs::write(
        p("input.json"),
        encoded(&serde_json::to_value(input).unwrap()),
    )
    .unwrap();
    fs::write(p("candidate.json"), encoded(&value)).unwrap();
    fs::write(
        p("plan.json"),
        encoded(&json!({"reviewer":"owner","items":{"S1":{"action":"new","reason":"初回"}}})),
    )
    .unwrap();
    let run = |previous: Option<&str>, out: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arp4"));
        command.current_dir(dir.path()).args([
            "spec",
            "assign-ids",
            "--input",
            "input.json",
            "--model",
            "candidate.json",
            "--plan",
            "plan.json",
            "--out",
            out,
        ]);
        if let Some(previous) = previous {
            command.args(["--previous", previous]);
        }
        command.output().unwrap()
    };
    let result = run(None, "assigned.json");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(run(None, "assigned.json").status.success());
    let assigned: Value = serde_json::from_slice(&fs::read(p("assigned.json")).unwrap()).unwrap();
    assert_eq!(assigned["items"][0]["id"], "SPEC-000001");
    assert_eq!(assigned["items"][0]["name"], "失敗上限");
    let ledger_bytes = fs::read(p("assigned.json.ids.json")).unwrap();
    fs::write(p("blocked.json"), b"existing").unwrap();
    assert!(!run(None, "blocked.json").status.success());
    assert!(!p("blocked.json.ids.json").exists());
    fs::write(p("blocked-sidecar.json.ids.json"), b"existing").unwrap();
    assert!(!run(None, "blocked-sidecar.json").status.success());
    assert!(!p("blocked-sidecar.json").exists());
    fs::write(p("plan.json"), encoded(&json!({"reviewer":"owner","items":{"S1":{"action":"new","reason":"別要件"}},"retire":{"SPEC-000001":"旧要件を廃止"}}))).unwrap();
    assert!(run(Some("assigned.json"), "next.json").status.success());
    let next: Value = serde_json::from_slice(&fs::read(p("next.json")).unwrap()).unwrap();
    assert_eq!(next["items"][0]["id"], "SPEC-000002");
    let ledger: Value =
        serde_json::from_slice(&fs::read(p("next.json.ids.json")).unwrap()).unwrap();
    assert!(ledger["entries"].get("SPEC-000001").is_some());
    assert_eq!(
        ledger["history"][1]["plan"]["retire"]["SPEC-000001"],
        "旧要件を廃止"
    );
    fs::write(p("plan.json"), encoded(&json!({"reviewer":"owner","items":{"S1":{"action":"retain","id":"SPEC-000001","reason":"再利用を試行"}},"retire":{"SPEC-000002":"廃止"}}))).unwrap();
    assert!(!run(Some("next.json"), "invalid.json").status.success());
    assert_eq!(fs::read(p("assigned.json.ids.json")).unwrap(), ledger_bytes);
}

#[test]
fn spec_check_pages_read_the_assessment_saved_in_the_project() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    arp4_cli::documents::Store::init(root, "docs").unwrap();
    let work = root.join("specs");
    fs::create_dir_all(&work).unwrap();
    let (input, mut value) = fixture();
    fs::write(
        work.join("input.json"),
        encoded(&serde_json::to_value(&input).unwrap()),
    )
    .unwrap();
    let check = |work: &std::path::Path| -> (Option<i32>, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
            .current_dir(work)
            .args([
                "spec",
                "check",
                "--input",
                "input.json",
                "--model",
                "model.json",
            ])
            .output()
            .unwrap();
        (
            output.status.code(),
            serde_json::from_slice(&output.stdout).unwrap(),
        )
    };
    fs::write(work.join("model.json"), encoded(&value)).unwrap();
    let (code, ready) = check(&work);
    assert_eq!(code, Some(0), "{ready}");
    assert_eq!(check(&work).1, ready);
    let saved = root.join(".arp/cache/spec-check");
    assert_eq!(fs::read_dir(&saved).unwrap().count(), 1);
    // Another model is assessed anew, not read from what was saved.
    value["audits"] = json!([]);
    fs::write(work.join("model.json"), encoded(&value)).unwrap();
    let (code, blocked) = check(&work);
    assert_eq!(code, Some(2), "{blocked}");
    assert_eq!(blocked["summary"]["missing_semantic_audit"], 1);
    assert_eq!(fs::read_dir(&saved).unwrap().count(), 2);
}
