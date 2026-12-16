//! Shared semantic operations used by the CLI and persistent workflow.
//! File publication and validation have one implementation for both callers.
use crate::data::{encoded, hash, immutable, read};
use crate::{semantic, specifications as spec};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn assemble(input: &Path, reply: &[PathBuf], actor: &str, out: &Path) -> Result<spec::Report> {
    let input = spec::load_input(input)?;
    let replies = reply
        .iter()
        .map(|p| Ok(serde_json::from_value(read(p, None)?)?))
        .collect::<Result<Vec<_>>>()?;
    let (model, catalog, plan) = semantic::assemble(&input, replies, actor)?;
    let report = spec::assess(&input, &model)?;
    save_bundle(
        out,
        vec![
            ("model.json", serde_json::to_value(&model)?),
            ("catalog.json", serde_json::to_value(catalog)?),
            ("identity-plan.json", plan),
            ("check.json", serde_json::to_value(&report)?),
        ],
    )?;
    Ok(report)
}

pub fn apply_reviews(
    input: &Path,
    model: &Path,
    catalog: &Path,
    review: &[PathBuf],
    reviewer: &str,
    out: &Path,
    plan: Option<spec::ReviewPlan>,
) -> Result<spec::Report> {
    let input = spec::load_input(input)?;
    let reviews = review
        .iter()
        .map(|p| Ok(serde_json::from_value(read(p, None)?)?))
        .collect::<Result<Vec<_>>>()?;
    let mut model = spec::load_model(model)?;
    if let Some(plan) = plan {
        plan.validate(&input)?;
        if let Some(record) = &mut model.review {
            record.plan = plan;
        } else {
            model.review = Some(spec::ReviewRecord {
                content_hash: spec::review_content_hash(&model),
                plan,
                global: false,
                findings: vec![],
                replies: vec![],
            });
        }
    }
    let model = semantic::apply_reviews(
        &input,
        model,
        &serde_json::from_value(read(catalog, None)?)?,
        reviews,
        reviewer,
    )?;
    let report = spec::assess(&input, &model)?;
    let model_value = serde_json::to_value(&model)?;
    let catalog_value = serde_json::to_value(serde_json::from_value::<crate::registry::Catalog>(
        read(catalog, None)?,
    )?)?;
    let receipt = encoded(
        &json!({"model_hash":hash(&encoded(&model_value)),"catalog_hash":hash(&encoded(&catalog_value)),"reviewer":reviewer,"coverage":report.coverage.clone(),"assurance":report.assurance}),
    );
    let receipt_path = PathBuf::from(format!("{}.semantic-review.json", out.display()));
    let model_bytes = encoded(&model_value);
    for (path, bytes) in [(out, &model_bytes), (receipt_path.as_path(), &receipt)] {
        ensure!(
            !path.exists() || fs::read(path)? == *bytes,
            "output already exists with different content: {}",
            path.display()
        );
    }
    immutable(&receipt_path, &receipt)?;
    immutable(out, &model_bytes)?;
    Ok(report)
}

pub fn finalize(
    input: &Path,
    model: &Path,
    catalog: &Path,
    plan: &Path,
    out: &Path,
    registry_out: Option<&Path>,
    project: Option<String>,
) -> Result<()> {
    let input = spec::load_input(input)?;
    let receipt = read(
        &PathBuf::from(format!("{}.semantic-review.json", model.display())),
        None,
    )?;
    let model = spec::load_model(model)?;
    let catalog: crate::registry::Catalog = serde_json::from_value(read(catalog, None)?)?;
    ensure!(
        receipt["model_hash"] == hash(&encoded(&serde_json::to_value(&model)?))
            && receipt["catalog_hash"] == hash(&encoded(&serde_json::to_value(&catalog)?)),
        "reviewed model or catalog changed; repeat affected reviews and review-apply"
    );
    ensure!(
        model.review.as_ref().is_some_and(|r| r.global) && spec::assess(&input, &model)?.ready,
        "reviewed model must pass validation before initial ID assignment"
    );
    let plan: crate::specification_ids::Plan = serde_json::from_value(read(plan, None)?)?;
    ensure!(
        plan.retire.is_empty()
            && plan
                .items
                .values()
                .all(|a| matches!(a, crate::specification_ids::Action::New { .. })),
        "finalize is initial import only; use assign-ids with previous for updates"
    );
    let (model, ledger) = crate::specification_ids::assign(model, plan, None)?;
    let mut catalog = catalog;
    semantic::remap_catalog(&mut catalog, &ledger.history.last().unwrap().aliases)?;
    // Validate the actual registry import, including category/link invariants.
    let model_value = serde_json::to_value(&model)?;
    let ledger_value = serde_json::to_value(&ledger)?;
    let catalog_value = serde_json::to_value(&catalog)?;
    let registry = crate::registry::import(
        input,
        model,
        ledger,
        catalog,
        project.unwrap_or_else(|| "semantic-validation".into()),
    )?;
    let bundle = vec![
        ("model.json", model_value),
        ("model.json.ids.json", ledger_value),
        ("catalog.json", catalog_value),
    ];
    check_bundle(out, &bundle)?;
    if let Some(root) = &registry_out {
        crate::registry::save(&registry, root)?;
    }
    save_bundle(out, bundle)?;
    Ok(())
}

pub fn render(input: &Path, model: &Path, out: &Path, draft: bool) -> Result<PathBuf> {
    let input = spec::load_input(input)?;
    let model = spec::load_model(model)?;
    let text = spec::render(&input, &model, draft)?;
    let report_path = out.with_extension(format!(
        "{}.report.json",
        out.extension().unwrap_or_default().to_string_lossy()
    ));
    let report = encoded(
        &json!({"input_hash":model.input_hash,"model_hash":hash(&encoded(&serde_json::to_value(&model)?)),"validation":spec::assess(&input,&model)?}),
    );
    // Check both destinations before either write, preserving existing artifacts.
    for (path, bytes) in [
        (out, text.as_bytes()),
        (report_path.as_path(), report.as_slice()),
    ] {
        ensure!(
            !path.exists() || fs::read(path)? == bytes,
            "output already exists with different content: {}",
            path.display()
        );
    }
    immutable(&report_path, &report)?;
    immutable(out, text.as_bytes())?;
    Ok(report_path)
}

fn save_bundle(out: &std::path::Path, values: Vec<(&str, Value)>) -> Result<()> {
    check_bundle(out, &values)?;
    let files: Vec<_> = values
        .into_iter()
        .map(|(name, value)| (out.join(name), encoded(&value)))
        .collect();
    for (path, bytes) in files {
        immutable(&path, &bytes)?;
    }
    Ok(())
}

fn check_bundle(out: &std::path::Path, values: &[(&str, Value)]) -> Result<()> {
    for (name, value) in values {
        let path = out.join(name);
        let mut ancestor = path.parent();
        while let Some(parent) = ancestor {
            ensure!(
                !parent.exists() || parent.is_dir(),
                "output parent is not a directory: {}",
                parent.display()
            );
            ancestor = parent.parent();
        }
        ensure!(
            !path.exists() || fs::read(&path)? == encoded(value),
            "output already exists with different content: {}",
            path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files of one stage of the semantic pipeline under a temporary folder.
    struct Files {
        _temp: tempfile::TempDir,
        root: PathBuf,
        input: PathBuf,
        input_value: spec::Input,
    }

    impl Files {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().to_owned();
            let location = "/sheets/0/cells/0/value";
            let input = json!({"schema_version":1,"structure_requirements":{"doc":[]},
                "revisions":{"doc":"a".repeat(64)},"warnings":[],
                "sources":[{"id":hash(&encoded(&json!(["doc", location]))),"document":"doc",
                    "location":location,"text":"enabled",
                    "context":{"sheet":"表","cell":"A1","row":1,"column":1,"number_format":"General"}}]});
            let path = root.join("input.json");
            fs::write(&path, encoded(&input)).unwrap();
            Self {
                _temp: temp,
                input_value: serde_json::from_value(input).unwrap(),
                input: path,
                root,
            }
        }

        fn write(&self, name: &str, value: &Value) -> PathBuf {
            let path = self.root.join(name);
            fs::write(&path, encoded(value)).unwrap();
            path
        }

        fn reply(&self) -> PathBuf {
            self.write("reply.json", &json!({"packet":semantic::packet(&self.input_value, "doc").unwrap()["packet"],
                "document":"doc","modules":{"app":"Application"},"exclusions":[],"open_issues":[],
                "items":[{"key":"x","name":"x","section":"process","subject":"画面","property":"状態",
                    "condition":{"basis":"unspecified"},"value":{"kind":"text","text":"enabled"},
                    "statement":"enabled","evidence":["s1"],
                    "classification":{"category":"specification","module":"app","requirements":[],"related":[]}}]}))
        }

        /// The assembled bundle under `assembled/`.
        fn assembled(&self) -> PathBuf {
            let out = self.root.join("assembled");
            assemble(&self.input, &[self.reply()], "author", &out).unwrap();
            out
        }

        /// Review replies for the assembled bundle: of the document, and the
        /// global one unless `global` is false.
        fn reviews(&self, bundle: &Path, global: bool) -> Vec<PathBuf> {
            let model = spec::load_model(&bundle.join("model.json")).unwrap();
            let catalog: crate::registry::Catalog =
                serde_json::from_value(read(&bundle.join("catalog.json"), None).unwrap()).unwrap();
            let mut paths = vec![];
            for (name, document) in [
                ("review-doc.json", Some("doc")),
                ("review-global.json", None),
            ] {
                if document.is_none() && !global {
                    continue;
                }
                let packet =
                    semantic::review_packet(&self.input_value, &model, &catalog, document).unwrap();
                let audits = if document.is_some() {
                    json!([{"sources":["s1"],"rationale":"Checked against the original"}])
                } else {
                    json!([])
                };
                paths.push(self.write(
                    name,
                    &json!({"packet":packet["packet"],"document":document,
                    "audits":audits,"findings":[]}),
                ));
            }
            paths
        }

        /// The reviewed model of the assembled bundle.
        fn reviewed(&self, bundle: &Path, global: bool) -> PathBuf {
            let out = self.root.join("reviewed.json");
            apply_reviews(
                &self.input,
                &bundle.join("model.json"),
                &bundle.join("catalog.json"),
                &self.reviews(bundle, global),
                "reviewer",
                &out,
                None,
            )
            .unwrap();
            out
        }
    }

    #[test]
    fn assemble_writes_its_bundle_once_and_keeps_it_from_different_content() {
        let files = Files::new();
        let out = files.assembled();
        for name in [
            "model.json",
            "catalog.json",
            "identity-plan.json",
            "check.json",
        ] {
            assert!(out.join(name).is_file(), "{name}");
        }
        let model = fs::read(out.join("model.json")).unwrap();
        // The same assembly again writes the same bytes.
        assemble(&files.input, &[files.reply()], "author", &out).unwrap();
        let error = assemble(&files.input, &[files.reply()], "another author", &out).unwrap_err();
        assert!(format!("{error:#}").contains("output already exists with different content"));
        assert_eq!(fs::read(out.join("model.json")).unwrap(), model);
    }

    #[test]
    fn an_output_folder_that_is_a_file_is_refused_before_anything_is_written() {
        let files = Files::new();
        let out = files.root.join("taken");
        fs::write(&out, b"not a folder").unwrap();
        let error = assemble(&files.input, &[files.reply()], "author", &out).unwrap_err();
        assert!(format!("{error:#}").contains("output parent is not a directory"));
        assert_eq!(fs::read(&out).unwrap(), b"not a folder");
    }

    #[test]
    fn a_reviewed_model_publishes_with_assigned_ids_and_a_registry() {
        let files = Files::new();
        let bundle = files.assembled();
        let reviewed = files.reviewed(&bundle, true);
        let receipt = read(
            &PathBuf::from(format!("{}.semantic-review.json", reviewed.display())),
            None,
        )
        .unwrap();
        assert_eq!(receipt["reviewer"], "reviewer");
        assert_eq!(receipt["model_hash"], hash(&fs::read(&reviewed).unwrap()));
        let out = files.root.join("final");
        let registry = files.root.join("registry");
        finalize(
            &files.input,
            &reviewed,
            &bundle.join("catalog.json"),
            &bundle.join("identity-plan.json"),
            &out,
            Some(&registry),
            Some("project".into()),
        )
        .unwrap();
        let model = read(&out.join("model.json"), None).unwrap();
        let id = model["items"][0]["id"].as_str().unwrap();
        assert_ne!(id, "doc/x", "the temporary key is replaced");
        let catalog = read(&out.join("catalog.json"), None).unwrap();
        assert!(catalog["entries"].get(id).is_some());
        assert!(out.join("model.json.ids.json").is_file());
        assert!(crate::registry::load(&registry).is_ok());
    }

    #[test]
    fn finalize_refuses_a_model_changed_after_its_review() {
        let files = Files::new();
        let bundle = files.assembled();
        let reviewed = files.reviewed(&bundle, true);
        let mut model = read(&reviewed, None).unwrap();
        model["items"][0]["statement"] = json!("changed after review");
        fs::write(&reviewed, encoded(&model)).unwrap();
        let out = files.root.join("final");
        let error = finalize(
            &files.input,
            &reviewed,
            &bundle.join("catalog.json"),
            &bundle.join("identity-plan.json"),
            &out,
            None,
            None,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("reviewed model or catalog changed"));
        assert!(!out.exists());
    }

    #[test]
    fn finalize_refuses_a_model_without_its_global_review() {
        let files = Files::new();
        let bundle = files.assembled();
        let reviewed = files.reviewed(&bundle, false);
        let error = finalize(
            &files.input,
            &reviewed,
            &bundle.join("catalog.json"),
            &bundle.join("identity-plan.json"),
            &files.root.join("final"),
            None,
            None,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("must pass validation"));
    }

    /// Finalize imports a first extraction; later ones keep their IDs with assign-ids.
    #[test]
    fn finalize_refuses_an_identity_plan_that_retires_or_keeps_items() {
        let files = Files::new();
        let bundle = files.assembled();
        let reviewed = files.reviewed(&bundle, true);
        let plan = read(&bundle.join("identity-plan.json"), None).unwrap();
        let mut retiring = plan.clone();
        retiring["retire"] = json!({"SPEC-000001":"Withdrawn"});
        let mut retaining = plan;
        retaining["items"]["doc/x"] =
            json!({"action":"retain","id":"SPEC-000001","reason":"Same claim"});
        for (name, plan) in [("retire.json", retiring), ("retain.json", retaining)] {
            let error = finalize(
                &files.input,
                &reviewed,
                &bundle.join("catalog.json"),
                &files.write(name, &plan),
                &files.root.join("final"),
                None,
                None,
            )
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("initial import only"),
                "{name}"
            );
        }
    }

    #[test]
    fn a_review_plan_omitting_an_unknown_source_is_refused() {
        let files = Files::new();
        let bundle = files.assembled();
        let plan: spec::ReviewPlan =
            serde_json::from_value(json!({"omitted_sources":{"f".repeat(64):"Out of budget"}}))
                .unwrap();
        let out = files.root.join("reviewed.json");
        assert!(
            apply_reviews(
                &files.input,
                &bundle.join("model.json"),
                &bundle.join("catalog.json"),
                &files.reviews(&bundle, true),
                "reviewer",
                &out,
                Some(plan),
            )
            .is_err()
        );
        assert!(!out.exists());
    }

    #[test]
    fn render_keeps_a_design_that_differs_from_what_it_would_write() {
        let files = Files::new();
        let bundle = files.assembled();
        let design = files.root.join("design.md");
        let report = render(&files.input, &bundle.join("model.json"), &design, true).unwrap();
        assert_eq!(report, files.root.join("design.md.report.json"));
        let written = fs::read(&report).unwrap();
        // Rendering again writes the same files.
        render(&files.input, &bundle.join("model.json"), &design, true).unwrap();
        fs::write(&design, "edited by hand").unwrap();
        let error = render(&files.input, &bundle.join("model.json"), &design, true).unwrap_err();
        assert!(format!("{error:#}").contains("output already exists with different content"));
        assert_eq!(fs::read_to_string(&design).unwrap(), "edited by hand");
        assert_eq!(fs::read(&report).unwrap(), written);
    }
}
