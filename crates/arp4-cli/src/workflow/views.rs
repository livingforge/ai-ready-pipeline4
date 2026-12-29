use super::*;

/// A source as the packet of its document names it, with the sheet and the
/// cell it is in when it is of a workbook.
#[derive(Clone)]
struct SourceName {
    document: String,
    alias: String,
    cell: Option<(String, String)>,
}

impl Workflow {
    /// Agent-facing task row: the short reference, progress fields and structured
    /// diagnostics. Artifact digests and the escaped error text stay in state.json.
    pub(super) fn task_view(&self, task: &Task, refs: &TaskRefs<'_>) -> Value {
        let mut view = json!({"task_ref":refs.short(&task.id),"stage":task.stage,"state":task.state,
            "document":task.document,"partition":task.partition,"failure_class":task.failure_class,
            "retry_reason":task.retry_reason,"diagnostics":task.diagnostics});
        view.as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
        view
    }
    pub(super) fn status(&self) -> Result<Value> {
        let refs = TaskRefs::new(&self.state.tasks);
        let tasks: Vec<_> = self
            .state
            .tasks
            .iter()
            .map(|task| self.task_view(task, &refs))
            .collect();
        let rounds_remaining = self.state.max_rounds.saturating_sub(self.state.round);
        let escalation = if self.state.escalation["reason"].is_null() {
            Value::Null
        } else {
            json!({"reason":self.state.escalation["reason"]})
        };
        let quality = self.quality_view()?;
        let mut status = json!({"status":self.state.status,"round":self.state.round,"repair_rounds":self.state.repair_rounds,"max_rounds":self.state.max_rounds,"rounds_remaining":rounds_remaining,"review_granularity":self.state.review_granularity,"tasks":tasks,"blocked":self.state.blocked,
            "next_actions":self.next_actions(),"quality":quality,"provenance":self.provenance_summary(),"run_id":self.run_id(),"notices":self.notices(),"exports":self.state.exports,"escalation":escalation,"drafts":self.state.drafts.as_object().map(|d| d.keys().map(|name| format!("{}/draft/{name}", self.working_dir())).collect::<Vec<_>>()),"runs":self.state.runs.len(),
            "concerns":self.concerns(None, quality["diagnostics"].as_array().map(Vec::as_slice).unwrap_or_default())?,
            "references":{"count":self.state.references.as_object().map_or(0, |r|r.len()),"details_command":"read --task <task_ref> --pointer references"}});
        for key in ["quality", "concerns"] {
            self.name_sources(&mut status[key])?;
        }
        // Absent means empty here; tasks and next_actions stay visible even when empty.
        status["review_plan"] = json!(self.state.review_plan);
        status.as_object_mut().unwrap().retain(|key, value| {
            ["status", "tasks", "next_actions"].contains(&key.as_str())
                || !(value.is_null()
                    || value.as_array().is_some_and(Vec::is_empty)
                    || value.as_object().is_some_and(Map::is_empty))
        });
        Ok(status)
    }
    /// [`Workflow::status`], or with `summary` [`Workflow::status_summary`],
    /// kept in the run for the commands paging through it: a page lists some
    /// of the tasks, but its concerns, quality and provenance are made from
    /// the whole state. Kept while the program, the run and the state, by the
    /// digest `state` of its encoding, are the same.
    pub(super) fn kept_status(&self, summary: bool, state: &str) -> Result<Value> {
        let path = self.store.managed(if summary {
            "status-cache/summary.json"
        } else {
            "status-cache/full.json"
        })?;
        let key = hash(&encode(&json!({"program":crate::data::program()?,
            "run":self.store.root,"state":state})));
        if let Some(mut saved) = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(|saved| saved["key"] == key)
        {
            return Ok(saved["status"].take());
        }
        let status = if summary {
            self.status_summary()?
        } else {
            self.status()?
        };
        // A run that cannot keep it makes the next page again.
        let _ = serde_json::to_vec(&json!({"key":key,"status":status}))
            .map_err(anyhow::Error::from)
            .and_then(|bytes| crate::data::replace_cache(&path, &bytes));
        Ok(status)
    }
    /// Progress and decisions remain visible; detailed diagnostics are read by
    /// the assigned agent, accounting and review configuration only on demand.
    pub(super) fn status_summary(&self) -> Result<Value> {
        let mut status = self.status()?;
        let fields = status.as_object_mut().unwrap();
        for key in ["quality", "provenance", "review_plan", "references", "runs"] {
            fields.remove(key);
        }
        for task in fields.get_mut("tasks").unwrap().as_array_mut().unwrap() {
            let task = task.as_object_mut().unwrap();
            let has_diagnostics = task.remove("diagnostics").is_some();
            if has_diagnostics {
                task.insert("has_diagnostics".into(), json!(true));
            }
        }
        fields.insert("details_command".into(), json!("status"));
        Ok(status)
    }
    /// Names each source that a diagnostic in `value` gives by its stored ID
    /// as the packet of its document does (`s<n>`), with its sheet and cell:
    /// the ID is in nothing an agent reads, and a location counts the sheets
    /// in the order of the workbook, not of the packet's tables.
    pub(super) fn name_sources(&self, value: &mut Value) -> Result<()> {
        fn walk(
            value: &mut Value,
            names: &mut dyn FnMut(&str) -> Result<Option<SourceName>>,
        ) -> Result<()> {
            match value {
                Value::Object(fields) => {
                    if let Some(id) = fields.get("source").and_then(Value::as_str)
                        && let Some(name) = names(id)?
                    {
                        fields.insert("source".into(), json!(name.alias));
                        if let Some((sheet, cell)) = name.cell {
                            fields.entry("sheet").or_insert(json!(sheet));
                            fields.entry("cell").or_insert(json!(cell));
                        }
                    }
                    // Aliases of several documents tell which each is of.
                    let several = fields
                        .get("documents")
                        .and_then(Value::as_array)
                        .is_some_and(|documents| documents.len() > 1);
                    for id in fields
                        .get_mut("sources")
                        .and_then(Value::as_array_mut)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(name) = id.as_str().map(&mut *names).transpose()?.flatten() {
                            *id = json!(if several {
                                format!("{}/{}", name.document, name.alias)
                            } else {
                                name.alias
                            });
                        }
                    }
                    for value in fields.values_mut() {
                        walk(value, names)?;
                    }
                }
                Value::Array(values) => {
                    for value in values {
                        walk(value, names)?;
                    }
                }
                _ => {}
            }
            Ok(())
        }
        // Read when the first ID is met.
        let mut known: Option<foldhash::HashMap<String, SourceName>> = None;
        walk(value, &mut |id| {
            if id.len() != 64 {
                return Ok(None);
            }
            if known.is_none() {
                let indexed = self.indexed_input()?;
                let input = indexed.get();
                let documents: BTreeSet<&str> = input
                    .input
                    .sources
                    .iter()
                    .map(|source| source.document.as_str())
                    .collect();
                let mut names = foldhash::HashMap::default();
                for document in documents {
                    for (row, source) in input.rows(document)?.into_iter().enumerate() {
                        let cell = source
                            .context
                            .as_ref()
                            .map(|context| (context.sheet.clone(), context.cell.clone()));
                        names.insert(
                            source.id.clone(),
                            SourceName {
                                document: document.to_owned(),
                                alias: format!("s{}", row + 1),
                                cell,
                            },
                        );
                    }
                }
                known = Some(names);
            }
            Ok(known.as_ref().unwrap().get(id).cloned())
        })
    }
    /// The run identifier is the working directory name under .arp/work/workflow.
    pub(super) fn run_id(&self) -> String {
        self.store
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
    /// Repository-relative working directory; --root plus --run-id reproduce it.
    pub(super) fn working_dir(&self) -> String {
        format!(".arp/work/workflow/{}", self.run_id())
    }
    pub(super) fn notices(&self) -> Value {
        crate::data::specific_warnings(
            self.state
                .notices
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::transitions::tests::{Run, extraction, input};

    #[test]
    fn status_keeps_its_progress_fields_and_leaves_out_empty_ones() {
        let run = Run::new(input(&["doc"], &["A"]), |_| {});
        let status = run.flow.status().unwrap();
        assert_eq!(status["status"], "new");
        assert_eq!(status["tasks"], json!([]));
        assert_eq!(status["next_actions"], json!([]));
        assert_eq!(status["round"], 0);
        assert_eq!(status["rounds_remaining"], 8);
        assert_eq!(status["run_id"], "current");
        for key in [
            "blocked",
            "exports",
            "drafts",
            "escalation",
            "review_plan",
            "notices",
            "concerns",
            "repair_rounds",
        ] {
            assert!(status.get(key).is_none(), "{key}: {status}");
        }
    }

    #[test]
    fn rounds_remaining_never_go_below_zero_and_escalation_shows_its_reason() {
        let mut run = Run::new(input(&["doc"], &["A"]), |state| {
            state.max_rounds = 2;
            state.round = 3;
        });
        run.flow.state.escalation = json!({"reason":"round_limit","replies":{},"findings":[]});
        let status = run.flow.status().unwrap();
        assert_eq!(status["rounds_remaining"], 0);
        assert_eq!(status["escalation"], json!({"reason":"round_limit"}));
    }

    #[test]
    fn a_task_row_gives_the_short_reference_and_no_empty_field() {
        let mut run = Run::started();
        let task = run.tasks()[0].clone();
        let status = run.flow.status().unwrap();
        let row = &status["tasks"][0];
        assert_eq!(
            row,
            &json!({"task_ref":&task.id[..8],"stage":"extract","state":"pending","document":"doc"})
        );
        let mut reply = extraction("doc", false);
        reply["items"][0]["evidence"] = json!(["s9"]);
        run.save(&task, &reply).unwrap_err();
        let status = run.flow.status().unwrap();
        assert_eq!(
            status["tasks"][0]["diagnostics"]["code"],
            "reply_validation_failed"
        );
        // The summary says only that the task has diagnostics.
        let summary = run.flow.status_summary().unwrap();
        let row = &summary["tasks"][0];
        assert!(row.get("diagnostics").is_none());
        assert_eq!(row["has_diagnostics"], true);
        assert_eq!(summary["details_command"], "status");
        for key in ["quality", "provenance", "review_plan", "references", "runs"] {
            assert!(summary.get(key).is_none(), "{key}");
        }
        assert_eq!(summary["next_actions"], status["next_actions"]);
    }

    #[test]
    fn a_kept_status_is_given_again_while_its_key_is_the_same() {
        let mut run = Run::new(input(&["doc"], &["A"]), |_| {});
        let first = run.flow.kept_status(false, "one").unwrap();
        assert_eq!(first["round"], 0);
        run.flow.state.round = 1;
        assert_eq!(run.flow.kept_status(false, "one").unwrap(), first);
        assert_eq!(run.flow.kept_status(false, "two").unwrap()["round"], 1);
        // The summary is kept apart from the full status.
        let summary = run.flow.kept_status(true, "two").unwrap();
        assert_eq!(summary["details_command"], "status");
        assert!(
            run.flow
                .store
                .root
                .join("status-cache/summary.json")
                .is_file()
        );
    }

    #[test]
    fn the_working_directory_is_named_by_the_run() {
        let run = Run::new(input(&["doc"], &["A"]), |_| {});
        assert_eq!(run.flow.run_id(), "current");
        assert_eq!(run.flow.working_dir(), ".arp/work/workflow/current");
    }
}
