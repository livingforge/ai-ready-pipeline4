//! Reading the command line for agents. An option a command does not take is
//! accepted, and reported in the response, only where leaving it out cannot
//! change the result; any other mistake is rejected with what the command
//! does take, so that one more attempt is enough.
use crate::cli::{Cli, ExportRequest, Named, command};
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

/// Refuses a control character in the words of a command line, naming the
/// option it was given to: no document holds one.
pub fn ensure_no_control(args: &[OsString]) -> Result<(), String> {
    for (at, arg) in args.iter().enumerate() {
        let Some(text) = arg.to_str() else { continue };
        let (name, text) = match text.split_once('=') {
            Some((name, text)) if name.starts_with("--") => (Some(name), text),
            _ => {
                let before = at.checked_sub(1).and_then(|before| args[before].to_str());
                (before.filter(|before| before.starts_with("--")), text)
            }
        };
        arp4_cli::data::ensure_no_control(text).map_err(|error| match name {
            Some(name) => format!("{name}: {error:#}"),
            None => format!("{error:#}"),
        })?;
    }
    Ok(())
}

/// The command line, with the export an editing command is to make after
/// its edit, the command and document it names and the notes on the options
/// it ignored, or the first error the line has.
pub fn parse(args: &[OsString]) -> Result<(Cli, ExportRequest, Named, Vec<Value>), clap::Error> {
    let mut remaining = args.to_vec();
    let mut notes = Vec::new();
    let error = loop {
        let parsed = command()
            .try_get_matches_from(&remaining)
            .and_then(|matches| Ok((Cli::from_arg_matches(&matches)?, matches)));
        let error = match parsed {
            Ok((mut cli, matches)) => match paging(&mut cli, &matches) {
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
                    return Ok((cli, export, Named::of(&matches), notes));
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
    let (index, _) = id_place(args, at, matches.index_of("document")?, &id)?;
    Some((index, id, root))
}

/// The place in `args` of the document `id`, which clap counts at `index`
/// from the subcommand's name at `from`, and the place of a `--` before it.
/// clap counts an option written with its value (`--sheet=S`) as two, and a
/// `--` as none.
fn id_place(
    args: &[OsString],
    from: usize,
    index: usize,
    id: &str,
) -> Option<(usize, Option<usize>)> {
    let (mut end, mut counted) = (None, 0);
    for (at, arg) in args.iter().enumerate().skip(from + 1) {
        if end.is_none() && arg == "--" {
            end = Some(at);
            continue;
        }
        counted += 1;
        if counted == index {
            return (arg == id).then_some((at, end));
        }
        let text = arg.to_string_lossy();
        counted += usize::from(end.is_none() && text.starts_with("--") && text.contains('='));
    }
    None
}

/// Where `args` name the document of a `spec structure` command by its ID:
/// the places of the ID, of a `--` before it and of --proposal or --adopted
/// on the line, the ID, which of the two it names, and the root given by
/// --root.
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
    let (index, end) = id_place(args, from, command.index_of("document")?, &id)?;
    let mut places = vec![index];
    places.extend(end);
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

/// Whether `argument` is given with `--<long>`, its own name or another it
/// shows.
pub fn named(argument: &clap::Arg, long: &str) -> bool {
    argument.get_long() == Some(long)
        || argument
            .get_visible_aliases()
            .is_some_and(|aliases| aliases.contains(&long))
}

/// Whether `command` takes a value with `--<long>`.
fn takes_value(command: &clap::Command, long: &str) -> bool {
    command
        .get_arguments()
        .any(|argument| named(argument, long) && argument.get_action().takes_values())
}

/// Whether `text` starts with a hyphen and is written as no option is, as
/// `-5`, `- 箇条` and `-A1>0` are.
fn hyphenated(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('-') else {
        return false;
    };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let name = rest.split_once('=').map_or(rest, |(name, _)| name);
    let option = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && (name.len() == 1
            || name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'));
    !matches!(text, "-" | "--") && !option
}

/// `args` with each value starting with a hyphen written with the option it
/// is given to (`--text=- 箇条`): alone clap reads it as an option. One written
/// as options are is left, as the value before it may have been left out, and
/// so is one after an option that needs no value.
pub fn with_hyphenated_values(args: Vec<OsString>) -> Vec<OsString> {
    let value = |arg: &OsString| arg.to_str().is_some_and(hyphenated);
    if !args.iter().skip(1).any(value) {
        return args;
    }
    let mut root = command();
    root.build();
    let mut names = Vec::new();
    let mut args = args.into_iter().peekable();
    let mut joined: Vec<OsString> = args.next().into_iter().collect();
    while let Some(mut arg) = args.next() {
        let text = arg.to_string_lossy().into_owned();
        if text == "--" {
            joined.push(arg);
            joined.extend(args);
            break;
        }
        let current = Chain::find(&root, &names);
        let mut after = None;
        if let Some(long) = text.strip_prefix("--") {
            let option = current
                .get_arguments()
                .find(|own| named(own, long) && own.get_action().takes_values());
            if let Some(option) = option {
                let needed = option.get_num_args().is_none_or(|n| n.min_values() > 0);
                // Not the option after one without its value, which may have
                // such a value itself.
                after = args.next_if(|next| {
                    (needed && value(next)) || !next.to_string_lossy().starts_with('-')
                });
                if let Some(given) = after.take_if(|given| value(given)) {
                    arg.push("=");
                    arg.push(given);
                }
            }
        } else if let Some(sub) = current.find_subcommand(&text) {
            names.push(sub.get_name().to_owned());
        }
        joined.push(arg);
        joined.extend(after);
    }
    joined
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

/// Whether `error` is the refusal of --offset by [`paging`].
fn offset_refused(error: &clap::Error) -> bool {
    error.kind() == ErrorKind::ArgumentConflict
        && matches!(error.get(ContextKind::InvalidArg),
            Some(ContextValue::String(argument)) if argument == OFFSET)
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

/// The commands whose replies come in pages, with the option that takes the
/// pages away: what is written to a file, or read at a pointer, is whole.
const PAGED: &[(&str, Option<&str>)] = &[
    ("spec check", Some("out")),
    ("spec workflow read", None),
    ("spec workflow status", None),
    ("spec workflow history", None),
    ("documents schema", Some("pointer")),
    ("documents status", None),
    ("documents check", None),
    ("documents search", None),
    ("documents search-formats", None),
    ("documents link-check", None),
    ("documents protected", None),
    ("documents versions", None),
    ("documents ocr-words", None),
    ("documents operations list", None),
    ("documents log", None),
    ("documents diff", Some("out")),
    ("documents compare", Some("out")),
    ("documents history", Some("out")),
    ("documents export", Some("out")),
    ("documents extraction-read", Some("out")),
    ("documents elements-read", Some("out")),
];

/// The entry of [`PAGED`] of the command at `path`.
fn paged(path: &str) -> Option<&'static (&'static str, Option<&'static str>)> {
    PAGED.iter().find(|(paged, _)| *paged == path)
}

/// The note on a page size given to a response that has no pages.
fn paging(cli: &mut Cli, matches: &clap::ArgMatches) -> Result<Option<Value>, clap::Error> {
    if cli.output.limit.is_none() && cli.output.offset.is_none() {
        return Ok(None);
    }
    let path = Named::of(matches).command;
    let whole = match paged(&path) {
        None => String::new(),
        Some((_, None)) => return Ok(None),
        Some((_, Some(option))) => {
            let mut own = matches;
            while let Some((_, below)) = own.subcommand() {
                own = below;
            }
            if !own.contains_id(option) {
                return Ok(None);
            }
            format!(" with --{option}")
        }
    };
    // A later page of a response that has none would be its first again.
    if cli.output.offset.is_some() {
        let mut error = clap::Error::raw(
            ErrorKind::ArgumentConflict,
            format!(
                "the reply of `{path}`{whole} has no pages, and --offset asks for a later one: leave out --offset"
            ),
        );
        error.insert(
            ContextKind::InvalidArg,
            ContextValue::String(OFFSET.to_owned()),
        );
        return Err(error);
    }
    cli.output.limit = None;
    Ok(Some(
        json!({"option":"--limit","reason":"this command's response is not paged"}),
    ))
}

const OFFSET: &str = "--offset";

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
                if takes_value(current, long) {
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

    /// The option of `args` the unknown argument of `error`, one starting with
    /// a hyphen, may have been given to as its value: the one before it.
    fn value_of<'a>(&self, error: &clap::Error, args: &'a [OsString]) -> Option<&'a str> {
        let unknown = unexpected(error).filter(|argument| argument.starts_with('-'))?;
        let at = args
            .iter()
            .position(|arg| arg.to_string_lossy().starts_with(&unknown))?;
        let option = args.get(at.checked_sub(1)?)?.to_str()?;
        takes_value(
            Self::find(&self.root, &self.names),
            option.strip_prefix("--")?,
        )
        .then_some(option)
    }

    /// What `error` needs beside its message for a corrected command line:
    /// the command it reached, the options and subcommands that command
    /// takes, and the option at fault.
    fn details(&self, error: &clap::Error) -> Value {
        let command = Self::find(&self.root, &self.names);
        let mut details = Map::new();
        details.insert("command".into(), json!(self.path()));
        // One refused for the option that makes the reply whole is not
        // offered again beside it.
        let pages = paged(&self.path()).is_some() && !offset_refused(error);
        let accepted: Vec<String> = command
            .get_arguments()
            .filter(|arg| {
                let id = arg.get_id().as_str();
                !arg.is_hide_set()
                    && !matches!(id, "help" | "version")
                    // Global, and of no use to a reply without pages.
                    && (pages || !matches!(id, "limit" | "offset"))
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
            if let Some(hint) = self.output_hint(name) {
                details.insert("hint".into(), json!(hint));
            }
            details.insert("argument".into(), json!(argument));
        }
        if offset_refused(error) {
            details.insert("argument".into(), json!(OFFSET));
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
        if path.is_empty() || !(name.contains('.') || name.contains('/')) {
            return None;
        }
        // The subcommand came after the document.
        if subcommands.is_empty() {
            return Some(format!(
                "the document goes after the whole command: `{path} {name}`, then the options"
            ));
        }
        Some(format!(
            "`{path}` takes one of its subcommands ({}) first; {name} goes after the subcommand",
            subcommands.join(", ")
        ))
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
}

/// The message and details of a rejected command line.
pub fn invalid(error: &clap::Error, args: &[OsString]) -> (String, Value) {
    // clap's "try --help" hint addresses a terminal user, not an agent.
    let message = error.to_string();
    let message = message
        .split_once("\n\nFor more information, try")
        .map_or(message.as_str(), |(head, _)| head)
        .to_owned();
    let chain = Chain::of(args);
    let message = match chain.value_of(error, args) {
        Some(option) => {
            let usage = message.find("\n\nUsage:").unwrap_or(message.len());
            let first = message.lines().next().unwrap_or_default();
            format!(
                "{first}\n\n  tip: when it is the value of {option}, write {option}=<value>{}",
                &message[usage..]
            )
        }
        None => message,
    };
    let mut details = chain.details(error);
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
        && error.kind() == ErrorKind::UnknownArgument
        && unknown
            .as_deref()
            .is_some_and(|argument| !argument.starts_with('-'))
    {
        details["hint"] = json!(
            "--proposal takes no value: give the document ID once, as the positional argument, and --proposal beside it to name its proposal"
        );
    }
    // Agents asked for the export of the proposal they were editing.
    if error.kind() == ErrorKind::ArgumentConflict
        && args.iter().any(|arg| arg == "--proposal")
        && args
            .iter()
            .filter_map(|arg| arg.to_str())
            .any(|arg| arg == "--export" || arg.starts_with("--export="))
    {
        details["hint"] = json!(
            "--export writes back the adopted document: adopt the proposal first with `documents adopt <ID>` (one edited since its import is recorded before, with `documents record`), then edit the adopted document with --export and without --proposal"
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
            Some(root) => PathBuf::from(root),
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

/// The project root the command line gives with --root, wherever it stands.
pub fn root_argument(args: &[OsString]) -> Option<OsString> {
    let end = args.iter().position(|arg| arg == "--");
    let args = &args[..end.unwrap_or(args.len())];
    args.iter().enumerate().find_map(|(at, arg)| {
        if arg == "--root" {
            args.get(at + 1).cloned()
        } else {
            arg.to_str()?.strip_prefix("--root=").map(Into::into)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Command;
    use std::path::Path;

    fn line(words: &[&str]) -> Vec<OsString> {
        std::iter::once("arp4")
            .chain(words.iter().copied())
            .map(OsString::from)
            .collect()
    }

    /// The error clap gives the command line `words`, read as parse reads it
    /// but without counting it anywhere.
    fn error_of(words: &[&str]) -> clap::Error {
        match command().try_get_matches_from(line(words)) {
            Ok(_) => panic!("{words:?} parsed"),
            Err(error) => error,
        }
    }

    fn details(words: &[&str]) -> (String, Value) {
        invalid(&error_of(words), &line(words))
    }

    fn hint(words: &[&str]) -> String {
        let (_, details) = details(words);
        details["hint"]
            .as_str()
            .unwrap_or_else(|| panic!("no hint for {words:?}: {details}"))
            .to_owned()
    }

    /// A folder outside any project, which parse's count of mistakes stays
    /// out of: its .git ends the search for one.
    fn outside() -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join(".git")).unwrap();
        temp
    }

    /// A project as far as the count of mistakes needs one.
    fn project() -> tempfile::TempDir {
        let temp = outside();
        std::fs::create_dir_all(temp.path().join(".arp/cache")).unwrap();
        std::fs::write(temp.path().join(".arp/config.yml"), "sources: sources\n").unwrap();
        temp
    }

    fn counts(root: &Path) -> Value {
        let bytes = std::fs::read(root.join(".arp/cache/argument-errors.json")).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn rooted(words: &[&str], root: &Path) -> Vec<OsString> {
        let mut args = line(words);
        args.extend(["--root".into(), root.as_os_str().to_owned()]);
        args
    }

    #[test]
    fn an_option_without_effect_is_dropped_and_reported_with_its_reason() {
        let temp = outside();
        let args = rooted(&["doctor", "--format", "json"], temp.path());
        let (_, _, _, notes) = parse(&args).unwrap();
        assert_eq!(
            notes,
            [
                json!({"option":"--format","reason":"standard output is always JSON"}),
                json!({"option":"--root","reason":"doctor describes this executable, not a project"}),
            ]
        );
        // Given with `=`, the value goes with the option.
        let args = rooted(&["doctor", "--format=json", "html"], temp.path());
        let (cli, _, _, notes) = parse(&args).unwrap();
        assert_eq!(notes.len(), 2);
        let Command::Doctor { names } = cli.command else {
            panic!("not doctor");
        };
        assert_eq!(names, ["html"]);
    }

    /// The help of an option with a limit names the one of the contract,
    /// which its values are held to.
    #[test]
    fn the_help_names_the_limits_of_the_contract() {
        use arp4_cli::data::validate_member;
        let mut root = command();
        root.build();
        for (path, option, kind, member, limit) in [
            ("format", "row-height", "format_cells", "row_height", 409),
            (
                "format",
                "column-width",
                "format_cells",
                "column_width",
                255,
            ),
            ("drawings add", "font-size", "add_drawing", "font/size", 409),
            (
                "drawings place",
                "width",
                "place_drawing",
                "size/width",
                20_000,
            ),
            (
                "drawings place",
                "height",
                "place_drawing",
                "size/height",
                20_000,
            ),
            ("links set", "tooltip", "set_link", "tooltip", 255),
            (
                "validations set",
                "prompt-title",
                "set_validation",
                "rule/prompt_title",
                32,
            ),
            (
                "validations set",
                "prompt",
                "set_validation",
                "rule/prompt",
                255,
            ),
            (
                "validations set",
                "error-title",
                "set_validation",
                "rule/error_title",
                32,
            ),
            (
                "validations set",
                "error",
                "set_validation",
                "rule/error",
                255,
            ),
        ] {
            let command = path.split(' ').fold(
                root.find_subcommand("documents").unwrap(),
                |command, name| command.find_subcommand(name).unwrap(),
            );
            let argument = command
                .get_arguments()
                .find(|argument| argument.get_long() == Some(option))
                .unwrap();
            let help = argument.get_help().unwrap().to_string();
            assert!(
                help.contains(&limit.to_string()),
                "{path} --{option}: {help}"
            );
            let of = |size: usize| -> Value {
                if validate_member(kind, member, &json!(1)).is_ok() {
                    json!(size)
                } else {
                    json!("x".repeat(size))
                }
            };
            assert!(
                validate_member(kind, member, &of(limit)).is_ok(),
                "{member}"
            );
            assert!(
                validate_member(kind, member, &of(limit + 1)).is_err(),
                "{member}"
            );
        }
    }

    /// A value starting with a hyphen is its option's, as clap reads it with
    /// `=`; one written as an option is may be one, and is told how to be
    /// given.
    #[test]
    fn a_value_starting_with_a_hyphen_is_read_as_the_value_of_its_option() {
        let set = ["documents", "notes", "set", "a.xlsx", "--sheet", "S"];
        let joined = |more: &[&str]| -> Vec<OsString> {
            let words: Vec<&str> = set.iter().chain(more).copied().collect();
            with_hyphenated_values(line(&words))[7..].to_vec()
        };
        for value in [
            "- 箇条", "-5", "-A1>0", "-", "-- 注", "-,○", "---", "--手順",
        ] {
            for option in ["--text", "--reason"] {
                let together = format!("{option}={value}");
                // clap takes a hyphen alone as a value.
                let expected = match value {
                    "-" => vec![option, value],
                    _ => vec![together.as_str()],
                };
                assert_eq!(joined(&[option, value]), expected, "{value}");
            }
            let mut words = set.to_vec();
            words.extend(["--cell", "B2", "--text", value, "--reason", value]);
            command()
                .try_get_matches_from(with_hyphenated_values(line(&words)))
                .unwrap_or_else(|error| panic!("{value}: {error}"));
        }
        for kept in [
            &["--text", "--dry-run"][..],
            &["--text", "-h"],
            &["--text", "--dyr-run"],
            &["--text=a", "-5"],
            &["--dry-run", "-5"],
            &["--", "--text", "-5"],
            &["--text", "--", "--reason", "-5"],
            // The value of --export may be left out.
            &["--export", "-5"],
        ] {
            assert_eq!(joined(kept), kept, "{kept:?}");
        }
        // An option without its value leaves the one after it its own.
        assert_eq!(
            joined(&["--text", "--reason", "-5"]),
            ["--text", "--reason=-5"]
        );
        assert_eq!(
            joined(&["--export", "--reason", "- 箇条"]),
            ["--export", "--reason=- 箇条"]
        );
        // One below what an option takes is told by its value.
        let count = line(&["documents", "rows", "insert", "a.xlsx", "--count", "-1"]);
        let error = command()
            .try_get_matches_from(with_hyphenated_values(count))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{error}");
        let mut words = set.to_vec();
        words.extend(["--cell", "B2", "--reason", "r", "--text", "-abc"]);
        let (message, _) = details(&words);
        assert!(message.contains("write --text=<value>"), "{message}");
        assert!(!message.contains("-- -"), "{message}");
    }

    /// --format is ignored only as json: another format would be asked for
    /// in vain, and a command that takes --format reads it itself.
    #[test]
    fn a_format_other_than_json_is_rejected() {
        let temp = outside();
        for format in [&["--format", "yaml"][..], &["--format=md"], &["--format"]] {
            let mut words = vec!["doctor"];
            words.extend(format);
            let error = parse(&rooted(&words, temp.path())).err().unwrap();
            assert_eq!(error.kind(), ErrorKind::UnknownArgument, "{format:?}");
        }
    }

    /// --root has an effect on every command but doctor; --include-hashes
    /// is ignored where it is no option.
    #[test]
    fn root_is_ignored_by_doctor_alone() {
        let temp = outside();
        let words = [
            "spec",
            "assign-ids",
            "--input",
            "i.json",
            "--model",
            "m.json",
            "--plan",
            "p.json",
            "--out",
            "o.json",
        ];
        let error = parse(&rooted(&words, temp.path())).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::UnknownArgument);
        assert_eq!(unexpected(&error).as_deref(), Some("--root"));
        let args = rooted(&["doctor", "--include-hashes"], temp.path());
        let (_, _, _, notes) = parse(&args).unwrap();
        assert_eq!(notes[0]["option"], "--include-hashes");
        // A flag given a value is not the flag ignored.
        let args = rooted(&["doctor", "--include-hashes=yes"], temp.path());
        assert!(parse(&args).is_err());
    }

    #[test]
    fn a_page_size_on_a_command_without_pages_is_dropped_and_an_offset_rejected() {
        let temp = outside();
        let (cli, _, _, notes) = parse(&rooted(&["doctor", "--limit", "5"], temp.path())).unwrap();
        assert_eq!(cli.output.limit, None);
        assert_eq!(notes.last().unwrap()["option"], "--limit");
        let error = parse(&rooted(&["doctor", "--offset", "5"], temp.path()))
            .err()
            .unwrap();
        assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
        // The option refused is named, and is none the command takes.
        let details = invalid(&error, &rooted(&["doctor", "--offset", "5"], temp.path())).1;
        assert_eq!(details["argument"], "--offset");
        assert!(!details["accepted"].to_string().contains("--offset"));
        let whole = rooted(
            &["documents", "export", "b.xlsx", "--out", "--offset", "1"],
            temp.path(),
        );
        let details = invalid(&parse(&whole).err().unwrap(), &whole).1;
        assert!(!details["accepted"].to_string().contains("--offset"));
        // A paged response keeps its page.
        let (cli, _, _, notes) = parse(&rooted(
            &["documents", "status", "--limit", "5", "--offset", "10"],
            temp.path(),
        ))
        .unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!((cli.output.limit, cli.output.offset), (Some(5), Some(10)));
    }

    /// The commands paged are commands, and the option that makes a reply
    /// whole is one each takes.
    #[test]
    fn every_command_listed_as_paged_is_one() {
        let root = command();
        for (path, whole) in PAGED {
            let found = path
                .split(' ')
                .try_fold(&root, |command, name| command.find_subcommand(name));
            let found = found.unwrap_or_else(|| panic!("{path}"));
            assert!(!found.has_subcommands(), "{path}");
            if let Some(option) = whole {
                assert!(
                    found
                        .get_arguments()
                        .any(|arg| arg.get_long() == Some(option)),
                    "{path} --{option}"
                );
            }
        }
    }

    /// The paged form of a command is the one without --out: written to a
    /// file, the response has no pages.
    #[test]
    fn a_reading_written_to_a_file_is_not_paged() {
        let temp = outside();
        let (_, _, _, notes) = parse(&rooted(
            &["documents", "extraction-read", "a.xlsx", "--limit", "5"],
            temp.path(),
        ))
        .unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let (_, _, _, notes) = parse(&rooted(
            &[
                "documents",
                "extraction-read",
                "a.xlsx",
                "--out",
                "r.json",
                "--limit",
                "5",
            ],
            temp.path(),
        ))
        .unwrap();
        assert_eq!(notes[0]["option"], "--limit");
    }

    /// What parse ignored and rejected is counted in the project the line
    /// names, by command and option.
    #[test]
    fn options_ignored_and_rejected_are_counted_in_the_project() {
        let temp = project();
        for _ in 0..2 {
            parse(&rooted(&["doctor", "--limit", "5"], temp.path())).unwrap();
        }
        parse(&rooted(&["documents", "init", "--bogus"], temp.path()))
            .err()
            .unwrap();
        parse(&rooted(
            &["documents", "init", "--offset", "1"],
            temp.path(),
        ))
        .err()
        .unwrap();
        assert_eq!(
            counts(temp.path()),
            json!({"ignored":{"doctor --root":2,"doctor --limit":2},
                "rejected":{"documents init --bogus":1,"documents init ArgumentConflict":1}})
        );
        // A line taken whole is not counted.
        parse(&rooted(&["documents", "init"], temp.path())).unwrap();
        assert_eq!(counts(temp.path())["ignored"]["doctor --limit"], 2);
    }

    #[test]
    fn the_command_path_follows_subcommands_and_skips_the_values_of_options() {
        let path = |words: &[&str]| Chain::of(&line(words)).path();
        assert_eq!(
            path(&["documents", "rows", "insert", "a.xlsx", "--sheet", "S"]),
            "documents rows insert"
        );
        // The value of --root is not taken for a subcommand of that name.
        assert_eq!(
            path(&["documents", "--root", "rows", "status"]),
            "documents status"
        );
        // Given with `=`, the value is in the option's own argument.
        assert_eq!(
            path(&["documents", "--root=x", "rows", "insert"]),
            "documents rows insert"
        );
        // After `--` everything is a value.
        assert_eq!(path(&["documents", "--", "rows"]), "documents");
        assert_eq!(path(&["documents", "list"]), "documents");
        assert_eq!(path(&[]), "");
    }

    #[test]
    fn the_document_argument_is_found_with_its_place_and_root() {
        let args = line(&["documents", "status", "a.xlsx"]);
        assert_eq!(document_argument(&args), Some((3, "a.xlsx".into(), None)));
        let args = line(&[
            "documents",
            "--root",
            "proj",
            "rows",
            "insert",
            "b.xlsx",
            "--sheet",
            "S",
            "--after",
            "3",
            "--reason",
            "r",
        ]);
        assert_eq!(
            document_argument(&args),
            Some((6, "b.xlsx".into(), Some(PathBuf::from("proj"))))
        );
        // An option with its value in one argument counts as one.
        for words in [
            &["documents", "status", "--root=proj", "a.xlsx"][..],
            &["documents", "status", "--root=proj", "--", "a.xlsx"],
        ] {
            let args = line(words);
            let (at, id, _) = document_argument(&args).unwrap();
            assert_eq!((at, id.as_str()), (args.len() - 1, "a.xlsx"));
        }
        // Options before the document do not move its place.
        let args = line(&[
            "documents",
            "rows",
            "insert",
            "--sheet",
            "S",
            "--after",
            "3",
            "--reason",
            "r",
            "c.xlsx",
        ]);
        assert_eq!(document_argument(&args).map(|found| found.0), Some(10));
        // Nor does the `--` before a name that begins as an option does.
        let args = line(&["documents", "status", "--limit", "3", "--", "-a.xlsx"]);
        assert_eq!(document_argument(&args), Some((6, "-a.xlsx".into(), None)));
        // No documents command, no document, or no line clap reads.
        for words in [
            &["doctor"][..],
            &["documents", "status"],
            &["documents", "status", "a.xlsx", "--bogus"],
        ] {
            assert_eq!(document_argument(&line(words)), None, "{words:?}");
        }
    }

    #[test]
    fn invalid_leaves_out_the_hint_for_a_terminal_and_lists_what_the_command_takes() {
        let (message, view) = details(&["documents", "view", "a.xlsx", "--colour", "red"]);
        assert!(!message.contains("For more information"), "{message}");
        assert_eq!(view["command"], "documents view");
        assert_eq!(view["argument"], "--colour");
        let accepted: Vec<&str> = view["accepted"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option.as_str().unwrap())
            .collect();
        assert!(accepted.contains(&"--all"), "{accepted:?}");
        assert!(
            accepted
                .iter()
                .any(|option| option.starts_with("--format <"))
        );
        assert!(!accepted.contains(&"--help"), "{accepted:?}");
        assert!(view.get("subcommands").is_none());
        let (_, rows) = details(&["documents", "rows"]);
        assert!(
            rows["subcommands"]
                .as_array()
                .unwrap()
                .contains(&json!("insert"))
        );
        assert!(
            !rows["subcommands"]
                .as_array()
                .unwrap()
                .contains(&json!("help"))
        );
    }

    #[test]
    fn a_subcommand_typed_without_its_parent_is_pointed_to_it() {
        assert_eq!(
            hint(&["rows", "insert"]),
            "rows is a subcommand of `documents`: run `documents rows`"
        );
        assert!(hint(&["documents", "list"]).starts_with("`documents status` lists the documents"));
        assert!(hint(&["documents", "cat"]).contains("documents extraction-read <ID>"));
    }

    /// A document ID given where a subcommand goes is told to come after it.
    #[test]
    fn a_document_given_before_the_subcommand_is_told_to_go_after_it() {
        let given = hint(&["documents", "sheets", "order.xlsx"]);
        assert!(
            given.starts_with("`documents sheets` takes one of its subcommands (")
                && given.ends_with("; order.xlsx goes after the subcommand"),
            "{given}"
        );
        // A name of no file is not taken for a document.
        let (_, plain) = details(&["documents", "sheets", "order"]);
        assert!(plain.get("hint").is_none(), "{plain}");
        // Nor is a name too long to be repeated in the reply.
        let long = format!("{}.xlsx", "x".repeat(300));
        let (_, long) = details(&["documents", "sheets", &long]);
        assert!(long.get("hint").is_none(), "{long}");
        // The command is whole after it.
        assert_eq!(
            hint(&["documents", "validations", "a.xlsx", "set", "--sheet", "S"]),
            "the document goes after the whole command: `documents validations set a.xlsx`, then the options"
        );
    }

    #[test]
    fn options_agents_take_from_other_commands_are_given_their_place() {
        assert!(
            hint(&["documents", "view", "a.xlsx", "--out", "v.html"])
                .starts_with("documents view takes no --out: it writes .arp/view/<document>.html")
        );
        assert!(
            hint(&["documents", "view", "a.xlsx", "--out=v.html"])
                .starts_with("documents view takes no --out")
        );
        assert_eq!(
            hint(&["documents", "export", "a.xlsx", "--adopted"]),
            "`documents export` names the document by its ID alone and takes no --adopted: leave it out"
        );
        assert!(
            hint(&["documents", "extraction-read", "a.xlsx", "--slide", "2"])
                .contains("give --sheet in place of --slide")
        );
        assert!(
            hint(&["documents", "view", "a.xlsx", "--sheet", "S"])
                .starts_with("`documents view` writes the whole document to one file")
        );
        assert!(
            hint(&["documents", "search", "word", "--page", "1"])
                .starts_with("`documents search` looks in every sheet and page")
        );
        assert!(
            hint(&["documents", "structure-read", "a.xlsx", "--sheet", "S"])
                .starts_with("`documents structure-read` writes the view of the whole document")
        );
        assert!(
            hint(&["documents", "import", "a.xlsx", "b.xlsx"])
                .starts_with("`documents import` takes one original or one folder")
        );
        assert!(
            hint(&["documents", "status", "--summary"])
                .starts_with("`documents status` always gives summary")
        );
        assert!(
            hint(&[
                "documents",
                "review",
                "a.xlsx",
                "--reviewer",
                "x",
                "--reason",
                "r"
            ])
            .starts_with("`documents review` records who reviewed the document")
        );
        assert!(
            hint(&["documents", "export", "a.xlsx", "--reason", "r"])
                .starts_with("`documents export` takes no --reason")
        );
        assert!(
            hint(&["documents", "search", "--query", "word"])
                .starts_with("`documents search` takes the words it looks for as its arguments")
        );
        assert!(
            hint(&["documents", "diff", "--document", "a.xlsx"])
                .starts_with("diff names the document by its ID alone")
        );
    }

    /// The hints of one command are not given for another.
    #[test]
    fn a_hint_is_given_only_where_it_applies() {
        for words in [
            &["documents", "status", "--reason", "r"][..],
            &["documents", "search", "word", "--summary"],
            &["documents", "status", "--slide", "1"],
        ] {
            let (_, found) = details(words);
            assert!(found.get("hint").is_none(), "{words:?}: {found}");
        }
    }

    #[test]
    fn a_proposal_given_a_value_is_told_it_takes_none() {
        assert!(
            hint(&["documents", "status", "a.xlsx", "--proposal", "b.xlsx"])
                .starts_with("--proposal takes no value")
        );
        // Another mistake beside a --proposal given well is told as it is.
        let values = [
            "documents",
            "values",
            "a.xlsx",
            "--input",
            "x",
            "--proposal",
        ];
        for (more, expected) in [
            (&["--bogus"][..], None),
            (&["--adopted"], None),
            (
                &["--export", "--reviewer", "me"],
                Some("--export writes back the adopted document"),
            ),
        ] {
            let (_, found) = details(&[&values[..], more].concat());
            match expected {
                Some(expected) => {
                    let hint = found["hint"].as_str().unwrap();
                    assert!(hint.starts_with(expected), "{found}");
                }
                None => assert!(found.get("hint").is_none(), "{found}"),
            }
        }
        // Another mistake beside it is not of its value.
        for words in [
            &["documents", "check", "a.xlsx", "--proposal", "--bogus"][..],
            &["documents", "check", "a.xlsx", "--proposal", "--limit", "x"],
            &[
                "documents",
                "rows",
                "insert",
                "a",
                "--proposal",
                "--adopted",
            ],
        ] {
            let (_, found) = details(words);
            assert!(found.get("hint").is_none(), "{words:?}: {found}");
        }
    }

    /// A negative number is the value of an option of numbers, refused with
    /// what the option takes.
    #[test]
    fn a_negative_number_is_told_with_its_option() {
        for (words, option, limit) in [
            (
                "format a --sheet s --range A1 --reason r",
                "--column-width",
                "0",
            ),
            (
                "format a --sheet s --range A1 --reason r",
                "--row-height",
                "0",
            ),
            (
                "shapes update a --slide s --shape x --reason r",
                "--line-weight",
                "0",
            ),
            (
                "drawings add a --sheet s --from A1 --to B2 --reason r",
                "--font-size",
                "1",
            ),
        ] {
            let mut line = vec!["documents"];
            line.extend(words.split(' '));
            line.extend([option, "-5"]);
            let (message, _) = details(&line);
            assert!(
                message.contains(&format!("'-5' for '{option} "))
                    && message.contains(&format!("minimum of {limit}")),
                "{message}"
            );
        }
    }

    #[test]
    fn a_structure_document_is_found_with_the_places_of_its_flags() {
        let args = line(&[
            "spec",
            "structure",
            "check",
            "a.xlsx",
            "--proposal",
            "--root",
            "proj",
        ]);
        let found = structure_document(&args).unwrap();
        assert_eq!(found.places, [4, 5]);
        assert_eq!(found.id, "a.xlsx");
        assert!(found.proposal && !found.adopted);
        assert_eq!(found.root, PathBuf::from("proj"));
        // Without --root the project is the current folder.
        let found = structure_document(&line(&["spec", "structure", "check", "a.xlsx"])).unwrap();
        assert_eq!((found.places, found.root), (vec![4], PathBuf::from(".")));
        // The `--` before an ID gives way to the files with it.
        let args = line(&["spec", "structure", "check", "--adopted", "--", "-a.xlsx"]);
        let found = structure_document(&args).unwrap();
        assert_eq!((found.places, found.id), (vec![6, 5, 4], "-a.xlsx".into()));
        // Named by its files, the document has no ID.
        let args = line(&[
            "spec",
            "structure",
            "check",
            "--extraction",
            "e.json",
            "--structure",
            "s.yml",
        ]);
        assert!(structure_document(&args).is_none());
        assert!(structure_document(&line(&["documents", "status", "a.xlsx"])).is_none());
    }
}
