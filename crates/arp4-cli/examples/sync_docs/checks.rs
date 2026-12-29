//! What the handwritten documents say that no generator can write, checked
//! against the program: the commands and names they mention, the anchors they
//! link to, the examples they show, and the lists they explain entry by
//! entry. A document that fails is corrected by a person, as the meaning of a
//! new entry is.
use super::{Tree, code_spans, from_root, source::Source};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

/// The names in the documents that are none of the program: of another
/// program, of a folder, or made up for an example.
const OTHER_NAMES: [&str; 4] = [
    // A feature of the serde_json crate, told as one not to turn on.
    "preserve_order",
    // The words a reader searches for, in the search manual.
    "user_id",
    // `more_` and a list's name, put together by the program.
    "more_deleted",
    // The folder of the samples that stay out of Git.
    "test_data",
];

/// The files of a project a person writes, and the contract each is read by.
const PROJECT_FILES: [(&str, &str); 3] = [
    (".arp/config.yml", "project-config"),
    (".arp/local.yml", "project-local-config"),
    (".arp/ocr-words.yml", "ocr-words"),
];

/// A handwritten document and its text.
pub struct Document {
    pub file: String,
    pub text: String,
}

impl Document {
    pub fn read(root: &Path, path: &PathBuf) -> Result<Self> {
        Ok(Self {
            file: from_root(root, path),
            text: fs::read_to_string(path)?.replace("\r\n", "\n"),
        })
    }
}

/// The names written as code (`snake_case`) that neither the program nor its
/// contracts have, as a member renamed leaves them.
pub fn unknown_names(
    documents: &[Document],
    source: &Source,
    contracts: &str,
) -> Result<Vec<String>> {
    // Not a part of a path, a file name or an ID with hyphens.
    let name = Regex::new(r"(^|[^\w./\\-])([a-z][a-z0-9]*(?:_[a-z0-9]+)+)($|[^\w.-]|\.[^a-z])")?;
    let Some(known) = source.words()? else {
        return Ok(Vec::new());
    };
    let contract = Regex::new(r"[A-Za-z_][A-Za-z0-9_]*")?;
    let contract: BTreeSet<&str> = contract
        .find_iter(contracts)
        .map(|found| found.as_str())
        .collect();
    let mut wrong = BTreeSet::new();
    for document in documents {
        for span in code_spans(&document.text) {
            for found in name.captures_iter(&span) {
                let name = &found[2];
                if !known.contains(name) && !contract.contains(name) && !OTHER_NAMES.contains(&name)
                {
                    wrong.insert(format!(
                        "{}: `{name}` is no name of the program",
                        document.file
                    ));
                }
            }
        }
    }
    Ok(wrong.into_iter().collect())
}

/// The anchor GitHub gives a heading.
fn anchor(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// The links to a heading no document has. Links to files the tree lacks are
/// refused by `package_source`.
pub fn broken_anchors(root: &Path, documents: &[Document]) -> Result<Vec<String>> {
    let link = Regex::new(r"\]\(([^)#\s]*)#([^)\s]+)\)")?;
    let mut headings: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    let mut wrong = Vec::new();
    for document in documents {
        let of = root.join(&document.file);
        for found in link.captures_iter(&document.text) {
            if found[1].contains("://") {
                continue;
            }
            let target = if found[1].is_empty() {
                of.clone()
            } else {
                of.parent().unwrap().join(&found[1])
            };
            if target.extension().is_none_or(|e| e != "md") || !target.is_file() {
                continue;
            }
            if !headings.contains_key(&target) {
                let text = fs::read_to_string(&target)?;
                let held = text
                    .lines()
                    .filter(|line| line.starts_with('#'))
                    .map(|line| anchor(line.trim_start_matches('#')))
                    .collect();
                headings.insert(target.clone(), held);
            }
            if !headings[&target].contains(&found[2]) {
                wrong.push(format!(
                    "{}: no heading #{} in {}",
                    document.file,
                    &found[2],
                    if found[1].is_empty() { "it" } else { &found[1] }
                ));
            }
        }
    }
    Ok(wrong)
}

/// The examples that the contracts or the commands refuse: YAML that is not
/// read, the files of `.arp` a block begins by naming, the operations of
/// mappings.yml, the steps of a plan, and the calls of `run` in a script.
pub fn refused_examples(documents: &[Document], tree: &Tree) -> Result<Vec<String>> {
    let call = Regex::new(r#"\brun\("([a-z -]+)"((?:, *[a-z_]+=[^,()]+)*)\)"#)?;
    let option = Regex::new(r", *([a-z_]+)=")?;
    let mut wrong = Vec::new();
    for document in documents {
        for block in yaml_blocks(&document.text) {
            let value = match arp4_cli::data::parse(&block, false) {
                Ok(value) => value,
                Err(error) => {
                    let begins = block.lines().next().unwrap_or_default();
                    wrong.push(format!(
                        "{}: the YAML beginning `{begins}` is not read: {error:#}",
                        document.file
                    ));
                    continue;
                }
            };
            if let Some((_, contract)) = PROJECT_FILES
                .iter()
                .find(|(file, _)| block.lines().next().is_some_and(|line| line.contains(file)))
            {
                // An example shows the settings it is about.
                let mut example = value.clone();
                let given = arp4_cli::schemas();
                for (name, usual) in [("schema_version", "1"), ("sources", "docs")] {
                    let required = given[contract]["required"].as_array();
                    if required.is_some_and(|all| all.iter().any(|one| one == name))
                        && example.get(name).is_none()
                    {
                        example[name] = serde_json::json!(usual);
                    }
                }
                if let Err(error) = arp4_cli::data::validate(contract, &example) {
                    wrong.push(format!(
                        "{}: an example of {contract}: {error:#}",
                        document.file
                    ));
                }
            }
            for (key, contract) in [("operations", "mappings"), ("steps", "edit-steps")] {
                if value.get(key).is_none_or(|list| !list.is_array()) {
                    continue;
                }
                let example = if key == "operations" {
                    serde_json::json!({"schema_version": "1", key: value[key]})
                } else {
                    value.clone()
                };
                if let Err(error) = arp4_cli::data::validate(contract, &example) {
                    wrong.push(format!("{}: an example of {key}: {error:#}", document.file));
                }
            }
        }
        for found in call.captures_iter(&document.text) {
            let path = format!("documents {}", &found[1]);
            let Some((options, _)) = tree.get(&path) else {
                wrong.push(format!("{}: {} runs no command", document.file, &found[0]));
                continue;
            };
            for given in option.captures_iter(&found[2]) {
                // `from_` is --from: from is a word of Python.
                let given_as = given[1].strip_suffix('_').unwrap_or(&given[1]);
                if !options.contains(&given_as.replace('_', "-")) {
                    wrong.push(format!(
                        "{}: `{path}` takes no {}: {}",
                        document.file, &given[1], &found[0]
                    ));
                }
            }
        }
    }
    Ok(wrong)
}

fn yaml_blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut block: Option<Vec<&str>> = None;
    for line in text.lines() {
        match &mut block {
            Some(_) if line.trim() == "```" => {
                blocks.push(block.take().unwrap().join("\n"));
            }
            Some(lines) => lines.push(line),
            None if line.trim() == "```yaml" => block = Some(Vec::new()),
            None => {}
        }
    }
    blocks
}

/// The entries of the program's lists that the section explaining them one by
/// one leaves out, or names though the program has them no more.
pub fn unexplained(documents: &[Document], source: &Source) -> Result<Vec<String>> {
    const CLI: &str = "docs/reference/cli.md";
    let raised = source.codes()?;
    let raised_in = |file: &str| -> Vec<String> {
        raised
            .iter()
            .filter(|(_, files)| files.contains(file))
            .map(|(code, _)| code.clone())
            .collect()
    };
    let mut wrong = Vec::new();
    let mut explained = |file: &str, from: &str, to: &str, entries: Vec<String>| -> Result<()> {
        ensure!(!entries.is_empty(), "nothing to explain from {from}");
        let document = documents
            .iter()
            .find(|document| document.file == file)
            .with_context(|| format!("{file} is not read"))?;
        let section = document
            .text
            .split_once(from)
            .and_then(|(_, rest)| rest.split_once(to))
            .with_context(|| format!("{file} has no part from {from} to {to}"))?
            .0;
        for entry in entries {
            if !section.contains(&format!("`{entry}`"))
                && !section.contains(&format!("| {entry} |"))
            {
                wrong.push(format!(
                    "{file}: `{entry}` is not explained after \"{}\"",
                    from.trim()
                ));
            }
        }
        Ok(())
    };
    explained(
        CLI,
        "\n## 行・列の構造変更\n",
        "\n## 行の移動\n",
        raised_in("documents/sheet_edit.rs"),
    )?;
    explained(
        CLI,
        "\n## 値の編集\n",
        "\n## 書式の変更\n",
        raised_in("documents/value_edit.rs"),
    )?;
    explained(
        CLI,
        "\n## スライドの追加・削除\n",
        "\n## 作業状態\n",
        raised_in("documents/slide_edit.rs"),
    )?;
    explained(
        CLI,
        "\n## 書式の変更\n",
        "\n## 手順書による一括編集\n",
        source.texts("documents/option_values.rs", "EDGES")?,
    )?;
    explained(
        CLI,
        "\n| export（outあり） |",
        "\n| apply |",
        source.firsts("documents/export.rs", "FORM_REMEDIES")?,
    )?;
    let mut states = source.between(
        "documents/inspection.rs",
        "let state = if !blockers.is_empty()",
        "};",
    )?;
    states.extend(["not_imported".to_owned(), "invalid".to_owned()]);
    explained(
        CLI,
        "\n## 作業状態\n",
        "\n`check --require-reviewed`",
        states.clone(),
    )?;
    explained(
        "surface/skills/arp4-edit/references/writeback.md",
        "`form_differences` に並べる",
        "\n- 利用者がその違いを求めたとき",
        source.firsts("documents/export.rs", "FORM_REMEDIES")?,
    )?;
    explained(
        "docs/guides/documents.md",
        "\n応答の `left_out` は",
        "\n## ",
        source.matches_below("transform/", r#"\.add\(\s*"([a-z_]+)","#)?,
    )?;
    explained(
        "docs/guides/documents.md",
        "`documents link-check` は",
        "を返します",
        source.found(
            "documents/link_check.rs",
            "let state = match target(",
            "item[\"state\"] =",
            r#"(?:=> |^\s+|\{ )"([a-z_]+)"\s*(?:,|\}|$)"#,
        )?,
    )?;
    explained(
        "docs/guides/semantic-workflow.md",
        "\n## 修正で解消できない指摘\n",
        "\n## ",
        source.matches_below("workflow/", r#"\bescalate\("([a-z_]+)"\)"#)?,
    )?;
    explained(
        "docs/reference/specifications.md",
        "\n`semantics` は ",
        "\n判定は check のたびに",
        [
            source.variants("specification_quantities.rs", "QuantityExemption")?,
            values_of(
                &arp4_cli::specifications::schema(),
                "/$defs/value/oneOf/0/properties/semantics/enum",
            )?,
        ]
        .concat(),
    )?;
    const STRUCTURE: &str = "docs/guides/document-structure.md";
    let config = arp4_cli::schema("project-config").context("project-config contract")?;
    explained(
        STRUCTURE,
        "\nocr_engine: auto",
        "\n## ",
        values_of(&config, "/properties/ocr_engine/enum")?,
    )?;
    let extraction = arp4_cli::schema("extraction").context("extraction contract")?;
    let kinds = values_of(
        &extraction,
        "/properties/assets/items/properties/picture/properties/kind/enum",
    )?;
    let guide = documents
        .iter()
        .find(|document| document.file == STRUCTURE)
        .context("document-structure.md is not read")?;
    let told = guide
        .text
        .lines()
        .find(|line| line.starts_with("| `kind` |"))
        .context("no row of the kinds of a picture")?;
    for kind in kinds {
        if !told.contains(&format!("{kind}（")) {
            wrong.push(format!("{STRUCTURE}: a picture of {kind} is not explained"));
        }
    }
    let functions = source.fields("script.rs", "FUNCTIONS", "name")?;
    let script = documents
        .iter()
        .find(|document| document.file.ends_with("references/script-edits.md"))
        .context("script-edits.md is not read")?;
    for function in functions {
        if !script.text.contains(&format!("`{function}(")) {
            wrong.push(format!("{}: `{function}()` is not explained", script.file));
        }
    }
    // The states of the table that the program no longer gives.
    let cli = &documents.iter().find(|d| d.file == CLI).unwrap().text;
    let table = cli
        .split_once("| check/statusのstate |")
        .context("states")?
        .1;
    for row in table
        .lines()
        .skip(2)
        .take_while(|line| line.starts_with('|'))
    {
        let state = row.split('|').nth(1).unwrap_or_default().trim();
        if !states.iter().any(|given| given == state) {
            wrong.push(format!("{CLI}: check and status give no state {state}"));
        }
    }
    Ok(wrong)
}

fn values_of(contract: &serde_json::Value, pointer: &str) -> Result<Vec<String>> {
    let values = contract
        .pointer(pointer)
        .with_context(|| format!("no {pointer} in the contract"))?;
    Ok(serde_json::from_value(values.clone())?)
}

/// The contracts of the documents neither the program nor a test of what it
/// answers names: those of a format it no longer reads or writes, which the
/// reference would still publish.
pub fn unused_contracts(names: &[&str], source: &Source) -> Vec<String> {
    let unused = names.iter().filter(|name| !source.writes(name));
    unused
        .map(|name| {
            format!(
                "contracts/: nothing in the program reads or writes the contract {name}; delete it"
            )
        })
        .collect()
}

/// The options and arguments the help and the reference show without a word
/// on what they take.
pub fn undescribed(command: &clap::Command) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut pending = vec![(command, String::new())];
    while let Some((command, path)) = pending.pop() {
        for argument in command.get_arguments() {
            if !argument.is_hide_set()
                && argument.get_help().is_none()
                && argument.get_long_help().is_none()
            {
                wrong.push(format!(
                    "cli.rs: {argument} of `{}` has no description: say what it takes, with its unit or form, in a comment `///` over it",
                    path.trim_start()
                ));
            }
        }
        for child in command.get_subcommands() {
            if !child.is_hide_set() && child.get_name() != "help" {
                if child.get_about().is_none() && child.get_long_about().is_none() {
                    wrong.push(format!(
                        "cli.rs: `{}` has no description: say what it does in a comment `///` over it",
                        format!("{path} {}", child.get_name()).trim_start()
                    ));
                }
                pending.push((child, format!("{path} {}", child.get_name())));
            }
        }
    }
    wrong.sort();
    wrong
}

/// What a document for developing ARP is to name one by one and does not:
/// the modules of the program, the files of `build/`, what a source
/// distribution leaves out, the evaluation cases, and the tests that need
/// Office in the script that runs them. A source distribution has none of
/// these documents.
pub fn unnamed(root: &Path, source: &Source) -> Result<Vec<String>> {
    let mut wrong = Vec::new();
    let mut named = |file: &str, entries: Vec<String>, what: &str| -> Result<()> {
        let path = root.join(file);
        if !path.is_file() {
            return Ok(());
        }
        ensure!(!entries.is_empty(), "no {what} to name in {file}");
        let text = fs::read_to_string(path)?;
        for entry in entries {
            if !names(&text, &entry) {
                wrong.push(format!("{file}: does not name {what} {entry}"));
            }
        }
        Ok(())
    };
    named(
        "docs/development/rust-architecture.md",
        source.modules(),
        "the module",
    )?;
    let tools = root.join("build");
    if tools.is_dir() {
        let mut entries = Vec::new();
        for entry in fs::read_dir(tools)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            // What Python leaves, and the page itself.
            if name != "README.md" && name != "__pycache__" && !name.ends_with(".log") {
                entries.push(name);
            }
        }
        entries.sort();
        named("build/README.md", entries, "the script")?;
    }
    let package = root.join("crates/arp4-cli/examples/package_source.rs");
    let excluded = fs::read_to_string(package)?.replace("\r\n", "\n");
    let excluded = excluded
        .split_once("const EXCLUDED: &[&str] = &[")
        .and_then(|(_, rest)| rest.split_once("\n];"))
        .context("package_source.rs has no EXCLUDED")?
        .0;
    let entry = Regex::new(r#"(?m)^    "([^"]+?)/?","#)?;
    named(
        "docs/development/source-distribution.md",
        entry
            .captures_iter(excluded)
            .map(|found| found[1].to_owned())
            .collect(),
        "what the distribution leaves out,",
    )?;
    let mut cases = Vec::new();
    for case in fs::read_dir(root.join("evals/weak-model/cases"))? {
        let case = case?;
        if case.path().join("case.toml").is_file() {
            cases.push(case.file_name().to_string_lossy().into_owned());
        }
    }
    cases.sort();
    named("docs/development/evaluation.md", cases, "the case")?;

    let script = root.join("build/test_native_office.ps1");
    let tests = root.join("crates/arp4-cli/tests");
    if script.is_file() && tests.is_dir() {
        let script = fs::read_to_string(script)?;
        let ignored = Regex::new(r"#\[ignore[^\]]*\]\s*fn (native_[a-z0-9_]+)")?;
        for path in super::files_below(&tests, "rs")? {
            for found in ignored.captures_iter(&fs::read_to_string(&path)?) {
                if !script.contains(&format!("'{}'", &found[1])) {
                    wrong.push(format!(
                        "build/test_native_office.ps1: does not run {}",
                        &found[1]
                    ));
                }
            }
        }
    }
    Ok(wrong)
}

/// Whether `text` names `entry`: as a word of its own, or by the start it
/// shares with others (`versions-*`).
fn names(text: &str, entry: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    text.match_indices(entry)
        .any(|(at, _)| !text[..at].ends_with(word) && !text[at + entry.len()..].starts_with(word))
        || entry
            .match_indices('-')
            .any(|(at, _)| text.contains(&format!("`{}*`", &entry[..=at])))
}

/// The text of every contract, for the check of names.
pub fn contracts(root: &Path) -> Result<String> {
    let mut text = String::new();
    for entry in fs::read_dir(root.join("contracts"))? {
        text.push_str(&fs::read_to_string(entry?.path())?);
    }
    Ok(text)
}

/// The handwritten documents that explain each code, by the code.
pub fn explaining<'a>(
    documents: &'a [Document],
    codes: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<&'a str>> {
    let mut found: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for document in documents {
        let spans: BTreeSet<String> = code_spans(&document.text).into_iter().collect();
        for code in codes.keys() {
            // Alone, or as a member of an answer: `state: invalid`.
            if spans.contains(code) || spans.contains(&format!("code: {code}")) {
                found
                    .entry(code.clone())
                    .or_default()
                    .insert(document.file.as_str());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(text: &str) -> [Document; 1] {
        [Document {
            file: "docs/a.md".into(),
            text: text.into(),
        }]
    }

    #[test]
    fn a_renamed_member_is_found_and_a_path_is_not() {
        let source = Source::of(&[("a.rs", "fn f() { json!({\"new_name\": 1}) }")]);
        let found = |text: &str| unknown_names(&document(text), &source, "from_contract").unwrap();
        assert!(found("`new_name` と `from_contract` と old_name").is_empty());
        assert!(found("`docs/old_name.md`、`old_name.py`").is_empty());
        assert_eq!(found("`error.x`・`old_name`").len(), 1);
    }

    #[test]
    fn an_option_without_a_description_is_found() {
        let mut command = clap::Command::new("arp4").subcommand(
            clap::Command::new("doctor")
                .arg(clap::Arg::new("told").long("told").help("Told"))
                .arg(clap::Arg::new("left").long("left")),
        );
        command.build();
        let found = undescribed(&command);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("--left") && found[0].contains("`doctor`"));
        assert!(
            found[1].contains("`doctor` has no description"),
            "{found:?}"
        );
    }

    #[test]
    fn a_contract_nothing_in_the_program_names_is_found() {
        let source = Source::of(&[("a.rs", "fn f() { read(path, Some(\"review\")) }")]);
        let found = unused_contracts(&["review", "old"], &source);
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("contract old"), "{found:?}");
    }

    #[test]
    fn an_anchor_is_that_of_a_heading() {
        assert_eq!(anchor(" 永続IDの採番"), "永続idの採番");
        assert_eq!(anchor("`a` と b-c（d）"), "a-と-b-cd");
    }

    #[test]
    fn an_example_with_an_option_the_command_lacks_is_refused() {
        let options = BTreeSet::from(["range".to_owned(), "bold".to_owned()]);
        let tree = Tree::from([("documents format".to_owned(), (options, false))]);
        let refused = |text: &str| refused_examples(&document(text), &tree).unwrap().len();
        assert_eq!(refused(r#"`run("format", range="A1:B2", bold=True)`"#), 0);
        assert_eq!(refused(r#"`run("format", cells="A1:B2", bold=True)`"#), 1);
        assert_eq!(refused(r#"`run("formats", range="A1")`"#), 1);
    }

    #[test]
    fn an_entry_is_named_by_itself_or_by_the_start_it_shares() {
        assert!(names("`view` は", "view"));
        assert!(names("crates の `view.rs`", "view"));
        assert!(!names("`preview`・`view_model`", "view"));
        assert!(names("`versions-*` は", "versions-ask-current"));
        assert!(!names("`versions-*` は", "history-ask"));
    }

    #[test]
    fn a_setting_the_program_does_not_read_is_found() {
        let refused = |text: &str| {
            let text = format!("```yaml\n{text}\n```");
            refused_examples(&document(&text), &Tree::new()).unwrap()
        };
        assert!(refused("# .arp/config.yml\n# usual: reviewer\napply_approval: person").is_empty());
        let beside = refused("# .arp/config.yml\napply_approval: person   # usual: reviewer");
        assert!(beside[0].contains("line of its own"), "{beside:?}");
        assert_eq!(
            refused("# .arp/config.yml\napply_approval: anyone").len(),
            1
        );
        assert_eq!(refused("# .arp/local.yml\nsources: docs").len(), 1);
    }

    #[test]
    fn an_operation_the_contract_refuses_is_found() {
        let refused = |text: &str| {
            refused_examples(&document(&format!("```yaml\n{text}\n```\n")), &Tree::new())
                .unwrap()
                .len()
        };
        let operation = "{id: a, kind: delete_slide, slide: slide-3, reason: x}";
        assert_eq!(refused(&format!("operations:\n  - {operation}")), 0);
        assert_eq!(
            refused("operations:\n  - {id: a, kind: delete_slides, slide: slide-3, reason: x}"),
            1
        );
        assert_eq!(refused("sources: docs"), 0);
    }
}
