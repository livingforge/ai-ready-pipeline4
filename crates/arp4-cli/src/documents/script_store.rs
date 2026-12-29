//! What `documents script` reads of a workbook and keeps of its runs.
//!
//! A script reads the cells of a workbook as every pending change leaves
//! them. Each run that wrote is kept in `.arp/work/scripts/` with the
//! document's files before and after it, so the run can be undone and done
//! again: undo brings back the files before the run when the document still
//! stands as the run left it, and redo brings back the files after it when
//! the document still stands as before the run.
use super::sheet_edit::rejection;
use super::*;
use sha2::{Digest, Sha256};

/// The runs kept for one document; the oldest is dropped past this.
const MOST_RUNS: usize = 20;

/// A run of a script to keep: its text and what it was given.
pub struct ScriptRun<'a> {
    pub source: &'a str,
    /// The file the script was read from, as the command named it.
    pub name: &'a str,
    pub reason: &'a str,
    /// The value edits and commands the run wrote.
    pub changes: usize,
}

impl Store {
    /// The workbook `dir` holds; a document of another format is refused.
    fn scripted(&self, dir: &Path) -> Result<Inspection> {
        let inspected = self.inspect(dir, false).map_err(fails_check)?;
        if !identity::is_excel(&inspected.extraction) {
            return Err(rejection(
                "unsupported_format",
                "a script reads and edits Excel workbooks only",
            ));
        }
        Ok(inspected)
    }

    /// The content fingerprint of the workbook `id`, or of its proposal, a
    /// script is to run on.
    pub fn content_for_script(&self, id: &str, proposal: bool) -> Result<String> {
        let dir = self.structure_dir(id, proposal)?;
        Ok(self.scripted(&dir)?.fingerprint)
    }

    /// The worksheets of the workbook `id`, or of its proposal, as every
    /// pending change leaves them, each with its cells. A formula has the
    /// result the original holds where no change reaches what it is
    /// calculated from; a cell whose result only Excel can tell is
    /// `uncalculated`. `date1904` tells from when the dates are counted.
    pub fn shown_sheets(&self, id: &str, proposal: bool) -> Result<Vec<Value>> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.scripted(&dir)?;
        let refused = |error| rejection("writeback_refused", format!("{error:#}"));
        let (mut now, original) = self.written_from(&dir, &inspected).map_err(refused)?;
        let unknown = now.keep_results(&original).map_err(refused)?;
        let mut sheets = now.sheet_values();
        for (sheet, unknown) in sheets.iter_mut().zip(unknown) {
            sheet["date1904"] = json!(now.date1904);
            for index in unknown {
                sheet["cells"][index]["uncalculated"] = json!(true);
            }
        }
        self.leave(&dir, inspected);
        Ok(sheets)
    }

    /// The refusal of the sheet `name`, which is none of the sheets `names`
    /// of [`Store::shown_sheets`].
    pub fn unknown_sheet(
        &self,
        id: &str,
        proposal: bool,
        name: &str,
        names: Vec<Value>,
    ) -> anyhow::Error {
        match self.operations(id, proposal) {
            Ok(recorded) => Rejection(missing_sheet(name, names, &recorded)).into(),
            Err(error) => error,
        }
    }

    /// The content fingerprint of the document as it stands.
    pub fn content_of(&self, id: &str, proposal: bool) -> Result<String> {
        Ok(self.edit_bases(id, proposal)?.0)
    }

    /// Where the runs of scripts on the document are kept.
    fn script_runs(&self, id: &str, proposal: bool) -> Result<PathBuf> {
        let area = if proposal {
            "work/scripts/proposal"
        } else {
            "work/scripts/adopted"
        };
        self.entry(area, id)
    }

    fn read_history(&self, runs: &Path) -> Result<Value> {
        let path = runs.join("history.json");
        if !path.is_file() {
            return Ok(json!({"schema_version":"1","runs":[],"undone":0}));
        }
        read(&path, Some("script-history"))
    }

    fn write_history(&self, changes: &mut Transaction, runs: &Path, history: &Value) -> Result<()> {
        validate("script-history", history)?;
        let path = runs.join("history.json");
        changes.write(&path, &serialized(&path, history)?)
    }

    /// The files of the adopted document `id`, or of its proposal, as they
    /// stand, for [`Store::keep_script_run`].
    pub fn document_files(&self, id: &str, proposal: bool) -> Result<BTreeMap<String, Vec<u8>>> {
        crate::data::files(&self.structure_dir(id, proposal)?)?
            .into_iter()
            .map(|(name, path)| Ok((name, fs::read(path)?)))
            .collect()
    }

    /// Keeps a run that changed the document from the files `before` to
    /// what it holds now, as one of the `changes` of that run. The runs undone
    /// before it can no longer be done again and are dropped. Returns the
    /// number of the run.
    pub fn keep_script_run(
        &self,
        changes: &mut Transaction,
        id: &str,
        proposal: bool,
        before: &BTreeMap<String, Vec<u8>>,
        before_content: &str,
        run: &ScriptRun<'_>,
    ) -> Result<u64> {
        let runs = self.script_runs(id, proposal)?;
        let mut history = self.read_history(&runs)?;
        let mut kept = array(&history["runs"])?.clone();
        let undone = usize::try_from(history["undone"].as_u64().unwrap_or(0))?.min(kept.len());
        let mut dropped = kept.split_off(kept.len() - undone);
        dropped.extend(kept.drain(..(kept.len() + 1).saturating_sub(MOST_RUNS)));
        let number = kept
            .last()
            .and_then(|last| last["number"].as_u64())
            .unwrap_or(0)
            + 1;
        let folder = runs.join(number.to_string());
        let mut gone: BTreeSet<PathBuf> = dropped
            .iter()
            .map(|run| runs.join(run["number"].as_u64().unwrap_or(0).to_string()))
            .collect();
        gone.insert(folder.clone());
        for gone in gone.iter().filter(|gone| gone.is_dir()) {
            changes.remove(gone, "drop a run no longer kept")?;
        }
        let ready = changes.folder()?;
        let save = |part: &str, files: &BTreeMap<String, Vec<u8>>| -> Result<()> {
            for (name, bytes) in files {
                let path = under(&ready.join(part), name)?;
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(path, bytes)?;
            }
            Ok(())
        };
        save("before", before)?;
        save("after", &self.document_files(id, proposal)?)?;
        fs::write(ready.join("script.py"), run.source)?;
        changes.moves(&[(ready.clone(), folder, "keep the run")])?;
        let sha = Sha256::digest(run.source.as_bytes());
        kept.push(json!({
            "number":number,
            "name":run.name,
            "reason":run.reason,
            "script_sha256":sha.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
            "changes":run.changes,
            "before":before_content,
            "after":self.content_of(id, proposal)?,
        }));
        history["runs"] = Value::Array(kept);
        history["undone"] = json!(0);
        self.write_history(changes, &runs, &history)?;
        Ok(number)
    }

    /// The runs kept for the document, the newest last, each told whether
    /// it is undone, with the script it ran.
    pub fn script_history(&self, id: &str, proposal: bool) -> Result<Value> {
        self.structure_dir(id, proposal)?;
        let runs = self.script_runs(id, proposal)?;
        let history = self.read_history(&runs)?;
        let kept = array(&history["runs"])?;
        let undone = usize::try_from(history["undone"].as_u64().unwrap_or(0))?.min(kept.len());
        let done = kept.len() - undone;
        let shown: Vec<Value> = kept
            .iter()
            .enumerate()
            .map(|(index, run)| {
                let script = runs
                    .join(run["number"].as_u64().unwrap_or(0).to_string())
                    .join("script.py");
                json!({
                    "number":run["number"],
                    "name":run["name"],
                    "reason":run["reason"],
                    "changes":run["changes"],
                    "state":if index < done {"done"} else {"undone"},
                    "script":script.strip_prefix(&self.root).unwrap_or(&script).to_string_lossy().replace('\\', "/"),
                })
            })
            .collect();
        // As step_script asks: the document stands as the run left it, or as
        // it stood before it.
        let current = if kept.is_empty() {
            String::new()
        } else {
            self.content_of(id, proposal)?
        };
        let stands =
            |run: Option<&Value>, side: &str| run.is_some_and(|run| run[side] == current.as_str());
        Ok(json!({
            "runs":shown,
            "can_undo":stands(done.checked_sub(1).and_then(|last| kept.get(last)), "after"),
            "can_redo":stands(kept.get(done), "before"),
        }))
    }

    /// Undoes the last run not undone (`redo` false), or does again the run
    /// undone last (`redo` true). The document must stand as that run left
    /// it, or as it stood before it: an edit, an export applied or an import
    /// after the run is not taken back with it.
    pub fn step_script(&self, id: &str, proposal: bool, redo: bool) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let runs = self.script_runs(id, proposal)?;
        let mut history = self.read_history(&runs)?;
        let kept = array(&history["runs"])?.clone();
        let undone = usize::try_from(history["undone"].as_u64().unwrap_or(0))?.min(kept.len());
        let done = kept.len() - undone;
        let (word, run) = if redo {
            ("redo", kept.get(done))
        } else {
            ("undo", done.checked_sub(1).and_then(|last| kept.get(last)))
        };
        let Some(run) = run else {
            return Err(if redo {
                rejection(
                    "nothing_to_redo",
                    "no run of a script on this document is undone; documents script history lists the runs",
                )
            } else {
                rejection(
                    "nothing_to_undo",
                    "no run of a script on this document is left to undo; documents script history lists the runs",
                )
            });
        };
        let (from, to, part) = if redo {
            ("before", "after", "after")
        } else {
            ("after", "before", "before")
        };
        let current = self.content_of(id, proposal)?;
        if run[from] != current.as_str() {
            return Err(Rejection(json!({"code":"document_changed","message":format!(
                "the document changed after run {} of the script, so {word} would discard that change; take the operations recorded later back first (documents operations remove); after an edit of values, an export applied or a new import, edit the values again instead",
                run["number"]
            ),"run":run["number"]})).into());
        }
        let folder = runs
            .join(run["number"].as_u64().unwrap_or(0).to_string())
            .join(part);
        let missing = |message: String| rejection("script_run_missing", message);
        history["undone"] = json!(if redo { undone - 1 } else { undone + 1 });
        Transaction::run(&self.arp, |changes| {
            let files = crate::data::files(&folder)?;
            if files.is_empty() {
                return Err(missing(format!(
                    "the files kept for run {} are gone",
                    run["number"]
                )));
            }
            let ready = changes.folder()?;
            for (name, path) in files {
                let to = under(&ready, &name)?;
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(path, to)?;
            }
            let previous = changes.place();
            changes.moves(&[
                (dir.clone(), previous, "set the document aside"),
                (ready, dir.clone(), "put the document of the run in place"),
            ])?;
            let restored = self.content_of(id, proposal);
            if restored.as_ref().ok().map(String::as_str) != run[to].as_str() {
                return Err(missing(format!(
                    "the files kept for run {} do not give the document that run recorded",
                    run["number"]
                )));
            }
            self.write_history(changes, &runs, &history)
        })?;
        Ok(json!({
            "state":if redo {"redone"} else {"undone"},
            "run":run["number"],
            "name":run["name"],
            "reason":run["reason"],
            "content":run[to],
        }))
    }
}

/// The pages listed in an import's reply at most.
const MOST_PAGE_NAMES: usize = 50;

impl Store {
    /// The names of the first pages of the document `id`, or of its
    /// proposal when it is not adopted: the sheets, slides or pages a read
    /// or an edit names with --sheet.
    pub fn page_names(&self, id: &str, proposal: bool) -> Result<Vec<Value>> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false)?;
        Ok(inspected
            .extraction
            .sheets
            .iter()
            .take(MOST_PAGE_NAMES)
            .map(|sheet| sheet["name"].clone())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn set(project: &Project, before: i64, after: i64) {
        project
            .values(json!([{"sheet":"S","cell":"B2","before":before,"after":after}]))
            .unwrap();
    }

    fn keep(
        project: &Project,
        files: &BTreeMap<String, Vec<u8>>,
        content: &str,
        run: &ScriptRun<'_>,
    ) -> u64 {
        let store = &project.store;
        let keep = |changes: &mut Transaction| {
            store.keep_script_run(changes, BOOK, false, files, content, run)
        };
        Transaction::run(&store.arp, keep).unwrap()
    }

    /// Changes B2 of the order table from `before` to `after` as a run of a
    /// script, and keeps the run.
    fn run(project: &Project, before: i64, after: i64) -> u64 {
        let (files, content) = (project.files(), project.content());
        set(project, before, after);
        let run = ScriptRun {
            source: &format!("# {after}"),
            name: "edit.py",
            reason: "test",
            changes: 1,
        };
        keep(project, &files, &content, &run)
    }

    fn value(project: &Project) -> String {
        project.shown("S")[4].clone()
    }

    #[test]
    fn runs_are_undone_and_done_again_in_turn() {
        let project = Project::orders();
        let store = &project.store;
        let undo = || store.step_script(BOOK, false, false);
        let redo = || store.step_script(BOOK, false, true);
        let history = || store.script_history(BOOK, false).unwrap();
        assert_eq!(
            history(),
            json!({"runs":[],"can_undo":false,"can_redo":false})
        );
        assert_eq!(code(undo()), "nothing_to_undo");
        let original = project.files();
        assert_eq!(run(&project, 2, 20), 1);
        assert_eq!(run(&project, 20, 200), 2);
        assert_eq!(code(redo()), "nothing_to_redo");

        let undone = undo().unwrap();
        assert_eq!(undone["state"], "undone");
        assert_eq!(undone["run"], 2);
        assert_eq!(undone["content"], project.content());
        assert_eq!(value(&project), "B2=20");
        undo().unwrap();
        assert!(project.files() == original);
        assert_eq!(history()["can_undo"], false);
        assert_eq!(history()["can_redo"], true);

        redo().unwrap();
        assert_eq!(value(&project), "B2=20");
        let history = history();
        assert_eq!(history["runs"][0]["state"], "done");
        assert_eq!(history["runs"][1]["state"], "undone");
        let script = history["runs"][0]["script"].as_str().unwrap();
        assert_eq!(fs::read_to_string(store.root.join(script)).unwrap(), "# 20");
    }

    #[test]
    fn a_new_run_drops_those_undone_before_it() {
        let project = Project::orders();
        run(&project, 2, 20);
        run(&project, 20, 200);
        project.store.step_script(BOOK, false, false).unwrap();
        assert_eq!(run(&project, 20, 21), 2);
        let history = project.store.script_history(BOOK, false).unwrap();
        assert_eq!(history["runs"].as_array().unwrap().len(), 2);
        assert_eq!(history["can_redo"], false);
        project.store.step_script(BOOK, false, false).unwrap();
        project.store.step_script(BOOK, false, true).unwrap();
        assert_eq!(value(&project), "B2=21", "the files are the new run's");
    }

    #[test]
    fn an_edit_after_a_run_is_not_undone_with_it() {
        let project = Project::orders();
        run(&project, 2, 20);
        set(&project, 20, 5);
        let before = project.files();
        let refusal = refused(project.store.step_script(BOOK, false, false));
        assert_eq!(refusal["code"], "document_changed");
        assert_eq!(refusal["run"], 1);
        assert!(project.files() == before);
        // The history says so before it is tried.
        let history = project.store.script_history(BOOK, false).unwrap();
        assert_eq!(history["can_undo"], false);
        // An operation taken back leaves the document as the run did.
        let project = Project::orders();
        run(&project, 2, 20);
        let after = Position::After("2".into());
        project.insert_rows("later", after, 1).unwrap();
        let stands = |key: &str| project.store.script_history(BOOK, false).unwrap()[key].clone();
        assert_eq!(stands("can_undo"), false);
        project
            .store
            .remove_operation(BOOK, false, "later", None, false)
            .unwrap();
        assert_eq!(stands("can_undo"), true);
        project.store.step_script(BOOK, false, false).unwrap();
        assert_eq!(stands("can_redo"), true);
        set(&project, 2, 3);
        let history = project.store.script_history(BOOK, false).unwrap();
        assert_eq!(history["can_redo"], false);
        assert_eq!(
            code(project.store.step_script(BOOK, false, true)),
            "document_changed"
        );
    }

    /// Files kept for a run that no longer give the content it recorded
    /// leave the document as it is.
    #[test]
    fn a_run_whose_files_are_changed_or_gone_is_refused() {
        let project = Project::orders();
        run(&project, 2, 20);
        let runs = project.store.script_runs(BOOK, false).unwrap();
        let kept = runs.join("1/before");
        let before = project.files();
        for (name, bytes) in &before {
            fs::write(kept.join(name), bytes).unwrap();
        }
        let undo = || code(project.store.step_script(BOOK, false, false));
        assert_eq!(undo(), "script_run_missing");
        assert!(project.files() == before);
        fs::remove_dir_all(&kept).unwrap();
        fs::create_dir(&kept).unwrap();
        assert_eq!(undo(), "script_run_missing");
        assert!(project.files() == before);
        let history = project.store.script_history(BOOK, false).unwrap();
        assert_eq!(history["can_undo"], true);
    }

    #[test]
    fn the_oldest_run_is_dropped_past_the_most_kept() {
        let project = Project::orders();
        let store = &project.store;
        let (files, content) = (project.files(), project.content());
        let run = ScriptRun {
            source: "pass",
            name: "n.py",
            reason: "test",
            changes: 1,
        };
        for number in 1..=MOST_RUNS as u64 + 1 {
            assert_eq!(keep(&project, &files, &content, &run), number);
        }
        let history = store.script_history(BOOK, false).unwrap();
        let runs = history["runs"].as_array().unwrap();
        assert_eq!(runs.len(), MOST_RUNS);
        assert_eq!(runs[0]["number"], 2);
        let folder = store.script_runs(BOOK, false).unwrap();
        assert!(!folder.join("1").exists() && folder.join("2").exists());
    }

    #[test]
    fn scripts_read_workbooks_only() {
        let project = Project::empty();
        project.adopt("note.html", "<p>本文</p>".as_bytes());
        let error = project
            .store
            .content_for_script("note.html", false)
            .unwrap_err();
        assert_eq!(
            crate::data::rejection(&error).unwrap()["code"],
            "unsupported_format"
        );
        assert_eq!(
            project.store.page_names("note.html", false).unwrap().len(),
            1
        );
    }
}
