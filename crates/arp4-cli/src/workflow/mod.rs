//! Persistent, provider-independent initial specification generation.
mod command;
mod confirmation;
pub use command::{WorkflowCommand, execute};
mod artifacts;
mod draft;
mod findings;
mod model;
mod planning;
mod references;
mod submission;
mod transitions;
mod update;
mod views;
pub use model::ReviewGranularity;
use model::{Stage, Task, TaskState, WorkflowState, WorkflowStatus};
mod extraction;
mod incremental;
mod interaction;
mod linking;
mod paging;
mod patch;
mod publication;
mod quality;
mod read_cache;
mod restructure;
mod runner;
mod store;
mod transport;
use crate::data::hash;
use anyhow::{Context, Result, ensure};
pub use publication::{publish, published};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use store::{Store, encode};
/// The workflow runs of the project at `root` whose input holds one of
/// `documents`: each with its ID, status, program, the documents it holds and
/// whether it keeps their extractions in `replies/`. A run
/// keeps its input as it was captured, so what it finalizes cites the
/// documents by the IDs they had then.
fn runs_holding(root: &Path, documents: &BTreeSet<String>) -> Result<Vec<Value>> {
    let base = crate::data::under(root, ".arp/work/workflow")?;
    if !base.is_dir() {
        return Ok(vec![]);
    }
    let mut runs = vec![];
    for entry in fs::read_dir(&base)? {
        let dir = entry?.path();
        if !dir.join("state.json").is_file() {
            continue;
        }
        let store = Store::open_mode(&dir, true)?;
        let state = store.load()?;
        let input = store.json(s(&state["input"])?)?;
        let held: Vec<&String> = documents
            .iter()
            .filter(|document| input["revisions"].get(document.as_str()).is_some())
            .collect();
        if !held.is_empty() {
            runs.push(json!({"run_id":dir.file_name().unwrap().to_string_lossy(),
                "status":state["status"],"documents":held,"binary_hash":state["binary_hash"],
                "replies":dir.join("replies").is_dir()}));
        }
    }
    runs.sort_by(|a, b| a["run_id"].as_str().cmp(&b["run_id"].as_str()));
    Ok(runs)
}

/// Fails when a workflow run that can still go on holds one of `documents`,
/// which `action` would leave it citing by IDs they no longer have. A run
/// that ended, complete or waiting for a decision, is no obstacle, nor is
/// one of another program, which this one cannot continue: they are among
/// the runs returned.
pub fn ensure_no_open_run(
    root: &Path,
    documents: &BTreeSet<String>,
    action: &str,
) -> Result<Vec<Value>> {
    let mut runs = runs_holding(root, documents)?;
    let mut open = vec![];
    let mut program = None;
    for run in &mut runs {
        let id = run["run_id"].as_str().unwrap_or("").to_owned();
        let binary = run.as_object_mut().unwrap().remove("binary_hash");
        let replies = run.as_object_mut().unwrap().remove("replies") == Some(json!(true));
        if run["status"] == "complete" {
            continue;
        }
        if run["status"] != "needs_decision" {
            if program.is_none() {
                program = Some(command::program_hash()?);
            }
            if binary == program.as_ref().map(|hash| json!(hash)) {
                open.push(format!("{id} ({})", run["documents"]));
                continue;
            }
        }
        run["note"] = json!(format!(
            "{}, and it cites the documents by the IDs they had. To go on with documents still there, capture them again and init another --run-id{}.",
            if run["status"] == "needs_decision" {
                "This run waits for a decision"
            } else {
                "This run is of another arp4, which alone can continue it"
            },
            if replies {
                " (init --reply takes a copy of its replies/<document>.json with the new document and without packet)"
            } else {
                ""
            }
        ));
    }
    ensure!(
        open.is_empty(),
        "workflow runs in progress hold the documents to {action}: {}. Finish each first (spec workflow --run-id <ID> status --summary). A run the user gives up holds only local progress: the user can delete its folder .arp/work/workflow/<ID>",
        open.join(", ")
    );
    Ok(runs)
}

pub(crate) fn s(v: &Value) -> Result<&str> {
    v.as_str().context("expected string")
}
pub(crate) fn arr(v: &Value) -> Result<&Vec<Value>> {
    v.as_array().context("expected array")
}
pub(crate) fn obj(v: &Value) -> Result<&Map<String, Value>> {
    v.as_object().context("expected object")
}
pub(crate) fn parse(bytes: &[u8]) -> Result<Value> {
    crate::data::parse(std::str::from_utf8(bytes)?, true)
}
pub(crate) fn read(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).map_err(|error| crate::data::unread(error, path))?;
    parse(&bytes).with_context(|| format!("{} is not valid JSON", path.display()))
}
const MAX_ADAPTIVE_DOCUMENT_REVIEW_BYTES: usize = 96 * 1024;
const MAX_ADAPTIVE_DOCUMENT_REVIEW_SOURCES: usize = 512;
const MAX_REFERENCE_BYTES: usize = 1 << 20;
const ESCALATION_GUIDANCE: &str = "Check each concern against the original source. If the extraction is wrong, report a finding that names the items and the concrete correction. If the extraction is faithful and the diagnostic is a validator limitation, report no finding for it: it stays listed for a human decision, and formal export remains unavailable. Never change source meaning to satisfy a diagnostic. The concerns listed here are already recorded: do not report them again unless you find a different defect; a repeated finding with the same action and items is folded into the existing record. A needs_decision concern includes a human-directed finding or a declined repair with its reasons; it is neither resolved nor missing. Improvements do not require repair.";
const REFERENCE_GUIDANCE: &str = "Reference material (read --pointer references) is supporting context supplied by the project, not an extraction source: it may settle a cross-document conflict or explain a term. Cite it as ref:<path> in a finding message, reason or open issue. Never use it as evidence or a quote source, and never change source meaning to match it.";

struct Workflow {
    store: Store,
    state: WorkflowState,
    // Process-local only: never trust a persisted validation receipt after restart.
    validation_cache: std::cell::RefCell<quality::ValidationCache>,
}
impl Workflow {
    fn clear_task_failure(&mut self, i: usize) {
        let task = &mut self.state.tasks[i];
        task.error = None;
        task.diagnostics = Value::Null;
        task.failure_class = None;
        task.rejected_reply = None;
        task.draft = None;
    }
    fn save(&mut self) -> Result<()> {
        self.register_transport_refs()?;
        self.index_reply_modules()?;
        self.store.save(&serde_json::to_value(&self.state)?)
    }
    fn index(&self, id: &str) -> Result<usize> {
        let normalized = id.to_ascii_lowercase();
        let id = normalized.as_str();
        let tasks = &self.state.tasks;
        if let Some(i) = tasks.iter().position(|t| t.id == id) {
            return Ok(i);
        }
        ensure!(
            id.len() >= 8 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "task requires a full ID or unique hexadecimal prefix of at least 8 characters"
        );
        let mut matches = tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.id.starts_with(id));
        let (i, _) = matches.next().context("unknown task")?;
        ensure!(
            matches.next().is_none(),
            "ambiguous task prefix; use a longer ID from status or next"
        );
        Ok(i)
    }
    fn short_id(&self, task: &Task) -> String {
        self.short_ref(task.id.as_str())
    }
    /// Shortest prefix (at least 8 characters) unique among the current tasks.
    /// A view naming many tasks takes [`TaskRefs`] once instead.
    fn short_ref(&self, id: &str) -> String {
        TaskRefs::new(&self.state.tasks).short(id)
    }
    fn find(&self, id: &str) -> Result<&Task> {
        Ok(&self.state.tasks[self.index(id)?])
    }
    fn artifact(&self, digest: &Option<String>) -> Result<Value> {
        self.store
            .json(digest.as_deref().context("task artifact required")?)
    }
    fn task(&self, stage: Stage, text: &[u8], mut meta: Value) -> Result<Task> {
        if stage == Stage::Repair {
            let scope = self.store.json(s(&meta["scope"])?)?;
            let complex = arr(&scope["items"])?.iter().any(|i| {
                i["condition"]["basis"] == "composed"
                    || i["evidence"].as_array().is_some_and(|e| e.len() > 1)
            });
            meta["effort_hint"] = json!(if complex { "high" } else { "medium" });
        }
        meta["stage"] = json!(stage);
        meta["task"] = json!(self.store.put(text)?);
        meta["id"] = json!(hash(&encode(&meta)));
        meta["state"] = json!(TaskState::Pending);
        if stage == Stage::Extract
            && let Some(reply) = self.state.extraction_cache.get(s(&meta["id"])?)
        {
            meta["reply"] = reply.clone();
            meta["state"] = json!(TaskState::Complete);
        }
        Ok(serde_json::from_value(meta)?)
    }
    fn queue(&mut self, tasks: Vec<Task>) -> Result<Value> {
        self.state.tasks = tasks;
        self.state.status = WorkflowStatus::AwaitingReplies;
        self.state.blocked = json!([]);
        self.save()?;
        self.status()
    }
    fn block(&mut self, reasons: Value) -> Result<Value> {
        self.state.status = WorkflowStatus::Blocked;
        self.state.blocked = reasons;
        self.save()?;
        self.status()
    }
    fn advance(&mut self) -> Result<Value> {
        if self.state.status == WorkflowStatus::Complete {
            self.export()?;
            let result = self.status()?;
            return Ok(self.with_files(result));
        }
        if self.state.status == WorkflowStatus::NeedsDecision {
            let result = self.status()?;
            return Ok(self.with_files(result));
        }
        let result = match self.advance_inner() {
            Ok(v) => Ok(v),
            Err(error) => {
                self.block(json!([{"code":"validation_failed","message":format!("{error:#}")}]))
            }
        }?;
        Ok(self.with_files(result))
    }
    /// Writes the files of the run that show its state to a reader. The state
    /// is saved by then, so that one that cannot be written, as one another
    /// program holds, is told in `result` and does not make it a refusal.
    fn with_files(&self, mut result: Value) -> Value {
        if let Err(error) = self.write_unresolved().and_then(|()| self.write_replies()) {
            result["files"] = json!({"state":"not_written","message":crate::data::reason(&error),
                "next_action":"What the command did is saved; only unresolved.json or replies/ in the workflow root is behind. Close what holds the file, then advance."});
        }
        result
    }
    /// Ends a block that what was just saved has settled: only the failures
    /// of tasks still failed keep the run blocked. A budget or a validation
    /// that stopped it is checked again when the run goes on.
    fn unblock(&mut self) {
        if self.state.status != WorkflowStatus::Blocked {
            return;
        }
        let failed: BTreeSet<&str> = self
            .state
            .tasks
            .iter()
            .filter(|task| task.state == TaskState::Failed)
            .map(|task| task.id.as_str())
            .collect();
        if let Some(blocked) = self.state.blocked.as_array_mut() {
            blocked.retain(|reason| {
                reason["code"] == "run_failed"
                    && reason["task"]
                        .as_str()
                        .is_some_and(|id| failed.contains(id))
            });
            if blocked.is_empty() {
                self.state.status = WorkflowStatus::AwaitingReplies;
            }
        }
    }
    fn advance_inner(&mut self) -> Result<Value> {
        if !self.consume()? {
            return self.status();
        }
        let workspace = tempfile::tempdir()?;
        let root = workspace.path();
        let (context, tasks) = self.prepare_extraction(root)?;
        if !tasks.is_empty() {
            return self.queue(tasks);
        }
        if let Some(task) = self.linking_task(&context.typed_input)? {
            return self.queue(vec![task]);
        }
        let report = self.assemble_bundle(root, &context)?;
        // The model was not reviewed yet when it was assembled.
        let open: Vec<Value> = arr(&report["issues"])?
            .iter()
            .filter(|issue| issue["code"] != "missing_semantic_audit")
            .cloned()
            .collect();
        let stalled = self.quality_progress(&open)?;
        self.prune_unresolved(&context.bases)?;
        let findings = json!(self.findings());
        self.state.deferred = json!([]);
        let unresolved = arr(&findings)?.iter().any(|f| f["action"] != "improvement")
            || !open.is_empty()
            || !self.unresolved()?.is_empty();
        if unresolved && stalled && !self.escalated() {
            self.escalate("stalled_diagnostics");
        }
        if unresolved && !self.escalated() {
            let tasks = self.plan_repairs(&context, &report, &findings)?;
            if !tasks.is_empty() {
                return self.queue(tasks);
            }
        }
        let reviews = self.plan_reviews(root, &context, &open, &findings, unresolved)?;
        if !reviews.tasks.is_empty() {
            return self.queue(reviews.tasks);
        }
        self.publish_reviewed(
            root,
            &context.input_path,
            &reviews.accepted,
            unresolved || reviews.unreviewed,
        )
    }
}
/// Identity of a review finding across rounds: the same action on the same
/// items is the same finding even when a new reviewer words it differently.
pub(super) fn finding_signature(finding: &Value) -> String {
    let mut items: Vec<&str> = finding["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    items.sort_unstable();
    if items.is_empty() {
        json!([finding["action"], finding["message"]]).to_string()
    } else {
        json!([finding["action"], items]).to_string()
    }
}
/// Identity of a machine diagnostic on one item.
pub(super) fn diagnostic_signature(code: &Value, id: &str) -> String {
    json!([code, id]).to_string()
}
/// Whether a finding is already recorded: as a whole, or item by item, since a
/// declined repair records the finding per key it was asked to change.
fn finding_known(finding: &Value, known: &BTreeSet<String>) -> bool {
    if known.contains(&finding_signature(finding)) {
        return true;
    }
    let items: Vec<&str> = finding["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    !items.is_empty()
        && items.iter().all(|id| {
            known.contains(&finding_signature(
                &json!({"action":finding["action"],"items":[id]}),
            ))
        })
}
fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| (*s).to_owned()).collect()
}

/// The IDs of the tasks in order, so that the reference of each of many tasks
/// is found by binary search rather than by scanning every task for each.
struct TaskRefs<'a>(Vec<&'a str>);

impl<'a> TaskRefs<'a> {
    fn new(tasks: &'a [Task]) -> Self {
        let mut ids: Vec<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
        ids.sort_unstable();
        Self(ids)
    }

    /// Shortest prefix of `id` (at least 8 characters) that exactly one task
    /// has; the whole `id` when none is.
    fn short(&self, id: &str) -> String {
        for length in 8..id.len() {
            let prefix = &id[..length];
            // The IDs with the prefix follow each other from the first not
            // before it.
            let first = self.0.partition_point(|task| *task < prefix);
            let has = |at: usize| self.0.get(at).is_some_and(|task| task.starts_with(prefix));
            if has(first) && !has(first + 1) {
                return prefix.to_owned();
            }
        }
        id.to_owned()
    }
}

#[cfg(test)]
mod task_ref_tests {
    use super::*;

    #[test]
    fn task_refs_give_the_prefix_a_scan_of_every_task_gives() {
        let ids: Vec<String> = (0..400u64)
            .map(|i| crate::data::hash(&(i % 300).to_le_bytes()))
            .chain([
                "aaaaaaaaaaaa".into(),
                "aaaaaaaaaaab".into(),
                "aaaaaaaa".into(),
            ])
            .collect();
        let refs = TaskRefs({
            let mut sorted: Vec<&str> = ids.iter().map(String::as_str).collect();
            sorted.sort_unstable();
            sorted
        });
        let scanned = |id: &str| {
            for length in 8..id.len() {
                let prefix = &id[..length];
                if ids.iter().filter(|t| t.starts_with(prefix)).count() == 1 {
                    return prefix.to_owned();
                }
            }
            id.to_owned()
        };
        for id in ids
            .iter()
            .map(String::as_str)
            .chain(["aaaaaaaaz", "zzzzzzzzzz"])
        {
            assert_eq!(refs.short(id), scanned(id), "{id}");
        }
    }
}
