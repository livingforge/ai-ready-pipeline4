use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub packet: String,
    pub document: Option<String>,
    #[serde(default)]
    pub sheet: Option<String>,
    #[serde(default)]
    pub scope: Option<ReviewScope>,
    pub audits: Vec<AuditGroup>,
    pub findings: Vec<ReviewFinding>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewFinding {
    pub message: String,
    pub items: Vec<String>,
    pub action: ReviewAction,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    FieldRepair,
    ScopedRestructure,
    ManualTriage,
    OriginalInspection,
    ValidatorSupport,
    Improvement,
    Review,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditGroup {
    pub sources: Vec<String>,
    pub rationale: String,
}

pub fn apply_reviews(
    input: &Input,
    mut model: Model,
    catalog: &Catalog,
    reviews: Vec<Review>,
    reviewer: &str,
) -> Result<Model> {
    ensure!(!crate::data::blank(reviewer), "reviewer required");
    let previous = model.review.take();
    model.audits.clear();
    spec::assess(input, &model)?;
    let plan = previous
        .as_ref()
        .map(|r| r.plan.clone())
        .unwrap_or_default();
    plan.validate(input)?;
    // The model is checked once for the packets of every reply.
    let basis = ReviewBasis::new(input, &model, catalog);
    let mut combined = Vec::new();
    if let Some(previous) = previous {
        // The new reviews of each packet, in the order given.
        let mut by_packet = BTreeMap::<&str, Vec<&Review>>::new();
        for review in &reviews {
            by_packet.entry(&review.packet).or_default().push(review);
        }
        for saved in previous.replies {
            let mut review: Review = serde_json::from_value(saved["reply"].clone())?;
            if let Ok(basis) = &basis
                && let Ok(packet) = basis.packet(
                    review.document.as_deref(),
                    review.sheet.as_deref(),
                    review.scope.as_ref(),
                )
                && packet["packet"] == review.packet
            {
                let incoming = by_packet
                    .get(review.packet.as_str())
                    .map_or(&[][..], Vec::as_slice);
                if !incoming.is_empty() {
                    if review.document.is_none() {
                        continue;
                    }
                    let replaced: BTreeSet<&str> = incoming
                        .iter()
                        .flat_map(|r| r.audits.iter().flat_map(|g| g.sources.iter()))
                        .map(String::as_str)
                        .collect();
                    for group in &mut review.audits {
                        group.sources.retain(|s| !replaced.contains(s.as_str()));
                    }
                    review.audits.retain(|g| !g.sources.is_empty());
                    // Only a complete new review of this packet can resolve its saved findings.
                    if packet["sources"]["rows"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|r| r[0].as_str().is_some_and(|s| replaced.contains(s)))
                    {
                        review.findings.clear();
                    }
                    if review.audits.is_empty() && review.findings.is_empty() {
                        continue;
                    }
                }
                combined.push((
                    review,
                    saved["reviewer"]
                        .as_str()
                        .context("saved reviewer missing")?
                        .to_owned(),
                ));
            }
        }
    }
    combined.extend(reviews.into_iter().map(|r| (r, reviewer.to_owned())));
    let mut audits = Vec::new();
    let mut seen = BTreeSet::new();
    let mut global = false;
    let mut findings = Vec::new();
    let mut replies = Vec::new();
    // The sources of each reviewed document, and the IDs of those on each
    // sheet, made once for all the reviews of that document or sheet.
    let mut documents = HashMap::<String, Vec<&Source>>::default();
    let mut sheets = HashMap::<(String, String), HashSet<&str>>::default();
    for (review, reviewer) in combined {
        let basis = match &basis {
            Ok(basis) => basis,
            Err(error) => anyhow::bail!("{error:#}"),
        };
        ensure!(
            basis.packet(
                review.document.as_deref(),
                review.sheet.as_deref(),
                review.scope.as_ref()
            )?["packet"]
                == review.packet,
            "stale review: review the current model"
        );
        replies.push(json!({"reviewer":reviewer,"reply":review}));
        findings.extend(
            review
                .findings
                .iter()
                .map(|f| serde_json::to_value(f).unwrap()),
        );
        if review.document.is_none() {
            ensure!(
                !global && review.audits.is_empty(),
                "global review must occur once with no source audits"
            );
            global = true;
            continue;
        }
        let document = review.document.clone().unwrap();
        let rows = match documents.entry(document.clone()) {
            std::collections::hash_map::Entry::Occupied(rows) => rows.into_mut(),
            std::collections::hash_map::Entry::Vacant(rows) => {
                rows.insert(sources(input, Some(&document))?)
            }
        };
        let on_sheet = review.sheet.as_ref().map(|sheet| {
            &*sheets
                .entry((document.clone(), sheet.clone()))
                .or_insert_with(|| {
                    rows.iter()
                        .filter(|s| s.context.as_ref().is_some_and(|c| &c.sheet == sheet))
                        .map(|s| s.id.as_str())
                        .collect()
                })
        });
        let scope: Option<HashSet<&str>> = review
            .scope
            .as_ref()
            .map(|scope| scope.sources.iter().map(String::as_str).collect());
        for group in review.audits {
            ensure!(
                !group.sources.is_empty() && !crate::data::blank(&group.rationale),
                "empty review group"
            );
            for alias in group.sources {
                ensure!(
                    scope
                        .as_ref()
                        .is_none_or(|scope| scope.contains(alias.as_str())),
                    "audit source outside review scope"
                );
                let evidence = span(&json!(alias), rows)?;
                let source = evidence["source"].as_str().unwrap().to_owned();
                ensure!(
                    on_sheet.is_none_or(|ids| ids.contains(source.as_str())),
                    "audit source outside review sheet"
                );
                ensure!(seen.insert(source.clone()), "source reviewed twice");
                audits.push(spec::Audit {
                    source,
                    reviewer: reviewer.clone(),
                    rationale: group.rationale.clone(),
                });
            }
        }
    }
    model.audits = audits;
    model.review = Some(spec::ReviewRecord {
        content_hash: spec::review_content_hash(&model),
        plan,
        global,
        findings,
        replies,
    });
    spec::assess(input, &model)?;
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document of two sources, each stated whole by one item.
    fn fixture() -> (Input, Model, Catalog) {
        let mut sources = Vec::new();
        for (i, text) in ["enabled", "visible"].iter().enumerate() {
            let location = format!("/sheets/0/cells/{i}/value");
            sources.push(json!({"id":hash(&encoded(&json!(["doc", location]))),
                "document":"doc","location":location,"text":text,
                "context":{"sheet":"表","cell":format!("A{}", i + 1),"row":i + 1,"column":1,"number_format":"General"}}));
        }
        let input: Input = serde_json::from_value(json!({"schema_version":1,
            "structure_requirements":{"doc":[]},"revisions":{"doc":"a".repeat(64)},
            "warnings":[],"sources":sources}))
        .unwrap();
        let item = |key: &str, alias: &str, text: &str| {
            json!({"key":key,"name":key,"section":"process","subject":"画面","property":key,
                "condition":{"basis":"unspecified"},"value":{"kind":"text","text":text},
                "statement":text,"evidence":[alias],
                "classification":{"category":"specification","module":"app","requirements":[],"related":[]}})
        };
        let reply = json!({"packet":packet(&input, "doc").unwrap()["packet"],"document":"doc",
            "modules":{"app":"Application"},"exclusions":[],"open_issues":[],
            "items":[item("x", "s1", "enabled"), item("y", "s2", "visible")]});
        let (model, catalog, _) = assemble(
            &input,
            vec![serde_json::from_value(reply).unwrap()],
            "author",
        )
        .unwrap();
        (input, model, catalog)
    }

    fn review(
        (input, model, catalog): &(Input, Model, Catalog),
        document: Option<&str>,
        audits: Value,
        findings: Value,
    ) -> Review {
        serde_json::from_value(json!({
            "packet":review_packet(input, model, catalog, document).unwrap()["packet"],
            "document":document,"audits":audits,"findings":findings}))
        .unwrap()
    }

    fn whole(fixture: &(Input, Model, Catalog)) -> Vec<Review> {
        vec![
            review(
                fixture,
                Some("doc"),
                json!([{"sources":["s1","s2"],"rationale":"Checked against the original"}]),
                json!([]),
            ),
            review(fixture, None, json!([]), json!([])),
        ]
    }

    fn apply(
        fixture: &(Input, Model, Catalog),
        reviews: Vec<Review>,
        reviewer: &str,
    ) -> Result<Model> {
        let (input, model, catalog) = fixture;
        let model = serde_json::from_value(serde_json::to_value(model).unwrap()).unwrap();
        apply_reviews(input, model, catalog, reviews, reviewer)
    }

    fn error(fixture: &(Input, Model, Catalog), reviews: Vec<Review>) -> String {
        format!("{:#}", apply(fixture, reviews, "reviewer").unwrap_err())
    }

    #[test]
    fn audits_name_the_source_ids_and_the_reviewer() {
        let fixture = fixture();
        let model = apply(&fixture, whole(&fixture), "reviewer").unwrap();
        let sources: Vec<&str> = model.audits.iter().map(|a| a.source.as_str()).collect();
        assert_eq!(
            sources,
            [&fixture.0.sources[0].id, &fixture.0.sources[1].id]
        );
        assert!(model.audits.iter().all(|a| a.reviewer == "reviewer"));
        let record = model.review.as_ref().unwrap();
        assert!(record.global);
        assert_eq!(record.replies.len(), 2);
        assert!(spec::assess(&fixture.0, &model).unwrap().ready);
    }

    #[test]
    fn a_blank_reviewer_is_refused() {
        let fixture = fixture();
        assert!(apply(&fixture, whole(&fixture), "  ").is_err());
    }

    /// Source review belongs to document reviews; the global review compares claims.
    #[test]
    fn a_global_review_may_not_audit_sources() {
        let fixture = fixture();
        let global = review(
            &fixture,
            None,
            json!([{"sources":["s1"],"rationale":"Checked"}]),
            json!([]),
        );
        assert!(error(&fixture, vec![global]).contains("global review must occur once"));
    }

    #[test]
    fn two_global_reviews_at_once_are_refused() {
        let fixture = fixture();
        let global = || review(&fixture, None, json!([]), json!([]));
        assert!(
            error(&fixture, vec![global(), global()]).contains("global review must occur once")
        );
    }

    #[test]
    fn a_source_audited_twice_is_refused() {
        let fixture = fixture();
        let twice = review(
            &fixture,
            Some("doc"),
            json!([{"sources":["s1"],"rationale":"First look"},{"sources":["s1","s2"],"rationale":"Second look"}]),
            json!([]),
        );
        assert!(error(&fixture, vec![twice]).contains("source reviewed twice"));
    }

    #[test]
    fn an_audit_group_needs_sources_and_a_rationale() {
        let fixture = fixture();
        for group in [
            json!({"sources":[],"rationale":"Checked"}),
            json!({"sources":["s1"],"rationale":" "}),
            json!({"sources":["s1"],"rationale":"\u{200b}"}),
        ] {
            let reply = review(&fixture, Some("doc"), json!([group]), json!([]));
            assert!(error(&fixture, vec![reply]).contains("empty review group"));
        }
    }

    #[test]
    fn an_audit_of_an_unknown_alias_is_refused() {
        let fixture = fixture();
        let reply = review(
            &fixture,
            Some("doc"),
            json!([{"sources":["s9"],"rationale":"Checked"}]),
            json!([]),
        );
        assert!(apply(&fixture, vec![reply], "reviewer").is_err());
    }

    /// A source shown as context in a scoped review was not reviewed there.
    #[test]
    fn a_scoped_review_may_audit_only_its_own_sources() {
        let fixture = fixture();
        let (input, model, catalog) = &fixture;
        let scope = ReviewScope {
            sources: vec!["s1".into()],
            context: vec!["s2".into()],
        };
        let packet =
            review_packet_selected(input, model, catalog, Some("doc"), None, Some(&scope)).unwrap();
        let scoped = |alias: &str| -> Review {
            serde_json::from_value(json!({"packet":packet["packet"],"document":"doc",
                "scope":{"sources":["s1"],"context":["s2"]},
                "audits":[{"sources":[alias],"rationale":"Checked"}],"findings":[]}))
            .unwrap()
        };
        assert!(error(&fixture, vec![scoped("s2")]).contains("audit source outside review scope"));
        let model = apply(&fixture, vec![scoped("s1")], "reviewer").unwrap();
        assert_eq!(model.audits.len(), 1);
        assert_eq!(model.audits[0].source, input.sources[0].id);
    }

    #[test]
    fn a_review_of_a_packet_the_model_no_longer_gives_is_refused() {
        let fixture = fixture();
        let mut stale = whole(&fixture).remove(0);
        stale.packet = "0".repeat(64);
        assert!(error(&fixture, vec![stale]).contains("stale review"));
    }

    #[test]
    fn findings_of_every_review_are_kept_in_the_record() {
        let fixture = fixture();
        let mut reviews = whole(&fixture);
        reviews[0].findings.push(
            serde_json::from_value(json!({"message":"Split the claim","items":["doc/x"],"action":"scoped_restructure"}))
                .unwrap(),
        );
        reviews[1].findings.push(
            serde_json::from_value(
                json!({"message":"Terms differ","items":[],"action":"manual_triage"}),
            )
            .unwrap(),
        );
        let model = apply(&fixture, reviews, "reviewer").unwrap();
        let findings = &model.review.as_ref().unwrap().findings;
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0]["action"], "scoped_restructure");
        assert_eq!(findings[1]["action"], "manual_triage");
        assert!(!spec::assess(&fixture.0, &model).unwrap().ready);
    }

    /// Applying a new global review of an unchanged model replaces the saved
    /// one and its findings rather than counting as a second global review;
    /// saved document audits stay with their reviewer.
    #[test]
    fn a_new_global_review_replaces_the_saved_one() {
        let fixture = fixture();
        let mut reviews = whole(&fixture);
        reviews[1].findings.push(
            serde_json::from_value(
                json!({"message":"First concern","items":[],"action":"manual_triage"}),
            )
            .unwrap(),
        );
        let reviewed = apply(&fixture, reviews, "first").unwrap();
        let again = review(
            &fixture,
            None,
            json!([]),
            json!([{"message":"Second concern","items":[],"action":"review"}]),
        );
        let (input, _, catalog) = &fixture;
        let model = apply_reviews(input, reviewed, catalog, vec![again], "second").unwrap();
        let record = model.review.as_ref().unwrap();
        assert!(record.global);
        assert_eq!(record.findings.len(), 1);
        assert_eq!(record.findings[0]["message"], "Second concern");
        assert_eq!(model.audits.len(), 2);
        assert!(model.audits.iter().all(|a| a.reviewer == "first"));
        assert_eq!(record.replies[0]["reviewer"], "first");
        assert_eq!(record.replies[1]["reviewer"], "second");
    }
}
