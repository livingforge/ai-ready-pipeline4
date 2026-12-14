//! Reading the command line for agents. An option a command does not take is
//! accepted, and reported in the response, only where leaving it out cannot
//! change the result; any other mistake is rejected with what the command
//! does take, so that one more attempt is enough.
use crate::cli::{
    Cli, Command, DocumentCommand, ExportRequest, OperationCommand, SpecCommand, command,
};
use arp4_cli::workflow::WorkflowCommand;
use clap::{
    FromArgMatches,
    error::{ContextKind, ContextValue, ErrorKind},
};
use serde_json::{Map, Value, json};
use std::{ffi::OsString, path::PathBuf};

/// The options a command may be given without effect: the name, whether it
/// takes a value, and the only value that has none (any value when `None`).
const IGNORABLE: [(&str, bool, Option<&str>); 3] = [
    ("--root", true, None),
    ("--include-hashes", false, None),
    ("--format", true, Some("json")),
];

/// Why an option the command at `path` does not take has no effect there.
fn ignorable(option: &str, path: &str) -> Option<&'static str> {
    match option {
        "--root" if path == "doctor" => Some("doctor describes this executable, not a project"),
        // Every command under documents takes it.
        "--include-hashes" => Some("this command returns no verification hashes"),
        // Reading material comes in the project's format, not JSON.
        "--format" if path != "spec workflow read" => Some("standard output is always JSON"),
        _ => None,
    }
}

/// The command line, with the export an editing command is to make after
/// its edit and the notes on the options it ignored, or the first error the
/// line has.
pub fn parse(args: &[OsString]) -> Result<(Cli, ExportRequest, Vec<Value>), clap::Error> {
    let mut remaining = args.to_vec();
    let mut notes = Vec::new();
    let error = loop {
        let parsed = command()
            .try_get_matches_from(&remaining)
            .and_then(|matches| Ok((Cli::from_arg_matches(&matches)?, matches)));
        let error = match parsed {
            Ok((mut cli, matches)) => match paging(&mut cli) {
                Ok(note) => {
                    notes.extend(note);
                    let path = Chain::of(&remaining).path();
                    record(
                        args,
                        "ignored",
                        notes
                            .iter()
                            .map(|note| format!("{path} {}", note["option"].as_str().unwrap())),
                    );
                    let export = ExportRequest::of(&matches).unwrap_or_default();
                    return Ok((cli, export, notes));
                }
                Err(error) => break error,
            },
            Err(error) => error,
        };
        match drop_ignorable(&error, &mut remaining) {
            Some(note) => notes.push(note),
            None => break error,
        }
    };
    if !matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        let chain = Chain::of(&remaining);
        let key = match unexpected(&error) {
            Some(argument) => format!("{} {argument}", chain.path()),
            None => format!("{} {:?}", chain.path(), error.kind()),
        };
        record(args, "rejected", [key.trim().to_owned()]);
    }
    Err(error)
}

/// Where the command line `args` gives a documents command its argument
/// `document`, the ID it gives there, and the project root given by --root.
pub fn document_argument(args: &[OsString]) -> Option<(usize, String, Option<PathBuf>)> {
    let matches = command().try_get_matches_from(args).ok()?;
    let ("documents", mut matches) = matches.subcommand()? else {
        return None;
    };
    let root = matches
        .try_get_one::<PathBuf>("root")
        .ok()
        .flatten()
        .cloned();
    // clap counts the place of a value from its subcommand's name, which is
    // found on the line after the names before it.
    let place =
        |name: &str, after: usize| (after + 1..args.len()).find(|&index| args[index] == name);
    let mut at = place("documents", 0)?;
    while let Some((name, deeper)) = matches.subcommand() {
        at = place(name, at)?;
        matches = deeper;
    }
    let id = matches.try_get_one::<String>("document").ok()??.clone();
    let index = at + matches.index_of("document")?;
    (args.get(index)? == id.as_str()).then_some((index, id, root))
}

/// Where `args` name the document of a `spec structure` command by its ID:
/// the places of the ID and of --proposal or --adopted on the line, the ID,
/// which of the two it names, and the root given by --root.
pub struct StructureDocument {
    pub places: Vec<usize>,
    pub id: String,
    pub proposal: bool,
    pub adopted: bool,
    pub root: PathBuf,
}

pub fn structure_document(args: &[OsString]) -> Option<StructureDocument> {
    let matches = command().try_get_matches_from(args).ok()?;
    let ("spec", spec) = matches.subcommand()? else {
        return None;
    };
    let ("structure", structure) = spec.subcommand()? else {
        return None;
    };
    let root = structure.try_get_one::<PathBuf>("root").ok()??.clone();
    let (name, command) = structure.subcommand()?;
    let id = command.try_get_one::<String>("document").ok()??.clone();
    let flag = |id: &str| command.try_get_one::<bool>(id).ok().flatten() == Some(&true);
    // The ID is the only argument without a flag these commands take.
    let from = args.iter().position(|arg| arg == name)?;
    let mut places = vec![from + command.index_of("document")?];
    (args.get(places[0])? == id.as_str()).then_some(())?;
    places.extend(
        (from..args.len()).filter(|&at| args[at] == "--proposal" || args[at] == "--adopted"),
    );
    Some(StructureDocument {
        places,
        id,
        proposal: flag("proposal"),
        adopted: flag("adopted"),
        root,
    })
}

/// Take out of `args` the unknown option of `error`, with its value, when it
/// has no effect on the command; the note says why.
fn drop_ignorable(error: &clap::Error, args: &mut Vec<OsString>) -> Option<Value> {
    // clap names the option alone, also when its value was given with `=`.
    let argument = unexpected(error)?;
    let &(option, takes_value, only) = IGNORABLE.iter().find(|(option, ..)| *option == argument)?;
    let reason = ignorable(option, &Chain::of(args).path())?;
    let (at, inline) = args.iter().enumerate().find_map(|(at, arg)| {
        let arg = arg.to_str()?;
        match arg.strip_prefix(option)? {
            "" => Some((at, None)),
            rest => Some((at, Some(rest.strip_prefix('=')?.to_owned()))),
        }
    })?;
    let value = match (takes_value, inline.as_deref()) {
        (false, None) => None,
        (false, Some(_)) => return None,
        (true, Some(value)) => Some(value.to_owned()),
        (true, None) => Some(args.get(at + 1)?.to_str()?.to_owned()),
    };
    if only.is_some_and(|only| value.as_deref() != Some(only)) {
        return None;
    }
    let taken = if takes_value && inline.is_none() {
        2
    } else {
        1
    };
    args.drain(at..at + taken);
    Some(json!({"option":option,"reason":reason}))
}

fn unexpected(error: &clap::Error) -> Option<String> {
    if error.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    match error.get(ContextKind::InvalidArg)? {
        ContextValue::String(argument) => Some(argument.clone()),
        _ => None,
    }
}

fn invalid_subcommand(error: &clap::Error) -> Option<String> {
    if error.kind() != ErrorKind::InvalidSubcommand {
        return None;
    }
    match error.get(ContextKind::InvalidSubcommand)? {
        ContextValue::String(name) => Some(name.clone()),
        _ => None,
    }
}

/// The note on a page size given to a response that has no pages.
fn paging(cli: &mut Cli) -> Result<Option<Value>, clap::Error> {
    if (cli.output.limit.is_none() && cli.output.offset.is_none()) || paged(&cli.command) {
        return Ok(None);
    }
    // A later page of a response that has none would be its first again.
    if cli.output.offset.is_some() {
        return Err(clap::Error::raw(
            ErrorKind::ArgumentConflict,
            "--offset requires workflow read/status/history, spec check, schema without --pointer, check, status, search, search-formats, operations list, log, diff, export, extraction-read or elements-read without --out",
        ));
    }
    cli.output.limit = None;
    Ok(Some(
        json!({"option":"--limit","reason":"this command's response is not paged"}),
    ))
}

fn paged(command: &Command) -> bool {
    matches!(
        command,
        Command::Spec {
            command: SpecCommand::Check { out: None, .. }
        } | Command::Spec {
            command: SpecCommand::Workflow {
                command: WorkflowCommand::Read { .. }
                    | WorkflowCommand::Status { .. }
                    | WorkflowCommand::History,
                ..
            }
        } | Command::Documents {
            command: DocumentCommand::Schema { pointer: None, .. }
                | DocumentCommand::Status { .. }
                | DocumentCommand::Check { .. }
                | DocumentCommand::Search { .. }
                | DocumentCommand::SearchFormats { .. }
                | DocumentCommand::LinkCheck { .. }
                | DocumentCommand::Protected { .. }
                | DocumentCommand::Versions { .. }
                | DocumentCommand::OcrWords { .. }
                | DocumentCommand::Operations {
                    command: OperationCommand::List { .. }
                }
                | DocumentCommand::Log { .. }
                | DocumentCommand::Diff { out: None, .. }
                | DocumentCommand::Export { out: None, .. }
                | DocumentCommand::ExtractionRead { out: None, .. }
                | DocumentCommand::ElementsRead { out: None, .. },
            ..
        }
    )
}

/// The command `args` names, as its subcommands in order: `documents rows insert`.
pub fn command_path(args: &[OsString]) -> String {
    Chain::of(args).path()
}

/// The subcommands an argument list names, from the program itself down.
struct Chain {
    root: clap::Command,
    names: Vec<String>,
}

impl Chain {
    fn of(args: &[OsString]) -> Self {
        let mut root = command();
        root.build();
        let mut names = Vec::new();
        let mut tokens = args.iter().skip(1).map(|arg| arg.to_string_lossy());
        while let Some(token) = tokens.next() {
            let current = Self::find(&root, &names);
            if token == "--" {
                break;
            }
            if let Some(long) = token.strip_prefix("--") {
                if !long.contains('=')
                    && current
                        .get_arguments()
                        .any(|arg| arg.get_long() == Some(long) && arg.get_action().takes_values())
                {
                    tokens.next();
                }
            } else if let Some(sub) = current.find_subcommand(token.as_ref()) {
                names.push(sub.get_name().to_owned());
            }
        }
        Self { root, names }
    }

    fn find<'a>(root: &'a clap::Command, names: &[String]) -> &'a clap::Command {
        names
            .iter()
            .fold(root, |command, name| command.find_subcommand(name).unwrap())
    }

    fn path(&self) -> String {
        self.names.join(" ")
    }

    /// What `error` needs beside its message for a corrected command line:
    /// the command it reached, the options and subcommands that command
    /// takes, and where a misplaced option belongs.
    fn details(&self, error: &clap::Error) -> Value {
        let command = Self::find(&self.root, &self.names);
        let mut details = Map::new();
        details.insert("command".into(), json!(self.path()));
        let accepted: Vec<String> = command
            .get_arguments()
            .filter(|arg| {
                !arg.is_hide_set() && !matches!(arg.get_id().as_str(), "help" | "version")
            })
            .filter_map(|arg| {
                let long = arg.get_long()?;
                Some(if arg.get_action().takes_values() {
                    let value = arg
                        .get_value_names()
                        .and_then(|names| names.first())
                        .map_or_else(|| arg.get_id().as_str().to_uppercase(), ToString::to_string);
                    format!("--{long} <{value}>")
                } else {
                    format!("--{long}")
                })
            })
            .collect();
        details.insert("accepted".into(), json!(accepted));
        let subcommands: Vec<&str> = command
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
            .map(clap::Command::get_name)
            .collect();
        if !subcommands.is_empty() {
            details.insert("subcommands".into(), json!(subcommands));
        }
        if let Some(hint) = invalid_subcommand(error)
            .filter(|name| name.len() <= 256)
            .and_then(|name| self.subcommand_hint(command, &name))
        {
            details.insert("hint".into(), json!(hint));
        }
        if let Some(argument) = unexpected(error).filter(|argument| argument.len() <= 256) {
            let name = argument
                .split_once('=')
                .map_or(argument.as_str(), |(name, _)| name);
            if let Some(hint) = self.misplaced(name).or_else(|| self.output_hint(name)) {
                details.insert("hint".into(), json!(hint));
            }
            details.insert("argument".into(), json!(argument));
        }
        Value::Object(details)
    }

    /// The command meant by a subcommand name `command` does not have. Agents
    /// first tried `documents list` in most evaluation runs, typed a
    /// documents subcommand without `documents`, and gave a document ID to a
    /// command whose subcommand comes first (`documents sheets order.xlsx`).
    fn subcommand_hint(&self, command: &clap::Command, name: &str) -> Option<String> {
        let path = self.path();
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path} ")
        };
        if path == "documents" && matches!(name, "list" | "ls" | "show" | "info") {
            return Some(
                "`documents status` lists the documents with their states; `documents status <ID>` tells one"
                    .into(),
            );
        }
        if path == "documents" && matches!(name, "read" | "cat" | "get" | "dump" | "content") {
            return Some(
                "a document is read from the files these write: `documents extraction-read <ID> --out <file>.json` (the cells with their addresses), `documents elements-read <ID> --out <file>.json [--sheet <page>]` (the element IDs edits name) or `documents view <ID> --format md` (the content in reading order)"
                    .into(),
            );
        }
        if let Some(owner) = command
            .get_subcommands()
            .find(|sub| sub.find_subcommand(name).is_some())
        {
            return Some(format!(
                "{name} is a subcommand of `{prefix}{}`: run `{prefix}{} {name}`",
                owner.get_name(),
                owner.get_name()
            ));
        }
        let subcommands: Vec<&str> = command
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
            .map(clap::Command::get_name)
            .collect();
        (!path.is_empty() && (name.contains('.') || name.contains('/'))).then(|| {
            format!(
                "`{path}` takes one of its subcommands ({}) first; {name} goes after the subcommand",
                subcommands.join(", ")
            )
        })
    }

    /// Where `documents view` writes, for an output option it does not take:
    /// agents gave it the bare `--out` of export to have the view printed.
    fn output_hint(&self, name: &str) -> Option<String> {
        (self.path() == "documents view" && matches!(name, "--out" | "--output")).then(|| {
            format!(
                "documents view takes no {name}: it writes .arp/view/<document>.html (.md with --format md) and replies the file's path under views; read that file"
            )
        })
    }

    /// Where an option of an enclosing command goes, when it was typed after
    /// a subcommand that does not take it.
    fn misplaced(&self, name: &str) -> Option<String> {
        let long = name.strip_prefix("--")?;
        (1..self.names.len()).rev().find_map(|depth| {
            let owner = Self::find(&self.root, &self.names[..depth]);
            owner
                .get_arguments()
                .any(|arg| arg.get_long() == Some(long) && !arg.is_global_set())
                .then(|| {
                    format!(
                        "{name} is an option of `{}`: put it right after `{}`, before `{}`",
                        self.names[..depth].join(" "),
                        self.names[depth - 1],
                        self.names[depth],
                    )
                })
        })
    }
}

/// The message and details of a rejected command line.
pub fn invalid(error: &clap::Error, args: &[OsString]) -> (String, Value) {
    // clap's "try --help" hint addresses a terminal user, not an agent.
    let message = error.to_string();
    let message = message
        .split_once("\n\nFor more information, try")
        .map_or(message.as_str(), |(head, _)| head)
        .to_owned();
    let mut details = Chain::of(args).details(error);
    // Agents named the adopted document with --adopted, or the proposal with
    // --proposal, to a command that takes the document by its ID alone, as
    // export, apply, review, adopt and record do.
    let unknown = details["argument"].as_str().map(str::to_owned);
    if error.kind() == ErrorKind::UnknownArgument
        && let Some(flag @ ("--adopted" | "--proposal")) = unknown.as_deref()
    {
        let command = details["command"].as_str().unwrap_or("this command");
        details["hint"] = json!(format!(
            "`{command}` names the document by its ID alone and takes no {flag}: leave it out"
        ));
    }
    // Agents named a sheet or slide of a reading by its kind.
    if error.kind() == ErrorKind::UnknownArgument
        && let Some(flag @ ("--slide" | "--page")) = unknown.as_deref()
        && matches!(
            details["command"].as_str(),
            Some("documents extraction-read" | "documents elements-read")
        )
    {
        let command = details["command"].as_str().unwrap_or_default();
        details["hint"] = json!(format!(
            "`{command}` names a sheet or page with --sheet, by its name (受注, slide-1) or number (1 for the first), as edits name it: give --sheet in place of {flag}"
        ));
    }
    // Agents narrowed a view to a page, as they narrow a reading.
    if error.kind() == ErrorKind::UnknownArgument
        && let Some(flag @ ("--sheet" | "--slide" | "--page")) = unknown.as_deref()
        && details["command"] == "documents view"
    {
        details["hint"] = json!(format!(
            "`documents view` writes the whole document to one file, with a heading for each page, and takes no {flag}: leave it out and read that page's part of the file, or read a page alone with documents extraction-read <id> --sheet <page>"
        ));
    }
    // Agents narrowed a search to a sheet, as they narrow a reading.
    if error.kind() == ErrorKind::UnknownArgument
        && let Some(flag @ ("--sheet" | "--slide" | "--page")) = unknown.as_deref()
        && details["command"] == "documents search"
    {
        details["hint"] = json!(format!(
            "`documents search` looks in every sheet and page and takes no {flag}: leave it out. Each hit names its sheet, and --document <ID> keeps the hits of one document"
        ));
    }
    // Agents asked for one sheet of the structure view, which is written
    // whole for the agents that check it.
    if error.kind() == ErrorKind::UnknownArgument
        && let Some(flag @ ("--sheet" | "--slide" | "--page")) = unknown.as_deref()
        && details["command"] == "documents structure-read"
    {
        details["hint"] = json!(format!(
            "`documents structure-read` writes the view of the whole document and takes no {flag}: leave it out. A sheet of the view is read with `spec structure read <ID> --sheet <name>`"
        ));
    }
    // Agents gave import several originals, as view takes several documents.
    if error.kind() == ErrorKind::UnknownArgument
        && details["command"] == "documents import"
        && unknown
            .as_deref()
            .is_some_and(|argument| !argument.starts_with('-'))
    {
        details["hint"] = json!(
            "`documents import` takes one original or one folder: give the folder to import every original below it, or run it once for each original"
        );
    }
    // Agents gave documents status the --summary of spec workflow status.
    if error.kind() == ErrorKind::UnknownArgument
        && unknown.as_deref() == Some("--summary")
        && matches!(
            details["command"].as_str(),
            Some("documents status" | "documents check")
        )
    {
        let command = details["command"].as_str().unwrap_or_default();
        details["hint"] = json!(format!(
            "`{command}` always gives summary, the count of each state: leave out --summary, which spec workflow status takes"
        ));
    }
    // Agents gave review the reason that apply takes.
    if error.kind() == ErrorKind::UnknownArgument
        && unknown.as_deref() == Some("--reason")
        && details["command"] == "documents review"
    {
        details["hint"] = json!(
            "`documents review` records who reviewed the document and takes --reviewer alone: leave out --reason, which `documents apply <id> --reason <text> --layout-reviewed` takes when it writes an export back"
        );
    }
    // Agents gave export the reason that apply takes, once it is checked.
    if error.kind() == ErrorKind::UnknownArgument
        && unknown.as_deref() == Some("--reason")
        && details["command"] == "documents export"
    {
        details["hint"] = json!(
            "`documents export` takes no --reason: leave it out, and give it to `documents apply <id> --reason <what the images show> --layout-reviewed` once you have looked at the images the export renders"
        );
    }
    // Agents gave search its words with --query, and a document's ID beside
    // them.
    if error.kind() == ErrorKind::UnknownArgument
        && matches!(unknown.as_deref(), Some("--query" | "--q" | "--text"))
        && details["command"] == "documents search"
    {
        details["hint"] = json!(
            "`documents search` takes the words it looks for as its arguments, with no flag before them: `documents search 保持する商品`, and --document <ID> to look in one document alone"
        );
    }
    // Agents gave --proposal a value beside the ID, or the ID twice.
    if details.get("hint").is_none()
        && args.iter().any(|arg| arg == "--proposal")
        && matches!(
            error.kind(),
            ErrorKind::ArgumentConflict | ErrorKind::UnknownArgument | ErrorKind::InvalidValue
        )
    {
        details["hint"] = json!(
            "--proposal takes no value: give the document ID once, as the positional argument, and --proposal beside it to name its proposal"
        );
    }
    // diff took the adopted document with --document before it took the ID
    // alone, as every documents command does.
    if error.kind() == ErrorKind::UnknownArgument
        && args.iter().any(|arg| arg == "diff")
        && args.iter().any(|arg| arg == "--document")
    {
        details["hint"] = json!(
            "diff names the document by its ID alone: `documents diff <ID>` compares the adopted document with Git's HEAD, and `documents diff <ID> --proposal` its proposal with the adopted document"
        );
    }
    (message, details)
}

/// Count, in the project's `.arp/cache/argument-errors.json`, the options
/// agents give a command it does not take, by outcome, so that what may be
/// ignored can follow what is actually mistaken. Outside a project nothing
/// is written, and a command never fails for this.
fn record(args: &[OsString], outcome: &str, keys: impl IntoIterator<Item = String>) {
    let keys: Vec<String> = keys.into_iter().collect();
    if keys.is_empty() {
        return;
    }
    let _ = (|| -> anyhow::Result<()> {
        let start = match root_argument(args) {
            Some(root) => root,
            None => std::env::current_dir()?,
        };
        let root = arp4_cli::project::discover(&start)?;
        let path = arp4_cli::data::under(&root, ".arp/cache/argument-errors.json")?;
        let mut counts: Value = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        if !counts[outcome].is_object() {
            counts[outcome] = json!({});
        }
        for key in keys {
            let count = &mut counts[outcome][&key];
            *count = json!(count.as_u64().unwrap_or(0) + 1);
        }
        arp4_cli::data::replace_cache(&path, &serde_json::to_vec_pretty(&counts)?)
    })();
}

fn root_argument(args: &[OsString]) -> Option<std::path::PathBuf> {
    let at = args.iter().position(|arg| arg == "--root");
    match at {
        Some(at) => args.get(at + 1).map(Into::into),
        None => args
            .iter()
            .find_map(|arg| arg.to_str()?.strip_prefix("--root=").map(Into::into)),
    }
}
