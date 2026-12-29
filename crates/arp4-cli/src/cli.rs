use crate::response::Output;
use crate::workspace;
use arp4_cli::documents::option_values::{
    border, cell, cells, color_or_none, number, number_format, only_color, row_height, text,
};
use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    version,
    about = "ARP Rust: Excel, Word, PPTX, PDF and HTML document workflow"
)]
pub(crate) struct Cli {
    #[command(flatten)]
    pub(crate) output: Output,
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// The command line as it is parsed: [`Cli`] with the options of
/// [`ExportAfter`] on every documents command that edits a document, which
/// are those taking --dry-run and --proposal. The steps of `documents edit` and the
/// commands a script runs are read by [`Cli`] alone and take none: the
/// command holding them exports.
pub(crate) fn command() -> clap::Command {
    fn with_export(mut command: clap::Command) -> clap::Command {
        let names: Vec<String> = command
            .get_subcommands()
            .map(|sub| sub.get_name().to_owned())
            .collect();
        for name in names {
            command = command.mut_subcommand(name, with_export);
        }
        // Without --proposal the command names no adopted document to
        // write back (record takes the proposal alone).
        let has = |id: &str| {
            command
                .get_arguments()
                .any(|argument| argument.get_id() == id)
        };
        if has("dry_run") && has("proposal") && has("document") {
            command = <ExportAfter as clap::Args>::augment_args(command);
        }
        command
    }
    /// A `spec structure` command that takes the extraction and the view
    /// takes the document's ID in their place.
    fn with_document(command: clap::Command) -> clap::Command {
        let has = |id: &str| {
            command
                .get_arguments()
                .any(|argument| argument.get_id() == id)
        };
        if !(has("extraction") && has("structure")) {
            return command;
        }
        let either = |argument: clap::Arg| {
            argument
                .required(false)
                .required_unless_present("document")
                .conflicts_with("document")
        };
        command
            .mut_arg("extraction", either)
            .mut_arg("structure", either)
            .arg(
                clap::Arg::new("document")
                    .value_name("DOCUMENT")
                    .help("Document ID, in place of --extraction and --structure: the document's folder, which names its extraction (.arp/documents/<ID>, or .arp/changes/<ID> for a proposal), and the view documents structure-read wrote for it (.arp/work/structure/<ID>.yml)"),
            )
            .arg(
                clap::Arg::new("proposal")
                    .long("proposal")
                    .action(clap::ArgAction::SetTrue)
                    .requires("document")
                    .help("The proposal of the document, when it has an adopted document too. Without --proposal or --adopted, the one of the two the view is of"),
            )
            .arg(
                clap::Arg::new("adopted")
                    .long("adopted")
                    .action(clap::ArgAction::SetTrue)
                    .requires("document")
                    .conflicts_with("proposal")
                    .help("The adopted document, when the document has a proposal too"),
            )
    }
    /// The options naming a person or a model refuse a blank name on every
    /// command, before it changes anything: no record can hold it.
    fn with_names(command: clap::Command) -> clap::Command {
        let text = clap::builder::ValueParser::string().type_id();
        command
            .mut_args(|argument| {
                let names = ["reviewer", "actor", "approved_by", "model"]
                    .iter()
                    .any(|name| argument.get_id() == name);
                // A model of `spec` is a file.
                if names && argument.get_value_parser().type_id() == text {
                    argument.value_parser(name)
                } else {
                    argument
                }
            })
            .mut_subcommands(with_names)
    }
    let command = <Cli as clap::CommandFactory>::command()
        .mut_subcommand("documents", with_export)
        .mut_subcommand("spec", |spec| {
            spec.mut_subcommand("structure", |structure| {
                let names: Vec<String> = structure
                    .get_subcommands()
                    .map(|sub| sub.get_name().to_owned())
                    .collect();
                names.into_iter().fold(structure, |structure, name| {
                    structure.mut_subcommand(name, with_document)
                })
            })
        });
    with_names(command)
}

/// The name of a person or a model, without the blanks around it: with them
/// it would be another person to who counts by the name.
fn name(text: &str) -> Result<String, String> {
    if arp4_cli::data::blank(text) {
        return Err("give a name, not a blank".to_owned());
    }
    Ok(text.trim().to_owned())
}

/// The export an editing command was given to make after its edit, with the
/// document the command names.
#[derive(Default)]
pub(crate) struct ExportRequest {
    pub after: ExportAfter,
    pub document: String,
    pub proposal: bool,
    pub adopted: bool,
}

impl ExportRequest {
    /// The export the command line `matches` asks for, when it asks for one.
    pub(crate) fn of(matches: &clap::ArgMatches) -> Option<Self> {
        let mut deepest = matches;
        while let Some((_, sub)) = deepest.subcommand() {
            deepest = sub;
        }
        // A command without the options is asked for none.
        deepest.try_get_one::<PathBuf>("export").ok()??;
        let after = <ExportAfter as clap::FromArgMatches>::from_arg_matches(deepest).ok()?;
        let flag = |id: &str| deepest.try_get_one::<bool>(id).ok().flatten() == Some(&true);
        Some(Self {
            document: deepest.try_get_one::<String>("document").ok()??.clone(),
            proposal: flag("proposal"),
            adopted: flag("adopted"),
            after,
        })
    }
}

/// The commands that take the option `--proposal` or `--adopted`, each
/// followed by it, as `documents diff --proposal`.
pub(crate) fn takers() -> std::collections::HashSet<String> {
    fn walk(command: &clap::Command, words: &str, found: &mut std::collections::HashSet<String>) {
        for argument in command.get_arguments() {
            if let Some(name @ ("proposal" | "adopted")) = argument.get_long() {
                found.insert(format!("{words} --{name}"));
            }
        }
        for sub in command.get_subcommands() {
            let words = format!("{words} {}", sub.get_name());
            walk(sub, words.trim_start(), found);
        }
    }
    let mut found = std::collections::HashSet::new();
    walk(&command(), "", &mut found);
    found
}

/// The command a line names, and the document it names of the two the
/// project may hold under one ID, as the commands suggested after a refusal
/// name them again.
#[derive(Default)]
pub(crate) struct Named {
    /// The words of the command, as `documents rows insert`.
    pub command: String,
    pub document: Option<String>,
    pub proposal: bool,
    pub adopted: bool,
}

impl Named {
    pub(crate) fn of(matches: &clap::ArgMatches) -> Self {
        let mut words = vec![];
        let mut deepest = matches;
        while let Some((name, sub)) = deepest.subcommand() {
            words.push(name);
            deepest = sub;
        }
        let flag = |id: &str| deepest.try_get_one::<bool>(id).ok().flatten() == Some(&true);
        let document = deepest.try_get_one::<String>("document").ok().flatten();
        Self {
            command: words.join(" "),
            document: document.cloned(),
            proposal: flag("proposal"),
            adopted: flag("adopted"),
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Build and validate evidence-backed specification models.
    Spec {
        #[command(subcommand)]
        command: SpecCommand,
    },
    /// Show the version, the response limits and the capabilities.
    ///
    /// The version, the response limits and the capabilities: those that are
    /// on or off and those that list formats or commands. The capabilities
    /// told in a sentence are named under described; give words of their names
    /// to read them, or --full for all.
    Doctor {
        /// Words of capability names, such as html or search: the
        /// capabilities whose name holds one are returned whole.
        names: Vec<String>,
    },
    /// Install the arp4 skills, and the custom agents asked for, into the
    /// project for the hosts named.
    Skills {
        #[command(subcommand)]
        command: SkillCommand,
    },
    /// Bring the project's skills and custom agents in step with this arp4.
    ///
    /// Bring the project in step with this arp4 after it replaced an earlier
    /// one: its skills and custom agents become this build's, those no longer
    /// bundled are removed. A file edited in the project is replaced or
    /// removed like the others, and no copy is kept: the project's Git holds
    /// it. Without --apply, tells what would change and changes nothing. Run
    /// it, not a copy of the folders of a checkout: a copy leaves the files an
    /// earlier build had and this one does not.
    Upgrade {
        /// The folder of the project. Without it, the project the working
        /// folder is in.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Make the changes told.
        #[arg(long)]
        apply: bool,
    },
    /// Import originals, read and search their content, edit it and write
    /// the edits back to the originals.
    Documents {
        /// The project's root folder; otherwise the folder above the current one that
        /// holds .arp/config.yml.
        #[arg(long, global = true)]
        root: Option<PathBuf>,
        /// Include the verification hashes replies leave out (content, original).
        #[arg(long, global = true)]
        include_hashes: bool,
        #[command(subcommand)]
        command: DocumentCommand,
    },
}
#[derive(Subcommand)]
pub(crate) enum SpecCommand {
    /// Interpret original Excel structure without changing workbook contents or formatting.
    Structure {
        /// Repository root used to verify original and image paths.
        #[arg(long, global = true, default_value = ".")]
        root: PathBuf,
        #[command(subcommand)]
        command: arp4_cli::document_structure::StructureCommand,
    },
    /// Resume evidence-backed generation with pluggable model runners.
    Workflow {
        #[command(flatten)]
        paths: workspace::Options,
        #[command(subcommand)]
        command: arp4_cli::workflow::WorkflowCommand,
    },
    /// Prepare small semantic tasks and expand source-bound replies deterministically.
    Semantic {
        /// The project whose configuration sets the form of the reading
        /// material, and whose registry finalize --registry makes; otherwise
        /// the current repository.
        #[arg(long, global = true)]
        root: Option<PathBuf>,
        #[command(subcommand)]
        command: SemanticCommand,
    },
    /// Maintain canonical requirement/specification revisions and derived views.
    Registry {
        /// Repository root; otherwise discover .arp/config.yml.
        #[arg(long, global = true)]
        root: Option<PathBuf>,
        #[command(subcommand)]
        command: RegistryCommand,
    },
    /// Assign persistent sequential IDs using an explicit identity plan.
    AssignIds {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The specification model, a JSON file.
        #[arg(long)]
        model: PathBuf,
        /// The identity plan, a JSON file: for each item of the model whether its ID
        /// is new, retained or replaces others, and why.
        #[arg(long)]
        plan: PathBuf,
        /// Previous assigned model; its .ids.json ledger is required.
        #[arg(long)]
        previous: Option<PathBuf>,
        /// The new file for the model with its IDs; the ledger is written beside it as
        /// <out>.ids.json.
        #[arg(long)]
        out: PathBuf,
    },
    /// Write complete source text in document/sheet/cell order.
    Sources {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// Only this document of the bundle, by its ID.
        #[arg(long)]
        document: Option<String>,
        /// The new file to write.
        #[arg(long)]
        out: PathBuf,
    },
    /// Save the full JSON Schema for extraction output.
    Schema {
        /// The new file to write.
        #[arg(long)]
        out: PathBuf,
    },
    /// Capture the extractions of documents as a fixed input bundle.
    Capture {
        /// The folder of each document, which names its extraction:
        /// .arp/documents/<ID>, or .arp/changes/<ID> for a proposal.
        #[arg(long, required = true, num_args = 1..)]
        extraction: Vec<PathBuf>,
        /// Reviewed documents whose canonical structure corrections should be captured.
        #[arg(long, num_args = 1.., requires = "root")]
        document: Vec<String>,
        /// The project's root folder, whose documents --document names.
        #[arg(long)]
        root: Option<PathBuf>,
        /// The new file to write the bundle to.
        #[arg(long)]
        out: PathBuf,
    },
    /// Write the extraction and independent review instructions.
    Prompt {
        /// The new file to write.
        #[arg(long)]
        out: PathBuf,
    },
    /// Check a specification model against its input: contradictions,
    /// ranges left out and reviews missing.
    Check {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The specification model, a JSON file.
        #[arg(long)]
        model: PathBuf,
        /// Save all diagnostics to a file instead of a page on stdout.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Write the design document of a checked specification model as
    /// Markdown; --draft writes one with what is unresolved.
    Render {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The specification model, a JSON file.
        #[arg(long)]
        model: PathBuf,
        /// The new Markdown file to write; its report is written beside it as
        /// <out>.report.json.
        #[arg(long)]
        out: PathBuf,
        /// Write the document of a model that is not ready too, with what is
        /// unresolved.
        #[arg(long)]
        draft: bool,
    },
}
#[derive(Subcommand)]
pub(crate) enum SemanticCommand {
    /// Plan document-level re-extraction; changed claims always require global review.
    Changes {
        /// The input bundle captured before the change.
        #[arg(long)]
        before: PathBuf,
        /// The input bundle captured after it.
        #[arg(long)]
        after: PathBuf,
        /// The new file to write the plan to.
        #[arg(long)]
        out: PathBuf,
    },
    /// Write the task of extracting one document: its text and the contract of the reply.
    Packet {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The document of the bundle to prepare the task for, by its ID.
        #[arg(long)]
        document: String,
        /// The new file to write the task to.
        #[arg(long)]
        out: PathBuf,
    },
    /// Build the model, catalog and identity plan from the extraction replies.
    Assemble {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The extraction replies, one JSON file for each document of the bundle.
        #[arg(long, required=true, num_args=1..)]
        reply: Vec<PathBuf>,
        /// Who made the extraction, such as the model or the person.
        #[arg(long)]
        actor: String,
        /// The new folder for model.json, catalog.json, identity-plan.json and
        /// check.json.
        #[arg(long)]
        out: PathBuf,
    },
    /// Write the task of reviewing one document, or the whole model.
    ReviewPacket {
        /// Explicit audit sources; common headings/notes belong in --context-source.
        #[arg(long, num_args=1.., requires="document", conflicts_with="sheet")]
        source: Vec<String>,
        /// Source IDs shown for context beside --source, not to be audited.
        #[arg(long, num_args=1.., requires="source")]
        context_source: Vec<String>,
        /// Review all source text on one sheet, retaining document source aliases.
        #[arg(long, requires = "document")]
        sheet: Option<String>,
        /// Emit expanded logical data for inspection/measurement instead of lossless tables.
        #[arg(long)]
        expanded: bool,
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The model assemble wrote, model.json.
        #[arg(long)]
        model: PathBuf,
        /// The catalog assemble wrote, catalog.json.
        #[arg(long)]
        catalog: PathBuf,
        /// Review this document of the bundle, by its ID; without it, the whole model
        /// across documents.
        #[arg(long)]
        document: Option<String>,
        /// The new file to write the task to.
        #[arg(long)]
        out: PathBuf,
    },
    /// Record the review replies in the model.
    ReviewApply {
        /// Explicit source IDs omitted from independent review, with reasons.
        #[arg(long)]
        review_plan: Option<PathBuf>,
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The model assemble wrote, model.json.
        #[arg(long)]
        model: PathBuf,
        /// The catalog assemble wrote, catalog.json.
        #[arg(long)]
        catalog: PathBuf,
        /// The review replies, JSON files: one for each task of review-packet.
        #[arg(long, required=true, num_args=1..)]
        review: Vec<PathBuf>,
        /// Who reviewed, such as the model or the person.
        #[arg(long)]
        reviewer: String,
        /// The new file to write the reviewed model to.
        #[arg(long)]
        out: PathBuf,
    },
    /// Assign initial persistent IDs and remap the classification catalog. Not an update command.
    Finalize {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The reviewed model review-apply wrote.
        #[arg(long)]
        model: PathBuf,
        /// The catalog assemble wrote, catalog.json.
        #[arg(long)]
        catalog: PathBuf,
        /// The plan assemble wrote, identity-plan.json.
        #[arg(long)]
        plan: PathBuf,
        /// The new folder for the finalized bundle.
        #[arg(long)]
        out: PathBuf,
        /// Also save the validated initial canonical registry revision.
        #[arg(long = "registry", requires = "project")]
        registry_out: bool,
        /// Project name for the initial canonical registry.
        #[arg(long, requires = "registry_out")]
        project: Option<String>,
    },
}
#[derive(Subcommand)]
pub(crate) enum RegistryCommand {
    /// Import reviewed extraction with explicit classifications; never auto-approve.
    Init {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The finalized model, model.json of the folder finalize wrote.
        #[arg(long)]
        model: PathBuf,
        /// The finalized catalog, catalog.json of the folder finalize wrote.
        #[arg(long)]
        catalog: PathBuf,
        /// The project's name in the registry.
        #[arg(long)]
        project: String,
    },
    /// Check a finalized bundle without creating a registry.
    Preflight {
        /// The captured input bundle, as spec capture writes it.
        #[arg(long)]
        input: PathBuf,
        /// The finalized model, model.json of the folder finalize wrote.
        #[arg(long)]
        model: PathBuf,
        /// The finalized catalog, catalog.json of the folder finalize wrote.
        #[arg(long)]
        catalog: PathBuf,
        /// The project's name in the registry.
        #[arg(long)]
        project: String,
    },
    /// Apply an explicit change against a fingerprinted base to the current registry.
    Apply {
        /// The change to apply, a JSON or YAML file.
        #[arg(long)]
        change: PathBuf,
        /// Captured input bundles holding the evidence the change cites; repeat for
        /// several.
        #[arg(long)]
        input: Vec<PathBuf>,
    },
    /// Verify integrity, evidence, lifecycle and relationships.
    Check,
    /// Render the current registry into .arp/cache/registry.
    Render,
}
/// What a view is written as.
#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum ViewFormat {
    Html,
    Md,
}
/// The formats a document is transformed to.
#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum TransformFormat {
    Md,
    Docx,
    Xlsx,
    Pptx,
}
impl TransformFormat {
    /// The format as its extension.
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Md => "md",
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
        }
    }
}
#[derive(Clone, ValueEnum)]
pub(crate) enum Format {
    Json,
    Markdown,
}
#[derive(Subcommand)]
pub(crate) enum SkillCommand {
    /// Install the arp4 skills for a host and bring the project's skills in
    /// step with this build.
    ///
    /// Install the skills arp4, arp4-edit and arp4-spec with their references
    /// for the selected host, and bring the skills and custom agents of the hosts the project has already
    /// in step with this build, as upgrade does. Custom agents are installed
    /// only with --custom-agents.
    Install {
        /// The project's root folder.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// The host to add. The hosts the project has already are brought
        /// in step whichever is given; none adds no host, and writes
        /// nothing where the project has none
        #[arg(long, value_enum, default_value = "all")]
        agent: arp4_cli::skills::Agent,
        /// Also install the custom agents a kind of work is delegated to,
        /// for the hosts --agent selects: structure (the worker and the
        /// independent reviewer of structure interpretation) or spec (those
        /// of a spec workflow). Give both as structure,spec. Agents
        /// installed once are kept in step without it; deleting their files
        /// takes them out
        #[arg(long, value_enum, value_delimiter = ',')]
        custom_agents: Vec<arp4_cli::skills::CustomAgents>,
        /// The shell the skills and custom agents give their commands for:
        /// powershell or bash alone, for a host that runs one shell only,
        /// or both. Without it, the shell chosen before is kept, or both
        /// are given; upgrade keeps it too.
        #[arg(long, value_enum)]
        shell: Option<arp4_cli::skills::Shell>,
    },
}
/// The document, sheet and record of a row or column edit.
#[derive(clap::Args)]
pub(crate) struct EditTarget {
    /// Document ID.
    pub(crate) document: String,
    /// Edit the proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has is edited.
    #[arg(long)]
    pub(crate) proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub(crate) adopted: bool,
    /// Worksheet name; for Word the part (document, header-N, ...), for PowerPoint
    /// the page (slide-N, notes-N, or the operation ID of an inserted slide).
    #[arg(long)]
    pub(crate) sheet: String,
    /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted. Give one so
    /// that repeating the command, e.g. after a timeout, is reported unchanged.
    #[arg(long)]
    pub(crate) id: Option<String>,
    /// Why the rows or columns change; recorded with the operation.
    #[arg(long)]
    pub(crate) reason: String,
    /// The content hash from check --include-hashes; the edit is refused when the
    /// document changed since.
    #[arg(long)]
    pub(crate) base: Option<String>,
    /// Validate and report the edit without writing.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// Excel workbooks with a VBA project: accept that the edit leaves the
    /// cell addresses in the VBA code as they are, as Excel does. Give it only
    /// after a person checked the macros against the lines vba_not_updated
    /// lists; it is recorded with the operation.
    #[arg(long)]
    pub(crate) vba_unchanged: bool,
}
/// Where inserted rows or columns go.
#[derive(clap::Args)]
#[group(required = true, multiple = false)]
pub(crate) struct InsertPlace {
    /// Insert after this row or column: a row number (15) or column letters (C)
    /// of the sheet as it is shown now, after the operations recorded; the key
    /// of a row or column (r15 of the original, <operation ID>-<n> of one an
    /// earlier operation inserted); or last (the last one holding a value).
    #[arg(long)]
    pub(crate) after: Option<String>,
    /// Insert before this row or column, given like --after.
    #[arg(long)]
    pub(crate) before: Option<String>,
}
#[derive(Subcommand)]
pub(crate) enum RowCommand {
    /// Insert rows and write their values under the keys <operation ID>-<n>.
    Insert {
        #[command(flatten)]
        target: EditTarget,
        #[command(flatten)]
        place: InsertPlace,
        /// Number of rows; defaults to the number of --values items, or 1.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        count: Option<u32>,
        /// Row of the original whose formatting the new rows take, by its number
        /// as the sheet shows it now; defaults to the row above them, as in Excel
        /// (in Word, PowerPoint and HTML above the first row, to that one). Excel
        /// rows `9:10` are taken in turn by each group of new rows, as a form laid
        /// out over two rows.
        #[arg(long)]
        style_from: Option<String>,
        /// Excel only: leave out the merges within the style rows, as Excel's
        /// Insert does. By default each group of new rows gets them again, as
        /// Excel's Insert Copied Cells does, so a row of a form merged across its
        /// columns keeps its layout.
        #[arg(long)]
        no_merges: bool,
        /// YAML or JSON file, or - for stdin: a list with one object per new row,
        /// keyed by column letter, e.g. [{B: "8", C: 2025/11/21}], or by the
        /// headings of the table, e.g. [{商品: 追加, 数量: 4}] (the nearest row
        /// above holding them all); two keys of one cell are refused. Values
        /// take the type of the column (the --style-from row, or the nearest
        /// value above).
        #[arg(long)]
        values: Option<PathBuf>,
        /// Excel only: the column (A) holding the running numbers of the
        /// table (No, 項番). The new rows take the numbers after the record
        /// above them, and the records below that continued the run are
        /// renumbered after them; the reply's `renumbered` names the cells.
        /// Leave the number out of --values. Removing the operation puts the
        /// numbers back.
        #[arg(long)]
        renumber: Option<String>,
    },
    /// Delete rows of the original together with their content values.
    Delete {
        #[command(flatten)]
        target: EditTarget,
        /// First row to delete: its number as the sheet shows it now (15).
        #[arg(long)]
        from: String,
        /// Number of rows to delete.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        count: u32,
    },
    /// Move Excel rows to another place, as Excel inserts cut rows.
    ///
    /// Excel only: move rows of the original to the place --after or --before
    /// names, as Excel inserts cut rows: recorded as rows inserted there with
    /// the formats, heights and merges of the rows moved (<id>-insert), their
    /// values and formulas copied there, their links, notes,
    /// validations and drawings set there, and the rows deleted (<id>-delete);
    /// the formulas reading the rows, there or elsewhere, are given the text
    /// Excel gives them, and the formats recorded on the rows recorded where
    /// they go. A move Excel would make otherwise is refused: one with names
    /// whose ends move, rules over only the rows or only the place they go to,
    /// or drawings over the rows and others.
    Move {
        #[command(flatten)]
        target: EditTarget,
        #[command(flatten)]
        place: InsertPlace,
        /// First row moved: its number as the sheet shows it now (15).
        #[arg(long)]
        from: String,
        /// Number of rows moved.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        count: u32,
    },
}
#[derive(Subcommand)]
pub(crate) enum ColumnCommand {
    /// Move a contiguous column block. Apply insertion/deletion operations first.
    Move {
        #[command(flatten)]
        target: EditTarget,
        #[command(flatten)]
        place: InsertPlace,
        /// First column moved, by its letters as the sheet shows it now (D).
        #[arg(long)]
        from: String,
        /// Number of columns moved.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        count: u32,
    },
    /// Insert columns and write their values under the keys <operation ID>-<n>.
    Insert {
        #[command(flatten)]
        target: EditTarget,
        #[command(flatten)]
        place: InsertPlace,
        /// Number of columns; defaults to the number of --values items, or 1.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        count: Option<u32>,
        /// YAML or JSON file, or - for stdin: a list with one object per new column,
        /// keyed by row, by its number as the sheet shows it now or its key,
        /// e.g. [{8: 備考, r9: "1"}].
        /// Values are stored as given, but for dates (2026/01/02) and times (09:30)
        /// where the column on the left shows such, which are stored as those.
        #[arg(long)]
        values: Option<PathBuf>,
    },
    /// Delete columns of the original together with their content values.
    Delete {
        #[command(flatten)]
        target: EditTarget,
        /// First column to delete: its letters as the sheet shows it now (C).
        #[arg(long)]
        from: String,
        /// Number of columns to delete.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        count: u32,
    },
}
/// The document and record of a slide edit.
#[derive(clap::Args)]
pub(crate) struct SlideTarget {
    /// Document ID of a PowerPoint presentation.
    pub(crate) document: String,
    /// Edit the proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has is edited.
    #[arg(long)]
    pub(crate) proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub(crate) adopted: bool,
    /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted. An
    /// inserted slide is named by it. Give one so that repeating the command,
    /// e.g. after a timeout, is reported unchanged.
    #[arg(long)]
    pub(crate) id: Option<String>,
    /// Why the slide is added or removed; recorded with the operation.
    #[arg(long)]
    pub(crate) reason: String,
    /// The content hash from check --include-hashes; the edit is refused when the
    /// document changed since.
    #[arg(long)]
    pub(crate) base: Option<String>,
    /// Validate and report the edit without writing.
    #[arg(long)]
    pub(crate) dry_run: bool,
}
/// Where an inserted slide goes.
#[derive(clap::Args)]
#[group(required = true, multiple = false)]
pub(crate) struct SlidePlace {
    /// Insert after this slide: slide-N of the original, or the operation ID of
    /// a slide an earlier operation inserted.
    #[arg(long)]
    pub(crate) after: Option<String>,
    /// Insert before this slide, given like --after.
    #[arg(long)]
    pub(crate) before: Option<String>,
}
/// The document, slide and record of a shape edit.
#[derive(clap::Args)]
pub(crate) struct ShapeTarget {
    /// Document ID of a PowerPoint presentation.
    pub(crate) document: String,
    /// Edit the proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has is edited.
    #[arg(long)]
    pub(crate) proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub(crate) adopted: bool,
    /// Slide: slide-N of the original, or the operation ID of a slide a slide
    /// operation inserted.
    #[arg(long)]
    pub(crate) slide: String,
    /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted. Name
    /// an added shape by it in later shape edits.
    #[arg(long)]
    pub(crate) id: Option<String>,
    /// Why the shape changes; recorded with the operation.
    #[arg(long)]
    pub(crate) reason: String,
    /// The content hash from check --include-hashes; the edit is refused when the
    /// document changed since.
    #[arg(long)]
    pub(crate) base: Option<String>,
    /// Validate and report the edit without writing.
    #[arg(long)]
    pub(crate) dry_run: bool,
}
/// Where a shape goes on the slide, in points from its top left corner.
#[derive(clap::Args)]
pub(crate) struct ShapePlace {
    /// Left edge in points; negative is left of the slide.
    #[arg(long, allow_hyphen_values = true, value_parser = number("update_shape", "properties/left"))]
    pub(crate) left: Option<f64>,
    /// Top edge in points; negative is above the slide.
    #[arg(long, allow_hyphen_values = true, value_parser = number("update_shape", "properties/top"))]
    pub(crate) top: Option<f64>,
    /// Width in points.
    #[arg(long, allow_negative_numbers = true, value_parser = number("update_shape", "properties/width"))]
    pub(crate) width: Option<f64>,
    /// Height in points.
    #[arg(long, allow_negative_numbers = true, value_parser = number("update_shape", "properties/height"))]
    pub(crate) height: Option<f64>,
    /// Rotation in degrees, clockwise.
    #[arg(long, allow_hyphen_values = true, value_parser = number("update_shape", "properties/rotation"))]
    pub(crate) rotation: Option<f64>,
}
/// Where a shape added goes on the slide, in points from its top left corner.
#[derive(clap::Args)]
pub(crate) struct ShapeFrame {
    /// Left edge in points; negative is left of the slide.
    #[arg(long, allow_hyphen_values = true, value_parser = number("add_shape", "properties/left"))]
    pub(crate) left: f64,
    /// Top edge in points; negative is above the slide.
    #[arg(long, allow_hyphen_values = true, value_parser = number("add_shape", "properties/top"))]
    pub(crate) top: f64,
    /// Width in points.
    #[arg(long, allow_negative_numbers = true, value_parser = number("add_shape", "properties/width"))]
    pub(crate) width: f64,
    /// Height in points.
    #[arg(long, allow_negative_numbers = true, value_parser = number("add_shape", "properties/height"))]
    pub(crate) height: f64,
    /// Rotation in degrees, clockwise.
    #[arg(long, allow_hyphen_values = true, value_parser = number("add_shape", "properties/rotation"))]
    pub(crate) rotation: Option<f64>,
}
/// How a shape is drawn.
#[derive(clap::Args)]
pub(crate) struct ShapeLook {
    /// Fill color as RRGGBB, or none.
    #[arg(long, value_parser = color_or_none)]
    pub(crate) fill: Option<String>,
    #[command(flatten)]
    pub(crate) line: ShapeLine,
}
/// How the line of a shape or connector is drawn.
#[derive(clap::Args)]
pub(crate) struct ShapeLine {
    /// Line color as RRGGBB, or none.
    #[arg(long, value_parser = color_or_none)]
    pub(crate) line: Option<String>,
    /// Line weight in points.
    #[arg(long, allow_negative_numbers = true, value_parser = number("update_shape", "properties/line_weight"))]
    pub(crate) line_weight: Option<f64>,
}
/// The change of the format of a range, by one of its settings at least.
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("setting").required(true).multiple(true).args([
    "from", "wrap", "shrink", "horizontal", "vertical", "bold", "italic", "strike", "underline",
    "fill", "number_format", "borders", "row_height", "column_width", "merge", "unmerge",
])))]
pub(crate) struct FormatArgs {
    /// Document ID of an Excel workbook.
    pub(crate) document: String,
    /// Edit the proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has is edited.
    #[arg(long)]
    pub(crate) proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub(crate) adopted: bool,
    /// Worksheet of the original.
    #[arg(long)]
    pub(crate) sheet: String,
    /// The cells, such as B3:F10 or B3.
    #[arg(long, value_parser = cells)]
    pub(crate) range: String,
    /// Cell whose whole format (borders, fill, number format, font,
    /// alignment) the range takes.
    #[arg(long, value_parser = cell)]
    pub(crate) from: Option<String>,
    /// Wrap text in the cells (true) or not (false).
    #[arg(long)]
    pub(crate) wrap: Option<bool>,
    /// Shrink text to fit the cells (true) or not (false).
    #[arg(long)]
    pub(crate) shrink: Option<bool>,
    /// Horizontal alignment.
    #[arg(long, value_parser = ["general", "left", "center", "right", "fill", "justify", "centerContinuous", "distributed"])]
    pub(crate) horizontal: Option<String>,
    /// Vertical alignment.
    #[arg(long, value_parser = ["top", "center", "bottom", "justify", "distributed"])]
    pub(crate) vertical: Option<String>,
    /// Make the text bold (true) or not (false).
    #[arg(long)]
    pub(crate) bold: Option<bool>,
    /// Make the text italic (true) or not (false).
    #[arg(long)]
    pub(crate) italic: Option<bool>,
    /// Strike the text through (true) or not (false).
    #[arg(long)]
    pub(crate) strike: Option<bool>,
    /// Underline the text.
    #[arg(long, value_parser = ["none", "single", "double"])]
    pub(crate) underline: Option<String>,
    /// Fill the cells with a solid color, RRGGBB, or none for no fill.
    #[arg(long, value_parser = color_or_none)]
    pub(crate) fill: Option<String>,
    /// Number format code, such as 0.00, #,##0, yyyy/mm/dd or @ (text), as a
    /// file holds it; one Excel does not read is refused.
    #[arg(long, value_parser = number_format("format_cells", "number_format"))]
    pub(crate) number_format: Option<String>,
    /// Lines to draw, as edges:style[:RRGGBB], applied in the order given:
    /// edges all, outline, inside, horizontal, vertical, top, bottom, left or
    /// right of the range; style thin, medium, thick, dashed, dotted, double,
    /// hair, ... or none to take the lines away. A range taking part of a
    /// merge is drawn around the whole of it (range_widened). Repeat for
    /// more.
    #[arg(long = "border", value_parser = border)]
    pub(crate) borders: Vec<serde_json::Value>,
    /// Height of the range's rows in points, at most 409, or auto for the
    /// height Excel fits to their text on opening.
    #[arg(long, allow_negative_numbers = true, value_parser = row_height)]
    pub(crate) row_height: Option<serde_json::Value>,
    /// Width of the range's columns in characters, as Excel gives it, at most
    /// 255.
    #[arg(long, allow_negative_numbers = true, value_parser = number("format_cells", "column_width"))]
    pub(crate) column_width: Option<f64>,
    /// Merge the range; its cells other than the top left must be empty.
    #[arg(long, conflicts_with = "unmerge")]
    pub(crate) merge: bool,
    /// Take apart the merged ranges inside the range.
    #[arg(long)]
    pub(crate) unmerge: bool,
    /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
    #[arg(long)]
    pub(crate) id: Option<String>,
    /// Why the format changes; recorded with the operation.
    #[arg(long)]
    pub(crate) reason: String,
    /// The content hash from check --include-hashes; the edit is refused when the
    /// document changed since.
    #[arg(long)]
    pub(crate) base: Option<String>,
    /// Validate and report the edit without writing.
    #[arg(long)]
    pub(crate) dry_run: bool,
}
/// The document, cells and record of a cell insertion or deletion.
#[derive(clap::Args)]
pub(crate) struct CellArgs {
    /// Document ID of an Excel workbook.
    pub(crate) document: String,
    /// Edit the proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has is edited.
    #[arg(long)]
    pub(crate) proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub(crate) adopted: bool,
    /// Worksheet of the original.
    #[arg(long)]
    pub(crate) sheet: String,
    /// The cells, such as B5:D5, as the row and column operations recorded
    /// before leave them, as export writes them.
    #[arg(long, value_parser = cells)]
    pub(crate) range: String,
    /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
    #[arg(long)]
    pub(crate) id: Option<String>,
    /// Why the cells are inserted or deleted; recorded with the operation.
    #[arg(long)]
    pub(crate) reason: String,
    /// The content hash from check --include-hashes; the edit is refused when the
    /// document changed since.
    #[arg(long)]
    pub(crate) base: Option<String>,
    /// Validate and report the edit without writing.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// Workbooks with a VBA project: accept that the edit leaves the cell
    /// addresses in the VBA code as they are, as Excel does. Give it only
    /// after a person checked the macros against the lines vba_not_updated
    /// lists; it is recorded with the operation.
    #[arg(long)]
    pub(crate) vba_unchanged: bool,
}
#[derive(Subcommand)]
pub(crate) enum CellCommand {
    /// Insert empty cells over a range, shifting the cells there down or
    /// right.
    ///
    /// Insert empty cells over the range, shifting the cells there and below
    /// it down (--shift down) or right of it right (--shift right) within the
    /// range's columns or rows. The new cells take the format of the cell
    /// above or left of them, as in Excel, and take values with documents
    /// values set or in the content.
    Insert {
        #[command(flatten)]
        cells: CellArgs,
        /// Where the cells there go.
        #[arg(long, value_parser = ["down", "right"])]
        shift: String,
    },
    /// Delete the cells of the range with their values, shifting the cells
    /// below it up (--shift up) or right of it left (--shift left) within the
    /// range's columns or rows.
    Delete {
        #[command(flatten)]
        cells: CellArgs,
        /// Where the cells filling the place come from: up moves those below up, left
        /// those on the right to the left.
        #[arg(long, value_parser = ["up", "left"])]
        shift: String,
    },
    /// Copy the cells of a range to another place of the same sheet.
    ///
    /// Copy the cells of the range to the place at --to of the same sheet, as
    /// Excel pastes them: the values and formulas, their relative references
    /// moved by the distance, as value edits, and the formats and merges as a
    /// copy_cells operation, written together. The cells pasted over holding a
    /// value a formula would replace, a formula, or a number a text would
    /// replace (or the reverse) are refused, as are cells hidden by a merge.
    Copy {
        #[command(flatten)]
        cells: ObjectArgs,
        /// The top left cell to paste to, as the operations recorded before
        /// leave it, or a range of the size of the copied cells, as Excel
        /// pastes to a selection of that size.
        #[arg(long, value_parser = cells)]
        to: String,
        /// Copy the formats, merges and conditional formats only: the links,
        /// notes and validations of the place pasted to stay.
        #[arg(long, conflicts_with = "values_only")]
        formats_only: bool,
        /// Copy the values and formulas only.
        #[arg(long)]
        values_only: bool,
    },
}
/// The document, cells and record of a change of what Excel cells carry.
#[derive(clap::Args)]
pub(crate) struct ObjectArgs {
    /// Document ID of an Excel workbook.
    pub(crate) document: String,
    /// Edit the proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has is edited.
    #[arg(long)]
    pub(crate) proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub(crate) adopted: bool,
    /// Worksheet of the original.
    #[arg(long)]
    pub(crate) sheet: String,
    /// The cells, such as B3:F10 or B3, as the row and column operations
    /// recorded before leave them, as export writes them.
    #[arg(long, visible_alias = "cell", value_parser = cells)]
    pub(crate) range: String,
    /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
    #[arg(long)]
    pub(crate) id: Option<String>,
    /// Why the cells change; recorded with the operation.
    #[arg(long)]
    pub(crate) reason: String,
    /// The content hash from check --include-hashes; the edit is refused when the
    /// document changed since.
    #[arg(long)]
    pub(crate) base: Option<String>,
    /// Validate and report the edit without writing.
    #[arg(long)]
    pub(crate) dry_run: bool,
}
#[derive(Subcommand)]
pub(crate) enum LinkCommand {
    /// Link the cells of a range to a place in the workbook or to a URL.
    ///
    /// Link the cells of the range to a place in the workbook (--location,
    /// Sheet!A1 or a defined name) or to a URL (--url), replacing the links
    /// there. The cells' values stay: give them a text with documents values.
    Set {
        #[command(flatten)]
        cells: ObjectArgs,
        /// The place in the workbook: Sheet!A1 or a defined name.
        #[arg(long, required_unless_present = "url", conflicts_with = "url", value_parser = text("set_link", "location"))]
        location: Option<String>,
        /// Refused unless a link of the sheet goes there already or the user
        /// set external_references: allow in .arp/config.yml.
        #[arg(long, value_parser = text("set_link", "url"))]
        url: Option<String>,
        /// Text Excel shows over the link, at most 255 characters.
        #[arg(long, value_parser = text("set_link", "tooltip"))]
        tooltip: Option<String>,
    },
    /// Take the links off the cells of the range.
    Clear {
        #[command(flatten)]
        cells: ObjectArgs,
    },
}
#[derive(Subcommand)]
pub(crate) enum NoteCommand {
    /// Give the top left cell of the range a note with this text, or change
    /// the text of its note. Threaded comments are edited in Excel.
    Set {
        #[command(flatten)]
        cells: ObjectArgs,
        /// The text of the note.
        #[arg(long, value_parser = text("set_note", "text"))]
        text: String,
        /// The note's author; ARP when omitted.
        #[arg(long, value_parser = text("set_note", "author"))]
        author: Option<String>,
    },
    /// Delete the notes of the cells of the range.
    Clear {
        #[command(flatten)]
        cells: ObjectArgs,
    },
}
/// A data validation given on the command line.
#[derive(clap::Args)]
pub(crate) struct ValidationArgs {
    #[command(flatten)]
    pub(crate) cells: ObjectArgs,
    /// The items of a drop-down list, comma-separated.
    #[arg(long, conflicts_with_all = ["source", "kind", "formula"])]
    pub(crate) list: Option<String>,
    /// The cells listing the items of a drop-down list, such as
    /// =$J$1:$J$5 or =Codes!$A$2:$A$9.
    #[arg(long, conflicts_with_all = ["kind", "formula"])]
    pub(crate) source: Option<String>,
    /// The values allowed.
    #[arg(long = "type", value_parser = ["whole", "decimal", "date", "time", "text-length"], requires = "value1", conflicts_with = "formula")]
    pub(crate) kind: Option<String>,
    /// How the values of --type are compared; between when omitted.
    #[arg(long, value_parser = ["between", "not-between", "equal", "not-equal", "greater", "less", "greater-or-equal", "less-or-equal"], requires = "kind", conflicts_with_all = ["list", "source", "formula"])]
    pub(crate) operator: Option<String>,
    /// What the values are compared with: a number, a date (2026/01/02) or a
    /// time (09:30) as --type takes, or a formula with a leading =, such as
    /// =$D$7.
    #[arg(long, requires = "kind", conflicts_with_all = ["list", "source", "formula"])]
    pub(crate) value1: Option<String>,
    /// The second value for between and not-between, written as --value1.
    #[arg(long, requires = "kind", conflicts_with_all = ["list", "source", "formula"])]
    pub(crate) value2: Option<String>,
    /// A formula true for the values allowed.
    #[arg(long)]
    pub(crate) formula: Option<String>,
    /// Whether a blank cell passes (default true).
    #[arg(long)]
    pub(crate) allow_blank: Option<bool>,
    /// How a value not allowed is met.
    #[arg(long, value_parser = ["stop", "warning", "information"])]
    pub(crate) error_style: Option<String>,
    /// Title of the message of --prompt, at most 32 characters.
    #[arg(long, value_parser = text("set_validation", "rule/prompt_title"))]
    pub(crate) prompt_title: Option<String>,
    /// Message Excel shows when the cell is selected, at most 255
    /// characters.
    #[arg(long, value_parser = text("set_validation", "rule/prompt"))]
    pub(crate) prompt: Option<String>,
    /// Title of the message of --error, at most 32 characters.
    #[arg(long, value_parser = text("set_validation", "rule/error_title"))]
    pub(crate) error_title: Option<String>,
    /// Message Excel shows for a value not allowed, at most 255 characters.
    #[arg(long, value_parser = text("set_validation", "rule/error"))]
    pub(crate) error: Option<String>,
}
#[derive(Subcommand)]
pub(crate) enum ValidationCommand {
    /// Give the cells of a range a data validation.
    ///
    /// Give the cells of the range a data validation, taking the range out of
    /// the validations there: a list (--list a,b,c or --source of the cells
    /// listing the items), or values of a --type compared by --operator with
    /// --value1 (and --value2), or a --formula.
    Set(Box<ValidationArgs>),
    /// Take the cells of the range out of their data validations.
    Clear {
        #[command(flatten)]
        cells: ObjectArgs,
    },
}
#[derive(Subcommand)]
pub(crate) enum ConditionalFormatCommand {
    /// Add a conditional format to the cells of a range.
    ///
    /// Add a conditional format to the cells of the range, ahead of the
    /// others: a --formula true for the cells formatted (relative to the top
    /// left cell, such as =$C5>100), or values compared by --cell-is with
    /// --value1 (and --value2); the format given by --fill, --font-color,
    /// --bold, --italic, --strike and --number-format.
    Add {
        #[command(flatten)]
        cells: ObjectArgs,
        /// Formula true for the cells formatted, relative to the top left cell, such as
        /// =$C5>100.
        #[arg(long, required_unless_present = "cell_is", conflicts_with = "cell_is")]
        formula: Option<String>,
        /// How the values of the cells compare with --value1.
        #[arg(long, value_parser = ["between", "not-between", "equal", "not-equal", "greater", "less", "greater-or-equal", "less-or-equal"], requires = "value1")]
        cell_is: Option<String>,
        /// What the cells are compared with: a number, a date (2026/01/02), a
        /// time (09:30), a text, or a formula with a leading =, such as =$D$7.
        #[arg(long, requires = "cell_is", conflicts_with = "formula")]
        value1: Option<String>,
        /// The second value for between and not-between, written as --value1.
        #[arg(long, requires = "cell_is", conflicts_with = "formula")]
        value2: Option<String>,
        /// Fill color, RRGGBB.
        #[arg(long, value_parser = only_color)]
        fill: Option<String>,
        /// Font color, RRGGBB.
        #[arg(long, value_parser = only_color)]
        font_color: Option<String>,
        /// Make the text bold.
        #[arg(long)]
        bold: bool,
        /// Make the text italic.
        #[arg(long)]
        italic: bool,
        /// Strike the text through.
        #[arg(long)]
        strike: bool,
        /// Number format code, such as 0.00 or yyyy/mm/dd.
        #[arg(long, value_parser = number_format("add_conditional_format", "rule/format/number_format"))]
        number_format: Option<String>,
        /// Evaluate no later rule for the cells this one formats.
        #[arg(long)]
        stop: bool,
    },
    /// Take the cells of the range out of their conditional formats.
    Clear {
        #[command(flatten)]
        cells: ObjectArgs,
    },
}
#[derive(Subcommand)]
pub(crate) enum TableCommand {
    /// Lay a new table on an Excel sheet from a YAML or JSON file.
    ///
    /// Lay a table on an Excel sheet from a top left cell: a row of headings
    /// and rows of values from a YAML or JSON file ({columns: [..], rows:
    /// [[..], ..]}), with thin lines around its cells and bold headings, or
    /// with the formats of another table (--like). Free cells take it where
    /// they are, past those the sheet uses too. A place holding values,
    /// merges, Excel tables or drawings is refused (range_occupied, with what
    /// it holds and free_at) unless --make-room inserts rows for it there. The
    /// rows, values and formats are recorded as the operations and value edits
    /// of the other commands, together or not at all.
    Add {
        /// Document ID of an Excel workbook.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// Worksheet of the original.
        #[arg(long)]
        sheet: String,
        /// Top left cell of the table, as the operations recorded before
        /// leave it, such as B12.
        #[arg(long, value_parser = cell)]
        at: String,
        /// YAML or JSON file with columns (the headings) and rows (a list of
        /// lists, a value for each heading; null for an empty cell); - reads
        /// standard input.
        #[arg(long)]
        values: String,
        /// The first two rows of a table of the sheet, such as B3:E4: its
        /// heading row gives the format of the headings and its next row that
        /// of every row of values. A narrower new table takes its columns from
        /// the left; a wider one takes the last column's for the rest. Where
        /// the headings are merged over several columns, so are the new ones.
        #[arg(long, value_parser = cells)]
        like: Option<String>,
        /// Insert rows for the table at its top row when its place holds
        /// something; what is at and below that row moves down. A merge, an
        /// Excel table or a drawing beginning above that row would stay in the
        /// way, and is refused, as is a place right under an Excel table, which
        /// takes the rows in.
        #[arg(long)]
        make_room: bool,
        /// Start of the IDs of the operations recorded
        /// (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
        #[arg(long)]
        id: Option<String>,
        /// Why the table is added; recorded with the operations.
        #[arg(long)]
        reason: String,
        /// The content hash from check --include-hashes; the edit is refused when the
        /// document changed since.
        #[arg(long)]
        base: Option<String>,
        /// Validate and report the edit without writing.
        #[arg(long)]
        dry_run: bool,
        /// Accept that the VBA code of the workbook keeps the cell addresses it
        /// holds where --make-room inserts rows; check the macros after.
        #[arg(long)]
        vba_unchanged: bool,
    },
    /// Add records under the last record of a table, named by its headings.
    ///
    /// Add records under the last record of a table of an Excel sheet, their
    /// values named by the table's headings: --header is the row of the
    /// headings as the operations recorded before leave it, and the records
    /// follow it down to the first row holding nothing in its columns, or to
    /// the end of the Excel table they are in, its totals row aside. The
    /// rows are inserted there with the format (and merges) of the last
    /// record, values take the types of the column, and a formula the last
    /// record holds goes down into the columns no value is given for
    /// (formulas_carried). An Excel table takes the rows in. Under headings
    /// alone the first records take the lines of the headings, not their
    /// look. A row totaling the records above it is refused (total_row), and
    /// a heading the table has not with those it has (unknown_heading).
    Append {
        /// Document ID of an Excel workbook.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// Worksheet of the original.
        #[arg(long)]
        sheet: String,
        /// The row of the table's headings, such as B7:E7.
        #[arg(long, value_parser = cells)]
        header: String,
        /// YAML or JSON file with the records: a list of mappings of
        /// headings to values ([{品名: ぶどう, 数量: 1}, ..]), or {records:
        /// [..]}; - reads standard input.
        #[arg(long)]
        values: String,
        /// Start of the IDs of the operations recorded; generated when
        /// omitted.
        #[arg(long)]
        id: Option<String>,
        /// Why the records are added; recorded with the operations.
        #[arg(long)]
        reason: String,
        /// The content hash from check --include-hashes; the edit is refused when the
        /// document changed since.
        #[arg(long)]
        base: Option<String>,
        /// Validate and report the edit without writing.
        #[arg(long)]
        dry_run: bool,
        /// Accept that the VBA code of the workbook keeps the cell addresses it
        /// holds, though the rows inserted move the cells; check the macros
        /// after.
        #[arg(long)]
        vba_unchanged: bool,
    },
    /// Make a range of an Excel sheet an Excel table.
    ///
    /// Make a range of an Excel sheet an Excel table: its first row gives the
    /// headings (texts that differ) and the rows under it the values, with a
    /// filter and a table style. The cells keep their values and formats;
    /// merged cells and cells of another table are refused. A filter the sheet
    /// has over those cells becomes the table's. The range is named as the
    /// operations recorded before leave it, and grows with rows inserted
    /// inside it after, and with those written right under it.
    Convert {
        #[command(flatten)]
        cells: ObjectArgs,
        /// Name of the table, such as Items, which no table and no defined
        /// name of the workbook has; the first free Table<n> when omitted.
        #[arg(long, value_parser = text("make_table", "name"))]
        name: Option<String>,
        /// One of Excel's table styles, TableStyleLight1 to 21,
        /// TableStyleMedium1 to 28 (TableStyleMedium2 when omitted) or
        /// TableStyleDark1 to 11, or none.
        #[arg(long, value_parser = text("make_table", "style"))]
        style: Option<String>,
    },
}
#[derive(Subcommand)]
pub(crate) enum DrawingCommand {
    /// Move or resize a drawing of an Excel sheet, or change how it moves with
    /// cells.
    ///
    /// Move or resize a shape, picture, group or chart of an Excel sheet by
    /// the cells of its corners (--from, --to) or by a size in points from its
    /// top left corner (--width, --height), or change how later row and column
    /// changes move it (--placement: twoCell moves and sizes it with the
    /// cells, oneCell moves it keeping its size, absolute keeps it in place).
    /// The cells are named as the operations recorded before leave them.
    /// Objects inside a group move with the group; connectors joined to what
    /// moves keep their places and are named in joined_connectors. A form
    /// control is refused: move it in Excel.
    #[command(group(clap::ArgGroup::new("change").required(true).multiple(true).args(["from", "width", "placement"])))]
    Place {
        /// Document ID of an Excel workbook.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// Worksheet of the original.
        #[arg(long)]
        sheet: String,
        /// The object's ID in the extraction's drawings, such as
        /// xl/drawings/drawing1.xml#4.
        #[arg(long)]
        drawing: String,
        /// Cell at the object's new top left corner, with --to or with
        /// --width and --height.
        #[arg(long, value_parser = cell)]
        from: Option<String>,
        /// Cell at the object's new bottom right corner.
        #[arg(long, requires = "from", conflicts_with_all = ["width", "height"], value_parser = cell)]
        to: Option<String>,
        /// Width of the object in points, at most 20000, with --height: it
        /// keeps this size from its top left corner (--from, or where it is)
        /// and moves with that cell, whatever the columns and rows under it
        /// are.
        #[arg(long, requires = "height", allow_negative_numbers = true, value_parser = number("place_drawing", "size/width"))]
        width: Option<f64>,
        /// Height of the object in points, at most 20000, with --width.
        #[arg(long, requires = "width", allow_negative_numbers = true, value_parser = number("place_drawing", "size/height"))]
        height: Option<f64>,
        /// How later row and column changes move the object.
        #[arg(long, value_parser = ["twoCell", "oneCell", "absolute"], conflicts_with_all = ["width", "height"])]
        placement: Option<String>,
        /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
        #[arg(long)]
        id: Option<String>,
        /// Why the object moves; recorded with the operation.
        #[arg(long)]
        reason: String,
        /// The content hash from check --include-hashes; the edit is refused when the
        /// document changed since.
        #[arg(long)]
        base: Option<String>,
        /// Validate and report the edit without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Add a text box or a shape with text to an Excel sheet.
    ///
    /// Add a text box or a shape with text to an Excel sheet, its corners at
    /// the top left of two cells named as the operations recorded before leave
    /// them. Like a picture added, it moves with its top left cell and keeps
    /// its size. A text box has no fill and no outline unless given; a shape
    /// has a black outline. The text is black unless --font-color is given.
    /// The drawings of the original it lies over are named in overlaps. Once
    /// the export is applied its text is edited like that of any shape; until
    /// then take the operation back and add it again.
    Add {
        /// Document ID of an Excel workbook.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// Worksheet of the original.
        #[arg(long)]
        sheet: String,
        /// Cell at the top left corner, such as B2.
        #[arg(long, value_parser = cell)]
        from: String,
        /// Cell at the bottom right corner, right of and below --from.
        #[arg(long, value_parser = cell)]
        to: String,
        /// What is drawn.
        #[arg(long, default_value = "textBox", value_parser = ["textBox", "rect", "roundRect", "ellipse"])]
        geometry: String,
        /// The text; each line is a paragraph.
        #[arg(long)]
        text: Option<String>,
        /// Name of the shape; generated when omitted.
        #[arg(long, value_parser = text("add_drawing", "name"))]
        name: Option<String>,
        /// Fill colour RRGGBB, or none.
        #[arg(long, value_parser = color_or_none)]
        fill: Option<String>,
        /// Outline colour RRGGBB, or none.
        #[arg(long, value_parser = color_or_none)]
        line: Option<String>,
        /// Font name of the text.
        #[arg(long, value_parser = text("add_drawing", "font/name"))]
        font_name: Option<String>,
        /// Font size of the text in points, 1 to 409.
        #[arg(long, allow_negative_numbers = true, value_parser = number("add_drawing", "font/size"))]
        font_size: Option<f64>,
        /// Colour of the text, RRGGBB.
        #[arg(long, value_parser = only_color)]
        font_color: Option<String>,
        /// Make the text bold.
        #[arg(long)]
        bold: bool,
        /// Make the text italic.
        #[arg(long)]
        italic: bool,
        /// Underline the text.
        #[arg(long)]
        underline: bool,
        /// Strike the text through.
        #[arg(long)]
        strike: bool,
        /// Where the text lies across the shape.
        #[arg(long, value_parser = ["left", "center", "right"])]
        horizontal: Option<String>,
        /// Where the text lies down the shape.
        #[arg(long, value_parser = ["top", "middle", "bottom"])]
        vertical: Option<String>,
        /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
        #[arg(long)]
        id: Option<String>,
        /// Why the shape is added; recorded with the operation.
        #[arg(long)]
        reason: String,
        /// The content hash from check --include-hashes; the edit is refused when the
        /// document changed since.
        #[arg(long)]
        base: Option<String>,
        /// Validate and report the edit without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Take a picture, shape, connector or group of the original away from an
    /// Excel sheet.
    ///
    /// It leaves the content with its text (deleted_text in the report) and
    /// what was read of it; documents operations remove brings it back. A
    /// group goes with what it holds. Connectors joined to it are deleted
    /// first (joined_connectors in the refusal); charts and form controls are
    /// deleted in Excel.
    Delete {
        /// Document ID of an Excel workbook.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// Worksheet of the original.
        #[arg(long)]
        sheet: String,
        /// The object's ID in the extraction's drawings, such as
        /// xl/drawings/drawing1.xml#4.
        #[arg(long)]
        drawing: String,
        /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
        #[arg(long)]
        id: Option<String>,
        /// Why the object is deleted; recorded with the operation.
        #[arg(long)]
        reason: String,
        /// The content hash from check --include-hashes; the edit is refused when the
        /// document changed since.
        #[arg(long)]
        base: Option<String>,
        /// Validate and report the edit without writing.
        #[arg(long)]
        dry_run: bool,
    },
}
#[derive(Subcommand)]
pub(crate) enum ImageCommand {
    /// Add a PNG picture from the document's assets folder, its corners at the
    /// top left of two cells.
    ///
    /// Like a picture Excel inserts, it moves with its top left cell and keeps
    /// its size.
    Add {
        /// Document ID of an Excel workbook.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// Worksheet of the original.
        #[arg(long)]
        sheet: String,
        /// Cell at the picture's top left corner, such as B2.
        #[arg(long, value_parser = cell)]
        from: String,
        /// Cell at the picture's bottom right corner, right of and below --from.
        #[arg(long, value_parser = cell)]
        to: String,
        /// The picture: assets/<file>.png in the document folder.
        #[arg(long, value_parser = text("add_image", "asset"))]
        asset: String,
        /// Name of the picture.
        #[arg(long, value_parser = text("add_image", "name"))]
        name: Option<String>,
        /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
        #[arg(long)]
        id: Option<String>,
        /// Why the picture is added; recorded with the operation.
        #[arg(long)]
        reason: String,
        /// The content hash from check --include-hashes; the edit is refused when the
        /// document changed since.
        #[arg(long)]
        base: Option<String>,
        /// Validate and report the edit without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show another PNG picture in a picture of the original, keeping its
    /// place, size, crop and rotation.
    ///
    /// The report tells the image replaced and, with stretched, that the new
    /// image has other proportions than it: resize the picture with documents
    /// drawings place. What was read of the old image leaves the content.
    Replace {
        /// Document ID of an Excel workbook.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// Worksheet of the original.
        #[arg(long)]
        sheet: String,
        /// The picture's ID in the extraction's drawings, such as
        /// xl/drawings/drawing1.xml#4.
        #[arg(long)]
        drawing: String,
        /// The new picture: assets/<file>.png in the document folder.
        #[arg(long, value_parser = text("add_image", "asset"))]
        asset: String,
        /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
        #[arg(long)]
        id: Option<String>,
        /// Why the picture changes; recorded with the operation.
        #[arg(long)]
        reason: String,
        /// The content hash from check --include-hashes; the edit is refused when the
        /// document changed since.
        #[arg(long)]
        base: Option<String>,
        /// Validate and report the edit without writing.
        #[arg(long)]
        dry_run: bool,
    },
}
#[derive(Subcommand)]
pub(crate) enum ShapeCommand {
    /// Change the place, size, rotation, fill, line or name of a shape, picture,
    /// connector, group or table. Unset properties stay as they are.
    ///
    /// Connectors joined to a shape follow it; the columns and rows of a table
    /// take its new size.
    #[command(group(clap::ArgGroup::new("change").required(true).multiple(true).args([
        "left", "top", "width", "height", "rotation", "fill", "line", "line_weight", "name",
    ])))]
    Update {
        #[command(flatten)]
        target: ShapeTarget,
        /// Shape to change: its drawing ID, or the operation ID of a shape an
        /// earlier operation added.
        #[arg(long)]
        shape: String,
        #[command(flatten)]
        place: ShapePlace,
        #[command(flatten)]
        look: ShapeLook,
        /// New name of the shape.
        #[arg(long, value_parser = text("update_shape", "properties/name"))]
        name: Option<String>,
    },
    /// Add a rectangle, rounded rectangle, ellipse, text box or line, with
    /// PowerPoint's default shape style unless --fill and --line are given.
    Add {
        #[command(flatten)]
        target: ShapeTarget,
        /// What to add.
        #[arg(long = "type", value_parser = ["rectangle", "rounded_rectangle", "ellipse", "textbox", "line"])]
        shape_type: String,
        /// Name of the shape.
        #[arg(long, value_parser = text("add_shape", "name"))]
        name: String,
        #[command(flatten)]
        place: ShapeFrame,
        #[command(flatten)]
        look: ShapeLook,
        /// Text of the shape; a line break starts a paragraph. After apply it is
        /// edited in the slide's content page like other text.
        #[arg(long)]
        text: Option<String>,
    },
    /// Delete a shape, picture, connector or group without text. A shape
    /// showing the slide's text or joined by a connector is refused.
    Delete {
        #[command(flatten)]
        target: ShapeTarget,
        /// Shape to delete: its drawing ID, or the operation ID of a shape an earlier
        /// operation added.
        #[arg(long)]
        shape: String,
    },
    /// Add a PNG picture from the document's assets folder.
    AddPicture {
        #[command(flatten)]
        target: ShapeTarget,
        /// The picture: assets/<file>.png in the document folder.
        #[arg(long, value_parser = text("add_picture", "asset"))]
        asset: String,
        /// Name of the picture.
        #[arg(long, value_parser = text("add_shape", "name"))]
        name: String,
        /// Alternative text of the picture.
        #[arg(long)]
        description: Option<String>,
        #[command(flatten)]
        place: ShapeFrame,
    },
    /// Show another PNG picture in a picture, keeping its place and size.
    ReplacePicture {
        #[command(flatten)]
        target: ShapeTarget,
        /// Picture to change: its drawing ID, or the operation ID of a picture an
        /// earlier operation added.
        #[arg(long)]
        shape: String,
        /// The new picture: assets/<file>.png in the document folder.
        #[arg(long, value_parser = text("add_picture", "asset"))]
        asset: String,
    },
    /// Add a connector joining two shapes at connection sites: a rectangle's
    /// are 0 top, 1 left, 2 bottom and 3 right; an ellipse's 0 top to 7,
    /// counterclockwise every 45 degrees.
    AddConnector {
        #[command(flatten)]
        target: ShapeTarget,
        /// How the connector runs.
        #[arg(long = "type", value_parser = ["straight", "elbow", "curve"])]
        connector_type: String,
        /// Name of the connector.
        #[arg(long, value_parser = text("add_shape", "name"))]
        name: String,
        /// Shape the connector starts at.
        #[arg(long)]
        from: String,
        /// Connection site of --from, from 0 as above.
        #[arg(long)]
        from_site: u32,
        /// Shape the connector ends at.
        #[arg(long)]
        to: String,
        /// Connection site of --to, from 0 as above.
        #[arg(long)]
        to_site: u32,
        #[command(flatten)]
        line: ShapeLine,
    },
}
#[derive(Subcommand)]
pub(crate) enum SheetCommand {
    /// Add an empty worksheet, as Excel's Insert Sheet does, with the default
    /// row height of the first sheet.
    Add {
        #[command(flatten)]
        target: SheetTarget,
        #[command(flatten)]
        place: SheetPlace,
    },
    /// Copy a worksheet of the original, as Excel does.
    ///
    /// Copy a worksheet of the original, as Excel's Move or Copy with Create a
    /// copy does: cells, formats, rows and columns, merges, rules, links,
    /// notes, drawings, charts, tables and print settings. Formulas, rules,
    /// chart series and names naming the sheet copied name the copy, names of
    /// the workbook referring to the sheet are given to the copy, and tables
    /// take new names as Excel gives them. The copy's content page takes the
    /// sheet's current values, and the formats, placements, pictures and what
    /// cells carry recorded on the sheet are recorded on the copy too
    /// (copied_operations). Refused for sheets with pivot tables, threaded
    /// comments, controls, embedded objects or SmartArt, and for sheets with
    /// row, column or cell operations recorded: copy the sheet first.
    Copy {
        #[command(flatten)]
        target: SheetTarget,
        /// Worksheet of the original to copy.
        #[arg(long)]
        sheet: String,
        #[command(flatten)]
        place: SheetPlace,
    },
    /// Delete a worksheet of the original, as Excel does.
    ///
    /// Delete a worksheet of the original, as Excel deletes a sheet: formulas,
    /// rules, chart series and names naming it read #REF!, its own names go,
    /// links are left as they are; a 3-D reference ending at it ends at the
    /// sheet beside it. Its content page goes with the operations and value
    /// edits recorded on it (dropped_operations, and dropped_edits counts the
    /// edits). Taken back, the deletion gives the original's cells back as
    /// they were edited, but not the operations, nor what was given to the
    /// cells they inserted and the formulas written after one. Export
    /// deletes it after every other edit. Refused for the last visible sheet and a sheet
    /// a pivot table reads from.
    Delete {
        #[command(flatten)]
        target: SheetChangeTarget,
    },
    /// Rename a worksheet of the original, as Excel does.
    ///
    /// Rename a worksheet of the original, as Excel renames a sheet: formulas,
    /// rules, chart series and names naming it name it so, links are left as
    /// they are. Export renames it after every other edit, so the other
    /// commands keep naming it by its name in the original.
    Rename {
        #[command(flatten)]
        target: SheetChangeTarget,
        /// The new name: at most 31 characters, none of : \ / ? * [ ],
        /// unlike every other sheet's whatever the case.
        #[arg(long)]
        name: String,
    },
}
/// The workbook, sheet and record of a sheet deleted or renamed.
#[derive(clap::Args)]
pub(crate) struct SheetChangeTarget {
    /// Document ID of an Excel workbook.
    pub(crate) document: String,
    /// Edit the proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has is edited.
    #[arg(long)]
    pub(crate) proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub(crate) adopted: bool,
    /// Worksheet of the original, by its name in the original.
    #[arg(long)]
    pub(crate) sheet: String,
    /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted.
    #[arg(long)]
    pub(crate) id: Option<String>,
    /// Why the sheet is deleted or renamed; recorded with the operation.
    #[arg(long)]
    pub(crate) reason: String,
    /// The content hash from check --include-hashes; the edit is refused when the
    /// document changed since.
    #[arg(long)]
    pub(crate) base: Option<String>,
    /// Validate and report the edit without writing.
    #[arg(long)]
    pub(crate) dry_run: bool,
}
/// The workbook, name and record of a sheet added.
#[derive(clap::Args)]
pub(crate) struct SheetTarget {
    /// Document ID of an Excel workbook.
    pub(crate) document: String,
    /// Edit the proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has is edited.
    #[arg(long)]
    pub(crate) proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub(crate) adopted: bool,
    /// Name of the new sheet: at most 31 characters, none of : \ / ? * [ ],
    /// unlike the workbook's other sheets.
    #[arg(long)]
    pub(crate) name: String,
    /// Operation ID (^[a-zA-Z0-9][a-zA-Z0-9_-]*$); generated when omitted. Give
    /// one so that repeating the command, e.g. after a timeout, is reported
    /// unchanged.
    #[arg(long)]
    pub(crate) id: Option<String>,
    /// Why the sheet is added; recorded with the operation.
    #[arg(long)]
    pub(crate) reason: String,
    /// The content hash from check --include-hashes; the edit is refused when the
    /// document changed since.
    #[arg(long)]
    pub(crate) base: Option<String>,
    /// Validate and report the edit without writing.
    #[arg(long)]
    pub(crate) dry_run: bool,
}
/// Where a new sheet goes; last when neither is given.
#[derive(clap::Args)]
#[group(required = false, multiple = false)]
pub(crate) struct SheetPlace {
    /// Put it after this sheet.
    #[arg(long)]
    pub(crate) after: Option<String>,
    /// Put it before this sheet.
    #[arg(long)]
    pub(crate) before: Option<String>,
}
#[derive(Subcommand)]
pub(crate) enum SlideCommand {
    /// Insert a copy of a slide and its notes page.
    ///
    /// Insert a copy of a slide and its notes page, as PowerPoint's Duplicate
    /// Slide does, with their text in new content pages named by the operation
    /// ID (content/<ID>.yml, content/notes-<ID>.yml). Comments are not copied.
    Insert {
        #[command(flatten)]
        target: SlideTarget,
        /// Slide to copy: slide-N of the original, or the operation ID of a slide
        /// an earlier operation inserted. The copy takes its current content values.
        #[arg(long)]
        from: String,
        #[command(flatten)]
        place: SlidePlace,
    },
    /// Add a new slide made from a slide layout.
    ///
    /// Add a new slide made from a slide layout, as PowerPoint's New Slide
    /// does: one empty placeholder for each of the layout's placeholders (but
    /// date, footer and slide number), whose text is written in the new
    /// content page named by the operation ID (content/<ID>.yml).
    Add {
        #[command(flatten)]
        target: SlideTarget,
        /// Layout to make the slide from: its name or part, as the extraction's
        /// slide_layouts list them.
        #[arg(long)]
        layout: String,
        #[command(flatten)]
        place: SlidePlace,
    },
    /// Delete a slide of the original with its notes page and their content
    /// pages. Refused while another slide links to it.
    Delete {
        #[command(flatten)]
        target: SlideTarget,
        /// Slide to delete: slide-N of the original.
        #[arg(long)]
        slide: String,
    },
    /// Move a slide, with its notes page, next to another slide in the show
    /// order.
    ///
    /// In a presentation with sections it joins the other slide's section.
    /// Custom shows keep their own order.
    Move {
        #[command(flatten)]
        target: SlideTarget,
        /// Slide to move: slide-N of the original, or the operation ID of a slide
        /// an earlier operation inserted.
        #[arg(long)]
        slide: String,
        #[command(flatten)]
        place: SlidePlace,
    },
    /// Hide a slide from the slide show; it stays in the presentation.
    Hide {
        #[command(flatten)]
        target: SlideTarget,
        /// Slide to hide, given like move's --slide.
        #[arg(long)]
        slide: String,
    },
    /// Show a hidden slide in the slide show again.
    Show {
        #[command(flatten)]
        target: SlideTarget,
        /// Slide to show, given like move's --slide.
        #[arg(long)]
        slide: String,
    },
}
/// The documents record, adopt and review take: one document, every document
/// below a folder, or every document; those in another state are skipped.
#[derive(clap::Args)]
pub(crate) struct Targets {
    /// Document ID, or a folder ID for every document below it.
    #[arg(required_unless_present = "all")]
    pub document: Option<String>,
    /// Take every document that awaits this step.
    #[arg(long, conflicts_with = "document")]
    pub all: bool,
    /// List the documents this would take and those it skips, without writing.
    #[arg(long)]
    pub dry_run: bool,
    /// With --dry-run, save the plan to this new file for --expect.
    #[arg(long, requires = "dry_run")]
    pub out: Option<PathBuf>,
    /// A plan saved by --dry-run --out: take only the documents it lists, and only
    /// while their content is the one it lists.
    #[arg(long)]
    pub expect: Option<PathBuf>,
}
/// A contract `documents schema` prints, refused with the list of contracts.
fn schema_kind(kind: &str) -> Result<String, String> {
    let schemas = arp4_cli::schemas();
    if schemas.get(kind).is_some() {
        return Ok(kind.to_owned());
    }
    let kinds: Vec<&String> = schemas
        .as_object()
        .map(|s| s.keys().collect())
        .unwrap_or_default();
    Err(format!(
        "unknown contract {kind}; the contracts are {}",
        kinds
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}
/// The options naming the document a script command works on.
#[derive(clap::Args)]
pub(crate) struct ScriptTarget {
    /// Document ID.
    pub document: String,
    /// The proposal of the document, before record. Without --proposal or
    /// --adopted, the one of the two the document has.
    #[arg(long)]
    pub proposal: bool,
    /// The adopted document, when the document has a proposal too.
    #[arg(long, conflicts_with = "proposal")]
    pub adopted: bool,
}
// The options that export a document in the command that edited it, so
// that what is left is to open the images and apply. Not a doc comment:
// added to a command, it would take the place of the command's own help.
#[derive(clap::Args, Default)]
pub(crate) struct ExportAfter {
    /// After the edit, record the review by --reviewer and export the
    /// document to this new file inside .arp/cache/export, with the
    /// original's extension (given without a file, the original's name
    /// there), rendered as documents export --out renders it: what is left
    /// is to open the images and apply.
    #[arg(
        long,
        value_name = "OUT",
        num_args = 0..=1,
        default_missing_value = arp4_cli::documents::AUTO_EXPORT,
        requires = "reviewer",
        conflicts_with_all = ["dry_run", "proposal"]
    )]
    pub export: Option<PathBuf>,
    /// Who reviews the document for --export, as documents export
    /// --reviewer records.
    #[arg(long, requires = "export")]
    pub reviewer: Option<String>,
    /// With --export, write the file without rendering it.
    #[arg(long, requires = "export")]
    pub no_render: bool,
    /// With --export, calculate the formulas with desktop Excel (Windows)
    /// and write their results, as documents export --calculate does.
    #[arg(long, requires = "export")]
    pub calculate: bool,
}
#[derive(Subcommand)]
pub(crate) enum ScriptCommand {
    /// Run a Python script that reads and edits an Excel workbook in one
    /// command.
    ///
    /// Run a script on an Excel workbook: it reads the cells as every pending
    /// change leaves them, chooses among them, and writes values and runs edit
    /// commands, all in one command. The script is Python, run in a sandbox
    /// without files, network or the host's modules, with sheets(),
    /// cells(sheet), table(sheet, header=None), date(value), write(sheet, cell,
    /// value, formula=False), update(record, values, formula=False),
    /// run(command, **options) and args. What it writes is recorded together:
    /// when the script fails or an edit is refused (script_failed, with the
    /// line and the refusal), nothing is recorded. A run that wrote is kept
    /// for script undo.
    Run {
        #[command(flatten)]
        target: ScriptTarget,
        /// The script, a file, or - for stdin.
        #[arg(long)]
        file: PathBuf,
        /// A value the script reads as args["<key>"], given as <key>=<value>;
        /// repeat for several.
        #[arg(long = "arg", value_name = "KEY=VALUE")]
        args: Vec<String>,
        /// Why the script is run, recorded with each edit it writes.
        #[arg(long)]
        reason: String,
        /// Who runs it, recorded with the value edits.
        #[arg(long, default_value = "documents script")]
        actor: String,
        /// Run the script and report what it would write without writing.
        #[arg(long)]
        dry_run: bool,
        /// The number of values the script is to write (values of the reply),
        /// when the request tells how many cells change: a run writing another
        /// number is refused (values_differ, with the first values it wrote)
        /// and records nothing.
        #[arg(long, value_name = "N")]
        expect_values: Option<usize>,
    },
    /// Take back the last run of a script not undone: the document returns
    /// to what it was before that run. Refused (document_changed) when the
    /// document changed after the run.
    Undo {
        #[command(flatten)]
        target: ScriptTarget,
    },
    /// Do again the run of a script undone last. Refused (document_changed)
    /// when the document changed after the undo.
    Redo {
        #[command(flatten)]
        target: ScriptTarget,
    },
    /// List the runs of scripts kept for the document, the newest last:
    /// whether each is done or undone, and the file holding the script it
    /// ran, which script run takes again with --file.
    History {
        #[command(flatten)]
        target: ScriptTarget,
    },
}
#[derive(Subcommand)]
pub(crate) enum OperationCommand {
    /// List the pending operations (every edit but values and fonts) of an
    /// adopted document or proposal, in the order apply writes them.
    List {
        /// Document ID.
        document: String,
        /// List the operations of the proposal of the document. Without
        /// --proposal or --adopted, those of the one of the two it has.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
    },
    /// Take back a pending operation with what it did to the content.
    ///
    /// Take back a pending operation with what it did to the content: the
    /// values of rows, columns and slides it inserted leave the content, the
    /// rows, columns and cells it deleted come back with all they held, and the
    /// cells a copy pasted hold again what they held before. Refused while
    /// another operation depends on it (a later one of the same sheet given by
    /// a position, or one naming what it added); take those back first.
    Remove {
        /// Document ID.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// ID of the operation, as operations list gives it and as the
        /// reply of the edit that recorded it names it (operation.id).
        #[arg(
            long,
            required_unless_present = "operation",
            conflicts_with = "operation"
        )]
        id: Option<String>,
        /// The ID of the operation, given after the document in place of
        /// --id.
        operation: Option<String>,
        /// The content hash from check --include-hashes; the removal is refused
        /// when the document changed since.
        #[arg(long)]
        base: Option<String>,
        /// Validate and report the removal without writing.
        #[arg(long)]
        dry_run: bool,
    },
}
#[derive(Subcommand)]
pub(crate) enum DocumentCommand {
    /// Print a JSON contract by name.
    ///
    /// Print a JSON contract by name, as a list of its properties; --pointer
    /// selects one node and --full prints all of it. An unknown name lists the
    /// contracts.
    Schema {
        /// The contract, e.g. value-edits, document-elements or mappings.
        #[arg(value_parser = schema_kind)]
        kind: String,
        /// Select a schema node using a JSON Pointer, e.g. /properties/entries/items.
        #[arg(long)]
        pointer: Option<String>,
    },
    /// Make the project's .arp folder and configuration.
    Init {
        /// Folder holding the originals, below the project root and relative
        /// to it; not the root itself.
        #[arg(long, default_value = arp4_cli::project::DEFAULT_SOURCES)]
        sources: String,
    },
    /// Import an original, or every original below a folder, as proposals.
    ///
    /// The document ID is the original's path below the sources folder.
    /// Unchanged originals are skipped. An original moved by hand is left for
    /// move: a folder lists it under moved, and it is refused when named
    /// (original_moved). A proposal edited or recorded is not replaced
    /// (proposal_formed): discard it first. In a folder that holds no project, an
    /// original or folder named below docs/ makes the project first, as init
    /// does (initialized); otherwise run init. Originals matching exclude of
    /// .arp/config.yml are left out of a folder unlisted and refused when
    /// named. An original that opens only with its protection removed (an
    /// Office file encrypted with a password, by IRM or by a sensitivity
    /// label, and a PDF that needs a password or wraps an encrypted document)
    /// is not imported: a folder lists it under skipped with its protection,
    /// and it is refused when named. A binary Office original (.xls, .xlsb,
    /// .xlt, .doc, .dot, .ppt, .pot, .pps) is not imported either: a folder
    /// lists it under skipped, and it is refused when named. See convert.
    /// Where binary_originals of .arp/config.yml is convert, it is converted
    /// to Open XML first as convert does. See protected and unprotect. Where
    /// protected_originals of .arp/config.yml is unprotect, an encrypted
    /// Office original is decrypted and saved over without its encryption
    /// first: a password with --password-stdin, IRM and sensitivity labels by
    /// desktop Office on Windows with the signed-in account's rights.
    Import {
        /// The original, or a folder of originals, in the project.
        source: PathBuf,
        /// Re-extract even when the original's SHA-256 matches a proposal or adopted
        /// document, and take a workbook changed outside ARP whose rows and
        /// columns are not known again for certain (ambiguous_correspondence),
        /// matching them by their values, or naming them anew where its sheets
        /// changed.
        #[arg(long)]
        force: bool,
        /// Read passwords of encrypted originals from standard input, one per line;
        /// each encrypted original is opened with the first that fits. Only
        /// where protected_originals of .arp/config.yml is unprotect.
        #[arg(long)]
        password_stdin: bool,
        /// Adopt each proposal import makes, or left before and nobody changed, as
        /// extracted, without record and review: the document is
        /// `adopted_as_extracted` until edited. A proposal edited or recorded, or whose
        /// adopted document has edits or a review, is kept for record and adopt
        /// (`not_adopted`).
        #[arg(long)]
        adopt: bool,
    },
    /// List the originals import skips because they are protected.
    ///
    /// List the originals that import does not read because they open only
    /// with their protection removed: Office files encrypted with a password
    /// (removal: password), by IRM or by a sensitivity label (removal:
    /// office), both removed by unprotect, and PDFs that need a password or
    /// wrap an encrypted document (removal: manual), which are replaced with a
    /// copy unprotected outside ARP. Changes nothing.
    Protected {
        /// A folder or original below the sources folder; all originals without it.
        source: Option<PathBuf>,
    },
    /// Remove the encryption of protected Office originals, so that import
    /// reads them.
    ///
    /// Remove the encryption of an Office original, or of every protected
    /// Office original below a folder, and save each over without it; import
    /// then reads them. Run only after the user approved removing the
    /// protection of these originals: the encrypted file is not kept. A
    /// password is read with --password-stdin; IRM and sensitivity labels are
    /// removed by desktop Office on Windows with the signed-in account's
    /// rights (owner or export). An original whose protection cannot be
    /// removed stays as it was.
    Unprotect {
        /// The original, or a folder of originals, below the sources folder.
        source: PathBuf,
        /// The user who approved removing the protection of these originals.
        #[arg(long)]
        approved_by: String,
        /// Read passwords of encrypted originals from standard input, one per line;
        /// each encrypted original is opened with the first that fits.
        #[arg(long)]
        password_stdin: bool,
    },
    /// List the words of the adopted documents that arp4 knows no word for,
    /// as candidates for .arp/ocr-words.yml; add them with --add.
    ///
    /// The file (the ocr-words schema) lists the words of the project the
    /// text read from pictures is mended by, besides the words built into
    /// arp4 and those the document itself writes. A letter read as one that looks like it
    /// is taken for the other where that writes a word listed, and a text
    /// written in a word listed is left as read. Each candidate is a stretch
    /// of kanji or of katakana, with how often it is written (count) and in
    /// how many documents; what pictures were read as is not counted. With
    /// --add the candidates are added to the list; remove from the file the
    /// ones that are no words. Import reads the list: originals already
    /// imported keep their reading until imported again with --force.
    OcrWords {
        /// Leave out the words written fewer times than this in all documents.
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..))]
        min_count: u32,
        /// Add the candidates to .arp/ocr-words.yml, making it where there is
        /// none. The file is written anew in the order of its words.
        #[arg(long)]
        add: bool,
    },
    /// Convert originals in a format import does not read to one it reads.
    ///
    /// Convert an original that import does not read for its format, or every
    /// one below a folder: a binary Office original to Open XML, a text
    /// original in another encoding than UTF-8 to UTF-8; import then reads it.
    /// Run only after the user approved converting these originals: the
    /// converted file takes the original's place and the original is not kept.
    ///
    /// A binary Office original (.xls, .xlsb, .xlt, .doc, .dot, .ppt, .pot,
    /// .pps) is saved as Open XML by desktop Office under the same name. A
    /// file that holds macros (a VBA project or an Excel 4.0 macro sheet)
    /// becomes the macro-enabled format (.xlsm, .docm, .pptm), any other
    /// .xlsx, .docx or .pptx; a template stays a template. The document ID
    /// follows the new extension. Needs Windows and desktop Excel, Word or
    /// PowerPoint. Office saves the file encrypted when the original carries
    /// IRM or a sensitivity label, or a policy labels what it saves: such a
    /// file is refused, unless --unprotect, or protected_originals of
    /// .arp/config.yml set to unprotect, has Office remove the protection
    /// with the signed-in account's rights (unprotected lists what was
    /// removed).
    ///
    /// A text original (.txt, .md, .csv, .tsv) is written over in UTF-8 under
    /// the same name and document ID, CSV and TSV with a byte order mark,
    /// which Excel needs to read them in UTF-8. It is read in --encoding when
    /// given, else in the encoding its byte order mark names (UTF-16), else in
    /// the one of Shift_JIS, EUC-JP and ISO-2022-JP it reads as Japanese text
    /// in. Bytes are never replaced: an original that holds bytes the encoding
    /// does not define is refused (encoding_unknown), and one that reads in
    /// more than one, UTF-16 without a byte order mark counted, is refused
    /// with each candidate encoding and the first lines it reads
    /// (encoding_ambiguous). Each converted original lists its
    /// encoding and first lines (sample) to show the user. Originals in UTF-8
    /// are left alone.
    ///
    /// An original that cannot be converted, or whose Open XML name is taken,
    /// stays as it was.
    Convert {
        /// The original, or a folder of originals, below the sources folder.
        source: PathBuf,
        /// The user who approved converting these originals.
        #[arg(long)]
        approved_by: String,
        /// Remove IRM or sensitivity label protection from the Open XML files
        /// Office saves. Only when the user approved removing it too.
        #[arg(long)]
        unprotect: bool,
        /// The encoding the text originals not in UTF-8 are written in, a
        /// WHATWG label: shift_jis (cp932), euc-jp, iso-2022-jp, utf-16le,
        /// utf-16be and others. Without it the encoding is found as above.
        #[arg(long)]
        encoding: Option<String>,
    },
    /// Move or rename an original, or a folder of originals, with its records.
    ///
    /// Moves the original (a folder with every file in it) below the sources
    /// folder, the adopted documents and proposals, and the registry records
    /// citing them, which follow in one revision with their approvals. Reviews
    /// of content and structure are kept. An original already moved by hand is
    /// found at the new path. Refused while a workflow run not complete holds
    /// one of the documents.
    Move {
        /// Document ID, or folder of documents, to move.
        from: String,
        /// New document ID, or folder for a folder, below the sources folder. A
        /// document's is whole, with the file name and its extension as it was.
        to: String,
        /// Who moves it, recorded in the registry revision.
        #[arg(long)]
        actor: String,
        /// Why it moves, recorded in the registry revision.
        #[arg(long)]
        reason: String,
    },
    /// Remove the documents and proposals at or below an ID.
    ///
    /// Their originals must be deleted already, or are deleted with
    /// --delete-originals when each holds what was imported; originals matching
    /// exclude of .arp/config.yml are kept. Lists the registry
    /// records citing them. Use move for a moved or renamed original.
    Remove {
        /// Document ID, or a folder ID for all below it.
        document: String,
        /// Also delete the originals that still exist.
        #[arg(long)]
        delete_originals: bool,
    },
    /// List the originals that look like versions of one document, the
    /// originals superseded and what each version is recorded as made from, or
    /// record that.
    ///
    /// Candidates are originals of one format whose paths differ only in what
    /// marks a version: v1.1, 第2版, 最新, 旧, a copy's (1), a date, or a
    /// folder named so (旧版, old, archive, v1.0). Each lists its documents
    /// with their markers and whether they are imported, its basis (version,
    /// or date when only dates differ: issues of a series are named so too)
    /// and, with two or more imported, the least share of lines two next to
    /// each other have in common (similarity). Import lists the same under
    /// version_candidates. Nothing tells which is current: decide with the
    /// user, then supersede. superseded lists each original superseded with
    /// the document that supersedes it, and made_from each version recorded
    /// with --order or --made with the versions it was made from, which
    /// documents history follows. Changes nothing without --separate, --order,
    /// --made or --forget.
    Versions {
        /// A folder below the sources folder; all originals without it.
        source: Option<PathBuf>,
        /// Record these originals as documents of their own, which are no
        /// candidates from then on, in .arp/versions.yml.
        #[arg(long, num_args = 1.., conflicts_with = "source")]
        separate: Vec<String>,
        /// Record that each of these originals was made from the one before
        /// it, from the earliest to the latest, whatever their names,
        /// superseded or not, in .arp/versions.yml. A later version is added
        /// with the one it was made from alone; one recorded between two of
        /// them is not left out. One put between a branch and the version
        /// that merged it is given with both, and the other branches stay.
        /// Import and search tell of the record then, under version_history.
        #[arg(long, num_args = 1.., conflicts_with_all = ["source", "separate"])]
        order: Vec<String>,
        /// Record what this original was made from, given with --from: for a
        /// version that merged branches.
        #[arg(long, requires = "from", conflicts_with_all = ["source", "separate", "order"])]
        made: Option<String>,
        /// The original --made was made from, or the latest version of each
        /// branch it merged.
        #[arg(long, num_args = 1.., requires = "made")]
        from: Vec<String>,
        /// Take back what is recorded of the versions this original was made
        /// from. What was made from it stays recorded, and the originals stay
        /// as they are.
        #[arg(long, conflicts_with_all = ["source", "separate", "order", "made"])]
        forget: Option<String>,
    },
    /// Record that an original is an earlier version of another, in
    /// .arp/versions.yml (the versions schema).
    ///
    /// The earlier one is no document from then on: import leaves it out of a
    /// folder unlisted and refuses it when named, as an original matching
    /// exclude of .arp/config.yml. Its original stays where it is.
    ///
    /// Its adopted document, when it holds work import does not give again
    /// (a structure interpretation someone recorded, a review, a formation
    /// by an actor, registry records citing it: carried lists which),
    /// becomes the document of the current version: the records take its
    /// ID, the registry records cite it, and its original is imported as
    /// the proposal, so that diff shows what the version changed. The
    /// document holds the earlier version's content until adopt takes the
    /// proposal, which is recorded as formed by supersede and needs no
    /// record. The interpretation is carried along the rows and columns
    /// aligned between the two versions by their values (structure), with its
    /// review as an import tells it, and so are the row and
    /// column identities of an Excel original (alignment: aligned, or
    /// not_aligned with the reason, as when the sheets changed; the
    /// identities then follow the positions). What the current version was
    /// imported as before makes way; refused when it holds work too, edits
    /// not written to its original among it, when the earlier one has a
    /// proposal, or when the formats differ.
    ///
    /// Edits of the earlier version not written to its original are taken by
    /// no other version: refused (edits_not_written) while it holds some. A
    /// document that holds no work, nor a proposal changed since import, is
    /// removed, as is any with --discard, which lists the registry records
    /// citing it; the document of the current version then stays as it is.
    Supersede {
        /// The earlier version: its document ID or path.
        document: String,
        /// The original that supersedes it: its document ID or path.
        #[arg(long, required_unless_present = "restore", conflicts_with = "restore")]
        by: Option<String>,
        /// Remove the earlier version's document with the work it holds
        /// instead of carrying it to the current version.
        #[arg(long, conflicts_with = "restore")]
        discard: bool,
        /// Who carries the registry records citing the document, recorded
        /// in the registry revision. Needed only when records cite it.
        #[arg(long)]
        actor: Option<String>,
        /// Why, recorded in the registry revision.
        #[arg(long)]
        reason: Option<String>,
        /// Take the record back: the original is one to import again.
        #[arg(long)]
        restore: bool,
    },
    /// Discard one proposal, leaving the original and adopted document untouched.
    Discard {
        /// Document ID of the proposal.
        document: String,
    },
    /// Search adopted extraction passages with Japanese segmentation, BM25 and
    /// source locations from the local index.
    ///
    /// The index is refreshed first when there is none, another version made
    /// it, or the files it was made from were added, removed or changed size
    /// or modification time since.
    Search {
        /// One to 32 quoted queries against one saved index snapshot. Within each query,
        /// whitespace separates literal AND terms; punctuation is not query syntax.
        /// With a format filter the query may be left out, to search by format alone.
        /// A format filter keeps a cell or shape text some characters of which are in
        /// the format, every condition on the same characters; each hit lists them
        /// with their format in formatted.
        #[arg(
            num_args = 0..=32,
            required_unless_present_any = [
                "color", "font", "size", "bold", "italic", "underline", "strike", "highlight", "fill"
            ]
        )]
        query: Vec<String>,
        /// Only hits with text in this font color: RRGGBB, a family (red, orange,
        /// yellow, green, cyan, blue, purple, pink, gray, black, white), a theme slot
        /// (accent1, dk1, ...) or auto. Repeat for any of several.
        #[arg(long)]
        color: Vec<String>,
        /// Only hits with text in this font, latin or East Asian, compared as
        /// search terms are. Repeat for any of several.
        #[arg(long)]
        font: Vec<String>,
        /// Only hits with text in this size in points: N, N..M, N.. or ..M.
        #[arg(long)]
        size: Option<String>,
        /// Only hits with bold text.
        #[arg(long)]
        bold: bool,
        /// Only hits with italic text.
        #[arg(long)]
        italic: bool,
        /// Only hits with underlined text, in any line.
        #[arg(long)]
        underline: bool,
        /// Only hits with struck-through text, by one line or two.
        #[arg(long)]
        strike: bool,
        /// Only hits with highlighted text (Word and PowerPoint).
        #[arg(long)]
        highlight: bool,
        /// Only hits with text in a filled cell (Excel cells, Word table cells).
        #[arg(long)]
        fill: bool,
        /// Return only where the hits lie, a line each: the address and a
        /// short part of the text found, under the document ID and sheet.
        /// For looking over many hits before reading any; a page holds up
        /// to 100. A line several files of a folder share is listed once,
        /// under the ID of the first and the names of the others after " | ".
        #[arg(long, conflicts_with = "full")]
        places: bool,
        /// Restrict to a document ID or folder ID; refused where no adopted
        /// document is at or below it.
        #[arg(long)]
        document: Option<String>,
        /// Project vocabulary groups (search-synonyms schema). Defaults to .arp/search-synonyms.yml if present.
        #[arg(long)]
        synonyms: Option<PathBuf>,
        /// Emit disjoint search wall-clock timings as one JSON record on stderr.
        #[arg(long)]
        profile: bool,
        /// Pin pagination to a previous index and query revision.
        #[arg(long)]
        revision: Option<String>,
    },
    /// List the font colors, theme colors, fonts, sizes and emphasis of the indexed
    /// text, each with the hits a search filtering by it alone returns.
    SearchFormats {
        /// Restrict to a document ID or folder ID; refused where no adopted
        /// document is at or below it.
        #[arg(long)]
        document: Option<String>,
    },
    /// Check the links of adopted HTML documents.
    ///
    /// Check the links of adopted HTML documents: where each <a href> points
    /// among the adopted pages and their anchors (id, and name of a). Lists
    /// the links that point to no page or anchor, to a file with no adopted
    /// document (target.proposal names the one that awaits adopting, if any)
    /// or from the site root; --all lists every link with its target.
    LinkCheck {
        /// Restrict to the links of a document ID or folder ID.
        #[arg(long)]
        document: Option<String>,
        /// List every link, with the document and cell it points to.
        #[arg(long)]
        all: bool,
    },
    /// Bring the search index in step with the documents, checking every byte.
    ///
    /// Reconcile canonical documents with the local search index, checking
    /// every byte, as a search does by itself when files change size or
    /// modification time.
    SearchRefresh {
        /// Recreate the disposable index before refreshing all documents.
        #[arg(long)]
        rebuild: bool,
    },
    /// Write a structure view of the document, to check and correct.
    ///
    /// Write a derived structure view from the document's canonical
    /// corrections, with the report of how they replay on its extraction.
    /// delegate names the custom agents that check the view against the
    /// original, the extraction to hand them and the hosts that have them
    /// (installed), or tells that no host has them (missing): the agent that
    /// took the view hands it over and checks nothing of it itself.
    StructureRead {
        /// Document ID: the path of the original below the folder of originals.
        document: String,
        /// Where to write the view. Without it, the view is written to
        /// .arp/work/structure/<document>.yml, the place structure-save
        /// removes it from once it is saved; structure in the response is
        /// its path from the project root. A view of an earlier version of the
        /// document left there, or one that cannot be read, is put aside, at
        /// outdated_view in the response. Leave --out out unless the view is to be kept elsewhere:
        /// a view among the originals is taken for one.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Read the proposal of the document. Without --proposal or --adopted,
        /// the one of the two the document has is read.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
    },
    /// Read the elements of each page: their IDs, values, fonts and places.
    ///
    /// Write the element metadata of every page, with current fonts resolved,
    /// and the visuals its references point to (the document-elements
    /// contract): the IDs, table rows and columns, headers, spans and formula
    /// kinds of the body. A .json file holds each element outside a table and
    /// each cell of a table on one line; another extension is written as YAML.
    /// Without --out, a page of the elements is returned instead, each in the
    /// element_metadata of its page, with the pages' names and fonts: as many
    /// as fit in the reply, or --limit of them, each record of a table
    /// counted as one. page.next_offset is the --offset of the next page,
    /// which names a page and a table the page before began and lists its
    /// elements and records alone; --sheet reads fewer.
    ElementsRead {
        /// Document ID: the path of the original below the folder of originals.
        document: String,
        /// The new file to write the elements to.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Only this sheet or page, by its name (a sheet name, slide-1,
        /// page-2, document), which edits give as sheet, its number (1 for
        /// the first page) or its ID (sheet-1); repeat for several. Without
        /// it every page is read.
        #[arg(long = "sheet")]
        pages: Vec<String>,
        /// Read the proposal of the document. Without --proposal or --adopted,
        /// the one of the two the document has is read.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
    },
    /// Write a page showing the content laid out as the original, for a person
    /// to read.
    ///
    /// Write a page that shows the content laid out as the original lays it
    /// out, for a person to read: values where the original shows them, with
    /// its sizes, merges, fills, borders, fonts, shapes and pictures, and the
    /// values and fonts the content changes marked with the original's, and a
    /// structure view of how the content YAML reads each table cell. Recorded
    /// operations are not drawn (formats, rules, pictures, moved rows): the
    /// reply counts them in not_drawn, and documents export --out renders the
    /// document with them. Saved to
    /// .arp/view/<document>.html (a proposal's to
    /// .arp/view/proposal/<document>.html), which is not tracked; the content
    /// and the original are not changed. Several documents are viewed at once,
    /// each listed under views or, with the reason, failed. A document not
    /// adopted yet is shown by its proposal. With --format md the view is
    /// Markdown (.arp/view/<document>.md) and holds the content in reading
    /// order instead: each page a section, its texts, tables (the value of a
    /// category written in every record it heads), diagrams, check boxes and
    /// what is read of its pictures, then the values the content changes with
    /// the original's.
    View {
        /// Document IDs, or folder IDs for every document below them; the
        /// path of an original or of a folder of originals is taken as its ID.
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        documents: Vec<String>,
        /// View every document.
        #[arg(long)]
        all: bool,
        /// Show the proposals alone, also of documents already adopted.
        #[arg(long)]
        proposal: bool,
        /// What the view is written as: html, the content drawn as the
        /// original lays it out, or md, the content in reading order.
        #[arg(long, value_enum, default_value = "html")]
        format: ViewFormat,
    },
    /// Write a document's content as a new docx, xlsx, pptx or Markdown file.
    ///
    /// Write the content of a document as a new file of another format: a Word
    /// document (docx), an Excel workbook (xlsx), a PowerPoint presentation
    /// (pptx) or Markdown (md), whatever format the original has. What the
    /// content says and how it is arranged is written, in the order of the
    /// content, not how the original looks: each page a section, worksheet or
    /// run of slides, tables with their headings and records (the value of a
    /// category merged down the records it heads), pictures kept as PNG, JPEG
    /// or GIF in Word and PowerPoint files, and diagrams as lists of their
    /// shapes and lines. left_out names what the format did not take, such as
    /// formulas written as text. The document, its content and its original
    /// are not changed, and the new file is no document of the project until
    /// it is imported.
    Transform {
        /// The document ID.
        document: String,
        /// The format of the new file; that of the extension of --out when
        /// left out.
        #[arg(long, value_enum)]
        to: Option<TransformFormat>,
        /// The new file. Refused when it exists.
        #[arg(long)]
        out: PathBuf,
        /// Read the proposal of the document. Without --proposal or --adopted,
        /// the one of the two the document has is read.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
    },
    /// Read the cells of a document, each with its address and value.
    ///
    /// Without --out, a page of the cells is returned as the edits recorded
    /// leave them, with the slides and sheets they add, each in the cells of
    /// its sheet as [address, value] where it is shown now, with a third member
    /// for what else the cell holds (formula, number_format, and a font or
    /// style of its own: the sheet gives those most of its cells have once, as
    /// cell_font and cell_style). A formula's value is the result the original
    /// holds, null where the formula or a cell it is calculated from has
    /// changed since: Excel alone calculates it. A page holds as many cells as
    /// fit in the reply, or --limit of them; page.next_offset is the --offset
    /// of the next page, which names a sheet the page before began and lists
    /// its cells alone (the page before listed its merges and drawings); the
    /// pictures and findings are on the first page. A drawing gives its cells
    /// (at) and the shapes a connector joins (connects). --full gives each cell
    /// as an object with its ID, each drawing's anchor, transform and font, the
    /// print settings and the part of each sheet.
    ///
    /// With --out, the extraction of the original, without the edits recorded
    /// since, is written to a file as the extraction-view contract describes:
    /// as the stored extraction holds it, one cell per line, with each font
    /// and style written out where the stored one has its index.
    ExtractionRead {
        /// Document ID: the path of the original below the folder of originals.
        document: String,
        /// The new file to write the extraction to.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Only this sheet or page, by its name (a sheet name, slide-1,
        /// page-2, document, the operation ID of an added slide), which edits
        /// give as sheet, or its number in the original (1 for the first
        /// page); repeat for several. Without it every page is read.
        #[arg(long = "sheet")]
        pages: Vec<String>,
        /// Only the cell at this address (E2), on the pages read; repeat, or
        /// separate with commas, for several. Read into the reply, not
        /// written with --out; the sheets holding none are left out, and of
        /// merges and drawings those that touch the cells are listed.
        #[arg(long = "cell", conflicts_with = "out", value_delimiter = ',')]
        cells: Vec<String>,
        /// Read the proposal of the document. Without --proposal or --adopted,
        /// the one of the two the document has is read.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
    },
    /// Save structure corrections; remove a managed work/structure view on success.
    StructureSave {
        /// Document ID: the path of the original below the folder of originals.
        document: String,
        /// The view to save. Without it, the one structure-read wrote to
        /// .arp/work/structure/<document>.yml.
        #[arg(long)]
        input: Option<PathBuf>,
        /// Save into the proposal, before it is recorded and adopted. Without
        /// --proposal or --adopted, into the one of the two the view is of.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
    },
    /// Insert or delete Excel worksheet rows, or Word and PowerPoint
    /// paragraphs and table rows.
    ///
    /// The operation in mappings.yml and the content values it adds or removes
    /// are written together, after the same validation as check.
    Rows {
        #[command(subcommand)]
        command: RowCommand,
    },
    /// Insert or delete Excel worksheet columns, like rows.
    Columns {
        #[command(subcommand)]
        command: ColumnCommand,
    },
    /// Insert, delete or copy a range of Excel cells.
    ///
    /// Insert or delete a range of Excel cells, shifting the cells beside it
    /// within its rows or columns, as Excel's Insert and Delete do. The
    /// insert_cells or delete_cells operation in mappings.yml and the content
    /// values it moves or removes are written together, after a trial write
    /// and the same validation as check: a value stays with its cell, shown at
    /// the row and column the cell ends in.
    Cells {
        #[command(subcommand)]
        command: CellCommand,
    },
    /// Add, copy, delete or rename Excel worksheets.
    ///
    /// The operation in mappings.yml, the sheet's content page
    /// (content/<name>.yml) and its layout are written together, after a trial
    /// write and the same validation as check.
    Sheets {
        #[command(subcommand)]
        command: SheetCommand,
    },
    /// Copy, add, delete, move, hide or show PowerPoint slides.
    ///
    /// The operation in mappings.yml and the content pages it adds or removes
    /// are written together, after the same validation as check.
    Slides {
        #[command(subcommand)]
        command: SlideCommand,
    },
    /// Change, add or delete shapes, pictures and connectors of a PowerPoint
    /// slide.
    ///
    /// Places and sizes are points on the slide, as the extraction's drawings
    /// give them; a shape is named by its drawing ID (<slide part>#<id>) or by
    /// the operation ID of the operation adding it.
    Shapes {
        #[command(subcommand)]
        command: ShapeCommand,
    },
    /// Add PNG pictures to an Excel sheet, or replace a picture of the
    /// original.
    ///
    /// Add PNG pictures to an Excel worksheet over a cell range, or show
    /// another PNG picture in a picture of the original. The operation in
    /// mappings.yml is written after a trial write and the same validation as
    /// check.
    Images {
        #[command(subcommand)]
        command: ImageCommand,
    },
    /// Change the format of a range of Excel cells.
    ///
    /// Change the format of a range of Excel cells: copy a cell's whole format
    /// (--from), alignment (--wrap, --shrink, --horizontal, --vertical), bold,
    /// italic, strike and underline, fill, borders, number format, row
    /// heights, column widths, or merge and take apart merges. The range names
    /// cells as the row and column operations recorded before leave them, as
    /// export writes them and layout_warnings names them; operations recorded
    /// after move it with the cells. Values stay. The format_cells operation
    /// in mappings.yml is written after a trial write and the same validation
    /// as check.
    Format(FormatArgs),
    /// Move, resize or change the placement of Excel drawing objects, add a
    /// text box or shape, or take a picture away.
    ///
    /// The place_drawing, add_drawing or delete_drawing operation in
    /// mappings.yml is written after a trial write and the same validation as
    /// check.
    Drawings {
        #[command(subcommand)]
        command: DrawingCommand,
    },
    /// Lay a table of headings and values on an Excel sheet, with its lines,
    /// or make a range of cells an Excel table.
    Tables {
        #[command(subcommand)]
        command: TableCommand,
    },
    /// Link Excel cells to places in the workbook or to URLs, or take their
    /// links off.
    ///
    /// The set_link or clear_links operation in mappings.yml names the cells
    /// as the row and column operations recorded before leave them; those
    /// recorded after move it with the cells. It is written last on export,
    /// after a trial write and the same validation as check.
    Links {
        #[command(subcommand)]
        command: Box<LinkCommand>,
    },
    /// Give Excel cells notes, change their text or delete them, as set_note
    /// and clear_notes operations, placed and written like links.
    Notes {
        #[command(subcommand)]
        command: Box<NoteCommand>,
    },
    /// Give Excel cells data validations, or take them out of theirs.
    ///
    /// Give Excel cells data validations (drop-down lists, allowed values) or
    /// take them out of theirs, as set_validation and clear_validations
    /// operations, placed and written like links; rows and columns inserted
    /// after the cells later take them too, as in Excel.
    Validations {
        #[command(subcommand)]
        command: Box<ValidationCommand>,
    },
    /// Add conditional formats to Excel cells or take them out of theirs, as
    /// add_conditional_format and clear_conditional_formats operations,
    /// placed and written like validations.
    ConditionalFormats {
        #[command(subcommand)]
        command: Box<ConditionalFormatCommand>,
    },
    /// Record who formed a proposal, with which model and prompt. A folder ID or
    /// --all records every proposal below it that needs a record.
    Record {
        #[command(flatten)]
        targets: Targets,
        /// The model that formed the proposal, such as its ID, or none.
        #[arg(long)]
        model: String,
        /// Who formed the proposal.
        #[arg(long)]
        actor: String,
        /// The file with the instructions the proposal was formed with; its hash is
        /// recorded.
        #[arg(long)]
        prompt: PathBuf,
    },
    /// Adopt a recorded proposal as the document without marking it reviewed.
    /// A folder ID or --all adopts every proposal below it that is ready.
    Adopt {
        #[command(flatten)]
        targets: Targets,
    },
    /// Approve, as a person, writing the reviewed edits of a document to its
    /// original.
    ///
    /// Needed by apply where apply_approval of .arp/config.yml is person. Run
    /// by the user at a terminal: it shows the document and asks for its ID to
    /// be typed, and is refused where there is no terminal, so an agent asks
    /// the user to run it and waits. An edit made after it leaves the document
    /// unapproved; the apply it allows uses it up.
    Approve {
        /// Document ID: the path of the original below the folder of originals.
        document: String,
        /// The name of the person approving.
        #[arg(long)]
        approved_by: String,
    },
    /// Review the edits of an adopted document. A folder ID or --all reviews every
    /// document below it that needs a review.
    Review {
        #[command(flatten)]
        targets: Targets,
        /// Who reviewed the document.
        #[arg(long)]
        reviewer: String,
    },
    /// Show what changed: an adopted document against the version Git's HEAD
    /// holds, or with --proposal its proposal against it.
    ///
    /// A page lists the changes of the content: a table's rows each, added,
    /// removed, or changed in the columns that changed (with the row as row).
    /// A sheet renamed is compared with its earlier self, the rename told as
    /// a change of its title. The changes of the
    /// records of the extraction and of row and column identities
    /// (document.yml, layout.yml) are counted under records_changed; --full
    /// and --out list them, with the changes at the original's positions.
    Diff {
        /// Document ID.
        document: String,
        /// Compare the proposal of the document with the adopted document.
        /// Without --proposal or --adopted, the proposal of a document not
        /// adopted yet is compared, and an adopted document with Git's HEAD.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// Format of the --out file; standard output is JSON.
        #[arg(long, value_enum, default_value = "json")]
        format: Format,
        /// Save the complete differences to this new file.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Show what one original changed of another: two versions of a design
    /// kept as files of their own, whatever their names.
    ///
    /// Reads both originals as they are and records nothing: neither needs to
    /// be imported, and one superseded or excluded is compared too. Both are
    /// below the sources folder and of one application. items lists the
    /// changes in the order of the later original: rows added, removed and
    /// changed (row_changed: each cell changed under changes, with the heading
    /// of its column and its text before and after; cells holds the row, as
    /// address and text; group, for a row that leaves the first columns blank,
    /// the labels over it, such as the ID its rows are under), columns, sheets (added and removed ones by their
    /// number of rows alone), comments, shape texts and pictures. A row or
    /// column put elsewhere is row_moved or column_moved, and numbers given to
    /// the rows anew are one column_renumbered. Tables side by side whose rows
    /// shifted apart are compared each by itself, with its columns under
    /// columns. A row only shifted by those inserted above it is no change,
    /// nor is a formula whose references only followed. Rows pair by what they
    /// hold: one mostly written anew is told as removed and added. summary counts the changes by kind. Formats,
    /// charts, links, input rules, print settings and what is hidden are not
    /// compared, nor the words in pictures. A cell whose formula is as it was
    /// but gives another value is marked recalculated, and a number of the
    /// rows given anew renumbered. One without a saved result in either
    /// original, as documents export leaves without --calculate, is no change.
    ///
    /// Two originals edited apart from one a third is, neither of which came
    /// from the other, are compared with --base: without it, what the first
    /// added reads as removed by the second. Each is compared with the base,
    /// and every item tells whose it is under side: a (the first alone), b
    /// (the second alone), both (made alike by both, told as the first has
    /// it) or conflict. Conflicts come first, with what each made under a and
    /// b: a cell changed to two values, a row, column or sheet removed by one
    /// and edited by the other, or a row or sheet of one name added with other
    /// content; their row and cells are those of the base. Values recalculated
    /// and rows renumbered or moved are no conflict. summary counts by side.
    Compare {
        /// The earlier original: its document ID or path. With --base, the
        /// first of the two.
        before: PathBuf,
        /// The later original: its document ID or path. With --base, the
        /// second of the two.
        after: PathBuf,
        /// The original both were made from: tells apart what each changed.
        #[arg(long)]
        base: Option<PathBuf>,
        /// Format of the --out file; standard output is JSON.
        #[arg(long, value_enum, default_value = "json")]
        format: Format,
        /// Save every change to this new file; markdown gives a table for
        /// each sheet.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Show the changes of a document through its versions, kept as files of
    /// their own: what each changed of the one it was made from.
    ///
    /// Takes one version, and follows what documents versions --order and
    /// --made recorded: the versions it came from, along every branch it
    /// holds, and it as the last. Later versions and branches it does not hold
    /// are listed under other_versions; name one to read its history. Or takes
    /// the originals themselves from the earliest to the latest, each made
    /// from the one before; their names do not tell the order. Compares as
    /// documents compare does and records nothing. versions lists them,
    /// numbered from 1, with those each was made from (made_from), the count
    /// of the changes it made (summary) and when and by whom Office saved it
    /// last (saved, saved_by), which need not be when and by whom it was
    /// changed. items lists the changes as compare gives them, each with the
    /// version that made it.
    ///
    /// Of a version made from two or more, the changes are those made when
    /// they were merged: what neither branch has, told against the nearest
    /// version all came from (merged.common). merged.branches counts the
    /// changes of each branch since then it holds as they are (taken), and the
    /// others follow in items with the version of the branch: merge is lost
    /// where the merge holds what was before, and replaced where it holds
    /// something else, given under instead with the version that is from
    /// (from; none when it was made in merging).
    ///
    /// With --by row an item is a row that changed in any version, where it is
    /// in the last one, with all its changes from the earliest on, whichever
    /// branch made them: added, changed, moved, removed (removed is the
    /// version that did). A change made where the row was elsewhere has its
    /// own row; cell addresses are those of the version of the change, or of
    /// its branch for one a merge does not hold. What is told of a sheet or
    /// the whole document is an item without a row.
    History {
        /// One version recorded with those it was made from, or two or more
        /// from the earliest to the latest: document IDs or paths.
        #[arg(required = true, num_args = 1..)]
        originals: Vec<PathBuf>,
        /// List the changes version by version, or row by row.
        #[arg(long, value_enum, default_value = "version")]
        by: arp4_cli::documents::By,
        /// Format of the --out file; standard output is JSON.
        #[arg(long, value_enum, default_value = "json")]
        format: Format,
        /// Save every change to this new file; markdown gives a table for
        /// each sheet.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Write the latest export of a reviewed document to its original.
    ///
    /// Write the latest export of a reviewed document to its original once its
    /// layout is confirmed, then extract the original again and adopt that,
    /// recorded as formed by apply. Open the images export rendered (or the
    /// exported file) first.
    Apply {
        /// Document ID: the path of the original below the folder of originals.
        document: String,
        /// Who looked at the export. Without it, the reviewer the export
        /// recorded (documents export --reviewer, or --export --reviewer of
        /// an edit).
        #[arg(long)]
        reviewer: Option<String>,
        /// What was looked at, and what was found.
        #[arg(long)]
        reason: String,
        /// The changed places and the layout around them were checked on the
        /// images export rendered, or on the exported file.
        #[arg(long)]
        layout_reviewed: bool,
        /// The user asked for the differences the export listed in
        /// form_differences (an inserted row made unlike the row it was
        /// inserted like, values moved by writing them over the next
        /// cells): without it, apply refuses an export that lists any.
        #[arg(long)]
        form_differences_accepted: bool,
    },
    /// Run several edit commands on one document as the steps of a file.
    ///
    /// Run several edit commands on one document as the steps of a YAML or
    /// JSON file ({steps: [{command: rows insert, sheet: .., after: ..,
    /// reason: ..}, ..]}): each step is a documents edit command (rows,
    /// columns, cells, sheets, format, drawings, images, tables, links, notes,
    /// validations, conditional-formats, slides, shapes) with its options as
    /// members, an underscore for a hyphen, a flag as true, and values takes
    /// edits and a reason in place of a request file (its base and hash are
    /// taken as the document stands). A value may name the result of an
    /// earlier step, such as $1.table.range. The steps are written together:
    /// when one is refused (step_failed, with the step and its refusal), none
    /// is recorded.
    Edit {
        /// Document ID.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// The steps, a YAML or JSON file, or - for stdin.
        #[arg(long)]
        steps: PathBuf,
        /// Run the steps and report them without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Edit an Excel workbook with a script, and undo or redo a run of one.
    Script {
        #[command(subcommand)]
        command: ScriptCommand,
    },
    /// Edit values, formulas, texts and fonts, as a value-edits request gives
    /// them.
    ///
    /// Edit values, formulas, table labels, shape texts and fonts of Office
    /// and PDF content, and give values to empty Excel cells, as the
    /// value-edits contract describes (documents schema value-edits). Targets
    /// are cells of the extraction or element IDs of elements-read, so the
    /// values of rows and slides operations insert are edited too. Every edit
    /// is checked, and written by the original's writer to a scratch file,
    /// before any is saved; the request is recorded with the content.
    Values {
        /// Document ID.
        document: String,
        /// Edit the proposal of the document, before record. Without --proposal or
        /// --adopted, the one of the two the document has is edited.
        #[arg(long)]
        proposal: bool,
        /// The adopted document, when the document has a proposal too.
        #[arg(long, conflicts_with = "proposal")]
        adopted: bool,
        /// The value-edits request, a JSON or YAML file, or - for stdin. Its
        /// base and source_sha256 are those import, extraction-read and
        /// elements-read return (value_edit is the request with them).
        #[arg(long)]
        input: PathBuf,
        /// Validate and report the edits without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Plan the export of a reviewed document, or write and render it with
    /// --out.
    ///
    /// Without --out, plan the export of a reviewed document: what it writes
    /// to its original and what it leaves out. With --out, write the original
    /// with the edits to a new file and its report beside it, and render the
    /// places it changed to PNG images beside it (Windows and desktop Office;
    /// PDF pages by Windows), to look at before apply.
    Export {
        /// Document ID: the path of the original below the folder of originals.
        document: String,
        /// Record the review of the document by this reviewer first, as review
        /// does.
        #[arg(long)]
        reviewer: Option<String>,
        /// New file inside .arp/cache/export, with the original's extension;
        /// given without a file, the original's name there.
        #[arg(long, num_args = 0..=1, default_missing_value = arp4_cli::documents::AUTO_EXPORT)]
        out: Option<PathBuf>,
        /// Write the file without rendering it.
        #[arg(long, requires = "out")]
        no_render: bool,
        /// Excel: calculate the formulas with desktop Excel (Windows) and write
        /// their results into the file, which otherwise leaves them out for
        /// Excel to calculate on opening. Needs --out.
        #[arg(long, requires = "out")]
        calculate: bool,
    },
    /// Render a page of an exported candidate to a PNG image.
    ///
    /// Render a page of an exported candidate to a PNG image, to look at a
    /// place export did not render before apply: an Excel sheet or range, a
    /// Word or PDF page, or a PowerPoint slide. Needs Windows and desktop
    /// Office (Excel; Word or PowerPoint for their documents); PDF pages are
    /// rendered by Windows.
    Render {
        /// Document ID: the path of the original below the folder of originals.
        document: String,
        /// The exported file, beside its .report.json.
        #[arg(long)]
        candidate: PathBuf,
        /// New PNG file to write.
        #[arg(long)]
        out: PathBuf,
        /// Excel worksheet to render.
        #[arg(long)]
        sheet: Option<String>,
        /// Excel A1 range; the sheet's used range when omitted.
        #[arg(long)]
        range: Option<String>,
        /// Excel rows to draw alone, such as "14, 27-28" (at most 200): the
        /// rows between them are hidden in the image, and the heading rows of
        /// the tables they are in are drawn above them (heading_rows in the
        /// reply; rows under no heading are in rows_without_heading), from
        /// column A to the right of the sheet's cells (at most 30 columns).
        #[arg(long, conflicts_with = "range")]
        rows: Option<String>,
        /// Page of a Word or PDF document, or slide of a presentation in the
        /// candidate's order, from 1.
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// Seconds to wait for Office.
        #[arg(long, default_value_t = 120)]
        timeout: u64,
    },
    /// List or take back the pending operations of a document.
    Operations {
        #[command(subcommand)]
        command: OperationCommand,
    },
    /// List the commands that changed the project, newest first.
    ///
    /// List the commands that changed the project, newest first, as the
    /// operation log (.arp/log) records them: when each ended, the command
    /// line, the documents it named (document, and other_documents, such as
    /// the ID move gave), who it was run for (--reviewer, --actor,
    /// --approved-by, the actor of the file the command was given or the
    /// reviewer of the export applied, or the ARP4_ACTOR environment
    /// variable), the session it
    /// belongs to and how it ended (done; refused, with a code; failed, with
    /// any other error; or interrupted, its process killed before it could
    /// tell, the time then being that it began). Every record has
    /// a session: the one the caller gave in ARP4_SESSION, or one the CLI
    /// issued and continues while commands follow each other within 30
    /// minutes; --session keeps one session's records. The values of options
    /// that carry text (--text, --formula and the like) are recorded as a
    /// length and a digest. Reading commands and --dry-run are not recorded.
    /// The spec commands that change a structure interpretation, a workflow
    /// run (with the run they resumed) or the registry are recorded too.
    /// --outcome keeps the records that ended so, --since those from a time
    /// on, and --summary counts what is kept instead of listing it: `documents
    /// log --since 2026-12-10 --summary` is what a check for trouble reads.
    /// A line of the log that is no record, as one cut short, is listed under
    /// failed.
    /// Changes nothing.
    Log {
        /// Document or folder ID: the records of the commands that named it, a
        /// document below it or a folder it is in; every record when left out.
        document: Option<String>,
        /// Only the records that ended so; may be repeated.
        #[arg(long, value_parser = ["done", "refused", "failed", "interrupted"])]
        outcome: Vec<String>,
        /// Only the records of this session, as a record's `session` gives it.
        #[arg(long)]
        session: Option<String>,
        /// Only the records that ended at this time or later: a UTC date
        /// (2026-12-10) or date and time (2026-12-10T06:19:44Z).
        #[arg(long, value_parser = log_since)]
        since: Option<String>,
        /// Count the records kept, by outcome, by the code of each refusal,
        /// by actor and by session, instead of listing them.
        #[arg(long)]
        summary: bool,
    },
    /// Check the state of documents and proposals, and what keeps each from
    /// its next step.
    ///
    /// Check documents and proposals as edits leave them: their state, and the
    /// blockers or error keeping each from the next step. --include-hashes
    /// adds the content hash and the original's SHA-256 that value edits are
    /// based on.
    Check {
        /// Document or folder ID; every document and proposal when left out.
        document: Option<String>,
        /// Check the proposal of the document instead.
        #[arg(long, requires = "document")]
        proposal: bool,
        /// Only the adopted document, when it has a proposal too; both are
        /// listed without --proposal or --adopted.
        #[arg(long, requires = "document", conflicts_with = "proposal")]
        adopted: bool,
        /// Fail unless the documents are reviewed.
        #[arg(long)]
        require_reviewed: bool,
    },
    /// The state of documents and proposals, like check.
    Status {
        /// Document or folder ID; every document and proposal when left out.
        document: Option<String>,
        /// The state of the proposal of the document instead.
        #[arg(long, requires = "document")]
        proposal: bool,
        /// Only the adopted document, when it has a proposal too; both are
        /// listed without --proposal or --adopted.
        #[arg(long, requires = "document", conflicts_with = "proposal")]
        adopted: bool,
    },
}

/// A time `--since` takes: a UTC date, or a date and time as `at` gives it.
pub(crate) fn log_since(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let shaped = |pattern: &str| {
        bytes.len() == pattern.len()
            && bytes
                .iter()
                .zip(pattern.bytes())
                .all(|(byte, shape)| match shape {
                    b'0' => byte.is_ascii_digit(),
                    other => *byte == other,
                })
    };
    let number = |at: std::ops::Range<usize>| text[at].parse::<u32>().unwrap_or(u32::MAX);
    let is_date = || {
        let (year, month, day) = (number(0..4), number(5..7), number(8..10));
        let days = match month {
            2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => 0,
        };
        (1..=days).contains(&day)
    };
    let is_time = || number(11..13) < 24 && number(14..16) < 60 && number(17..19) < 60;
    if (shaped("0000-00-00") && is_date())
        || (shaped("0000-00-00T00:00:00Z") && is_date() && is_time())
    {
        Ok(text.to_owned())
    } else {
        Err(format!(
            "{text} is not a UTC date (2026-12-10) or date and time (2026-12-10T06:19:44Z)"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// clap checks a command's definition only when it is built in a debug
    /// build: conflicting names, a `requires` naming no argument, a default
    /// outside its possible values. The checks run for every subcommand,
    /// including those `command` adds or changes after the derive.
    #[test]
    fn the_command_line_definition_is_consistent() {
        command().debug_assert();
    }

    #[test]
    fn the_commands_that_take_one_of_the_two_documents_are_found_by_their_words() {
        let takers = takers();
        for taken in [
            "documents operations remove --adopted",
            "documents rows insert --proposal",
            "spec structure read --adopted",
        ] {
            assert!(takers.contains(taken), "{taken}");
        }
        assert!(!takers.contains("documents export --adopted"));
    }

    /// A name no record can hold is refused before the command changes
    /// anything, wherever one is taken.
    #[test]
    fn a_blank_name_is_refused_on_the_command_line() {
        for (words, option) in [
            ("documents review a.xlsx", "--reviewer"),
            (
                "documents rows delete a.xlsx --sheet S --from 2 --reason r --export",
                "--reviewer",
            ),
            ("documents apply a.xlsx --reason r", "--reviewer"),
            ("documents move a.xlsx b.xlsx --reason r", "--actor"),
            (
                "documents supersede a.xlsx --by b.xlsx --reason r",
                "--actor",
            ),
            ("documents unprotect docs", "--approved-by"),
            ("documents convert docs", "--approved-by"),
            ("documents approve a.xlsx", "--approved-by"),
            (
                "documents record a.xlsx --actor a --prompt p.txt",
                "--model",
            ),
            (
                "spec structure review a.xlsx --decision accepted --reason r",
                "--actor",
            ),
            ("spec workflow submit --task t --reply r.json", "--actor"),
        ] {
            let parse = |value: &str| {
                let words = words.split(' ').chain([option, value]);
                command().try_get_matches_from(std::iter::once("arp4").chain(words))
            };
            assert!(
                parse("佐藤").is_ok(),
                "{words}: {}",
                parse("佐藤").unwrap_err()
            );
            let matches = parse(" 佐藤 ").unwrap();
            let mut deepest = &matches;
            while let Some((_, sub)) = deepest.subcommand() {
                deepest = sub;
            }
            let id = option[2..].replace('-', "_");
            assert_eq!(deepest.get_one::<String>(&id).unwrap(), "佐藤", "{words}");
            for blank in ["", " \u{3000}"] {
                let error = parse(blank).expect_err(words);
                assert_eq!(
                    error.kind(),
                    clap::error::ErrorKind::ValueValidation,
                    "{words}"
                );
                assert!(error.to_string().contains(option), "{words}: {error}");
            }
        }
    }

    #[test]
    fn log_since_takes_a_date_or_a_utc_date_and_time() {
        for text in ["2026-12-10", "2028-02-29", "2026-12-10T06:19:44Z"] {
            assert_eq!(log_since(text).unwrap(), text);
        }
        for text in [
            "",
            "2026-12-1",
            "2026/12/10",
            "2026-12-10T06:19:44",
            "2026-12-10T06:19:44+09:00",
            "2026-12-10 06:19:44Z",
            "2026-12-10t06:19:44z",
            "２０２６-12-10",
            // As shaped, but no time: nothing would have ended since.
            "2026-13-01",
            "2026-00-10",
            "2026-02-29",
            "2026-04-31",
            "2026-12-00",
            "2026-12-10T24:00:00Z",
            "2026-12-10T06:60:00Z",
            "2026-12-10T06:19:60Z",
        ] {
            let error = log_since(text).unwrap_err();
            assert!(error.starts_with(text), "{text}: {error}");
        }
    }

    #[test]
    fn schema_kind_names_the_contracts_when_it_refuses_one() {
        let schemas = arp4_cli::schemas();
        let known = schemas.as_object().unwrap().keys().next().unwrap().clone();
        assert_eq!(schema_kind(&known).unwrap(), known);
        let error = schema_kind("no-such-contract").unwrap_err();
        assert!(
            error.starts_with("unknown contract no-such-contract;"),
            "{error}"
        );
        assert!(error.contains(&known), "{error}");
    }
}
