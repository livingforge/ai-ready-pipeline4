use super::*;

/// Groups of approved or current requirements and specifications that make
/// the same claim with different values, compared as spec check compares them.
pub(super) fn conflicts(r: &Registry, approved_only: bool) -> Vec<Vec<String>> {
    let mut groups = BTreeMap::<_, Vec<&Entry>>::new();
    for e in r.entries.values().filter(|e| {
        matches!(e.category, Category::Requirement | Category::Specification)
            && if approved_only {
                e.status == Status::Approved
            } else {
                e.status != Status::Retired
            }
    }) {
        groups
            .entry(crate::specifications::claim_key(
                &e.subject,
                &e.property,
                &e.condition,
            ))
            .or_default()
            .push(e);
    }
    groups
        .values()
        .filter(|g| {
            g.iter()
                .map(|e| e.value.key())
                .collect::<BTreeSet<_>>()
                .len()
                > 1
        })
        .map(|g| g.iter().map(|e| e.id.clone()).collect())
        .collect()
}
/// The sources the evidence and the condition of the record `e` quote, by
/// ID: those its evidence snapshots hold for it.
pub(super) fn cited(e: &Entry) -> BTreeSet<&str> {
    let mut needed: BTreeSet<_> = e
        .evidence
        .iter()
        .map(|ev| ev.span.source.as_str())
        .collect();
    if let Some(evidence) = e.condition.evidence() {
        needed.extend(evidence.iter().map(|s| s.source.as_str()));
    }
    needed
}
pub fn fingerprint(r: &Registry) -> Result<String> {
    Ok(hash(&bytes(&r.manifest)?))
}

/// The evidence snapshots of a registry read as inputs, and those of them
/// known to be filed under the hash of their contents. A command that
/// validates a registry, changes it and validates it again reads each
/// snapshot once: the snapshots grow with the changes, and a change keeps
/// the ones it does not drop as they are.
#[derive(Default)]
pub(super) struct Snapshots {
    inputs: BTreeMap<String, spec::Input>,
    verified: BTreeSet<String>,
}

impl Snapshots {
    /// Reads the snapshots of `r` not read yet, failing on the first in
    /// order that is no input, and lets go of those `r` no longer holds. Each
    /// one read is also hashed, and verified if filed under its hash; one that
    /// is not fails where [`check`] compares them.
    fn read(&mut self, r: &Registry) -> Result<()> {
        self.inputs.retain(|key, _| r.inputs.contains_key(key));
        self.verified.retain(|key| r.inputs.contains_key(key));
        let unread: Vec<(&String, &Value)> = r
            .inputs
            .iter()
            .filter(|(key, _)| !self.inputs.contains_key(*key))
            .collect();
        // Read on several threads: a snapshot holds every source of a capture.
        let read = crate::data::in_order(&unread, |(key, value)| {
            let input = spec::Input::deserialize(*value)?;
            Ok::<_, anyhow::Error>((input, hash(&encoded(value)) == **key))
        });
        for ((key, _), read) in unread.into_iter().zip(read) {
            let (input, verified) = read?;
            self.inputs.insert(key.clone(), input);
            if verified {
                self.verified.insert(key.clone());
            }
        }
        Ok(())
    }
}

pub fn validate(r: &Registry) -> Result<()> {
    validate_with(r, &mut Snapshots::default())
}

/// [`validate`] with the snapshots already read in `snapshots`, which must
/// be those of the registry `r` was made from with their contents unchanged;
/// the verified ones are not hashed again. Once `r` is valid, all its
/// snapshots are verified.
pub(super) fn validate_with(r: &Registry, snapshots: &mut Snapshots) -> Result<()> {
    snapshots.read(r)?;
    check(r, snapshots)?;
    snapshots.verified = r.inputs.keys().cloned().collect();
    Ok(())
}

fn check(r: &Registry, snapshots: &Snapshots) -> Result<()> {
    let m = &r.manifest;
    let inputs = &snapshots.inputs;
    // Every source with each ID, in snapshot order; evidence reads the first.
    let source_index: BTreeMap<&str, BTreeMap<&str, Vec<&spec::Source>>> = inputs
        .iter()
        .map(|(snapshot, input)| {
            let mut sources = BTreeMap::<_, Vec<_>>::new();
            for source in &input.sources {
                sources.entry(source.id.as_str()).or_default().push(source);
            }
            (snapshot.as_str(), sources)
        })
        .collect();
    let mut source_chars = BTreeMap::<(&str, &str), Vec<char>>::new();
    ensure!(
        m.schema_version == 1 && m.revision > 0,
        "unsupported registry version"
    );
    nonempty(&m.project)?;
    ensure!(
        m.modules
            .iter()
            .all(|(k, v)| slug(k) && !v.trim().is_empty()),
        "invalid module"
    );
    ensure!(m.issued.iter().all(|id| valid_id(id)), "invalid issued ID");
    ensure!(
        m.evidence.iter().all(|s| digest(s)),
        "invalid evidence hash"
    );
    ensure!(
        m.evidence == r.inputs.keys().cloned().collect(),
        "evidence set mismatch"
    );
    ensure!(
        m.archives.keys().eq(r.archives.keys()),
        "archive set mismatch"
    );
    for (name, value) in &r.archives {
        ensure!(
            slug(name) && m.archives[name] == hash(&encoded(value)),
            "invalid archive or fingerprint"
        );
    }
    ensure!(m.records.keys().eq(r.entries.keys()), "record set mismatch");
    for (key, input) in &r.inputs {
        ensure!(
            snapshots.verified.contains(key) || hash(&encoded(input)) == *key,
            "evidence fingerprint mismatch"
        );
    }
    for (id, e) in &r.entries {
        ensure!(
            id == &e.id && valid_id(id) && m.issued.contains(id),
            "invalid record ID"
        );
        ensure!(
            m.records[id] == hash(&bytes(e)?),
            "record fingerprint mismatch: {id}"
        );
        ensure!(
            m.modules.contains_key(&e.module),
            "unknown module: {}",
            e.module
        );
        for t in [&e.name, &e.subject, &e.property, &e.statement] {
            nonempty(t)?;
        }
        for text in [&e.verification, &e.rationale].into_iter().flatten() {
            nonempty(text)?;
        }
        if matches!(e.value, AtomicValue::Table { .. }) {
            ensure!(
                spec::table_category_allowed(&e.category),
                "table category is not allowed by the specification contract"
            );
        }
        for t in &e.acceptance {
            nonempty(t)?;
        }
        if e.evidence.is_empty() {
            nonempty(
                e.rationale
                    .as_deref()
                    .context("authored judgment without evidence needs a rationale")?,
            )?;
            match &e.condition {
                Condition::Stated { .. } | Condition::Composed { .. } => {
                    anyhow::bail!("stated condition requires archived evidence: {id}")
                }
                Condition::Assumed { text, reason } => {
                    nonempty(text)?;
                    nonempty(reason)?;
                }
                Condition::Unspecified => {}
            }
            match &e.value {
                AtomicValue::Text { text } => nonempty(text)?,
                AtomicValue::Table { .. } => {
                    anyhow::bail!("table requires archived evidence: {id}")
                }
                AtomicValue::Quantity {
                    unit,
                    basis,
                    unit_basis,
                    semantics_basis,
                    ..
                } => {
                    nonempty(unit)?;
                    ensure!(
                        basis.is_none() && unit_basis.is_none() && semantics_basis.is_none(),
                        "quantity citations require archived evidence: {id}"
                    );
                }
                AtomicValue::QuantityExpression { .. } => {
                    anyhow::bail!(
                        "unresolved quantity requires interpretation before registry adoption: {id}"
                    )
                }
            }
        }
        ensure!(
            e.category == Category::Specification || e.requirements.is_empty(),
            "only specifications implement requirements: {id}"
        );
        let mut links = BTreeSet::new();
        for target in e.requirements.iter().chain(&e.related) {
            ensure!(
                target != id && links.insert(target),
                "self or duplicate link: {id}"
            );
            let other = r.entries.get(target).context("dangling relationship")?;
            if e.requirements.contains(target) {
                ensure!(
                    other.category == Category::Requirement,
                    "requirement target has wrong category"
                );
            }
            if e.status == Status::Approved {
                ensure!(
                    other.status == Status::Approved,
                    "approved entry depends on unapproved/retired entry: {id}"
                );
            }
        }
        if e.status == Status::Approved {
            ensure!(
                !matches!(e.condition, Condition::Assumed { .. }),
                "assumed condition cannot be approved: {id}"
            );
            let a = e
                .approval
                .as_ref()
                .context("approved entry has no approval")?;
            nonempty(&a.actor)?;
            nonempty(&a.reason)?;
            ensure!(
                a.revision > 0 && a.revision <= m.revision,
                "invalid approval revision"
            );
            if matches!(e.category, Category::Requirement | Category::Specification) {
                ensure!(
                    !e.acceptance.is_empty(),
                    "approved requirement/specification needs acceptance criteria: {id}"
                );
            }
        } else {
            ensure!(
                e.approval.is_none(),
                "nonapproved entry carries approval: {id}"
            );
        }
        for ev in &e.evidence {
            let sources = source_index
                .get(ev.snapshot.as_str())
                .context("unknown evidence snapshot")?;
            let src = sources
                .get(ev.span.source.as_str())
                .and_then(|all| all.first())
                .context("unknown evidence source")?;
            let chars = source_chars
                .entry((ev.snapshot.as_str(), ev.span.source.as_str()))
                .or_insert_with(|| src.text.chars().collect());
            ensure!(
                ev.span.start < ev.span.end && ev.span.end <= chars.len(),
                "invalid evidence range"
            );
            ensure!(
                chars[ev.span.start..ev.span.end].iter().collect::<String>() == ev.span.quote,
                "evidence quote mismatch"
            );
        }
        // Preserve the same structural/quantity checks as extraction, even for authored records.
        // Newly authored decisions without source evidence are explicitly distinguished by rationale.
        if !e.evidence.is_empty() {
            let mut sources = BTreeMap::new();
            let needed = cited(e);
            for snapshot in e
                .evidence
                .iter()
                .map(|ev| &ev.snapshot)
                .collect::<BTreeSet<_>>()
            {
                // The cited sources by ID, not every source of the snapshot.
                // Sources of one ID keep their order; those of different IDs
                // are compared only with their own.
                let index = &source_index[snapshot.as_str()];
                for s in needed.iter().filter_map(|id| index.get(id)).flatten() {
                    if let Some(existing) = sources.get(&s.id) {
                        ensure!(
                            bytes(existing)? == bytes(s)?,
                            "conflicting revisions of one source in a record"
                        );
                    }
                    sources.insert(
                        s.id.clone(),
                        serde_json::from_value::<spec::Source>(serde_json::to_value(s)?)?,
                    );
                }
            }
            let input = spec::Input {
                schema_version: 1,
                revisions: BTreeMap::new(),
                sources: sources.into_values().collect(),
                warnings: vec![],
                structures: BTreeMap::new(),
                structure_requirements: BTreeMap::new(),
                merges: BTreeMap::new(),
            };
            let model: spec::Model = serde_json::from_value(
                json!({"schema_version":1,"input_hash":hash(&bytes(&input)?),"items":[{
                "id":id,"name":e.name,"kind":e.category,"subject":e.subject,"property":e.property,
                "condition":e.condition,"value":e.value,"statement":e.statement,"verification":e.verification,
                "requirements":[],"evidence":e.evidence.iter().map(|x|&x.span).collect::<Vec<_>>()
            }],"exclusions":[],"audits":[],"decisions":[]}),
            )?;
            let report = spec::assess(&input, &model)?;
            ensure!(
                report.issues.iter().all(|x| matches!(
                    x["code"].as_str(),
                    Some("uncovered_text" | "missing_semantic_audit")
                ) || (x["code"] == "assumed_condition"
                    && e.status == Status::Proposed)),
                "invalid source-bound claim: {id}: {:?}",
                report.summary
            );
        }
    }
    for issue in &m.open_issues {
        nonempty(issue)?;
    }
    ensure!(conflicts(r, true).is_empty(), "conflicting approved claims");
    ensure!(
        m.last_change.revision == m.revision && m.last_change.parent == m.parent,
        "change identity mismatch"
    );
    nonempty(&m.last_change.actor)?;
    nonempty(&m.last_change.reason)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{
        refresh,
        tests::{authored, capture, fixture, message, source_id, with_authored},
    };

    /// An edit of a `T`, one of the cases of a test.
    type Edit<'a, T> = Box<dyn Fn(&mut T) + 'a>;

    /// Why `r` fails validation once `edit` changed it and its manifest was
    /// brought up to date with the records.
    fn refused(mut r: Registry, edit: impl FnOnce(&mut Registry)) -> String {
        edit(&mut r);
        refresh(&mut r).unwrap();
        message(validate(&r))
    }

    fn entry<'a>(r: &'a mut Registry, id: &str) -> &'a mut Entry {
        r.entries.get_mut(id).unwrap()
    }

    /// Approves `id` at revision 1 by `test`.
    fn approve(r: &mut Registry, id: &str) {
        let e = entry(r, id);
        e.status = Status::Approved;
        e.approval = Some(Approval {
            actor: "test".into(),
            reason: "checked".into(),
            revision: 1,
        });
    }

    /// `value` as a record of `r`, its ID issued.
    fn insert(r: &mut Registry, value: Value) {
        let e: Entry = serde_json::from_value(value).unwrap();
        r.manifest.issued.insert(e.id.clone());
        r.entries.insert(e.id.clone(), e);
    }

    #[test]
    fn a_record_changed_without_its_manifest_fingerprint_is_refused() {
        let mut r = fixture();
        entry(&mut r, "SPEC-000001").name = "別名".into();
        assert!(message(validate(&r)).contains("record fingerprint mismatch: SPEC-000001"));
    }

    #[test]
    fn a_record_needs_an_issued_id_that_names_it() {
        let never_issued = authored("REQ-000009", "requirement");
        let error = refused(fixture(), |r| {
            r.entries.insert(
                "REQ-000009".into(),
                serde_json::from_value(never_issued).unwrap(),
            );
        });
        assert!(error.contains("invalid record ID"), "{error}");
        let error = refused(with_authored(), |r| {
            let e = r.entries.remove("REQ-000001").unwrap();
            r.entries.insert("REQ-000002".into(), e);
            r.manifest.issued.insert("REQ-000002".into());
        });
        assert!(error.contains("invalid record ID"), "{error}");
    }

    #[test]
    fn a_record_in_a_module_the_registry_does_not_declare_is_refused() {
        let error = refused(with_authored(), |r| {
            entry(r, "REQ-000001").module = "other".into();
        });
        assert!(error.contains("unknown module: other"), "{error}");
    }

    #[test]
    fn links_must_name_other_records_once_each() {
        let error = refused(with_authored(), |r| {
            entry(r, "SPEC-000002").related = vec!["SPEC-999999".into()];
        });
        assert!(error.contains("dangling relationship"), "{error}");
        let error = refused(with_authored(), |r| {
            entry(r, "REQ-000001").related = vec!["REQ-000001".into()];
        });
        assert!(
            error.contains("self or duplicate link: REQ-000001"),
            "{error}"
        );
        // A target named both as a requirement and as related is a duplicate.
        let error = refused(with_authored(), |r| {
            entry(r, "SPEC-000002").related = vec!["REQ-000001".into()];
        });
        assert!(
            error.contains("self or duplicate link: SPEC-000002"),
            "{error}"
        );
    }

    #[test]
    fn only_specifications_implement_and_only_requirements_are_implemented() {
        let error = refused(with_authored(), |r| {
            entry(r, "SPEC-000002").requirements = vec!["SPEC-000001".into()];
        });
        assert!(
            error.contains("requirement target has wrong category"),
            "{error}"
        );
        let error = refused(with_authored(), |r| {
            entry(r, "REQ-000001").requirements = vec!["SPEC-000001".into()];
        });
        assert!(
            error.contains("only specifications implement requirements: REQ-000001"),
            "{error}"
        );
    }

    #[test]
    fn an_approval_is_required_of_approved_records_and_refused_of_others() {
        let error = refused(with_authored(), |r| {
            entry(r, "REQ-000001").status = Status::Approved;
        });
        assert!(error.contains("approved entry has no approval"), "{error}");
        let error = refused(with_authored(), |r| {
            approve(r, "REQ-000001");
            entry(r, "REQ-000001").status = Status::Proposed;
        });
        assert!(
            error.contains("nonapproved entry carries approval: REQ-000001"),
            "{error}"
        );
        let error = refused(with_authored(), |r| {
            approve(r, "REQ-000001");
            entry(r, "REQ-000001").status = Status::Retired;
        });
        assert!(
            error.contains("nonapproved entry carries approval: REQ-000001"),
            "{error}"
        );
    }

    /// An approval names the revision it was given at: none past the
    /// registry's own, and none before the first.
    #[test]
    fn an_approval_names_a_revision_the_registry_has_reached() {
        let r = with_authored();
        let current = r.manifest.revision;
        for revision in [0, current + 1] {
            let error = refused(with_authored(), |r| {
                approve(r, "REQ-000001");
                entry(r, "REQ-000001").approval.as_mut().unwrap().revision = revision;
            });
            assert!(
                error.contains("invalid approval revision"),
                "{revision}: {error}"
            );
        }
        let mut r = with_authored();
        approve(&mut r, "REQ-000001");
        entry(&mut r, "REQ-000001")
            .approval
            .as_mut()
            .unwrap()
            .revision = current;
        refresh(&mut r).unwrap();
        validate(&r).unwrap();
    }

    #[test]
    fn an_approved_record_may_depend_only_on_approved_records() {
        let error = refused(with_authored(), |r| approve(r, "SPEC-000002"));
        assert!(
            error.contains("approved entry depends on unapproved/retired entry: SPEC-000002"),
            "{error}"
        );
        let mut r = with_authored();
        approve(&mut r, "REQ-000001");
        approve(&mut r, "SPEC-000002");
        refresh(&mut r).unwrap();
        validate(&r).unwrap();
    }

    /// Requirements and specifications are approved against acceptance
    /// criteria; observations and the other kinds record what is, and need none.
    #[test]
    fn approved_requirements_need_acceptance_criteria_but_observations_do_not() {
        let error = refused(with_authored(), |r| {
            approve(r, "REQ-000001");
            entry(r, "REQ-000001").acceptance.clear();
        });
        assert!(
            error.contains(
                "approved requirement/specification needs acceptance criteria: REQ-000001"
            ),
            "{error}"
        );
        let mut r = fixture();
        let mut observation = authored("OBS-000001", "observation");
        observation["acceptance"] = json!([]);
        insert(&mut r, observation);
        approve(&mut r, "OBS-000001");
        refresh(&mut r).unwrap();
        validate(&r).unwrap();
    }

    /// A record without evidence is an authored judgment: it needs its own
    /// rationale, and may claim nothing that only a quoted source can carry.
    #[test]
    fn a_record_without_evidence_claims_nothing_only_a_source_can_carry() {
        let span = || json!({"source":source_id("doc","/cell"),"start":0,"end":3,"quote":"7世代"});
        let cases: Vec<(&str, Edit<'_, Value>)> = vec![
            (
                "needs a rationale",
                Box::new(|e| {
                    e.as_object_mut().unwrap().remove("rationale");
                }),
            ),
            (
                "empty required text",
                Box::new(|e| e["rationale"] = json!("  ")),
            ),
            (
                "stated condition requires archived evidence: REQ-000001",
                Box::new(|e| {
                    e["condition"] = json!({"basis":"stated","text":"毎日","evidence":[span()]})
                }),
            ),
            (
                "quantity citations require archived evidence: REQ-000001",
                Box::new(|e| {
                    e["value"] = json!({"kind":"quantity","amount":7,"unit":"世代","comparison":"eq",
                        "interpretation":{"kind":"canonical"},"basis":span()})
                }),
            ),
            (
                "unresolved quantity requires interpretation before registry adoption: REQ-000001",
                Box::new(|e| e["value"] = json!({"kind":"quantity_expression","basis":span()})),
            ),
            (
                "table category is not allowed",
                Box::new(|e| {
                    e["value"] =
                        json!({"kind":"table","title":[],"description":[],"cells":[],"notes":[]})
                }),
            ),
            (
                "table requires archived evidence: REQ-000001",
                Box::new(|e| {
                    e["category"] = json!("reference");
                    e["value"] =
                        json!({"kind":"table","title":[],"description":[],"cells":[],"notes":[]})
                }),
            ),
        ];
        for (expected, edit) in cases {
            let mut value = authored("REQ-000001", "requirement");
            edit(&mut value);
            let error = refused(with_authored(), |r| {
                r.entries
                    .insert("REQ-000001".into(), serde_json::from_value(value).unwrap());
            });
            assert!(error.contains(expected), "{expected}: {error}");
        }
        // A quantity of its own unit, with no citation, is an authored judgment.
        let mut r = with_authored();
        let mut value = authored("REQ-000001", "requirement");
        value["value"] = json!({"kind":"quantity","amount":7,"unit":"世代","comparison":"eq",
            "interpretation":{"kind":"canonical"}});
        r.entries
            .insert("REQ-000001".into(), serde_json::from_value(value).unwrap());
        refresh(&mut r).unwrap();
        validate(&r).unwrap();
    }

    #[test]
    fn evidence_must_quote_its_source_exactly_within_its_text() {
        let cases: Vec<(&str, Edit<'_, Evidence>)> = vec![
            (
                "evidence quote mismatch",
                Box::new(|ev| ev.span.quote = "8世代".into()),
            ),
            ("invalid evidence range", Box::new(|ev| ev.span.end = 4)),
            (
                "invalid evidence range",
                Box::new(|ev| {
                    ev.span.start = 1;
                    ev.span.end = 1;
                    ev.span.quote = String::new();
                }),
            ),
            (
                "unknown evidence source",
                Box::new(|ev| ev.span.source = source_id("doc", "/elsewhere")),
            ),
            // A snapshot the registry does not hold leaves its manifest naming
            // evidence it has no file of.
            (
                "evidence set mismatch",
                Box::new(|ev| ev.snapshot = "c".repeat(64)),
            ),
        ];
        for (expected, edit) in cases {
            let error = refused(fixture(), |r| {
                edit(&mut entry(r, "SPEC-000001").evidence[0]);
            });
            assert!(error.contains(expected), "{expected}: {error}");
        }
    }

    /// Ranges count characters, not bytes: "7世代" is three characters and
    /// seven bytes.
    #[test]
    fn evidence_ranges_count_characters() {
        let error = refused(fixture(), |r| {
            let ev = &mut entry(r, "SPEC-000001").evidence[0];
            ev.span.start = 1;
            ev.span.quote = "世代".into();
        });
        // The range and quote agree; the claim no longer quotes its amount.
        assert!(
            error.contains("quantity basis must be contained in item evidence: SPEC-000001"),
            "{error}"
        );
    }

    #[test]
    fn a_snapshot_whose_contents_no_longer_match_its_hash_is_refused() {
        let mut r = fixture();
        let key = r.inputs.keys().next().unwrap().clone();
        r.inputs.get_mut(&key).unwrap()["warnings"] = json!(["doc: edited"]);
        assert!(message(validate(&r)).contains("evidence fingerprint mismatch"));
    }

    #[test]
    fn the_manifest_must_list_exactly_the_records_snapshots_and_archives_held() {
        let mut r = fixture();
        r.manifest
            .records
            .insert("REQ-000001".into(), "0".repeat(64));
        assert!(message(validate(&r)).contains("record set mismatch"));
        let mut r = fixture();
        r.manifest.evidence.insert("d".repeat(64));
        assert!(message(validate(&r)).contains("evidence set mismatch"));
        let mut r = fixture();
        r.manifest.archives.insert("extra".into(), "0".repeat(64));
        assert!(message(validate(&r)).contains("archive set mismatch"));
        let mut r = fixture();
        r.archives.get_mut("judgments").unwrap()["audits"] = json!([]);
        assert!(message(validate(&r)).contains("invalid archive or fingerprint"));
    }

    #[test]
    fn the_last_change_must_be_the_one_that_made_the_current_revision() {
        let mut r = fixture();
        r.manifest.last_change.revision += 1;
        assert!(message(validate(&r)).contains("change identity mismatch"));
        let mut r = fixture();
        r.manifest.last_change.parent = Some("e".repeat(64));
        assert!(message(validate(&r)).contains("change identity mismatch"));
        let mut r = fixture();
        r.manifest.last_change.actor = " ".into();
        assert!(message(validate(&r)).contains("empty required text"));
    }

    #[test]
    fn a_registry_of_another_schema_or_revision_zero_is_refused() {
        let mut r = fixture();
        r.manifest.schema_version = 2;
        assert!(message(validate(&r)).contains("unsupported registry version"));
        let mut r = fixture();
        r.manifest.revision = 0;
        r.manifest.last_change.revision = 0;
        assert!(message(validate(&r)).contains("unsupported registry version"));
    }

    /// Two requirements stating different values of one subject, property
    /// and condition.
    fn contradicting() -> Registry {
        let mut r = fixture();
        insert(&mut r, authored("REQ-000001", "requirement"));
        let mut other = authored("REQ-000002", "requirement");
        other["value"]["text"] = json!("別方式");
        insert(&mut r, other);
        refresh(&mut r).unwrap();
        r
    }

    #[test]
    fn claims_with_different_values_conflict_and_may_not_both_be_approved() {
        let r = contradicting();
        validate(&r).unwrap();
        assert_eq!(conflicts(&r, false), [vec!["REQ-000001", "REQ-000002"]]);
        assert!(conflicts(&r, true).is_empty());
        let error = refused(contradicting(), |r| {
            approve(r, "REQ-000001");
            approve(r, "REQ-000002");
        });
        assert!(error.contains("conflicting approved claims"), "{error}");
        // One approved claim is no conflict among approved claims.
        let mut r = contradicting();
        approve(&mut r, "REQ-000001");
        refresh(&mut r).unwrap();
        validate(&r).unwrap();
        assert!(conflicts(&r, true).is_empty());
    }

    #[test]
    fn retired_records_and_other_kinds_make_no_conflict() {
        let mut r = contradicting();
        entry(&mut r, "REQ-000002").status = Status::Retired;
        assert!(conflicts(&r, false).is_empty());
        let mut r = contradicting();
        entry(&mut r, "REQ-000002").category = Category::Observation;
        assert!(conflicts(&r, false).is_empty());
        // The same value written with other spacing is the same claim.
        let mut r = contradicting();
        entry(&mut r, "REQ-000002").value = AtomicValue::Text {
            text: " リストア試験 ".into(),
        };
        assert!(conflicts(&r, false).is_empty());
    }

    #[test]
    fn a_record_cites_the_sources_of_its_evidence_and_of_its_stated_condition() {
        let mut e: Entry = serde_json::from_value(authored("REQ-000001", "requirement")).unwrap();
        assert!(cited(&e).is_empty());
        e.condition = serde_json::from_value(json!({"basis":"stated","text":"毎日",
            "evidence":[{"source":"condition","start":0,"end":1,"quote":"毎"}]}))
        .unwrap();
        e.evidence = vec![
            serde_json::from_value(json!({"snapshot":"s",
            "span":{"source":"value","start":0,"end":1,"quote":"7"}}))
            .unwrap(),
        ];
        assert_eq!(cited(&e), BTreeSet::from(["condition", "value"]));
    }

    /// Snapshots read for one registry are kept for the next only while it
    /// still holds them, and those it holds are verified once it is valid.
    #[test]
    fn snapshots_read_once_follow_the_registry_they_were_read_for() {
        let mut r = fixture();
        let mut snapshots = Snapshots::default();
        validate_with(&r, &mut snapshots).unwrap();
        let held: BTreeSet<_> = r.inputs.keys().cloned().collect();
        assert_eq!(snapshots.verified, held);
        assert_eq!(
            snapshots.inputs.keys().cloned().collect::<BTreeSet<_>>(),
            held
        );
        // A second capture added, then the first no longer cited or archived.
        let second = capture("other");
        let key = hash(&encoded(&second));
        r.inputs.insert(key.clone(), second);
        r.inputs.retain(|k, _| *k == key);
        snapshots.read(&r).unwrap();
        assert_eq!(snapshots.inputs.keys().collect::<Vec<_>>(), [&key]);
        assert_eq!(snapshots.verified, BTreeSet::from([key]));
    }
}
