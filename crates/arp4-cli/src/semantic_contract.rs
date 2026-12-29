//! Agent-facing contracts share the model's value/condition definitions.
use crate::specifications as spec;
use anyhow::{Context, Result};
use serde_json::{Value, json};

pub fn reply_schema() -> Value {
    let mut schema = spec::schema();
    schema["$defs"]["span"] = json!({"oneOf":[
        {"type":"string","pattern":"^s[1-9][0-9]*$"},
        {"type":"object","additionalProperties":false,"required":["source","quote"],"properties":{
            "source":{"type":"string","pattern":"^(?:[^/]+/)?s[1-9][0-9]*$"},
            "quote":{"type":"string","minLength":1},"occurrence":{"type":"integer","minimum":1}}}
    ]});
    schema["$defs"]["classification"] = json!({"type":"object","additionalProperties":false,
        "required":["category","module"],"properties":{
        "category":{"enum":["requirement","specification","observation","estimate","reference"]},
        "module":{"type":"string","pattern":"^[a-z0-9-]+$"},
        "requirements":{"type":"array","uniqueItems":true,"items":{"$ref":"#/$defs/text"}},
        "related":{"type":"array","uniqueItems":true,"items":{"$ref":"#/$defs/text"}},
        "reason":{"$ref":"#/$defs/text"}}});
    let item = schema["$defs"]["item"].as_object_mut().unwrap();
    item.insert(
        "then".into(),
        json!({"properties":{"classification":{"properties":{
            "category":{"$ref":"#/$defs/table_category"}
        }}}}),
    );
    item.insert(
        "required".into(),
        json!([
            "key",
            "name",
            "section",
            "subject",
            "property",
            "condition",
            "value",
            "evidence",
            "classification"
        ]),
    );
    let props = item["properties"].as_object_mut().unwrap();
    // Additional context only; quantity/condition selectors are merged by the CLI.
    props.get_mut("evidence").unwrap()["minItems"] = json!(0);
    for key in ["id", "kind", "requirements"] {
        props.remove(key);
    }
    props.insert(
        "key".into(),
        json!({"type":"string","pattern":"^[A-Za-z0-9_-]+$"}),
    );
    props.insert(
        "classification".into(),
        json!({"$ref":"#/$defs/classification"}),
    );
    schema["required"] = json!([
        "packet",
        "document",
        "modules",
        "items",
        "exclusions",
        "open_issues"
    ]);
    schema["properties"] = json!({
        "packet":{"type":"string"},"document":{"type":"string","minLength":1},
        "modules":{"type":"object","propertyNames":{"pattern":"^[a-z0-9-]+$"},"additionalProperties":{"$ref":"#/$defs/text"}},
        "items":{"type":"array","items":{"$ref":"#/$defs/item"}},
        "exclusions":{"type":"array","items":{"$ref":"#/$defs/exclusion"}},
        "open_issues":{"type":"array","items":{"$ref":"#/$defs/text"}}
    });
    for unused in [
        "audit",
        "decision",
        "review_plan",
        "review_record",
        "review_reply",
        "review_finding",
    ] {
        schema["$defs"].as_object_mut().unwrap().remove(unused);
    }
    schema
}

pub fn review_schema() -> Value {
    let model = spec::schema();
    let mut schema = model["$defs"]["review_reply"].clone();
    schema["$defs"] =
        json!({"text":model["$defs"]["text"],"review_finding":model["$defs"]["review_finding"]});
    schema
}

pub fn errors(schema: &Value, value: &Value) -> Result<Vec<Value>> {
    let validator = jsonschema::validator_for(schema)?;
    Ok(validator.iter_errors(value).map(schema_violation).collect())
}

/// Messages name the rule, not the offending value: `path` locates it and the agent
/// already holds the reply. A short scalar is echoed as `value` since it is cheaper
/// than a second lookup; objects and long strings are never inlined.
fn schema_violation(error: jsonschema::ValidationError<'_>) -> Value {
    let told = crate::data::Violation::of(&error, false, &|_| String::new());
    // The part of the reply `path` names, below what the error is of.
    let below = &told.path[error.instance_path().as_str().len()..];
    let instance = error.instance().pointer(below).unwrap_or(&Value::Null);
    let mut diagnostic = json!({"code":"schema_violation","path":told.path,"message":told.message});
    if !instance.is_object() && !instance.is_array() && instance.to_string().len() <= 120 {
        diagnostic["value"] = instance.clone();
    }
    diagnostic
}

/// Quality findings for a structurally validated extraction, before global assembly.
/// These are not schema failures; unsupported expressions must remain representable.
pub fn quantity_findings(input: &spec::Input, reply: &Value) -> Result<Vec<Value>> {
    Ok(reply_report(input, reply)?
        .issues
        .into_iter()
        .filter(|i| i["code"].as_str().is_some_and(|c| c.contains("quantity")))
        .collect())
}

/// Machine assessment of a validated reply. Source coverage is not a semantic audit.
pub fn reply_report(input: &spec::Input, reply: &Value) -> Result<spec::Report> {
    reply_report_in(spec::InputIndex::new(input)?.of(input), reply)
}

/// [`reply_report`] against an input already indexed.
pub(crate) fn reply_report_in(input: spec::Indexed, reply: &Value) -> Result<spec::Report> {
    let doc = reply["document"].as_str().context("document required")?;
    let rows = input.rows(doc)?;
    let mut items = Vec::new();
    for original in reply["items"].as_array().context("items required")? {
        let mut item = original.clone();
        item["id"] = json!(format!(
            "{doc}/{}",
            original["key"].as_str().context("key required")?
        ));
        item["kind"] = original["classification"]["category"].clone();
        item["requirements"] = json!([]);
        item.as_object_mut().unwrap().remove("key");
        item.as_object_mut().unwrap().remove("classification");
        crate::semantic::expand_item(input, &mut item, &rows)?;
        items.push(item);
    }
    let exclusions = reply["exclusions"].as_array().context("exclusions required")?.iter()
        .map(|entry| -> Result<Value> {
            Ok(json!({"evidence":crate::semantic::span(&entry["evidence"], &rows)?,"reason":entry["reason"]}))
        }).collect::<Result<Vec<_>>>()?;
    let model: spec::Model = serde_json::from_value(json!({"schema_version":1,
        "input_hash":input.hash(),"items":items,
        "exclusions":exclusions,"audits":[],"decisions":[]}))?;
    input.assess(&model)
}

/// Validate each item separately so one malformed citation does not hide other errors.
pub fn diagnostics(input: &spec::Input, reply: &Value) -> Result<Vec<Value>> {
    diagnostics_in(spec::InputIndex::new(input)?.of(input), reply)
}

/// [`diagnostics`] against an input already indexed.
pub(crate) fn diagnostics_in(input: spec::Indexed, reply: &Value) -> Result<Vec<Value>> {
    static VALIDATOR: std::sync::LazyLock<jsonschema::Validator> = std::sync::LazyLock::new(|| {
        jsonschema::validator_for(&reply_schema()).expect("embedded reply schema")
    });
    let mut result: Vec<Value> = VALIDATOR.iter_errors(reply).map(schema_violation).collect();
    if !result.is_empty() {
        return Ok(result);
    }
    let doc = reply["document"].as_str().unwrap();
    let packet = crate::semantic::packet_in(input, doc)?;
    if reply["packet"] != packet["packet"] {
        result.push(json!({"code":"stale_packet","path":"/packet","message":"Use the current extraction packet"}));
        return Ok(result);
    }
    let rows = input.rows(doc)?;
    let items = reply["items"].as_array().unwrap();
    let input_hash = input.hash();
    let mut expanded = Vec::new();
    let mut keys = std::collections::BTreeSet::new();
    // Relationship targets by key, so each link does not scan every item.
    let mut by_key = std::collections::BTreeMap::new();
    for item in items {
        by_key.entry(item["key"].as_str().unwrap()).or_insert(item);
    }
    for (index, original) in items.iter().enumerate() {
        let key = original["key"].as_str().unwrap();
        // Classification checks do not depend on citation expansion. Keep collecting
        // them so fixing a module does not reveal a second, previously hidden error.
        let c = &original["classification"];
        let mut report = |message: String| {
            result.push(json!({"code":"invalid_item","item":format!("{doc}/{key}"),
                "path":format!("/items/{index}"),"message":message}));
        };
        if !keys.insert(key) {
            report("duplicate item key".into());
        }
        if reply["modules"]
            .get(c["module"].as_str().unwrap())
            .is_none()
        {
            report("unknown module".into());
        }
        if c["category"] != "specification"
            && c["requirements"].as_array().is_some_and(|v| !v.is_empty())
        {
            report("only specifications implement requirements".into());
        }
        for field in ["requirements", "related"] {
            for target in c[field].as_array().into_iter().flatten() {
                let target = target.as_str().unwrap();
                if target.contains('/') && !target.starts_with(&format!("{doc}/")) {
                    continue;
                }
                let local = target.strip_prefix(&format!("{doc}/")).unwrap_or(target);
                let other = by_key.get(local);
                if local == key || other.is_none() {
                    report(format!("unknown or self relationship: {target}"));
                } else if field == "requirements"
                    && other.is_some_and(|item| item["classification"]["category"] != "requirement")
                {
                    report("requirement target has wrong category".into());
                }
            }
        }
        let checked = (|| -> Result<()> {
            let mut item = original.clone();
            let o = item.as_object_mut().unwrap();
            o.remove("key");
            o.remove("classification");
            o.insert("id".into(), json!(format!("{doc}/{key}")));
            o.insert("kind".into(), c["category"].clone());
            o.insert("requirements".into(), json!([]));
            crate::semantic::expand_item(input, &mut item, &rows)?;
            expanded.push((index, item));
            Ok(())
        })();
        if let Err(error) = checked {
            result.push(json!({"code":"invalid_item","item":format!("{doc}/{key}"),"path":format!("/items/{index}"),"message":format!("{error:#}")}));
        }
    }
    // Most replies are valid. Assess the entire batch once; only malformed batches
    // need the original item-by-item diagnostics. Report-level findings are still
    // routed by assembly, not promoted to extraction errors here.
    let assess_items = |items: Vec<Value>| -> Result<()> {
        let model: spec::Model = serde_json::from_value(json!({"schema_version":1,
            "input_hash":input_hash,"items":items,"exclusions":[],"audits":[],"decisions":[]}))?;
        input.check(&model)
    };
    if !expanded.is_empty()
        && assess_items(expanded.iter().map(|(_, item)| item.clone()).collect()).is_err()
    {
        for (index, item) in &expanded {
            if let Err(error) = assess_items(vec![item.clone()]) {
                let key = items[*index]["key"].as_str().unwrap();
                result.push(json!({"code":"invalid_item","item":format!("{doc}/{key}"),"path":format!("/items/{index}"),"message":format!("{error:#}")}));
            }
        }
    }
    let mut dispositions = Vec::new();
    for (index, item) in &expanded {
        collect_spans(
            item,
            &format!("/items/{index}"),
            Some(&item["id"]),
            &mut dispositions,
        );
    }
    for (index, exclusion) in reply["exclusions"].as_array().unwrap().iter().enumerate() {
        let path = format!("/exclusions/{index}/evidence");
        match crate::semantic::span(&exclusion["evidence"], &rows) {
            Err(error) => result.push(json!({"code":"invalid_exclusion","document":doc,"path":path,"message":format!("{error:#}")})),
            Ok(span) => {
                for (other, other_path, item) in &dispositions {
                    if span["source"] == other["source"]
                        && span["start"].as_u64() < other["end"].as_u64()
                        && other["start"].as_u64() < span["end"].as_u64()
                    {
                        result.push(json!({"code":"excluded_span_overlap","document":doc,
                            "path":path,"source":exclusion["evidence"],"span":span,
                            "conflicting_path":other_path,"conflicting_item":item,"conflicting_span":other,
                            "message":"Excluded text overlaps item evidence or another exclusion. Use non-overlapping exact quotes; a source string selects the entire source."}));
                    }
                }
                dispositions.push((span, path, None));
            }
        }
    }
    Ok(result)
}

// Inspect expanded spans, including condition and quantity bases and table cells.
fn collect_spans(
    value: &Value,
    path: &str,
    item: Option<&Value>,
    spans: &mut Vec<(Value, String, Option<Value>)>,
) {
    match value {
        Value::Object(fields)
            if fields.contains_key("source")
                && fields.contains_key("start")
                && fields.contains_key("end") =>
        {
            spans.push((value.clone(), path.to_owned(), item.cloned()));
        }
        Value::Object(fields) => {
            for (key, child) in fields {
                collect_spans(child, &format!("{path}/{key}"), item, spans);
            }
        }
        Value::Array(values) => {
            for (index, child) in values.iter().enumerate() {
                collect_spans(child, &format!("{path}/{index}"), item, spans);
            }
        }
        _ => {}
    }
}

/// Persisted workflow reference table and its agent-facing identifier shape.
pub fn workflow_reference_schema() -> Value {
    serde_json::from_str(include_str!(
        "../../../contracts/agent-reference-schema.json"
    ))
    .unwrap()
}

pub fn workflow_report_schemas() -> Value {
    serde_json::from_str(include_str!("../../../contracts/workflow-reports.json"))
        .expect("embedded workflow report schemas")
}

/// Apply transport identity types without changing the semantic payload schema.
pub fn workflow_reply_schema(mut value: Value) -> Value {
    let reference = workflow_reference_schema()["$defs"]["reference"].clone();
    fn rewrite(value: &mut Value, reference: &Value) {
        if let Some(properties) = value.get_mut("properties").and_then(Value::as_object_mut) {
            for key in ["packet", "base"] {
                if let Some(slot) = properties.get_mut(key) {
                    *slot = reference.clone();
                }
            }
            if let Some(bases) = properties.get_mut("bases") {
                bases["additionalProperties"] = reference.clone();
            }
        }
        if let Some(reply) = value.pointer_mut("/$defs/reply") {
            rewrite(reply, reference);
        }
        if let Some(branches) = value.get_mut("oneOf").and_then(Value::as_array_mut) {
            for branch in branches {
                rewrite(branch, reference);
            }
        }
    }
    rewrite(&mut value, &reference);
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{encoded, hash};
    use std::collections::BTreeSet;

    /// Every `$ref` of `value`, wherever it is nested.
    fn references(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(fields) => {
                for (key, child) in fields {
                    if key == "$ref" {
                        found.insert(child.as_str().unwrap().to_owned());
                    }
                    references(child, found);
                }
            }
            Value::Array(values) => values.iter().for_each(|child| references(child, found)),
            _ => {}
        }
    }

    /// Each schema compiles, and the definitions it drops or leaves out are
    /// not ones it still refers to.
    #[test]
    fn the_agent_schemas_refer_only_to_definitions_they_keep() {
        for (name, schema) in [("reply", reply_schema()), ("review", review_schema())] {
            jsonschema::validator_for(&schema).unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut found = BTreeSet::new();
            references(&schema, &mut found);
            assert!(!found.is_empty(), "{name}");
            for reference in found {
                let definition = reference
                    .strip_prefix("#/$defs/")
                    .unwrap_or_else(|| panic!("{name}: non-local {reference}"));
                assert!(
                    schema["$defs"].get(definition).is_some(),
                    "{name}: {reference}"
                );
            }
        }
        let review = review_schema();
        let definitions: Vec<_> = review["$defs"].as_object().unwrap().keys().collect();
        assert_eq!(definitions, ["review_finding", "text"]);
        assert_eq!(
            review["type"],
            spec::schema()["$defs"]["review_reply"]["type"]
        );
    }

    #[test]
    fn a_reply_item_has_a_key_and_classification_instead_of_an_id_and_kind() {
        let schema = reply_schema();
        let item = &schema["$defs"]["item"];
        let required: BTreeSet<_> = item["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        for field in ["key", "classification", "evidence", "value"] {
            assert!(required.contains(field), "{field}");
        }
        for model_only in ["id", "kind", "requirements"] {
            assert!(!required.contains(model_only), "{model_only}");
            assert!(item["properties"].get(model_only).is_none(), "{model_only}");
        }
        // Evidence may be empty: the CLI merges the value's own selectors into it.
        assert_eq!(item["properties"]["evidence"]["minItems"], 0);
        for unused in [
            "audit",
            "decision",
            "review_plan",
            "review_record",
            "review_reply",
        ] {
            assert!(schema["$defs"].get(unused).is_none(), "{unused}");
        }
        let empty = json!({"packet":"p","document":"doc","modules":{},"items":[],
            "exclusions":[],"open_issues":[]});
        assert_eq!(errors(&schema, &empty).unwrap(), Vec::<Value>::new());
        for (pointer, invalid) in [
            ("/modules", json!({"Login":"ログイン"})),
            ("/document", json!("")),
            ("/items", json!([{"key":"a b"}])),
        ] {
            let mut reply = empty.clone();
            *reply.pointer_mut(pointer).unwrap() = invalid.clone();
            assert!(!errors(&schema, &reply).unwrap().is_empty(), "{invalid}");
        }
    }

    /// A value or condition of one of several forms is told what it lacks
    /// of the form it names, where it lacks it.
    #[test]
    fn a_value_is_told_what_it_breaks_of_its_own_kind() {
        let input = input("上限5回");
        for (pointer, value, path, message) in [
            (
                "/items/0/value",
                json!({"kind":"quantity","amount":5,"comparison":"lte","interpretation":{"kind":"canonical"}}),
                "/items/0/value",
                "\"unit\" is a required property",
            ),
            (
                "/items/0/value",
                json!({"kind":"quantity","amount":"5","unit":"回","comparison":"lte","interpretation":{"kind":"canonical"}}),
                "/items/0/value/amount",
                "value is not of type \"number\"",
            ),
            (
                "/items/0/value",
                json!({"kind":"number"}),
                "/items/0/value/kind",
                "must be one of quantity, quantity_expression, text, table",
            ),
            (
                "/items/0/condition",
                json!({"basis":"assumed","text":"前提"}),
                "/items/0/condition",
                "\"reason\" is a required property",
            ),
        ] {
            let mut response = reply(&input);
            *response.pointer_mut(pointer).unwrap() = value;
            let found = diagnostics(&input, &response).unwrap();
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0]["path"], path);
            assert_eq!(found[0]["message"], message);
        }
    }

    #[test]
    fn a_span_selector_names_a_source_by_its_one_based_alias() {
        let mut schema = reply_schema();
        schema["$ref"] = json!("#/$defs/span");
        for key in ["type", "required", "properties", "additionalProperties"] {
            schema.as_object_mut().unwrap().remove(key);
        }
        for (selector, valid) in [
            (json!("s1"), true),
            (json!("s10"), true),
            (json!("s0"), false),
            (json!("s01"), false),
            (json!("S1"), false),
            (json!("s1 "), false),
            (json!({"source":"s2","quote":"上限"}), true),
            (json!({"source":"other.md/s2","quote":"上限"}), true),
            (json!({"source":"a/b/s2","quote":"上限"}), false),
            (json!({"source":"s2","quote":""}), false),
            (json!({"source":"s2","quote":"上限","occurrence":1}), true),
            (json!({"source":"s2","quote":"上限","occurrence":0}), false),
            (json!({"source":"s2"}), false),
            (json!({"source":"s2","quote":"上限","start":0}), false),
        ] {
            assert_eq!(
                errors(&schema, &selector).unwrap().is_empty(),
                valid,
                "{selector}"
            );
        }
    }

    /// A diagnostic names the rule and the path; only a short scalar is
    /// echoed back, and never inside the message.
    #[test]
    fn a_violation_echoes_only_short_scalars_beside_its_message() {
        let schema = json!({"type":"object","properties":{
            "n":{"type":"integer"},"o":{"type":"integer"},"s":{"type":"integer"},
            "at_limit":{"type":"integer"},"past_limit":{"type":"integer"}}});
        let value = json!({"n":"abc","o":{"k":1},"s":"x".repeat(200),
            // 118 characters and two quotes make 120 bytes of JSON.
            "at_limit":"y".repeat(118),"past_limit":"z".repeat(119)});
        let diagnostics = errors(&schema, &value).unwrap();
        let at = |path: &str| {
            diagnostics
                .iter()
                .find(|d| d["path"] == path)
                .unwrap_or_else(|| panic!("{path} in {diagnostics:?}"))
        };
        for diagnostic in &diagnostics {
            assert_eq!(diagnostic["code"], "schema_violation");
            let message = diagnostic["message"].as_str().unwrap();
            assert!(
                !message.contains("abc") && !message.contains("yyy"),
                "{message}"
            );
        }
        assert_eq!(at("/n")["value"], "abc");
        assert_eq!(at("/at_limit")["value"], json!("y".repeat(118)));
        for left_out in ["/o", "/s", "/past_limit"] {
            assert!(at(left_out).get("value").is_none(), "{left_out}");
        }
        assert_eq!(diagnostics.len(), 5);
    }

    #[test]
    fn an_invalid_schema_is_an_error_not_a_list_of_violations() {
        assert!(errors(&json!({"type":"no-such-type"}), &json!(1)).is_err());
    }

    #[test]
    fn workflow_replies_take_the_transport_reference_for_packets_and_bases() {
        let reference = workflow_reference_schema()["$defs"]["reference"].clone();
        assert!(reference.is_object());
        let rewritten = workflow_reply_schema(json!({
            "type":"object",
            "properties":{"packet":{"type":"string"},"base":{"type":"string"},
                "bases":{"type":"object"},"answer":{"type":"string"}},
            "$defs":{"reply":{"properties":{"packet":{"type":"string"}}},
                "other":{"properties":{"packet":{"type":"string"}}}},
            "oneOf":[{"properties":{"base":{"type":"string"}}},{"required":["answer"]}]}));
        assert_eq!(rewritten["properties"]["packet"], reference);
        assert_eq!(rewritten["properties"]["base"], reference);
        assert_eq!(
            rewritten["properties"]["bases"],
            json!({"type":"object","additionalProperties":reference})
        );
        assert_eq!(rewritten["properties"]["answer"], json!({"type":"string"}));
        assert_eq!(
            rewritten["$defs"]["reply"]["properties"]["packet"],
            reference
        );
        assert_eq!(rewritten["oneOf"][0]["properties"]["base"], reference);
        // Only the reply definition and the branches are rewritten, and no
        // property is added where there was none.
        assert_eq!(
            rewritten["$defs"]["other"]["properties"]["packet"],
            json!({"type":"string"})
        );
        assert_eq!(rewritten["oneOf"][1], json!({"required":["answer"]}));
        // A packet is then a reference, not any string.
        let schema = workflow_reply_schema(
            json!({"type":"object","properties":{"packet":{"type":"string"}}}),
        );
        let packet = |packet: String| errors(&schema, &json!({"packet":packet})).unwrap();
        assert!(packet(format!("r{}.1", "0".repeat(25))).is_empty());
        assert!(!packet("a".repeat(64)).is_empty());
        assert!(!packet(format!("r{}.0", "0".repeat(25))).is_empty());
    }

    #[test]
    fn spans_are_collected_where_they_lie_without_descending_into_them() {
        let item = json!({
            "value":{"basis":{"source":"x","start":0,"end":2,"quote":"ab"},
                "cells":[{"source":"y","start":1,"end":3}]},
            "evidence":[{"source":"x","start":0,"end":2,"quote":"ab",
                "nested":{"source":"z","start":0,"end":1}}],
            "partial":{"source":"x","start":0}});
        let mut spans = vec![];
        collect_spans(&item, "/items/3", Some(&json!("doc/a")), &mut spans);
        let mut paths: Vec<_> = spans.iter().map(|(_, path, _)| path.as_str()).collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                "/items/3/evidence/0",
                "/items/3/value/basis",
                "/items/3/value/cells/0"
            ]
        );
        assert!(
            spans
                .iter()
                .all(|(_, _, item)| item == &Some(json!("doc/a")))
        );
    }

    fn input(text: &str) -> spec::Input {
        serde_json::from_value(json!({"schema_version":1,"structure_requirements":{"doc":[]},
            "revisions":{"doc":"a".repeat(64)},"warnings":[],
            "sources":[{"id":hash(&encoded(&json!(["doc","/sheets/0/cells/0/value"]))),"document":"doc",
                "location":"/sheets/0/cells/0/value","text":text,
                "context":{"sheet":"表","cell":"A1","row":1,"column":1,"number_format":"General"}}]}))
        .unwrap()
    }

    fn reply(input: &spec::Input) -> Value {
        json!({"packet":crate::semantic::packet(input,"doc").unwrap()["packet"],"document":"doc",
            "modules":{"login":"ログイン"},"open_issues":[],"exclusions":[],"items":[{
            "key":"lock","name":"失敗上限","section":"process","subject":"ログイン","property":"失敗上限",
            "condition":{"basis":"unspecified"},
            "value":{"kind":"quantity","amount":5,"unit":"回","comparison":"lte",
                "interpretation":{"kind":"canonical"},"semantics":"scalar","basis":"s1"},
            "statement":"失敗上限は5回","evidence":["s1"],
            "classification":{"category":"specification","module":"login","reason":"具体的な境界"}}]})
    }

    #[test]
    fn schema_violations_are_reported_before_the_packet_is_looked_up() {
        let input = input("上限5回");
        let mut response = reply(&input);
        assert_eq!(diagnostics(&input, &response).unwrap(), Vec::<Value>::new());
        // A document the input lacks is not reached while the reply is malformed.
        response["document"] = json!("absent");
        response.as_object_mut().unwrap().remove("open_issues");
        let found = diagnostics(&input, &response).unwrap();
        assert!(!found.is_empty());
        assert!(
            found.iter().all(|d| d["code"] == "schema_violation"),
            "{found:?}"
        );
        let mut stale = reply(&input);
        stale["packet"] = json!("stale");
        assert_eq!(
            diagnostics(&input, &stale).unwrap(),
            [
                json!({"code":"stale_packet","path":"/packet","message":"Use the current extraction packet"})
            ]
        );
    }

    #[test]
    fn relationships_must_name_items_of_the_reply_with_the_right_categories() {
        let input = input("上限5回");
        let mut response = reply(&input);
        let base = response["items"][0].clone();
        let item = |key: &str, category: &str, field: &str, targets: Value| {
            let mut item = base.clone();
            item["key"] = json!(key);
            item["classification"]["category"] = json!(category);
            item["classification"][field] = targets;
            item
        };
        response["items"] = json!([
            item("goal", "requirement", "related", json!([])),
            item("impl", "specification", "requirements", json!(["goal"])),
            item(
                "qualified",
                "specification",
                "requirements",
                json!(["doc/goal"])
            ),
            // Another document's items are checked when the documents are assembled.
            item(
                "cross",
                "specification",
                "requirements",
                json!(["other/goal"])
            ),
            item("wrong", "specification", "requirements", json!(["impl"])),
            item("observed", "observation", "requirements", json!(["goal"])),
            item("self", "specification", "related", json!(["self"])),
            item("absent", "specification", "related", json!(["missing"])),
            item("goal", "requirement", "related", json!([])),
        ]);
        let found = diagnostics(&input, &response).unwrap();
        let messages = |index: usize| -> Vec<&str> {
            found
                .iter()
                .filter(|d| d["path"] == format!("/items/{index}"))
                .map(|d| d["message"].as_str().unwrap())
                .collect()
        };
        for index in 0..4 {
            assert_eq!(messages(index), Vec::<&str>::new(), "{index}: {found:?}");
        }
        assert_eq!(messages(4), ["requirement target has wrong category"]);
        assert_eq!(messages(5), ["only specifications implement requirements"]);
        assert_eq!(messages(6), ["unknown or self relationship: self"]);
        assert_eq!(messages(7), ["unknown or self relationship: missing"]);
        assert_eq!(messages(8), ["duplicate item key"]);
        assert!(
            found
                .iter()
                .all(|d| d["code"] == "invalid_item"
                    && d["item"].as_str().unwrap().starts_with("doc/")),
            "{found:?}"
        );
        // An unknown module is reported without hiding the relationship error.
        response["modules"] = json!({});
        let found = diagnostics(&input, &response).unwrap();
        assert!(
            found
                .iter()
                .any(|d| d["path"] == "/items/4" && d["message"] == "unknown module")
        );
        assert!(
            found.iter().any(|d| d["path"] == "/items/4"
                && d["message"] == "requirement target has wrong category")
        );
    }

    #[test]
    fn quantity_findings_keep_only_the_quantity_issues_of_a_report() {
        let input = input("上限5回");
        let mut response = reply(&input);
        assert!(quantity_findings(&input, &response).unwrap().is_empty());
        response["items"][0]["value"]["comparison"] = json!("eq");
        let findings = quantity_findings(&input, &response).unwrap();
        assert!(
            findings
                .iter()
                .any(|f| f["code"] == "quantity_source_mismatch" && f["item"] == "doc/lock"),
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .all(|f| f["code"].as_str().unwrap().contains("quantity"))
        );
        // The report itself carries more than quantity issues.
        let report = reply_report(&input, &response).unwrap();
        assert!(report.issues.len() >= findings.len());
        assert!(!report.ready);
    }
}
