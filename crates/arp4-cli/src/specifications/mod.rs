//! Evidence-preserving specification extraction and deterministic validation.
pub(crate) use render::render_table;
mod capture;
pub use capture::{capture, load_input, load_model, validate_structure_requirements};
mod validation;
use validation::normalized;
pub(crate) use validation::warning_document;
pub use validation::{Indexed, InputIndex, assess};
mod render;
pub use render::{render, source_view};

use crate::data::{array, encoded, hash, read, string};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
#[path = "../specification_quantities.rs"]
mod quantities;
use quantities::quantity_diagnostic;
pub use quantities::{
    QuantityInterpretation, QuantityNormalization, QuantitySemantics, RATE_UNITS, UNITS,
};

pub const PROMPT: &str = include_str!("../../../../surface/prompts/specifications.md");
pub fn schema() -> Value {
    serde_json::from_str(include_str!(
        "../../../../contracts/specification-schema.json"
    ))
    .expect("embedded specification schema")
}

pub(crate) fn table_category_allowed(category: &impl Serialize) -> bool {
    static CATEGORIES: std::sync::LazyLock<Value> =
        std::sync::LazyLock::new(|| schema()["$defs"]["table_category"]["enum"].clone());
    CATEGORIES
        .as_array()
        .expect("table category enum")
        .contains(&serde_json::to_value(category).expect("serializable category"))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub document: String,
    pub location: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<CellContext>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellContext {
    pub sheet: String,
    pub cell: String,
    pub row: u32,
    pub column: u32,
    pub number_format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<crate::native_text::TextPosition>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub schema_version: u32,
    pub revisions: BTreeMap<String, String>,
    pub sources: Vec<Source>,
    pub warnings: Vec<String>,
    pub structure_requirements: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub structures: BTreeMap<String, Value>,
    /// The merged ranges of each sheet that has any, by document and sheet:
    /// recorded once for the sheet rather than with each of its cells.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub merges: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl Source {
    /// Where the source comes in its document's extraction packet.
    pub(crate) fn packet_order(&self) -> (&String, Option<(&String, u32, u32)>, &String) {
        (
            &self.document,
            self.context.as_ref().map(|c| (&c.sheet, c.row, c.column)),
            &self.location,
        )
    }
}

impl Input {
    /// The merged ranges of `sheet` of `document`; none for a sheet without.
    pub fn sheet_merges(&self, document: &str, sheet: &str) -> &[String] {
        self.merges
            .get(document)
            .and_then(|sheets| sheets.get(sheet))
            .map_or(&[], Vec::as_slice)
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub source: String,
    pub start: usize,
    pub end: usize,
    pub quote: String,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Requirement,
    Specification,
    Observation,
    Estimate,
    Reference,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "basis", rename_all = "snake_case", deny_unknown_fields)]
pub enum Condition {
    Composed {
        text: String,
        evidence: Vec<Span>,
        operator: ConditionOperator,
        reason: String,
    },
    Stated {
        text: String,
        evidence: Vec<Span>,
    },
    Unspecified,
    Assumed {
        text: String,
        reason: String,
    },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOperator {
    All,
    Any,
}
/// The point a claim makes: claims with the same key state the same
/// subject, property and condition, so their values must agree. Spec checks
/// and registry approvals compare claims by this one key.
pub(crate) fn claim_key(
    subject: &str,
    property: &str,
    condition: &Condition,
) -> (String, String, String) {
    (
        validation::normalized(subject),
        validation::normalized(property),
        condition.comparison_key(),
    )
}

impl Condition {
    pub(crate) fn evidence(&self) -> Option<&[Span]> {
        match self {
            Self::Stated { evidence, .. } | Self::Composed { evidence, .. } => Some(evidence),
            _ => None,
        }
    }
    fn comparison_key(&self) -> String {
        match self {
            Self::Composed {
                evidence, operator, ..
            } => json!([
                "composed",
                operator,
                evidence
                    .iter()
                    .map(|e| normalized(&e.quote))
                    .collect::<Vec<_>>()
            ])
            .to_string(),
            _ => normalized(self.text())
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect(),
        }
    }
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Stated { text, .. }
            | Self::Composed { text, .. }
            | Self::Assumed { text, .. } => text,
            Self::Unspecified => "原文に明記なし",
        }
    }
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Eq,
    Lt,
    Lte,
    Gt,
    Gte,
    Approx,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AtomicValue {
    Quantity {
        amount: serde_json::Number,
        unit: String,
        comparison: Comparison,
        interpretation: QuantityInterpretation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        basis: Option<Span>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit_basis: Option<Span>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        semantics_basis: Option<Box<Span>>,
        #[serde(default, skip_serializing_if = "QuantitySemantics::is_scalar")]
        semantics: QuantitySemantics,
    },
    /// A source-bound quantity whose interpretation is intentionally pending.
    /// This preserves the claim without pretending that amount/unit semantics
    /// were established or hiding it in a text value.
    QuantityExpression {
        basis: Span,
    },
    Text {
        text: String,
    },
    /// Original cells, not interpreted or normalized numeric claims.
    Table {
        title: Vec<Span>,
        description: Vec<Span>,
        cells: Vec<Span>,
        notes: Vec<Span>,
    },
}
impl AtomicValue {
    pub(crate) fn display(&self) -> String {
        match self {
            Self::Quantity {
                amount,
                unit,
                comparison,
                semantics,
                ..
            } => format!(
                "{} {}{}{}",
                match comparison {
                    Comparison::Eq => "=",
                    Comparison::Lt => "<",
                    Comparison::Lte => "≤",
                    Comparison::Gt => ">",
                    Comparison::Gte => "≥",
                    Comparison::Approx => "約",
                },
                amount,
                unit,
                match semantics {
                    QuantitySemantics::Scalar => "",
                    QuantitySemantics::Mean => "（平均）",
                    QuantitySemantics::Period => "（周期）",
                }
            ),
            Self::QuantityExpression { basis } => format!("数量解釈待ち: {}", basis.quote),
            Self::Text { text } => text.clone(),
            Self::Table { cells, .. } => format!("原表（{}セル、数値の再解釈なし）", cells.len()),
        }
    }
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Quantity {
                amount,
                unit,
                comparison,
                semantics,
                ..
            } => {
                let number = if amount.is_f64() {
                    amount.as_f64().unwrap().to_string()
                } else {
                    amount.to_string()
                };
                let (number, unit) = quantities::canonical_unit(&number, unit);
                json!(["quantity", number, unit, comparison, semantics]).to_string()
            }
            Self::QuantityExpression { basis } => {
                json!(["quantity_expression", basis.quote]).to_string()
            }
            Self::Text { text } => json!([
                "text",
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            ])
            .to_string(),
            Self::Table {
                title,
                description,
                cells,
                notes,
            } => json!(["table", title, description, cells, notes]).to_string(),
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub kind: Kind,
    pub subject: String,
    pub property: String,
    pub condition: Condition,
    pub value: AtomicValue,
    pub statement: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<String>,
    pub requirements: Vec<String>,
    pub evidence: Vec<Span>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exclusion {
    pub evidence: Span,
    pub reason: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub source: String,
    pub reviewer: String,
    pub rationale: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub candidates: Vec<String>,
    pub selected: String,
    pub reviewer: String,
    pub rationale: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub schema_version: u32,
    pub input_hash: String,
    pub items: Vec<Item>,
    pub exclusions: Vec<Exclusion>,
    pub audits: Vec<Audit>,
    pub decisions: Vec<Decision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewRecord>,
}
/// Explicit omissions are review policy, never source-text exclusions.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewPlan {
    pub omitted_sources: BTreeMap<String, String>,
}
impl ReviewPlan {
    pub fn validate(&self, input: &Input) -> Result<()> {
        let known: BTreeSet<&str> = if self.omitted_sources.is_empty() {
            BTreeSet::new()
        } else {
            input.sources.iter().map(|s| s.id.as_str()).collect()
        };
        for (source, reason) in &self.omitted_sources {
            ensure!(
                known.contains(source.as_str()),
                "unknown review omission source"
            );
            validation::nonempty(reason)?;
        }
        Ok(())
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewRecord {
    pub content_hash: String,
    pub plan: ReviewPlan,
    pub global: bool,
    pub findings: Vec<Value>,
    pub replies: Vec<Value>,
}
pub fn review_content_hash(model: &Model) -> String {
    let mut value = serde_json::to_value(model).expect("serializable model");
    value.as_object_mut().unwrap().remove("review");
    value.as_object_mut().unwrap().remove("audits");
    hash(&encoded(&value))
}
#[derive(Debug, Serialize)]
pub struct Report {
    pub ready: bool,
    pub assurance: Value,
    pub summary: BTreeMap<String, usize>,
    pub coverage: Value,
    pub issues: Vec<Value>,
    /// Numbers in text values that fixed lexical rules excluded from quantity checks.
    pub quantity_exemptions: Vec<Value>,
}

/// `coverage` of a [`Report`] as a response gives it: its counts, and only
/// when all is asked for (`whole`) the row of each source, `matrix`. The rows
/// grow with the input, and would push the counts out of the response with them.
pub fn told_coverage(mut coverage: Value, whole: bool) -> Value {
    if !whole && let Some(coverage) = coverage.as_object_mut() {
        coverage.remove("matrix");
    }
    coverage
}

/// The results of `spec check` a project keeps for its later pages.
const ASSESSED_KEPT: usize = 8;

/// The assessment of the files `input` and `model` that a page of `spec
/// check` shows: whether it is ready, its assurance, summary, coverage and
/// issues. Every page otherwise assesses the whole model again, so reading
/// all pages took time in proportion to the pages times the model. Inside a
/// project (a folder above the model holding `.arp/config.yml`) it is saved in
/// the project's cache under the hash of both files and the program, and read
/// back while they are the same; elsewhere it is assessed each time.
pub fn page_assessment(input: &std::path::Path, model: &std::path::Path) -> Result<Value> {
    let assessed = || -> Result<Value> {
        let report = assess(&load_input(input)?, &load_model(model)?)?;
        Ok(
            json!({"ready":report.ready,"assurance":report.assurance,"summary":report.summary,
            "coverage":report.coverage,"issues":report.issues}),
        )
    };
    let Some(arp) = std::path::absolute(model).ok().and_then(|path| {
        path.ancestors()
            .skip(1)
            .map(|folder| folder.join(".arp"))
            .find(|arp| arp.join("config.yml").is_file())
    }) else {
        return assessed();
    };
    let directory = crate::data::under(&arp, "cache/spec-check")?;
    let bytes = |path: &std::path::Path| {
        std::fs::read(path).map_err(|error| crate::data::unread(error, path))
    };
    let key = hash(&encoded(&json!({"program":crate::data::program()?,
        "input":hash(&bytes(input)?),"model":hash(&bytes(model)?)})));
    crate::data::kept_result(&directory, &key, ASSESSED_KEPT, assessed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ID capture gives the source of `document` at `location`.
    pub(super) fn id(document: &str, location: &str) -> String {
        hash(&encoded(&json!([document, location])))
    }

    /// A source of `document` at `location` holding `text`.
    pub(super) fn source(document: &str, location: &str, text: &str) -> Value {
        json!({"id":id(document, location),"document":document,"location":location,"text":text})
    }

    /// The source of the value of the cell at `row` and `column` of `sheet`.
    pub(super) fn cell(document: &str, sheet: &str, row: u32, column: u32, text: &str) -> Value {
        let mut cell = source(
            document,
            &format!("/sheets/{sheet}/cells/{row}-{column}/value"),
            text,
        );
        cell["context"] = json!({"sheet":sheet,"cell":format!("R{row}C{column}"),"row":row,
            "column":column,"number_format":"General"});
        cell
    }

    /// The input holding `sources`, with a revision and no structure
    /// requirement for each document they name.
    pub(super) fn input(sources: &[Value]) -> Input {
        let documents: BTreeSet<&str> = sources
            .iter()
            .map(|s| s["document"].as_str().unwrap())
            .collect();
        serde_json::from_value(json!({"schema_version":1,
            "revisions":documents.iter().map(|d| (d.to_string(), json!("a".repeat(64)))).collect::<serde_json::Map<_, _>>(),
            "structure_requirements":documents.iter().map(|d| (d.to_string(), json!([]))).collect::<serde_json::Map<_, _>>(),
            "sources":sources,"warnings":[]}))
        .unwrap()
    }

    /// A span of `source` quoting the first occurrence of `quote`, with
    /// offsets counted in characters as a model records them.
    pub(super) fn span(source: &Value, quote: &str) -> Value {
        let text = source["text"].as_str().unwrap();
        let byte = text
            .find(quote)
            .unwrap_or_else(|| panic!("{quote} in {text}"));
        let start = text[..byte].chars().count();
        json!({"source":source["id"],"start":start,"end":start + quote.chars().count(),"quote":quote})
    }

    /// An item stating `text` of `subject` and `property` without a
    /// condition, citing `evidence`.
    pub(super) fn item(
        id: &str,
        kind: &str,
        subject: &str,
        property: &str,
        text: &str,
        evidence: Vec<Value>,
    ) -> Value {
        json!({"id":id,"kind":kind,"subject":subject,"property":property,
            "condition":{"basis":"unspecified"},"value":{"kind":"text","text":text},
            "statement":"文","requirements":[],"evidence":evidence})
    }

    /// A model of `items` written against `input`, without exclusions,
    /// audits or decisions.
    pub(super) fn model(input: &Input, items: Vec<Value>) -> Value {
        json!({"schema_version":1,"input_hash":hash(&encoded(&serde_json::to_value(input).unwrap())),
            "items":items,"exclusions":[],"audits":[],"decisions":[]})
    }

    pub(super) fn parsed(model: &Value) -> Model {
        serde_json::from_value(model.clone()).unwrap()
    }

    /// Why assessing `model` against `input` is refused.
    pub(super) fn refusal(input: &Input, model: &Value) -> String {
        format!(
            "{:#}",
            assess(input, &parsed(model)).expect_err("assessment refused")
        )
    }

    fn condition(value: Value) -> Condition {
        serde_json::from_value(value).unwrap()
    }

    fn value(value: Value) -> AtomicValue {
        serde_json::from_value(value).unwrap()
    }

    fn quantity(amount: Value, unit: &str, comparison: &str) -> AtomicValue {
        value(
            json!({"kind":"quantity","amount":amount,"unit":unit,"comparison":comparison,
            "interpretation":{"kind":"canonical"}}),
        )
    }

    #[test]
    fn claims_compare_subject_property_and_stated_condition_without_case_or_spacing() {
        let unspecified = condition(json!({"basis":"unspecified"}));
        assert_eq!(
            claim_key("Login  Screen", "MODE", &unspecified),
            claim_key("login screen", "mode", &unspecified)
        );
        assert_ne!(
            claim_key("login", "mode", &unspecified),
            claim_key("logout", "mode", &unspecified)
        );
        let stated = |text: &str| {
            condition(
                json!({"basis":"stated","text":text,"evidence":[{"source":"a".repeat(64),
                "start":0,"end":1,"quote":"x"}]}),
            )
        };
        // Spacing inside the condition does not make it another condition.
        assert_eq!(
            claim_key("login", "mode", &stated("夜間 に限る")),
            claim_key("login", "mode", &stated("夜間に限る"))
        );
        assert_ne!(
            claim_key("login", "mode", &stated("夜間に限る")),
            claim_key("login", "mode", &stated("日中に限る"))
        );
        // A condition the original does not state reads as such, and is the
        // same point as an assumed condition saying exactly that.
        assert_eq!(unspecified.text(), "原文に明記なし");
        assert!(unspecified.evidence().is_none());
    }

    #[test]
    fn composed_conditions_compare_by_operator_and_fragments_not_by_their_wording() {
        let composed = |text: &str, operator: &str, quotes: [&str; 2]| {
            condition(
                json!({"basis":"composed","text":text,"operator":operator,"reason":"併記",
                "evidence":quotes.iter().map(|q| json!({"source":"a".repeat(64),"start":0,
                    "end":q.chars().count(),"quote":q})).collect::<Vec<_>>()}),
            )
        };
        let key = |c: &Condition| claim_key("s", "p", c);
        let both = composed("平日かつ日中", "all", ["平日", "日中"]);
        assert_eq!(
            key(&both),
            key(&composed("日中の平日", "all", ["平日", "日中"]))
        );
        // Fragments compare apart from case and spacing, as subjects do.
        assert_eq!(
            key(&composed("x", "all", ["Week  Day", "DAY"])),
            key(&composed("y", "all", ["week day", "day"]))
        );
        assert_ne!(
            key(&both),
            key(&composed("平日かつ日中", "any", ["平日", "日中"]))
        );
        assert_ne!(
            key(&both),
            key(&composed("平日かつ夜間", "all", ["平日", "夜間"]))
        );
        assert_eq!(both.evidence().map(<[Span]>::len), Some(2));
    }

    #[test]
    fn values_display_their_comparison_semantics_and_pending_or_tabular_form() {
        let mean = value(
            json!({"kind":"quantity","amount":5,"unit":"回","comparison":"lte",
            "interpretation":{"kind":"canonical"},"semantics":"mean"}),
        );
        assert_eq!(mean.display(), "≤ 5回（平均）");
        for (comparison, expected) in [
            ("eq", "= 1.5秒"),
            ("lt", "< 1.5秒"),
            ("gt", "> 1.5秒"),
            ("gte", "≥ 1.5秒"),
            ("approx", "約 1.5秒"),
        ] {
            assert_eq!(quantity(json!(1.5), "秒", comparison).display(), expected);
        }
        let span = json!({"source":"a".repeat(64),"start":0,"end":3,"quote":"約五回"});
        assert_eq!(
            value(json!({"kind":"quantity_expression","basis":span})).display(),
            "数量解釈待ち: 約五回"
        );
        assert_eq!(
            value(
                json!({"kind":"table","title":[],"description":[],"cells":[span, span],"notes":[]})
            )
            .display(),
            "原表（2セル、数値の再解釈なし）"
        );
    }

    #[test]
    fn equal_amounts_written_differently_share_a_value_key() {
        assert_eq!(
            quantity(json!(5), "回", "lte").key(),
            quantity(json!(5.0), "回", "lte").key()
        );
        // Fixed time units compare in milliseconds.
        assert_eq!(
            quantity(json!(1.5), "秒", "lte").key(),
            quantity(json!(1500), "ミリ秒", "lte").key()
        );
        assert_ne!(
            quantity(json!(5), "回", "lte").key(),
            quantity(json!(5), "回", "lt").key()
        );
        assert_ne!(
            quantity(json!(5), "回", "lte").key(),
            quantity(json!(5), "件", "lte").key()
        );
        let text = |t: &str| value(json!({"kind":"text","text":t})).key();
        assert_eq!(text("許可 する"), text("許可\n  する"));
        // Text values are compared with their case: codes differ by it.
        assert_ne!(text("Allow"), text("allow"));
    }

    #[test]
    fn only_observations_estimates_and_references_may_hold_tables() {
        for (kind, allowed) in [
            (Kind::Observation, true),
            (Kind::Estimate, true),
            (Kind::Reference, true),
            (Kind::Requirement, false),
            (Kind::Specification, false),
        ] {
            assert_eq!(table_category_allowed(&kind), allowed, "{kind:?}");
        }
    }

    #[test]
    fn a_review_plan_may_omit_only_known_sources_for_a_stated_reason() {
        let source = source("doc", "/text", "本文");
        let input = input(std::slice::from_ref(&source));
        let plan = |source: &str, reason: &str| ReviewPlan {
            omitted_sources: BTreeMap::from([(source.to_owned(), reason.to_owned())]),
        };
        let known = source["id"].as_str().unwrap();
        plan(known, "表紙のみ").validate(&input).unwrap();
        ReviewPlan::default().validate(&input).unwrap();
        let unknown = format!(
            "{:#}",
            plan(&id("doc", "/other"), "表紙のみ")
                .validate(&input)
                .unwrap_err()
        );
        assert_eq!(unknown, "unknown review omission source");
        for reason in ["", " 表紙のみ", "表紙のみ\n"] {
            assert!(plan(known, reason).validate(&input).is_err(), "{reason:?}");
        }
    }

    #[test]
    fn the_review_content_hash_ignores_the_review_and_audits_but_not_the_items() {
        let source = source("doc", "/text", "本文");
        let input = input(std::slice::from_ref(&source));
        let mut value = model(
            &input,
            vec![item(
                "S1",
                "specification",
                "対象",
                "属性",
                "値",
                vec![span(&source, "本文")],
            )],
        );
        let reviewed = review_content_hash(&parsed(&value));
        value["audits"] = json!([{"source":source["id"],"reviewer":"r","rationale":"照合"}]);
        value["review"] = json!({"content_hash":reviewed,"plan":{"omitted_sources":{}},
            "global":true,"findings":[],"replies":[]});
        assert_eq!(review_content_hash(&parsed(&value)), reviewed);
        value["items"][0]["value"]["text"] = json!("別の値");
        assert_ne!(review_content_hash(&parsed(&value)), reviewed);
    }

    #[test]
    fn a_sheet_without_merges_has_none() {
        let mut input = input(&[source("doc", "/text", "本文")]);
        input.merges = BTreeMap::from([(
            "doc".to_owned(),
            BTreeMap::from([("表".to_owned(), vec!["A1:B1".to_owned()])]),
        )]);
        assert_eq!(input.sheet_merges("doc", "表"), ["A1:B1"]);
        assert!(input.sheet_merges("doc", "別表").is_empty());
        assert!(input.sheet_merges("other", "表").is_empty());
    }

    /// Writes `input` and a ready model of it under `folder`, returning their paths.
    fn files(folder: &std::path::Path) -> (PathBuf, PathBuf, Value) {
        let source = source("doc", "/text", "本文");
        let input = input(std::slice::from_ref(&source));
        let mut model = model(
            &input,
            vec![item(
                "S1",
                "specification",
                "対象",
                "属性",
                "値",
                vec![span(&source, "本文")],
            )],
        );
        model["audits"] = json!([{"source":source["id"],"reviewer":"r","rationale":"照合"}]);
        std::fs::create_dir_all(folder).unwrap();
        let (input_path, model_path) = (folder.join("input.json"), folder.join("model.json"));
        std::fs::write(&input_path, encoded(&serde_json::to_value(&input).unwrap())).unwrap();
        std::fs::write(&model_path, encoded(&model)).unwrap();
        (input_path, model_path, model)
    }

    #[test]
    fn an_assessment_in_a_project_is_saved_and_read_back_while_its_files_are_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join(".arp")).unwrap();
        std::fs::write(temp.path().join(".arp/config.yml"), "{}\n").unwrap();
        let (input, model, mut value) = files(&temp.path().join("specs"));
        let assessed = page_assessment(&input, &model).unwrap();
        assert_eq!(assessed["ready"], true);
        let cache = temp.path().join(".arp/cache/spec-check");
        let saved: Vec<_> = std::fs::read_dir(&cache).unwrap().flatten().collect();
        assert_eq!(saved.len(), 1);
        // What is saved is what is read back: a changed record proves it was read.
        let path = saved[0].path();
        let mut record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        record["result"]["ready"] = json!("saved");
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert_eq!(page_assessment(&input, &model).unwrap()["ready"], "saved");
        // A changed model is assessed again under another key.
        value["audits"] = json!([]);
        std::fs::write(&model, encoded(&value)).unwrap();
        let reassessed = page_assessment(&input, &model).unwrap();
        assert_eq!(reassessed["ready"], false);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 2);
    }

    #[test]
    fn an_assessment_outside_a_project_saves_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let (input, model, _) = files(temp.path());
        let assessed = page_assessment(&input, &model).unwrap();
        assert_eq!(assessed["ready"], true);
        assert_eq!(assessed["issues"], json!([]));
        assert!(!temp.path().join(".arp").exists());
    }
}
