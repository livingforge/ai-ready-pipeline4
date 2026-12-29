mod arguments;
mod response;
mod workspace;

use anyhow::{Context, Result, ensure};
use arp4_cli::{
    data::{transaction, *},
    document_source::SlidePosition,
    documents::{
        Adoptions, Axis, Batch, CellRequest, CellSetting, Compared, CopyRequest, DrawingAddRequest,
        DrawingRequest, EditKind, FormatRequest, ImageRequest, Left, ObjectRequest, PictureRequest,
        Position, RecordsRequest, SettingBatch, ShapeRequest, SheetEdit, SlideEdit, SlideEditKind,
        Store, TableRequest, Unwritten, changes_counted, comparison_report, history_report,
        invalid_rule, list_formula, record_proposal, rule_formula, sides_counted, three_way_report,
        typed_date,
    },
    project::DEFAULT_SOURCES,
    suggested::{self, option, suggest, word},
};
mod cli;
mod edit_steps;
mod next_steps;
mod operation_log;
mod script;
mod spec_command;
use cli::*;
use response::{Output, omit_hashes};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::PathBuf,
};

/// The version of the form of the responses, which `doctor` tells.
const RESPONSE_VERSION: u32 = 1;

/// Whether this command holds, or held, the lock of the documents: none
/// other changed them while it did.
static LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Takes the lock of the commands that change the documents of the project
/// at `root`, held until the file is closed, and puts back what such a
/// command killed in the midst of its changes left.
fn documents_lock(root: &std::path::Path) -> Result<fs::File> {
    let lock = arp4_cli::project::lock(
        &under(root, ".arp/rust-documents.lock")?,
        "another document operation is running in this project; retry after it finishes; do not delete the lock file",
    )?;
    let arp = under(root, ".arp")?;
    transaction::settle(&arp)?;
    transaction::sweep(&arp);
    LOCKED.store(true, std::sync::atomic::Ordering::Relaxed);
    Ok(lock)
}
fn run(cli: Cli, export: ExportRequest) -> Result<bool> {
    let output = cli.output;
    ensure!(
        !output.full
            || !matches!(
                &cli.command,
                Command::Spec {
                    command: SpecCommand::Workflow { .. }
                }
            ),
        "workflow does not support --full; use read --task <task_ref>; continue with --offset <page.next_offset> until null"
    );
    match cli.command {
        Command::Spec { command } => return spec_command::execute(command, output),
        Command::Doctor { names } => {
            let mut report = arp4_cli::capabilities();
            report["cli"] = json!({"response_version":RESPONSE_VERSION,"format":"json","max_response_bytes":response::MAX_RESPONSE_BYTES,"default_limit":response::DEFAULT_ITEMS,"max_limit":response::MOST_ITEMS});
            // The prose limitations duplicate the skill text; capabilities stay.
            if !output.full {
                report.as_object_mut().unwrap().remove("limitations");
                let capabilities = report["capabilities"]
                    .as_object_mut()
                    .context("capabilities")?;
                if names.is_empty() {
                    // A capability told in a sentence is read when asked
                    // for: together they are most of the report.
                    let described: Vec<String> = capabilities
                        .iter()
                        .filter(|(_, value)| value.is_string())
                        .map(|(name, _)| name.clone())
                        .collect();
                    capabilities.retain(|_, value| !value.is_string());
                    report["described"] = json!(described);
                    report["detail"] = json!(
                        "Capabilities under described are told in a sentence: doctor <word of the name>... returns them, --full all."
                    );
                } else {
                    let words: Vec<String> = names.iter().map(|name| name.to_lowercase()).collect();
                    capabilities.retain(|name, _| words.iter().any(|word| name.contains(word)));
                    ensure!(
                        !capabilities.is_empty(),
                        "no capability name holds {}; doctor without names lists them",
                        names.join(" or ")
                    );
                }
            }
            output.emit(report, true);
        }
        Command::Skills {
            command:
                SkillCommand::Install {
                    root,
                    agent,
                    custom_agents,
                    shell,
                },
        } => {
            let installed = arp4_cli::skills::install(&root, agent, &custom_agents, shell)?;
            let mut result = installed.report();
            result["state"] = json!(if installed.files == 0 {
                "skipped"
            } else {
                "installed"
            });
            result["root"] = json!(root);
            output.emit(result, true);
        }
        Command::Upgrade { root, apply } => {
            // A command in a folder of the project told to run this one.
            let root = match root {
                Some(root) => root,
                None => {
                    let folder = std::env::current_dir()?;
                    arp4_cli::project::discover(&folder).unwrap_or(folder)
                }
            };
            let synced = arp4_cli::skills::upgrade(&root, apply)?;
            ensure!(
                !synced.hosts.is_empty() || root.join(".arp").is_dir(),
                "neither a project nor installed skills in {}: run upgrade in the folder of the project, or name it with --root",
                root.display()
            );
            // How the documents are kept: moved while no command writes them.
            let stored = {
                let project = arp4_cli::data::canonicalize(&root).unwrap_or_else(|_| root.clone());
                let _lock = if apply && project.join(".arp/config.yml").is_file() {
                    Some(documents_lock(&project)?)
                } else {
                    None
                };
                arp4_cli::upgrade_documents(&project, apply)?
            };
            let changes = synced.changes() || stored != arp4_cli::StoredDocuments::default();
            let mut result = json!({
                "state": match (changes, apply) {
                    (false, _) => "current",
                    (true, false) => "planned",
                    (true, true) => "upgraded",
                },
                "root": root,
                "skills": synced.report(),
            });
            if stored != arp4_cli::StoredDocuments::default() {
                result["documents"] = json!({
                    "extractions_shared": stored.extractions.len(),
                    "pictures_removed": stored.pictures.len(),
                });
            }
            if changes && !apply {
                result["next_actions"] = json!([suggest("upgrade", &[], "--apply")]);
            }
            output.emit(result, true);
        }
        Command::Documents {
            root,
            include_hashes,
            command,
        } => {
            if let DocumentCommand::Schema { kind, pointer } = &command {
                let schemas = arp4_cli::schemas();
                let schema = schemas.get(kind).context("unknown document schema")?;
                // A pointer is taken without its leading slash too: a POSIX
                // shell on Windows rewrites an argument that begins with one
                // into a file path.
                let pointer = pointer
                    .as_deref()
                    .map(|p| format!("/{}", p.trim_start_matches('/')))
                    .filter(|p| p != "/");
                let node = match &pointer {
                    Some(p) => match schema.pointer(p) {
                        Some(node) => node,
                        None => {
                            // The longest part of the pointer that names a
                            // node, and what that node holds.
                            let mut found = "";
                            for (at, _) in p.match_indices('/').skip(1) {
                                if schema.pointer(&p[..at]).is_none() {
                                    break;
                                }
                                found = &p[..at];
                            }
                            let members: Vec<&String> = schema
                                .pointer(found)
                                .and_then(Value::as_object)
                                .map(|node| node.keys().collect())
                                .unwrap_or_default();
                            response::error(
                                "schema_pointer_not_found",
                                &format!("the {kind} contract has no node at {p}"),
                                json!({"pointer":p,"found":found,"members":members,
                                    "hint":"Give the pointer from the contract's root; without its leading slash (properties/<name>) where the shell rewrites one into a file path."}),
                                &output.ignored,
                            );
                            return Ok(false);
                        }
                    },
                    None => schema,
                };
                let result = if output.full || pointer.is_some() {
                    json!({"kind":kind,"pointer":pointer.as_deref().unwrap_or(""),"schema":node})
                } else {
                    let properties = node["properties"].as_object().map(|props| props.iter().map(|(name, property)| {
                        let mut item = json!({"name":name,"required":node["required"].as_array().is_some_and(|a|a.contains(&json!(name)))});
                        // A fixed value or a choice of values is the whole constraint.
                        for key in ["type", "const", "enum"] {
                            if let Some(value) = property.get(key) {
                                item[key] = value.clone();
                            }
                        }
                        item
                    }).collect()).unwrap_or_default();
                    let mut page = output.page(properties);
                    page["kind"] = json!(kind);
                    page["type"] = node["type"].clone();
                    page["detail"] = json!(
                        "Use --pointer properties/<name> for constraints; --full for the complete schema."
                    );
                    page
                };
                output.emit(result, true);
                return Ok(true);
            }
            let root = if let Some(root) = root {
                root
            } else {
                let mut root = std::env::current_dir()?;
                if !matches!(command, DocumentCommand::Init { .. }) {
                    root = match arp4_cli::project::discover(&root) {
                        Ok(found) => found,
                        Err(_) if imports_below_default_sources(&command, &root) => root,
                        Err(error) => return Err(not_initialized(&command, &root, error)),
                    };
                }
                root
            };
            if let DocumentCommand::Init { sources } = &command {
                // Refused before anything is made.
                let known = arp4_cli::data::canonicalize(&root).unwrap_or_else(|_| root.clone());
                arp4_cli::project::sources_folder(&known, sources)?;
                fs::create_dir_all(&root)?;
            }
            let root = arp4_cli::data::project_folder(&root)?;
            // The first import of an original below docs/ initializes the
            // project, as init does with its default sources folder: agents
            // imported first, met the refusal and ran init, which the skill
            // had them run without asking anyway.
            let initialized = !under(&root, ".arp/config.yml")?.is_file()
                && imports_below_default_sources(&command, &root);
            // A root named with --root that holds no project is refused as
            // one found by none, before the lock below makes .arp there.
            if !initialized
                && !matches!(command, DocumentCommand::Init { .. })
                && !under(&root, ".arp/config.yml")?.is_file()
            {
                let error = anyhow::anyhow!(
                    "no .arp/config.yml found in {}; run documents init",
                    root.display()
                );
                return Err(not_initialized(&command, &root, error));
            }
            // Rebuilding the search index writes only a cache, and is not
            // recorded, but two must not run together.
            let mutate = operation_log::changes_documents(&command)
                || matches!(command, DocumentCommand::SearchRefresh { .. });
            let _lock = if mutate {
                Some(documents_lock(&root)?)
            } else {
                None
            };
            // Dropped before the lock: what the command leaves no document
            // naming is removed while no other command writes.
            let _swept = mutate.then(|| UnnamedExtractions(root.clone()));
            if let DocumentCommand::Init { sources } = command {
                Store::init(&root, &sources)?;
                operation_log::project_made(&root);
                response::set_skills_outdated(arp4_cli::skills::outdated(&root));
                output.emit(json!({"state":"initialized","root":root}), true);
                return Ok(true);
            }
            if initialized {
                Store::init(&root, DEFAULT_SOURCES)?;
                operation_log::project_made(&root);
                // No project was there to look in before the command ran:
                // skills left by an earlier build are told now, not by the
                // command after this one.
                response::set_skills_outdated(arp4_cli::skills::outdated(&root));
            }
            let store = match Store::open(&root) {
                // The log tells of the changes made; it needs no document.
                Err(_) if matches!(command, DocumentCommand::Log { .. }) => Store::as_left(&root)?,
                opened => opened?,
            };
            exportable_after(&store, &export)?;
            // These take the adopted document by its ID alone, which the
            // commands they suggest are refused by where it has a proposal.
            if let DocumentCommand::Export { document, .. }
            | DocumentCommand::Apply { document, .. }
            | DocumentCommand::Approve { document, .. } = &command
                && store.holds_both(document)
            {
                suggested::choose(document, "--adopted", cli::takers);
            }
            let result = match command {
                DocumentCommand::Search {
                    query,
                    color,
                    font,
                    size,
                    bold,
                    italic,
                    underline,
                    strike,
                    highlight,
                    fill,
                    places,
                    document,
                    synonyms,
                    profile,
                    revision,
                } => {
                    let search_started = std::time::Instant::now();
                    let marks: Vec<&str> = [
                        ("bold", bold),
                        ("italic", italic),
                        ("underline", underline),
                        ("strike", strike),
                        ("highlight", highlight),
                        ("fill", fill),
                    ]
                    .into_iter()
                    .filter_map(|(mark, on)| on.then_some(mark))
                    .collect();
                    let format = arp4_cli::documents::search::FormatFilter::new(
                        &color,
                        &font,
                        size.as_deref(),
                        &marks,
                    )?;
                    // A format alone searches as one empty query.
                    let query = if query.is_empty() {
                        vec![String::new()]
                    } else {
                        query
                    };
                    let offset = output.offset.unwrap_or(0);
                    let mut batch = store.search_many(
                        &query.iter().map(String::as_str).collect::<Vec<_>>(),
                        arp4_cli::documents::search::SearchOptions {
                            document: document.as_deref(),
                            synonyms: synonyms.as_deref(),
                            offset,
                            limit: if output.full {
                                None
                            } else {
                                let limit = if places {
                                    response::MOST_ITEMS
                                } else {
                                    response::DEFAULT_ITEMS
                                };
                                Some(output.limit.unwrap_or(limit) as usize)
                            },
                            revision: revision.as_deref(),
                            format,
                        },
                    )?;
                    let response_started = std::time::Instant::now();
                    let pager = Output {
                        full: output.full,
                        limit: output.limit,
                        offset: None,
                        ignored: Vec::new(),
                    };
                    let first = &batch.results[0];
                    let summary = search_summary(
                        output.full,
                        first.indexed_documents,
                        first.indexed_at_unix,
                        first.index_refreshed.then_some(first.refreshed_documents),
                    );
                    let failed = first.failed.clone();
                    let mut room = response::PAGE_BYTES;
                    let (result, mut ok) = loop {
                        let mut responses = Vec::with_capacity(query.len());
                        let mut tables = response::SearchTables::default();
                        let mut ok = true;
                        let shown = |items: &mut Vec<Value>| {
                            for item in items {
                                strip_search_hashes(item);
                                if output.full {
                                    round_search_score(item);
                                    lift_search_document(item);
                                } else {
                                    compact_search_item(item);
                                    lift_search_document(item);
                                    compact_search_state(item);
                                    *item = response::fit_search_item(item.take());
                                }
                                compact_table_columns(item);
                            }
                        };
                        // What the queries before left of the room.
                        let mut left = room;
                        let mut altered = serde_json::Map::new();
                        let hits = if places { "places" } else { "items" };
                        for (n, (text, found)) in query.iter().zip(&mut batch.results).enumerate() {
                            let mut listed = |items: &[Value], terms: &[Vec<String>]| {
                                let page = arp4_cli::documents::search::places(
                                    items,
                                    terms,
                                    left / (query.len() - n),
                                    |item| altered_bytes(item, &altered),
                                );
                                left = left.saturating_sub(page.bytes);
                                list_altered_documents(&items[..page.returned], &mut altered);
                                page
                            };
                            let mut result = if places {
                                let page = listed(&found.items, &found.query_terms);
                                json!({"places":page.places,"page":{"returned":page.returned}})
                            } else {
                                let mut items = std::mem::take(&mut found.items);
                                shown(&mut items);
                                pager.page_search(items, &mut tables)
                            };
                            let returned = result["page"]["returned"].as_u64().unwrap() as usize;
                            result["page"]["total"] = json!(found.total);
                            result["page"]["offset"] = json!(offset);
                            result["page"]["next_offset"] =
                                if offset.saturating_add(returned) < found.total {
                                    json!(offset + returned)
                                } else {
                                    Value::Null
                                };
                            result["revision"] = json!(found.revision);
                            if let Some(near) = &mut found.near {
                                let held = if places {
                                    // What holds a part is shown at the part.
                                    let parts: Vec<Vec<String>> = near
                                        .parts
                                        .iter()
                                        .map(|(part, _)| vec![part.clone()])
                                        .collect();
                                    listed(&near.items, &parts).places
                                } else {
                                    shown(&mut near.items);
                                    pager.page_search(std::mem::take(&mut near.items), &mut tables)
                                        ["items"]
                                        .take()
                                };
                                let parts: Vec<Value> = near
                                    .parts
                                    .iter()
                                    .map(|(text, hits)| json!({"text":text,"hits":hits}))
                                    .collect();
                                result["near"] = json!({
                                    "detail": if places {
                                        "No passage holds the whole query. parts: each part of it searched alone. places: the first passages holding some part, not hits."
                                    } else {
                                        "No passage holds the whole query. parts: each part of it searched alone. items: the first passages holding some part, not hits; near.parts names the parts each holds."
                                    },
                                    "parts": parts,
                                });
                                result["near"][hits] = held;
                            }
                            if let Some(similar) = &mut found.similar {
                                let held = if places {
                                    listed(&similar.items, &[]).places
                                } else {
                                    shown(&mut similar.items);
                                    pager.page_search(
                                        std::mem::take(&mut similar.items),
                                        &mut tables,
                                    )["items"]
                                        .take()
                                };
                                result["similar"] = json!({
                                    "detail": if places {
                                        "No passage holds the query. places: the passages nearest it in meaning, not hits. There are some for any query, also when the documents say nothing of it: read them before taking one as the answer."
                                    } else {
                                        "No passage holds the query. items: the passages nearest it in meaning, not hits; similarity tells how near (1 at most). There are some for any query, also when the documents say nothing of it: read them before taking one as the answer."
                                    },
                                });
                                result["similar"][hits] = held;
                            }
                            if output.full {
                                result["query_terms"] = json!(found.query_terms);
                            }
                            let query_ok = found.failed.is_empty();
                            ok &= query_ok;
                            if query.len() > 1 {
                                result["query"] = json!(text);
                                result["ok"] = json!(query_ok);
                            } else {
                                result["summary"] = summary.clone();
                                result["failed"] = json!(failed);
                                result["scope"] = json!("adopted_extraction");
                                if !query_ok {
                                    result["error"] = json!({"code":"partial_search","message":"Invalid documents were excluded; see failed."});
                                }
                            }
                            responses.push(result);
                        }
                        let (mut documents, tables) = tables.into_values();
                        // Hits in several versions of a document do not tell which
                        // came first.
                        let named: Vec<String> = if places {
                            altered.keys().cloned().collect()
                        } else {
                            documents
                                .as_object()
                                .into_iter()
                                .flat_map(|documents| documents.values())
                                .filter_map(|document| document["document_id"].as_str())
                                .map(str::to_owned)
                                .collect()
                        };
                        if places {
                            // The places name their documents; what is told apart
                            // is what is not as it is for a document in order.
                            altered.retain(|_, state| !state.is_null());
                            documents = Value::Object(altered);
                        }
                        let history = store.version_histories(&named, 2)?;
                        let mut result = if query.len() == 1 {
                            let mut result = responses.pop().unwrap();
                            result["documents"] = documents;
                            result["tables"] = tables;
                            result
                        } else {
                            let mut result = json!({"queries": responses, "documents": documents,
                            "tables": tables,
                            "revision": batch.revision, "scope": "adopted_extraction",
                            "summary":summary, "failed":failed});
                            if !ok {
                                result["error"] = json!({"code":"partial_search","message":"Invalid documents were excluded; see failed."});
                            }
                            result
                        };
                        if let Some(history) = history {
                            result["version_history"] = history;
                        }
                        if places {
                            let object = result.as_object_mut().expect("search result");
                            object.remove("tables");
                            if object["documents"]
                                .as_object()
                                .is_some_and(|d| d.is_empty())
                            {
                                object.remove("documents");
                            } else if object["documents"]
                                .as_object()
                                .into_iter()
                                .flat_map(|documents| documents.values())
                                .any(|state| state[DIFFERS] == json!(true))
                            {
                                object.insert("detail".into(), json!(DIFFERS_DETAIL));
                            }
                        }
                        if !places {
                            break (result, ok);
                        }
                        // Places shown again in less room until the reply fits,
                        // so that each page tells the hits it holds; one hit of
                        // each query is the least.
                        let over = output.over(&result);
                        if over == 0 || (room == 0 && query.len() == 1) {
                            break (result, ok);
                        }
                        if room == 0 {
                            break (response::search_too_large(), false);
                        }
                        room = room.saturating_sub(over.max(room / 4));
                    };
                    if query.len() > 1 && !places {
                        match output.fit_search_batch(result) {
                            Ok(result) => output.emit(result, ok),
                            Err(error) => {
                                output.emit(error, false);
                                ok = false;
                            }
                        }
                    } else {
                        output.emit(result, ok);
                    }
                    batch.timings.response += response_started.elapsed();
                    if profile {
                        eprintln!("{}", batch.timings.report(search_started.elapsed()));
                    }
                    return Ok(ok);
                }
                DocumentCommand::SearchFormats { document } => {
                    let inventory = store.search_formats(document.as_deref())?;
                    let ok = inventory.failed.is_empty();
                    let mut result = output.page(inventory.items);
                    result["summary"] = search_summary(
                        output.full,
                        inventory.indexed_documents,
                        inventory.indexed_at_unix,
                        inventory.refreshed,
                    );
                    result["failed"] = json!(inventory.failed);
                    result["scope"] = json!("adopted_extraction");
                    if !ok {
                        result["error"] = json!({"code":"partial_search","message":"Invalid documents were excluded; see failed."});
                    }
                    output.emit(result, ok);
                    return Ok(ok);
                }
                DocumentCommand::LinkCheck { document, all } => {
                    let (summary, items) = store.link_check(document.as_deref(), all)?;
                    let mut result = output.page(items);
                    for (key, value) in summary.as_object().unwrap() {
                        result[key] = value.clone();
                    }
                    output.emit(result, true);
                    return Ok(true);
                }
                DocumentCommand::SearchRefresh { rebuild } => {
                    let refreshed = store.refresh_search_index(rebuild)?;
                    let ok = refreshed.failed.is_empty();
                    output.emit(json!({
                        "state":"indexed",
                        "indexed_documents":refreshed.indexed_documents,
                        "refreshed_documents":refreshed.refreshed_documents,
                        "failed_documents":refreshed.failed.len(),
                        "indexed_at_unix":refreshed.indexed_at_unix,
                        "failed":refreshed.failed,
                        "detail":"Every byte was checked. A search refreshes this index itself when files are added or removed or change size or modification time; run search-refresh after a change that keeps both."
                    }), ok);
                    return Ok(ok);
                }
                DocumentCommand::Apply {
                    document,
                    reviewer,
                    reason,
                    layout_reviewed,
                    form_differences_accepted,
                } => {
                    // The reviewer the export recorded looked at it: agents
                    // left --reviewer out of apply, and were refused.
                    let reviewer = match reviewer {
                        Some(reviewer) => reviewer,
                        None => store.reviewer(&document)?.unwrap_or_default(),
                    };
                    operation_log::run_for(Some(&reviewer));
                    let mut result = store.apply(
                        &document,
                        &reviewer,
                        &reason,
                        layout_reviewed,
                        form_differences_accepted,
                    )?;
                    result["reviewer"] = json!(reviewer);
                    // What apply extracted again is adopted with it: nobody
                    // formed it, and it holds what the original now holds.
                    if result["state"] == "ready_to_adopt" {
                        match store.adopt(&document) {
                            Ok(adopted) => {
                                result["state"] = json!("adopted");
                                result["proposal"] = Value::Null;
                                if adopted["review"] == "kept" {
                                    result["review"] = json!("kept");
                                }
                            }
                            Err(error) => {
                                result["adoption"] = json!(format!(
                                    "the original was written and extracted again, but the extraction was not adopted: {}; adopt it with documents adopt once that is resolved",
                                    arp4_cli::data::reason(&error)
                                ));
                            }
                        }
                    }
                    if result["proposal"].is_null() {
                        result.as_object_mut().unwrap().remove("proposal");
                    } else {
                        result["proposal"] = relative(&root, &result["proposal"])?;
                    }
                    if !output.full {
                        summarize_carried(&mut result["structure"]);
                        summarize_export(&mut result["report"], include_hashes)?;
                        for key in ["written", "document_id", "schema_version"] {
                            result["report"].as_object_mut().unwrap().remove(key);
                        }
                    }
                    result
                }
                DocumentCommand::Values {
                    document,
                    proposal,
                    adopted,
                    input,
                    dry_run,
                } => {
                    let (id, proposal) = (
                        document.as_str(),
                        store.names_proposal(&document, proposal, adopted)?,
                    );
                    let request = request_file(&input)?;
                    operation_log::run_for(request["actor"].as_str());
                    let mut result = store.edit_values(id, proposal, &request, dry_run)?;
                    // The request gave each edit's before, and it was checked.
                    if !output.full
                        && let Some(edits) = result
                            .pointer_mut("/written/edits")
                            .and_then(Value::as_array_mut)
                    {
                        for edit in edits {
                            edit.as_object_mut().map(|edit| edit.remove("before"));
                        }
                    }
                    edit_report(&store, id, proposal, result, include_hashes)?
                }
                DocumentCommand::Log {
                    document,
                    outcome,
                    session,
                    since,
                    summary,
                } => {
                    let document = document.map(|document| store.id_named(&document));
                    let (records, failed) = operation_log::records(
                        &store.root,
                        &operation_log::Filter {
                            document: document.as_deref(),
                            outcomes: &outcome,
                            session: session.as_deref(),
                            since: since.as_deref(),
                        },
                    )?;
                    let mut result = if summary {
                        operation_log::summary(&records)
                    } else {
                        output.page(records)
                    };
                    if let Some(document) = document {
                        result["document_id"] = json!(document);
                    }
                    if !failed.is_empty() {
                        result["failed"] = json!(failed);
                    }
                    result
                }
                DocumentCommand::Operations { command } => match command {
                    OperationCommand::List {
                        document,
                        proposal,
                        adopted,
                    } => {
                        let (id, proposal) = (
                            document.as_str(),
                            store.names_proposal(&document, proposal, adopted)?,
                        );
                        let operations = store.operations(id, proposal)?;
                        let mut result = output.page(operations);
                        result["document_id"] = json!(id);
                        if proposal {
                            result["proposal"] = json!(true);
                        }
                        result
                    }
                    OperationCommand::Remove {
                        document,
                        proposal,
                        adopted,
                        id,
                        operation,
                        base,
                        dry_run,
                    } => {
                        let id = id.or(operation).expect("clap requires one of them");
                        let (document, proposal) = (
                            document.as_str(),
                            store.names_proposal(&document, proposal, adopted)?,
                        );
                        let result = store.remove_operation(
                            document,
                            proposal,
                            &id,
                            base.as_deref(),
                            dry_run,
                        )?;
                        edit_report(&store, document, proposal, result, include_hashes)?
                    }
                },
                DocumentCommand::Render {
                    document,
                    candidate,
                    out,
                    sheet,
                    range,
                    rows,
                    page,
                    timeout,
                } => {
                    let mut result = store.render_candidate(
                        &document,
                        &candidate,
                        &out,
                        arp4_cli::documents::RenderPlace {
                            sheet: sheet.as_deref(),
                            range: range.as_deref(),
                            rows: rows.as_deref(),
                            page,
                        },
                        timeout,
                    )?;
                    omit_hashes(&mut result, &["output_sha256"], include_hashes);
                    result
                }
                DocumentCommand::Import {
                    source,
                    force,
                    password_stdin,
                    adopt,
                } => {
                    ensure!(
                        !password_stdin
                            || store.protected_originals()?
                                == arp4_cli::project::ProtectedOriginals::Unprotect,
                        "import does not remove the protection of originals unless protected_originals of .arp/config.yml is unprotect; with the user's approval, remove it with documents unprotect <original> --approved-by <user> --password-stdin, then import"
                    );
                    let unprotection = arp4_cli::documents::Unprotection::new(if password_stdin {
                        passwords(std::io::stdin().lock())?
                    } else {
                        vec![]
                    });
                    let (path, scope) = store.resolve(&source)?;
                    if path.is_dir() {
                        let mut result = store.import_folder(&source, force, &unprotection)?;
                        let mut proposals = !array(&result["imported"])?.is_empty();
                        let mut state = "unchanged";
                        let ids = |list: &Value| -> Result<Vec<String>> {
                            Ok(serde_json::from_value(list.clone())?)
                        };
                        // The proposals of this import and those an earlier
                        // one left.
                        let imported = ids(&result["imported"])?;
                        let pending = ids(&result["pending_proposals"])?;
                        let mut next: Vec<String> = vec![];
                        for moved in array(&result["moved"]).into_iter().flatten() {
                            let (from, to) = (string(&moved["from"])?, string(&moved["to"])?);
                            let command = Store::move_records(from, to);
                            if next.len() < MOVES_SUGGESTED && !next.contains(&command) {
                                next.push(command);
                            }
                        }
                        // The proposals nobody forms are adopted as extracted,
                        // to read, edit and write back.
                        // Those whose adopted document keeps work are not
                        // taken by it: what changes is shown first.
                        if !adopt {
                            let mut kept = vec![];
                            let mut lost = vec![];
                            for id in &imported {
                                if store.kept_from_proposal(id)?.is_some() {
                                    let (commands, why) = store.seen_first(id)?;
                                    kept.push(commands);
                                    lost.extend(why);
                                }
                            }
                            for id in &pending {
                                if store.pending_step(id)?.0.is_some() {
                                    let (commands, why) = store.seen_first(id)?;
                                    kept.push(commands);
                                    lost.extend(why);
                                }
                            }
                            // Commands that lose work are not given bare.
                            if let Some(first) = lost.first() {
                                let detail = match lost.len() {
                                    1 => first.clone(),
                                    all => format!(
                                        "{first} So it is with {} more of the documents next_actions names.",
                                        all - 1
                                    ),
                                };
                                add_detail(&mut result, &detail);
                            }
                            if kept.len() < imported.len() + pending.len() {
                                next.push(if scope.is_empty() {
                                    suggest("documents adopt", &[], "--all")
                                } else {
                                    suggest("documents adopt", &[&scope], "")
                                });
                            }
                            next.extend(kept.into_iter().flatten());
                        } else {
                            let mut adopted = Adoptions::default();
                            let mut not_adopted = vec![];
                            let mut failed = array(&result["failed"])?.clone();
                            let mut taken: Vec<_> = imported
                                .iter()
                                .cloned()
                                .zip(store.adopt_imports(&imported)?)
                                .collect();
                            let mut waiting = vec![];
                            for (id, adoption) in
                                pending.iter().zip(store.adopt_pendings(&pending)?)
                            {
                                let adoption = adoption.and_then(|adoption| {
                                    Ok(match adoption {
                                        Some(adopted) => adopted,
                                        None => json!({"state":"needs_record",
                                            "not_adopted":store.pending_step(id)?.0}),
                                    })
                                });
                                if !matches!(&adoption, Ok(a) if a["state"] != "needs_record") {
                                    waiting.push(id);
                                }
                                taken.push((id.clone(), adoption));
                            }
                            result["pending_proposals"] = json!(waiting);
                            for (id, taken) in &taken {
                                match taken {
                                    Ok(taken) if taken["state"] == "needs_record" => {
                                        let (commands, lost) = store.seen_first(id)?;
                                        next.extend(commands);
                                        let mut kept =
                                            json!({"document_id":id,"reason":taken["not_adopted"]});
                                        if let Some(lost) = lost {
                                            kept["detail"] = json!(lost);
                                        }
                                        not_adopted.push(kept);
                                    }
                                    // The proposal held what the document holds and is gone.
                                    Ok(taken) if taken["state"] == "skipped" => {}
                                    Ok(taken) => adopted.add(id, taken),
                                    Err(error) => {
                                        let reason = arp4_cli::data::reason(error);
                                        failed.push(json!({"document_id":id,"reason":format!("imported; its adoption did not complete: {reason}")}));
                                    }
                                }
                            }
                            proposals = !not_adopted.is_empty();
                            state = adopted.state();
                            let (told, detail) = adopted.tell();
                            result
                                .as_object_mut()
                                .unwrap()
                                .extend(told.as_object().unwrap().clone());
                            if let Some(detail) = detail {
                                add_detail(&mut result, &detail);
                            }
                            result["not_adopted"] = json!(not_adopted);
                            result["failed"] = json!(failed);
                        }
                        // The length of every list, which stays when a large
                        // response leaves the lists out.
                        let summary: serde_json::Map<String, Value> = result
                            .as_object()
                            .unwrap()
                            .iter()
                            .filter_map(|(key, list)| {
                                Some((key.clone(), json!(list.as_array()?.len())))
                            })
                            .collect();
                        result["summary"] = Value::Object(summary);
                        if !next.is_empty() {
                            result["next_actions"] = json!(next);
                        }
                        let failed_any = !array(&result["failed"])?.is_empty();
                        if !output.full {
                            // The summary counts every list: the originals
                            // left as they were need no step and are not
                            // listed, nor is a list of none.
                            let lists = result.as_object_mut().unwrap();
                            lists.remove("unchanged");
                            lists.retain(|_, list| list.as_array().is_none_or(|l| !l.is_empty()));
                        }
                        result["state"] = json!(if proposals { "needs_record" } else { state });
                        if initialized {
                            result["initialized"] = json!(".arp/config.yml");
                        }
                        if failed_any {
                            result["error"] = json!({"code":"operation_failed","message":"Some originals could not be imported or adopted; see failed. The other originals were."});
                            output.emit(result, false);
                            return Ok(false);
                        }
                        result
                    } else {
                        let mut result = store.import_with(&source, force, &unprotection)?;
                        // Converted first, its ID follows the new extension.
                        operation_log::also_of(string(&result["document_id"])?);
                        if result["pending_proposal"] == true {
                            // A proposal an earlier import left is taken as
                            // one made now is.
                            let id = string(&result["document_id"])?.to_owned();
                            let taken = match adopt {
                                true => store.adopt_pending(&id)?,
                                false => None,
                            };
                            if let Some(taken) = taken {
                                result["pending_proposal"] = json!(false);
                                if taken["state"] != "skipped" {
                                    result["document"] = relative(&root, &taken["document"])?;
                                    result["state"] = taken["state"].clone();
                                    tell_registry(&mut result, &taken);
                                }
                            } else {
                                let (reason, detail, next) = store.pending_step(&id)?;
                                if adopt {
                                    result["not_adopted"] = json!(reason);
                                }
                                add_detail(&mut result, &detail);
                                result["next_actions"] = json!(next);
                            }
                        } else if result["state"] != "unchanged" {
                            result["state"] = json!("needs_record");
                            if adopt {
                                let id = string(&result["document_id"])?.to_owned();
                                let taken = store.adopt_import(&id).map_err(|error| {
                                    let told = "imported; its adoption did not complete";
                                    arp4_cli::data::told_first(error, &format!("{id} was {told}"))
                                })?;
                                match taken["state"].as_str() {
                                    Some("needs_record") => {
                                        result["not_adopted"] = taken["not_adopted"].clone();
                                    }
                                    state => {
                                        result.as_object_mut().unwrap().remove("proposal");
                                        result["document"] = relative(&root, &taken["document"])?;
                                        result["state"] = json!(state);
                                        tell_registry(&mut result, &taken);
                                    }
                                }
                            }
                            if result.get("proposal").is_some() {
                                result["proposal"] = relative(&root, &result["proposal"])?;
                            }
                            // A proposal nobody forms is adopted as extracted,
                            // to read, edit and write back.
                            // One whose adopted document keeps work is not.
                            let id = string(&result["document_id"])?.to_owned();
                            let kept = if result["state"] == "needs_record" {
                                store.kept_from_proposal(&id)?
                            } else {
                                None
                            };
                            if let Some(reason) = kept {
                                let (detail, next) = store.adoption_over_work(&id, reason)?;
                                // What import says of versions comes first.
                                result["detail"] = json!(match result["detail"].as_str() {
                                    Some(earlier) => format!("{earlier} {detail}"),
                                    None => detail,
                                });
                                result["next_actions"] = json!(next);
                            } else if !adopt {
                                result["next_actions"] =
                                    json!([suggest("documents adopt", &[&id], "")]);
                            }
                            if !output.full && result.get("structure").is_some() {
                                summarize_carried(&mut result["structure"]);
                            }
                        }
                        // The base of a value edit of the document imported,
                        // which agents otherwise ran check for; an original
                        // imported already gives it too, as agents start a
                        // change with import --adopt whether or not it was.
                        // A reply telling of a proposal gives those of the
                        // proposal: the document beside it is of the original
                        // as it was.
                        let id = string(&result["document_id"])?.to_owned();
                        let proposal =
                            result.get("proposal").is_some() || result["pending_proposal"] == true;
                        let (document, proposed) = match proposal {
                            true => (None, Some(id.as_str())),
                            false => (Some(id.as_str()), None),
                        };
                        if let Ok(rows) = store.status(document, proposed, false)
                            && let Some([row]) = rows.as_array().map(Vec::as_slice)
                        {
                            result["base"] = row["content"].clone();
                            result["source_sha256"] = row["source_sha256"].clone();
                        }
                        // The names --sheet takes, which agents otherwise
                        // guessed from the file's name or the request.
                        if let Ok(names) = store.page_names(&id, proposal) {
                            result["sheets"] = json!(names);
                        }
                        if initialized {
                            result["initialized"] = json!(".arp/config.yml");
                        }
                        result
                    }
                }
                DocumentCommand::Protected { source } => {
                    let mut result = output.page(store.protected(source.as_deref())?);
                    if result["page"]["total"] != 0 {
                        result["detail"] = json!(
                            "Import leaves these originals unread. Ask the user before removing a protection: removal password and office by documents unprotect --approved-by, manual by replacing the original with a copy unprotected outside ARP."
                        );
                    }
                    output.emit(result, true);
                    return Ok(true);
                }
                DocumentCommand::OcrWords { min_count, add } => {
                    let mut found = store.ocr_word_candidates(min_count as usize, add)?;
                    let candidates = found["candidates"].take();
                    let mut result = output.page(serde_json::from_value(candidates)?);
                    for key in ["file", "documents", "listed", "added"] {
                        result[key] = found[key].take();
                    }
                    result["state"] = json!(if result["added"] != 0 {
                        "added"
                    } else {
                        "unchanged"
                    });
                    if add && result["added"] != 0 {
                        result["detail"] = json!(
                            "The candidates were added, those of other pages too. Remove from the file the ones that are no words, then import the originals with pictures again with --force."
                        );
                    } else if result["page"]["total"] != 0 {
                        result["detail"] = json!(
                            "Changes nothing. --add lists these in the file; or write the words wanted there by hand (documents schema ocr-words)."
                        );
                    }
                    output.emit(result, true);
                    return Ok(true);
                }
                DocumentCommand::Unprotect {
                    source,
                    approved_by,
                    password_stdin,
                } => {
                    let unprotection = arp4_cli::documents::Unprotection::new(if password_stdin {
                        passwords(std::io::stdin().lock())?
                    } else {
                        vec![]
                    });
                    let mut result = store.unprotect(&source, &unprotection)?;
                    result["approved_by"] = json!(approved_by);
                    result["state"] = json!(if array(&result["unprotected"])?.is_empty() {
                        "unchanged"
                    } else {
                        "unprotected"
                    });
                    if !array(&result["failed"])?.is_empty() {
                        result["error"] = json!({"code":"operation_failed","message":"The protection of some originals could not be removed; see failed. They stay as they were."});
                        output.emit(result, false);
                        return Ok(false);
                    }
                    result
                }
                DocumentCommand::Convert {
                    source,
                    approved_by,
                    unprotect,
                    encoding,
                } => {
                    let encoding = encoding
                        .as_deref()
                        .map(arp4_cli::text_conversion::encoding)
                        .transpose()?;
                    let unprotection = (unprotect
                        || store.protected_originals()?
                            == arp4_cli::project::ProtectedOriginals::Unprotect)
                        .then(arp4_cli::documents::Unprotection::default);
                    let one = store.resolve(&source)?.0.is_file();
                    let mut result = store.convert(&source, encoding, unprotection.as_ref())?;
                    // Its ID follows the new extension.
                    if one && let Some(id) = result["converted"][0]["document_id"].as_str() {
                        operation_log::also_of(id);
                    }
                    result["approved_by"] = json!(approved_by);
                    result["state"] = json!(if array(&result["converted"])?.is_empty() {
                        "unchanged"
                    } else {
                        "converted"
                    });
                    if !array(&result["failed"])?.is_empty() {
                        result["error"] = json!({"code":"operation_failed","message":"Some originals could not be converted; see failed. They stay as they were."});
                        output.emit(result, false);
                        return Ok(false);
                    }
                    result
                }
                DocumentCommand::Remove {
                    document,
                    delete_originals,
                } => {
                    let mut result = store.remove(&document, delete_originals)?;
                    result["state"] = json!("removed");
                    result
                }
                DocumentCommand::Move {
                    from,
                    to,
                    actor,
                    reason,
                } => store.relocate(&from, &to, &actor, &reason)?,
                DocumentCommand::Versions {
                    source,
                    separate,
                    order,
                    made,
                    from,
                    forget,
                } => {
                    if !separate.is_empty() {
                        store.separate_versions(&separate)?
                    } else if !order.is_empty() {
                        store.order_versions(&order)?
                    } else if let Some(id) = made {
                        store.made_from(&id, &from)?
                    } else if let Some(id) = forget {
                        store.forget_made_from(&id)?
                    } else {
                        let mut found = store.versions(source.as_deref())?;
                        let candidates = found["candidates"].take();
                        let mut result = output.page(serde_json::from_value(candidates)?);
                        for key in ["superseded", "made_from"] {
                            result[key] = found[key].take();
                        }
                        if result["page"]["total"] != 0 {
                            result["detail"] = json!(
                                "Changes nothing. To compare versions or keep their change history: documents compare, or documents versions --order <earliest>... <latest>, then documents history. To leave earlier ones out of searches, ask the user which is current unless they said; then documents supersede <earlier> --by <current> (its original stays), or documents versions --separate <ID>... for documents of their own."
                            );
                        }
                        output.emit(result, true);
                        return Ok(true);
                    }
                }
                DocumentCommand::Supersede {
                    document,
                    by,
                    restore,
                    discard,
                    actor,
                    reason,
                } => match by {
                    Some(by) if !restore => {
                        let mut result = store.supersede(
                            std::path::Path::new(&document),
                            std::path::Path::new(&by),
                            &arp4_cli::documents::Supersession {
                                discard,
                                actor: actor.as_deref().unwrap_or(""),
                                reason: reason.as_deref().unwrap_or(""),
                            },
                        )?;
                        if !output.full && result.get("structure").is_some() {
                            summarize_carried(&mut result["structure"]);
                        }
                        result
                    }
                    _ => store.restore_version(&document)?,
                },
                DocumentCommand::Discard { document } => store.discard(&document)?,
                DocumentCommand::StructureRead {
                    document,
                    out,
                    proposal,
                    adopted,
                } => {
                    // Without --out, the place structure-save removes the
                    // view from, told from the project root.
                    let place = Store::structure_view_place(&document);
                    let managed = under(&root, &place)?;
                    let (out, told) = match out {
                        Some(out) => (out.clone(), json!(out)),
                        None => (managed.clone(), json!(place)),
                    };
                    let proposal = store.names_proposal(&document, proposal, adopted)?;
                    // First: a view of an original since changed is no use.
                    let (structure, mut report) = store.structure(&document, proposal)?;
                    // A view of the original without them is not saved.
                    let pending = store.pending_before_structure(&document, proposal)?;
                    let outdated = if out == managed || same_file(&out, &managed) {
                        store.clear_structure_view(&document, proposal, &managed)?
                    } else {
                        ensure!(
                            !out.exists(),
                            "a file is already at {}: name another --out",
                            out.display()
                        );
                        None
                    };
                    if let Some(parent) = out.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    arp4_cli::data::write_lazy(&out, structure.lazy(None))?;
                    if !output.full {
                        count_carried_cells(&mut report["carried"]);
                    }
                    let extraction = store.extraction_file(&document, proposal)?;
                    let mut result = json!({"state":"saved","structure":told,"document_id":document,"interpretation":report,"delegate":structure_delegation(&root, &extraction)});
                    // The view left there, of an earlier version of the
                    // document, could no longer be saved.
                    if let Some(outdated) = outdated {
                        result["outdated_view"] = json!(outdated);
                    }
                    if let Some((detail, next)) = pending {
                        result["detail"] = json!(detail);
                        result["next_actions"] = json!(next);
                    }
                    result
                }
                DocumentCommand::ElementsRead {
                    document,
                    out,
                    pages,
                    proposal,
                    adopted,
                } => {
                    let proposal = store.names_proposal(&document, proposal, adopted)?;
                    let Some(out) = out else {
                        let (read, base) = store.elements_on(&document, proposal, &pages)?;
                        let parts = ("pages", "element_metadata");
                        let (top, items) = paged_members(read, parts.0, parts.1)?;
                        let target = (document.as_str(), proposal, ReadTarget::Element);
                        let elsewhere =
                            left_out_elsewhere("elements-read", &document, proposal, false);
                        let read = (top, items, elsewhere);
                        return emit_reading(&store, &output, read, parts, base, target);
                    };
                    ensure!(!out.exists(), "elements output already exists");
                    let (pages, base) = store.write_elements(&document, proposal, &out, &pages)?;
                    with_base(
                        &store,
                        json!({"state":"saved","elements":out,"document_id":document,"pages":pages}),
                        base,
                        &document,
                        proposal,
                        ReadTarget::Element,
                    )
                }
                DocumentCommand::View {
                    documents,
                    all: _,
                    proposal,
                    format,
                } => {
                    let format = match format {
                        ViewFormat::Html => arp4_cli::documents::ViewFormat::Html,
                        ViewFormat::Md => arp4_cli::documents::ViewFormat::Markdown,
                    };
                    let mut result = store.views(&documents, proposal, format)?;
                    for view in result["views"].as_array_mut().into_iter().flatten() {
                        view["view"] = relative(&root, &view["view"])?;
                    }
                    let saved = array(&result["views"])?.len();
                    let failed = array(&result["failed"])?.len();
                    result["summary"] = json!({"saved":saved,"failed":failed});
                    result["state"] = json!(if saved > 0 { "saved" } else { "unchanged" });
                    if failed > 0 {
                        result["error"] = json!({"code":"operation_failed","message":if saved > 0 {
                            "Some views were not written; see failed. The others were."
                        } else {
                            "No view was written; see failed."
                        }});
                        output.emit(result, false);
                        return Ok(false);
                    }
                    result
                }
                DocumentCommand::Transform {
                    document,
                    to,
                    out,
                    proposal,
                    adopted,
                } => {
                    let format = match to {
                        Some(format) => format.extension().to_owned(),
                        None => out
                            .extension()
                            .map(|extension| extension.to_string_lossy().to_lowercase())
                            .unwrap_or_default(),
                    };
                    ensure!(
                        arp4_cli::transform::FORMATS.contains(&format.as_str()),
                        "name the format with --to, or give --out the extension of one: {}",
                        arp4_cli::transform::FORMATS.join(", ")
                    );
                    ensure!(!out.exists(), "transform output already exists");
                    let proposal = store.names_proposal(&document, proposal, adopted)?;
                    let mut result = store.transform(&document, proposal, &format, &out)?;
                    if proposal {
                        result["proposal"] = json!(true);
                    }
                    result
                }
                DocumentCommand::ExtractionRead {
                    document,
                    out,
                    pages,
                    cells,
                    proposal,
                    adopted,
                } => {
                    let proposal = store.names_proposal(&document, proposal, adopted)?;
                    let Some(out) = out else {
                        let (read, base) = store.extraction_view(&document, proposal, &pages)?;
                        let parts = ("sheets", "cells");
                        let (mut top, mut items) = paged_members(read, parts.0, parts.1)?;
                        if !output.full {
                            brief_reading(&mut top);
                            for (_, cell) in &mut items {
                                brief_cell(cell);
                            }
                        }
                        if !cells.is_empty() {
                            let told;
                            (items, told) = cells_at(&document, items, &cells)?;
                            held_parts(&mut top, parts.0, &mut items);
                            if !output.full {
                                about_cells(&mut top, parts.0, &items);
                            }
                            if let (Value::Object(top), Value::Object(told)) = (&mut top, told) {
                                top.extend(told);
                            }
                        }
                        if !output.full {
                            for (_, cell) in &mut items {
                                line_cell(cell);
                            }
                        }
                        let target = (document.as_str(), proposal, ReadTarget::Cell);
                        let elsewhere = left_out_elsewhere(
                            "extraction-read",
                            &document,
                            proposal,
                            !cells.is_empty(),
                        );
                        let read = (top, items, elsewhere);
                        return emit_reading(&store, &output, read, parts, base, target);
                    };
                    ensure!(!out.exists(), "extraction output already exists");
                    let base = store.write_extraction_view(&document, proposal, &out, &pages)?;
                    with_base(
                        &store,
                        json!({"state":"saved","extraction":out,"document_id":document}),
                        base,
                        &document,
                        proposal,
                        ReadTarget::Cell,
                    )
                }
                DocumentCommand::StructureSave {
                    document,
                    input,
                    proposal,
                    adopted,
                } => {
                    let managed = under(&root, &Store::structure_view_place(&document))?;
                    // Without --input, the view structure-read wrote.
                    let input = match input {
                        Some(input) => input,
                        None => store.structure_view(&document, proposal, adopted)?,
                    };
                    let proposal =
                        match store.structure_proposal(&document, proposal, adopted, &input)? {
                            Some(proposal) => proposal,
                            None => store.names_proposal(&document, proposal, adopted)?,
                        };
                    let structure = read(&input, None)?;
                    let report = store.save_structure(&document, &structure, proposal)?;
                    if same_file(&input, &managed) {
                        store.remove_structure_view(&document)?;
                    }
                    json!({"state":"saved","document_id":document,"interpretation":report})
                }
                DocumentCommand::Record {
                    targets,
                    model,
                    actor,
                    prompt,
                } => {
                    let Some(proposal) = single(&store, &targets)? else {
                        let batch = Batch::Record {
                            model: &model,
                            actor: &actor,
                            prompt: &prompt,
                        };
                        return run_batch(&store, &output, targets, &batch, include_hashes);
                    };
                    let mut result = store.record(&proposal, &model, &actor, &prompt)?;
                    omit_hashes(&mut result, &["content", "prompt_sha256"], include_hashes);
                    if !output.full {
                        for key in ["schema_version", "actor", "model"] {
                            result.as_object_mut().unwrap().remove(key);
                        }
                    }
                    result["document_id"] = json!(proposal);
                    result["state"] = json!("recorded");
                    result
                }
                DocumentCommand::Adopt { targets } => {
                    let Some(proposal) = single(&store, &targets)? else {
                        let batch = Batch::Adopt;
                        return run_batch(&store, &output, targets, &batch, include_hashes);
                    };
                    let mut result = store.adopt(&proposal)?;
                    result["document"] = relative(&root, &result["document"])?;
                    if result.get("state").is_none() {
                        result["state"] = json!("needs_review");
                    }
                    result
                }
                DocumentCommand::Approve {
                    document,
                    approved_by,
                } => {
                    store.ensure_exportable(&document)?;
                    confirm_at_terminal(&document)?;
                    store.approve(&document, &approved_by)?
                }
                DocumentCommand::Review { targets, reviewer } => {
                    let Some(document) = single(&store, &targets)? else {
                        let batch = Batch::Review {
                            reviewer: &reviewer,
                        };
                        return run_batch(&store, &output, targets, &batch, include_hashes);
                    };
                    let mut result = store.review(&document, &reviewer)?;
                    omit_hashes(
                        &mut result,
                        &["content", "reading", "formation"],
                        include_hashes,
                    );
                    if !output.full {
                        for key in ["schema_version", "reviewer"] {
                            result.as_object_mut().unwrap().remove(key);
                        }
                    }
                    result["document_id"] = json!(document);
                    result["state"] = json!("reviewed");
                    result
                }
                DocumentCommand::Export {
                    document,
                    reviewer,
                    out,
                    no_render,
                    calculate,
                } => {
                    // An export refused leaves no review behind it.
                    match &out {
                        Some(path) => store.check_export_output(&document, path, "--out")?,
                        None => store.ensure_exportable(&document)?,
                    }
                    if let Some(reviewer) = &reviewer {
                        store.review(&document, reviewer)?;
                    }
                    match out {
                        Some(path) => export_to_file(
                            &store,
                            &document,
                            &ExportFile {
                                path: &path,
                                render: !no_render,
                                calculate,
                            },
                            output.full,
                            include_hashes,
                        )?,
                        None => {
                            // A plan shown a page at a time is saved for its later pages.
                            let mut result = if output.full {
                                store.export(&document, None, calculate)?
                            } else {
                                store.export_plan(&document)?
                            };
                            if !output.full {
                                let items = summarize_export(&mut result, include_hashes)?;
                                result
                                    .as_object_mut()
                                    .unwrap()
                                    .extend(output.page(items).as_object().unwrap().clone());
                                // state says whether the file was written.
                                result.as_object_mut().unwrap().remove("written");
                            }
                            result["state"] = json!("planned");
                            result
                        }
                    }
                }
                DocumentCommand::Diff {
                    proposal,
                    adopted,
                    document,
                    format,
                    out,
                } => {
                    ensure!(
                        out.is_some() || matches!(format, Format::Json),
                        "--format markdown requires --out; stdout is JSON"
                    );
                    // Changes shown a page at a time, without the semantic
                    // changes no page shows, are saved for the later pages.
                    let (proposal, document) =
                        if store.names_proposal(&document, proposal, adopted)? {
                            (Some(document.as_str()), None)
                        } else {
                            (None, Some(document.as_str()))
                        };
                    let result = if out.is_none() && !output.full {
                        store.diff_changes(proposal, document)?
                    } else {
                        store.diff(proposal, document)?
                    };
                    if let Some(path) = out {
                        let rendered = if matches!(format, Format::Json) {
                            serde_json::to_string(&result)?
                        } else {
                            let mut text = String::from("# Document differences\n");
                            for comparison in array(&result["comparisons"])? {
                                text.push_str(&format!("\n## {}\n", string(&comparison["kind"])?));
                                for change in array(&comparison["changes"])? {
                                    text.push_str(&format!(
                                        "\n- {} ({})\n  before: {}\n  after: {}\n",
                                        string(&change["path"])?,
                                        string(&change["kind"])?,
                                        change["before"],
                                        change["after"]
                                    ));
                                    if let Some(review) = change.get("review_required") {
                                        text.push_str(&format!("  review_required: {review}\n  correspondence: {}\n  affected_entries: {}\n", change["correspondence"], change["affected_entries"]));
                                    }
                                }
                            }
                            text
                        };
                        let path = report_path(&store, path)?;
                        ensure!(!path.exists(), "report already exists");
                        immutable(&path, rendered.as_bytes())?;
                        output.emit(json!({"state":"saved","report":path}), true);
                    } else {
                        let result = if output.full {
                            result
                        } else {
                            let mut changes = vec![];
                            let mut summary = json!({});
                            let mut records = serde_json::Map::new();
                            // With one comparison kind, summary already names it.
                            let several = array(&result["comparisons"])?.len() > 1;
                            for comparison in array(&result["comparisons"])? {
                                let kind = string(&comparison["kind"])?;
                                let mut listed = 0;
                                for change in array(&comparison["changes"])? {
                                    // The records of the extraction and of row
                                    // and column identities follow the content:
                                    // agents read a row's identity added as an
                                    // empty row ARP inserted. They are counted;
                                    // --full and a saved diff list them.
                                    let file = change["path"]
                                        .as_str()
                                        .and_then(|path| path.split('/').nth(1))
                                        .filter(|file| INTERNAL_RECORDS.contains(file));
                                    if let Some(file) = file {
                                        let count =
                                            records.entry(file.to_owned()).or_insert(json!(0));
                                        *count = json!(count.as_u64().unwrap_or(0) + 1);
                                        continue;
                                    }
                                    listed += 1;
                                    let mut item = change.clone();
                                    if several {
                                        item["comparison"] = json!(kind);
                                    }
                                    changes.push(item);
                                }
                                summary[kind] = json!(listed);
                            }
                            let mut page = output.page(changes);
                            page["summary"] = summary;
                            if !records.is_empty() {
                                page["records_changed"] = Value::Object(records);
                            }
                            page["authority_changed"] = result["authority_changed"].clone();
                            page
                        };
                        output.emit(result, true);
                    };
                    return Ok(true);
                }
                DocumentCommand::Compare {
                    before,
                    after,
                    base,
                    format,
                    out,
                } => {
                    ensure!(
                        out.is_some() || matches!(format, Format::Json),
                        "--format markdown requires --out; stdout is JSON"
                    );
                    let mut result = match &base {
                        Some(base) => store.compare_with_base(base, &before, &after)?,
                        None => store.compare_originals(&before, &after)?,
                    };
                    let changes = array(&result["changes"])?;
                    let summary = match base {
                        Some(_) => sides_counted(changes),
                        None => changes_counted(changes),
                    };
                    if let Some(path) = out {
                        let path = save_report(&store, path, &format, &result, || match base {
                            Some(_) => three_way_report(&result),
                            None => comparison_report(&result),
                        })?;
                        output.emit(
                            json!({"state":"saved","report":path,"summary":summary}),
                            true,
                        );
                    } else {
                        let changes = result["changes"].take();
                        let mut page = output.page(serde_json::from_value(changes)?);
                        for key in ["base", "a", "b", "before", "after", "detail"] {
                            if let Some(value) = result.get(key) {
                                page[key] = value.clone();
                            }
                        }
                        page["summary"] = summary;
                        output.emit(page, true);
                    }
                    return Ok(true);
                }
                DocumentCommand::History {
                    originals,
                    by,
                    format,
                    out,
                } => {
                    ensure!(
                        out.is_some() || matches!(format, Format::Json),
                        "--format markdown requires --out; stdout is JSON"
                    );
                    let mut result = store.version_history(&originals, by)?;
                    if let Some(path) = out {
                        let path = save_report(&store, path, &format, &result, || {
                            history_report(&result, by)
                        })?;
                        output.emit(
                            json!({"state":"saved","report":path,"versions":result["versions"]}),
                            true,
                        );
                    } else {
                        let changes = result["changes"].take();
                        let mut page = output.page(serde_json::from_value(changes)?);
                        for key in ["versions", "other_versions"] {
                            if let Some(value) = result.get(key) {
                                page[key] = value.clone();
                            }
                        }
                        output.emit(page, true);
                    }
                    return Ok(true);
                }
                command @ (DocumentCommand::Rows { .. }
                | DocumentCommand::Columns { .. }
                | DocumentCommand::Sheets { .. }
                | DocumentCommand::Slides { .. }
                | DocumentCommand::Shapes { .. }
                | DocumentCommand::Images { .. }
                | DocumentCommand::Format(_)
                | DocumentCommand::Cells { .. }
                | DocumentCommand::Links { .. }
                | DocumentCommand::Notes { .. }
                | DocumentCommand::Validations { .. }
                | DocumentCommand::ConditionalFormats { .. }
                | DocumentCommand::Drawings { .. }
                | DocumentCommand::Tables { .. }) => edit_result(&store, command, include_hashes)?,
                DocumentCommand::Edit {
                    document,
                    proposal,
                    adopted,
                    steps,
                    dry_run,
                } => run_steps(
                    &store,
                    &document,
                    store.names_proposal(&document, proposal, adopted)?,
                    &steps,
                    dry_run,
                    include_hashes,
                )?,
                DocumentCommand::Script { command } => match command {
                    ScriptCommand::Run {
                        target,
                        file,
                        args,
                        reason,
                        actor,
                        dry_run,
                        expect_values,
                    } => {
                        let proposal = store.names_proposal(
                            &target.document,
                            target.proposal,
                            target.adopted,
                        )?;
                        run_script(
                            &store,
                            &target.document,
                            proposal,
                            &ScriptRequest {
                                file: &file,
                                arguments: &args,
                                reason: &reason,
                                actor: &actor,
                                dry_run,
                                expect_values,
                            },
                            include_hashes,
                        )?
                    }
                    ScriptCommand::Undo { target } => step_script(&store, &target, false)?,
                    ScriptCommand::Redo { target } => step_script(&store, &target, true)?,
                    ScriptCommand::History { target } => {
                        let proposal = store.names_proposal(
                            &target.document,
                            target.proposal,
                            target.adopted,
                        )?;
                        let mut result = store.script_history(&target.document, proposal)?;
                        result["document_id"] = json!(target.document);
                        if proposal {
                            result["proposal"] = json!(true);
                        }
                        result
                    }
                },
                DocumentCommand::Check {
                    document,
                    proposal,
                    adopted,
                    require_reviewed,
                } => {
                    let result = status(&store, document.as_deref(), proposal, adopted)?;
                    let first = first_import(&store, document.as_deref(), &result)?;
                    return emit_status(&output, result, first, include_hashes, require_reviewed);
                }
                DocumentCommand::Status {
                    document,
                    proposal,
                    adopted,
                } => {
                    let result = status(&store, document.as_deref(), proposal, adopted)?;
                    let first = first_import(&store, document.as_deref(), &result)?;
                    return emit_status(&output, result, first, include_hashes, false);
                }
                _ => unreachable!(),
            };
            let mut result = export_after(&store, result, &export, include_hashes);
            if !output.full {
                lean_reply(&mut result);
            }
            output.emit(result, true);
        }
    }
    Ok(true)
}

/// Removes, when it is dropped, the stored extractions of the project at
/// its root that no document names any longer: after a command that
/// changes documents, however it ends. An extraction left behind takes
/// room and breaks nothing, so a failure to remove is not told.
struct UnnamedExtractions(PathBuf);

impl Drop for UnnamedExtractions {
    fn drop(&mut self) {
        let _ = Store::open(&self.0).and_then(|store| store.sweep_extractions());
    }
}

/// Whether `command` imports an original, or a folder of them, below
/// `docs/` of the folder `root`: the one import initializes, when the folder
/// holds no project, as init does with its default sources folder. A path
/// is read as import reads it, from the root or from the sources folder.
fn imports_below_default_sources(command: &DocumentCommand, root: &std::path::Path) -> bool {
    let DocumentCommand::Import { source, .. } = command else {
        return false;
    };
    let sources = root.join(DEFAULT_SOURCES);
    let path = if source.is_absolute() {
        source.clone()
    } else if root.join(source).exists() {
        root.join(source)
    } else {
        sources.join(source)
    };
    match (
        arp4_cli::data::canonicalize(&path),
        arp4_cli::data::canonicalize(&sources),
    ) {
        (Ok(path), Ok(sources)) => path.starts_with(&sources),
        _ => false,
    }
}

/// The refusal `error` of a command in `root`, which holds no project; for an
/// import, of an original outside the default sources folder, and for a
/// command that reads versions as files, with how to make the project that
/// takes them.
fn not_initialized(
    command: &DocumentCommand,
    root: &std::path::Path,
    error: anyhow::Error,
) -> anyhow::Error {
    let refusal = || -> Result<Option<Value>> {
        let (source, adopt) = match command {
            DocumentCommand::Import { source, adopt, .. } => (source, adopt),
            // These import nothing: the project is all they lack.
            DocumentCommand::Compare { before: source, .. } => {
                return Ok(Some(project_first(&error, sources_of(root, source))));
            }
            DocumentCommand::History { originals, .. } => {
                let sources = originals.first().and_then(|one| sources_of(root, one));
                return Ok(Some(project_first(&error, sources)));
            }
            DocumentCommand::Versions { source, order, .. } => {
                let one = source.clone().or_else(|| order.first().map(Into::into));
                let sources = one.and_then(|one| sources_of(root, &one));
                return Ok(Some(project_first(&error, sources)));
            }
            _ => return Ok(None),
        };
        let root = arp4_cli::data::canonicalize(root)?;
        let path = arp4_cli::data::canonicalize(root.join(source))?;
        let Some(below) = arp4_cli::data::below(&path, &root)? else {
            return Ok(None);
        };
        let folder = match path.is_dir() {
            true => below.as_path(),
            false => below.parent().unwrap_or(std::path::Path::new("")),
        };
        let folder = folder.to_string_lossy().replace('\\', "/");
        let source = source.to_string_lossy().replace('\\', "/");
        if folder.is_empty() {
            let what = match path.is_dir() {
                true => "that is the root itself. Have the user move the originals to",
                false => "it lies in the root itself. Have the user move it to",
            };
            return Ok(Some(json!({"code":"not_initialized","message":format!(
                "no .arp/config.yml found, and no project can be made for {source}: originals lie in a folder below the project root, and {what} {DEFAULT_SOURCES}/, then import from there, which makes the project"
            )})));
        }
        Ok(Some(json!({"code":"not_initialized","message":format!(
        "{error:#} for the folder that holds the original, then import it"),
        "next_actions":[
            suggest("documents init", &[], &option("--sources", &folder)),
            suggest("documents import", &[&source], if *adopt { "--adopt" } else { "" }),
        ]})))
    };
    match refusal() {
        Ok(Some(refusal)) => Rejection(refusal).into(),
        _ => error,
    }
}

/// The first folder below `root` that `original` lies in or is, unless it is
/// the default sources folder: several versions lie in folders of it.
fn sources_of(root: &std::path::Path, original: &std::path::Path) -> Option<String> {
    let root = arp4_cli::data::canonicalize(root).ok()?;
    let path = arp4_cli::data::canonicalize(root.join(original)).ok()?;
    let below = arp4_cli::data::below(&path, &root).ok()??;
    let first = below.components().next()?.as_os_str().to_str()?;
    (first != DEFAULT_SOURCES && root.join(first).is_dir()).then(|| first.to_owned())
}

/// The refusal `error` of a command that needs a project and imports nothing,
/// with the command that makes one of the originals in the folder `sources`.
fn project_first(error: &anyhow::Error, sources: Option<String>) -> Value {
    let folder = sources.map_or(String::new(), |folder| option("--sources", &folder));
    json!({"code":"not_initialized","message":format!("{error:#}, then run the command again; no import is needed"),
        "next_actions":[suggest("documents init", &[], &folder)]})
}

/// What a hit tells of its document goes under `document`, which the page
/// lists once per document; a table row names its document in its table.
fn lift_search_document(item: &mut Value) {
    let object = item.as_object_mut().expect("search item object");
    let mut document = serde_json::Map::new();
    for key in [
        "source_path",
        "extraction_path",
        "state",
        "structure_reviewed",
    ] {
        if let Some(value) = object.remove(key) {
            document.insert(key.into(), value);
        }
    }
    // The page lists the document under a short reference, which the hit,
    // or the table of a table row, names in its place.
    if let Some(id) = object.remove("document_id") {
        document.insert("document_id".into(), id);
    }
    if object.contains_key("table") {
        object["table"]["document"] = Value::Object(document);
    } else {
        object.insert("document".into(), Value::Object(document));
    }
}

/// What a document's entry tells of its state in the usual output: whether
/// it is reviewed, and what is not as it is for a document in order (its
/// original changed or missing, its content edited since the extraction).
fn compact_search_state(item: &mut Value) {
    let Some(state) = tell_unusual_state(item) else {
        return;
    };
    if state.get(DIFFERS) == Some(&json!(true)) {
        state.insert("detail".into(), json!(DIFFERS_DETAIL));
    }
}

/// The member of a document's state that tells it was edited.
const DIFFERS: &str = "content_differs_from_extraction";
/// What it means for the hits: search reads the original as extracted, while
/// every other command names rows and cells as the document shows them now.
const DIFFERS_DETAIL: &str = "hits read the original as extracted: their rows, addresses and values are those before the edits recorded since, and a hit's address may be another row now. To edit, read the sheet with documents extraction-read --sheet <sheet>, not the hit's address with --cell, and find the row there by its name";

/// The state of the document of `item`, without what is as usual.
fn tell_unusual_state(item: &mut Value) -> Option<&mut serde_json::Map<String, Value>> {
    let document = if item.get("table").is_some() {
        &mut item["table"]["document"]
    } else {
        &mut item["document"]
    };
    let state = document.get_mut("state").and_then(Value::as_object_mut)?;
    for (key, usual) in [
        ("source_current", true),
        ("source_missing", false),
        (DIFFERS, false),
    ] {
        if state.get(key) == Some(&json!(usual)) {
            state.remove(key);
        }
    }
    Some(state)
}

/// What is not as usual in the state of the document of `item`, a hit as the
/// search found it, or null.
fn altered_state(item: &Value) -> Value {
    let mut document = json!({"document":{"state":item["state"]}});
    match tell_unusual_state(&mut document) {
        Some(state) => {
            for key in ["reviewed", "source_sha256", "content_sha256"] {
                state.remove(key);
            }
            if state.is_empty() {
                Value::Null
            } else {
                Value::Object(std::mem::take(state))
            }
        }
        None => Value::Null,
    }
}

/// The bytes [`list_altered_documents`] adds to a reply for the document of
/// `item`.
fn altered_bytes(item: &Value, listed: &serde_json::Map<String, Value>) -> usize {
    let id = item["document_id"].as_str().unwrap_or_default();
    match altered_state(item) {
        state if state.is_null() || listed.contains_key(id) => 0,
        state => id.len() + 4 + response::bytes(&state),
    }
}

/// Adds the documents of `items`, hits as the search found them, to `listed`
/// by ID: what is not as it is for a document in order, or null.
fn list_altered_documents(items: &[Value], listed: &mut serde_json::Map<String, Value>) {
    for item in items {
        let id = item["document_id"].as_str().unwrap_or_default();
        if !listed.contains_key(id) {
            listed.insert(id.to_owned(), altered_state(item));
        }
    }
}

/// A listed table's columns as two lists in the order of a row's values: the
/// column letters under `columns`, and the headers of each under
/// `column_headers`, left out when no column has one.
fn compact_table_columns(item: &mut Value) {
    let Some(table) = item.get_mut("table").and_then(Value::as_object_mut) else {
        return;
    };
    let Some(columns) = table.get("columns").and_then(Value::as_array) else {
        return;
    };
    let letters: Vec<Value> = columns.iter().map(|c| c["column"].clone()).collect();
    let headers: Vec<Value> = columns.iter().map(|c| c["headers"].clone()).collect();
    let headed = headers
        .iter()
        .any(|h| h.as_array().is_some_and(|h| !h.is_empty()));
    table.insert("columns".into(), Value::Array(letters));
    if headed {
        table.insert("column_headers".into(), Value::Array(headers));
    }
}

fn compact_search_item(item: &mut Value) {
    let object = item.as_object_mut().expect("search item object");
    for key in ["score", "match", "extraction_path"] {
        object.remove(key);
    }
    if object.contains_key("table") {
        // The row's values, its row and the table's columns locate each cell;
        // the line span stays for text originals, whose addresses are internal.
        let lines: Vec<u64> = object["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|s| [&s["position"]["line_start"], &s["position"]["line_end"]])
            .filter_map(Value::as_u64)
            .collect();
        if let (Some(start), Some(end)) = (lines.iter().min(), lines.iter().max()) {
            object.insert("lines".into(), json!([start, end]));
        }
        for key in ["title", "text", "sources"] {
            object.remove(key);
        }
        return;
    }
    // The title leads with the document, which the hit names: the sheet or
    // page and the headings the hit lies under are left.
    if let (Some(id), Some(title)) = (object["document_id"].as_str(), object["title"].as_str())
        && let Some(rest) = title.strip_prefix(id)
    {
        let rest = rest.trim_start_matches(" / ").trim_end_matches(" / ");
        object["title"] = json!(rest);
    }
    if let Some(sources) = object.get_mut("sources").and_then(Value::as_array_mut) {
        for source in sources {
            let source = source.as_object_mut().expect("search source object");
            for key in ["text", "value", "formula"] {
                source.remove(key);
            }
            // A drawing has no cell, and an Office original no line span.
            if source.get("address").is_some_and(|a| a == "") {
                source.remove("address");
            }
            // Where the text lies in the stored extraction and in the
            // passage is for --full: the sheet and cell tell where it is
            // in the original. A drawing, which has no cell, keeps its
            // pointer.
            source.remove("start");
            source.remove("end");
            if source.contains_key("address") {
                source.remove("pointer");
            }
            if source.get("position").is_some_and(Value::is_null) {
                source.remove("position");
            }
        }
    }
}

fn strip_search_hashes(item: &mut Value) {
    let object = item.as_object_mut().expect("search item object");
    object.remove("extraction_sha256");
    if let Some(state) = object.get_mut("state").and_then(Value::as_object_mut) {
        state.remove("source_sha256");
        state.remove("content_sha256");
    }
}

fn round_search_score(item: &mut Value) {
    if let Some(score) = item["score"].as_f64() {
        item["score"] = json!(
            format!("{score:.2e}")
                .parse::<f64>()
                .expect("finite BM25 score")
        );
    }
}

fn row_edit(command: RowCommand) -> Result<(EditTarget, SheetEdit)> {
    let (target, kind) = match command {
        RowCommand::Insert {
            target,
            place,
            count,
            style_from,
            no_merges,
            values,
            renumber: _,
        } => {
            let mut kind = insert_kind(place, count, style_from, values)?;
            if let EditKind::Insert {
                no_merges: left, ..
            } = &mut kind
            {
                *left = no_merges;
            }
            (target, kind)
        }
        RowCommand::Delete {
            target,
            from,
            count,
        } => (target, EditKind::Delete { from, count }),
        RowCommand::Move {
            target,
            place,
            from,
            count,
        } => {
            let position = match (place.after, place.before) {
                (Some(s), _) => Position::After(s),
                (_, Some(s)) => Position::Before(s),
                _ => unreachable!("clap requires position"),
            };
            (
                target,
                EditKind::Move {
                    from,
                    count,
                    position,
                },
            )
        }
    };
    let edit = sheet_edit(&target, Axis::Rows, kind);
    Ok((target, edit))
}

fn column_edit(command: ColumnCommand) -> Result<(EditTarget, SheetEdit)> {
    let (target, kind) = match command {
        ColumnCommand::Move {
            target,
            place,
            from,
            count,
        } => {
            let position = match (place.after, place.before) {
                (Some(s), _) => Position::After(s),
                (_, Some(s)) => Position::Before(s),
                _ => unreachable!("clap requires position"),
            };
            (
                target,
                EditKind::Move {
                    from,
                    count,
                    position,
                },
            )
        }
        ColumnCommand::Insert {
            target,
            place,
            count,
            values,
        } => {
            let kind = insert_kind(place, count, None, values)?;
            (target, kind)
        }
        ColumnCommand::Delete {
            target,
            from,
            count,
        } => (target, EditKind::Delete { from, count }),
    };
    let edit = sheet_edit(&target, Axis::Columns, kind);
    Ok((target, edit))
}

fn insert_kind(
    place: InsertPlace,
    count: Option<u32>,
    style_from: Option<String>,
    values: Option<PathBuf>,
) -> Result<EditKind> {
    let position = match (place.after, place.before) {
        (Some(after), _) => Position::After(after),
        (None, Some(before)) => Position::Before(before),
        (None, None) => unreachable!("clap requires --after or --before"),
    };
    let values = values.map(|path| values_file(&path)).transpose()?;
    Ok(EditKind::Insert {
        position,
        count,
        style_from,
        no_merges: false,
        values,
    })
}

fn sheet_edit(target: &EditTarget, axis: Axis, kind: EditKind) -> SheetEdit {
    SheetEdit {
        axis,
        kind,
        sheet: target.sheet.clone(),
        id: target.id.clone(),
        reason: target.reason.clone(),
        base: target.base.clone(),
        dry_run: target.dry_run,
        vba_unchanged: target.vba_unchanged,
    }
}

/// Runs a row or column edit and reports it with the check state it leaves.
fn edit_sheet(
    store: &Store,
    target: EditTarget,
    edit: SheetEdit,
    include_hashes: bool,
) -> Result<Value> {
    let (id, proposal) = (
        target.document.as_str(),
        store.names_proposal(&target.document, target.proposal, target.adopted)?,
    );
    let result = store.edit_sheet(id, proposal, &edit)?;
    edit_report(store, id, proposal, result, include_hashes)
}

/// Adds a worksheet and reports it with the check state it leaves.
fn add_sheet(store: &Store, command: SheetCommand, include_hashes: bool) -> Result<Value> {
    let (target, from, place) = match command {
        SheetCommand::Add { target, place } => (target, None, place),
        SheetCommand::Copy {
            target,
            sheet,
            place,
        } => (target, Some(sheet), place),
        SheetCommand::Delete { target } => {
            return change_sheet(store, target, None, include_hashes);
        }
        SheetCommand::Rename { target, name } => {
            return change_sheet(store, target, Some(name), include_hashes);
        }
    };
    let edit = arp4_cli::documents::WorksheetEdit {
        name: target.name.clone(),
        from,
        next_to: match (place.after, place.before) {
            (Some(after), _) => Some((after, true)),
            (None, Some(before)) => Some((before, false)),
            (None, None) => None,
        },
        id: target.id.clone(),
        reason: target.reason.clone(),
        base: target.base.clone(),
        dry_run: target.dry_run,
    };
    let (id, proposal) = (
        target.document.as_str(),
        store.names_proposal(&target.document, target.proposal, target.adopted)?,
    );
    let result = store.add_worksheet(id, proposal, &edit)?;
    edit_report(store, id, proposal, result, include_hashes)
}

/// Deletes or renames a worksheet and reports it with the check state it leaves.
fn change_sheet(
    store: &Store,
    target: SheetChangeTarget,
    name: Option<String>,
    include_hashes: bool,
) -> Result<Value> {
    let edit = arp4_cli::documents::SheetChangeEdit {
        sheet: target.sheet.clone(),
        name,
        id: target.id.clone(),
        reason: target.reason.clone(),
        base: target.base.clone(),
        dry_run: target.dry_run,
    };
    let (id, proposal) = (
        target.document.as_str(),
        store.names_proposal(&target.document, target.proposal, target.adopted)?,
    );
    let result = store.change_worksheet(id, proposal, &edit)?;
    edit_report(store, id, proposal, result, include_hashes)
}

/// Runs a slide edit and reports it with the check state it leaves.
fn edit_slides(store: &Store, command: SlideCommand, include_hashes: bool) -> Result<Value> {
    let (target, kind) = match command {
        SlideCommand::Insert {
            target,
            from,
            place,
        } => {
            let position = match (place.after, place.before) {
                (Some(after), _) => SlidePosition::After(after),
                (None, Some(before)) => SlidePosition::Before(before),
                (None, None) => unreachable!("clap requires --after or --before"),
            };
            (target, SlideEditKind::Insert { from, position })
        }
        SlideCommand::Add {
            target,
            layout,
            place,
        } => {
            let position = match (place.after, place.before) {
                (Some(after), _) => SlidePosition::After(after),
                (None, Some(before)) => SlidePosition::Before(before),
                (None, None) => unreachable!("clap requires --after or --before"),
            };
            (target, SlideEditKind::Add { layout, position })
        }
        SlideCommand::Delete { target, slide } => (target, SlideEditKind::Delete { slide }),
        SlideCommand::Move {
            target,
            slide,
            place,
        } => {
            let position = match (place.after, place.before) {
                (Some(after), _) => SlidePosition::After(after),
                (None, Some(before)) => SlidePosition::Before(before),
                (None, None) => unreachable!("clap requires --after or --before"),
            };
            (target, SlideEditKind::Move { slide, position })
        }
        SlideCommand::Hide { target, slide } => (
            target,
            SlideEditKind::Visibility {
                slide,
                hidden: true,
            },
        ),
        SlideCommand::Show { target, slide } => (
            target,
            SlideEditKind::Visibility {
                slide,
                hidden: false,
            },
        ),
    };
    let edit = SlideEdit {
        kind,
        id: target.id.clone(),
        reason: target.reason.clone(),
        base: target.base.clone(),
        dry_run: target.dry_run,
    };
    let (id, proposal) = (
        target.document.as_str(),
        store.names_proposal(&target.document, target.proposal, target.adopted)?,
    );
    let result = store.edit_slides(id, proposal, &edit)?;
    edit_report(store, id, proposal, result, include_hashes)
}

/// Runs a shape edit and reports it with the check state it leaves.
fn edit_shapes(store: &Store, command: ShapeCommand, include_hashes: bool) -> Result<Value> {
    let properties = |place: Option<ShapePlace>,
                      fill: Option<&String>,
                      line: Option<&ShapeLine>,
                      name: Option<&String>| {
        let mut properties = serde_json::Map::new();
        if let Some(place) = place {
            for (key, value) in [
                ("left", place.left),
                ("top", place.top),
                ("width", place.width),
                ("height", place.height),
                ("rotation", place.rotation),
            ] {
                if let Some(value) = value {
                    properties.insert(key.into(), json!(value));
                }
            }
        }
        if let Some(fill) = fill {
            properties.insert("fill".into(), json!(fill));
        }
        if let Some(line) = line {
            if let Some(color) = &line.line {
                properties.insert("line".into(), json!(color));
            }
            if let Some(weight) = line.line_weight {
                properties.insert("line_weight".into(), json!(weight));
            }
        }
        if let Some(name) = name {
            properties.insert("name".into(), json!(name));
        }
        Value::Object(properties)
    };
    let framed = |frame: ShapeFrame| ShapePlace {
        left: Some(frame.left),
        top: Some(frame.top),
        width: Some(frame.width),
        height: Some(frame.height),
        rotation: frame.rotation,
    };
    let (target, operation) = match command {
        ShapeCommand::Update {
            target,
            shape,
            place,
            look,
            name,
        } => {
            let properties = properties(
                Some(place),
                look.fill.as_ref(),
                Some(&look.line),
                name.as_ref(),
            );
            (
                target,
                json!({"kind":"update_shape","shape":shape,"properties":properties}),
            )
        }
        ShapeCommand::Add {
            target,
            shape_type,
            name,
            place,
            look,
            text,
        } => {
            let mut operation = json!({"kind":"add_shape","shape_type":shape_type,"name":name,"properties":properties(Some(framed(place)), look.fill.as_ref(), Some(&look.line), None)});
            if let Some(text) = text {
                operation["text"] = json!(text);
            }
            (target, operation)
        }
        ShapeCommand::Delete { target, shape } => {
            (target, json!({"kind":"delete_shape","shape":shape}))
        }
        ShapeCommand::AddPicture {
            target,
            asset,
            name,
            description,
            place,
        } => {
            let mut operation = json!({"kind":"add_picture","asset":asset,"name":name,"properties":properties(Some(framed(place)), None, None, None)});
            if let Some(description) = description {
                operation["description"] = json!(description);
            }
            (target, operation)
        }
        ShapeCommand::ReplacePicture {
            target,
            shape,
            asset,
        } => (
            target,
            json!({"kind":"replace_picture","shape":shape,"asset":asset}),
        ),
        ShapeCommand::AddConnector {
            target,
            connector_type,
            name,
            from,
            from_site,
            to,
            to_site,
            line,
        } => (
            target,
            json!({"kind":"add_connector","connector_type":connector_type,"name":name,
                "begin":{"shape":from,"site":from_site},"end":{"shape":to,"site":to_site},
                "properties":properties(None, None, Some(&line), None)}),
        ),
    };
    let mut operation = operation;
    operation["slide"] = json!(target.slide);
    let request = ShapeRequest {
        operation,
        id: target.id.clone(),
        reason: target.reason.clone(),
        base: target.base.clone(),
        dry_run: target.dry_run,
    };
    let (id, proposal) = (
        target.document.as_str(),
        store.names_proposal(&target.document, target.proposal, target.adopted)?,
    );
    let result = store.edit_shapes(id, proposal, &request)?;
    edit_report(store, id, proposal, result, include_hashes)
}

fn add_image(store: &Store, command: ImageCommand, include_hashes: bool) -> Result<Value> {
    let (document, proposal, adopted, sheet, from, to, asset, name, id, reason, base, dry_run) =
        match command {
            ImageCommand::Add {
                document,
                proposal,
                adopted,
                sheet,
                from,
                to,
                asset,
                name,
                id,
                reason,
                base,
                dry_run,
            } => (
                document, proposal, adopted, sheet, from, to, asset, name, id, reason, base,
                dry_run,
            ),
            ImageCommand::Replace {
                document,
                proposal,
                adopted,
                sheet,
                drawing,
                asset,
                id,
                reason,
                base,
                dry_run,
            } => {
                let request = PictureRequest {
                    sheet,
                    drawing,
                    asset: Some(asset),
                    id,
                    reason,
                    base,
                    dry_run,
                };
                let (id, proposal) = (
                    document.as_str(),
                    store.names_proposal(&document, proposal, adopted)?,
                );
                let result = store.edit_picture(id, proposal, &request)?;
                return edit_report(store, id, proposal, result, include_hashes);
            }
        };
    let request = ImageRequest {
        sheet,
        from,
        to,
        asset,
        name,
        id,
        reason,
        base,
        dry_run,
    };
    let (id, proposal) = (
        document.as_str(),
        store.names_proposal(&document, proposal, adopted)?,
    );
    let result = store.add_image(id, proposal, &request)?;
    edit_report(store, id, proposal, result, include_hashes)
}

/// Which document an edit is of, as its command names it.
struct SettingTarget {
    document: String,
    proposal: bool,
    adopted: bool,
}

/// Whether [`cell_setting`] reads `command`.
fn is_cell_setting(command: &DocumentCommand) -> bool {
    matches!(
        command,
        DocumentCommand::Format(_)
            | DocumentCommand::Links { .. }
            | DocumentCommand::Notes { .. }
            | DocumentCommand::Validations { .. }
            | DocumentCommand::ConditionalFormats { .. }
            | DocumentCommand::Cells {
                command: CellCommand::Copy { .. },
            }
            | DocumentCommand::Tables {
                command: TableCommand::Convert { .. },
            }
    )
}

/// The edit of a command that sets formats, links, notes, validations or
/// conditional formats, copies cells or makes a table of them, and the
/// document it is of.
fn cell_setting(command: DocumentCommand) -> Result<(SettingTarget, CellSetting)> {
    let (cells, kind, settings) = match command {
        DocumentCommand::Format(args) => return Ok(format_edit(args)),
        DocumentCommand::Links { command } => link_settings(*command),
        DocumentCommand::Notes { command } => note_settings(*command),
        DocumentCommand::Validations { command } => validation_settings(*command)?,
        DocumentCommand::ConditionalFormats { command } => conditional_format_settings(*command)?,
        DocumentCommand::Cells {
            command:
                CellCommand::Copy {
                    cells,
                    to,
                    formats_only,
                    values_only,
                },
        } => {
            let target = SettingTarget {
                document: cells.document,
                proposal: cells.proposal,
                adopted: cells.adopted,
            };
            let request = CopyRequest {
                sheet: cells.sheet,
                range: cells.range,
                to,
                formats: !values_only,
                values: !formats_only,
                objects: !formats_only,
                id: cells.id,
                reason: cells.reason,
                base: cells.base,
                dry_run: cells.dry_run,
            };
            return Ok((target, CellSetting::Copy(Box::new(request))));
        }
        DocumentCommand::Tables {
            command: TableCommand::Convert { cells, name, style },
        } => {
            let settings = given(&[
                ("name", name.map(Value::from)),
                ("style", style.map(Value::from)),
            ]);
            (cells, "make_table", settings)
        }
        _ => anyhow::bail!("the command sets no format or object of cells"),
    };
    let (target, request) = object_request(cells, kind, settings);
    Ok((target, CellSetting::Object(Box::new(request))))
}

/// Records the edit of a command [`cell_setting`] reads.
fn record_cell_setting(
    store: &Store,
    target: &SettingTarget,
    edit: &CellSetting,
    include_hashes: bool,
) -> Result<Value> {
    let id = target.document.as_str();
    let proposal = store.names_proposal(id, target.proposal, target.adopted)?;
    let result = match edit {
        CellSetting::Format(request) => store.format_cells(id, proposal, request)?,
        CellSetting::Object(request) => store.edit_cell_objects(id, proposal, request)?,
        CellSetting::Copy(request) => store.copy_cells(id, proposal, request)?,
    };
    edit_report(store, id, proposal, result, include_hashes)
}

fn format_edit(args: FormatArgs) -> (SettingTarget, CellSetting) {
    let request = FormatRequest {
        sheet: args.sheet,
        range: args.range,
        from: args.from,
        wrap: args.wrap,
        shrink: args.shrink,
        horizontal: args.horizontal,
        vertical: args.vertical,
        bold: args.bold,
        italic: args.italic,
        strike: args.strike,
        underline: args.underline,
        fill: args.fill,
        number_format: args.number_format,
        borders: args.borders,
        row_height: args.row_height,
        column_width: args.column_width,
        merge: (args.merge || args.unmerge).then_some(args.merge),
        id: args.id,
        reason: args.reason,
        base: args.base,
        dry_run: args.dry_run,
    };
    let target = SettingTarget {
        document: args.document,
        proposal: args.proposal,
        adopted: args.adopted,
    };
    (target, CellSetting::Format(Box::new(request)))
}

fn object_request(
    cells: ObjectArgs,
    kind: &str,
    settings: Value,
) -> (SettingTarget, ObjectRequest) {
    let request = ObjectRequest {
        sheet: cells.sheet,
        range: cells.range,
        kind: kind.to_owned(),
        settings,
        id: cells.id,
        reason: cells.reason,
        base: cells.base,
        dry_run: cells.dry_run,
    };
    let target = SettingTarget {
        document: cells.document,
        proposal: cells.proposal,
        adopted: cells.adopted,
    };
    (target, request)
}

/// The settings a JSON object records, those given only.
fn given(pairs: &[(&str, Option<Value>)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .filter_map(|(key, value)| Some(((*key).to_owned(), value.clone()?)))
            .collect(),
    )
}

fn link_settings(command: LinkCommand) -> (ObjectArgs, &'static str, Value) {
    match command {
        LinkCommand::Set {
            cells,
            location,
            url,
            tooltip,
        } => (
            cells,
            "set_link",
            given(&[
                ("location", location.map(Value::from)),
                ("url", url.map(Value::from)),
                ("tooltip", tooltip.map(Value::from)),
            ]),
        ),
        LinkCommand::Clear { cells } => (cells, "clear_links", json!({})),
    }
}

fn note_settings(command: NoteCommand) -> (ObjectArgs, &'static str, Value) {
    match command {
        NoteCommand::Set {
            cells,
            text,
            author,
        } => (
            cells,
            "set_note",
            given(&[
                ("text", Some(Value::from(text))),
                ("author", author.map(Value::from)),
            ]),
        ),
        NoteCommand::Clear { cells } => (cells, "clear_notes", json!({})),
    }
}

/// The operator a rule records for the one an option names.
fn operator(name: &str) -> &'static str {
    match name {
        "not-between" => "notBetween",
        "equal" => "equal",
        "not-equal" => "notEqual",
        "greater" => "greaterThan",
        "less" => "lessThan",
        "greater-or-equal" => "greaterThanOrEqual",
        "less-or-equal" => "lessThanOrEqual",
        _ => "between",
    }
}

/// The formulas of the values `value1` and `value2` a rule compares with by
/// `compared`, the choice of an option: two for a range, else one.
fn compared_values(
    of: Compared,
    (option, compared): (&str, &str),
    value1: Option<&str>,
    value2: Option<&str>,
) -> Result<Vec<String>> {
    let mut values = vec![of.value(value1.unwrap_or_default(), "--value1")?];
    match (matches!(compared, "between" | "not-between"), value2) {
        (true, Some(value)) => values.push(of.value(value, "--value2")?),
        (true, None) => {
            return Err(invalid_rule(format!("{option} {compared} needs --value2")));
        }
        (false, Some(_)) => {
            return Err(invalid_rule(format!(
                "{option} {compared} compares with --value1 alone; --value2 goes with between and not-between"
            )));
        }
        (false, None) => {}
    }
    Ok(values)
}

fn validation_settings(command: ValidationCommand) -> Result<(ObjectArgs, &'static str, Value)> {
    let ValidationArgs {
        cells,
        list,
        source,
        kind,
        operator: compared,
        value1,
        value2,
        formula,
        allow_blank,
        error_style,
        prompt_title,
        prompt,
        error_title,
        error,
    } = match command {
        ValidationCommand::Set(rule) => *rule,
        ValidationCommand::Clear { cells } => return Ok((cells, "clear_validations", json!({}))),
    };
    let mut rule = given(&[
        ("allow_blank", allow_blank.map(Value::from)),
        ("error_style", error_style.map(Value::from)),
        ("prompt_title", prompt_title.map(Value::from)),
        ("prompt", prompt.map(Value::from)),
        ("error_title", error_title.map(Value::from)),
        ("error", error.map(Value::from)),
    ]);
    if let Some(items) = list {
        rule["type"] = json!("list");
        rule["formula1"] = json!(list_formula(&items)?);
    } else if let Some(source) = source {
        rule["type"] = json!("list");
        rule["formula1"] = json!(rule_formula(&source, "--source", true)?);
    } else if let Some(formula) = formula {
        rule["type"] = json!("custom");
        rule["formula1"] = json!(rule_formula(&formula, "--formula", false)?);
    } else if let Some(kind) = kind {
        rule["type"] = json!(if kind == "text-length" {
            "textLength"
        } else {
            kind.as_str()
        });
        let compared = compared.as_deref().unwrap_or("between");
        rule["operator"] = json!(operator(compared));
        let values = compared_values(
            Compared::of_type(&kind),
            ("--operator", compared),
            value1.as_deref(),
            value2.as_deref(),
        )?;
        for (key, value) in ["formula1", "formula2"].into_iter().zip(values) {
            rule[key] = json!(value);
        }
    } else {
        return Err(invalid_rule("give --list, --source, --type or --formula"));
    }
    Ok((cells, "set_validation", json!({"rule":rule})))
}

fn conditional_format_settings(
    command: ConditionalFormatCommand,
) -> Result<(ObjectArgs, &'static str, Value)> {
    let ConditionalFormatCommand::Add {
        cells,
        formula,
        cell_is,
        value1,
        value2,
        fill,
        font_color,
        bold,
        italic,
        strike,
        number_format,
        stop,
    } = command
    else {
        let ConditionalFormatCommand::Clear { cells } = command else {
            unreachable!()
        };
        return Ok((cells, "clear_conditional_formats", json!({})));
    };
    let format = given(&[
        ("fill", fill.map(Value::from)),
        ("font_color", font_color.map(Value::from)),
        ("bold", bold.then_some(Value::from(true))),
        ("italic", italic.then_some(Value::from(true))),
        ("strike", strike.then_some(Value::from(true))),
        ("number_format", number_format.map(Value::from)),
    ]);
    if format.as_object().is_none_or(|f| f.is_empty()) {
        return Err(invalid_rule(
            "give the format: --fill, --font-color, --bold, --italic, --strike or --number-format",
        ));
    }
    let mut rule = json!({"format":format});
    if let Some(formula) = formula {
        rule["type"] = json!("expression");
        rule["formulas"] = json!([rule_formula(&formula, "--formula", false)?]);
    } else if let Some(compared) = cell_is {
        rule["type"] = json!("cellIs");
        rule["operator"] = json!(operator(&compared));
        rule["formulas"] = json!(compared_values(
            Compared::Cell,
            ("--cell-is", &compared),
            value1.as_deref(),
            value2.as_deref(),
        )?);
    }
    if stop {
        rule["stop"] = json!(true);
    }
    Ok((cells, "add_conditional_format", json!({"rule":rule})))
}

fn shift_cells(store: &Store, command: CellCommand, include_hashes: bool) -> Result<Value> {
    let (cells, insertion, shift) = match command {
        CellCommand::Insert { cells, shift } => (cells, true, shift),
        CellCommand::Delete { cells, shift } => (cells, false, shift),
        copy @ CellCommand::Copy { .. } => {
            let (target, edit) = cell_setting(DocumentCommand::Cells { command: copy })?;
            return record_cell_setting(store, &target, &edit, include_hashes);
        }
    };
    let request = CellRequest {
        sheet: cells.sheet,
        range: cells.range,
        insertion,
        shift,
        id: cells.id,
        reason: cells.reason,
        base: cells.base,
        dry_run: cells.dry_run,
        vba_unchanged: cells.vba_unchanged,
    };
    let (id, proposal) = (
        cells.document.as_str(),
        store.names_proposal(&cells.document, cells.proposal, cells.adopted)?,
    );
    let result = store.shift_cells(id, proposal, &request)?;
    edit_report(store, id, proposal, result, include_hashes)
}

/// The result of a command that edits the layout, the formats or the
/// objects of one document.
fn edit_result(store: &Store, command: DocumentCommand, include_hashes: bool) -> Result<Value> {
    Ok(match command {
        DocumentCommand::Rows { mut command } => {
            let renumber = match &mut command {
                RowCommand::Insert { renumber, .. } => renumber.take(),
                _ => None,
            };
            let (target, edit) = row_edit(command)?;
            let (id, proposal) = (
                target.document.as_str(),
                store.names_proposal(&target.document, target.proposal, target.adopted)?,
            );
            if renumber.is_some() {
                store.ensure_numbered_rows(id, proposal)?;
            }
            let mut result = store.edit_sheet(id, proposal, &edit)?;
            // Numbers written by hand into the running numbers of a table are
            // checked against the records around them; the rows are in
            // either way, so a check that cannot read them says nothing.
            if renumber.is_none()
                && matches!(edit.kind, EditKind::Insert { .. })
                && let Ok(warnings) = store.numbering_warnings(id, proposal, &edit.sheet, &result)
            {
                for warning in warnings {
                    match result["warnings"].as_array_mut() {
                        Some(list) => list.push(json!(warning)),
                        None => result["warnings"] = json!([warning]),
                    }
                }
            }
            // The numbers are written once the rows are there: a repeat of
            // the command finds the rows and leaves the numbers as they are.
            if let Some(column) = renumber.filter(|_| result["state"] == "written") {
                match store.renumber_inserted(
                    id,
                    proposal,
                    &edit.sheet,
                    &column,
                    &result,
                    &edit.reason,
                ) {
                    Ok(mut renumbered) => {
                        if let Some(content) =
                            renumbered.as_object_mut().and_then(|r| r.remove("content"))
                        {
                            result["content"] = content;
                        }
                        // The column numbered is no longer one left empty.
                        if let (Some(left), Some(letters)) = (
                            result.get_mut("left_empty").and_then(Value::as_object_mut),
                            renumbered["column"].as_str(),
                        ) {
                            for columns in left.values_mut().filter_map(Value::as_object_mut) {
                                columns.remove(letters);
                            }
                            left.retain(|_, columns| {
                                columns.as_object().is_some_and(|c| !c.is_empty())
                            });
                            if left.is_empty() {
                                result.as_object_mut().unwrap().remove("left_empty");
                            }
                        }
                        result["renumbered"] = renumbered;
                    }
                    // The rows are inserted: the reply says so, and why the
                    // numbers were not written.
                    Err(error) => {
                        result["renumbered"] = json!({
                            "state": "not_written",
                            "error": rejection(&error).cloned().unwrap_or_else(|| json!({"message": format!("{error:#}")})),
                            "detail": "The rows are inserted; the numbers were not written. Write them with documents values, at the addresses the sheet shows now.",
                        });
                    }
                }
            }
            edit_report(store, id, proposal, result, include_hashes)?
        }
        DocumentCommand::Columns { command } => {
            let (target, edit) = column_edit(command)?;
            edit_sheet(store, target, edit, include_hashes)?
        }
        DocumentCommand::Sheets { command } => add_sheet(store, command, include_hashes)?,
        DocumentCommand::Slides { command } => edit_slides(store, command, include_hashes)?,
        DocumentCommand::Shapes { command } => edit_shapes(store, command, include_hashes)?,
        DocumentCommand::Images { command } => add_image(store, command, include_hashes)?,
        DocumentCommand::Cells { command } => shift_cells(store, command, include_hashes)?,
        command @ (DocumentCommand::Format(_)
        | DocumentCommand::Links { .. }
        | DocumentCommand::Notes { .. }
        | DocumentCommand::Validations { .. }
        | DocumentCommand::ConditionalFormats { .. }) => {
            let (target, edit) = cell_setting(command)?;
            record_cell_setting(store, &target, &edit, include_hashes)?
        }
        DocumentCommand::Drawings { command } => place_drawing(store, command, include_hashes)?,
        DocumentCommand::Tables { command } => add_table(store, command, include_hashes)?,
        _ => anyhow::bail!("the command edits no layout, format or object of a document"),
    })
}

/// The command `step` names with its options, on the document `named`; a
/// reference in it is to the `results` of the steps before, none for a
/// command that is no step of a plan.
fn edit_command(
    step: &Value,
    named: &[String],
    results: Option<&[Value]>,
) -> Result<DocumentCommand> {
    let (name, arguments) = edit_steps::command_line(step, named, results)?;
    let given: Vec<std::ffi::OsString> = arguments.iter().map(Into::into).collect();
    arguments::ensure_no_control(&given).map_err(|message| {
        anyhow::Error::new(Rejection(
            json!({"code":"invalid_arguments","message":message}),
        ))
    })?;
    let cli = <Cli as clap::Parser>::try_parse_from(&given).map_err(|error| {
        let (message, mut details) = arguments::invalid(&error, &given);
        details["code"] = json!("invalid_arguments");
        details["message"] = json!(message);
        // The options as the step gives them, not those of the command line.
        details["accepted"] = json!(edit_steps::accepted(&name, results.is_none()));
        anyhow::Error::new(Rejection(details))
    })?;
    let Command::Documents { command, .. } = cli.command else {
        anyhow::bail!("a step is a documents command");
    };
    Ok(command)
}

/// The most steps one plan runs.
const MOST_STEPS: usize = 100;

/// Seconds export waits for Office to render each place it changed.
const RENDER_TIMEOUT: u64 = 120;

/// Runs the steps of the file `path` on one document, each an edit command
/// of it, and writes them together: a step refused brings the document back
/// to what it was before the first.
fn run_steps(
    store: &Store,
    id: &str,
    is_proposal: bool,
    path: &std::path::Path,
    dry_run: bool,
    include_hashes: bool,
) -> Result<Value> {
    let plan = steps_file(path)?;
    let invalid = |message: &str| {
        anyhow::Error::new(Rejection(json!({"code":"invalid_steps","message":message})))
    };
    validate("edit-steps", &plan).map_err(|error| {
        invalid(&format!(
            "the steps do not follow documents schema edit-steps: {error:#}"
        ))
    })?;
    let steps = array(&plan["steps"])?;
    operation_log::run_for(steps.iter().find_map(|step| step["actor"].as_str()));
    if steps.len() > MOST_STEPS {
        return Err(invalid(&format!(
            "a plan runs at most {MOST_STEPS} steps; give the rest in another"
        )));
    }
    // The steps name the one of the two the plan was given, whichever else
    // the document has.
    let named: Vec<String> = if is_proposal {
        vec![id.to_owned(), "--proposal".into()]
    } else {
        vec![id.to_owned(), "--adopted".into()]
    };
    let run = |tried: &dyn Fn() -> Result<()>| {
        let mut results: Vec<Value> = vec![];
        // The edits of the steps waiting to be recorded together, and the step
        // each is of.
        let mut batch: Option<SettingBatch> = None;
        let mut waiting: Vec<usize> = vec![];
        let record = |batch: &mut Option<SettingBatch>,
                      waiting: &mut Vec<usize>,
                      results: &mut Vec<Value>,
                      now: usize| {
            let steps = std::mem::take(waiting);
            match batch.take().map(|batch| store.record_batch(&batch)) {
                None => Ok(()),
                Some(Ok(told)) => {
                    for (edit, notices) in told {
                        add_notices(&mut results[steps[edit]], notices);
                    }
                    Ok(())
                }
                Some(Err(refusal)) => {
                    Err((refusal.edit.map_or(now, |edit| steps[edit]), refusal.error))
                }
            }
        };
        let mut refused: Option<(usize, anyhow::Error)> = None;
        for (index, step) in steps.iter().enumerate() {
            let name = step["command"].as_str().unwrap_or_default().to_owned();
            let outcome = (|| -> Result<Value, (usize, anyhow::Error)> {
                let of_this = |error: anyhow::Error| (index, error);
                // Values take their edits here, based on the document as the
                // steps before leave it.
                if let Some(request) = edit_steps::values_request(step, &results) {
                    let mut request = request.map_err(of_this)?;
                    record(&mut batch, &mut waiting, &mut results, index)?;
                    let (base, source) = store.edit_bases(id, is_proposal).map_err(of_this)?;
                    request["base"] = json!(base);
                    request["source_sha256"] = json!(source);
                    return store
                        .edit_values(id, is_proposal, &request, false)
                        .map_err(of_this);
                }
                let command = edit_command(step, &named, Some(&results)).map_err(of_this)?;
                if is_cell_setting(&command) {
                    let (target, edit) = cell_setting(command).map_err(of_this)?;
                    if edit.waits() {
                        loop {
                            if batch.is_none() {
                                let new = store.setting_batch(id, is_proposal, &edit);
                                batch = Some(new.map_err(of_this)?);
                            }
                            let gathered = batch.as_mut().expect("made above");
                            let added = gathered.add(store, &edit, &Unwritten::new());
                            let Some(result) = added.map_err(of_this)? else {
                                record(&mut batch, &mut waiting, &mut results, index)?;
                                continue;
                            };
                            if result["state"] == "written" {
                                waiting.push(index);
                            }
                            return Ok(result);
                        }
                    }
                    record(&mut batch, &mut waiting, &mut results, index)?;
                    return record_cell_setting(store, &target, &edit, false).map_err(of_this);
                }
                record(&mut batch, &mut waiting, &mut results, index)?;
                edit_result(store, command, false).map_err(of_this)
            })();
            // An edit that waits is tried with those recorded with it.
            let outcome = match outcome {
                Ok(_) if waiting.last() != Some(&index) => {
                    tried().map_err(|error| (index, error)).and(outcome)
                }
                outcome => outcome,
            };
            match outcome {
                Ok(mut result) => {
                    without_reply(&mut result);
                    result["step"] = json!(index + 1);
                    result["command"] = json!(name);
                    results.push(result);
                }
                Err(refusal) => {
                    // An edit of a step before that still waits may be refused
                    // too: the first refusal is the one told.
                    let earlier = record(&mut batch, &mut waiting, &mut results, index).err();
                    refused = Some(earlier.unwrap_or(refusal));
                    break;
                }
            }
        }
        if refused.is_none() {
            let last = steps.len().saturating_sub(1);
            refused = record(&mut batch, &mut waiting, &mut results, last)
                .and_then(|()| tried().map_err(|error| (last, error)))
                .err();
        }
        if let Some((index, error)) = refused {
            let name = steps[index]["command"].as_str().unwrap_or_default();
            let mut payload = rejection(&error).cloned().unwrap_or_else(
                || json!({"code":"operation_failed","message":format!("{error:#}")}),
            );
            // A file a step names by a relative path is read from the
            // folder arp4 runs in, not from the folder of the steps file.
            let missing = error.chain().any(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
            });
            if missing && let Ok(folder) = std::env::current_dir() {
                payload["paths"] = json!(format!(
                    "a relative path in a step is read from the folder arp4 runs in, {}, not from the folder of the steps file: give the path from there, or an absolute path",
                    folder.display()
                ));
            }
            return Err(Rejection(json!({"code":"step_failed","message":format!("step {} ({name}) was refused, so no step of the plan is recorded; correct it by error and run the plan again", index + 1),"step":index + 1,"command":name,"error":payload,"completed":index})).into());
        }
        Ok(results)
    };
    // The values a step reads from the standard input are read once.
    let again = steps.iter().all(|step| step["values"] != "-");
    let mut results = store.steps_as_one(id, is_proposal, dry_run, again, run)?;
    if dry_run {
        // The steps ran and were taken back: none is written.
        for result in &mut results {
            if result["state"] == "written" {
                result["state"] = json!("planned");
            }
        }
    }
    let state = if results.iter().all(|result| result["state"] == "unchanged") {
        "unchanged"
    } else if dry_run {
        "planned"
    } else {
        "written"
    };
    let result = json!({"state":state,"steps":results});
    edit_report(store, id, is_proposal, result, include_hashes)
}

/// Takes from the `result` of one of several edits what is of the document
/// as that edit alone left it: the reply tells it once, for all of them.
fn without_reply(result: &mut Value) {
    if let Some(members) = result.as_object_mut() {
        for key in [
            "check",
            "next_actions",
            "content",
            "base",
            "document_id",
            "ok",
            "detail",
        ] {
            members.remove(key);
        }
    }
}

/// Adds to the `result` of an edit what the trial write told of it.
fn add_notices(result: &mut Value, notices: Value) {
    if let (Some(result), Value::Object(notices)) = (result.as_object_mut(), notices) {
        result.extend(notices);
    }
}

/// The characters of what a script printed that its response keeps.
const MOST_PRINTED: usize = 4000;

/// What `documents script run` was given.
struct ScriptRequest<'a> {
    file: &'a std::path::Path,
    arguments: &'a [String],
    reason: &'a str,
    actor: &'a str,
    dry_run: bool,
    /// The number of values the run is to write, when the request tells it.
    expect_values: Option<usize>,
}

/// The document a script reads and edits, serving the functions of the
/// script: the cells as every pending change leaves them, the value edits
/// waiting to be written together, and what was written.
struct ScriptHost<'a> {
    store: &'a Store,
    id: &'a str,
    proposal: bool,
    reason: &'a str,
    actor: &'a str,
    /// The worksheets as they stand, read again after each write, and where
    /// each cell of a sheet written to is by its address.
    sheets: Option<Vec<Value>>,
    places: BTreeMap<String, HashMap<String, usize>>,
    /// The value edits not written yet, null for one a later write of its
    /// cell took back, and where each cell's edit is.
    pending: Vec<Value>,
    placed: Unwritten,
    /// Whether the workbook counts its dates from 1904, once it is read.
    date1904: Option<bool>,
    /// What was written: the number of cells given other values, each with
    /// what it held before the script, and the results of the commands.
    values: usize,
    given: BTreeMap<(String, (u32, u32)), Value>,
    written: Vec<Value>,
    /// The edits written that `written` does not list: the reply to each
    /// request lists the first ones alone.
    unlisted: usize,
    commands: Vec<Value>,
    /// The edits of commands waiting to be recorded together, and for each
    /// the number of its call and the place of its result in `commands`.
    batch: Option<SettingBatch>,
    waiting: Vec<(usize, usize)>,
    /// The calls that gave such an edit.
    asked: usize,
    gathering: Gathering,
    /// The call whose edit the trial write refused, after the script went
    /// on: the script is run again to refuse it there.
    refused: Option<(usize, Value)>,
    /// The headings of the tables read whose value a record is without, each
    /// with why.
    missing: BTreeMap<String, String>,
    /// The formulas the script was given without their results.
    uncalculated: BTreeSet<String>,
}

/// How a run of a script records the edits that can wait for others.
enum Gathering {
    /// Together, as late as what the script reads allows.
    Together,
    /// Together, but for the one of the call numbered so, which is refused
    /// for the reason a run before found.
    Refusing(usize, Value),
    /// Each when it is given: the script went on after a refusal.
    OneByOne,
}

impl ScriptHost<'_> {
    fn refusal(code: &str, message: String) -> anyhow::Error {
        Rejection(json!({"code":code,"message":message})).into()
    }

    fn sheets(&mut self) -> Result<&Vec<Value>> {
        if self.sheets.is_none() {
            self.sheets = Some(self.store.shown_sheets(self.id, self.proposal)?);
            self.places.clear();
        }
        Ok(self.sheets.as_ref().expect("read above"))
    }

    fn sheet(&mut self, name: &str) -> Result<&Value> {
        let (store, id, proposal) = (self.store, self.id, self.proposal);
        let sheets = self.sheets()?;
        sheets
            .iter()
            .find(|sheet| sheet["name"] == name)
            .ok_or_else(|| {
                let names = sheets.iter().map(|sheet| sheet["name"].clone()).collect();
                store.unknown_sheet(id, proposal, name, names)
            })
    }

    /// Whether the values waiting are of after the edits waiting: one of
    /// those depends on the values of its cells as it was given.
    fn values_after(&self) -> bool {
        self.batch.as_ref().is_some_and(SettingBatch::reads)
    }

    /// Writes the edits waiting, then the values waiting: those given before
    /// an edit that depends on them were written when it was given, and a
    /// date is read with the number format an edit waiting gives its cell.
    fn flush(&mut self) -> Result<()> {
        self.flush_batch()?;
        self.flush_values()
    }

    /// Records the edits waiting, together.
    fn flush_batch(&mut self) -> Result<()> {
        let Some(batch) = self.batch.take() else {
            return Ok(());
        };
        let calls = std::mem::take(&mut self.waiting);
        if batch.pastes() {
            self.sheets = None;
        }
        match self.store.record_batch(&batch) {
            Ok(told) => {
                for (edit, notices) in told {
                    if let Some(result) = self.commands.get_mut(calls[edit].1) {
                        add_notices(result, notices);
                    }
                }
                Ok(())
            }
            Err(refusal) => {
                if let (Some(edit), Some(payload)) = (refusal.edit, rejection(&refusal.error)) {
                    self.refused = Some((calls[edit].0, payload.clone()));
                }
                Err(refusal.error)
            }
        }
    }

    /// Writes what waits that changes the cells a script reads: the values,
    /// and the edits that give cells values or are of before them.
    fn flush_cells(&mut self) -> Result<()> {
        if self.batch.as_ref().is_some_and(SettingBatch::pastes) {
            return self.flush();
        }
        self.flush_given()
    }

    /// Writes the values waiting, and before them the edits waiting that
    /// they are of after: one that depends on the values of its cells, or
    /// for a date any, as its cell may be given its number format.
    fn flush_given(&mut self) -> Result<()> {
        let dates = |edit: &Value| edit["after"].as_str().is_some_and(typed_date);
        if self.batch.is_some()
            && !self.placed.is_empty()
            && (self.values_after() || self.pending.iter().any(dates))
        {
            return self.flush();
        }
        self.flush_values()
    }

    /// Records `edit`, or lets it wait for others.
    fn setting(&mut self, target: &SettingTarget, edit: &CellSetting) -> Result<Value> {
        let call = self.asked;
        self.asked += 1;
        if let Gathering::Refusing(refused, payload) = &self.gathering
            && *refused == call
        {
            return Err(Rejection(payload.clone()).into());
        }
        if matches!(self.gathering, Gathering::OneByOne) || !edit.waits() {
            self.flush()?;
            if edit.pastes() {
                self.sheets = None;
            }
            return record_cell_setting(self.store, target, edit, false);
        }
        if edit.reads() && !self.values_after() {
            self.flush_given()?;
        }
        let mut result = loop {
            if self.batch.is_none() {
                self.batch = Some(self.store.setting_batch(self.id, self.proposal, edit)?);
            }
            let batch = self.batch.as_mut().expect("made above");
            match batch.add(self.store, edit, &self.placed)? {
                Some(result) => break result,
                None => self.flush()?,
            }
        };
        if result["state"] == "written" {
            self.waiting.push((call, self.commands.len()));
        }
        if self.proposal {
            result["proposal"] = json!(true);
        }
        Ok(result)
    }

    /// Writes the value edits waiting, as one request.
    fn flush_values(&mut self) -> Result<()> {
        if self.placed.is_empty() {
            self.pending.clear();
            return Ok(());
        }
        let edits: Vec<&Value> = self.pending.iter().filter(|edit| !edit.is_null()).collect();
        let (base, source) = self.store.edit_bases(self.id, self.proposal)?;
        let request = json!({"base":base,"source_sha256":source,"actor":self.actor,
            "reason":self.reason,"edits":edits});
        let result = self
            .store
            .edit_values(self.id, self.proposal, &request, false)?;
        // An edit giving a cell what it holds already is none of these.
        let more = result["written"]["more"].as_u64().unwrap_or(0) as usize;
        if let Some(edits) = result["written"]["edits"].as_array() {
            self.values += edits.len() + more;
            for (cell, index) in std::mem::take(&mut self.placed) {
                let edit = &self.pending[index];
                // A cell written again after the script read it is one cell,
                // and none when it is given back what it held.
                let Some(held) = self.given.get(&cell) else {
                    self.given.insert(cell, edit["before"].clone());
                    continue;
                };
                let formula = held.as_str().is_some_and(|text| text.starts_with('='));
                let back = edit["after"] == *held && (edit["formula"] == true) == formula;
                self.values = self.values.saturating_sub(1 + usize::from(back));
                if back {
                    self.given.remove(&cell);
                }
            }
            self.written.extend(edits.iter().cloned());
        }
        self.unlisted += more;
        self.pending.clear();
        self.placed.clear();
        self.sheets = None;
        Ok(())
    }

    /// Whether `cell` holds a value, a formula or a result of one.
    fn filled(cell: &Value) -> bool {
        !(cell["value"].is_null() && cell["formula"].is_null()) || cell["uncalculated"] == true
    }

    /// The formula of `cell` as a person writes it, with its equals sign.
    fn formula(cell: &Value) -> Value {
        match cell["formula"].as_str() {
            Some(formula) if formula.starts_with('=') => json!(formula),
            Some(formula) => json!(format!("={formula}")),
            None => Value::Null,
        }
    }

    /// What the cell `address` of `sheet` holds now, its formula or else its
    /// value, and whether it is a formula.
    fn held(&mut self, sheet: &str, address: &str) -> Result<(Value, bool)> {
        // What a copy waiting left in the cell is not in the document yet.
        if let Some(batch) = &self.batch {
            match batch.left_at(sheet, arp4_cli::excel::coordinate(address)?) {
                Left::Holds(value) => return Ok((value.clone(), false)),
                Left::Unsettled => self.flush()?,
                Left::Nothing => {}
            }
        }
        // A write since the cells were read leaves them to be read again.
        self.sheet(sheet)?;
        if !self.places.contains_key(sheet) {
            let cells = array(&self.sheet(sheet)?["cells"])?.iter().enumerate();
            let places = cells
                .filter_map(|(index, cell)| Some((cell["address"].as_str()?.to_owned(), index)))
                .collect();
            self.places.insert(sheet.to_owned(), places);
        }
        let place = self.places[sheet].get(address).copied();
        let found = match place {
            Some(index) => Some(&self.sheet(sheet)?["cells"][index]),
            None => None,
        };
        Ok(match found {
            Some(cell) if cell["formula"].is_string() => (Self::formula(cell), true),
            Some(cell) => (cell["value"].clone(), false),
            None => (Value::Null, false),
        })
    }

    fn set(&mut self, sheet: &str, cell: &str, value: &Value, formula: bool) -> Result<()> {
        let address = cell.trim().to_uppercase();
        if arp4_cli::excel::coordinate(&address).is_err() {
            return Err(Self::refusal(
                "invalid_cell",
                format!("{cell} is no cell address; write takes one cell, such as C12"),
            ));
        }
        if !(value.is_null() || value.is_string() || value.is_number() || value.is_boolean()) {
            return Err(Self::refusal(
                "invalid_value",
                format!("the value for {address} is a text, a number, True, False or None"),
            ));
        }
        let (column, row) = arp4_cli::excel::coordinate(&address)?;
        let key = (sheet.to_owned(), (row, column));
        let (before, holds_formula) = self.held(sheet, &address)?;
        // Writing what the cell holds is no edit, and takes back the one of
        // a write before: the last write of a cell is what it holds.
        let same = before == *value && (!formula || holds_formula);
        if let Some(&index) = self.placed.get(&key) {
            if same {
                self.placed.remove(&key);
                self.pending[index] = Value::Null;
                return Ok(());
            }
            let edit = &mut self.pending[index];
            edit["after"] = value.clone();
            edit.as_object_mut().map(|edit| edit.remove("formula"));
            if formula {
                edit["formula"] = json!(true);
            }
            return Ok(());
        }
        if same {
            return Ok(());
        }
        let mut edit = json!({"sheet":sheet,"cell":address,"before":before,"after":value});
        if formula {
            edit["formula"] = json!(true);
        }
        self.placed.insert(key, self.pending.len());
        self.pending.push(edit);
        Ok(())
    }

    /// The records under the headings of `sheet`: each a mapping of the
    /// headings to the values of its row, with the row and its cells.
    fn table(&mut self, sheet: &str, header: &Value) -> Result<Value> {
        let cells = array(&self.sheet(sheet)?["cells"])?.clone();
        let mut held: std::collections::BTreeMap<(u32, u32), &Value> = Default::default();
        for cell in &cells {
            if !Self::filled(cell) {
                continue;
            }
            let (column, row) = arp4_cli::excel::coordinate(string(&cell["address"])?)?;
            held.insert((row, column), cell);
        }
        let first_row = held.keys().next().map(|(row, _)| *row);
        let (top, bounds) = match header {
            Value::Null => (first_row, None),
            Value::Number(row) => (row.as_u64().and_then(|row| u32::try_from(row).ok()), None),
            Value::String(range) => {
                let (start, end) = range.split_once(':').unwrap_or((range, range));
                match (
                    arp4_cli::excel::coordinate(start.trim()),
                    arp4_cli::excel::coordinate(end.trim()),
                ) {
                    (Ok(a), Ok(b)) if a.1 == b.1 => (Some(a.1), Some((a.0.min(b.0), a.0.max(b.0)))),
                    _ => (None, None),
                }
            }
            _ => (None, None),
        };
        let Some(top) = top.filter(|top| held.range((*top, 0)..(*top + 1, 0)).next().is_some())
        else {
            return Err(Self::refusal(
                "invalid_header",
                format!(
                    "header names the row of the table's headings in {sheet}: its number, such as 3, or its cells, such as B3:F3; without it the first row holding a value is taken"
                ),
            ));
        };
        // The headings: the cells of the row within the bounds, or from its
        // first value to the first empty cell after it.
        let mut headings: Vec<(u32, String, String)> = vec![];
        let mut last = None;
        let mut past = vec![];
        let mut uncalculated = vec![];
        let mut known = BTreeSet::new();
        for ((_, column), cell) in held.range((top, 0)..(top + 1, 0)) {
            if bounds.is_some_and(|(left, right)| !(left..=right).contains(column)) {
                continue;
            }
            let heading = match &cell["value"] {
                Value::String(text) => text.trim().to_owned(),
                // A formula without its result is told apart by its text.
                Value::Null => {
                    uncalculated.push(format!("{sheet}!{}", string(&cell["address"])?));
                    Self::formula(cell).as_str().unwrap_or_default().to_owned()
                }
                other => other.to_string(),
            };
            // A formula that shows nothing heads nothing, as an empty cell.
            if heading.is_empty() {
                continue;
            }
            if bounds.is_none() && last.is_some_and(|last| *column != last + 1) {
                past.push((heading, string(&cell["address"])?));
                continue;
            }
            last = Some(*column);
            if !known.insert(heading.clone()) {
                return Err(Self::refusal(
                    "invalid_header",
                    format!(
                        "the heading {heading} is twice in row {top} of {sheet}; read the cells with cells() and write them with write()"
                    ),
                ));
            }
            let letters: String = string(&cell["address"])?
                .chars()
                .take_while(char::is_ascii_alphabetic)
                .collect();
            headings.push((*column, letters, heading));
        }
        // Why a record is without the value of a heading: that of the first.
        let mut without: BTreeMap<String, String> = BTreeMap::new();
        past.retain(|(heading, _)| !known.contains(heading));
        if let (Some((first, _, _)), Some((_, end))) = (headings.first(), past.last()) {
            let whole = format!("{}{top}:{end}", arp4_cli::excel::column_name(*first)?);
            for (heading, _) in &past {
                without.entry(heading.clone()).or_insert_with(|| format!("it is past an empty cell of row {top} of {sheet}, where the headings end: read the table with table({sheet:?}, header=\"{whole}\")"));
            }
        }
        let mut records = vec![];
        let mut row = top + 1;
        loop {
            let mut record = serde_json::Map::new();
            let mut places = serde_json::Map::new();
            let mut any = false;
            for (column, letters, heading) in &headings {
                let cell = held.get(&(row, *column));
                any |= cell.is_some();
                places.insert(heading.clone(), json!(format!("{letters}{row}")));
                // A record is without a result it cannot tell, so that a
                // condition on it fails rather than chooses no cell.
                if cell.is_some_and(|cell| cell["uncalculated"] == true) {
                    without.entry(heading.clone()).or_insert_with(|| {
                        format!("the result of the formula in {letters}{row} of {sheet} is known once Excel calculates it: {WITHOUT_RESULTS}")
                    });
                    self.uncalculated.insert(format!("{sheet}!{letters}{row}"));
                    continue;
                }
                let value = cell.map_or(Value::Null, |cell| cell["value"].clone());
                record.insert(heading.clone(), value);
            }
            if !any {
                break;
            }
            record.insert("_sheet".into(), json!(sheet));
            record.insert("_row".into(), json!(row));
            record.insert("_cells".into(), Value::Object(places));
            records.push(Value::Object(record));
            row += 1;
        }
        self.uncalculated.extend(uncalculated);
        self.missing.extend(without);
        Ok(Value::Array(records))
    }

    fn update(&mut self, record: &Value, values: &Value, formula: bool) -> Result<()> {
        let (Some(sheet), Some(places), Some(values)) = (
            record["_sheet"].as_str(),
            record["_cells"].as_object(),
            values.as_object(),
        ) else {
            return Err(Self::refusal(
                "invalid_record",
                "update takes a record of table() and a dict of headings to values, such as update(record, {\"数量\": 5})".into(),
            ));
        };
        for (heading, value) in values {
            let Some(address) = places.get(heading).and_then(Value::as_str) else {
                let known: Vec<&String> = places.keys().collect();
                let why = self.missing.get(heading);
                let why = why.map_or(String::new(), |why| format!(": {why}"));
                return Err(Rejection(json!({"code":"heading_not_found","message":format!("the table has no heading {heading}{why}"),"headings":known})).into());
            };
            self.set(sheet, address, value, formula)?;
        }
        Ok(())
    }

    /// Runs the edit command `command` of documents with `options`.
    fn run(&mut self, command: &str, options: &Value) -> Result<Value> {
        let name = command
            .split_whitespace()
            .skip_while(|word| matches!(*word, "arp4" | "documents"))
            .collect::<Vec<_>>()
            .join(" ");
        let first = name.split_whitespace().next().unwrap_or_default();
        if first == "values" || !edit_steps::COMMANDS.contains(&first) {
            let known: Vec<&str> = edit_steps::COMMANDS
                .into_iter()
                .filter(|command| *command != "values")
                .collect();
            return Err(Rejection(json!({"code":"invalid_command","message":format!(
                "run takes an edit command of documents, such as run(\"rows insert\", sheet=.., after=..) or run(\"format\", sheet=.., range=.., bold=True); values are written with write() and update(), not {command}"
            ),"accepted":known})).into());
        }
        let mut step = options.clone();
        step["command"] = json!(name);
        if step.get("reason").is_none() && edit_steps::takes(&name, "reason") {
            step["reason"] = json!(self.reason);
        }
        let named: Vec<String> = vec![
            self.id.to_owned(),
            if self.proposal {
                "--proposal"
            } else {
                "--adopted"
            }
            .into(),
        ];
        let command = edit_command(&step, &named, None)?;
        // An edit of cells that moves none waits for others to be recorded
        // with; the others change where the cells the script reads are.
        let mut result = if is_cell_setting(&command) {
            let (target, edit) = cell_setting(command)?;
            self.setting(&target, &edit)?
        } else {
            self.flush()?;
            self.sheets = None;
            // The cells may be at other addresses after it.
            self.given.clear();
            edit_result(self.store, command, false)?
        };
        without_reply(&mut result);
        result["command"] = json!(name);
        self.commands.push(result.clone());
        Ok(result)
    }

    fn serve(&mut self, function: &str, given: &Value) -> Result<Value> {
        // An edit given before was refused: the script is run again to be
        // told so at that call, and what it does now is not kept.
        anyhow::ensure!(self.refused.is_none(), "an edit given before was refused");
        Ok(match function {
            "sheets" => self
                .sheets()?
                .iter()
                .map(|sheet| sheet["name"].clone())
                .collect(),
            "cells" => {
                self.flush_cells()?;
                let sheet = string(&given["sheet"])?;
                let cells = array(&self.sheet(sheet)?["cells"])?;
                let mut shown = vec![];
                let mut uncalculated = vec![];
                for cell in cells {
                    if !Self::filled(cell) {
                        continue;
                    }
                    if cell["uncalculated"] == true {
                        uncalculated.push(format!("{sheet}!{}", string(&cell["address"])?));
                    }
                    let (_, row) = arp4_cli::excel::coordinate(string(&cell["address"])?)?;
                    let letters: String = string(&cell["address"])?
                        .chars()
                        .take_while(char::is_ascii_alphabetic)
                        .collect();
                    shown.push(json!({"address":cell["address"],"row":row,"column":letters,
                        "value":cell["value"],"formula":Self::formula(cell),
                        "number_format":cell["number_format"]}));
                }
                self.uncalculated.extend(uncalculated);
                Value::Array(shown)
            }
            "table" => {
                self.flush_cells()?;
                self.table(string(&given["sheet"])?, &given["header"])?
            }
            "date" => {
                let date1904 = match self.date1904 {
                    Some(date1904) => date1904,
                    None => {
                        let sheets = self.sheets()?;
                        let date1904 = sheets.iter().any(|sheet| sheet["date1904"] == true);
                        *self.date1904.insert(date1904)
                    }
                };
                match &given["value"] {
                    value @ Value::Number(_) => json!(arp4_cli::excel::number_format::display(
                        value,
                        "yyyy/mm/dd",
                        date1904
                    )),
                    other => other.clone(),
                }
            }
            "write" => {
                self.set(
                    string(&given["sheet"])?,
                    string(&given["cell"])?,
                    &given["value"],
                    given["formula"] == true,
                )?;
                Value::Null
            }
            "update" => {
                self.update(&given["record"], &given["values"], given["formula"] == true)?;
                Value::Null
            }
            "run" => self.run(string(&given["command"])?, &given["options"])?,
            other => anyhow::bail!("the script has no function {other}"),
        })
    }
}

/// What a script chooses by in place of the result of a formula Excel has
/// not calculated since what it is calculated from changed.
const WITHOUT_RESULTS: &str = "choose by the columns it is calculated from, read the table before the script writes to them, or have Excel calculate the workbook as it is edited (documents export --calculate, then documents apply)";

/// Runs the script of `request` on one workbook and writes what it does
/// together: a script that fails, or an edit refused, brings the document
/// back to what it was. A run that wrote is kept for undo.
fn run_script(
    store: &Store,
    id: &str,
    is_proposal: bool,
    request: &ScriptRequest<'_>,
    include_hashes: bool,
) -> Result<Value> {
    let invalid = |message: String| {
        anyhow::Error::new(Rejection(
            json!({"code":"invalid_request","message":message}),
        ))
    };
    let source = if request.file.as_os_str() == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
        text
    } else {
        fs::read_to_string(request.file).map_err(|error| {
            invalid(format!("{:#}", arp4_cli::data::unread(error, request.file)))
        })?
    };
    let source = source.strip_prefix('\u{feff}').unwrap_or(&source);
    if arp4_cli::data::blank(request.reason) {
        return Err(Rejection(
            json!({"code":"invalid_reason","message":"--reason must not be empty"}),
        )
        .into());
    }
    let mut arguments = serde_json::Map::new();
    for argument in request.arguments {
        let Some((key, value)) = argument.split_once('=') else {
            return Err(invalid(format!(
                "--arg {argument} is <key>=<value>, read by the script as args[\"<key>\"]"
            )));
        };
        arguments.insert(key.to_owned(), json!(value));
    }
    let name = request.file.file_name().map_or_else(
        || "stdin".into(),
        |name| name.to_string_lossy().into_owned(),
    );
    let before_content = store.content_for_script(id, is_proposal)?;
    let before = store.document_files(id, is_proposal)?;
    let arguments = Value::Object(arguments);
    let host_for = |gathering: Gathering| ScriptHost {
        store,
        id,
        proposal: is_proposal,
        reason: request.reason,
        actor: request.actor,
        sheets: None,
        places: Default::default(),
        pending: vec![],
        placed: Default::default(),
        date1904: None,
        values: 0,
        given: Default::default(),
        written: vec![],
        unlisted: 0,
        commands: vec![],
        batch: None,
        waiting: vec![],
        asked: 0,
        gathering,
        refused: None,
        missing: Default::default(),
        uncalculated: Default::default(),
    };
    let mut gathering = Gathering::Together;
    let result = loop {
        let mut host = host_for(gathering);
        let ran = store.edits_as_one(id, is_proposal, request.dry_run, |edits| {
            let evaluated = {
                let mut serve = |function: &str, given: Value| host.serve(function, &given);
                script::evaluate(&name, source, &arguments, &mut serve)
            }
            .and_then(|printed| {
                // The edits waiting when the script ends are written last.
                host.flush().map_err(|error| {
                    let refused = rejection(&error).cloned().unwrap_or_else(
                        || json!({"code":"operation_failed","message":format!("{error:#}")}),
                    );
                    anyhow::Error::new(Rejection(json!({"code":"script_failed","message":format!("the values the script set were refused, so nothing is recorded: {}", refused["message"].as_str().unwrap_or_default()),"error":refused})))
                })?;
                Ok(printed)
            });
            // Where the script failed with edits waiting, one of them may be
            // refused: that comes before what failed later.
            if evaluated.is_err() && host.refused.is_none() {
                host.flush().ok();
            }
            ensure!(host.refused.is_none(), "an edit recorded with others was refused");
            let mut result = script_result(&mut host, request, &evaluated?)?;
            let changes = script_changes(&host);
            if changes == 0 {
                // What the script wrote it took back.
                edits.take_back();
            } else if !request.dry_run {
                let run = store.keep_script_run(
                    edits,
                    id,
                    is_proposal,
                    &before,
                    &before_content,
                    &arp4_cli::documents::ScriptRun {
                        source,
                        name: &name,
                        reason: request.reason,
                        changes,
                    },
                )?;
                result["run"] = json!(run);
                result["undo"] = json!(suggest(
                    "documents script undo",
                    &[id],
                    if is_proposal { "--proposal" } else { "" }
                ));
            }
            Ok(result)
        });
        // An edit recorded with others was refused once the script had gone
        // on. Run again, the script is refused it where it gave it, as it is
        // when each edit is recorded at once.
        let Some((call, payload)) = host.refused.take() else {
            break ran.map_err(|error| match rejection(&error) {
                Some(payload) => Rejection(told_why(payload.clone(), &host.missing)).into(),
                None => error,
            })?;
        };
        gathering = match host.gathering {
            Gathering::Together => Gathering::Refusing(call, payload),
            _ => Gathering::OneByOne,
        };
    };
    edit_report(store, id, is_proposal, result, include_hashes)
}

/// How many changes the script `host` served leaves: the values it gave cells
/// and the commands that changed something.
fn script_changes(host: &ScriptHost<'_>) -> usize {
    let recorded = |result: &&Value| result["state"] != "unchanged";
    host.values + host.commands.iter().filter(recorded).count()
}

/// What the script `host` served did, for the reply, with what it `printed`;
/// refused where it wrote another number of values than it was to.
fn script_result(
    host: &mut ScriptHost<'_>,
    request: &ScriptRequest<'_>,
    printed: &str,
) -> Result<Value> {
    if let Some(expected) = request.expect_values
        && host.values != expected
    {
        // A condition that chose too many cells or too few: nothing is
        // recorded, and the first values written tell which were chosen.
        host.written.truncate(WRITTEN_LISTED);
        return Err(Rejection(json!({
            "code":"values_differ",
            "message":format!("the script wrote {} values, not the {expected} --expect-values names, so nothing is recorded: change the condition that chooses the cells, or --expect-values when the request names another number", host.values),
            "expected":expected,
            "values":host.values,
            "written":host.written,
        }))
        .into());
    }
    let changes = script_changes(host);
    if changes == 0 {
        host.written.clear();
        host.unlisted = 0;
    }
    let mut result = json!({
        "state":if changes == 0 {"unchanged"} else if request.dry_run {"planned"} else {"written"},
        "values":host.values,
        "commands":host.commands,
    });
    if !host.written.is_empty() {
        let more = host.written.len().saturating_sub(WRITTEN_LISTED) + host.unlisted;
        host.written.truncate(WRITTEN_LISTED);
        result["written"] = json!({"edits":host.written});
        if more > 0 {
            result["written"]["more"] = json!(more);
        }
    }
    if !host.uncalculated.is_empty() {
        // A condition on them may have chosen none of these cells.
        let listed: Vec<&String> = host.uncalculated.iter().take(WRITTEN_LISTED).collect();
        result["not_calculated"] = json!({"cells":listed,"detail":format!("The result of each of these formulas is known once Excel calculates it: cells() gave None as its value, and table() left it out of its record. Where the script is to choose or calculate by one, {WITHOUT_RESULTS}.")});
        if host.uncalculated.len() > WRITTEN_LISTED {
            result["not_calculated"]["more"] = json!(host.uncalculated.len() - WRITTEN_LISTED);
        }
    }
    if !printed.is_empty() {
        // What print wrote, to the characters a response has room for; the
        // rest is left out and told.
        let kept: String = printed.chars().take(MOST_PRINTED).collect();
        result["output"] = json!(kept.lines().collect::<Vec<_>>());
        if kept.len() < printed.len() {
            result["output_omitted_chars"] = json!(printed.chars().count() - MOST_PRINTED);
        }
    }
    Ok(result)
}

/// The refusal `payload` of a script that failed for a heading a record is
/// without, with why it is, as `missing` tells it.
fn told_why(mut payload: Value, missing: &BTreeMap<String, String>) -> Value {
    let message = payload["message"].as_str().unwrap_or_default();
    let why = message
        .rsplit_once("KeyError: ")
        .and_then(|(_, key)| missing.get(key.trim_matches(['\'', '"'])));
    if let Some(why) = why {
        payload["message"] = json!(format!("{message}: {why}"));
    }
    payload
}

/// Refuses, before an edit given --export records anything, the export it
/// could not make: of a proposal, or to an output export would refuse.
fn exportable_after(store: &Store, request: &ExportRequest) -> Result<()> {
    let Some(path) = &request.after.export else {
        return Ok(());
    };
    let id = request.document.as_str();
    if store.names_proposal(id, request.proposal, request.adopted)? {
        return Err(Rejection(json!({
            "code":"invalid_request",
            "message":format!("--export writes back an adopted document, and {id} is a proposal: adopt it first (documents adopt), or run without --export"),
        }))
        .into());
    }
    store.check_export_output(id, path, "--export")
}

/// Where the command was given --export and its edit is recorded (`result`
/// tells it written, or unchanged as an edit given again), records the
/// review by its reviewer of the document and exports it, putting the export
/// in the reply under export and its next step in place of the edit's. The
/// edit is recorded already: an export refused is told in the reply, with
/// what to do, and the edit stays to export again or, as the undo of the
/// reply tells, to take back.
fn export_after(
    store: &Store,
    mut result: Value,
    request: &ExportRequest,
    include_hashes: bool,
) -> Value {
    let after = &request.after;
    let (Some(path), Some(reviewer)) = (&after.export, &after.reviewer) else {
        return result;
    };
    if !matches!(result["state"].as_str(), Some("written" | "unchanged")) {
        return result;
    }
    let id = request.document.as_str();
    let undo = result["undo"]
        .as_str()
        .map(|undo| format!(", or take the edit back with {undo}"));
    let file = ExportFile {
        path,
        render: !after.no_render,
        calculate: after.calculate,
    };
    let exported = store
        .review(id, reviewer)
        .and_then(|_| export_to_file(store, id, &file, false, include_hashes));
    let members = result.as_object_mut().unwrap();
    // The review makes the run's check old.
    for key in ["check", "detail", "next_actions"] {
        members.remove(key);
    }
    match exported {
        Ok(mut exported) => {
            let steps = exported.as_object_mut().unwrap();
            for key in ["detail", "next_actions"] {
                if let Some(step) = steps.remove(key) {
                    members.insert(key.into(), step);
                }
            }
            members.insert("export".into(), exported);
        }
        Err(error) => {
            let refused = rejection(&error).cloned().unwrap_or_else(
                || json!({"code":"operation_failed","message":format!("{error:#}")}),
            );
            members.insert(
                "detail".into(),
                json!(format!(
                    "The edits are recorded, but the export was refused ({}), so the original is unchanged: do what export.error says, then export again with the command in next_actions{}.",
                    refused["code"].as_str().unwrap_or("operation_failed"),
                    undo.as_deref().unwrap_or_default()
                )),
            );
            members.insert(
                "next_actions".into(),
                json!([suggest(
                    "documents export",
                    &[id],
                    &format!("{} --out <new file>", option("--reviewer", reviewer))
                )]),
            );
            members.insert("export".into(), json!({"state":"refused","error":refused}));
        }
    }
    result
}

/// Undoes or does again a run of a script on the document `target` names.
fn step_script(store: &Store, target: &ScriptTarget, redo: bool) -> Result<Value> {
    let proposal = store.names_proposal(&target.document, target.proposal, target.adopted)?;
    let mut result = store.step_script(&target.document, proposal, redo)?;
    result["document_id"] = json!(target.document);
    if proposal {
        result["proposal"] = json!(true);
    }
    result
        .as_object_mut()
        .map(|members| members.remove("content"));
    Ok(result)
}

fn add_table(store: &Store, command: TableCommand, include_hashes: bool) -> Result<Value> {
    let (
        document,
        proposal,
        adopted,
        sheet,
        at,
        values,
        like,
        make_room,
        id,
        reason,
        base,
        dry_run,
        vba_unchanged,
    ) = match command {
        TableCommand::Add {
            document,
            proposal,
            adopted,
            sheet,
            at,
            values,
            like,
            make_room,
            id,
            reason,
            base,
            dry_run,
            vba_unchanged,
        } => (
            document,
            proposal,
            adopted,
            sheet,
            at,
            values,
            like,
            make_room,
            id,
            reason,
            base,
            dry_run,
            vba_unchanged,
        ),
        TableCommand::Append {
            document,
            proposal,
            adopted,
            sheet,
            header,
            values,
            id,
            reason,
            base,
            dry_run,
            vba_unchanged,
        } => {
            let given = values_file(std::path::Path::new(&values))?;
            let records = given
                    .get("records")
                    .unwrap_or(&given)
                    .as_array()
                    .map(|records| {
                        records
                            .iter()
                            .map(|record| record.as_object().cloned())
                            .collect::<Option<Vec<_>>>()
                    })
                    .unwrap_or_default()
                    .ok_or_else(|| {
                        anyhow::Error::new(Rejection(json!({"code":"invalid_values","message":"--values gives a list of records, each a mapping of the table's headings to values, such as [{品名: ぶどう, 数量: 1}]"})))
                    })?;
            let request = RecordsRequest {
                sheet,
                header,
                records,
                id,
                reason,
                base,
                dry_run,
                vba_unchanged,
            };
            let (id, proposal) = (
                document.as_str(),
                store.names_proposal(&document, proposal, adopted)?,
            );
            let result = store.add_records(id, proposal, &request)?;
            return edit_report(store, id, proposal, result, include_hashes);
        }
        convert @ TableCommand::Convert { .. } => {
            let (target, edit) = cell_setting(DocumentCommand::Tables { command: convert })?;
            return record_cell_setting(store, &target, &edit, include_hashes);
        }
    };
    let invalid = |message: String| {
        anyhow::Error::new(Rejection(
            json!({"code":"invalid_values","message":message}),
        ))
    };
    let table = values_file(std::path::Path::new(&values))?;
    let shape = "--values gives {columns: [heading, ..], rows: [[value, ..], ..]}, a value for each heading in every row";
    let columns = table["columns"]
        .as_array()
        .ok_or_else(|| invalid(shape.into()))?
        .iter()
        .map(|name| match name {
            Value::String(name) => Ok(name.clone()),
            Value::Number(number) => Ok(number.to_string()),
            _ => Err(invalid(shape.into())),
        })
        .collect::<Result<Vec<_>>>()?;
    let rows = table["rows"]
        .as_array()
        .ok_or_else(|| invalid(shape.into()))?
        .iter()
        .map(|row| row.as_array().cloned().ok_or_else(|| invalid(shape.into())))
        .collect::<Result<Vec<_>>>()?;
    let request = TableRequest {
        sheet,
        at,
        columns,
        rows,
        like,
        make_room,
        id,
        reason,
        base,
        dry_run,
        vba_unchanged,
    };
    let (id, proposal) = (
        document.as_str(),
        store.names_proposal(&document, proposal, adopted)?,
    );
    let result = store.add_table(id, proposal, &request)?;
    edit_report(store, id, proposal, result, include_hashes)
}

fn place_drawing(store: &Store, command: DrawingCommand, include_hashes: bool) -> Result<Value> {
    let (
        document,
        proposal,
        adopted,
        sheet,
        drawing,
        from,
        to,
        size,
        placement,
        id,
        reason,
        base,
        dry_run,
    ) = match command {
        DrawingCommand::Place {
            document,
            proposal,
            adopted,
            sheet,
            drawing,
            from,
            to,
            width,
            height,
            placement,
            id,
            reason,
            base,
            dry_run,
        } => (
            document,
            proposal,
            adopted,
            sheet,
            drawing,
            from,
            to,
            width.zip(height),
            placement,
            id,
            reason,
            base,
            dry_run,
        ),
        DrawingCommand::Add {
            document,
            proposal,
            adopted,
            sheet,
            from,
            to,
            geometry,
            text,
            name,
            fill,
            line,
            font_name,
            font_size,
            font_color,
            bold,
            italic,
            underline,
            strike,
            horizontal,
            vertical,
            id,
            reason,
            base,
            dry_run,
        } => {
            let request = DrawingAddRequest {
                sheet,
                geometry,
                from,
                to,
                name,
                text,
                fill,
                line,
                font_name,
                font_size,
                font_color,
                bold,
                italic,
                underline,
                strike,
                horizontal,
                vertical,
                id,
                reason,
                base,
                dry_run,
            };
            let (id, proposal) = (
                document.as_str(),
                store.names_proposal(&document, proposal, adopted)?,
            );
            let result = store.add_drawing(id, proposal, &request)?;
            return edit_report(store, id, proposal, result, include_hashes);
        }
        DrawingCommand::Delete {
            document,
            proposal,
            adopted,
            sheet,
            drawing,
            id,
            reason,
            base,
            dry_run,
        } => {
            let request = PictureRequest {
                sheet,
                drawing,
                asset: None,
                id,
                reason,
                base,
                dry_run,
            };
            let (id, proposal) = (
                document.as_str(),
                store.names_proposal(&document, proposal, adopted)?,
            );
            let result = store.edit_picture(id, proposal, &request)?;
            return edit_report(store, id, proposal, result, include_hashes);
        }
    };
    let request = DrawingRequest {
        sheet,
        drawing,
        from,
        to,
        offsets: None,
        placement,
        size,
        id,
        reason,
        base,
        dry_run,
    };
    let (id, proposal) = (
        document.as_str(),
        store.names_proposal(&document, proposal, adopted)?,
    );
    let result = store.place_drawing(id, proposal, &request)?;
    edit_report(store, id, proposal, result, include_hashes)
}

/// The document ID an edit names, and whether it names a proposal.
/// The state rows of `document`: of its proposal when `proposal`, of the
/// adopted document when `adopted`, else of both that it has; or of every
/// document and proposal.
fn status(store: &Store, document: Option<&str>, proposal: bool, adopted: bool) -> Result<Value> {
    match document {
        Some(id) if proposal => store.status(None, Some(id), false),
        Some(id) if !adopted && store.names_proposal(id, false, false).is_err() => {
            let mut rows = store.status(Some(id), None, false)?;
            let proposals = store.status(None, Some(id), false)?;
            rows.as_array_mut()
                .context("status rows")?
                .extend(array(&proposals)?.iter().cloned());
            Ok(rows)
        }
        document => store.status(document, None, false),
    }
}

/// An edit's result with the check state it leaves and the next steps.
fn edit_report(
    store: &Store,
    id: &str,
    proposal: bool,
    mut result: Value,
    include_hashes: bool,
) -> Result<Value> {
    result["document_id"] = json!(id);
    if proposal {
        result["proposal"] = json!(true);
    }
    // The reply to one of several edits tells the document once, after them.
    if store.edits_joined() {
        return Ok(result);
    }
    if result["state"] != "planned" {
        let (document, proposal_id) = if proposal {
            (None, Some(id))
        } else {
            (Some(id), None)
        };
        let rows = store.status(document, proposal_id, false)?;
        let row = &array(&rows)?[0];
        let mut check = json!({"state":row["state"]});
        for key in ["blockers", "pending", "error"] {
            if row
                .get(key)
                .is_some_and(|v| v != &json!([]) && v != &json!(0))
            {
                check[key] = row[key].clone();
            }
        }
        result["check"] = check;
    }
    // An edit that wrote nothing leaves no step to take after it.
    if result["state"] != "planned" && result["state"] != "unchanged" {
        // Agents read the extraction to see what the edit wrote, which it
        // does not show, and stopped before the export, taking its reviewer
        // for someone else to name.
        // Agents checked the original's hash, or ran diff, to see that the
        // edit left the original as it was, and wrote each edit of a
        // document in a call of its own, waiting for this reply.
        result["detail"] = json!(if proposal {
            "Written as shown: do not read the document again. The original is unchanged."
        } else {
            "Written as shown: do not read the document again. Its other edits go in one call with this one, the last with --export --reviewer <your-own-name>. The original is unchanged until documents apply: when the user asked for that, export as reviewer yourself, open the images and apply."
        });
        // The reply tells what the edit wrote: the export writing it back is
        // the next step, as agents otherwise ran diff or status first.
        result["next_actions"] = json!(if proposal {
            vec![
                suggest("documents diff", &[id], "--proposal"),
                record_proposal(id),
            ]
        } else {
            vec![suggest(
                "documents export",
                &[id],
                "--reviewer <your-own-name> --out",
            )]
        });
    }
    // An operation is taken back though another one has lost its image: the
    // error of check tells what mends the document.
    if result["state"] == "written" && result["check"]["state"] == "invalid" {
        result["detail"] = json!(
            "Written as shown. The document still fails check: do as check.error says before another edit or an export."
        );
        result.as_object_mut().unwrap().remove("next_actions");
    }
    // An operation is taken back though the original changed: the export is
    // refused until that original is imported, once no operation is pending.
    if result["state"] == "written"
        && let Some(changed) = result["check"]["blockers"].as_array().and_then(|blockers| {
            ["source_missing", "source_changed"]
                .into_iter()
                .find(|blocker| blockers.contains(&json!(blocker)))
        })
    {
        let flag = if proposal { "--proposal " } else { "" };
        let last = store
            .operations(id, proposal)?
            .last()
            .and_then(|operation| operation["id"].as_str().map(word));
        if changed == "source_missing" {
            result["detail"] = json!(
                "Written as shown. The original is missing: put it back before exporting or editing."
            );
            result.as_object_mut().unwrap().remove("next_actions");
        } else if let Some(last) = last {
            result["detail"] = json!(
                "Written as shown. The original changed since it was imported: take back the operations still recorded, the last first, then import it."
            );
            result["next_actions"] = json!([suggest(
                "documents operations remove",
                &[id],
                &format!("{flag}--id {last}")
            )]);
        } else {
            result["detail"] = json!(
                "Written as shown. The original changed since it was imported: import it, then record again the operations still wanted."
            );
            result["next_actions"] = json!([suggest(
                "documents import",
                &[&store.source_path(id)?],
                "--adopt"
            )]);
        }
    }
    // What the next value edit is based on, which agents otherwise read
    // check or the document again for, or sent the base the edit made old.
    // The original's hash is the one the request gave: an edit leaves it.
    if result["state"] != "planned"
        && let Ok((base, _)) = store.edit_bases(id, proposal)
    {
        result["base"] = json!(base);
    }
    omit_hashes(&mut result, &["content"], include_hashes);
    Ok(result)
}

/// Project-relative form of a path under the document root, for agent-facing output.
fn relative(root: &std::path::Path, path: &Value) -> Result<Value> {
    let path = std::path::Path::new(string(path)?);
    Ok(json!(
        path.strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    ))
}

/// How an interpretation was carried onto an original written or imported
/// again, with the cells counted. What the change touched calls for a check
/// only where it lapsed a review: of an interpretation nobody reviewed, the
/// reasons and the elements affected are left to --full.
fn summarize_carried(carried: &mut Value) {
    if carried["review"] == "not_reviewed"
        && let Some(members) = carried.as_object_mut()
    {
        members.remove("reasons");
        members.remove("affected");
    }
    count_carried_cells(carried);
}

/// Replaces the cell lists of how an interpretation was carried with their
/// counts; the lists stay in the proposal's mappings.yml.
fn count_carried_cells(carried: &mut Value) {
    let Some(affected) = carried.get_mut("affected").and_then(Value::as_array_mut) else {
        return;
    };
    for item in affected {
        if let Some(length) = item["cells"].as_array().map(Vec::len) {
            item["cells"] = json!(length);
        }
    }
}

/// The files of a document's records a page of a diff counts rather than
/// lists: what the extraction was made from, and the identities and layout
/// of rows and columns.
const INTERNAL_RECORDS: [&str; 2] = ["document.yml", "layout.yml"];

/// The most changes a reply of `script` lists of those it wrote.
const WRITTEN_LISTED: usize = 10;

/// Replace an export report's detail arrays with counts under `summary` and drop
/// verification hashes unless requested; the full report stays in `.report.json`.
/// Returns the detail entries so a planning export can page through them.
fn summarize_export(report: &mut Value, include_hashes: bool) -> Result<Vec<Value>> {
    omit_hashes(
        report,
        &["content", "source_sha256", "output_sha256"],
        include_hashes,
    );
    let mut counts = json!({});
    let mut items = vec![];
    for category in [
        "changes",
        "formula_changes",
        "font_changes",
        "unreflected",
        "excluded",
        "omissions",
        "operations",
        "value_edits",
        "deleted_cells",
    ] {
        let values = report
            .as_object_mut()
            .context("export report")?
            .remove(category)
            .unwrap_or(json!([]));
        // A category holding nothing is not counted: a count not given is 0.
        if !array(&values)?.is_empty() {
            counts[category] = json!(array(&values)?.len());
        }
        if category == "excluded" {
            // What the content never writes back holds of the document
            // whatever was edited: counted by reason, not listed.
            let mut reasons = serde_json::Map::new();
            for value in array(&values)? {
                let reason = value["reason"].as_str().unwrap_or("");
                let count = reasons.get(reason).and_then(Value::as_u64).unwrap_or(0);
                reasons.insert(reason.to_owned(), json!(count + 1));
            }
            if !reasons.is_empty() {
                report["excluded_by_reason"] = Value::Object(reasons);
            }
            continue;
        }
        for value in array(&values)? {
            items.push(json!({"category":category,"value":value}));
        }
    }
    report["summary"] = counts;
    report.as_object_mut().unwrap().remove("schema_version");
    Ok(items)
}

/// Saves the complete `result` as the new report `path`: as JSON, or as the
/// Markdown `markdown` gives.
fn save_report(
    store: &Store,
    path: PathBuf,
    format: &Format,
    result: &Value,
    markdown: impl FnOnce() -> Result<String>,
) -> Result<PathBuf> {
    let rendered = match format {
        Format::Json => serde_json::to_string(result)?,
        Format::Markdown => markdown()?,
    };
    let path = report_path(store, path)?;
    ensure!(!path.exists(), "report already exists");
    immutable(&path, rendered.as_bytes())?;
    Ok(path)
}

/// Where a report given as `path` goes: resolved from the working directory,
/// outside document data or in .arp/cache, with its folder created.
fn report_path(store: &Store, path: PathBuf) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    let parent = absolute.parent().context("missing output parent")?;
    let mut ancestor = parent;
    while !ancestor.exists() {
        ancestor = ancestor
            .parent()
            .context("missing existing output ancestor")?;
    }
    let suffix = parent.strip_prefix(ancestor)?;
    ensure!(
        suffix
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_))),
        "invalid output path"
    );
    let parent = arp4_cli::data::canonicalize(ancestor)?.join(suffix);
    ensure!(
        !parent.starts_with(&store.arp) || parent.starts_with(store.arp.join("cache")),
        "report must be outside document data or in .arp/cache"
    );
    fs::create_dir_all(&parent)?;
    Ok(parent.join(absolute.file_name().context("missing output filename")?))
}

/// The one document `targets` names, taken as before, or None for a batch.
/// Asks the person at the terminal to type the ID of the `document` they
/// approve, and refuses where input or the prompt is not a terminal: an
/// agent's shell has none, so the approval is a person's.
fn confirm_at_terminal(document: &str) -> Result<()> {
    use std::io::{IsTerminal, Write};
    let refuse = |code: &str, message: String| {
        anyhow::Error::new(Rejection(json!({"code":code,"message":message})))
    };
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Err(refuse(
            "approval_needs_a_person",
            format!(
                "documents approve is run by the user at a terminal, where it asks them to confirm; ask the user to run `{}` themselves, and wait",
                suggest(
                    "documents approve",
                    &[document],
                    "--approved-by <their name>"
                )
            ),
        ));
    }
    let mut prompt = std::io::stderr();
    writeln!(
        prompt,
        "Approving lets `arp4 documents apply` write the reviewed edits of {document} to its original.
See them first with `{}`.
Type the document ID to approve, or press Enter to cancel:",
        suggest("documents diff", &[document], "")
    )?;
    prompt.flush()?;
    let mut typed = String::new();
    std::io::stdin().read_line(&mut typed)?;
    if typed.trim() != document {
        return Err(refuse(
            "approval_cancelled",
            "the document ID was not typed, so nothing is approved".to_owned(),
        ));
    }
    Ok(())
}

fn single(store: &Store, targets: &Targets) -> Result<Option<String>> {
    Ok(match &targets.document {
        Some(id)
            if !targets.all
                && !targets.dry_run
                && targets.expect.is_none()
                && !store.is_folder(id)? =>
        {
            Some(id.clone())
        }
        _ => None,
    })
}

/// Takes `batch` for the documents `targets` names and emits the lists of those
/// taken, skipped and failed. A failure fails the command after the others are taken.
fn run_batch(
    store: &Store,
    output: &Output,
    targets: Targets,
    batch: &Batch,
    include_hashes: bool,
) -> Result<bool> {
    let expect = match &targets.expect {
        Some(path) => Some(read(path, Some("batch-plan"))?),
        None => None,
    };
    let mut result = store.batch(
        batch,
        targets.document.as_deref(),
        expect.as_ref(),
        targets.dry_run,
    )?;
    let count = |result: &Value, key: &str| array(&result[key]).map(Vec::len);
    if targets.dry_run {
        result["summary"] =
            json!({"planned":count(&result, "planned")?,"skipped":count(&result, "skipped")?});
        if let Some(path) = targets.out {
            let path = report_path(store, path)?;
            ensure!(!path.exists(), "plan already exists");
            let plan =
                json!({"schema_version":"1","action":batch.action(),"documents":result["planned"]});
            validate("batch-plan", &plan)?;
            immutable(&path, &encoded(&plan))?;
            result["plan"] = json!(path);
        }
        if !include_hashes {
            let ids: Vec<_> = array(&result["planned"])?
                .iter()
                .map(|document| document["document_id"].clone())
                .collect();
            result["planned"] = json!(ids);
        }
        result["state"] = json!("planned");
        output.emit(result, true);
        return Ok(true);
    }
    let done = count(&result, batch.done())?;
    let failed = count(&result, "failed")?;
    let mut summary = json!({"skipped":count(&result, "skipped")?,"failed":failed});
    summary[batch.done()] = json!(done);
    result["summary"] = summary;
    if failed > 0 {
        result["error"] = json!({"code":"operation_failed","message":format!("Some documents could not be {}; see failed. The others were.", batch.done())});
        output.emit(result, false);
        return Ok(false);
    }
    output.emit(result, true);
    Ok(true)
}

/// `read` with the members `list` of each of its `parts` taken out, each with
/// the position of its part: a reading a page of which is returned rather
/// than written to a file. The parts are an array of named parts (the sheets
/// of an extraction) or an object of them by ID (the pages of the elements).
fn paged_members(mut read: Value, parts: &str, list: &str) -> Result<(Value, Vec<Member>)> {
    let mut items = vec![];
    let mut take = |part: usize, members: &mut Value| {
        if let Some(Value::Array(listed)) = members.as_object_mut().and_then(|m| m.remove(list)) {
            items.extend(listed.into_iter().map(|member| (part, member)));
        }
    };
    match &mut read[parts] {
        Value::Array(listed) => listed.iter_mut().enumerate().for_each(|(i, m)| take(i, m)),
        Value::Object(by_id) => by_id.values_mut().enumerate().for_each(|(i, m)| take(i, m)),
        _ => anyhow::bail!("reading without {parts}"),
    }
    Ok((read, items))
}

/// A member of a part of a reading, with the position of its part.
type Member = (usize, Value);

/// `reading` without the parts of its array `parts` that none of `items` is
/// in, and `items` with the positions of their parts in what is left: the
/// sheets of the cells --cell reads.
fn held_parts(reading: &mut Value, parts: &str, items: &mut [Member]) {
    let Some(listed) = reading[parts].as_array_mut() else {
        return;
    };
    let mut positions = vec![None; listed.len()];
    for (owner, _) in items.iter() {
        positions[*owner] = Some(0);
    }
    for (next, position) in positions.iter_mut().flatten().enumerate() {
        *position = next;
    }
    let mut index = 0;
    listed.retain(|_| {
        index += 1;
        positions[index - 1].is_some()
    });
    for (owner, _) in items {
        *owner = positions[*owner].expect("a part holding the item");
    }
}

/// Keeps of `reading`, whose parts `parts` hold the cells `items` --cell
/// asks for, what tells of those cells: the merges, comments, links and
/// other ranges over them, and nothing of the rest of the document.
fn about_cells(reading: &mut Value, parts: &str, items: &[Member]) {
    let Some(members) = reading.as_object_mut() else {
        return;
    };
    members.retain(|key, member| key == parts || !(member.is_array() || member.is_object()));
    let Some(Value::Array(listed)) = members.get_mut(parts) else {
        return;
    };
    let mut asked: Vec<Vec<(u32, u32)>> = vec![vec![]; listed.len()];
    for (owner, cell) in items {
        let place = cell["address"]
            .as_str()
            .and_then(|address| arp4_cli::excel::coordinate(address).ok());
        asked[*owner].extend(place);
    }
    for (part, asked) in listed.iter_mut().zip(asked) {
        let over = |ranges: &str| {
            ranges.split(' ').any(|range| {
                let (first, last) = range.split_once(':').unwrap_or((range, range));
                let corner = |cell: &str| arp4_cli::excel::coordinate(&cell.replace('$', "")).ok();
                let (Some(first), Some(last)) = (corner(first), corner(last)) else {
                    return false;
                };
                asked.iter().any(|(column, row)| {
                    (first.0..=last.0).contains(column) && (first.1..=last.1).contains(row)
                })
            })
        };
        let Some(part) = part.as_object_mut() else {
            continue;
        };
        part.remove("grid");
        part.retain(|_, member| {
            let Value::Array(entries) = member else {
                return true;
            };
            entries.retain(|entry| {
                [entry, &entry["range"], &entry["address"], &entry["at"]]
                    .into_iter()
                    .filter_map(Value::as_str)
                    .any(over)
            });
            !entries.is_empty()
        });
    }
}

/// Where what a page of the reading `command` leaves out for its size is
/// read: of cells asked for, with --full; else in a file.
fn left_out_elsewhere(command: &str, document: &str, proposal: bool, cells: bool) -> String {
    let how = if cells {
        "the same command with --full".to_owned()
    } else {
        let flag = if proposal { "--proposal " } else { "" };
        let folder = command.trim_end_matches("-read");
        let read = suggest(
            &format!("documents {command}"),
            &[document],
            &format!("{flag}--out <new file in .arp/cache/{folder}>.json"),
        );
        format!("`{read}` (--sheet for one page)")
    };
    format!(
        "What omitted_fields names was too long for this reply, which is not all of it: {how} gives it."
    )
}

/// The members of a reading that are of the whole document, not of a sheet
/// or a page of it.
const WHOLE: [&str; 8] = [
    "assets",
    "chart_parts",
    "field_codes",
    "findings",
    "opaque_parts",
    "print_settings",
    "slide_layouts",
    "source",
];

/// Emits a page of a reading ([`Output::page_reading`]): of the members its
/// `parts` list as `list`, given apart from the rest of it, and of where
/// what a page leaves out is read.
fn emit_reading(
    store: &Store,
    output: &Output,
    (reading, members, elsewhere): (Value, Vec<Member>, String),
    (parts, list): (&'static str, &'static str),
    base: Value,
    (document, proposal, target): (&str, bool, ReadTarget),
) -> Result<bool> {
    let mut told = reading;
    told["state"] = json!("read");
    let mut told = with_base(store, told, base, document, proposal, target);
    let mut take = |key: &str| told.as_object_mut().and_then(|members| members.remove(key));
    let whole = WHOLE
        .iter()
        .filter_map(|key| Some(((*key).to_owned(), take(key)?)))
        .collect();
    let removed = take(parts);
    let by_id = matches!(removed, Some(Value::Object(_)));
    let held = match removed {
        Some(Value::Array(listed)) => listed.into_iter().map(|part| (None, part)).collect(),
        Some(Value::Object(by_id)) => by_id
            .into_iter()
            .map(|(id, part)| (Some(id), part))
            .collect(),
        _ => vec![],
    };
    let page = output.page_reading(response::Reading {
        told,
        whole,
        parts: (parts, by_id),
        list,
        held,
        members,
        elsewhere,
    });
    output.emit(page, true);
    Ok(true)
}

/// Takes out of the `top` of an extraction read on stdout what is the same
/// for every document of its format or told beside it, which --full and
/// --out keep: the parser, the schema version, the source (the reply gives
/// source_sha256), the note of what the format's extraction leaves out, and
/// members holding nothing, the print settings (the original's XML) and
/// the part each sheet is stored in: a reading is for values and fonts. The
/// XML of a chart, the empty text of a slide layout and a picture's data in
/// its URL are left to them too.
fn brief_reading(top: &mut Value) {
    let Some(members) = top.as_object_mut() else {
        return;
    };
    for key in ["parser", "schema_version", "source"] {
        members.remove(key);
    }
    if let Some(findings) = members.get_mut("findings").and_then(Value::as_array_mut) {
        findings.retain(|finding| finding["code"] != "R001");
    }
    members.remove("print_settings");
    // A layout is named to add a slide from it; a chart by its part.
    for (key, kept) in [
        ("slide_layouts", &["name", "part"][..]),
        ("chart_parts", &["part", "formulas"][..]),
    ] {
        for entry in members
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            entry.retain(|key, _| kept.contains(&key.as_str()));
        }
    }
    let sheets: Vec<&mut Value> = match members.get_mut("sheets") {
        Some(Value::Array(sheets)) => sheets.iter_mut().collect(),
        Some(Value::Object(sheets)) => sheets.values_mut().collect(),
        _ => vec![],
    };
    for sheet in sheets {
        if let Some(sheet) = sheet.as_object_mut() {
            sheet.remove("part");
            // A list holding nothing: the sheet has no merge, or no drawing.
            sheet.retain(|_, listed| listed.as_array().is_none_or(|list| !list.is_empty()));
            for key in ["cell_font", "cell_style"] {
                if let Some(Value::Object(flags)) = sheet.get_mut(key) {
                    flags.retain(|_, flag| *flag != json!(false));
                }
            }
            if let Some(Value::Array(drawings)) = sheet.get_mut("drawings") {
                drawings.iter_mut().for_each(brief_drawing);
            }
            // A picture written in the page itself, which `asset` names as
            // import kept it.
            for image in sheet
                .get_mut("images")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                let written = image["src"]
                    .as_str()
                    .is_some_and(|src| src.len() > 256 && src.starts_with("data:"));
                if let Some(image) = image.as_object_mut().filter(|_| written) {
                    image.remove("src");
                    image.insert("omitted_fields".into(), json!(["src"]));
                }
            }
        }
    }
    for key in ["findings", "assets"] {
        if members
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            members.remove(key);
        }
    }
}

/// A drawing of an extraction read on stdout as an edit names and places
/// it, without what --full and --out keep: its cells (`at`, `E9:M11`) in
/// place of its anchor, the shapes a connector joins (`connects`, `start`
/// and `end`) in place of its connections, and no transform or font. The
/// drawings of a flowchart outweighed the cells of their sheet.
fn brief_drawing(drawing: &mut Value) {
    let Some(members) = drawing.as_object_mut() else {
        return;
    };
    members.remove("transform");
    members.remove("font");
    let cell = |corner: &Value| {
        let (column, row) = (corner["col"].as_u64()?, corner["row"].as_u64()?);
        let column = arp4_cli::excel::column_name(u32::try_from(column + 1).ok()?).ok()?;
        Some(format!("{column}{}", row + 1))
    };
    let anchor = members.get("anchor").cloned().unwrap_or(Value::Null);
    if let Some(from) = cell(&anchor["from"]) {
        let at = match cell(&anchor["to"]) {
            Some(to) if to != from => format!("{from}:{to}"),
            _ => from,
        };
        members.remove("anchor");
        members.insert("at".into(), json!(at));
    }
    if let Some(Value::Array(connections)) = members.get("connections") {
        let mut connects = serde_json::Map::new();
        for connection in connections {
            let end = match connection["end"].as_str() {
                Some("stCxn") => "start",
                Some("endCxn") => "end",
                _ => continue,
            };
            connects.insert(end.into(), connection["target"].clone());
        }
        if connects.len() == connections.len() {
            members.remove("connections");
            members.insert("connects".into(), Value::Object(connects));
        }
    }
}

/// A cell of an extraction read on stdout without what --full and --out
/// keep: its ID, which no edit names (an edit names a cell by its sheet and
/// address), and the flags of its font and style that are false, as a flag
/// not listed is.
fn brief_cell(cell: &mut Value) {
    let Some(members) = cell.as_object_mut() else {
        return;
    };
    members.remove("id");
    for key in ["font", "style"] {
        if let Some(Value::Object(flags)) = members.get_mut(key) {
            flags.retain(|_, flag| *flag != json!(false));
        }
    }
}

/// Takes out of a reply what it tells twice or what only names the
/// original's storage, which --full keeps: the parts of the file an edit or
/// export changed, and the document ID and the checks of an export made
/// with an edit that the edit's reply gives beside it.
fn lean_reply(result: &mut Value) {
    let Some(members) = result.as_object_mut() else {
        return;
    };
    for key in ["verification", "export", "report"] {
        if let Some(Value::Object(inner)) = members.get_mut(key) {
            inner.remove("changed_parts");
        }
    }
    let export = match members.get_mut("export") {
        Some(Value::Object(export)) => {
            export.remove("document_id");
            export.clone()
        }
        _ => serde_json::Map::new(),
    };
    if let Some(Value::Object(verification)) = members.get_mut("verification") {
        verification.retain(|key, value| export.get(key) != Some(value));
        if verification.is_empty() {
            members.remove("verification");
        }
    }
}

/// What a search tells of its index: the documents in it, whether the
/// search checked the originals first (`refreshed` documents then), and,
/// with --full, when it was written and the count of none refreshed.
fn search_summary(full: bool, indexed: usize, at: u64, refreshed: Option<usize>) -> Value {
    let mut summary = json!({"indexed_documents":indexed,
        "source_checked_this_search":refreshed.is_some()});
    let count = refreshed.unwrap_or(0);
    if full || count > 0 {
        summary["refreshed_documents"] = json!(count);
    }
    if full {
        summary["indexed_at_unix"] = json!(at);
    }
    summary
}

/// A cell of an extraction read on stdout as its address and value,
/// `["A2","EQ-0001"]`, with what else it holds (its formula, number format,
/// font and style) as a third member: the names of a cell's members
/// outweighed its value in a sheet of short values. A cell a reply bounds
/// for its size is left as it is, for the members it omits to be named.
fn line_cell(cell: &mut Value) {
    if response::bytes(cell) > response::READING_ITEM_BYTES {
        return;
    }
    let Some(members) = cell.as_object_mut() else {
        return;
    };
    let Some(address) = members.remove("address") else {
        return;
    };
    let value = members.remove("value").unwrap_or(Value::Null);
    let mut line = vec![address, value];
    if !members.is_empty() {
        line.push(Value::Object(std::mem::take(members)));
    }
    *cell = Value::Array(line);
}

/// The cells of a reading's `items` at the addresses `cells`, on whichever
/// page holds them, with the addresses no page holds a value at as
/// `missing`, and why when the document is `edited` since its extraction.
/// A cell is named by its address or by the element ID of a cell of the
/// original, `cell_r<row>_<column>`, which elements-read gives: agents read
/// an element's ID, then its cell by it. Refused for what is neither.
fn cells_at(document: &str, items: Vec<Member>, cells: &[String]) -> Result<(Vec<Member>, Value)> {
    let address = |cell: &str| {
        let letters = cell.trim_end_matches(|c: char| c.is_ascii_digit());
        (!letters.is_empty()
            && letters.len() < cell.len()
            && letters.len() <= 3
            && letters.chars().all(|c| c.is_ascii_alphabetic()))
        .then(|| cell.to_ascii_uppercase())
    };
    // The element ID of the cell of the original's row and column.
    let element = |cell: &str| {
        let (row, column) = cell.strip_prefix("cell_r")?.split_once('_')?;
        (!row.is_empty()
            && row.chars().all(|c| c.is_ascii_digit())
            && (1..=3).contains(&column.len())
            && column.chars().all(|c| c.is_ascii_uppercase()))
        .then(|| format!("{column}{row}"))
    };
    let mut wanted: Vec<String> = vec![];
    for cell in cells {
        let Some(at) = address(cell).or_else(|| element(cell)) else {
            anyhow::bail!(
                "--cell takes a cell's address, as A1, or the element ID of a cell of the original, as cell_r1_A, and {cell} is neither: the elements of {document} with their values are read with `{}`",
                suggest("documents elements-read", &[document], "")
            );
        };
        wanted.push(at);
    }
    let asked: std::collections::HashSet<&str> = wanted.iter().map(String::as_str).collect();
    let kept: Vec<Member> = items
        .into_iter()
        .filter(|(_, item)| {
            item["address"]
                .as_str()
                .is_some_and(|address| asked.contains(address))
        })
        .collect();
    // An address no page holds a value at is listed rather than refused: the
    // others are read, and a command run after the reading still runs.
    let missing: Vec<&String> = wanted
        .iter()
        .filter(|cell| {
            !kept
                .iter()
                .any(|(_, item)| item["address"] == cell.as_str())
        })
        .collect();
    let mut told = json!({});
    if !missing.is_empty() {
        told["missing"] = json!(missing);
        told["detail"] = json!(
            "No cell at the addresses in missing holds a value or formula on the pages read: an empty cell is not listed."
        );
    }
    Ok((kept, told))
}

/// How a value edit names what a reading lists: a cell of extraction-read
/// by its sheet and address, an element of elements-read by its ID.
#[derive(Clone, Copy)]
enum ReadTarget {
    Cell,
    Element,
}

/// `result` with the request of a value edit of what it read, the `base`
/// and `source_sha256` of `base` filled in: agents otherwise looked up its
/// contract first. A reading no value edit takes gives the two beside it.
fn with_base(
    store: &Store,
    mut result: Value,
    base: Value,
    document: &str,
    proposal: bool,
    target: ReadTarget,
) -> Value {
    let mut base = base;
    let since = base
        .as_object_mut()
        .and_then(|members| members.remove("since"));
    let editable = base.as_object_mut().and_then(|members| {
        members.remove("edited");
        members.remove("values")
    }) != Some(json!(false));
    let mut request = json!({"base":base["base"],"source_sha256":base["source_sha256"],
        "actor":"<who edits>","reason":"<why>"});
    request["edits"] = match target {
        ReadTarget::Cell => {
            json!([{"sheet":"<the name of the cell's sheet>","cell":"<the cell's address>","before":"<its value now>","after":"<the new value>"}])
        }
        ReadTarget::Element => {
            json!([{"sheet":"<the name of the element's page>","element":"<the element's ID>","before":"<its value now>","after":"<the new value>"}])
        }
    };
    if let Value::Object(members) = base {
        for (key, value) in members {
            result[key.as_str()] = value;
        }
    }
    if !editable {
        return result;
    }
    // An edit of a document whose original changed since is refused.
    if let Some(since) = since {
        let message = format!(
            "What the document holds is read, but no edit takes it: {}.",
            since["message"].as_str().unwrap_or_default()
        );
        add_detail(&mut result, &message);
        if since["next_actions"]
            .as_array()
            .is_some_and(|next| !next.is_empty())
        {
            result["next_actions"] = since["next_actions"].clone();
        }
        return result;
    }
    // The request holds them: a reply gave each hash twice.
    if let Some(members) = result.as_object_mut() {
        members.remove("base");
        members.remove("source_sha256");
    }
    result["value_edit"] = request;
    // A proposal nobody formed is adopted first: an edit of it is formed
    // and recorded before adoption and writeback.
    if proposal && store.proposal_as_extracted(document).unwrap_or(false) {
        let adopt = suggest("documents adopt", &[document], "");
        let detail = format!(
            "The proposal of {document} holds what import extracted. To edit and write back, adopt it first with `{adopt}` (no record), then edit the adopted document without --proposal; an edit of the proposal is formed, and is recorded before it is adopted."
        );
        add_detail(&mut result, &detail);
        result["next_actions"] = json!([adopt]);
        return result;
    }
    let flag = if proposal { "--proposal " } else { "" };
    result["next_actions"] = json!([suggest(
        "documents values",
        &[document],
        &format!("{flag}--input <a file holding value_edit with its edits>")
    )]);
    result
}

/// Adds `more` to the `detail` of `result`, after what it tells already.
fn add_detail(result: &mut Value, more: &str) {
    result["detail"] = match result["detail"].as_str() {
        Some(told) => json!(format!("{told} {more}")),
        None => json!(more),
    };
}

/// Adds to the reply `result` of an import what the adoption it made replied
/// of the registry records it leaves to be checked again.
fn tell_registry(result: &mut Value, adopted: &Value) {
    if let (Some(entries), Some(detail)) =
        (adopted.get("registry_entries"), adopted["detail"].as_str())
    {
        result["registry_entries"] = entries.clone();
        add_detail(result, detail);
    }
}

/// The import that starts a project of which the whole status, asked with
/// no document, has no row.
fn first_import(store: &Store, document: Option<&str>, rows: &Value) -> Result<Option<String>> {
    if document.is_some() || !array(rows)?.is_empty() {
        return Ok(None);
    }
    store.first_import()
}

/// The most originals moved by hand whose `documents move` the reply of a
/// folder import gives among its next actions; `moved` lists every one.
const MOVES_SUGGESTED: usize = 10;

fn emit_status(
    output: &Output,
    result: Value,
    first_import: Option<String>,
    include_hashes: bool,
    require_reviewed: bool,
) -> Result<bool> {
    let mut summary = json!({});
    let mut rows = array(&result)?.clone();
    let mut ok = true;
    // What an original not imported yet waits for: an import, adopting it as
    // extracted unless it is to be formed first, or what has to be done
    // before one.
    let mut imports: Vec<String> = first_import.into_iter().collect();
    for row in &mut rows {
        if let Some(next) = row.as_object_mut().and_then(|row| row.remove("next")) {
            imports.extend(serde_json::from_value::<Vec<String>>(next)?);
        }
    }
    for row in &mut rows {
        let state = string(&row["state"])?;
        summary[state] = json!(summary[state].as_u64().unwrap_or(0) + 1);
        if state == "invalid" || (require_reviewed && row["reviewed"] != true) {
            ok = false;
        }
        omit_hashes(row, &["content", "source_sha256"], include_hashes);
        if !output.full {
            let fields = row.as_object_mut().unwrap();
            // The state tells these; the folder follows from the ID.
            for key in ["directory", "reviewed", "source_current"] {
                fields.remove(key);
            }
            // A row tells only what holds of it: a flag not shown is false,
            // a count not shown none, a list not shown empty.
            fields.retain(|key, value| {
                !matches!(
                    key.as_str(),
                    "pending"
                        | "blockers"
                        | "no_changes"
                        | "structure_ready"
                        | "structure_conflicts"
                        | "structure_outdated"
                ) || !(value.is_null()
                    || *value == json!(false)
                    || *value == json!(0)
                    || *value == json!([]))
            });
        }
    }
    let mut result = if output.full {
        output.page(rows)
    } else {
        // A row is short: a page takes up to a hundred of them, within the
        // size of a response.
        let pager = Output {
            limit: output.limit.or(Some(response::STATUS_ITEMS)),
            offset: output.offset,
            ..Output::default()
        };
        let mut page = pager.page(rows);
        list_by_state(&mut page);
        page
    };
    result["summary"] = summary;
    if !imports.is_empty() {
        result["next_actions"] = json!(imports);
    }
    if !ok {
        result["error"] = json!({"code":"validation_failed","message":"Inspect item states and errors; summary covers all items, including later pages."});
    }
    output.emit(result, ok);
    Ok(ok)
}

/// Lists the rows of a status page that tell no more than their document and
/// state by state: the adopted documents' IDs under `documents`, the
/// proposals' under `proposals`. The rows that tell more stay in `items`,
/// as does the row of a page of one.
fn list_by_state(page: &mut Value) {
    let rows = match page["items"].as_array_mut() {
        Some(rows) if rows.len() > 1 => std::mem::take(rows),
        _ => return,
    };
    let mut told = vec![];
    for row in rows {
        let plain = row.as_object().is_some_and(|row| {
            row.keys()
                .all(|key| matches!(key.as_str(), "document_id" | "state" | "proposal"))
        });
        let (Some(id), Some(state), true) = (
            row.get("document_id").cloned(),
            row["state"].as_str().map(str::to_owned),
            plain,
        ) else {
            told.push(row);
            continue;
        };
        let list = if row["proposal"] == true {
            "proposals"
        } else {
            "documents"
        };
        let ids = &mut page[list][state];
        if ids.is_null() {
            *ids = json!([]);
        }
        ids.as_array_mut().unwrap().push(id);
    }
    if told.is_empty() {
        page.as_object_mut().unwrap().remove("items");
    } else {
        page["items"] = Value::Array(told);
    }
}

/// The request a command reads from the file `path`, or from standard input
/// for `-`: JSON for a .json file, otherwise YAML (of which JSON is a part).
fn request_file(path: &std::path::Path) -> Result<Value> {
    let (text, json) = given_text(path)?;
    given_value(path, json, parse(&text, json))
}

/// What the request file `path` was read as, as JSON alone when `json`.
fn given_value(path: &std::path::Path, json: bool, read: Result<Value>) -> Result<Value> {
    read.map_err(|error| {
        let what = arp4_cli::data::not_parsed(&path.display().to_string(), json);
        anyhow::Error::new(Rejection(
            json!({"code":"invalid_request","message":format!("{what}: {error:#}")}),
        ))
    })
}

/// The plan --steps gives: a number an option of a step is given is the text
/// it is written as, as on the command line (`name: 2026.10`), and one in the
/// edits of a values step a number.
fn steps_file(path: &std::path::Path) -> Result<Value> {
    let (text, json) = given_text(path)?;
    given_value(path, json, parse_written(&text, json, "edits"))
}

/// The values --values gives, by the numbers of rows, the letters of columns
/// or the headings of a table: a key written as a number is its text.
fn values_file(path: &std::path::Path) -> Result<Value> {
    let (text, json) = given_text(path)?;
    parse_keyed(&text, json).map_err(|error| {
        let what =
            arp4_cli::data::not_parsed(&format!("the file of --values, {},", path.display()), json);
        anyhow::Error::new(Rejection(
            json!({"code":"invalid_values","message":format!("{what}: {error:#}")}),
        ))
    })
}

/// The text of the file `path`, or of the standard input for `-`, and
/// whether it is JSON by its name.
fn given_text(path: &std::path::Path) -> Result<(String, bool)> {
    let (text, json) = if path.as_os_str() == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
        (text, false)
    } else {
        let text = fs::read_to_string(path).map_err(|error| arp4_cli::data::unread(error, path))?;
        (text, path.extension().is_some_and(|e| e == "json"))
    };
    // Windows PowerShell 5.1 writes UTF-8 files with a byte order mark.
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => (rest.to_owned(), json),
        None => (text, json),
    })
}

/// The passwords read with --password-stdin: one per line, without the line
/// ending, skipping empty lines.
fn passwords(mut input: impl std::io::Read) -> Result<Vec<String>> {
    let mut text = String::new();
    input.read_to_string(&mut text)?;
    let passwords: Vec<String> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.is_empty())
        .map(String::from)
        .collect();
    ensure!(!passwords.is_empty(), "--password-stdin read no password");
    Ok(passwords)
}

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

unsafe extern "C" {
    #[cfg(test)]
    fn mi_option_get(option: i32) -> std::ffi::c_long;
    fn mi_option_set(option: i32, value: std::ffi::c_long);
}

/// `mi_option_purge_delay` of mimalloc v3, which the bindings leave out: the
/// milliseconds freed memory is kept before it goes back to the system.
const PURGE_DELAY: i32 = 15;

/// Freed memory goes back to the system after 1 ms rather than mimalloc's
/// 1000 ms: a command reading a large document frees much of what each step
/// made, and kept it while the next step made more. Kept for 50 ms, it still
/// raised the peak of importing a 16,000-row sheet and of its status by a
/// sixth and a seventh, for a twentieth of the time of an import. Not given
/// back at once (0 ms): mimalloc then decommits each freed area as it is
/// freed, and where the cells of a sheet are made and freed across the edge
/// of an area it decommitted and committed it again and again, which
/// made one import in thirty to sixty of a sheet with drawings take twice
/// its time (docs/records/development/allocator-purge-20261025.md).
/// MIMALLOC_PURGE_DELAY, when set, is left to decide.
fn release_freed_memory_soon() {
    if std::env::var_os("MIMALLOC_PURGE_DELAY").is_none() {
        unsafe { mi_option_set(PURGE_DELAY, RELEASE_AFTER_MS) };
    }
}

/// The milliseconds freed memory is kept, which mimalloc multiplies by ten
/// for the areas it reserves.
const RELEASE_AFTER_MS: std::ffi::c_long = 1;

fn main() -> std::process::ExitCode {
    release_freed_memory_soon();
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--internal-excel-render")
    {
        let outcome = std::env::args_os()
            .nth(2)
            .ok_or_else(|| anyhow::anyhow!("Excel render request path missing"))
            .and_then(|path| arp4_cli::excel::render_worker(std::path::Path::new(&path)));
        return match outcome {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Excel render failed: {error:#}");
                std::process::ExitCode::from(2)
            }
        };
    }
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--internal-excel-calculate")
    {
        let outcome = std::env::args_os()
            .nth(2)
            .ok_or_else(|| anyhow::anyhow!("Excel calculation request path missing"))
            .and_then(|path| arp4_cli::excel::calculation_worker(std::path::Path::new(&path)));
        return match outcome {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error:#}");
                std::process::ExitCode::from(2)
            }
        };
    }
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--internal-office-session")
    {
        let outcome =
            arp4_cli::office_session::worker(&std::env::args().nth(2).unwrap_or_default());
        return match outcome {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error:#}");
                std::process::ExitCode::from(2)
            }
        };
    }
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--internal-office-pdf")
    {
        let outcome = std::env::args_os()
            .nth(2)
            .ok_or_else(|| anyhow::anyhow!("Office PDF request path missing"))
            .and_then(|path| arp4_cli::office_pdf::worker(std::path::Path::new(&path)));
        return match outcome {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error:#}");
                std::process::ExitCode::from(2)
            }
        };
    }
    // The command line's tree of commands and the dispatch over it take more
    // stack than a Windows main thread has (1 MiB) in a debug build.
    match std::thread::Builder::new()
        .name("arp4".into())
        .stack_size(64 * 1024 * 1024)
        .spawn(command_line)
    {
        Ok(thread) => thread.join().unwrap_or_else(|panic| {
            // A command always answers on standard output, as JSON, once.
            response::discard();
            response::error("internal_error", &internal_error(&*panic), Value::Null, &[]);
            response::flush();
            std::process::ExitCode::from(2)
        }),
        Err(error) => {
            eprintln!("{error:#}");
            std::process::ExitCode::from(2)
        }
    }
}

/// What the reply tells of a command that ended in a panic.
fn internal_error(panic: &(dyn std::any::Any + Send)) -> String {
    format!(
        "ARP failed while running the command: {}. This is a defect of ARP, not of the command line or the files; report it with the place in ARP's source that standard error names, and see with documents status or spec workflow status what the command had done",
        arp4_cli::data::panic_message(panic)
    )
}

/// `args` with the document a documents command names by the path of its
/// original, as it was imported, named by its document ID instead.
fn with_document_id(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let Some((index, given, root)) = arguments::document_argument(&args) else {
        return args;
    };
    let found = (|| -> Result<Option<String>> {
        let root = match root {
            Some(root) => root,
            None => arp4_cli::project::discover(&std::env::current_dir()?)?,
        };
        Ok(Store::open(&arp4_cli::data::canonicalize(&root)?)?.id_of_original(&given))
    })();
    if let Ok(Some(id)) = found {
        args[index] = id.into();
    }
    args
}

/// The document a `spec structure` command names by its ID, or by the path of
/// its original, if it names one so.
fn structure_document(args: &[std::ffi::OsString]) -> Option<arguments::StructureDocument> {
    let mut named = arguments::structure_document(args)?;
    let store = arp4_cli::data::canonicalize(&named.root)
        .ok()
        .and_then(|root| Store::open(&root).ok());
    if let Some(id) = store.and_then(|store| store.id_of_original(&named.id)) {
        named.id = id;
    }
    Some(named)
}

/// The files a `spec structure` command reads of the document `named`: its
/// extraction, and the view `documents structure-read` wrote for it.
fn structure_paths(named: &arguments::StructureDocument) -> Result<[PathBuf; 2]> {
    let root = arp4_cli::data::canonicalize(&named.root)?;
    let store = Store::open(&root)?;
    let structure = store.structure_view(&named.id, named.proposal, named.adopted)?;
    // A view of what both hold is read with the extraction of either.
    let proposal = store
        .structure_proposal(&named.id, named.proposal, named.adopted, &structure)?
        .unwrap_or(false);
    let extraction = root.join(store.extraction_file(&named.id, proposal)?);
    Ok([extraction, structure])
}

/// `args` with the document `named` in them named by --extraction and
/// --structure instead.
fn with_structure_paths(
    mut args: Vec<std::ffi::OsString>,
    named: &arguments::StructureDocument,
    [extraction, structure]: [PathBuf; 2],
) -> Vec<std::ffi::OsString> {
    let mut places = named.places.clone();
    places.sort_unstable();
    for at in places.iter().skip(1).rev() {
        args.remove(*at);
    }
    args.splice(
        places[0]..=places[0],
        [
            "--extraction".into(),
            extraction.into_os_string(),
            "--structure".into(),
            structure.into_os_string(),
        ],
    );
    args
}

/// Whether `path` and `other` are one file that exists.
fn same_file(path: &std::path::Path, other: &std::path::Path) -> bool {
    let place = |path| arp4_cli::data::canonicalize(path).ok();
    place(path).is_some_and(|path: PathBuf| Some(path) == place(other))
}

/// Who checks a structure view against the original, told with the view:
/// the agent that took the view hands it over and judges nothing of it
/// itself, so that the one who records a review took no part in the work.
fn structure_delegation(root: &std::path::Path, extraction: &str) -> Value {
    let hosts = arp4_cli::skills::CustomAgents::Structure.hosts(root);
    let mut delegate = json!({
        "worker": "arp4-structure-worker",
        "reviewer": "arp4-structure-reviewer",
        "extraction": extraction,
        "instructions": "Do not read, check or judge this view yourself, and do not answer the user from it or from the extraction: comparing the two is not a check against the original. Start the custom agent named in worker and give it the executable, the project root, the document ID and an actor of its own (its commands name the view by the ID: arp4 spec structure read <ID>; a view written elsewhere with --out is named by --extraction and --structure instead). When it has ended, start the one named in reviewer, which took no part, with the same and another actor. Then tell the user what they found and left unchecked.",
    });
    if hosts.is_empty() {
        delegate["missing"] = json!(format!(
            "No host of this project has these custom agents. Stop here: tell the user the reading is not checked yet, and ask whether to install them with: {}. Do not install them unasked, and do not do their work yourself.",
            suggest(
                "skills install",
                &[],
                "--agent <claude|github|codex> --custom-agents structure"
            )
        ));
    } else {
        delegate["installed"] = json!(hosts.iter().map(|host| host.name()).collect::<Vec<_>>());
    }
    delegate
}

/// Whether the skills of the project the command line names by --root, or
/// that the working folder is in, are not this build's.
fn skills_outdated(args: &[std::ffi::OsString]) -> bool {
    let given = arguments::root_argument(args).map(PathBuf::from);
    let Some(start) = given.or_else(|| std::env::current_dir().ok()) else {
        return false;
    };
    arp4_cli::project::discover(&start)
        .map(|root| arp4_cli::skills::outdated(&root))
        .unwrap_or(false)
}

/// Parses the command line and runs it, answering on standard output.
/// The exit code of a command that succeeded and whose record the operation
/// log could not take: its change is made and must not be repeated.
const LOG_NOT_WRITTEN: u8 = 3;

/// Refuses a path `--out` gives in `args`, of whatever command, among the
/// records ARP keeps: a file written there makes the document it stands in
/// invalid ([`arp4_cli::project::ensure_outside_records`]).
fn outs_outside_records(args: &[std::ffi::OsString]) -> Result<()> {
    let options = args.iter().take_while(|argument| *argument != "--");
    for (at, argument) in options.enumerate() {
        if argument == "--out" {
            if let Some(path) = args.get(at + 1) {
                arp4_cli::project::ensure_outside_records(std::path::Path::new(path))?;
            }
        } else if let Some(path) = argument.to_str().and_then(|a| a.strip_prefix("--out=")) {
            arp4_cli::project::ensure_outside_records(std::path::Path::new(path))?;
        }
    }
    Ok(())
}

fn command_line() -> std::process::ExitCode {
    let typed: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let given = arguments::with_hyphenated_values(typed.clone());
    // The answer of a command that only reads is held until it is known that
    // no other command changed the documents meanwhile: what it read may be of
    // a document half put in place, or not there for that moment. It reads
    // again then.
    let mut tries = 3;
    let code = loop {
        tries -= 1;
        let (before, started) = (documents_changed(&given), std::time::Instant::now());
        let (code, only_reads) = answer(&typed, &given);
        let refused = code != 0;
        let again = only_reads
            && !LOCKED.load(std::sync::atomic::Ordering::Relaxed)
            && tries > 0
            && (refused || started.elapsed() < READ_AGAIN && !gives_out(&given))
            && !reads_input(&given)
            && documents_changed(&given) != before;
        if !again {
            break code;
        }
        response::discard();
    };
    response::flush();
    std::process::ExitCode::from(code)
}

/// Whether the command line `args` names a file to write, which a command run
/// again finds there.
fn gives_out(args: &[std::ffi::OsString]) -> bool {
    let mut names = args.iter().filter_map(|argument| argument.to_str());
    names.any(|argument| argument == "--out" || argument.starts_with("--out="))
}

/// Whether the command line `args` has the command read standard input, which
/// is read once.
fn reads_input(args: &[std::ffi::OsString]) -> bool {
    let mut given = args.iter().filter_map(|argument| argument.to_str());
    given.any(|argument| argument == "-" || argument.starts_with("--") && argument.ends_with("=-"))
}

/// A reading that took longer is not repeated for a change of the documents
/// that came within it, unless it failed.
const READ_AGAIN: std::time::Duration = std::time::Duration::from_secs(5);

/// When the documents of the project the command line `args` names last
/// changed ([`transaction::changed`]); `None` where there is no project.
fn documents_changed(args: &[std::ffi::OsString]) -> Option<[Option<std::time::SystemTime>; 2]> {
    let start = match arguments::root_argument(args) {
        Some(root) => PathBuf::from(root),
        None => std::env::current_dir().ok()?,
    };
    let root = arp4_cli::project::discover(&start).ok()?;
    Some(transaction::changed(&root.join(".arp")))
}

/// Runs the command line `given`, which the operation log records as it was
/// `typed`. Returns its exit code, and whether the command only reads.
fn answer(typed: &[std::ffi::OsString], given: &[std::ffi::OsString]) -> (u8, bool) {
    let given = given.to_vec();
    if let Err(message) = arguments::ensure_no_control(&given) {
        response::error("invalid_arguments", &message, Value::Null, &[]);
        return (2, false);
    }
    if let Some(root) = arguments::root_argument(&given) {
        suggested::set_root(&root);
    }
    let given = with_document_id(given);
    // A document whose files are not found refuses the command where it would
    // run, so that the operation log holds the attempt.
    let structure = structure_document(&given);
    let (args, unfound) = match &structure {
        None => (given.clone(), None),
        Some(named) => {
            let (paths, unfound) = match structure_paths(named) {
                Ok(paths) => (paths, None),
                Err(error) => ([".".into(), ".".into()], Some(error)),
            };
            (with_structure_paths(given.clone(), named, paths), unfound)
        }
    };
    let (mut cli, export, named, ignored) = match arguments::parse(&args) {
        Ok(parsed) => parsed,
        Err(error) => {
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) {
                error.exit();
            }
            let (message, details) = arguments::invalid(&error, &args);
            response::error("invalid_arguments", &message, details, &[]);
            return (2, false);
        }
    };
    cli.output.ignored = ignored.clone();
    let of_structure = structure
        .as_ref()
        .map(|named| (&named.id, named.proposal, named.adopted));
    let of_document = named
        .document
        .as_ref()
        .map(|id| (id, named.proposal, named.adopted));
    if let Some((id, proposal @ true, _) | (id, proposal, true)) = of_structure.or(of_document) {
        let which = if proposal { "--proposal" } else { "--adopted" };
        suggested::choose(id, which, cli::takers);
    }
    let full = cli.output.full;
    if let Err(error) = outs_outside_records(&args) {
        response::error(
            "invalid_arguments",
            &format!("{error:#}"),
            Value::Null,
            &ignored,
        );
        return (2, false);
    }
    if !matches!(
        cli.command,
        Command::Upgrade { .. } | Command::Skills { .. }
    ) {
        response::set_skills_outdated(skills_outdated(&args));
    }
    let structure_of = structure.as_ref().map(|named| named.id.as_str());
    let operation = operation_log::begin(&cli.command, typed, &named, structure_of);
    let only_reads = operation.is_none();
    let (outcome, operation) =
        operation_log::recorded_if_it_panics(operation, internal_error, || match unfound {
            Some(error) => Err(error),
            None => run(cli, export),
        });
    let logged = operation.is_none_or(|operation| {
        operation.end(match &outcome {
            Ok(true) => operation_log::Outcome::Done,
            Ok(false) => operation_log::Outcome::Failed(None),
            Err(error) => match rejection(error) {
                Some(payload) => operation_log::Outcome::Refused(payload["code"].as_str()),
                None => operation_log::Outcome::Failed(Some(format!("{error:#}"))),
            },
        })
    });
    let code = match outcome {
        Ok(true) if logged => 0,
        // The command did what it answered, and the log has no record of it.
        Ok(true) => LOG_NOT_WRITTEN,
        Ok(false) => 2,
        Err(e) => {
            // The commands a refusal calls for are written out with the
            // arguments of this one.
            match rejection(&e) {
                Some(payload) => response::reject(
                    &next_steps::after_refusal(payload.clone(), &after_program(&given), &named),
                    &ignored,
                    full,
                ),
                None => {
                    response::error("operation_failed", &format!("{e:#}"), Value::Null, &ignored)
                }
            }
            2
        }
    };
    (code, only_reads)
}

/// The arguments of a command line, without the program.
fn after_program(args: &[std::ffi::OsString]) -> Vec<String> {
    args.iter()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect()
}

/// Where and how `documents export --out`, or `script run --export`, writes
/// the export.
struct ExportFile<'a> {
    path: &'a std::path::Path,
    render: bool,
    calculate: bool,
}

/// Exports the document `document` to a new file, renders the places it
/// changed unless told not to, and tells the next step: the reply of
/// `documents export --out`, the details left to the report beside the file
/// unless `full`.
fn export_to_file(
    store: &Store,
    document: &str,
    file: &ExportFile<'_>,
    full: bool,
    include_hashes: bool,
) -> Result<Value> {
    // A file named by the option alone or by a bare name is resolved to its
    // place in .arp/cache/export; a path is echoed as given.
    let resolved;
    let path = if file.path.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        resolved = store.export_output(document, file.path)?;
        resolved.as_path()
    } else {
        file.path
    };
    let mut result = store.export(document, Some(path), file.calculate)?;
    let render = file
        .render
        .then(|| store.render_export(path, &result, RENDER_TIMEOUT));
    if !full {
        summarize_export(&mut result, include_hashes)?;
        let members = result.as_object_mut().unwrap();
        // The report beside the file holds the details, and the parts of
        // the file it changed.
        members.remove("excluded_by_reason");
        members.remove("changed_parts");
        // state says the file was written.
        members.remove("written");
    }
    result["state"] = json!("written");
    // Echo the path as given; the caller already resolved it.
    result["report"] = json!(path.with_extension(format!(
        "{}.report.json",
        path.extension().unwrap().to_string_lossy()
    )));
    result["output"] = json!(path);
    if let Some(render) = render {
        result["render"] = render;
    }
    // Open the images, or the output when none was rendered, then apply what
    // they show.
    export_next_steps(&mut result, document);
    Ok(result)
}

/// The next step of an export written to a file, `result`, of the document
/// `id`: apply what the images show, or, when a place was not rendered, open
/// the output first. With no image at all, apply is not offered: the agent that
/// cannot open the output tells the user.
fn export_next_steps(result: &mut Value, id: &str) {
    // What no longer keeps the form is put right before anything is looked
    // at: apply refuses the export as it is.
    if let Some(differences) = result["form_differences"]
        .as_array()
        .filter(|differences| !differences.is_empty())
    {
        let count = differences.len();
        result["detail"] = json!(format!(
            "form_differences lists {count} place{} where the export no longer keeps the form of the original, and apply refuses it as it is. Put them right, then export again. {}",
            if count == 1 { "" } else { "s" },
            arp4_cli::documents::form_remedies(differences)
        ));
        return;
    }
    let rendered = |key: &str| {
        result["render"][key]
            .as_array()
            .is_some_and(|list| !list.is_empty())
    };
    let (images, failures) = (rendered("images"), rendered("failures"));
    if images {
        // Each image shows other changes: one looked at is not the others.
        // Those of a document drawn by its pages are its first pages.
        let count = result["render"]["images"].as_array().map_or(0, Vec::len);
        let pages = result["render"]["pages"].as_u64().unwrap_or(0);
        let mut detail = if pages > 1 {
            format!(
                "Open {} of render.images before apply, and look for each change there: the images are the pages of the document from the first, whether or not they show a change.",
                if count == 1 {
                    "the image".to_owned()
                } else {
                    format!("all {count} images")
                }
            )
        } else if count == 1 {
            "Open the image of render.images and check the change there before apply.".to_owned()
        } else {
            format!(
                "Open all {count} images of render.images before apply: each shows other changes, and one looked at says nothing of the rest."
            )
        };
        if let Some(left) = result["render"]["unrendered"]["places"]
            .as_array()
            .filter(|left| !left.is_empty())
        {
            detail.push_str(&format!(
                " {} in render.unrendered: render them with documents render, or say in --reason which changes no image showed.",
                if left.len() == 1 {
                    "1 more place is".to_owned()
                } else {
                    format!("{} more places are", left.len())
                }
            ));
        }
        if result["render"]["unrendered_pages"].is_string() {
            detail.push_str(&format!(
                " The pages after {count} are not rendered, and a change there is in no image: render its page as render.unrendered_pages tells, or say in --reason which changes no image showed."
            ));
        }
        result["detail"] = json!(detail);
    }
    if failures {
        let output = result["output"].as_str().unwrap_or_default().to_owned();
        let opened = result["detail"]
            .as_str()
            .map(|detail| format!(" {detail}"))
            .unwrap_or_default();
        result["detail"] = json!(format!(
            "{} (render.failures says why, and error.recovery there how to recover: do that first). Where no image shows a change, apply only once you have opened {output} yourself and seen it there; when you cannot, do not apply: tell the user that the edit is exported to {output} but not rendered, and why, and leave the original as it is.{opened}",
            if images {
                "Some places were not rendered"
            } else {
                "No image was rendered"
            }
        ));
    }
    if images || !failures {
        result["next_actions"] = json!([suggest(
            "documents apply",
            &[id],
            "--reason \"<what the images show>\" --layout-reviewed"
        )]);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_drawing_read_on_stdout_is_placed_by_its_cells() {
        let mut shape = json!({"anchor":{"from":{"col":4,"row":8},"kind":"twoCellAnchor","to":{"col":12,"row":10}},
            "font":{"size":9},"geometry":"flowChartProcess","id":"xl/drawings/drawing1.xml#3","kind":"shape",
            "name":"フロー_入力チェック","text":"入力チェック","transform":{"off":{"x":"1","y":"2"}}});
        brief_drawing(&mut shape);
        assert_eq!(
            shape,
            json!({"at":"E9:M11","geometry":"flowChartProcess","id":"xl/drawings/drawing1.xml#3",
                "kind":"shape","name":"フロー_入力チェック","text":"入力チェック"})
        );
        let mut line = json!({"anchor":{"from":{"col":0,"row":0},"to":{"col":0,"row":0}},"kind":"connector",
            "connections":[{"basis":"explicit","end":"stCxn","site":"2","target":"d#2"},
                {"basis":"explicit","end":"endCxn","site":"0","target":"d#3"}]});
        brief_drawing(&mut line);
        assert_eq!(
            line,
            json!({"at":"A1","kind":"connector","connects":{"start":"d#2","end":"d#3"}})
        );
        // An anchor without cells is kept as it is.
        let mut placed = json!({"anchor":{"kind":"absoluteAnchor","pos":{"x":"1"}}});
        brief_drawing(&mut placed);
        assert_eq!(placed["anchor"]["kind"], "absoluteAnchor");
    }

    #[test]
    fn an_unreviewed_interpretation_carried_tells_no_check() {
        let carried = |review: &str| {
            let mut carried = json!({"by":"apply","review":review,"moved":0,
                "reasons":["3 cells changed in value; check that their elements still read them right"],
                "affected":[{"id":"t","kind":"element","reason":"changed","cells":["a","b","c"]}]});
            summarize_carried(&mut carried);
            carried
        };
        let unreviewed = carried("not_reviewed");
        assert!(unreviewed.get("reasons").is_none() && unreviewed.get("affected").is_none());
        assert_eq!(unreviewed["review"], "not_reviewed");
        // A review the change lapsed is told what to check.
        let lapsed = carried("pending");
        assert_eq!(lapsed["affected"][0]["cells"], 3, "{lapsed}");
        assert!(lapsed["reasons"].is_array(), "{lapsed}");
    }

    /// The images of a document drawn by its pages are its first pages, not
    /// its changes, and a change past them is in none.
    #[test]
    fn an_export_drawn_by_its_pages_tells_that_a_change_may_be_in_no_image() {
        let detail = |render: Value| {
            let mut result = json!({"output":".arp/cache/export/o.docx","render":render});
            export_next_steps(&mut result, "o.docx");
            result["detail"].as_str().unwrap().to_owned()
        };
        let whole = detail(json!({"pages":2,"failures":[],
            "images":[{"image":"1.png"},{"image":"2.png"}]}));
        assert!(
            whole.starts_with("Open all 2 images of render.images")
                && whole.contains("the pages of the document from the first")
                && !whole.contains("are not rendered"),
            "{whole}"
        );
        let cut = detail(
            json!({"pages":12,"failures":[],"unrendered_pages":"3-12: a command",
            "images":[{"image":"1.png"},{"image":"2.png"}]}),
        );
        assert!(
            cut.contains("The pages after 2 are not rendered")
                && cut.contains("render.unrendered_pages"),
            "{cut}"
        );
    }

    #[test]
    fn a_panic_is_told_as_a_defect_with_what_it_said() {
        for panic in [
            std::panic::catch_unwind(|| panic!("no such row")).unwrap_err(),
            std::panic::catch_unwind(|| panic!("no such {}", "row")).unwrap_err(),
        ] {
            let told = internal_error(&*panic);
            assert!(
                told.contains("no such row") && told.contains("a defect of ARP"),
                "{told}"
            );
        }
    }

    #[test]
    fn an_export_offers_apply_after_every_image_is_opened() {
        let written = |render: Value| {
            let mut result = json!({"output":".arp/cache/export/o.xlsx","render":render});
            export_next_steps(&mut result, "o.xlsx");
            result
        };
        let failure = json!({"sheet":"S","error":{"recovery":"r"}});
        let none = written(json!({"images":[],"failures":[failure]}));
        assert!(none.get("next_actions").is_none(), "{none}");
        let detail = none["detail"].as_str().unwrap();
        assert!(detail.starts_with("No image was rendered") && detail.contains("do not apply"));
        let some = written(json!({"images":[{"image":"i.png"}],"failures":[failure]}));
        assert!(
            some["next_actions"][0]
                .as_str()
                .unwrap()
                .contains("documents apply o.xlsx")
        );
        assert!(
            some["detail"]
                .as_str()
                .unwrap()
                .starts_with("Some places were not rendered")
        );
        assert!(
            some["detail"]
                .as_str()
                .unwrap()
                .contains("Open the image of render.images"),
            "{some}"
        );
        // Rendered whole, or not rendered on request, apply follows; every
        // image is to be opened first, and what was not drawn rendered or
        // named.
        for render in [
            json!({"images":[{"image":"i.png"}],"failures":[]}),
            Value::Null,
        ] {
            let all = written(render);
            assert!(
                all.get("detail").is_none()
                    || all["detail"]
                        .as_str()
                        .unwrap()
                        .starts_with("Open the image"),
                "{all}"
            );
            assert!(
                all["next_actions"][0]
                    .as_str()
                    .unwrap()
                    .contains("documents apply")
            );
        }
        let three = written(
            json!({"images":[{"image":"1.png"},{"image":"2.png"},{"image":"3.png"}],
            "failures":[],"unrendered":{"places":[{"sheet":"S","rows":"5"}]}}),
        );
        let detail = three["detail"].as_str().unwrap();
        assert!(
            detail.starts_with("Open all 3 images of render.images before apply")
                && detail.contains("1 more place is in render.unrendered"),
            "{detail}"
        );
    }

    /// A command that wrote its file, or read its input, is not run again.
    #[test]
    fn options_are_found_with_their_value_beside_them_or_joined() {
        let of = |line: &str| -> Vec<std::ffi::OsString> {
            line.split(' ').map(std::ffi::OsString::from).collect()
        };
        for line in ["x diff a --out b.json", "x diff a --out=b.json"] {
            assert!(gives_out(&of(line)) && !reads_input(&of(line)), "{line}");
        }
        for line in ["x reply --input -", "x reply --input=-"] {
            assert!(reads_input(&of(line)) && !gives_out(&of(line)), "{line}");
        }
        let neither = of("x search a- --limit=2 --output");
        assert!(!gives_out(&neither) && !reads_input(&neither));
    }

    /// A cell read on stdout is its address and value, with what else it
    /// holds as a third member; one too large for a line stays an object.
    #[test]
    fn a_cell_read_on_stdout_is_its_address_and_value() {
        let mut plain = json!({"address":"A2","value":"EQ-0001"});
        line_cell(&mut plain);
        assert_eq!(plain, json!(["A2", "EQ-0001"]));
        let mut formula =
            json!({"address":"C3","value":12,"formula":"A3*B3","style":{"bold":true}});
        line_cell(&mut formula);
        assert_eq!(
            formula,
            json!(["C3", 12, {"formula":"A3*B3","style":{"bold":true}}])
        );
        let mut empty = json!({"address":"D4","formula":"A4"});
        line_cell(&mut empty);
        assert_eq!(empty, json!(["D4", null, {"formula":"A4"}]));
        let mut long = json!({"address":"A1","value":"字".repeat(3000)});
        line_cell(&mut long);
        assert_eq!(long["address"], "A1", "{long}");
    }

    /// A reply tells once what an export made with an edit tells too, and
    /// leaves the parts of the file to --full.
    #[test]
    fn a_reply_tells_once_what_its_export_tells() {
        let mut reply = json!({"state":"written","document_id":"a.docx",
            "verification":{"format":"docx","layout_review_required":true,"text_changes":1,
                "changed_parts":["word/document.xml"]},
            "export":{"document_id":"a.docx","format":"docx","layout_review_required":true,
                "text_changes":1,"state":"written","changed_parts":["word/document.xml"],
                "render":{"failures":[],"images":[{"image":"1.png"}]}}});
        // render.failures stays when it lists none: it says all was drawn.
        lean_reply(&mut reply);
        assert!(reply.get("verification").is_none(), "{reply}");
        assert_eq!(
            reply["export"],
            json!({"format":"docx","layout_review_required":true,"text_changes":1,
                "state":"written","render":{"failures":[],"images":[{"image":"1.png"}]}})
        );
        // What the export does not tell stays.
        let mut reply = json!({"verification":{"layout_review_required":true,
            "requires_excel_recalculation":false,"changed_parts":["xl/worksheets/sheet1.xml"]},
            "render":{"failures":[{"reason":"no Excel"}]}});
        lean_reply(&mut reply);
        assert_eq!(
            reply,
            json!({"verification":{"layout_review_required":true,
                "requires_excel_recalculation":false},
                "render":{"failures":[{"reason":"no Excel"}]}})
        );
    }

    /// An export that no longer keeps the form tells how the kinds it lists
    /// are put right, and no other.
    #[test]
    fn form_differences_tell_how_the_listed_kinds_are_put_right() {
        let detail = |kinds: &[&str]| {
            let listed: Vec<Value> = kinds.iter().map(|kind| json!({"kind":kind})).collect();
            let mut result = json!({"form_differences":listed});
            export_next_steps(&mut result, "book.xlsx");
            assert!(result.get("next_actions").is_none(), "{result}");
            result["detail"].as_str().unwrap().to_owned()
        };
        let one = detail(&["inserted_row_unlike"]);
        assert!(
            one.starts_with("form_differences lists 1 place where")
                && one.contains("inserted_row_unlike: a format laid over")
                && !one.contains("values_shifted")
                && !one.contains("font_unlike_column")
                && !one.contains("bottom_line_above_inserted_rows"),
            "{one}"
        );
        // The two shifts are put right alike, and told once.
        let shifts = detail(&[
            "values_shifted_up",
            "values_shifted_down",
            "font_unlike_column",
        ]);
        assert!(
            shifts.contains("values_shifted_down, values_shifted_up: the cells took")
                && shifts.matches("the cells took").count() == 1
                && shifts.contains("font_unlike_column: the text written")
                && !shifts.contains("inserted_row_unlike"),
            "{shifts}"
        );
    }

    /// A search tells when its index was written, and of no document
    /// refreshed, with --full alone.
    #[test]
    fn a_search_summary_leaves_the_index_time_to_full() {
        assert_eq!(
            search_summary(false, 3, 1_797_263_596, None),
            json!({"indexed_documents":3,"source_checked_this_search":false})
        );
        assert_eq!(
            search_summary(false, 3, 1_797_263_596, Some(2)),
            json!({"indexed_documents":3,"source_checked_this_search":true,"refreshed_documents":2})
        );
        assert_eq!(
            search_summary(true, 3, 1_797_263_596, Some(0)),
            json!({"indexed_documents":3,"source_checked_this_search":true,
                "refreshed_documents":0,"indexed_at_unix":1_797_263_596u64})
        );
    }

    /// The list of a group's commands tells each in a sentence, and an
    /// editing command by its own description: the options that export
    /// after an edit are added to it without theirs.
    #[test]
    fn a_list_of_commands_tells_each_in_a_sentence() {
        fn walk(command: &clap::Command, path: &str, long: &mut Vec<String>) {
            for sub in command.get_subcommands() {
                let path = format!("{path} {}", sub.get_name());
                let about = sub.get_about().map(ToString::to_string).unwrap_or_default();
                if about.len() > 180 {
                    long.push(format!("{path} ({})", about.len()));
                }
                walk(sub, &path, long);
            }
        }
        let command = cli::command();
        let mut long = vec![];
        walk(&command, "arp4", &mut long);
        assert!(long.is_empty(), "{long:?}");
        let insert = command
            .find_subcommand("documents")
            .and_then(|documents| documents.find_subcommand("rows"))
            .and_then(|rows| rows.find_subcommand("insert"))
            .unwrap();
        let about = insert.get_about().unwrap().to_string();
        assert!(about.starts_with("Insert rows"), "{about}");
        assert!(
            insert
                .get_arguments()
                .any(|argument| argument.get_id() == "export")
        );
    }

    use super::*;

    /// The option number names the purge delay: unset, it is mimalloc v3's
    /// 1000 ms, and setting it reads back.
    #[test]
    fn the_purge_delay_option_is_the_one_released_at_once() {
        if std::env::var_os("MIMALLOC_PURGE_DELAY").is_some() {
            return;
        }
        assert_eq!(unsafe { mi_option_get(PURGE_DELAY) }, 1000);
        release_freed_memory_soon();
        assert_eq!(unsafe { mi_option_get(PURGE_DELAY) }, RELEASE_AFTER_MS);
    }
}
