use super::*;

impl Workflow {
    pub(super) fn collect(&self, path: &Path) -> Result<Value> {
        let mut result = Map::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            ensure!(
                !crate::data::is_link(&fs::symlink_metadata(entry.path())?),
                "linked artifact path"
            );
            if entry.file_type()?.is_file() {
                result.insert(
                    entry
                        .file_name()
                        .to_str()
                        .context("invalid filename")?
                        .to_owned(),
                    json!(self.store.put(&fs::read(entry.path())?)?),
                );
            }
        }
        Ok(Value::Object(result))
    }
    pub(super) fn export(&self) -> Result<Value> {
        ensure!(
            self.state.status == WorkflowStatus::Complete,
            "formal export requires complete reviewed generation; a needs_decision run keeps its draft under draft/"
        );
        let out = self.store.managed("latest")?;
        for (name, digest) in obj(&self.state.exports)? {
            ensure!(
                Path::new(name).file_name().and_then(|v| v.to_str()) == Some(name),
                "invalid export name"
            );
            let path = self.store.managed(&format!("latest/{name}"))?;
            if path.exists() {
                ensure!(
                    hash(&fs::read(path)?) == s(digest)?,
                    "modified export: {name}"
                );
            }
        }
        for (name, digest) in obj(&self.state.exports)? {
            self.store
                .materialize(s(digest)?, &self.store.managed(&format!("latest/{name}"))?)?;
        }
        store::atomic(
            &self.store.managed("latest/manifest.json")?,
            &encode(&self.state.exports),
        )?;
        Ok(json!({"export":out}))
    }
    pub(super) fn compact(&self) -> Result<Value> {
        let mut live = BTreeSet::new();
        for digest in [&self.state.input, &self.state.regions] {
            live.insert(digest.clone());
        }
        for digest in [&self.state.unresolved, &self.state.quality["diagnostics"]] {
            if let Some(digest) = digest.as_str() {
                live.insert(digest.to_owned());
            }
        }
        for values in [
            &self.state.replies,
            &self.state.exports,
            &self.state.packets,
            &self.state.bundle,
            &self.state.references,
        ] {
            if values.is_null() {
                continue;
            }
            for digest in obj(values)?.values() {
                live.insert(s(digest)?.to_owned());
            }
        }
        for digest in self
            .state
            .drafts
            .as_object()
            .into_iter()
            .flat_map(|d| d.values())
        {
            live.insert(s(digest)?.to_owned());
        }
        for task in &self.state.tasks {
            live.insert(task.task.clone());
            for digest in [
                &task.context,
                &task.scope,
                &task.packet,
                &task.base,
                &task.reply,
            ]
            .into_iter()
            .flatten()
            {
                live.insert(digest.clone());
            }
        }
        if let Some(plans) = self.state.incremental.as_object() {
            for plan in plans.values() {
                live.insert(s(&plan["base"])?.to_owned());
            }
        }
        self.store.compact(&live)
    }
    /// Keeps `replies/<document>.json` the current extraction of each document:
    /// repairs, links and merged parts change it after it was submitted, and
    /// a correction starts from it. `update --reply` and `init --reply` of
    /// another run take it as it is.
    pub(super) fn write_replies(&self) -> Result<()> {
        let written = self.store.managed("status-cache/replies.json")?;
        let before: BTreeMap<String, String> = fs::read(&written)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut now = BTreeMap::new();
        let mut changed = false;
        for (document, digest) in obj(&self.state.replies)? {
            let digest = s(digest)?;
            let path = self.store.managed(&format!("replies/{document}.json"))?;
            now.insert(document.clone(), digest.to_owned());
            if before.get(document).is_some_and(|known| known == digest) && path.is_file() {
                continue;
            }
            crate::data::replace_cache(
                &path,
                &serde_json::to_vec_pretty(&self.store.json(digest)?)?,
            )?;
            changed = true;
        }
        for document in before
            .keys()
            .filter(|document| !now.contains_key(*document))
        {
            let path = self.store.managed(&format!("replies/{document}.json"))?;
            if path.is_file() {
                fs::remove_file(&path)?;
            }
            crate::data::remove_empty_directories(path.parent().unwrap(), &self.store.root);
            changed = true;
        }
        if changed {
            crate::data::replace_cache(&written, &serde_json::to_vec(&now)?)?;
        }
        Ok(())
    }
    /// Terminal state for open issues: publish a draft for a human decision
    /// instead of halting. Formal export stays limited to complete runs.
    pub(super) fn needs_decision(
        &mut self,
        root: &Path,
        input: &Path,
        model: &Path,
    ) -> Result<Value> {
        let design = root.join("design.draft.md");
        crate::semantic_operations::render(input, model, &design, true)?;
        let report = read(&root.join("design.draft.md.report.json"))?;
        self.state.status = WorkflowStatus::NeedsDecision;
        // What the review of the model lacks is told by `reviewed`, and what
        // it found is among the run's own findings.
        let (review, issues): (Vec<Value>, Vec<Value>) = report["validation"]["issues"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned()
            .partition(|issue| issue["repair"]["action"] == "review");
        let reviewed = report["validation"]["coverage"]["global_reviewed"] == true
            && review
                .iter()
                .all(|issue| issue["code"] != "missing_semantic_audit");
        let mut concerns = json!(self.concerns(None, &issues)?);
        self.name_sources(&mut concerns)?;
        let open = json!({"reason":self.state.escalation["reason"],"reviewed":reviewed,
            "concerns":concerns,
            "references":self.reference_paths(),
            "next_action":"Decide each open issue. To correct an extraction, copy replies/<document>.json in the workflow root (the current extraction, with the repairs and links made in this run), correct the copy, and use update --reply <copy> on the same root; or keep the draft. Formal export requires a complete run."});
        let mut drafts = Map::new();
        drafts.insert(
            "design.draft.md".into(),
            json!(self.store.put(&fs::read(&design)?)?),
        );
        drafts.insert(
            "design.draft.report.json".into(),
            json!(self.store.put_json(&report)?),
        );
        drafts.insert(
            "open-issues.json".into(),
            json!(self.store.put_json(&open)?),
        );
        for (name, digest) in &drafts {
            self.store
                .materialize(s(digest)?, &self.store.managed(&format!("draft/{name}"))?)?;
        }
        self.state.drafts = Value::Object(drafts);
        self.state.status = WorkflowStatus::NeedsDecision;
        self.state.blocked = json!([]);
        self.state.tasks.clear();
        self.save()?;
        self.status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workflow(root: &Path) -> Workflow {
        Workflow {
            store: Store::open(&root.join("run")).unwrap(),
            state: WorkflowState::test_state(),
            validation_cache: Default::default(),
        }
    }

    #[test]
    fn collect_stores_the_files_of_a_folder_but_not_its_subfolders() {
        let temp = tempfile::tempdir().unwrap();
        let flow = workflow(temp.path());
        let folder = temp.path().join("bundle");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("model.json"), b"{}\n").unwrap();
        fs::write(folder.join("design.md"), "# 設計").unwrap();
        fs::write(folder.join("nested/left.txt"), b"left out").unwrap();
        let collected = flow.collect(&folder).unwrap();
        assert_eq!(
            obj(&collected).unwrap().keys().collect::<Vec<_>>(),
            ["design.md", "model.json"]
        );
        let digest = s(&collected["design.md"]).unwrap();
        assert_eq!(digest, hash("# 設計".as_bytes()));
        assert_eq!(flow.store.get(digest).unwrap(), "# 設計".as_bytes());
    }

    /// A run that needs a decision keeps its draft under draft/ instead.
    #[test]
    fn export_is_refused_until_the_run_is_complete() {
        let temp = tempfile::tempdir().unwrap();
        let mut flow = workflow(temp.path());
        for status in [
            WorkflowStatus::New,
            WorkflowStatus::NeedsDecision,
            WorkflowStatus::Blocked,
        ] {
            flow.state.status = status;
            assert!(
                format!("{:#}", flow.export().unwrap_err())
                    .contains("formal export requires complete")
            );
        }
        assert!(!flow.store.managed("latest").unwrap().exists());
    }

    fn completed(temp: &Path) -> Workflow {
        let mut flow = workflow(temp);
        flow.state.status = WorkflowStatus::Complete;
        flow.state.exports = json!({
            "design.md":flow.store.put(b"# Design\n").unwrap(),
            "model.json":flow.store.put(b"{}\n").unwrap()});
        flow
    }

    #[test]
    fn export_writes_each_file_with_a_manifest_and_may_repeat() {
        let temp = tempfile::tempdir().unwrap();
        let flow = completed(temp.path());
        let latest = flow.store.managed("latest").unwrap();
        assert_eq!(flow.export().unwrap(), json!({"export":latest}));
        assert_eq!(fs::read(latest.join("design.md")).unwrap(), b"# Design\n");
        assert_eq!(fs::read(latest.join("model.json")).unwrap(), b"{}\n");
        assert_eq!(
            read(&latest.join("manifest.json")).unwrap(),
            flow.state.exports
        );
        flow.export().unwrap();
        assert_eq!(fs::read(latest.join("design.md")).unwrap(), b"# Design\n");
    }

    /// An edited export is someone's work: export stops before writing any file.
    #[test]
    fn export_refuses_to_overwrite_an_edited_export() {
        let temp = tempfile::tempdir().unwrap();
        let flow = completed(temp.path());
        flow.export().unwrap();
        let latest = flow.store.managed("latest").unwrap();
        fs::write(latest.join("model.json"), b"{\"edited\":true}\n").unwrap();
        fs::remove_file(latest.join("design.md")).unwrap();
        let error = flow.export().unwrap_err();
        assert!(format!("{error:#}").contains("modified export: model.json"));
        assert!(!latest.join("design.md").exists());
        assert_eq!(
            fs::read(latest.join("model.json")).unwrap(),
            b"{\"edited\":true}\n"
        );
    }

    #[test]
    fn an_export_name_naming_a_folder_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["../escape.md", "nested/design.md"] {
            let mut flow = completed(temp.path());
            flow.state.exports = json!({ name: flow.store.put(b"x").unwrap() });
            let error = flow.export().unwrap_err();
            assert!(
                format!("{error:#}").contains("invalid export name"),
                "{name}"
            );
            drop(flow);
        }
        assert!(!temp.path().join("run/escape.md").exists());
    }

    /// A run that cannot complete publishes a draft for a human decision; the
    /// formal export stays unavailable.
    #[test]
    fn a_decision_publishes_a_draft_with_its_open_issues_and_clears_the_tasks() {
        let temp = tempfile::tempdir().unwrap();
        let mut flow = workflow(temp.path());
        let location = "/sheets/0/cells/0/value";
        let input = json!({"schema_version":1,"structure_requirements":{"doc":[]},
            "revisions":{"doc":"a".repeat(64)},"warnings":[],
            "sources":[{"id":hash(&crate::data::encoded(&json!(["doc", location]))),"document":"doc",
                "location":location,"text":"enabled",
                "context":{"sheet":"表","cell":"A1","row":1,"column":1,"number_format":"General"}}]});
        let typed: crate::specifications::Input = serde_json::from_value(input.clone()).unwrap();
        let reply = json!({"packet":crate::semantic::packet(&typed, "doc").unwrap()["packet"],
            "document":"doc","modules":{"app":"Application"},"exclusions":[],"open_issues":[],
            "items":[{"key":"x","name":"x","section":"process","subject":"画面","property":"状態",
                "condition":{"basis":"unspecified"},"value":{"kind":"text","text":"enabled"},
                "statement":"enabled","evidence":["s1"],
                "classification":{"category":"specification","module":"app","requirements":[],"related":[]}}]});
        let (model, _, _) = crate::semantic::assemble(
            &typed,
            vec![serde_json::from_value(reply).unwrap()],
            "author",
        )
        .unwrap();
        let work = temp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let (input_path, model_path) = (work.join("input.json"), work.join("model.json"));
        fs::write(&input_path, encode(&input)).unwrap();
        fs::write(&model_path, encode(&serde_json::to_value(&model).unwrap())).unwrap();
        flow.state.tasks = serde_json::from_value(
            json!([{"id":"t","stage":"review","state":"pending","task":"unused"}]),
        )
        .unwrap();
        flow.state.escalation = json!({"reason":"stalled_diagnostics"});
        let status = flow
            .needs_decision(&work, &input_path, &model_path)
            .unwrap();
        assert_eq!(status["status"], "needs_decision");
        assert!(flow.state.tasks.is_empty());
        assert_eq!(flow.state.status, WorkflowStatus::NeedsDecision);
        assert_eq!(
            obj(&flow.state.drafts).unwrap().keys().collect::<Vec<_>>(),
            [
                "design.draft.md",
                "design.draft.report.json",
                "open-issues.json"
            ]
        );
        let draft = flow.store.managed("draft").unwrap();
        assert_eq!(
            fs::read(draft.join("design.draft.md")).unwrap(),
            fs::read(work.join("design.draft.md")).unwrap()
        );
        let open = read(&draft.join("open-issues.json")).unwrap();
        assert_eq!(open["reason"], "stalled_diagnostics");
        assert_eq!(open["reviewed"], false);
        assert!(
            s(&open["next_action"])
                .unwrap()
                .contains("Formal export requires a complete run")
        );
        assert!(flow.export().is_err());
    }

    /// Compaction archives what no state refers to; what it refers to stays
    /// as files, and archived objects can still be read.
    #[test]
    fn compact_archives_only_the_objects_no_state_refers_to() {
        let temp = tempfile::tempdir().unwrap();
        let mut flow = workflow(temp.path());
        let put = |text: &str| flow.store.put(text.as_bytes()).unwrap();
        let (input, regions, reply, packet, task, plan, dead) = (
            put("input"),
            put("regions"),
            put("reply"),
            put("packet"),
            put("task"),
            put("{\"base\":1}"),
            put("dead"),
        );
        flow.state.input = input.clone();
        flow.state.regions = regions.clone();
        flow.state.replies = json!({"doc":reply});
        flow.state.incremental = json!({"doc":{"base":plan}});
        flow.state.tasks =
            serde_json::from_value(json!([{"id":"t","stage":"extract","state":"pending",
            "task":task,"packet":packet}]))
            .unwrap();
        assert_eq!(flow.compact().unwrap()["archived_objects"], 1);
        let object = |digest: &str| {
            flow.store
                .managed(&format!("objects/{digest}.json"))
                .unwrap()
        };
        assert!(!object(&dead).exists());
        for live in [&input, &regions, &reply, &packet, &task, &plan] {
            assert!(object(live).exists(), "{live}");
        }
        assert_eq!(flow.store.get(&dead).unwrap(), b"dead");
        assert_eq!(flow.compact().unwrap()["archived_objects"], 0);
    }
}
