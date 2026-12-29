use super::*;

pub fn import(
    input: spec::Input,
    model: spec::Model,
    ledger: Ledger,
    mut catalog: Catalog,
    project: String,
) -> Result<Registry> {
    ensure!(
        spec::assess(&input, &model)?.ready,
        "extraction model must pass validation"
    );
    ledger.verify(&model)?;
    catalog.validate_issue_documents(&input)?;
    nonempty(&catalog.actor)?;
    nonempty(&catalog.reason)?;
    let snapshot = hash(&bytes(&input)?);
    let judgments = json!({"input_hash":snapshot,"audits":model.audits,"exclusions":model.exclusions,"decisions":model.decisions});
    let mut entries = BTreeMap::new();
    for item in model.items {
        let c = catalog
            .entries
            .remove(&item.id)
            .context("missing classification")?;
        if let Some(reason) = &c.reason {
            nonempty(reason)?;
        }
        let entry = Entry {
            id: item.id,
            name: item.name.context("item needs a name")?,
            category: c.category,
            module: c.module,
            status: Status::Proposed,
            subject: item.subject,
            property: item.property,
            condition: item.condition,
            value: item.value,
            statement: item.statement,
            verification: item.verification,
            acceptance: vec![],
            requirements: c.requirements,
            related: c.related,
            evidence: item
                .evidence
                .into_iter()
                .map(|span| Evidence {
                    snapshot: snapshot.clone(),
                    span,
                })
                .collect(),
            rationale: c.reason,
            approval: None,
        };
        entries.insert(entry.id.clone(), entry);
    }
    ensure!(catalog.entries.is_empty(), "unknown classified items");
    let last_change = ChangeRecord {
        revision: 1,
        parent: None,
        actor: catalog.actor,
        reason: catalog.reason,
        changed: entries.keys().cloned().collect(),
        impacted: vec![],
        approved: vec![],
        aliases: BTreeMap::new(),
        resolved_issues: BTreeMap::new(),
        repointed: vec![],
        moved_documents: BTreeMap::new(),
    };
    let archives: BTreeMap<String, Value> = BTreeMap::from([("judgments".into(), judgments)]);
    let mut r = Registry {
        manifest: Manifest {
            schema_version: 1,
            project,
            revision: 1,
            parent: None,
            modules: catalog.modules,
            open_issues: catalog.open_issues,
            records: BTreeMap::new(),
            evidence: BTreeSet::from([snapshot.clone()]),
            archives: archives
                .iter()
                .map(|(k, v)| (k.clone(), hash(&encoded(v))))
                .collect(),
            issued: ledger.entries.into_keys().collect(),
            last_change,
        },
        entries,
        inputs: BTreeMap::from([(snapshot, serde_json::to_value(input)?)]),
        archives,
    };
    refresh(&mut r)?;
    validate(&r)?;
    Ok(r)
}
/// Check every known registry import boundary without creating a revision.
///
/// init deliberately fails fast because it is a write operation. This
/// read-only report is intended for operators and workflow preflight: it
/// keeps the same gates, but reports the independent gates together. `root`
/// is where init would write the registry.
pub fn preflight(
    input: &spec::Input,
    model: &spec::Model,
    ledger: &Ledger,
    catalog: &Catalog,
    project: &str,
    root: &Path,
) -> Result<Value> {
    let mut checks = Vec::new();
    add_check(&mut checks, "registry_absent", absent(root), None);

    let report = match spec::assess(input, model) {
        Ok(report) => {
            let details =
                json!({"summary":report.summary,"coverage":report.coverage,"issues":report.issues});
            add_check(
                &mut checks,
                "model_validation",
                if report.ready {
                    Ok(())
                } else {
                    Err(anyhow::anyhow!(
                        "model has validation issues, which spec check lists"
                    ))
                },
                Some(details),
            );
            Some(report)
        }
        Err(error) => {
            add_check(&mut checks, "model_validation", Err(error), None);
            None
        }
    };
    add_check(&mut checks, "identity_ledger", ledger.verify(model), None);
    add_check(&mut checks, "project", nonempty(project), None);
    add_check(&mut checks, "catalog_actor", nonempty(&catalog.actor), None);
    add_check(
        &mut checks,
        "catalog_reason",
        nonempty(&catalog.reason),
        None,
    );

    let model_ids: BTreeSet<_> = model.items.iter().map(|item| item.id.as_str()).collect();
    let catalog_ids: BTreeSet<_> = catalog.entries.keys().map(String::as_str).collect();
    let missing: BTreeSet<_> = model_ids.difference(&catalog_ids).copied().collect();
    let unknown: BTreeSet<_> = catalog_ids.difference(&model_ids).copied().collect();
    add_check(
        &mut checks,
        "classification_keys",
        ensure_result(
            missing.is_empty() && unknown.is_empty(),
            "model/catalog classification keys differ",
        ),
        Some(json!({"missing":missing,"unknown":unknown})),
    );

    if checks.iter().all(|check| check["ok"] == true) {
        let candidate = import(
            serde_json::from_value(serde_json::to_value(input)?)?,
            serde_json::from_value(serde_json::to_value(model)?)?,
            serde_json::from_value(serde_json::to_value(ledger)?)?,
            serde_json::from_value(serde_json::to_value(catalog)?)?,
            project.to_owned(),
        );
        add_check(&mut checks, "registry_import", candidate.map(|_| ()), None);
    }
    let ready = checks.iter().all(|check| check["ok"] == true);
    let passed = checks.iter().filter(|check| check["ok"] == true).count();
    let failed = checks.len() - passed;
    Ok(json!({
        "ready": ready,
        "summary": {"checks":checks.len(),"passed":passed,"failed":failed},
        "coverage": report.map(|r| r.coverage),
        "checks": checks,
    }))
}

/// The classification keys missing or unknown a response names of a gate.
pub const TOLD_KEYS: usize = 20;
/// `report`, of [`preflight`], as a response gives it unless all is asked
/// for: every gate with its result and message, and of what may be as long as
/// the input its counts and the first of it.
pub fn told_preflight(mut report: Value) -> Value {
    let coverage = |value: &mut Value| {
        if value.is_object() {
            *value = spec::told_coverage(value.take(), false);
        }
    };
    coverage(&mut report["coverage"]);
    for check in report["checks"].as_array_mut().into_iter().flatten() {
        let name = check["name"].as_str().unwrap_or_default().to_owned();
        let Some(details) = check.get_mut("details").and_then(Value::as_object_mut) else {
            continue;
        };
        match name.as_str() {
            "model_validation" => {
                // The coverage stands beside the gates.
                details.remove("issues");
                details.remove("coverage");
            }
            "classification_keys" => {
                for key in ["missing", "unknown"] {
                    let Some(ids) = details.get_mut(key).and_then(Value::as_array_mut) else {
                        continue;
                    };
                    let total = ids.len();
                    if total > TOLD_KEYS {
                        ids.truncate(TOLD_KEYS);
                        details.insert(format!("{key}_total"), json!(total));
                    }
                }
            }
            _ => {}
        }
    }
    report
}

/// Points the evidence of the records citing an earlier snapshot at one of
/// the snapshots `added` by this change that holds every source they cite
/// from the earlier one as it is, of the same version of its document: the
/// same version, structure requirements, structures and merges. The earlier
/// snapshot is then cited no more and leaves the registry, so the snapshots
/// follow the captures kept rather than the changes made. One the judgments
/// of an archive name stays, as the record of what they were made on.
/// Returns the records re-pointed, in order; they keep their approvals, as
/// what they quote is the same.
fn repoint(r: &mut Registry, added: &BTreeSet<String>) -> Result<Vec<String>> {
    if added.is_empty() {
        return Ok(vec![]);
    }
    let archived: BTreeSet<&str> = r
        .archives
        .values()
        .filter_map(|judgments| judgments["input_hash"].as_str())
        .collect();
    // The sources each earlier snapshot is cited for, by the records citing it.
    let mut wanted: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for e in r.entries.values() {
        let needed = cited(e);
        for ev in &e.evidence {
            if !added.contains(&ev.snapshot) && !archived.contains(ev.snapshot.as_str()) {
                wanted
                    .entry(ev.snapshot.as_str())
                    .or_default()
                    .extend(needed.iter().copied());
            }
        }
    }
    // A source by its ID, the first with it as validation reads it, and
    // what a snapshot holds of a document besides its sources.
    fn sources(input: &spec::Input) -> Result<BTreeMap<String, Vec<u8>>> {
        let mut sources = BTreeMap::new();
        for source in &input.sources {
            if !sources.contains_key(&source.id) {
                sources.insert(source.id.clone(), bytes(source)?);
            }
        }
        Ok(sources)
    }
    fn document(input: &spec::Input, name: &str) -> Result<Vec<u8>> {
        bytes(&json!([
            input.revisions.get(name),
            input.structure_requirements.get(name),
            input.structures.get(name),
            input.merges.get(name)
        ]))
    }
    let read = |key: &str| spec::Input::deserialize(&r.inputs[key]);
    let fresh = added
        .iter()
        .map(|key| {
            let input = read(key)?;
            let held = sources(&input)?;
            Ok((key, input, held))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut moves = BTreeMap::new();
    for (old, ids) in &wanted {
        let earlier = read(old)?;
        let cited: BTreeMap<String, Vec<u8>> = sources(&earlier)?
            .into_iter()
            .filter(|(id, _)| ids.contains(id.as_str()))
            .collect();
        let documents: BTreeSet<&str> = earlier
            .sources
            .iter()
            .filter(|s| cited.contains_key(&s.id))
            .map(|s| s.document.as_str())
            .collect();
        'fresh: for (key, input, held) in &fresh {
            if cited
                .iter()
                .any(|(id, source)| held.get(id) != Some(source))
            {
                continue;
            }
            for name in &documents {
                if document(&earlier, name)? != document(input, name)? {
                    continue 'fresh;
                }
            }
            moves.insert(old.to_string(), (*key).clone());
            break;
        }
    }
    let mut repointed = vec![];
    for e in r.entries.values_mut() {
        let mut moved = false;
        for ev in &mut e.evidence {
            if let Some(new) = moves.get(&ev.snapshot) {
                ev.snapshot = new.clone();
                moved = true;
            }
        }
        if moved {
            repointed.push(e.id.clone());
        }
    }
    Ok(repointed)
}

pub(super) fn add_check(
    checks: &mut Vec<Value>,
    name: &str,
    result: Result<()>,
    details: Option<Value>,
) {
    match result {
        Ok(()) => checks.push(json!({"name":name,"ok":true})),
        Err(error) => checks.push(json!({
            "name": name,
            "ok": false,
            "message": format!("{error:#}"),
            "details": details.unwrap_or(Value::Null),
        })),
    }
}

pub(super) fn ensure_result(condition: bool, message: &str) -> Result<()> {
    ensure!(condition, message.to_owned());
    Ok(())
}

pub fn apply(r: Registry, change: Change, additional: Vec<spec::Input>) -> Result<Registry> {
    apply_with(r, change, additional, Snapshots::default())
}

/// [`apply`] to a registry whose snapshots `snapshots` read.
pub(super) fn apply_with(
    mut r: Registry,
    change: Change,
    additional: Vec<spec::Input>,
    mut snapshots: Snapshots,
) -> Result<Registry> {
    let parent = fingerprint(&r)?;
    ensure!(
        change.base_hash == parent,
        "stale base revision: the registry was changed since base_hash was taken; look at what changed, and take summary.base_hash of spec registry check"
    );
    nonempty(&change.actor)?;
    nonempty(&change.reason)?;
    let mut added = BTreeSet::new();
    for input in additional {
        let v = serde_json::to_value(input)?;
        let h = hash(&encoded(&v));
        if !r.inputs.contains_key(&h) {
            added.insert(h.clone());
        }
        r.manifest.evidence.insert(h.clone());
        r.inputs.insert(h, v);
    }
    for (slug, title) in change.modules {
        ensure!(self::slug(&slug), "invalid module slug");
        nonempty(&title)?;
        r.manifest.modules.insert(slug, title);
    }
    let mut touched = BTreeSet::new();
    let mut aliases = BTreeMap::new();
    // The last number of each prefix, found in the issued IDs once and then
    // counted on, rather than searched again for every new entry.
    let mut numbers: BTreeMap<&str, u64> = BTreeMap::new();
    for e in &change.entries {
        ensure!(
            touched.insert(e.id.clone()),
            "duplicate change ID: {}",
            e.id
        );
        if e.id.starts_with("new:") {
            ensure!(slug(&e.id[4..]), "invalid temporary ID");
            let prefix = match e.category {
                Category::Requirement => "REQ",
                Category::Specification => "SPEC",
                Category::Observation => "OBS",
                Category::Estimate => "EST",
                Category::Reference => "REF",
            };
            let last = match numbers.get(prefix) {
                Some(&last) => last,
                None => r
                    .manifest
                    .issued
                    .iter()
                    .filter_map(|s| s.strip_prefix(&format!("{prefix}-")))
                    .filter_map(|s| s.parse::<u64>().ok())
                    .max()
                    .unwrap_or(0),
            };
            let next = last.checked_add(1).context("ID overflow")?;
            numbers.insert(prefix, next);
            let id = format!("{prefix}-{next:06}");
            r.manifest.issued.insert(id.clone());
            aliases.insert(e.id.clone(), id);
        } else {
            ensure!(
                r.entries.contains_key(&e.id),
                "unknown update ID; use new:<key>: {}",
                e.id
            );
            ensure!(
                r.entries[&e.id].status != Status::Retired,
                "cannot reactivate retired ID: {}",
                e.id
            );
        }
        ensure!(
            e.status == Status::Proposed && e.approval.is_none(),
            "submitted entries must be proposed without approval: {}",
            e.id
        );
    }
    let mut changed = BTreeSet::new();
    for mut e in change.entries {
        if let Some(id) = aliases.get(&e.id) {
            e.id = id.clone();
        }
        for target in e.requirements.iter_mut().chain(&mut e.related) {
            if let Some(id) = aliases.get(target) {
                *target = id.clone();
            }
        }
        changed.insert(e.id.clone());
        r.entries.insert(e.id.clone(), e);
    }
    for id in change.retire {
        ensure!(
            changed.insert(id.clone()),
            "duplicate retirement/update: {id}"
        );
        let e = r
            .entries
            .get_mut(&id)
            .with_context(|| format!("unknown retirement ID: {id}"))?;
        ensure!(e.status != Status::Retired, "already retired: {id}");
        e.status = Status::Retired;
        e.approval = None;
    }
    let mut dependents = BTreeMap::<&str, Vec<&str>>::new();
    for entry in r.entries.values() {
        for target in entry.requirements.iter().chain(&entry.related) {
            dependents
                .entry(target)
                .or_default()
                .push(entry.id.as_str());
        }
    }
    let mut affected = changed.clone();
    let mut pending: std::collections::VecDeque<_> = changed.iter().map(String::as_str).collect();
    while let Some(id) = pending.pop_front() {
        if let Some(referrers) = dependents.get(id) {
            for &referrer in referrers {
                if affected.insert(referrer.to_owned()) {
                    pending.push_back(referrer);
                }
            }
        }
    }
    if !change.add_issues.is_empty() {
        affected.extend(
            r.entries
                .values()
                .filter(|e| e.status == Status::Approved)
                .map(|e| e.id.clone()),
        );
    }
    let impacted: Vec<_> = affected.difference(&changed).cloned().collect();
    for id in &impacted {
        let e = r.entries.get_mut(id).unwrap();
        if e.status == Status::Approved {
            e.status = Status::Proposed;
            e.approval = None;
        }
    }
    for (issue, resolution) in &change.resolve_issues {
        nonempty(resolution)?;
        ensure!(
            r.manifest.open_issues.contains(issue),
            "unknown issue resolution: resolve_issues names an open issue by its whole text, as spec registry check gives it, and none is {issue:?}"
        );
        r.manifest.open_issues.retain(|x| x != issue);
    }
    r.manifest.open_issues.extend(change.add_issues);
    r.manifest.revision += 1;
    r.manifest.parent = Some(parent.clone());
    let mut approved = Vec::new();
    let mut seen = BTreeSet::new();
    for approval in change.approve {
        ensure!(
            r.manifest.open_issues.is_empty(),
            "resolve open issues before approval: {} remain, which spec registry check lists",
            r.manifest.open_issues.len()
        );
        nonempty(&approval.reason)?;
        let id = aliases.get(&approval.id).cloned().unwrap_or(approval.id);
        ensure!(seen.insert(id.clone()), "duplicate approval: {id}");
        let e = r
            .entries
            .get_mut(&id)
            .with_context(|| format!("unknown approval ID: {id}"))?;
        ensure!(
            e.status == Status::Proposed,
            "only proposed entries can be approved: {id}"
        );
        e.status = Status::Approved;
        e.approval = Some(Approval {
            actor: change.actor.clone(),
            reason: approval.reason,
            revision: r.manifest.revision,
        });
        approved.push(id);
    }
    let repointed = repoint(&mut r, &added)?;
    r.manifest.last_change = ChangeRecord {
        revision: r.manifest.revision,
        parent: Some(parent),
        actor: change.actor,
        reason: change.reason,
        changed: changed.into_iter().collect(),
        impacted,
        approved,
        aliases,
        resolved_issues: change.resolve_issues,
        repointed,
        moved_documents: BTreeMap::new(),
    };
    refresh(&mut r)?;
    validate_with(&r, &mut snapshots)?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::{
        applied, authored, capture, catalog, change, classification, fixture, imported, message,
        source_id, with_authored,
    };

    #[test]
    fn import_proposes_each_item_on_the_capture_its_judgments_were_made_on() {
        let (input, ..) = imported();
        let snapshot = hash(&bytes(&input).unwrap());
        let r = fixture();
        assert_eq!(r.manifest.revision, 1);
        assert_eq!(r.manifest.parent, None);
        assert_eq!(
            r.manifest.issued,
            BTreeSet::from(["SPEC-000001".to_owned()])
        );
        assert_eq!(r.manifest.last_change.changed, ["SPEC-000001"]);
        let e = &r.entries["SPEC-000001"];
        assert_eq!(e.status, Status::Proposed);
        assert!(e.approval.is_none() && e.acceptance.is_empty());
        assert_eq!(e.module, "backup");
        assert_eq!(
            e.rationale.as_deref(),
            Some("原資料は仕様のみ。対応要件の登録が必要")
        );
        assert!(e.evidence.iter().all(|ev| ev.snapshot == snapshot));
        assert_eq!(r.inputs.keys().collect::<Vec<_>>(), [&snapshot]);
        assert_eq!(r.archives["judgments"]["input_hash"], json!(snapshot));
        assert_eq!(
            r.archives["judgments"]["audits"][0]["source"],
            json!(source_id("doc", "/cell"))
        );
    }

    #[test]
    fn import_refuses_a_catalog_that_does_not_classify_each_item_once() {
        let import_with = |entries: Value, edit: &dyn Fn(&mut Catalog)| {
            let (input, model, ledger, _) = imported();
            let mut catalog = catalog(entries);
            edit(&mut catalog);
            import(input, model, ledger, catalog, "example".into())
        };
        let none = |_: &mut Catalog| {};
        assert!(message(import_with(json!({}), &none)).contains("missing classification"));
        let mut extra = classification();
        extra["REQ-000001"] = json!({"category":"requirement","module":"backup"});
        assert!(message(import_with(extra, &none)).contains("unknown classified items"));
        let mut blank = classification();
        blank["SPEC-000001"]["reason"] = json!(" ");
        assert!(message(import_with(blank, &none)).contains("empty required text"));
        assert!(
            message(import_with(classification(), &|c| c.actor = " ".into()))
                .contains("empty required text")
        );
        assert!(
            message(import_with(classification(), &|c| {
                c.open_issues = vec!["unscoped".into()];
            }))
            .contains("explicit document scope")
        );
    }

    #[test]
    fn import_refuses_a_model_that_does_not_pass_validation() {
        let (input, model, ledger, catalog) = imported();
        let mut model = serde_json::to_value(model).unwrap();
        // Unaudited, the source is not ready, though nothing in it is malformed.
        model["audits"] = json!([]);
        let model = serde_json::from_value(model).unwrap();
        let error = message(import(input, model, ledger, catalog, "example".into()));
        assert!(
            error.contains("extraction model must pass validation"),
            "{error}"
        );
    }

    /// Where no registry is.
    fn nowhere() -> std::path::PathBuf {
        "no/registry".into()
    }

    fn failed(report: &Value) -> Vec<&str> {
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["ok"] == false)
            .map(|check| check["name"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn preflight_reports_every_failing_gate_together_without_importing() {
        let (input, model, ledger, mut catalog) = imported();
        catalog.actor = " ".into();
        catalog.entries.clear();
        catalog.entries.insert(
            "REQ-000009".into(),
            serde_json::from_value(json!({"category":"requirement","module":"backup"})).unwrap(),
        );
        let report = preflight(&input, &model, &ledger, &catalog, "", &nowhere()).unwrap();
        assert_eq!(report["ready"], false);
        assert_eq!(
            failed(&report),
            ["project", "catalog_actor", "classification_keys"]
        );
        assert_eq!(report["summary"], json!({"checks":7,"passed":4,"failed":3}));
        let keys = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["name"] == "classification_keys")
            .unwrap();
        assert_eq!(
            keys["details"],
            json!({"missing":["SPEC-000001"],"unknown":["REQ-000009"]})
        );
        assert!(
            report["checks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|check| check["name"] != "registry_import")
        );
    }

    #[test]
    fn preflight_tries_the_import_once_the_other_gates_pass() {
        let (input, model, ledger, catalog) = imported();
        let report = preflight(&input, &model, &ledger, &catalog, "example", &nowhere()).unwrap();
        assert_eq!(report["ready"], true, "{report}");
        assert_eq!(report["summary"], json!({"checks":8,"passed":8,"failed":0}));
        assert_eq!(report["checks"][7]["name"], "registry_import");
        // A classification into a module the catalog does not declare
        // passes each gate alone and fails only the import.
        let mut catalog = catalog;
        catalog.entries.get_mut("SPEC-000001").unwrap().module = "other".into();
        let report = preflight(&input, &model, &ledger, &catalog, "example", &nowhere()).unwrap();
        assert_eq!(report["ready"], false);
        assert_eq!(failed(&report), ["registry_import"]);
        assert!(
            report["checks"][7]["message"]
                .as_str()
                .unwrap()
                .contains("unknown module: other")
        );
    }

    #[test]
    fn new_records_are_numbered_after_the_highest_id_ever_issued_for_their_kind() {
        let mut r = fixture();
        // An ID issued once is never issued again, though no record holds it.
        r.manifest.issued.insert("REQ-000007".into());
        let mut second = authored("new:second", "requirement");
        second["subject"] = json!("二件目");
        let r = applied(
            r,
            json!({"entries":[authored("new:first","requirement"), second,
                authored("new:measured","observation"), authored("new:spec","specification")]}),
        );
        let aliases = &r.manifest.last_change.aliases;
        assert_eq!(aliases["new:first"], "REQ-000008");
        assert_eq!(aliases["new:second"], "REQ-000009");
        assert_eq!(aliases["new:measured"], "OBS-000001");
        assert_eq!(aliases["new:spec"], "SPEC-000002");
        assert!(r.manifest.issued.contains("REQ-000009"));
        assert_eq!(
            r.manifest.last_change.changed,
            ["OBS-000001", "REQ-000008", "REQ-000009", "SPEC-000002"]
        );
    }

    #[test]
    fn temporary_ids_name_the_new_records_in_links_and_approvals() {
        let mut spec = authored("new:spec", "specification");
        spec["property"] = json!("試験方式");
        spec["requirements"] = json!(["new:req"]);
        let r = applied(
            fixture(),
            json!({"entries":[authored("new:req","requirement"), spec],
                "approve":[{"id":"new:spec","reason":"accepted"},{"id":"new:req","reason":"accepted"}]}),
        );
        assert_eq!(r.entries["SPEC-000002"].requirements, ["REQ-000001"]);
        for id in ["REQ-000001", "SPEC-000002"] {
            let approval = r.entries[id].approval.as_ref().unwrap();
            assert_eq!(r.entries[id].status, Status::Approved);
            assert_eq!(approval.revision, 2);
            assert_eq!(approval.actor, "reviewer");
        }
        assert_eq!(
            r.manifest.last_change.approved,
            ["SPEC-000002", "REQ-000001"]
        );
    }

    #[test]
    fn malformed_changes_are_refused() {
        let base = || {
            applied(
                with_authored(),
                json!({"retire":["SPEC-000002"],"add_issues":["open question"]}),
            )
        };
        let cases = [
            (
                "duplicate change ID",
                json!({"entries":[authored("new:a","requirement"), authored("new:a","requirement")]}),
            ),
            (
                "invalid temporary ID",
                json!({"entries":[authored("new:Bad","requirement")]}),
            ),
            (
                "invalid temporary ID",
                json!({"entries":[authored("new:","requirement")]}),
            ),
            (
                "unknown update ID; use new:<key>",
                json!({"entries":[authored("REQ-000002","requirement")]}),
            ),
            (
                "cannot reactivate retired ID",
                json!({"entries":[authored("SPEC-000002","specification")]}),
            ),
            ("invalid module slug", json!({"modules":{"Bad":"title"}})),
            ("empty required text", json!({"modules":{"fine":" "}})),
            ("unknown retirement ID", json!({"retire":["REQ-000002"]})),
            ("already retired", json!({"retire":["SPEC-000002"]})),
            (
                "duplicate retirement/update",
                json!({"retire":["REQ-000001","REQ-000001"]}),
            ),
            (
                "duplicate retirement/update",
                json!({"entries":[authored("REQ-000001","requirement")],"retire":["REQ-000001"]}),
            ),
            (
                "unknown issue resolution",
                json!({"resolve_issues":{"another question":"answered"}}),
            ),
            (
                "empty required text",
                json!({"resolve_issues":{"open question":" "}}),
            ),
            (
                "resolve open issues before approval",
                json!({"approve":[{"id":"REQ-000001","reason":"ok"}]}),
            ),
        ];
        for (expected, body) in cases {
            let r = base();
            let c = change(&r, body.clone());
            let error = message(apply(r, c, vec![]));
            assert!(error.contains(expected), "{expected}: {body}: {error}");
        }
        let mut approved = authored("new:a", "requirement");
        approved["status"] = json!("approved");
        approved["approval"] = json!({"actor":"a","reason":"r","revision":1});
        let mut proposed_with_approval = authored("new:a", "requirement");
        proposed_with_approval["approval"] = json!({"actor":"a","reason":"r","revision":1});
        let resolved = || {
            applied(
                base(),
                json!({"resolve_issues":{"open question":"answered"}}),
            )
        };
        let cases = [
            (
                "submitted entries must be proposed without approval",
                json!({"entries":[approved]}),
            ),
            (
                "submitted entries must be proposed without approval",
                json!({"entries":[proposed_with_approval]}),
            ),
            (
                "duplicate approval",
                json!({"approve":[{"id":"REQ-000001","reason":"ok"},{"id":"REQ-000001","reason":"again"}]}),
            ),
            (
                "unknown approval ID",
                json!({"approve":[{"id":"REQ-000002","reason":"ok"}]}),
            ),
            (
                "only proposed entries can be approved",
                json!({"approve":[{"id":"SPEC-000002","reason":"ok"}]}),
            ),
            (
                "empty required text",
                json!({"approve":[{"id":"REQ-000001","reason":" "}]}),
            ),
        ];
        for (expected, body) in cases {
            let r = resolved();
            let c = change(&r, body.clone());
            let error = message(apply(r, c, vec![]));
            assert!(error.contains(expected), "{expected}: {body}: {error}");
        }
        let r = resolved();
        let mut c = change(&r, json!({}));
        c.reason = " ".into();
        assert!(message(apply(r, c, vec![])).contains("empty required text"));
        let r = resolved();
        let mut c = change(&r, json!({}));
        c.base_hash = fingerprint(&fixture()).unwrap();
        assert!(message(apply(r, c, vec![])).contains("stale base revision"));
    }

    /// Records depending on a changed one, directly or through others, go
    /// back to review; records that depend on nothing changed keep their approval.
    #[test]
    fn a_change_returns_its_dependents_to_review_and_leaves_the_others_approved() {
        let mut observation = authored("new:obs", "observation");
        observation["subject"] = json!("実績");
        let mut downstream = authored("new:down", "specification");
        downstream["property"] = json!("記録方式");
        downstream["related"] = json!(["SPEC-000002"]);
        let r = applied(
            with_authored(),
            json!({"entries":[observation, downstream],"approve":[
                {"id":"REQ-000001","reason":"ok"},{"id":"SPEC-000002","reason":"ok"},
                {"id":"new:down","reason":"ok"},{"id":"new:obs","reason":"ok"}]}),
        );
        let mut req = serde_json::to_value(&r.entries["REQ-000001"]).unwrap();
        req["status"] = json!("proposed");
        req["approval"] = Value::Null;
        req["statement"] = json!("改めた記述");
        let r = applied(r, json!({"entries":[req]}));
        assert_eq!(r.manifest.last_change.changed, ["REQ-000001"]);
        assert_eq!(
            r.manifest.last_change.impacted,
            ["SPEC-000002", "SPEC-000003"]
        );
        for id in ["REQ-000001", "SPEC-000002", "SPEC-000003"] {
            assert_eq!(r.entries[id].status, Status::Proposed, "{id}");
            assert!(r.entries[id].approval.is_none(), "{id}");
        }
        assert_eq!(r.entries["OBS-000001"].status, Status::Approved);
        // Its approval stays the one given at revision 3.
        assert_eq!(r.manifest.revision, 4);
        assert_eq!(
            r.entries["OBS-000001"].approval.as_ref().unwrap().revision,
            3
        );
    }

    #[test]
    fn retiring_a_record_drops_its_approval_and_returns_its_dependents_to_review() {
        let r = applied(
            with_authored(),
            json!({"approve":[{"id":"REQ-000001","reason":"ok"},{"id":"SPEC-000002","reason":"ok"}]}),
        );
        let r = applied(r, json!({"retire":["REQ-000001"]}));
        assert_eq!(r.entries["REQ-000001"].status, Status::Retired);
        assert!(r.entries["REQ-000001"].approval.is_none());
        assert_eq!(r.entries["SPEC-000002"].status, Status::Proposed);
        assert_eq!(r.manifest.last_change.changed, ["REQ-000001"]);
        assert_eq!(r.manifest.last_change.impacted, ["SPEC-000002"]);
        // A specification implementing a retired requirement cannot be approved again.
        let c = change(
            &r,
            json!({"approve":[{"id":"SPEC-000002","reason":"again"}]}),
        );
        assert!(message(apply(r, c, vec![])).contains("depends on unapproved/retired entry"));
    }

    #[test]
    fn an_added_issue_returns_every_approved_record_to_review() {
        let mut observation = authored("new:obs", "observation");
        observation["subject"] = json!("実績");
        let r = applied(
            fixture(),
            json!({"entries":[observation],"approve":[{"id":"new:obs","reason":"ok"}]}),
        );
        let r = applied(r, json!({"add_issues":["source contradiction"]}));
        assert_eq!(r.entries["OBS-000001"].status, Status::Proposed);
        assert_eq!(r.manifest.last_change.impacted, ["OBS-000001"]);
        assert_eq!(r.manifest.open_issues, ["source contradiction"]);
        let r = applied(
            r,
            json!({"resolve_issues":{"source contradiction":"owner confirmed"},
                "approve":[{"id":"OBS-000001","reason":"rechecked"}]}),
        );
        assert!(r.manifest.open_issues.is_empty());
        assert_eq!(r.entries["OBS-000001"].status, Status::Approved);
        assert_eq!(
            r.manifest.last_change.resolved_issues["source contradiction"],
            "owner confirmed"
        );
    }

    #[test]
    fn a_capture_no_record_cites_does_not_stay_in_the_registry() {
        let r = fixture();
        let held: spec::Input =
            serde_json::from_value(r.inputs.values().next().unwrap().clone()).unwrap();
        let other: spec::Input = serde_json::from_value(capture("other")).unwrap();
        let c = change(&r, json!({}));
        let r = apply(r, c, vec![held, other]).unwrap();
        assert_eq!(r.inputs.len(), 1);
        assert_eq!(r.manifest.evidence.len(), 1);
        assert!(r.manifest.last_change.repointed.is_empty());
    }

    /// A capture of `doc` as [`capture`] gives it, with `warnings` telling
    /// it apart and `merges` of the document, and its snapshot key.
    fn recapture(warnings: &str, merges: Value) -> (spec::Input, String) {
        let mut input = capture("doc");
        input["warnings"] = json!([warnings]);
        input["merges"] = merges;
        let input: spec::Input = serde_json::from_value(input).unwrap();
        let key = hash(&bytes(&input).unwrap());
        (input, key)
    }

    /// The fixture's specification as a new record `key` citing its source
    /// in the snapshot `snapshot`.
    fn citing(r: &Registry, key: &str, snapshot: &str) -> Value {
        let mut entry = serde_json::to_value(&r.entries["SPEC-000001"]).unwrap();
        entry["id"] = json!(key);
        entry["subject"] = json!(format!("バックアップ {key}"));
        entry["evidence"][0]["snapshot"] = json!(snapshot);
        entry
    }

    /// The registry with a record citing a capture its archive does not
    /// name, and that capture's key.
    fn on_earlier_capture() -> (Registry, String) {
        let r = fixture();
        let (earlier, key) = recapture("earlier", json!({}));
        let c = change(&r, json!({"entries":[citing(&r, "new:kept", &key)]}));
        (apply(r, c, vec![earlier]).unwrap(), key)
    }

    #[test]
    fn records_follow_a_capture_holding_their_source_and_its_document_as_they_were() {
        let (r, earlier) = on_earlier_capture();
        let (later, key) = recapture("later", json!({}));
        let c = change(&r, json!({"entries":[citing(&r, "new:added", &key)]}));
        let r = apply(r, c, vec![later]).unwrap();
        assert_eq!(r.manifest.last_change.repointed, ["SPEC-000002"]);
        assert_eq!(r.entries["SPEC-000002"].evidence[0].snapshot, key);
        assert!(!r.inputs.contains_key(&earlier));
        // The capture the judgments were made on stays cited.
        let initial = r.archives["judgments"]["input_hash"].as_str().unwrap();
        assert_eq!(r.entries["SPEC-000001"].evidence[0].snapshot, initial);
    }

    /// Merged cells change how a source reads in its sheet, so a capture
    /// with other merges of the document is no capture of the same version.
    #[test]
    fn records_stay_on_their_capture_when_a_later_one_holds_the_document_otherwise() {
        let (r, earlier) = on_earlier_capture();
        let (later, key) = recapture("later", json!({"doc":{"Sheet1":["A1:B1"]}}));
        let c = change(&r, json!({"entries":[citing(&r, "new:added", &key)]}));
        let r = apply(r, c, vec![later]).unwrap();
        assert!(r.manifest.last_change.repointed.is_empty());
        assert_eq!(r.entries["SPEC-000002"].evidence[0].snapshot, earlier);
        assert!(r.inputs.contains_key(&earlier) && r.inputs.contains_key(&key));
    }
}
