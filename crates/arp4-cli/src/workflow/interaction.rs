//! Read-only interactive views. Agents never need to decode prompt strings or objects.
use super::*;
use crate::suggested::word;

/// Normalize transport wrapping only; never repair JSON or alter source strings.
pub(super) fn parse_reply(bytes: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(bytes)?
        .trim_start_matches('\u{feff}')
        .trim();
    let text = if let Some(body) = text
        .strip_prefix("```json\r\n")
        .or_else(|| text.strip_prefix("```json\n"))
        .or_else(|| text.strip_prefix("```\r\n"))
        .or_else(|| text.strip_prefix("```\n"))
    {
        body.strip_suffix("```")
            .context("unclosed JSON code fence")?
            .trim()
    } else {
        text
    };
    let reply =
        parse(text.as_bytes()).context("a reply is one JSON object, and this is no JSON")?;
    ensure!(
        reply.is_object(),
        "a reply is one JSON object, and this is {}",
        match reply {
            Value::Array(_) => "a list",
            _ => "a single value",
        }
    );
    Ok(reply)
}

pub(super) fn reply_input(path: Option<&Path>, inline: Option<&str>) -> Result<Value> {
    match (path, inline) {
        (Some(path), None) => super::command::read_reply(path),
        (None, Some(text)) => parse_reply(text.as_bytes()).context("--json"),
        _ => anyhow::bail!("provide exactly one of --reply or --json"),
    }
}

const SECTIONS: [&str; 11] = [
    "instructions",
    "packet",
    "context",
    "scope",
    "reply_schema",
    "module_vocabulary",
    "references",
    "previous_error",
    "previous_reply",
    "draft",
    "reply_template",
];

/// The most diagnostics of a refused reply that `receipt` lists.
const RECEIPT_DIAGNOSTICS: usize = 20;

/// What the submission `entry` was refused with, as `history` shows it too.
pub(super) fn recorded_error(entry: &Value) -> Value {
    entry["error"].as_str().map_or(Value::Null, |error| {
        serde_json::from_str(error).unwrap_or_else(|_| json!({"message":error}))
    })
}

impl Workflow {
    pub(super) fn recorded_task_id(&self, id: &str) -> Result<String> {
        let normalized = id.to_ascii_lowercase();
        let id = normalized.as_str();
        ensure!(
            id.len() >= 8 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "task requires a full ID or unique hexadecimal prefix of at least 8 characters"
        );
        let ids: BTreeSet<&str> = self
            .state
            .tasks
            .iter()
            .map(|t| t.id.as_str())
            .chain(
                self.state
                    .submissions
                    .iter()
                    .filter_map(|s| s["task"].as_str()),
            )
            .chain(self.state.runs.iter().filter_map(|r| r["task"].as_str()))
            .filter(|known| known.starts_with(id))
            .collect();
        ensure!(!ids.is_empty(), "unknown task");
        ensure!(ids.len() == 1, "ambiguous task prefix; use a longer ID");
        Ok((*ids.first().unwrap()).to_owned())
    }

    pub(super) fn inspect_task(&self, id: &str) -> Result<Value> {
        let id = self.recorded_task_id(id)?;
        if let Some(task) = self.state.tasks.iter().find(|task| task.id == id) {
            return self.brief(task);
        }
        let entry = self
            .state
            .submissions
            .iter()
            .rev()
            .find(|entry| entry["task"] == id);
        let Some(entry) = entry else {
            // Provider calls that gave no reply submitted nothing.
            let run = self.state.runs.iter().rev().find(|r| r["task"] == id);
            let run = run.context("a recorded task without a submission or a run")?;
            let mut last = json!({});
            for key in ["accepted", "failure_class", "provider", "model"] {
                if let Some(value) = run.get(key).filter(|value| !value.is_null()) {
                    last[key] = value.clone();
                }
            }
            return Ok(
                json!({"task_id":id,"state":"retired","submission_accepted":null,
                "last_run":last,"details_command":"history",
                "meaning":"This task is no longer active and nothing was submitted for it. last_run is its latest provider call."}),
            );
        };
        Ok(
            json!({"task_id":id,"stage":entry["stage"],"document":entry["document"],
            "state":"retired","submission_accepted":entry["accepted"],
            "reason":entry["reason"],"details_command":"history",
            "meaning":"This task was submitted and is no longer active. Accepted records describe submission acceptance, not current publication approval."}),
        )
    }

    /// The assignment of `task` to the custom agent it names: the agent, the
    /// actor that agent instance submits as, and the prompt the parent passes
    /// to it as it is, which holds all the agent needs to run the task.
    pub(super) fn handoff(&self, task: &Task, binary: &Path) -> Result<Value> {
        ensure!(
            matches!(task.state, TaskState::Pending | TaskState::Failed),
            "only pending or failed tasks can be assigned"
        );
        let repository = self
            .store
            .root
            .ancestors()
            .nth(4)
            .context("missing repository root")?;
        let working = std::env::current_dir()?;
        // The root as the agent gives it from the working directory.
        let root = if crate::data::plain(&working) == crate::data::plain(repository) {
            ".".to_owned()
        } else {
            word(&repository.display().to_string())
        };
        let mut assignment = self.summary(task);
        let members = assignment.as_object_mut().unwrap();
        members.remove("read");
        members.remove("independent_review_required");
        let agent = if task.stage.is_review() {
            "arp4-reviewer"
        } else {
            "arp4-worker"
        };
        let task_ref = self.short_id(task);
        let actor = format!("{agent}-{task_ref}");
        let subject = match &task.document {
            Some(document) => format!("{}, {document}", json!(task.stage).as_str().unwrap_or("")),
            None => json!(task.stage).as_str().unwrap_or("").to_owned(),
        };
        let review = if task.stage.is_review() {
            "\nYou review independently: you took no part in making what you review."
        } else {
            ""
        };
        let (exe, quoted) = executable_word(binary, &working);
        let powershell = if quoted {
            format!(" (PowerShell: & {exe} ...)")
        } else {
            String::new()
        };
        let prompt = format!(
            "ARP workflow task {task_ref} ({subject}). actor: {actor}{review}\ncwd: {cwd}\nprefix: {exe} spec workflow --root {root} --run-id {run}\nfirst: <prefix> read --task {task_ref} --max-bytes 12000\nEvery command is <prefix> <subcommand> ... in cwd{powershell}. Report only 完了, or 中断 and a blocker absent from CLI records.",
            cwd = working.display(),
            run = self.run_id(),
        );
        members.insert("agent".into(), json!(agent));
        members.insert("actor".into(), json!(actor));
        members.insert("prompt".into(), json!(prompt));
        Ok(assignment)
    }

    pub(super) fn receipt(&self, id: &str) -> Result<Value> {
        let id = self.recorded_task_id(id)?;
        let task = self.state.tasks.iter().find(|t| t.id == id);
        let latest = self
            .state
            .submissions
            .iter()
            .rev()
            .find(|s| s["task"] == id);
        let mut receipt = json!({
            "task_id":id,
            "stage":task.map(|t| json!(t.stage)).or_else(|| latest.map(|s| s["stage"].clone())),
            "state":task.map(|t| json!(t.state)).unwrap_or(json!("retired")),
            "submission_accepted":latest.map(|s| &s["accepted"]),
            "submission":self.state.submissions.iter().filter(|s| s["task"] == id).count(),
            "actor":latest.map(|s| &s["actor"]),
            "origin":latest.map(|s| &s["origin"]),
            "workflow_status":self.state.status,
            "meaning":"Latest recorded submission only; null means not submitted. Acceptance does not establish semantic correctness or publication approval. error is why the latest reply or provider call was not accepted."
        });
        // Why the task is not accepted: what it was last refused or failed
        // with, or for a retired task what its last submission was.
        let refused = latest.filter(|entry| entry["accepted"] == false);
        let mut error = match task {
            Some(task) if !task.diagnostics.is_null() => task.diagnostics.clone(),
            Some(_) => Value::Null,
            None => refused.map_or(Value::Null, recorded_error),
        };
        if let Some(diagnostics) = error.get_mut("diagnostics").and_then(Value::as_array_mut)
            && diagnostics.len() > RECEIPT_DIAGNOSTICS
        {
            let omitted = diagnostics.len() - RECEIPT_DIAGNOSTICS;
            diagnostics.truncate(RECEIPT_DIAGNOSTICS);
            error["diagnostics_omitted"] = json!(omitted);
        }
        if !error.is_null() {
            receipt["error"] = error;
        }
        let failure = match task {
            Some(task) => json!(task.failure_class),
            None if latest.is_none() => self
                .state
                .runs
                .iter()
                .rev()
                .find(|run| run["task"] == id)
                .map_or(Value::Null, |run| run["failure_class"].clone()),
            None => Value::Null,
        };
        if !failure.is_null() {
            receipt["failure_class"] = failure;
        }
        Ok(receipt)
    }

    /// What `next` returns: enough to pick the task and start reading. The usage
    /// guidance is repeated only by `inspect`, once per task.
    pub(super) fn summary(&self, task: &Task) -> Value {
        let task_ref = self.short_id(task);
        let mut summary = json!({"task_ref":task_ref,"stage":task.stage,"state":task.state,
            "read":{"command":"read","task":task_ref},
            "independent_review_required":task.stage.is_review()});
        // Cross-document stages (link, global review) have no document.
        if !task.document.is_none() {
            summary["document"] = json!(task.document);
        }
        summary
    }

    pub(super) fn brief(&self, task: &Task) -> Result<Value> {
        let mut brief = self.summary(task);
        brief["task_id"] = json!(task.id);
        brief["working_root"] = json!(self.working_dir());
        brief["configuration"] = json!(
            "Keep the same repository --root, --run-id and working directory for every command, including delegated agents. Configuration is .arp/config.yml."
        );
        brief["sections"] = json!(SECTIONS.map(|key| format!("/{key}")));
        let data = self.interactive_data(task, Reader::Returning(None))?;
        let format = crate::project::agent_read_format(&self.store.root)?;
        brief["agent_read_format"] = json!(format);
        brief["section_bytes"] = json!(
            SECTIONS
                .iter()
                .map(|key| Ok((format!("/{key}"), format.encode(&data[key])?.len() + 1)))
                .collect::<Result<BTreeMap<_, _>>>()?
        );
        brief["cli_usage"] = json!(
            "Start with read --task ID --max-bytes 12000 without --pointer and read output directly. Append page.next_command.bash or .powershell to the same executable and workflow root/run-id prefix until page.complete. Do not create display-processing files/scripts or slice output. --max-bytes sets the response byte budget in the configured TOON or JSON format (4096..48000, default 48000); A larger budget may be selected at offset 0 only after verifying that this host displays it completely; choose a smaller budget if the host truncates or spills output. A revision mismatch requires restarting at offset 0. A truncated or spilled response is not a completed read; restart with a smaller budget. Entries contain actual values; pointers label locations, not retrieval instructions. Array chunks carry zero-based array_offset and array_total; long strings carry string_offset and string_total_bytes in UTF-8 bytes. Do not explore child pointers or truncate reading material. Optional --pointer selects a subtree for targeted inspection (omit the leading slash in Git Bash). Instructions end with a contract reference: a reader that has read that contract in full in the same session may pass --known-contract REF on a later task to receive a short marker in place of identical instructions and reply_schema. No --full. Lock contention waits up to 30 seconds inside the CLI."
        );
        brief["workflow"] = json!(
            "Read all pages of read --task ID directly in the configured TOON (default) or JSON format; do not open internal JSON objects instead: instructions, packet, context, scope, reply_schema, module_vocabulary, references, previous_error, previous_reply, draft and reply_template are included. Source rows use sources.columns order and sources.tables metadata. Submit semantic JSON with validate-reply/submit --reply FILE or --reply - (UTF-8 stdin). After rejection read draft and diagnostics; submit only changed fields using draft.revision and draft.schema. The CLI merges and revalidates the whole reply. Use submit --reason-file FILE for UTF-8 reasons containing quotes, JSON fragments or newlines; --reason is for short inline text and cannot be combined with --reason-file. No helper scripts or manual merging. A template is incomplete, not a completed review."
        );
        Ok(brief)
    }

    /// The instructions and reply schema of a task, and the reference naming
    /// exactly that pair. Tasks of one stage usually share it.
    fn contract(&self, task: &Task) -> Result<(String, Value, String)> {
        // The protocol for the material this task holds: its packet.
        let material = |revision: bool| -> Result<crate::semantic::Material> {
            Ok(if task.packet.is_some() {
                crate::semantic::Material::of(&self.artifact(&task.packet)?, revision)
            } else {
                crate::semantic::Material::EVERY
            })
        };
        let instructions = match task.stage {
            Stage::Extract => format!(
                "{}\nWhen scope is present, extract scope.sources only; scope.context is context, not a target; sources.tables merges and structure cover only their cells and the headers they name, and omitted_cells counts element cells left out. If context is insufficient return only packet, document, request_tables (sources.tables indexes), reason. Keep local keys; the CLI namespaces partitions. In modules, define new slugs only (or use an empty object); the CLI fills registered names for referenced slugs from module_vocabulary. Explicit conflicting names and undefined slugs are rejected.",
                crate::semantic::guidance_for(material(false)?)
            ),
            Stage::Link => linking::instructions().to_owned(),
            Stage::Repair => patch::instructions(),
            Stage::Restructure => format!(
                "{}\n{}",
                restructure::instructions(),
                crate::semantic::guidance_for(material(true)?)
            ),
            Stage::Review | Stage::GlobalReview => crate::semantic::REVIEW_PROMPT.to_owned(),
        };
        let instructions = if task.incremental == Some(true) {
            format!(
                "{instructions}\nThis is incremental extraction: read context.previous_items and context.reserved_keys. Re-extract the entire owned scope from current sources, preserving keys only for retained claims. Previous items are not authoritative facts. Do not reuse reserved keys. Omit relationships for the linking stage; retained items are merged by the CLI."
            )
        } else {
            instructions
        };
        let instructions = if self.references()?.is_empty() {
            instructions
        } else {
            format!("{instructions}\n{REFERENCE_GUIDANCE}")
        };
        let instructions = format!(
            "{instructions}\nIdentity fields use workflow-local references. Copy them unchanged from this task; never calculate hashes or reuse references from another run."
        );
        let schema = crate::semantic_contract::workflow_reply_schema(self.reply_schema(task));
        let reference = hash(&encode(&json!([instructions, schema])))[..12].to_owned();
        Ok((instructions, schema, reference))
    }

    /// The task as an agent reads it.
    pub(super) fn interactive_data(&self, task: &Task, reader: Reader<'_>) -> Result<Value> {
        let mut packet = if task.packet.is_some() {
            self.artifact(&task.packet)?
        } else {
            Value::Null
        };
        let mut context = if task.context.is_some() {
            self.artifact(&task.context)?
        } else {
            Value::Null
        };
        let stage = task.stage;
        if stage.is_review() {
            packet = confirmation::delivery(&packet, &context["confirmation"])?;
            // Rationale/provenance is stored by the CLI, not re-read as if it
            // were fresh audit work. Source lists explain the inherited scope.
            if let Some(carried) = context
                .pointer_mut("/confirmation/carried_audits")
                .and_then(Value::as_array_mut)
            {
                for audit in carried {
                    audit.as_object_mut().unwrap().remove("rationale");
                }
            }
        }
        self.name_sources(&mut context)?;
        // Persisted packets remain complete for validation and context expansion.
        // Each piece of evidence has one owner in the agent-facing view.
        if stage == Stage::Repair {
            packet = json!({"packet":packet["packet"],"document":packet["document"]});
        }
        if stage == Stage::Link {
            context = Value::Null;
        }
        let mut scope = if task.scope.is_some() {
            self.artifact(&task.scope)?
        } else {
            Value::Null
        };
        self.name_sources(&mut scope)?;
        let references = self.references()?;
        let (instructions, schema, contract) = self.contract(task)?;
        let (instructions, schema) = match reader {
            Reader::Once => (instructions, schema),
            Reader::Returning(Some(known)) if known == contract => (
                format!(
                    "Unchanged: these instructions are contract {contract}, which you read in full earlier in this session and which still applies to this task. If you did not read it yourself, read again without --known-contract."
                ),
                json!(format!(
                    "Unchanged: the reply schema of contract {contract}, which you read in full earlier in this session."
                )),
            ),
            Reader::Returning(_) => (
                format!(
                    "{instructions}\nContract {contract}: after reading every page of this task, you may add --known-contract {contract} to read on a later task in this same session; instructions and reply_schema identical to these are then replaced by a short marker. Stages have different contracts: repeat the option for each one you have read. Do not pass a reference you did not read yourself or received from another agent."
                ),
                schema,
            ),
        };
        Ok(
            json!({"instructions":instructions,"packet":self.compact_payload(packet)?,"context":self.compact_payload(context)?,"scope":self.compact_payload(scope)?,
            "reply_schema":schema,"module_vocabulary":self.module_vocabulary()?,"references":references,
            "previous_error":if task.diagnostics.is_null() { json!(task.error) } else { task.diagnostics.clone() },"previous_reply":if task.rejected_reply.is_some() {self.compact_payload(self.artifact(&task.rejected_reply)?)?} else {Value::Null},
            "draft":self.draft_info(task)?,"reply_template":self.compact_payload(self.template(task)?)?}),
        )
    }

    /// The unfilled reply: fields the CLI already knows carry their values, work
    /// fields are empty. An empty array or object here is never a valid answer.
    fn template(&self, task: &Task) -> Result<Value> {
        let artifact = |digest: &Option<String>| -> Result<Value> {
            if digest.is_some() {
                self.artifact(digest)
            } else {
                Ok(Value::Null)
            }
        };
        Ok(match task.stage {
            Stage::Extract => {
                let packet = artifact(&task.packet)?;
                json!({"packet":packet["packet"],"document":packet["document"],"modules":{},"items":[],"exclusions":[],"open_issues":[]})
            }
            Stage::Link => {
                json!({"packet":artifact(&task.packet)?["packet"],"links":[],"open_issues":[]})
            }
            Stage::Repair => json!({"base":artifact(&task.scope)?["base"],"changes":[]}),
            Stage::Restructure => {
                json!({"bases":artifact(&task.context)?["bases"],"edits":[],"mapping":[]})
            }
            Stage::Review | Stage::GlobalReview => {
                let packet = artifact(&task.packet)?;
                let mut reply = json!({"packet":packet["packet"],"document":packet["document"],"audits":[],"findings":[]});
                for key in ["sheet", "scope"] {
                    if let Some(value) = packet.get(key) {
                        reply[key] = value.clone();
                    }
                }
                reply
            }
        })
    }

    /// Fill the CLI-known fields (packet fingerprint, document, review sheet/scope,
    /// repair base, restructure bases) a reply left out, so agents need not copy
    /// references. Supplied references are resolved before validation; work fields such as
    /// items or links are never defaulted. What a review's packet leaves null, as a global
    /// review its document, is null in the reply too, whose contract requires it.
    pub(super) fn complete_reply(&self, task: &Task, reply: Value) -> Result<Value> {
        let reply = self.expand_draft(task, reply)?;
        let reply = self.expand_transport_reply(task, reply)?;
        let Value::Object(mut fields) = reply else {
            return Ok(reply);
        };
        for (key, value) in obj(&self.template(task)?)? {
            let empty = value.as_array().is_some_and(Vec::is_empty)
                || value.as_object().is_some_and(Map::is_empty);
            let known = !empty && (!value.is_null() || task.stage.is_review());
            if known && !fields.contains_key(key) {
                fields.insert(key.clone(), value.clone());
            }
        }
        if task.stage == Stage::Extract {
            name_modules(&mut fields, &self.module_vocabulary()?);
        }
        Ok(Value::Object(fields))
    }

    pub(super) fn read_section(&self, task: &Task, read: &Read<'_>) -> Result<Value> {
        let &Read {
            pointer,
            offset,
            limit,
            max_bytes,
            revision,
            known,
        } = read;
        // A reference to another contract changes nothing: the task is read in full.
        let known = if known.is_empty() {
            None
        } else {
            let contract = self.contract(task)?.2;
            known
                .iter()
                .map(String::as_str)
                .find(|known| *known == contract)
        };
        // Slash-free section names survive Git Bash's native argument conversion.
        let normalized = if pointer.is_empty() || pointer.starts_with('/') {
            pointer.to_owned()
        } else {
            format!("/{pointer}")
        };
        let pointer = normalized.as_str();
        let options = super::paging::ReadOptions {
            format: crate::project::agent_read_format(&self.store.root)?,
            pointer,
            offset,
            limit,
            max_bytes,
            revision,
        };
        super::paging::check_options(limit, max_bytes)?;
        let task_ref = self.short_id(task);
        let cache = super::read_cache::ReadCache::new(
            &self.store.root,
            &task.id,
            self.read_key(task, &options, known)?,
        );
        if let Some(index) = cache.load() {
            let mut missing = false;
            let page = super::paging::select(
                &task_ref,
                &index.view,
                |range| cache.fetch(&index, range).inspect_err(|_| missing = true),
                &options,
            );
            // A layout another reader is replacing is laid out again.
            if !missing {
                return page.map(|page| continue_known(page, known));
            }
        }
        let data = self.interactive_data(task, Reader::Returning(known))?;
        let layout = super::paging::layout(&data, &SECTIONS, &options)?;
        let open: BTreeSet<&str> = self
            .state
            .tasks
            .iter()
            .filter(|t| t.state != TaskState::Complete || t.id == task.id)
            .map(|t| t.id.as_str())
            .collect();
        // An unwritable cache only costs the next page a new layout.
        let _ = cache
            .store(&layout)
            .and_then(|()| super::read_cache::prune(&self.store.root, &open));
        super::paging::select(
            &task_ref,
            &layout.view,
            |range| Ok(layout.fragments[range].to_vec()),
            &options,
        )
        .map(|page| continue_known(page, known))
    }

    /// Everything the task view is built from (see `interactive_data`), the page
    /// shape, and this executable, whose prompts and schemas are part of the view.
    fn read_key(
        &self,
        task: &Task,
        options: &super::paging::ReadOptions<'_>,
        known: Option<&str>,
    ) -> Result<String> {
        let completed: Vec<_> = self
            .state
            .tasks
            .iter()
            .filter(|t| t.stage == Stage::Extract && t.state == TaskState::Complete)
            .map(|t| &t.reply)
            .collect();
        let executable = std::env::current_exe()?.metadata()?;
        let modified = executable
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            .to_string();
        Ok(hash(&encode(&json!([
            task,
            self.state.modules,
            self.state.replies,
            completed,
            self.state.references,
            self.state.transport_refs,
            options.pointer,
            options.max_bytes,
            options.format,
            known,
            env!("CARGO_PKG_VERSION"),
            executable.len(),
            modified,
        ]))))
    }
}

/// Defines in an extraction reply the modules its items refer to that
/// `vocabulary` names. Registered names are mechanical metadata: explicit
/// definitions stay, so that conflicting names still reach validation, and a
/// new module is never guessed.
pub(super) fn name_modules(fields: &mut Map<String, Value>, vocabulary: &Value) {
    let referenced: Vec<String> = fields
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item["classification"]["module"].as_str().map(str::to_owned))
        .collect();
    if let Some(modules) = fields.get_mut("modules").and_then(Value::as_object_mut) {
        for slug in referenced {
            if let Some(name) = vocabulary.get(&slug) {
                modules.entry(slug).or_insert_with(|| name.clone());
            }
        }
    }
}

/// Who a task is laid out for.
#[derive(Clone, Copy)]
pub(super) enum Reader<'a> {
    /// A provider run: one task, read once, with no command line to come back to.
    Once,
    /// An agent using `read`, which may go on to other tasks. It is told this
    /// task's contract reference; when the reference it says it has already read
    /// in full is that one, the instructions and reply schema are a marker
    /// instead of a second copy.
    Returning(Option<&'a str>),
}

/// What `read` was asked for, as given on the command line.
pub(super) struct Read<'a> {
    pub pointer: &'a str,
    pub offset: usize,
    pub limit: usize,
    pub max_bytes: usize,
    pub revision: Option<&'a str>,
    /// The contract references the reader says it has read in full.
    pub known: &'a [String],
}

/// The next page of a read that omitted a known contract omits it too.
fn continue_known(mut page: Value, known: Option<&str>) -> Value {
    if let (Some(known), Some(commands)) = (known, page["page"]["next_command"].as_object_mut()) {
        for command in commands.values_mut() {
            *command = json!(format!(
                "{} --known-contract {known}",
                command.as_str().unwrap_or_default()
            ));
        }
    }
    page
}

/// The executable as a command line starts with it, alike in PowerShell and
/// bash: by its path from the working directory when it lies below it, with
/// `/` between names, and without quotes. A host that approves commands by
/// their first word can then approve the executable: VS Code takes `&` for
/// the first word of `& "…"`, and the rule it saves matches no command. A
/// path holding a character either shell reads otherwise is quoted, which
/// PowerShell runs only behind `&`; the second value tells which.
fn executable_word(binary: &Path, working: &Path) -> (String, bool) {
    let working = crate::data::canonicalize(working).unwrap_or_else(|_| working.to_owned());
    let path = match binary.strip_prefix(&working) {
        Ok(below) => Path::new(".").join(below),
        Err(_) => binary.to_owned(),
    };
    let text = path.display().to_string();
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    };
    let written = word(&text);
    let quoted = written != text;
    (written, quoted)
}

#[cfg(test)]
mod tests {
    use super::executable_word;

    #[test]
    fn the_executable_is_a_bare_path_from_the_working_directory_or_quoted() {
        let temp = tempfile::tempdir().unwrap();
        let working = crate::data::canonicalize(temp.path()).unwrap();
        let below = working.join("tools").join("arp4.exe");
        assert_eq!(
            executable_word(&below, &working),
            ("./tools/arp4.exe".to_owned(), false)
        );
        let elsewhere = working.parent().unwrap().join("bin").join("arp4.exe");
        let (word, quoted) = executable_word(&elsewhere, &working);
        assert!(
            !quoted && !word.contains('\\') && word.ends_with("/bin/arp4.exe"),
            "{word}"
        );
        let spaced = working
            .parent()
            .unwrap()
            .join("Program Files")
            .join("arp4.exe");
        let (word, quoted) = executable_word(&spaced, &working);
        assert!(
            quoted && word.starts_with('"') && word.ends_with("/Program Files/arp4.exe\""),
            "{word}"
        );
    }
}
