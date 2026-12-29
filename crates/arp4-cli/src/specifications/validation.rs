use super::*;
use foldhash::{HashMap, HashSet};
use std::cell::OnceCell;

pub(super) fn nonempty(value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && value == value.trim(),
        "empty or untrimmed text"
    );
    Ok(())
}
pub(super) fn normalized(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn assess(input: &Input, model: &Model) -> Result<Report> {
    InputIndex::new(input)?.of(input).assess(model)
}

/// Positions in the input by document.
type Positions = BTreeMap<String, Vec<usize>>;

/// What assessing a model reads from its input besides the sources: the
/// input's hash and where each source is, by ID and by document. A command
/// checks the replies of every document against one input; building this
/// once spares hashing and indexing the whole input again for each reply.
pub struct InputIndex {
    hash: String,
    /// The position of the last source with each ID, as a map of the sources keeps it.
    by_id: HashMap<String, usize>,
    /// The positions of each document's sources in packet order, made when first read.
    documents: OnceCell<Positions>,
    /// The warnings naming no document and those of each document, made when first read.
    warnings: OnceCell<(Vec<usize>, Positions)>,
}

impl InputIndex {
    pub fn new(input: &Input) -> Result<Self> {
        Ok(Self {
            hash: hash(&encoded(&serde_json::to_value(input)?)),
            by_id: input
                .sources
                .iter()
                .enumerate()
                .map(|(position, source)| (source.id.clone(), position))
                .collect(),
            documents: OnceCell::new(),
            warnings: OnceCell::new(),
        })
    }
    /// The input with this index, which must be the one it was built from.
    pub fn of<'a>(&'a self, input: &'a Input) -> Indexed<'a> {
        Indexed { input, index: self }
    }
}

/// An input with its [`InputIndex`].
#[derive(Clone, Copy)]
pub struct Indexed<'a> {
    pub input: &'a Input,
    index: &'a InputIndex,
}

/// The claims of a model with what checking it has marked.
struct Checked<'a, 'm> {
    /// Marks of the characters of each cited source: 1 cited, 2 excluded.
    coverage: BTreeMap<&'a str, Vec<u8>>,
    items: BTreeMap<&'m str, &'m Item>,
    groups: BTreeMap<(String, String, String), Vec<&'m Item>>,
}

impl<'a> Indexed<'a> {
    pub fn hash(&self) -> &'a str {
        &self.index.hash
    }
    pub fn source(&self, id: &str) -> Option<&'a Source> {
        let input = self.input;
        self.index.by_id.get(id).map(|&i| &input.sources[i])
    }
    /// The sources of `document` in the order its extraction packet lists them.
    pub fn rows(&self, document: &str) -> Result<Vec<&'a Source>> {
        let input = self.input;
        Ok(self
            .positions(document)?
            .iter()
            .map(|&i| &input.sources[i])
            .collect())
    }
    /// The source at each position of [`Self::rows`], without collecting them.
    pub(crate) fn row_at(
        &self,
        document: &str,
    ) -> Result<impl Fn(usize) -> Option<&'a Source> + use<'a>> {
        let input = self.input;
        let positions = self.positions(document)?;
        Ok(move |i: usize| positions.get(i).map(|&p| &input.sources[p]))
    }
    fn positions(&self, document: &str) -> Result<&'a [usize]> {
        let input = self.input;
        let index = self.index;
        let documents = index.documents.get_or_init(|| {
            let mut documents = BTreeMap::<String, Vec<usize>>::new();
            for (position, source) in input.sources.iter().enumerate() {
                documents
                    .entry(source.document.clone())
                    .or_default()
                    .push(position);
            }
            for positions in documents.values_mut() {
                positions.sort_by_key(|&i| input.sources[i].packet_order());
            }
            documents
        });
        let positions = documents.get(document).map_or(&[][..], Vec::as_slice);
        ensure!(!positions.is_empty(), "unknown document or empty input");
        Ok(positions)
    }
    /// The warnings an extraction packet of `document` lists, in input order:
    /// those naming no document of the input and those naming `document`.
    pub fn warnings(&self, document: &str) -> Vec<&'a String> {
        let input = self.input;
        let (shared, named) = self.index.warnings.get_or_init(|| {
            let mut shared = Vec::new();
            let mut named = BTreeMap::<String, Vec<usize>>::new();
            for (position, warning) in input.warnings.iter().enumerate() {
                match warning_document(input, warning) {
                    Some(document) => named.entry(document.clone()).or_default().push(position),
                    None => shared.push(position),
                }
            }
            (shared, named)
        });
        let mut positions: Vec<usize> = shared
            .iter()
            .chain(named.get(document).into_iter().flatten())
            .copied()
            .collect();
        positions.sort_unstable();
        positions.into_iter().map(|i| &input.warnings[i]).collect()
    }
    pub fn assess(&self, model: &Model) -> Result<Report> {
        let Checked {
            mut coverage,
            items,
            groups,
        } = self.checked(model)?;
        let input = self.input;
        let sources: BTreeMap<_, _> = input.sources.iter().map(|s| (s.id.as_str(), s)).collect();
        self.report(model, &sources, &mut coverage, &items, &groups)
    }
    /// Whether `model` is well formed against the input, as [`assess`] checks
    /// it, without assessing its coverage. Decisions, audits and a review
    /// record are checked only by [`assess`].
    pub(crate) fn check(&self, model: &Model) -> Result<()> {
        self.checked(model).map(drop)
    }
    fn checked<'m>(&self, model: &'m Model) -> Result<Checked<'a, 'm>> {
        let value = serde_json::to_value(model)?;
        static VALIDATOR: std::sync::LazyLock<jsonschema::Validator> =
            std::sync::LazyLock::new(|| {
                jsonschema::validator_for(&schema()).expect("embedded model schema")
            });
        let validator = &*VALIDATOR;
        if let Err(error) = validator.validate(&value) {
            let told = crate::data::Violation::of(&error, true, &|_| String::new());
            anyhow::bail!("model {}: {}", told.path, told.message);
        }
        ensure!(
            model.schema_version == 1,
            "unsupported model version; schema_version 1 required"
        );
        ensure!(
            model.input_hash == self.index.hash,
            "input hash mismatch; rebuild/review against current input"
        );
        // Only the cited sources are marked; the others stay uncovered.
        let mut coverage = BTreeMap::<&str, Vec<u8>>::new();
        let mut source_chars = BTreeMap::<&str, Vec<char>>::new();
        let mut span = |s: &Span, excluded: bool| -> Result<()> {
            let source = self
                .source(s.source.as_str())
                .context("unknown evidence source")?;
            let chars = source_chars
                .entry(source.id.as_str())
                .or_insert_with(|| source.text.chars().collect());
            ensure!(
                s.start < s.end && s.end <= chars.len(),
                "invalid Unicode character span {}: the source holds {} characters",
                quotation(s, source),
                chars.len()
            );
            ensure!(
                chars[s.start..s.end].iter().copied().eq(s.quote.chars()),
                "evidence quote mismatch {}: the source reads {:?} there",
                quotation(s, source),
                chars[s.start..s.end].iter().take(80).collect::<String>()
            );
            let marks = coverage
                .entry(source.id.as_str())
                .or_insert_with(|| vec![0; chars.len()]);
            for mark in &mut marks[s.start..s.end] {
                ensure!(
                    *mark != 2 && (!excluded || *mark == 0),
                    "excluded span overlaps another disposition: document={}, source={}, location={}, range={}..{}, quote={:?}",
                    source.document,
                    s.source,
                    source.location,
                    s.start,
                    s.end,
                    s.quote
                );
                *mark = if excluded { 2 } else { 1 };
            }
            Ok(())
        };
        let mut items = BTreeMap::new();
        let mut groups: BTreeMap<_, Vec<&Item>> = BTreeMap::new();
        for item in &model.items {
            if let Some(name) = &item.name {
                nonempty(name)?;
            }
            for text in [
                &item.id,
                &item.subject,
                &item.property,
                item.condition.text(),
                &item.statement,
            ] {
                nonempty(text)?;
            }
            if let Some(verification) = &item.verification {
                nonempty(verification)?;
            }
            ensure!(
                items.insert(item.id.as_str(), item).is_none(),
                "duplicate item ID"
            );
            ensure!(!item.evidence.is_empty(), "item needs evidence");
            for evidence in &item.evidence {
                span(evidence, false)?;
            }
            if let AtomicValue::Table {
                title,
                description,
                cells,
                notes,
            } = &item.value
            {
                ensure!(
                    table_category_allowed(&item.kind),
                    "table category is not allowed by the specification contract"
                );
                ensure!(!cells.is_empty(), "table body must contain original cells");
                let mut seen = BTreeSet::new();
                let mut sheet = None;
                // The item's evidence spans, looked up for each cell rather than scanned.
                let evidence: HashSet<_> = item
                    .evidence
                    .iter()
                    .map(|e| (e.source.as_str(), e.start, e.end))
                    .collect();
                for cell in title.iter().chain(description).chain(cells).chain(notes) {
                    span(cell, false)?;
                    let source = self
                        .source(cell.source.as_str())
                        .context("unknown evidence source")?;
                    let context = source
                        .context
                        .as_ref()
                        .context("table cell needs original grid context")?;
                    let identity = (&source.document, &context.sheet);
                    ensure!(
                        sheet.is_none_or(|old| old == identity),
                        "table cells must belong to one document/sheet"
                    );
                    sheet = Some(identity);
                    ensure!(
                        seen.insert((&cell.source, cell.start, cell.end)),
                        "duplicate table cell across or within parts"
                    );
                    ensure!(
                        cell.start == 0
                            && cell.end == source.text.chars().count()
                            && cell.quote == source.text,
                        "table cells must preserve the complete original text"
                    );
                    ensure!(
                        evidence.contains(&(cell.source.as_str(), cell.start, cell.end)),
                        "table cell must be contained in item evidence"
                    );
                }
            }
            if let AtomicValue::Quantity {
                basis: Some(basis), ..
            } = &item.value
            {
                span(basis, false)?;
                ensure!(
                    item.evidence.iter().any(|e| e.source == basis.source
                        && e.start <= basis.start
                        && e.end >= basis.end),
                    "quantity basis must be contained in item evidence: {}",
                    item.id
                );
            }
            if let AtomicValue::QuantityExpression { basis } = &item.value {
                span(basis, false)?;
                ensure!(
                    item.evidence.iter().any(|e| e.source == basis.source
                        && e.start <= basis.start
                        && e.end >= basis.end),
                    "quantity expression basis must be contained in item evidence: {}",
                    item.id
                );
            }
            if let AtomicValue::Quantity {
                unit_basis: Some(basis),
                unit,
                interpretation,
                ..
            } = &item.value
            {
                span(basis, false)?;
                ensure!(
                    basis.quote == *unit
                        && item.evidence.iter().any(|e| e.source == basis.source
                            && e.start <= basis.start
                            && e.end >= basis.end),
                    "unit basis must quote the unit and be contained in item evidence: {}",
                    item.id
                );
                if *interpretation == QuantityInterpretation::OpaqueUnit {
                    ensure!(
                        !basis.quote.is_empty(),
                        "opaque quantity needs a non-empty unit basis: {}",
                        item.id
                    );
                }
            } else if let AtomicValue::Quantity {
                interpretation: QuantityInterpretation::OpaqueUnit,
                ..
            } = &item.value
            {
                ensure!(
                    false,
                    "opaque quantity needs unit_basis: {}. Add unit_basis, a span of the source quoting the unit alone, when the unit is outside the built-in vocabulary; when the source writes a number with a common unit (such as 3 秒以内), set interpretation to {{\"kind\":\"canonical\"}} instead, which needs none",
                    item.id
                );
            }
            if let AtomicValue::Quantity {
                semantics_basis: Some(basis),
                ..
            } = &item.value
            {
                span(basis, false)?;
                ensure!(
                    item.evidence.iter().any(|e| e.source == basis.source
                        && e.start <= basis.start
                        && e.end >= basis.end),
                    "semantics basis must be contained in item evidence: {}",
                    item.id
                );
            }
            if let Condition::Stated { text, evidence } = &item.condition {
                ensure!(
                    !evidence.is_empty(),
                    "stated condition needs evidence: {}",
                    item.id
                );
                for evidence in evidence {
                    span(evidence, false)?;
                }
                let compact =
                    |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
                // Agents gave the bare source ID, which quotes the whole
                // source, for a condition that is part of it.
                if !evidence.iter().any(|s| compact(&s.quote) == compact(text)) {
                    let first = &evidence[0];
                    let quoted: String = first.quote.chars().take(60).collect();
                    let more = if first.quote.chars().count() > 60 {
                        "…"
                    } else {
                        ""
                    };
                    anyhow::bail!(
                        "condition must match an exact source quote (whitespace may differ): {}. Its evidence quotes \"{quoted}{more}\", not the condition text; a bare source ID such as \"s4\" quotes the whole source. Give {{\"source\":\"s4\",\"quote\":\"<the condition text as the source writes it>\"}} with the ID of the source holding it",
                        item.id
                    );
                }
            }
            if let Condition::Composed {
                evidence, reason, ..
            } = &item.condition
            {
                nonempty(reason)?;
                ensure!(
                    evidence.len() >= 2,
                    "composed condition needs at least two source fragments"
                );
                for fragment in evidence {
                    span(fragment, false)?;
                    ensure!(
                        item.evidence.iter().any(|e| e.source == fragment.source
                            && e.start <= fragment.start
                            && e.end >= fragment.end),
                        "composed condition fragment must be contained in item evidence: {}",
                        item.id
                    );
                }
            }
            // Raw tables do not assert one scalar property; global review checks overlapping tables.
            if matches!(item.value, AtomicValue::Table { .. }) {
                continue;
            }
            groups
                .entry(claim_key(&item.subject, &item.property, &item.condition))
                .or_default()
                .push(item);
        }
        for exclusion in &model.exclusions {
            nonempty(&exclusion.reason)?;
            span(&exclusion.evidence, true)?;
        }
        for item in &model.items {
            let mut refs = BTreeSet::new();
            ensure!(
                item.kind == Kind::Specification || item.requirements.is_empty(),
                "only specifications can implement requirements"
            );
            for target in &item.requirements {
                ensure!(
                    refs.insert(target)
                        && items
                            .get(target.as_str())
                            .is_some_and(|t| t.kind == Kind::Requirement && t.id != item.id),
                    "invalid requirement reference"
                );
            }
        }
        Ok(Checked {
            coverage,
            items,
            groups,
        })
    }
    fn report<'m>(
        &self,
        model: &'m Model,
        sources: &BTreeMap<&'a str, &'a Source>,
        coverage: &mut BTreeMap<&'a str, Vec<u8>>,
        items: &BTreeMap<&'m str, &'m Item>,
        groups: &BTreeMap<(String, String, String), Vec<&'m Item>>,
    ) -> Result<Report> {
        let input = self.input;
        let mut issues = vec![];
        let mut quantity_exemptions = vec![];
        for item in &model.items {
            if let Some(issue) = quantity_diagnostic(item, sources) {
                issues.push(issue);
            }
            quantity_exemptions.extend(quantities::quantity_exemptions(item));
            if let Condition::Assumed { .. } = &item.condition {
                issues.push(json!({"code":"assumed_condition", "item":item.id}));
            }
        }
        let mut decided = BTreeSet::new();
        for decision in &model.decisions {
            nonempty(&decision.reviewer)?;
            nonempty(&decision.rationale)?;
            let candidates: BTreeSet<_> = decision.candidates.iter().map(String::as_str).collect();
            ensure!(
                candidates.len() >= 2
                    && candidates.len() == decision.candidates.len()
                    && candidates.contains(decision.selected.as_str()),
                "invalid conflict decision"
            );
            let group = items
                .get(decision.selected.as_str())
                .and_then(|item| {
                    groups.get(&claim_key(&item.subject, &item.property, &item.condition))
                })
                .filter(|group| {
                    group.len() == candidates.len()
                        && group
                            .iter()
                            .all(|item| candidates.contains(item.id.as_str()))
                })
                .context("decision must cover exactly one complete conflict group")?;
            ensure!(
                group
                    .iter()
                    .map(|i| i.value.key())
                    .collect::<BTreeSet<_>>()
                    .len()
                    > 1,
                "decision does not describe conflicting values"
            );
            ensure!(decided.insert(candidates), "duplicate conflict decision");
        }
        for group in groups.values().filter(|g| g.len() > 1) {
            let candidates: BTreeSet<_> = group.iter().map(|i| i.id.as_str()).collect();
            let values: BTreeSet<_> = group.iter().map(|i| i.value.key()).collect();
            if values.len() < group.len() {
                issues.push(json!({"code":"duplicate_claim", "items":candidates}));
            }
            if values.len() > 1 && !decided.contains(&candidates) {
                issues.push(json!({"code":"conflict", "items":candidates}));
            }
        }
        let rejected: BTreeSet<_> = model
            .decisions
            .iter()
            .flat_map(|d| d.candidates.iter().filter(|id| *id != &d.selected))
            .collect();
        for item in &model.items {
            if !rejected.contains(&item.id) {
                for requirement in &item.requirements {
                    if rejected.contains(requirement) {
                        issues.push(json!({"code":"rejected_requirement", "item":item.id,"requirement":requirement}));
                    }
                }
            }
        }
        let mut audited = BTreeSet::new();
        for audit in &model.audits {
            nonempty(&audit.reviewer)?;
            nonempty(&audit.rationale)?;
            ensure!(
                sources.contains_key(audit.source.as_str())
                    && audited.insert(audit.source.as_str()),
                "invalid or duplicate source audit"
            );
        }
        let mut total_characters = 0usize;
        let mut omitted = BTreeMap::new();
        if let Some(review) = &model.review {
            review.plan.validate(input)?;
            if review.content_hash != review_content_hash(model) {
                issues.push(json!({"code":"stale_semantic_review"}));
            }
            if !review.global {
                issues.push(json!({"code":"missing_global_review"}));
            }
            for finding in review
                .findings
                .iter()
                .filter(|f| f["action"] != "improvement")
            {
                issues.push(json!({"code":"semantic_review_finding","finding":finding}));
            }
            omitted = review.plan.omitted_sources.clone();
        }
        let mut covered_characters = 0usize;
        let mut complete_sources = 0usize;
        let mut coverage_matrix = Vec::new();
        for source in &input.sources {
            let marks = &*coverage
                .entry(source.id.as_str())
                .or_insert_with(|| vec![0; sources[source.id.as_str()].text.chars().count()]);
            let missing: Vec<_> = source
                .text
                .chars()
                .enumerate()
                .filter(|(i, c)| !c.is_whitespace() && marks[*i] == 0)
                .map(|(i, _)| i)
                .collect();
            let total = source.text.chars().filter(|c| !c.is_whitespace()).count();
            let uncovered_ranges = {
                let mut ranges: Vec<[usize; 2]> = vec![];
                for position in &missing {
                    if let Some(last) = ranges.last_mut().filter(|last| last[1] == *position) {
                        last[1] += 1;
                    } else {
                        ranges.push([*position, *position + 1]);
                    }
                }
                ranges
            };
            total_characters += total;
            covered_characters += total - missing.len();
            if missing.is_empty() {
                complete_sources += 1;
            }
            if !missing.is_empty() {
                issues.push(json!({"code":"uncovered_text", "source":source.id,"document":source.document,"location":source.location,"ranges":uncovered_ranges,"count":missing.len()}));
            }
            let audited_source = audited.contains(source.id.as_str());
            if !audited_source && !omitted.contains_key(&source.id) {
                issues.push(json!({"code":"missing_semantic_audit", "source":source.id}));
            }
            let status = match (missing.is_empty(), audited_source) {
                (true, true) => "covered_and_audited",
                (true, false) => "covered_not_audited",
                (false, true) => "partially_covered_and_audited",
                (false, false) => "partially_covered_not_audited",
            };
            coverage_matrix.push(json!({
                "source": source.id,
                "document": source.document,
                "location": source.location,
                "characters": total,
                "covered_characters": total - missing.len(),
                "uncovered_characters": missing.len(),
                "uncovered_ranges": uncovered_ranges,
                "audited": audited_source,
                "review_required": !omitted.contains_key(&source.id),
                "review_omission_reason": omitted.get(&source.id),
                "status": status,
            }));
        }
        if model.items.is_empty() {
            issues.push(json!({"code":"no_items"}));
        }
        // Routing metadata is deterministic. It does not decide the semantic correction.
        for issue in &mut issues {
            let code = issue["code"].as_str().unwrap();
            let (action, fields): (&str, &[&str]) = match code {
                "missing_semantic_audit"
                | "missing_global_review"
                | "stale_semantic_review"
                | "semantic_review_finding" => ("review", &[]),
                "unsupported_quantity_expression" | "unsupported_quantity_unit" => {
                    ("validator_support", &[])
                }
                "quantity_interpretation_required" => ("manual_triage", &["value", "evidence"]),
                "uncovered_text" | "no_items" | "duplicate_claim" | "conflict" => {
                    ("scoped_restructure", &[])
                }
                "assumed_condition" => ("field_repair", &["condition"]),
                "rejected_requirement" => ("field_repair", &["classification"]),
                "quantity_semantics_in_name" => ("field_repair", &["name", "value"]),
                "quantity_semantics_in_property" => ("field_repair", &["property", "value"]),
                "quantity_in_text"
                | "quantity_basis_mismatch"
                | "ambiguous_quantity_basis"
                | "missing_quantity_basis"
                | "invalid_quantity_semantics_basis"
                | "missing_quantity_unit_basis"
                | "quantity_source_mismatch" => ("field_repair", &["value", "evidence"]),
                _ => ("manual_triage", &[]),
            };
            let mut ids: BTreeSet<String> = issue["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            if let Some(id) = issue["item"].as_str() {
                ids.insert(id.into());
            }
            let mut source_ids: BTreeSet<String> = ids
                .iter()
                .filter_map(|id| items.get(id.as_str()))
                .flat_map(|item| item.evidence.iter().map(|s| s.source.clone()))
                .collect();
            if let Some(id) = issue["source"].as_str() {
                source_ids.insert(id.into());
            }
            let documents: BTreeSet<_> = source_ids
                .iter()
                .filter_map(|id| sources.get(id.as_str()))
                .map(|s| s.document.clone())
                .collect();
            issue["repair"] = json!({"action":action,"fields":fields,"items":ids,
            "sources":source_ids,"documents":documents});
        }
        let mut summary = BTreeMap::new();
        for issue in &issues {
            *summary
                .entry(issue["code"].as_str().unwrap().to_owned())
                .or_insert(0) += 1;
        }
        Ok(Report {
            ready: issues.is_empty(),
            assurance: json!({"quantity_source_checks": true, "semantic_completeness_proven":false,"original_document_completeness_proven":false,"audit_contents_verified":false}),
            summary,
            coverage: json!({"sources":input.sources.len(), "fully_covered_sources":complete_sources,"audited_sources":audited.len(),"required_review_sources":input.sources.len()-omitted.len(),"omitted_review_sources":omitted.len(),"global_reviewed":model.review.as_ref().is_some_and(|r| r.global),"characters":total_characters,"covered_characters":covered_characters,"matrix":coverage_matrix}),
            issues,
            quantity_exemptions,
        })
    }
}

/// Which quotation a refusal is of: its offsets, text and source.
fn quotation(span: &Span, source: &Source) -> String {
    format!(
        "{}..{} quoting {:?} of source {} ({} {})",
        span.start,
        span.end,
        span.quote.chars().take(80).collect::<String>(),
        source.id,
        source.document,
        source
            .context
            .as_ref()
            .map_or(source.location.clone(), |c| format!(
                "{}!{}",
                c.sheet, c.cell
            ))
    )
}

/// The document a warning names: the shortest `<document>: ` it starts with,
/// which is the first such document in the order of the input's revisions.
pub(crate) fn warning_document<'a>(input: &'a Input, warning: &str) -> Option<&'a String> {
    warning
        .match_indices(": ")
        .find_map(|(end, _)| input.revisions.get_key_value(&warning[..end]))
        .map(|(document, _)| document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::specifications::tests::{
        cell, id, input, item, model, parsed, refusal, source, span,
    };

    fn codes(report: &Report) -> Vec<&str> {
        report
            .issues
            .iter()
            .map(|issue| issue["code"].as_str().unwrap())
            .collect()
    }

    /// The issue of `report` with `code`.
    fn issue<'r>(report: &'r Report, code: &str) -> &'r Value {
        report
            .issues
            .iter()
            .find(|issue| issue["code"] == code)
            .unwrap_or_else(|| panic!("{code} in {:?}", report.issues))
    }

    fn audits(sources: &[&Value]) -> Value {
        sources
            .iter()
            .map(|s| json!({"source":s["id"],"reviewer":"審査者","rationale":"原文と照合"}))
            .collect()
    }

    /// The span of `source` from `start` to `end` quoting `quote`, which
    /// need not be what the offsets cite.
    fn at(source: &Value, start: usize, end: usize, quote: &str) -> Value {
        json!({"source":source["id"],"start":start,"end":end,"quote":quote})
    }

    #[test]
    fn a_model_citing_every_character_with_audits_is_ready() {
        let source = source("doc", "/text", "利用者は ログインできる");
        let input = input(std::slice::from_ref(&source));
        let mut value = model(
            &input,
            vec![item(
                "S1",
                "specification",
                "利用者",
                "ログイン",
                "可能",
                vec![span(&source, "利用者は ログインできる")],
            )],
        );
        value["audits"] = audits(&[&source]);
        let report = assess(&input, &parsed(&value)).unwrap();
        assert!(report.ready, "{:?}", report.issues);
        assert!(report.summary.is_empty());
        // Whitespace is not counted among the characters to cover.
        assert_eq!(report.coverage["characters"], 11);
        assert_eq!(report.coverage["covered_characters"], 11);
        assert_eq!(report.coverage["fully_covered_sources"], 1);
        assert_eq!(
            report.coverage["matrix"][0]["status"],
            "covered_and_audited"
        );
    }

    #[test]
    fn a_span_may_end_at_the_last_character_but_not_past_it() {
        // Three characters, the last outside the basic plane: offsets count
        // characters, not bytes or UTF-16 units.
        let source = source("doc", "/text", "上限😀");
        let input = input(std::slice::from_ref(&source));
        let with = |evidence: Value| {
            model(
                &input,
                vec![item(
                    "S1",
                    "specification",
                    "対象",
                    "属性",
                    "値",
                    vec![evidence],
                )],
            )
        };
        assess(&input, &parsed(&with(at(&source, 0, 3, "上限😀")))).unwrap();
        assess(&input, &parsed(&with(at(&source, 2, 3, "😀")))).unwrap();
        for evidence in [
            at(&source, 0, 4, "上限😀"),
            at(&source, 3, 4, "😀"),
            at(&source, 1, 1, "限"),
            at(&source, 2, 1, "限"),
        ] {
            let error = refusal(&input, &with(evidence.clone()));
            let told = format!(
                "invalid Unicode character span {}..{} quoting ",
                evidence["start"], evidence["end"]
            );
            assert!(error.starts_with(&told), "{error}");
            assert!(error.ends_with("the source holds 3 characters"), "{error}");
        }
    }

    #[test]
    fn a_quote_must_be_the_characters_its_offsets_cite() {
        let source = source("doc", "/text", "😀確認する予定です");
        let input = input(std::slice::from_ref(&source));
        let with = |evidence: Value| {
            model(
                &input,
                vec![item(
                    "S1",
                    "specification",
                    "対象",
                    "属性",
                    "値",
                    vec![evidence],
                )],
            )
        };
        assess(&input, &parsed(&with(at(&source, 1, 3, "確認")))).unwrap();
        // Off by one character, and the UTF-8 byte offset of the quote: the
        // emoji takes four bytes, so it would start at 4.
        for evidence in [at(&source, 0, 2, "確認"), at(&source, 4, 6, "確認")] {
            let error = refusal(&input, &with(evidence.clone()));
            assert!(error.starts_with("evidence quote mismatch "), "{error}");
            assert!(error.contains("(doc /text): the source reads "), "{error}");
        }
        let unknown = json!({"source":id("doc", "/other"),"start":0,"end":1,"quote":"😀"});
        assert_eq!(refusal(&input, &with(unknown)), "unknown evidence source");
    }

    #[test]
    fn a_model_breaking_the_contract_is_refused_with_the_path_of_the_field() {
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
        value["items"][0]["subject"] = json!(" 対象");
        let refused = refusal(&input, &value);
        assert!(refused.starts_with("model /items/0/subject: "), "{refused}");
        value["items"][0]["subject"] = json!("対象");
        value["items"][0]["evidence"] = json!([]);
        let refused = refusal(&input, &value);
        assert!(
            refused.starts_with("model /items/0/evidence: "),
            "{refused}"
        );
    }

    #[test]
    fn a_model_of_another_input_is_refused() {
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
        value["input_hash"] = json!("0".repeat(64));
        assert_eq!(
            refusal(&input, &value),
            "input hash mismatch; rebuild/review against current input"
        );
    }

    #[test]
    fn item_ids_must_be_unique() {
        let source = source("doc", "/text", "本文と付記");
        let input = input(std::slice::from_ref(&source));
        let value = model(
            &input,
            vec![
                item(
                    "S1",
                    "specification",
                    "対象",
                    "属性",
                    "値",
                    vec![span(&source, "本文")],
                ),
                item(
                    "S1",
                    "specification",
                    "別対象",
                    "属性",
                    "値",
                    vec![span(&source, "付記")],
                ),
            ],
        );
        assert_eq!(refusal(&input, &value), "duplicate item ID");
    }

    #[test]
    fn requirement_references_must_name_another_requirement() {
        let source = source("doc", "/text", "要求と仕様");
        let input = input(std::slice::from_ref(&source));
        let evidence = || vec![span(&source, "要求と仕様")];
        let with = |kind: &str, requirements: Value| {
            let mut citing = item("S1", kind, "対象", "実装", "値", evidence());
            citing["requirements"] = requirements;
            model(
                &input,
                vec![
                    item("R1", "requirement", "対象", "要求", "値", evidence()),
                    item("S2", "specification", "対象", "別仕様", "値", evidence()),
                    citing,
                ],
            )
        };
        assess(&input, &parsed(&with("specification", json!(["R1"])))).unwrap();
        for target in ["S2", "S1", "R9"] {
            assert_eq!(
                refusal(&input, &with("specification", json!([target]))),
                "invalid requirement reference",
                "{target}"
            );
        }
        for kind in ["requirement", "observation", "estimate", "reference"] {
            assert_eq!(
                refusal(&input, &with(kind, json!(["R1"]))),
                "only specifications can implement requirements",
                "{kind}"
            );
        }
    }

    #[test]
    fn a_stated_condition_must_quote_its_text_apart_from_whitespace() {
        let source = source("doc", "/text", "夜間に限り停止する");
        let input = input(std::slice::from_ref(&source));
        let with = |text: &str, quote: &str| {
            let mut stated = item(
                "S1",
                "specification",
                "対象",
                "停止",
                "停止",
                vec![span(&source, "夜間に限り停止する")],
            );
            stated["condition"] =
                json!({"basis":"stated","text":text,"evidence":[span(&source, quote)]});
            model(&input, vec![stated])
        };
        assess(&input, &parsed(&with("夜間 に限り", "夜間に限り"))).unwrap();
        // The bare source quotes all of it, not the condition.
        let refused = refusal(&input, &with("夜間に限り", "夜間に限り停止する"));
        assert!(
            refused.starts_with("condition must match an exact source quote (whitespace may differ): S1. Its evidence quotes \"夜間に限り停止する\", not the condition text"),
            "{refused}"
        );
    }

    #[test]
    fn a_composed_condition_needs_fragments_inside_the_item_evidence() {
        let weekday = source("doc", "/1", "平日");
        let daytime = source("doc", "/2", "日中");
        let input = input(&[weekday.clone(), daytime.clone()]);
        let with = |evidence: Vec<Value>| {
            let mut composed = item("S1", "specification", "対象", "稼働", "稼働", evidence);
            composed["condition"] = json!({"basis":"composed","text":"平日の日中","operator":"all",
                "reason":"両条件を併記","evidence":[span(&weekday, "平日"), span(&daytime, "日中")]});
            model(&input, vec![composed])
        };
        assess(
            &input,
            &parsed(&with(vec![span(&weekday, "平日"), span(&daytime, "日中")])),
        )
        .unwrap();
        assert_eq!(
            refusal(&input, &with(vec![span(&weekday, "平日")])),
            "composed condition fragment must be contained in item evidence: S1"
        );
    }

    /// A model of one quantity item citing `evidence` of `source`, holding
    /// `extra` beside its amount, unit and comparison.
    fn quantity(input: &Input, source: &Value, evidence: &str, unit: &str, extra: Value) -> Value {
        let mut value = json!({"kind":"quantity","amount":3,"unit":unit,"comparison":"lte",
            "interpretation":{"kind":"canonical"}});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut claim = item(
            "S1",
            "specification",
            "端末",
            "上限",
            "値",
            vec![span(source, evidence)],
        );
        claim["value"] = value;
        model(input, vec![claim])
    }

    #[test]
    fn quantity_bases_must_lie_within_the_item_evidence() {
        let source = source("doc", "/text", "端末は3台以内とする");
        let input = input(std::slice::from_ref(&source));
        let basis = json!({"basis":span(&source, "3台以内")});
        assess(
            &input,
            &parsed(&quantity(
                &input,
                &source,
                "端末は3台以内",
                "台",
                basis.clone(),
            )),
        )
        .unwrap();
        assert_eq!(
            refusal(&input, &quantity(&input, &source, "端末は3台", "台", basis)),
            "quantity basis must be contained in item evidence: S1"
        );
        let pending = |evidence: &str| {
            let mut value = quantity(&input, &source, evidence, "台", json!({}));
            value["items"][0]["value"] =
                json!({"kind":"quantity_expression","basis":span(&source, "3台以内")});
            value
        };
        assess(&input, &parsed(&pending("端末は3台以内とする"))).unwrap();
        assert_eq!(
            refusal(&input, &pending("端末は3台")),
            "quantity expression basis must be contained in item evidence: S1"
        );
        let semantics = json!({"semantics":"mean","semantics_basis":span(&source, "とする")});
        assert_eq!(
            refusal(
                &input,
                &quantity(&input, &source, "端末は3台以内", "台", semantics)
            ),
            "semantics basis must be contained in item evidence: S1"
        );
    }

    #[test]
    fn a_unit_basis_must_quote_the_unit_alone_and_an_opaque_unit_needs_one() {
        let source = source("doc", "/text", "筐体は3架まで");
        let input = input(std::slice::from_ref(&source));
        let opaque = |extra: Value| {
            let mut extra = extra;
            extra["interpretation"] = json!({"kind":"opaque_unit"});
            quantity(&input, &source, "筐体は3架まで", "架", extra)
        };
        assess(
            &input,
            &parsed(&opaque(json!({"unit_basis":span(&source, "架")}))),
        )
        .unwrap();
        assert_eq!(
            refusal(&input, &opaque(json!({"unit_basis":span(&source, "3架")}))),
            "unit basis must quote the unit and be contained in item evidence: S1"
        );
        let refused = refusal(&input, &opaque(json!({})));
        assert!(
            refused.starts_with("opaque quantity needs unit_basis: S1. "),
            "{refused}"
        );
    }

    #[test]
    fn table_values_must_cite_whole_cells_of_one_sheet_within_the_evidence() {
        let head = cell("doc", "表", 1, 1, "項目");
        let body = cell("doc", "表", 2, 1, "値A");
        let other = cell("doc", "別表", 1, 1, "注");
        let plain = source("doc", "/text", "表題");
        let input = input(&[head.clone(), body.clone(), other.clone(), plain.clone()]);
        let with = |title: Vec<Value>, cells: Vec<Value>, evidence: Vec<Value>| {
            let mut table = item("T1", "observation", "表", "内容", "値", evidence);
            table["value"] =
                json!({"kind":"table","title":title,"description":[],"cells":cells,"notes":[]});
            model(&input, vec![table])
        };
        let whole = |s: &Value| span(s, s["text"].as_str().unwrap());
        let both = vec![whole(&head), whole(&body)];
        let report = assess(&input, &parsed(&with(vec![], both.clone(), both.clone()))).unwrap();
        assert!(!codes(&report).contains(&"no_items"));
        for (title, cells, evidence, expected) in [
            (
                vec![],
                vec![whole(&head), whole(&other)],
                vec![whole(&head), whole(&other)],
                "table cells must belong to one document/sheet",
            ),
            (
                vec![whole(&plain)],
                both.clone(),
                vec![whole(&head), whole(&body), whole(&plain)],
                "table cell needs original grid context",
            ),
            (
                vec![],
                vec![whole(&head), span(&body, "値")],
                both.clone(),
                "table cells must preserve the complete original text",
            ),
            (
                vec![],
                both.clone(),
                vec![whole(&head)],
                "table cell must be contained in item evidence",
            ),
            (
                vec![whole(&head)],
                both.clone(),
                both.clone(),
                "duplicate table cell across or within parts",
            ),
        ] {
            assert_eq!(refusal(&input, &with(title, cells, evidence)), expected);
        }
        // Tables are observations, estimates or references, never stated claims.
        let mut claimed = with(vec![], both.clone(), both);
        claimed["items"][0]["kind"] = json!("specification");
        let refused = refusal(&input, &claimed);
        assert!(refused.starts_with("model /items/0"), "{refused}");
    }

    #[test]
    fn an_exclusion_may_not_overlap_cited_or_excluded_text() {
        let source = source("doc", "/text", "注記：本書は参考");
        let input = input(std::slice::from_ref(&source));
        let with = |exclusions: &[&str]| {
            let mut value = model(
                &input,
                vec![item(
                    "S1",
                    "reference",
                    "本書",
                    "位置付け",
                    "参考",
                    vec![span(&source, "本書は参考")],
                )],
            );
            value["exclusions"] = exclusions
                .iter()
                .map(|q| json!({"evidence":span(&source, q),"reason":"見出し"}))
                .collect();
            value["audits"] = audits(&[&source]);
            value
        };
        let report = assess(&input, &parsed(&with(&["注記："]))).unwrap();
        assert!(report.ready, "{:?}", report.issues);
        for exclusions in [&["注記：本"][..], &["注記", "記："]] {
            let refused = refusal(&input, &with(exclusions));
            assert!(
                refused.starts_with("excluded span overlaps another disposition: document=doc"),
                "{exclusions:?}: {refused}"
            );
        }
    }

    #[test]
    fn uncovered_characters_are_reported_as_ranges_routed_to_their_source() {
        let source = source("doc", "/text", "あい うえ おか");
        let input = input(std::slice::from_ref(&source));
        let mut value = model(
            &input,
            vec![item(
                "S1",
                "specification",
                "対象",
                "属性",
                "値",
                vec![span(&source, "あい")],
            )],
        );
        value["audits"] = audits(&[&source]);
        let report = assess(&input, &parsed(&value)).unwrap();
        assert!(!report.ready);
        let uncovered = issue(&report, "uncovered_text");
        // The spaces at 2 and 5 are not counted; the one at 5 ends a range.
        assert_eq!(uncovered["ranges"], json!([[3, 5], [6, 8]]));
        assert_eq!(uncovered["count"], 4);
        assert_eq!(
            uncovered["repair"],
            json!({"action":"scoped_restructure","fields":[],"items":[],
                "sources":[source["id"]],"documents":["doc"]})
        );
        assert_eq!(report.coverage["characters"], 6);
        assert_eq!(report.coverage["covered_characters"], 2);
        assert_eq!(
            report.coverage["matrix"][0]["status"],
            "partially_covered_and_audited"
        );
        assert_eq!(
            report.summary,
            BTreeMap::from([("uncovered_text".to_owned(), 1)])
        );
    }

    #[test]
    fn a_model_without_items_or_audits_is_not_ready() {
        let source = source("doc", "/text", "本文");
        let input = input(std::slice::from_ref(&source));
        let report = assess(&input, &parsed(&model(&input, vec![]))).unwrap();
        let mut found = codes(&report);
        found.sort_unstable();
        assert_eq!(
            found,
            ["missing_semantic_audit", "no_items", "uncovered_text"]
        );
        assert_eq!(
            issue(&report, "missing_semantic_audit")["repair"]["action"],
            "review"
        );
        assert_eq!(
            report.coverage["matrix"][0]["status"],
            "partially_covered_not_audited"
        );
    }

    #[test]
    fn claims_of_one_point_with_equal_values_duplicate_and_with_other_values_conflict() {
        let source = source("doc", "/text", "画面の表示形式");
        let input = input(std::slice::from_ref(&source));
        let with = |second: &str| {
            let evidence = || vec![span(&source, "画面の表示形式")];
            let mut value = model(
                &input,
                vec![
                    item(
                        "A",
                        "specification",
                        "Login  画面",
                        "Mode",
                        "一覧",
                        evidence(),
                    ),
                    item(
                        "B",
                        "specification",
                        "login 画面",
                        "mode",
                        second,
                        evidence(),
                    ),
                ],
            );
            value["audits"] = audits(&[&source]);
            value
        };
        let duplicate = assess(&input, &parsed(&with("一覧"))).unwrap();
        assert_eq!(codes(&duplicate), ["duplicate_claim"]);
        assert_eq!(duplicate.issues[0]["items"], json!(["A", "B"]));
        let conflict = assess(&input, &parsed(&with("詳細"))).unwrap();
        assert_eq!(codes(&conflict), ["conflict"]);
        assert_eq!(
            conflict.issues[0]["repair"],
            json!({"action":"scoped_restructure","fields":[],"items":["A","B"],
                "sources":[source["id"]],"documents":["doc"]})
        );
    }

    #[test]
    fn a_decision_resolves_a_conflict_and_flags_what_implements_the_rejected_candidate() {
        let source = source("doc", "/text", "保存期間の要求");
        let input = input(std::slice::from_ref(&source));
        let evidence = || vec![span(&source, "保存期間の要求")];
        let mut implementing = item(
            "S1",
            "specification",
            "記録",
            "保存方式",
            "暗号化",
            evidence(),
        );
        implementing["requirements"] = json!(["R2"]);
        let mut value = model(
            &input,
            vec![
                item("R1", "requirement", "記録", "保存期間", "一年", evidence()),
                item("R2", "requirement", "記録", "保存期間", "二年", evidence()),
                implementing,
            ],
        );
        value["audits"] = audits(&[&source]);
        value["decisions"] = json!([{"candidates":["R1","R2"],"selected":"R1",
            "reviewer":"審査者","rationale":"最新版を採用"}]);
        let report = assess(&input, &parsed(&value)).unwrap();
        assert_eq!(codes(&report), ["rejected_requirement"]);
        assert_eq!(report.issues[0]["item"], "S1");
        assert_eq!(report.issues[0]["requirement"], "R2");
        assert_eq!(report.issues[0]["repair"]["action"], "field_repair");
        assert_eq!(
            report.issues[0]["repair"]["fields"],
            json!(["classification"])
        );
    }

    #[test]
    fn a_decision_must_cover_one_whole_group_of_conflicting_values() {
        let source = source("doc", "/text", "保存期間");
        let input = input(std::slice::from_ref(&source));
        let evidence = || vec![span(&source, "保存期間")];
        let with = |values: [&str; 3], candidates: Value| {
            let mut value = model(
                &input,
                vec![
                    item(
                        "A",
                        "requirement",
                        "記録",
                        "保存期間",
                        values[0],
                        evidence(),
                    ),
                    item(
                        "B",
                        "requirement",
                        "記録",
                        "保存期間",
                        values[1],
                        evidence(),
                    ),
                    item(
                        "C",
                        "requirement",
                        "記録",
                        "保存期間",
                        values[2],
                        evidence(),
                    ),
                ],
            );
            value["decisions"] = json!([{"candidates":candidates,"selected":"A",
                "reviewer":"審査者","rationale":"採用"}]);
            value
        };
        assess(
            &input,
            &parsed(&with(["一年", "二年", "二年"], json!(["A", "B", "C"]))),
        )
        .unwrap();
        assert_eq!(
            refusal(&input, &with(["一年", "二年", "二年"], json!(["A", "B"]))),
            "decision must cover exactly one complete conflict group"
        );
        assert_eq!(
            refusal(
                &input,
                &with(["一年", "一年", "一年"], json!(["A", "B", "C"]))
            ),
            "decision does not describe conflicting values"
        );
        assert_eq!(
            refusal(&input, &with(["一年", "二年", "二年"], json!(["B", "C"]))),
            "invalid conflict decision"
        );
    }

    #[test]
    fn audits_must_name_known_sources_once() {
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
        value["audits"] = audits(&[&source, &source]);
        assert_eq!(refusal(&input, &value), "invalid or duplicate source audit");
        let unknown = super::super::tests::source("doc", "/other", "x");
        value["audits"] = audits(&[&unknown]);
        assert_eq!(refusal(&input, &value), "invalid or duplicate source audit");
    }

    #[test]
    fn a_review_plan_excuses_sources_from_audit_and_a_changed_model_makes_the_review_stale() {
        let cover = source("doc", "/1", "表紙");
        let body = source("doc", "/2", "本文");
        let input = input(&[cover.clone(), body.clone()]);
        let mut value = model(
            &input,
            vec![
                item(
                    "S1",
                    "reference",
                    "表紙",
                    "題",
                    "題",
                    vec![span(&cover, "表紙")],
                ),
                item(
                    "S2",
                    "specification",
                    "本文",
                    "内容",
                    "内容",
                    vec![span(&body, "本文")],
                ),
            ],
        );
        value["audits"] = audits(&[&body]);
        let reviewed = |value: &Value, global: bool, findings: Value| {
            let mut value = value.clone();
            value["review"] = json!({"content_hash":review_content_hash(&parsed(&value)),
                "plan":{"omitted_sources":{cover["id"].as_str().unwrap():"表紙のみ"}},
                "global":global,"findings":findings,"replies":[]});
            value
        };
        let improvement = json!([{"message":"言い換え可","items":["S1"],"action":"improvement"}]);
        let report = assess(&input, &parsed(&reviewed(&value, true, improvement))).unwrap();
        assert!(report.ready, "{:?}", report.issues);
        assert_eq!(report.coverage["omitted_review_sources"], 1);
        assert_eq!(report.coverage["required_review_sources"], 1);
        assert_eq!(report.coverage["matrix"][0]["review_required"], false);
        assert_eq!(
            report.coverage["matrix"][0]["review_omission_reason"],
            "表紙のみ"
        );

        let finding = json!([{"message":"値が違う","items":["S2"],"action":"field_repair"}]);
        let report = assess(&input, &parsed(&reviewed(&value, false, finding))).unwrap();
        assert_eq!(
            codes(&report),
            ["missing_global_review", "semantic_review_finding"]
        );

        let mut stale = reviewed(&value, true, json!([]));
        stale["items"][1]["value"]["text"] = json!("別内容");
        let report = assess(&input, &parsed(&stale)).unwrap();
        assert_eq!(codes(&report), ["stale_semantic_review"]);
    }

    #[test]
    fn an_assumed_condition_is_routed_to_its_condition() {
        let source = source("doc", "/text", "本文");
        let input = input(std::slice::from_ref(&source));
        let mut assumed = item(
            "S1",
            "specification",
            "対象",
            "属性",
            "値",
            vec![span(&source, "本文")],
        );
        assumed["condition"] = json!({"basis":"assumed","text":"通常時","reason":"原文に条件なし"});
        let mut value = model(&input, vec![assumed]);
        value["audits"] = audits(&[&source]);
        let report = assess(&input, &parsed(&value)).unwrap();
        assert_eq!(codes(&report), ["assumed_condition"]);
        assert_eq!(
            report.issues[0]["repair"],
            json!({"action":"field_repair","fields":["condition"],"items":["S1"],
                "sources":[source["id"]],"documents":["doc"]})
        );
    }

    #[test]
    fn the_sources_of_a_document_are_listed_in_packet_order_whatever_the_input_order() {
        let sources = [
            cell("doc", "B", 1, 1, "b1"),
            cell("doc", "A", 2, 1, "a21"),
            cell("other", "A", 1, 1, "x"),
            cell("doc", "A", 1, 2, "a12"),
            source("doc", "/text", "本文"),
        ];
        let texts = |input: &Input| -> Vec<String> {
            let index = InputIndex::new(input).unwrap();
            let indexed = index.of(input);
            let rows = indexed.rows("doc").unwrap();
            let row_at = indexed.row_at("doc").unwrap();
            assert!(
                (0..=rows.len()).all(|i| row_at(i).map(|s| &s.id) == rows.get(i).map(|s| &s.id))
            );
            rows.iter().map(|s| s.text.clone()).collect()
        };
        let forward = input(&sources);
        let mut reversed = sources.clone();
        reversed.reverse();
        // Sources outside a grid come first, then sheets by name, rows, columns.
        assert_eq!(texts(&forward), ["本文", "a12", "a21", "b1"]);
        assert_eq!(texts(&input(&reversed)), texts(&forward));
        let index = InputIndex::new(&forward).unwrap();
        assert_eq!(
            format!("{:#}", index.of(&forward).rows("missing").unwrap_err()),
            "unknown document or empty input"
        );
        assert_eq!(
            index
                .of(&forward)
                .source(&id("doc", "/text"))
                .map(|s| s.text.as_str()),
            Some("本文")
        );
        assert_eq!(
            index.of(&forward).hash(),
            hash(&encoded(&serde_json::to_value(&forward).unwrap()))
        );
    }

    #[test]
    fn a_documents_warnings_are_its_own_and_those_naming_no_document_in_input_order() {
        let mut input = input(&[source("a", "/t", "本文"), source("b", "/t", "本文")]);
        input.warnings = ["a: one", "general", "b: two", "a: three", "c: four"]
            .map(str::to_owned)
            .to_vec();
        let index = InputIndex::new(&input).unwrap();
        let indexed = index.of(&input);
        assert_eq!(
            indexed.warnings("a"),
            ["a: one", "general", "a: three", "c: four"]
        );
        assert_eq!(indexed.warnings("b"), ["general", "b: two", "c: four"]);
        assert_eq!(indexed.warnings("c"), ["general", "c: four"]);
    }

    #[test]
    fn a_warning_names_the_shortest_document_it_starts_with() {
        let mut input = input(&[source("a: b", "/t", "本文"), source("a", "/t", "本文")]);
        assert_eq!(
            warning_document(&input, "a: b: 図形未抽出").map(String::as_str),
            Some("a")
        );
        input.revisions.remove("a");
        assert_eq!(
            warning_document(&input, "a: b: 図形未抽出").map(String::as_str),
            Some("a: b")
        );
        assert_eq!(warning_document(&input, "図形未抽出"), None);
        assert_eq!(warning_document(&input, "a:b: 図形未抽出"), None);
    }
}
