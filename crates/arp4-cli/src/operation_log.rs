//! The operation log: one record for each command that changes a project's
//! documents or the skills installed in it, appended to
//! `.arp/log/operations-<year>-<month>.jsonl` when the command ends.
//!
//! A record tells when the command ended, the command line, the document it
//! named, who it was run for, the session it belongs to, and how it ended.
//! What the command wrote is in the files it changed, which Git holds; the
//! record ties those changes to the command and the person. Passwords never
//! reach a command line (`--password-stdin`), so none is recorded, and the
//! values of the options that carry a document's text are recorded as their
//! length and a digest.
use crate::arguments;
use crate::cli::{
    Command, DocumentCommand, OperationCommand, RegistryCommand, ScriptCommand, SkillCommand,
    SpecCommand,
};
use anyhow::{Context, Result};
use arp4_cli::data::{under, validate};
use arp4_cli::project::{LOG_FOLDER, ensure_lines};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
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
/// with a document.
fn changes_structure(command: &arp4_cli::document_structure::StructureCommand) -> bool {
    use arp4_cli::document_structure::StructureCommand;
    matches!(
        command,
        StructureCommand::Init { .. }
            | StructureCommand::Render { .. }
            | StructureCommand::Region { .. }
            | StructureCommand::Review { .. }
            | StructureCommand::Edit { .. }
    )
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

/// A command to record once it has ended.
pub(crate) struct Operation {
    /// Where the project is looked for: --root, or the working folder.
    start: PathBuf,
    record: Value,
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

/// The record to write for `command` given as `args`, or none for a command
/// that changes nothing: a reading command, or a change asked for with
/// --dry-run.
pub(crate) fn begin(command: &Command, args: &[OsString]) -> Option<Operation> {
    let given: Vec<String> = args
        .iter()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let root = match command {
        Command::Documents { root, command, .. } if changes_documents(command) => root.clone(),
        Command::Skills {
            command: SkillCommand::Install { root, .. },
        } => Some(root.clone()),
        Command::Upgrade { root, apply: true } => Some(root.clone()),
        Command::Spec { command } => match command {
            SpecCommand::Structure { root, command } if changes_structure(command) => {
                Some(root.clone())
            }
            SpecCommand::Workflow { command, .. } if changes_workflow(command) => {
                option_value(&given, "--root").map(PathBuf::from)
            }
            SpecCommand::Registry {
                root,
                command: RegistryCommand::Init { .. } | RegistryCommand::Apply { .. },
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
        "command": arguments::command_path(args),
        "arguments": recorded(&given),
    });
    if let Some((_, document, _)) = arguments::document_argument(args) {
        record["document"] = json!(document);
    }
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
    Some(Operation {
        start,
        record,
        started: Instant::now(),
    })
}

impl Operation {
    /// Append the record with how the command ended, and tell whether the
    /// log holds it. A project that cannot be found has no log. A record
    /// that cannot be written is given on standard error as one line of
    /// JSON, code `operation_log_not_written`, with the record itself.
    pub(crate) fn end(mut self, outcome: Outcome<'_>) -> bool {
        let Ok(root) = arp4_cli::project::discover(&self.start) else {
            return true;
        };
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
        let (session, source) = session(&root, now);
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

/// The session a command ending at `now` belongs to, and where it comes
/// from: `given` by the caller in ARP4_SESSION, or `issued` here. One issued
/// to the command before this one is continued while that command ended
/// within [`SESSION_IDLE`]; otherwise a new one begins.
fn session(root: &Path, now: SystemTime) -> (String, &'static str) {
    if let Some(given) = environment("ARP4_SESSION") {
        return (given, "given");
    }
    let since = utc(now.checked_sub(SESSION_IDLE).unwrap_or(UNIX_EPOCH));
    let continued = last_record(root).and_then(|last| {
        (last["session_source"] == "issued" && last["at"].as_str()? >= since.as_str())
            .then(|| last["session"].as_str().map(str::to_owned))?
    });
    (
        continued.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        "issued",
    )
}

/// The record written last to the newest file of the log.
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
    let line = text.lines().rev().find(|line| !line.trim().is_empty())?;
    serde_json::from_str(line).ok()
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
    let mut line = serde_json::to_string(record)?;
    line.push('\n');
    // One write of a whole line to a file opened for appending: two commands
    // ending together each add their own line.
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(folder.join(format!("operations-{month}.jsonl")))
        .context("open the operation log")?
        .write_all(line.as_bytes())
        .context("append to the operation log")
}

/// Which records of the log to read.
#[derive(Default)]
pub(crate) struct Filter<'a> {
    /// Those naming this document or a document below it.
    pub(crate) document: Option<&'a str>,
    /// Those that ended in one of these ways; any when empty.
    pub(crate) outcomes: &'a [String],
    /// Those of this session.
    pub(crate) session: Option<&'a str>,
    /// Those that ended at this time or later: a UTC date, or a date and
    /// time as `at` gives it.
    pub(crate) since: Option<&'a str>,
}

/// The records of the project at `root` that `filter` keeps, newest first.
pub(crate) fn records(root: &Path, filter: &Filter<'_>) -> Result<Vec<Value>> {
    let Filter {
        document,
        outcomes,
        session,
        since,
    } = *filter;
    let mut records = Vec::new();
    for path in log_files(root)? {
        let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        for (at, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let record: Value = serde_json::from_str(line)
                .with_context(|| format!("{} line {} is not a record", path.display(), at + 1))?;
            let named = record["document"].as_str();
            let wanted = match document {
                None => true,
                Some(document) => named.is_some_and(|named| {
                    named == document
                        || named
                            .strip_prefix(document)
                            .is_some_and(|rest| rest.starts_with('/'))
                }),
            };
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
    Ok(records)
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
    for outcome in ["done", "refused", "failed"] {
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

/// The person the command line names, or the one ARP4_ACTOR names.
fn actor(given: &[String]) -> Option<String> {
    for (at, argument) in given.iter().enumerate() {
        for option in ACTOR_OPTIONS {
            match argument.strip_prefix(option) {
                Some("") => {
                    if let Some(value) = given.get(at + 1) {
                        return Some(cut(value));
                    }
                }
                Some(rest) => {
                    if let Some(value) = rest.strip_prefix('=') {
                        return Some(cut(value));
                    }
                }
                None => {}
            }
        }
    }
    environment("ARP4_ACTOR")
}

fn environment(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| cut(value.trim()))
        .filter(|value| !value.is_empty())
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
                "outcomes": {"done": 1, "refused": 2, "failed": 0},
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
