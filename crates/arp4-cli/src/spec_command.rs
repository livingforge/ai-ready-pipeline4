use super::*;

pub(crate) fn execute(command: SpecCommand, output: Output) -> Result<bool> {
    use arp4_cli::{data::read_as, specifications as spec};
    match command {
        SpecCommand::Structure { root, command } => {
            let root = arp4_cli::data::project_folder(&root)?;
            use arp4_cli::document_structure::StructureCommand;
            let _lock = if matches!(
                &command,
                StructureCommand::Init { .. }
                    | StructureCommand::Render { .. }
                    | StructureCommand::Region { .. }
                    | StructureCommand::Review { .. }
                    | StructureCommand::Edit { .. }
            ) {
                Some(documents_lock(&root)?)
            } else {
                None
            };
            let command = match command {
                StructureCommand::Read {
                    extraction,
                    structure,
                    sheet,
                    range,
                    ..
                } => StructureCommand::Read {
                    extraction,
                    structure,
                    sheet,
                    range,
                    whole: output.full,
                },
                command => command,
            };
            let mut result = arp4_cli::document_structure::execute(&root, command)?;
            result["ok"] = json!(true);
            output.note_ignored(&mut result);
            // Read returns complete cell and image context; never truncate this protocol.
            response::print(&serde_json::to_string(&result)?);
        }
        SpecCommand::Workflow { paths, command } => {
            let paths = paths.resolve()?;
            let reading = matches!(command, arp4_cli::workflow::WorkflowCommand::Read { .. });
            let only_reads = command.only_reads();
            let configured_export = matches!(command, arp4_cli::workflow::WorkflowCommand::Export)
                && paths.output.is_some();
            // Status-shaped results list tasks; the reading protocol returns evidence.
            let status_view = !matches!(
                command,
                arp4_cli::workflow::WorkflowCommand::Read { .. }
                    | arp4_cli::workflow::WorkflowCommand::Inspect { .. }
                    | arp4_cli::workflow::WorkflowCommand::Handoff { .. }
                    | arp4_cli::workflow::WorkflowCommand::Receipt { .. }
                    | arp4_cli::workflow::WorkflowCommand::Next
                    | arp4_cli::workflow::WorkflowCommand::ValidateReply { .. }
            );
            let history = matches!(command, arp4_cli::workflow::WorkflowCommand::History);
            let mut result = if configured_export {
                let out = paths.output.as_ref().unwrap();
                ensure!(
                    arp4_cli::workflow::publish(&paths.root, out)?,
                    "formal export requires complete reviewed generation"
                );
                json!({"state":"exported","output":out})
            } else {
                arp4_cli::workflow::execute(&paths.root, command)?
            };
            // Every command that leaves the run complete publishes it. What
            // keeps it from doing so undoes nothing the command did, and must
            // not be taken for its refusal.
            if !configured_export
                && result["status"] == "complete"
                && let Some(out) = &paths.output
            {
                if only_reads {
                    if result
                        .get("exports")
                        .is_some_and(|exports| !arp4_cli::workflow::published(out, exports))
                    {
                        result["publication"] = json!({"state":"not_published","output":out,
                            "message":"The fixed output does not hold this run.",
                            "next_action":"export, if it is this run it should hold."});
                    }
                } else {
                    match arp4_cli::workflow::publish(&paths.root, out) {
                        Ok(true) => result["output"] = json!(out),
                        Ok(false) => {}
                        Err(error) => {
                            result["publication"] = json!({"state":"refused","output":out,
                                "message":format!("{error:#}"),
                                "next_action":"The run is complete, and the fixed output was left as it was. Move a file edited there or added to it elsewhere, then export."});
                        }
                    }
                }
            }
            let ok = result["status"] != "blocked";
            if history {
                // One window over both lists; page.total is the longer one.
                let mut longest = json!({"total":0});
                for key in ["submissions", "runs"] {
                    let rows = result[key].as_array().cloned().unwrap_or_default();
                    let page = output.page(rows);
                    result[key] = page["items"].clone();
                    if page["page"]["total"].as_u64() >= longest["total"].as_u64() {
                        longest = page["page"].clone();
                    }
                }
                result["page"] = longest;
                output.emit(result, ok);
            } else if status_view {
                if let Some(tasks) = result.get("tasks").and_then(Value::as_array).cloned() {
                    let page = output.page(tasks);
                    result["tasks"] = page["items"].clone();
                    result["page"] = page["page"].clone();
                }
                output.emit(result, ok);
            } else {
                // Reading material uses the project format; control responses stay JSON.
                result["ok"] = json!(ok);
                output.note_ignored(&mut result);
                if reading {
                    let format: arp4_cli::agent_format::AgentFormat =
                        serde_json::from_value(result["format"].clone())?;
                    response::print(&format.encode(&result)?);
                } else {
                    response::print(&serde_json::to_string(&result)?);
                }
            }
            if !ok {
                return Ok(false);
            }
        }
        SpecCommand::Semantic { root, command } => {
            use arp4_cli::semantic;
            let reading_root = match root {
                Some(root) => arp4_cli::project::open(&root)?,
                None => std::env::current_dir()?,
            };
            let format = arp4_cli::project::agent_read_format(&reading_root)?;
            match command {
                SemanticCommand::Changes { before, after, out } => {
                    let plan =
                        semantic::changes(&spec::load_input(&before)?, &spec::load_input(&after)?)?;
                    immutable(&out, &encoded(&plan))?;
                    output.emit(json!({"state":"saved","plan":out,"reextract":plan["reextract"],"removed":plan["removed"]}),true);
                }
                SemanticCommand::Packet {
                    input,
                    document,
                    out,
                } => {
                    let input = spec::load_input(&input)?;
                    let packet = semantic::packet(&input, &document)?;
                    let task = format.task(semantic::PROMPT, &packet)?;
                    immutable(&out, task.as_bytes())?;
                    output.emit(json!({"state":"saved","task":out,"packet":packet["packet"],"sources":packet["sources"]["rows"].as_array().unwrap().len(),"bytes":task.len()}), true);
                }
                SemanticCommand::Assemble {
                    input,
                    reply,
                    actor,
                    out,
                } => {
                    let report =
                        arp4_cli::semantic_operations::assemble(&input, &reply, &actor, &out)?;
                    output.emit(json!({"state":"assembled","out":out,"ready":report.ready,"summary":report.summary,
                        "coverage":spec::told_coverage(report.coverage,output.full)}),true);
                }
                SemanticCommand::ReviewPacket {
                    source,
                    context_source,
                    sheet,
                    expanded,
                    input,
                    model,
                    catalog,
                    document,
                    out,
                } => {
                    let scope = (!source.is_empty()).then_some(semantic::ReviewScope {
                        sources: source,
                        context: context_source,
                    });
                    let packet = semantic::review_packet_selected(
                        &spec::load_input(&input)?,
                        &spec::load_model(&model)?,
                        &read_as(&catalog)?,
                        document.as_deref(),
                        sheet.as_deref(),
                        scope.as_ref(),
                    )?;
                    let task = format.task(
                        semantic::REVIEW_PROMPT,
                        &if expanded {
                            packet.clone()
                        } else {
                            semantic::compact_review(&packet)
                        },
                    )?;
                    immutable(&out, task.as_bytes())?;
                    output.emit(json!({"state":"saved","task":out,"packet":packet["packet"],"bytes":task.len()}),true);
                }
                SemanticCommand::ReviewApply {
                    review_plan,
                    input,
                    model,
                    catalog,
                    review,
                    reviewer,
                    out,
                } => {
                    let report = arp4_cli::semantic_operations::apply_reviews(
                        &input,
                        &model,
                        &catalog,
                        &review,
                        &reviewer,
                        &out,
                        review_plan.map(|p| read_as(&p)).transpose()?,
                    )?;
                    output.emit(json!({"state":"saved","ready":report.ready,"model":out,"summary":report.summary,
                        "coverage":spec::told_coverage(report.coverage,output.full)}),true);
                    return Ok(true);
                }
                SemanticCommand::Finalize {
                    input,
                    model,
                    catalog,
                    plan,
                    out,
                    registry_out,
                    project,
                } => {
                    let registry_out = if registry_out {
                        // What is wrong with it finalize tells.
                        if let Ok(catalog) = read(&catalog, None) {
                            crate::operation_log::run_for(catalog["actor"].as_str());
                        }
                        let root = arp4_cli::project::discover(&reading_root)?;
                        Some(under(&root, ".arp/registry")?)
                    } else {
                        None
                    };
                    arp4_cli::semantic_operations::finalize(
                        &input,
                        &model,
                        &catalog,
                        &plan,
                        &out,
                        registry_out.as_deref(),
                        project,
                    )?;
                    output.emit(
                        json!({"state":"assigned","out":out,"registry":registry_out}),
                        true,
                    );
                }
            }
        }
        SpecCommand::Registry { root, command } => {
            let root = match root {
                Some(root) => arp4_cli::project::open(&root)?,
                None => arp4_cli::project::discover(&std::env::current_dir()?)?,
            };
            let canonical = under(&root, ".arp/registry")?;
            use arp4_cli::registry;
            match command {
                RegistryCommand::Init {
                    input,
                    model,
                    catalog,
                    project,
                } => {
                    // Before what the files hold, which mended would be refused
                    // all the same.
                    registry::absent(&canonical)?;
                    let ledger = PathBuf::from(format!("{}.ids.json", model.display()));
                    let catalog: registry::Catalog = read_as(&catalog)?;
                    crate::operation_log::run_for(Some(&catalog.actor));
                    let r = registry::import(
                        spec::load_input(&input)?,
                        spec::load_model(&model)?,
                        read_as(&ledger)?,
                        catalog,
                        project,
                    )?;
                    registry::save(&r, &canonical)?;
                    output.emit(json!({"state":"initialized","root":canonical,"summary":registry::summary(&r)?}),true);
                }
                RegistryCommand::Preflight {
                    input,
                    model,
                    catalog,
                    project,
                } => {
                    let (input_path, model_path) = (input, model);
                    let input = spec::load_input(&input_path)?;
                    let ledger_path = PathBuf::from(format!("{}.ids.json", model_path.display()));
                    let model = spec::load_model(&model_path)?;
                    let ledger: arp4_cli::specification_ids::Ledger = read_as(&ledger_path)?;
                    let catalog: registry::Catalog = read_as(&catalog)?;
                    let mut report = registry::preflight(
                        &input, &model, &ledger, &catalog, &project, &canonical,
                    )?;
                    let ready = report["ready"] == true;
                    if !output.full {
                        report = registry::told_preflight(report);
                    }
                    let failed = |name: &str| {
                        report["checks"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|check| check["name"] == name && check["ok"] == false)
                    };
                    if failed("model_validation") {
                        // `spec check` takes no --root, which `suggest` would add.
                        let check = [
                            "spec",
                            "check",
                            "--input",
                            &input_path.to_string_lossy(),
                            "--model",
                            &model_path.to_string_lossy(),
                        ]
                        .map(str::to_owned);
                        report["next_actions"] = json!([arp4_cli::suggested::again(&check, &[])]);
                    }
                    output.emit(report, ready);
                    if !ready {
                        return Ok(false);
                    }
                }
                RegistryCommand::Apply { change, input } => {
                    let change = registry::Change::read(read(&change, None)?)?;
                    crate::operation_log::run_for(Some(&change.actor));
                    let r = registry::update(
                        &canonical,
                        change,
                        input
                            .iter()
                            .map(|p| spec::load_input(p))
                            .collect::<Result<Vec<_>>>()?,
                    )?;
                    output.emit(json!({"state":"revised","root":canonical,"summary":registry::summary(&r)?}),true);
                }
                RegistryCommand::Check => {
                    let r = registry::load(&canonical)?;
                    output.emit(
                        json!({"state":"valid","summary":registry::summary(&r)?}),
                        true,
                    );
                }
                RegistryCommand::Render => {
                    let out = under(&root, ".arp/cache/registry")?;
                    registry::render(&registry::load(&canonical)?, &out)?;
                    output.emit(json!({"state":"rendered","out":out}), true);
                }
            }
        }
        SpecCommand::AssignIds {
            input,
            model,
            plan,
            previous,
            out,
        } => {
            use arp4_cli::specification_ids;
            let input = spec::load_input(&input)?;
            let model = spec::load_model(&model)?;
            spec::assess(&input, &model)?;
            let sidecar = |p: &std::path::Path| PathBuf::from(format!("{}.ids.json", p.display()));
            let previous = previous
                .map(|path| -> Result<_> {
                    Ok((spec::load_model(&path)?, read_as(&sidecar(&path))?))
                })
                .transpose()?;
            let (model, ledger) = specification_ids::assign(model, read_as(&plan)?, previous)?;
            spec::assess(&input, &model)?;
            let ledger_path = sidecar(&out);
            let model_bytes = encoded(&serde_json::to_value(&model)?);
            let ledger_bytes = encoded(&serde_json::to_value(&ledger)?);
            for (path, bytes) in [(&out, &model_bytes), (&ledger_path, &ledger_bytes)] {
                ensure!(
                    !path.exists() || fs::read(path)? == *bytes,
                    "output already exists with different content: {}",
                    path.display()
                );
            }
            immutable(&ledger_path, &ledger_bytes)?;
            immutable(&out, &model_bytes)?;
            output.emit(json!({"state":"assigned","model":out,"ledger":ledger_path,"items":model.items.len()}), true);
        }
        SpecCommand::Sources {
            input,
            document,
            out,
        } => {
            immutable(
                &out,
                spec::source_view(&spec::load_input(&input)?, document.as_deref())?.as_bytes(),
            )?;
            output.emit(json!({"state":"saved","sources":out}), true);
        }
        SpecCommand::Schema { out } => {
            immutable(&out, &encoded(&spec::schema()))?;
            output.emit(json!({"state":"saved","schema":out}), true);
        }
        SpecCommand::Capture {
            extraction,
            document,
            root,
            out,
        } => {
            // Before what the extractions hold: a refusal of them names the
            // project in the commands that go on.
            let project = root
                .as_deref()
                .map(arp4_cli::data::project_folder)
                .transpose()?;
            let mut input = spec::capture(&extraction, root.as_deref())?;
            if !document.is_empty() {
                let root = project.context("--root required with --document")?;
                let store = arp4_cli::documents::Store::open(&root)?;
                // The folder given of each document, which its record names.
                let mut folders = std::collections::BTreeMap::new();
                for path in &extraction {
                    let record = read(&path.join("document.yml"), Some("document"))?;
                    folders.insert(record["document_id"].as_str().map(str::to_owned), path);
                }
                let mut seen = std::collections::BTreeSet::new();
                for id in document {
                    ensure!(seen.insert(id.clone()), "--document names {id} twice");
                    let folder = store.document(&id)?;
                    let inspected = store.inspect(&folder, false)?;
                    let given = folders.get(&Some(id.clone())).with_context(|| {
                        format!("--document names {id}, whose folder --extraction does not give: add .arp/documents/{id} there")
                    })?;
                    ensure!(
                        arp4_cli::extraction::read(given)? == *inspected.original_extraction(),
                        "{} does not hold the version of {id} that is adopted, whose structure --document takes: give .arp/documents/{id} with --extraction, once its proposal is adopted",
                        given.display()
                    );
                    let (structure, _) = store.current_interpretation(&inspected)?;
                    // The structure before the review of the document: saving
                    // an accepted structure calls for that review again.
                    arp4_cli::document_structure::attach(
                        &root,
                        inspected.original_extraction(),
                        &structure.to_value(),
                        &mut input,
                    )?;
                    if !inspected.reviewed {
                        store.inspect(&folder, true)?;
                    }
                }
            }
            spec::validate_structure_requirements(&input)?;
            let bytes = encoded(&serde_json::to_value(&input)?);
            immutable(&out, &bytes)?;
            output.emit(json!({"state":"captured","input":out,"input_hash":hash(&bytes),"sources":input.sources.len(),
                        "warnings":arp4_cli::data::specific_warnings(input.warnings.iter().map(String::as_str))}), true);
        }
        SpecCommand::Prompt { out } => {
            immutable(&out, spec::PROMPT.as_bytes())?;
            output.emit(json!({"state":"saved","prompt":out}), true);
        }
        SpecCommand::Check { input, model, out } => {
            // A page of issues reads the assessment saved for these files.
            let mut report = if let Some(path) = &out {
                let report = spec::assess(&spec::load_input(&input)?, &spec::load_model(&model)?)?;
                immutable(path, &encoded(&serde_json::to_value(&report)?))?;
                json!({"ready":report.ready,"assurance":report.assurance,"summary":report.summary,
                    "coverage":report.coverage})
            } else {
                spec::page_assessment(&input, &model)?
            };
            let ready = report["ready"] == true;
            let mut result = if out.is_none() {
                output.page(
                    report["issues"]
                        .as_array_mut()
                        .map(std::mem::take)
                        .unwrap_or_default(),
                )
            } else {
                json!({"report":out})
            };
            result["summary"] = report["summary"].take();
            result["coverage"] = spec::told_coverage(report["coverage"].take(), output.full);
            result["assurance"] = report["assurance"].take();
            result["state"] = json!(if ready { "ready" } else { "blocked" });
            output.emit(result, ready);
            return Ok(ready);
        }
        SpecCommand::Render {
            input,
            model,
            out,
            draft,
        } => {
            let report_path = arp4_cli::semantic_operations::render(&input, &model, &out, draft)?;
            output.emit(
                        json!({"state":if draft {"draft"} else {"rendered"},"output":out,"report":report_path}),
                        true,
                    );
        }
    }
    Ok(true)
}
