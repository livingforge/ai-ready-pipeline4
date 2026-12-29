//! The operation log: one record for each command that changes a project's
//! documents or the skills installed in it, appended to
//! `.arp/log/operations-<year>-<month>.jsonl` when the command ends.
//!
//! While it runs, a note of it is kept in `.arp/work`, held by a lock the
//! operating system gives up however the command ends. A note no process
//! holds is of a command killed before it was recorded: whichever comes next
//! records that one as `interrupted` ([`record_interrupted`]).
//!
//! A record tells when the command ended, the command line, the documents it
//! named, who it was run for, the session it belongs to, and how it ended.
//! What the command wrote is in the files it changed, which Git holds; the
//! record ties those changes to the command and the person. Passwords never
//! reach a command line (`--password-stdin`), so none is recorded, and the
//! values of the options that carry a document's text are recorded as their
//! length and a digest.
use crate::cli::{
    Command, DocumentCommand, Named, OperationCommand, RegistryCommand, ScriptCommand,
    SemanticCommand, SkillCommand, SpecCommand,
};
use anyhow::{Context, Result};
use arp4_cli::data::{Stage, blank, move_path, transaction, under, validate};
use arp4_cli::document_structure::StructureCommand;
use arp4_cli::documents::Store;
use arp4_cli::project::{LOG_FOLDER, ensure_lines};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    any::Any,
    collections::HashSet,
    ffi::OsString,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The characters of one argument a record keeps; a longer one is cut there.
const MAX_ARGUMENT_CHARS: usize = 500;
/// The options that name the person a command is run for.
const ACTOR_OPTIONS: [&str; 3] = ["--reviewer", "--actor", "--approved-by"];
/// The options whose value is text of a document, a reply or a provider's
/// own arguments: a record keeps the value's length and a digest of it.
const CONTENT_OPTIONS: [&str; 13] = [
    "--text",
    "--formula",
    "--value1",
    "--value2",
    "--tooltip",
    "--description",
    "--json",
    "--arg",
    "--list",
    "--prompt",
    "--prompt-title",
    "--error",
    "--error-title",
];
/// The options whose value is an address: a record keeps where it leads and
/// leaves out the path, the query and any name and password in it.
const ADDRESS_OPTIONS: [&str; 1] = ["--url"];
/// A command given no session continues the session the CLI issued to the
/// command before it when that one ended within this time.
const SESSION_IDLE: Duration = Duration::from_secs(30 * 60);
/// How often a record that could not be appended is tried again, and the
/// wait before each further try.
const APPEND_TRIES: u32 = 3;
/// What the record of a killed command says of how it ended.
const INTERRUPTED: &str = "the process ended before the command told how it went: what it was to change may be changed or not, so look before running it again";
const APPEND_WAIT: Duration = Duration::from_millis(100);

/// Whether a documents command changes the project: the documents ARP
/// manages, their originals, or the files import reads beside them. Such a
/// command takes the project's lock and is recorded in the operation log.
pub(crate) fn changes_documents(command: &DocumentCommand) -> bool {
    matches!(
        command,
        DocumentCommand::Init { .. }
            | DocumentCommand::Import { .. }
            | DocumentCommand::Unprotect { .. }
            | DocumentCommand::Convert { .. }
            | DocumentCommand::Remove { .. }
            | DocumentCommand::Move { .. }
            | DocumentCommand::Discard { .. }
            | DocumentCommand::Record { .. }
            | DocumentCommand::Adopt { .. }
            | DocumentCommand::Review { .. }
            | DocumentCommand::Approve { .. }
            | DocumentCommand::Export { out: Some(_), .. }
            | DocumentCommand::Export {
                reviewer: Some(_),
                ..
            }
            | DocumentCommand::Apply { .. }
            | DocumentCommand::Values { .. }
            | DocumentCommand::Edit { .. }
            | DocumentCommand::Operations {
                command: OperationCommand::Remove { .. }
            }
            | DocumentCommand::Script {
                command: ScriptCommand::Run { .. }
                    | ScriptCommand::Undo { .. }
                    | ScriptCommand::Redo { .. }
            }
            | DocumentCommand::StructureSave { .. }
            | DocumentCommand::Rows { .. }
            | DocumentCommand::Columns { .. }
            | DocumentCommand::Cells { .. }
            | DocumentCommand::Sheets { .. }
            | DocumentCommand::Slides { .. }
            | DocumentCommand::Shapes { .. }
            | DocumentCommand::Images { .. }
            | DocumentCommand::Format(_)
            | DocumentCommand::Drawings { .. }
            | DocumentCommand::Tables { .. }
            | DocumentCommand::Links { .. }
            | DocumentCommand::Notes { .. }
            | DocumentCommand::Validations { .. }
            | DocumentCommand::ConditionalFormats { .. }
            | DocumentCommand::OcrWords { add: true, .. }
            | DocumentCommand::Supersede { .. }
    ) || matches!(command, DocumentCommand::Versions { separate, order, made, forget, .. }
        if !separate.is_empty() || !order.is_empty() || made.is_some() || forget.is_some())
}

/// Whether a structure command changes the structure interpretation kept
/// with a document, and the document's folder it names; none for the others.
fn structure_changed(command: &StructureCommand) -> Option<&Path> {
    match command {
        StructureCommand::Init { extraction, .. }
        | StructureCommand::Render { extraction, .. }
        | StructureCommand::Region { extraction, .. }
        | StructureCommand::Review { extraction, .. }
        | StructureCommand::Edit { extraction, .. } => Some(extraction),
        _ => None,
    }
}

/// Whether a workflow command changes the state of its run.
fn changes_workflow(command: &arp4_cli::workflow::WorkflowCommand) -> bool {
    use arp4_cli::workflow::WorkflowCommand;
    matches!(
        command,
        WorkflowCommand::Init { .. }
            | WorkflowCommand::Advance
            | WorkflowCommand::Submit { .. }
            | WorkflowCommand::Update { .. }
            | WorkflowCommand::Run(_)
            | WorkflowCommand::Recover { .. }
            | WorkflowCommand::Retry { .. }
            | WorkflowCommand::RecordUsage { .. }
            | WorkflowCommand::Compact
            | WorkflowCommand::Export
    )
}

/// The value given to `option`, as `--option value` or `--option=value`.
fn option_value(given: &[String], option: &str) -> Option<String> {
    given
        .iter()
        .enumerate()
        .find_map(|(at, argument)| match argument.strip_prefix(option) {
            Some("") => given.get(at + 1).cloned(),
            Some(rest) => rest.strip_prefix('=').map(str::to_owned),
            None => None,
        })
}

/// A document a command line names.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Document {
    /// By its ID, or a folder of documents by its own.
    Id(String),
    /// By the path of its original, or of a folder of originals.
    Original(PathBuf),
}

/// What a command found out of itself that its record tells and its command
/// line does not.
struct Told {
    actor: Option<String>,
    documents: Vec<String>,
}

static TOLD: Mutex<Told> = Mutex::new(Told {
    actor: None,
    documents: vec![],
});

/// What the note of a running command holds: its record as far as it is
/// known, and each thing [`TOLD`] since, a line each.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Noted {
    Begun {
        record: Value,
        documents: Vec<Document>,
        /// Who it is run for unless something else tells.
        actor: Option<String>,
    },
    Actor(String),
    Document(String),
}

/// The note of the running command.
enum Note {
    /// To be written once the command has made its project.
    Waiting(Noted),
    Kept {
        file: fs::File,
        /// Removed when dropped, the file closed before.
        _folder: Stage,
    },
}

static NOTE: Mutex<Option<Note>> = Mutex::new(None);

fn note() -> MutexGuard<'static, Option<Note>> {
    NOTE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Begins the note of a command running in the project at `root`.
fn begin_note(root: &Path, first: &Noted) -> Result<Note> {
    let arp = under(root, ".arp")?;
    let work = under(root, ".arp/work")?;
    // Another command that ends removes the folder once it is empty.
    let made = (0..APPEND_TRIES).find_map(|_| Stage::new_in(&work, &arp).ok());
    let folder = made.context("make a folder for the note")?;
    // It has its name once this process holds it.
    let making = folder.path().join("operation.new");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&making)?;
    file.try_lock().context("hold the note")?;
    write_line(&mut file, first)?;
    let named = folder.path().join(transaction::OPERATION);
    move_path(&making, &named, "keep the note")?;
    Ok(Note::Kept {
        file,
        _folder: folder,
    })
}

fn write_line(file: &mut fs::File, noted: &Noted) -> Result<()> {
    let mut line = serde_json::to_vec(noted)?;
    line.push(b'\n');
    Ok(file.write_all(&line)?)
}

/// Adds `noted` to the note of the running command, where it has one.
fn also_note(noted: &Noted) {
    if let Some(Note::Kept { file, .. }) = &mut *note() {
        let _ = write_line(file, noted);
    }
}

/// Notes the running command in the project at `root`, which it has made.
pub(crate) fn project_made(root: &Path) {
    let mut note = note();
    if let Some(Note::Waiting(first)) = &*note {
        *note = begin_note(root, first).ok();
    }
}

/// Records the commands in the project at `root` whose process ended before
/// it did: killed, or with the session it ran in. What cannot be read or
/// recorded now is left to the next command.
pub(crate) fn record_interrupted(root: &Path) {
    let Ok(work) = under(root, ".arp/work") else {
        return;
    };
    for folder in transaction::left_folders(&work) {
        let path = folder.join(transaction::OPERATION);
        if path.exists() && record_left(root, &path).unwrap_or(false) {
            let _ = fs::remove_dir_all(&folder);
            arp4_cli::data::remove_empty_directories(&work, &root.join(".arp"));
        }
    }
}

/// Records the command of the note at `path`; false where it still runs.
fn record_left(root: &Path, path: &Path) -> Result<bool> {
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(false),
        Err(fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    // Its command, or another recording it, may have ended meanwhile.
    if !path.exists() {
        return Ok(false);
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    // The last line may be cut short.
    let mut lines = text
        .lines()
        .map_while(|line| serde_json::from_str::<Noted>(line).ok());
    let Some(Noted::Begun {
        mut record,
        documents,
        mut actor,
    }) = lines.next()
    else {
        // Another program changed it: nothing is left to record.
        return Ok(true);
    };
    let mut made = vec![];
    for line in lines {
        match line {
            Noted::Actor(told) => actor = Some(told),
            Noted::Document(id) => made.push(id),
            Noted::Begun { .. } => {}
        }
    }
    if is_recorded(root, &record["id"])? {
        return Ok(true);
    }
    name_actor(&mut record, actor);
    name_documents(&mut record, root, documents, made);
    record["outcome"] = json!("interrupted");
    record["detail"] = json!(INTERRUPTED);
    append(root, &record, SystemTime::now())?;
    Ok(true)
}

/// Whether the log holds the record `id`: its command may have ended between
/// writing it and removing its note. Reads the whole log.
fn is_recorded(root: &Path, id: &Value) -> Result<bool> {
    let id = id.as_str().context("the note names no command")?;
    for path in log_files(root)?.iter().rev() {
        let text = fs::read(path)?;
        if text.windows(id.len()).any(|bytes| bytes == id.as_bytes()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Gives `record` the `actor` its command line does not name.
fn name_actor(record: &mut Value, actor: Option<String>) {
    if record["actor"].is_null()
        && let Some(actor) = actor
    {
        record["actor"] = json!(actor);
    }
}

/// Gives `record` the IDs of the `documents` its command named, first the one
/// it worked on, and of those it `made`.
fn name_documents(record: &mut Value, root: &Path, documents: Vec<Document>, made: Vec<String>) {
    // Looked up now: before its first import a folder is no project.
    let store = Store::as_left(root).ok();
    let named = documents.into_iter().filter_map(|document| match document {
        Document::Id(id) => Some(id_form(&id)),
        Document::Original(given) => store.as_ref()?.id_at(&given),
    });
    let mut seen = HashSet::new();
    let mut ids: Vec<String> = named
        .chain(made)
        .filter(|id| !id.is_empty() && seen.insert(id.clone()))
        .collect();
    if !ids.is_empty() {
        let others = ids.split_off(1);
        record["document"] = json!(ids[0]);
        if !others.is_empty() {
            record["other_documents"] = json!(others);
        }
    }
}

/// Records the running command as run for `actor`, named by what it reads
/// and not on its command line: the actor of a request, of a step or of a
/// catalog, the reviewer an export recorded.
pub(crate) fn run_for(actor: Option<&str>) {
    if let Some(actor) = actor.filter(|actor| !blank(actor)) {
        let actor = cut(actor.trim());
        also_note(&Noted::Actor(actor.clone()));
        TOLD.lock().unwrap_or_else(PoisonError::into_inner).actor = Some(actor);
    }
}

/// Records the running command as one of the document `id` too, which it
/// made of the original it was given.
pub(crate) fn also_of(id: &str) {
    also_note(&Noted::Document(id.to_owned()));
    TOLD.lock()
        .unwrap_or_else(|told| told.into_inner())
        .documents
        .push(id.to_owned());
}

/// The documents `command`, which changes documents, names on its command
/// line, first the one it works on.
fn documents_named(command: &DocumentCommand, named: &Named) -> Vec<Document> {
    let id = |id: &String| Document::Id(id.clone());
    let original = |given: &String| Document::Original(given.into());
    match command {
        DocumentCommand::Import { source, .. }
        | DocumentCommand::Unprotect { source, .. }
        | DocumentCommand::Convert { source, .. } => vec![Document::Original(source.clone())],
        DocumentCommand::Move { from, to, .. } => vec![id(from), id(to)],
        // These take the path of an original as well as an ID.
        DocumentCommand::Supersede { document, by, .. } => {
            [document].into_iter().chain(by).map(original).collect()
        }
        DocumentCommand::Versions {
            separate,
            order,
            made,
            from,
            forget,
            ..
        } => [separate, order]
            .into_iter()
            .flatten()
            .chain(made)
            .chain(from)
            .chain(forget)
            .map(original)
            .collect(),
        _ => named.document.iter().map(id).collect(),
    }
}

/// A document or folder ID as records hold it: `/` between names, none at
/// the end.
fn id_form(id: &str) -> String {
    id.replace('\\', "/").trim_end_matches('/').to_owned()
}

/// A command to record once it has ended.
pub(crate) struct Operation {
    /// Where the project is looked for: --root, or the working folder.
    start: PathBuf,
    record: Value,
    documents: Vec<Document>,
    started: Instant,
}

/// How a recorded command ended.
pub(crate) enum Outcome<'a> {
    Done,
    /// Refused with a reason the caller can act on; the refusal's code.
    Refused(Option<&'a str>),
    /// Ended with an error, or answered that it did not succeed.
    Failed(Option<String>),
}

/// The record to write for `command`, or none for a command that changes
/// nothing: a reading command, or a change asked for with --dry-run. `args`
/// is the command line as it was given, `named` what it names, and
/// `structure_of` the document a `spec structure` command names by its ID.
pub(crate) fn begin(
    command: &Command,
    args: &[OsString],
    named: &Named,
    structure_of: Option<&str>,
) -> Option<Operation> {
    let given: Vec<String> = args
        .iter()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let mut documents = vec![];
    let root = match command {
        Command::Documents { root, command, .. } if changes_documents(command) => {
            documents = documents_named(command, named);
            root.clone()
        }
        Command::Skills {
            command: SkillCommand::Install { root, .. },
        } => Some(root.clone()),
        Command::Upgrade { root, apply: true } => root.clone(),
        Command::Spec { command } => match command {
            SpecCommand::Structure { root, command } => {
                let folder = structure_changed(command)?;
                let id = structure_of
                    .map(str::to_owned)
                    .or_else(|| arp4_cli::extraction::document_of(folder));
                documents.extend(id.map(Document::Id));
                Some(root.clone())
            }
            SpecCommand::Workflow { command, .. } if changes_workflow(command) => {
                option_value(&given, "--root").map(PathBuf::from)
            }
            SpecCommand::Registry {
                root,
                command: RegistryCommand::Init { .. } | RegistryCommand::Apply { .. },
            } => root.clone(),
            SpecCommand::Semantic {
                root,
                command:
                    SemanticCommand::Finalize {
                        registry_out: true, ..
                    },
            } => root.clone(),
            _ => return None,
        },
        _ => return None,
    };
    if given.iter().any(|argument| argument == "--dry-run") {
        return None;
    }
    let start = match root {
        Some(root) => root,
        None => std::env::current_dir().ok()?,
    };
    let mut record = json!({
        "schema_version": "1",
        "id": uuid::Uuid::new_v4().to_string(),
        "version": env!("CARGO_PKG_VERSION"),
        "command": named.command,
        "arguments": recorded(&given),
    });
    if let Some(actor) = actor(&given) {
        record["actor"] = json!(actor);
    }
    if matches!(
        command,
        Command::Spec {
            command: SpecCommand::Workflow { .. }
        }
    ) {
        // The run the command resumed: the one its tasks and history are of.
        record["run"] = json!(cut(
            &option_value(&given, "--run-id").unwrap_or_else(|| "current".to_owned())
        ));
    }
    let mut noted = record.clone();
    let now = SystemTime::now();
    noted["at"] = json!(utc(now));
    let root = arp4_cli::project::discover(&start).ok();
    if let Some(root) = &root {
        record_interrupted(root);
    }
    let (session, source) = session(root.as_deref(), now);
    noted["session"] = json!(session);
    noted["session_source"] = json!(source);
    let first = Noted::Begun {
        record: noted,
        documents: documents.clone(),
        actor: environment("ARP4_ACTOR"),
    };
    // Where none can be written the log cannot be either, which the end of
    // the command tells.
    *note() = match root {
        Some(root) => begin_note(&root, &first).ok(),
        None => Some(Note::Waiting(first)),
    };
    Some(Operation {
        start,
        record,
        documents,
        started: Instant::now(),
    })
}

impl Operation {
    /// Append the record with how the command ended, and tell whether the
    /// log holds it. A project that cannot be found has no log. A record
    /// that cannot be written is given on standard error as one line of
    /// JSON, code `operation_log_not_written`, with the record itself.
    pub(crate) fn end(self, outcome: Outcome<'_>) -> bool {
        let logged = self.append(outcome);
        // Only now: a process killed before leaves the note to be recorded.
        *note() = None;
        logged
    }

    fn append(mut self, outcome: Outcome<'_>) -> bool {
        let Ok(root) = arp4_cli::project::discover(&self.start) else {
            return true;
        };
        let (actor, made) = {
            let mut told = TOLD.lock().unwrap_or_else(|told| told.into_inner());
            (told.actor.take(), std::mem::take(&mut told.documents))
        };
        name_actor(
            &mut self.record,
            actor.or_else(|| environment("ARP4_ACTOR")),
        );
        name_documents(&mut self.record, &root, self.documents, made);
        let (name, code, detail) = match outcome {
            Outcome::Done => ("done", None, None),
            Outcome::Refused(code) => ("refused", code.map(str::to_owned), None),
            Outcome::Failed(detail) => ("failed", None, detail),
        };
        self.record["outcome"] = json!(name);
        if let Some(code) = code {
            self.record["code"] = json!(code);
        }
        if let Some(detail) = detail {
            self.record["detail"] = json!(cut(&detail));
        }
        let now = SystemTime::now();
        let (session, source) = session(Some(&root), now);
        self.record["session"] = json!(session);
        self.record["session_source"] = json!(source);
        self.record["at"] = json!(utc(now));
        self.record["milliseconds"] = json!(self.started.elapsed().as_millis() as u64);
        let mut tries = 1;
        let error = loop {
            match append(&root, &self.record, now) {
                Ok(()) => return true,
                Err(error) if tries == APPEND_TRIES => break error,
                Err(_) => {
                    tries += 1;
                    std::thread::sleep(APPEND_WAIT);
                }
            }
        };
        eprintln!(
            "{}",
            json!({
                "ok": false,
                "code": "operation_log_not_written",
                "message": format!("{error:#}"),
                "record": self.record,
            })
        );
        false
    }
}

/// What `command` answers, which `operation` records: one that ends in a
/// panic is recorded as failed, with what `told` tells of it, before the panic
/// goes on.
pub(crate) fn recorded_if_it_panics<T>(
    operation: Option<Operation>,
    told: impl FnOnce(&(dyn Any + Send)) -> String,
    command: impl FnOnce() -> T,
) -> (T, Option<Operation>) {
    match catch_unwind(AssertUnwindSafe(command)) {
        Ok(answer) => (answer, operation),
        Err(panic) => {
            if let Some(operation) = operation {
                operation.end(Outcome::Failed(Some(told(&*panic))));
            }
            resume_unwind(panic)
        }
    }
}

/// The session a command ending at `now` belongs to, and where it comes
/// from: `given` by the caller in ARP4_SESSION, or `issued` here. One issued
/// to the command before this one is continued while that command ended
/// within [`SESSION_IDLE`]; otherwise a new one begins.
fn session(root: Option<&Path>, now: SystemTime) -> (String, &'static str) {
    if let Some(given) = environment("ARP4_SESSION") {
        return (given, "given");
    }
    let since = utc(now.checked_sub(SESSION_IDLE).unwrap_or(UNIX_EPOCH));
    let continued = root.and_then(last_record).and_then(|last| {
        (last["session_source"] == "issued" && last["at"].as_str()? >= since.as_str())
            .then(|| last["session"].as_str().map(str::to_owned))?
    });
    (
        continued.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        "issued",
    )
}

/// The record of the command that ended last, of those in the newest file of
/// the log. The one of a killed command is written later than it ended.
fn last_record(root: &Path) -> Option<Value> {
    /// More than the longest record: its arguments are cut.
    const TAIL: u64 = 256 * 1024;
    let newest = log_files(root).ok()?.pop()?;
    let mut file = fs::File::open(newest).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    let text = String::from_utf8_lossy(&tail);
    // One cut short after it does not end its session.
    let mut records = text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Map<String, Value>>(line).ok())
        .map(Value::Object);
    let mut last = records.next()?;
    let interrupted = |record: &Value| record["outcome"] == "interrupted";
    let mut ended = !interrupted(&last);
    while !ended && let Some(before) = records.next() {
        ended = !interrupted(&before);
        if before["at"].as_str() >= last["at"].as_str() {
            last = before;
        }
    }
    Some(last)
}

/// The files of the log, oldest first.
fn log_files(root: &Path) -> Result<Vec<PathBuf>> {
    let folder = under(root, ".arp/log")?;
    let mut files: Vec<PathBuf> = match fs::read_dir(&folder) {
        Ok(entries) => entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("operations-") && name.ends_with(".jsonl"))
            })
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(error) => return Err(error).context("read the operation log"),
    };
    files.sort();
    Ok(files)
}

/// The command line as a record keeps it: each argument cut to length, and
/// the value of an option that carries text or an address replaced.
fn recorded(given: &[String]) -> Vec<String> {
    let kept = |option: &str| -> Option<fn(&str) -> String> {
        if CONTENT_OPTIONS.contains(&option) {
            Some(digest)
        } else if ADDRESS_OPTIONS.contains(&option) {
            Some(origin)
        } else {
            None
        }
    };
    let mut arguments = Vec::with_capacity(given.len());
    let mut next: Option<fn(&str) -> String> = None;
    for argument in given {
        if let Some(replace) = next.take() {
            arguments.push(replace(argument));
            continue;
        }
        match argument.split_once('=') {
            Some((option, value)) if kept(option).is_some() => {
                arguments.push(format!("{option}={}", kept(option).unwrap()(value)));
            }
            _ => {
                next = kept(argument);
                arguments.push(cut(argument));
            }
        }
    }
    arguments
}

/// What a record keeps of text given on the command line: how long it is,
/// and the start of its SHA-256, by which a known text can be recognized.
fn digest(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    let start: String = hash[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    format!("<{} characters, sha256 {start}>", text.chars().count())
}

/// What a record keeps of an address: its scheme and host. The name and
/// password before the host, the path, the query and the fragment are left
/// out; an address without a scheme and host is kept as a digest.
fn origin(address: &str) -> String {
    let Some((scheme, rest)) = address.split_once("://") else {
        return digest(address);
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    if host.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        return digest(address);
    }
    cut(&format!("{scheme}://{host}/…"))
}

fn append(root: &Path, record: &Value, now: SystemTime) -> Result<()> {
    validate("operation-record", record)?;
    let folder = under(root, ".arp/log")?;
    fs::create_dir_all(&folder)?;
    // A project made before the log was kept out of Git ignores it from here on.
    ensure_lines(&under(root, ".arp/.gitignore")?, &[LOG_FOLDER])?;
    let month = &utc(now)[..7];
    let mut file = fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(folder.join(format!("operations-{month}.jsonl")))
        .context("open the operation log")?;
    let mut line = serde_json::to_string(record)?;
    line.push('\n');
    // A line a killed process or a full disk cut short stays alone.
    if cut_short(&mut file).context("read the operation log")? {
        line.insert(0, '\n');
    }
    // One write of a whole line to a file opened for appending: two commands
    // ending together each add their own line.
    file.write_all(line.as_bytes())
        .context("append to the operation log")
}

/// Whether the last line of `file` has no end.
fn cut_short(file: &mut fs::File) -> std::io::Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    let mut last = [0];
    file.seek(SeekFrom::End(-1))?;
    file.read_exact(&mut last)?;
    Ok(last != *b"\n")
}

/// Which records of the log to read.
#[derive(Default)]
pub(crate) struct Filter<'a> {
    /// Those naming this document, a document below it or a folder it is in.
    pub(crate) document: Option<&'a str>,
    /// Those that ended in one of these ways; any when empty.
    pub(crate) outcomes: &'a [String],
    /// Those of this session.
    pub(crate) session: Option<&'a str>,
    /// Those that ended at this time or later: a UTC date, or a date and
    /// time as `at` gives it.
    pub(crate) since: Option<&'a str>,
}

/// Whether `record` names the document `id`, a document below it or a folder
/// it is in.
fn names(record: &Value, id: &str) -> bool {
    let holds = |folder: &str, id: &str| {
        id.strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let others = record["other_documents"].as_array().into_iter().flatten();
    std::iter::once(&record["document"])
        .chain(others)
        .filter_map(Value::as_str)
        .any(|named| holds(id, named) || holds(named, id))
}

/// The records of the project at `root` that `filter` keeps, newest first,
/// and the lines of the log that are none, as a process killed while it
/// wrote leaves one: each with its file, its number and why it is not read.
pub(crate) fn records(root: &Path, filter: &Filter<'_>) -> Result<(Vec<Value>, Vec<Value>)> {
    record_interrupted(root);
    let Filter {
        document,
        outcomes,
        session,
        since,
    } = *filter;
    let document = document.map(id_form);
    let mut records = Vec::new();
    let mut unreadable = Vec::new();
    for path in log_files(root)? {
        let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        for (at, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
            if line.trim_ascii().is_empty() {
                continue;
            }
            // Not only whole JSON but an object: the end of a cut line may be
            // a number alone.
            let record = match serde_json::from_slice::<Map<String, Value>>(line) {
                Ok(record) => Value::Object(record),
                Err(error) => {
                    let file = path.file_name().unwrap_or_default().to_string_lossy();
                    unreadable.push(json!({"file":format!(".arp/log/{file}"),"line":at + 1,
                        "reason":format!("not a record: {error}")}));
                    continue;
                }
            };
            let wanted = document.as_deref().is_none_or(|id| names(&record, id));
            let ended = outcomes.is_empty()
                || record["outcome"]
                    .as_str()
                    .is_some_and(|outcome| outcomes.iter().any(|wanted| wanted == outcome));
            let within = session.is_none_or(|session| record["session"] == session)
                && since.is_none_or(|since| record["at"].as_str().is_some_and(|at| at >= since));
            if wanted && ended && within {
                records.push(record);
            }
        }
    }
    // Newest first. A merge may leave the lines of two branches out of
    // order; records of the same second stay as written, the later first.
    records.reverse();
    records.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
    Ok((records, unreadable))
}

/// What `records` hold, counted: what a check for trouble compares with
/// what it expects. `refusals` counts the refused records by their code,
/// `actors` the records by who they were run for, `without_actor` those run
/// for no one named.
pub(crate) fn summary(records: &[Value]) -> Value {
    let count = |key: &str, only: Option<&str>| -> Map<String, Value> {
        let mut counts = std::collections::BTreeMap::<&str, u64>::new();
        for record in records {
            if only.is_some_and(|outcome| record["outcome"] != outcome) {
                continue;
            }
            if let Some(value) = record[key].as_str() {
                *counts.entry(value).or_default() += 1;
            }
        }
        counts
            .into_iter()
            .map(|(value, count)| (value.to_owned(), json!(count)))
            .collect()
    };
    let mut outcomes = count("outcome", None);
    for outcome in ["done", "refused", "failed", "interrupted"] {
        outcomes.entry(outcome).or_insert(json!(0));
    }
    let times = || records.iter().filter_map(|record| record["at"].as_str());
    json!({
        "records": records.len(),
        "first_at": times().min(),
        "last_at": times().max(),
        "outcomes": outcomes,
        "refusals": count("code", Some("refused")),
        "actors": count("actor", None),
        "without_actor": records.iter().filter(|record| record["actor"].is_null()).count(),
        "sessions": count("session", None).len(),
    })
}

/// The person the command line names.
fn actor(given: &[String]) -> Option<String> {
    for (at, argument) in given.iter().enumerate() {
        for option in ACTOR_OPTIONS {
            match argument.strip_prefix(option) {
                Some("") => {
                    if let Some(value) = given.get(at + 1) {
                        return Some(cut(value.trim()));
                    }
                }
                Some(rest) => {
                    if let Some(value) = rest.strip_prefix('=') {
                        return Some(cut(value.trim()));
                    }
                }
                None => {}
            }
        }
    }
    None
}

fn environment(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| cut(value.trim()))
        .filter(|value| !blank(value))
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(MAX_ARGUMENT_CHARS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// `time` as UTC, to the second: `2026-12-10T06:19:44Z`.
fn utc(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // The civil date of a day count from 1970-01-01, by eras of 400 years
    // that begin on 1 March.
    let shifted = days + 719_468;
    let (era, day_of_era) = (shifted / 146_097, shifted % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn utc_formats_known_instants() {
        let at = |seconds| utc(UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(at(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(at(1_796_883_584), "2026-12-10T06:19:44Z");
        assert_eq!(at(4_102_444_800), "2100-01-01T00:00:00Z");
    }

    /// The note a killed command left gives one record, with what the command
    /// told while it ran; none where the log has the command already, or the
    /// command still runs.
    #[test]
    fn a_note_left_gives_the_record_the_log_lacks() {
        let temp = tempfile::tempdir().unwrap();
        let root = arp4_cli::project::init(temp.path(), "docs").unwrap();
        let noted = |id: &str, at: &str| Noted::Begun {
            record: json!({"schema_version":"1","id":id,"version":"1","command":"documents edit",
                "arguments":["documents","edit"],"at":at,"session":"s","session_source":"issued"}),
            documents: vec![Document::Id("a.xlsx".into())],
            actor: Some("環境".into()),
        };
        let id = uuid::Uuid::new_v4().to_string();
        let leave = |mut told: Vec<Noted>| {
            let Note::Kept { mut file, _folder } =
                begin_note(&root, &noted(&id, "2026-01-01T00:00:00Z")).unwrap()
            else {
                panic!("no note")
            };
            for noted in told.drain(..) {
                write_line(&mut file, &noted).unwrap();
            }
            file.write_all(b"{\"actor\":\"cut").unwrap();
            (file, _folder)
        };
        let logged = || records(&root, &Filter::default()).unwrap().0;
        let (file, folder) = leave(vec![
            Noted::Actor("佐藤".into()),
            Noted::Document("b.xlsx".into()),
        ]);
        assert_eq!(logged(), Vec::<Value>::new());
        folder.keep();
        drop(file);
        let found = logged();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["outcome"], "interrupted");
        assert_eq!(found[0]["actor"], "佐藤");
        assert_eq!(found[0]["document"], "a.xlsx");
        assert_eq!(found[0]["other_documents"], json!(["b.xlsx"]));
        assert!(!root.join(".arp/work").exists());

        let (file, folder) = leave(vec![]);
        folder.keep();
        drop(file);
        assert_eq!(logged(), found);
        assert!(!root.join(".arp/work").exists());

        // The session is of the command that ended last, not of the record
        // written last.
        let mut ended = found[0].clone();
        ended["outcome"] = json!("done");
        ended["at"] = json!("2026-01-02T00:00:00Z");
        ended["session"] = json!("later");
        ended["milliseconds"] = json!(1);
        append(&root, &ended, SystemTime::now()).unwrap();
        append(&root, &found[0], SystemTime::now()).unwrap();
        assert_eq!(last_record(&root).unwrap()["session"], "later");
    }

    #[test]
    fn actor_is_read_from_either_option_form() {
        let given = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            actor(&given(&[
                "documents",
                "review",
                "a.xlsx",
                "--reviewer",
                "佐藤"
            ])),
            Some("佐藤".into())
        );
        assert_eq!(
            actor(&given(&[
                "documents",
                "unprotect",
                "a",
                "--approved-by=Tanaka"
            ])),
            Some("Tanaka".into())
        );
        // As the command takes it.
        assert_eq!(
            actor(&given(&[
                "documents",
                "review",
                "a",
                "--reviewer",
                " 佐藤 "
            ])),
            Some("佐藤".into())
        );
    }

    /// A command that ends in a panic may have changed the project: its
    /// attempt is in the log.
    #[test]
    fn a_command_that_panics_is_recorded_as_failed() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("docs")).unwrap();
        Store::init(temp.path(), "docs").unwrap();
        let root = temp.path().to_str().unwrap();
        let line = ["arp4", "documents", "--root", root, "discard", "a.xlsx"];
        let line: Vec<OsString> = line.into_iter().map(OsString::from).collect();
        let (cli, _, named, _) = crate::arguments::parse(&line).unwrap();
        let operation = begin(&cli.command, &line, &named, None);
        assert!(operation.is_some());
        let ended = catch_unwind(AssertUnwindSafe(|| {
            recorded_if_it_panics::<()>(
                operation,
                |panic| arp4_cli::data::panic_message(panic).to_owned(),
                || panic!("no such row"),
            )
        }));
        assert!(ended.is_err());
        let (records, _) = records(temp.path(), &Filter::default()).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["outcome"], "failed");
        assert_eq!(records[0]["detail"], "no such row");
        assert_eq!(records[0]["document"], "a.xlsx");
    }

    #[test]
    fn text_and_addresses_on_the_command_line_are_not_kept() {
        let given = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        let kept = recorded(&given(&[
            "documents",
            "shapes",
            "add",
            "deck.pptx",
            "--text",
            "confidential figure 42",
            "--slide=slide-1",
            "--formula==SUM(A1:A9)",
            "--url",
            "https://user:secret@example.com/path?token=abc#part",
            "--arg=--api-key=sk-123",
        ]));
        assert_eq!(
            kept[..5],
            given(&["documents", "shapes", "add", "deck.pptx", "--text"])
        );
        assert!(
            kept[5].starts_with("<22 characters, sha256 "),
            "{}",
            kept[5]
        );
        assert_eq!(kept[6], "--slide=slide-1");
        assert!(
            kept[7].starts_with("--formula=<11 characters, sha256 "),
            "{}",
            kept[7]
        );
        assert_eq!(kept[8..10], given(&["--url", "https://example.com/…"]));
        assert!(
            kept[10].starts_with("--arg=<16 characters, sha256 "),
            "{}",
            kept[10]
        );
        let line = kept.join(" ");
        for hidden in ["confidential", "SUM", "secret", "token", "sk-123"] {
            assert!(!line.contains(hidden), "{line}");
        }
        // The same text gives the same digest; an address without a host
        // is kept no more than text is.
        assert_eq!(digest("a"), digest("a"));
        assert_ne!(digest("a"), digest("b"));
        assert!(origin("mailto:someone@example.com").starts_with('<'));
    }

    /// Every option that takes free text is one this module has decided
    /// about: its value is replaced in a record, or it names something a
    /// record is meant to show. A new option fails here until it is placed.
    #[test]
    fn every_free_text_option_is_kept_or_replaced_by_decision() {
        /// Options whose value names a thing or a person, or gives the
        /// reason a record is kept for.
        const NAMING: &[&str] = &[
            "--after",
            "--before",
            "--border",
            "--cell",
            "--row-height",
            "--since",
            "--values",
            "--actor",
            "--approved-by",
            "--asset",
            "--at",
            "--author",
            "--base",
            "--by",
            "--cells",
            "--color",
            "--context-source",
            "--document",
            "--drawing",
            "--element",
            "--encoding",
            "--fill",
            "--font",
            "--font-color",
            "--font-name",
            "--forget",
            "--from",
            "--header",
            "--id",
            "--image",
            "--known-contract",
            "--layout",
            "--like",
            "--line",
            "--location",
            "--made",
            "--model",
            "--name",
            "--number-format",
            "--order",
            "--pages",
            "--pass-env",
            "--pointer",
            "--project",
            "--range",
            "--renumber",
            "--rows",
            "--reason",
            "--reviewer",
            "--revision",
            "--run-id",
            "--separate",
            "--session",
            "--shape",
            "--sheet",
            "--size",
            "--slide",
            "--source",
            "--sources",
            "--style",
            "--style-from",
            "--task",
            "--to",
        ];
        fn walk(command: &clap::Command, path: &str, undecided: &mut Vec<String>) {
            let text = clap::builder::ValueParser::string().type_id();
            for argument in command.get_arguments() {
                let Some(long) = argument.get_long() else {
                    continue;
                };
                let option = format!("--{long}");
                if argument.get_action().takes_values()
                    && argument.get_value_parser().type_id() == text
                    && argument.get_possible_values().is_empty()
                    && !CONTENT_OPTIONS.contains(&option.as_str())
                    && !ADDRESS_OPTIONS.contains(&option.as_str())
                    && !NAMING.contains(&option.as_str())
                {
                    undecided.push(format!("{path} {option}"));
                }
            }
            for sub in command.get_subcommands() {
                walk(sub, &format!("{path} {}", sub.get_name()), undecided);
            }
        }
        let mut root = crate::cli::command();
        root.build();
        let mut undecided = Vec::new();
        walk(&root, "arp4", &mut undecided);
        assert!(undecided.is_empty(), "{undecided:#?}");
    }

    #[test]
    fn records_are_counted_by_how_they_ended_and_for_whom() {
        let records = [
            json!({"at": "2026-12-10T01:00:00Z", "outcome": "done", "actor": "佐藤", "session": "a"}),
            json!({"at": "2026-12-10T02:00:00Z", "outcome": "refused", "code": "approval_required", "session": "a"}),
            json!({"at": "2026-12-10T03:00:00Z", "outcome": "refused", "code": "approval_required", "session": "b"}),
        ];
        assert_eq!(
            summary(&records),
            json!({
                "records": 3,
                "first_at": "2026-12-10T01:00:00Z",
                "last_at": "2026-12-10T03:00:00Z",
                "outcomes": {"done": 1, "refused": 2, "failed": 0, "interrupted": 0},
                "refusals": {"approval_required": 2},
                "actors": {"佐藤": 1},
                "without_actor": 2,
                "sessions": 2,
            })
        );
        use crate::cli::log_since;
        assert!(log_since("2026-12-10").is_ok() && log_since("2026-12-10T06:19:44Z").is_ok());
        assert!(log_since("yesterday").is_err() && log_since("2026-12-10T06:19").is_err());
    }

    #[test]
    fn long_arguments_are_cut_on_a_character() {
        let text = "あ".repeat(MAX_ARGUMENT_CHARS + 10);
        let kept = cut(&text);
        assert_eq!(kept.chars().count(), MAX_ARGUMENT_CHARS + 1);
        assert!(kept.ends_with('…'));
        assert_eq!(cut("short"), "short");
    }
}
