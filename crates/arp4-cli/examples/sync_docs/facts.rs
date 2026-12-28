//! What the handwritten documents restate of the program, kept in step with
//! it: tables between markers, and values within a sentence. The tables and
//! the lists of commands are put together here, the values in values.rs.
//!
//! A value is found by the words around it, so the sentence stays plain in
//! the document and in the skill given to users. The words of a sentence
//! rewritten no longer match, which fails the generation: change the words
//! with the sentence, or take the entry out with the value.
use super::{Tree, cell, separated, source::Source};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write, fs, path::Path};

/// The documents a source distribution leaves out, as package_source tells.
const NOT_DISTRIBUTED: [&str; 4] = [
    "AGENTS.md",
    "build/",
    "docs/development/",
    "evals/search-quality/",
];

/// The documents being brought in step: those generated before, or read from
/// the tree when first changed.
pub struct Documents<'a> {
    pub root: &'a Path,
    pub files: &'a mut BTreeMap<String, String>,
    /// The values whose sentence was not found, told together.
    pub problems: Vec<String>,
}

impl Documents<'_> {
    fn text(&mut self, file: &str) -> Result<&mut String> {
        if !self.files.contains_key(file) {
            let text = fs::read_to_string(self.root.join(file)).with_context(|| file.to_owned())?;
            self.files
                .insert(file.to_owned(), text.replace("\r\n", "\n"));
        }
        Ok(self.files.get_mut(file).unwrap())
    }

    /// Whether the tree has `file`: a source distribution leaves some out.
    fn has(&self, file: &str) -> bool {
        !NOT_DISTRIBUTED
            .iter()
            .any(|folder| file.starts_with(folder))
            || self.root.join(file).is_file()
    }

    /// Writes `content` between the markers of the region `name` of `file`.
    pub fn region(&mut self, file: &str, name: &str, content: &str) -> Result<()> {
        if !self.has(file) {
            return Ok(());
        }
        let start = format!("<!-- generated:{name}:start -->\n");
        let end = format!("<!-- generated:{name}:end -->");
        within(
            self.text(file)?,
            &start,
            &end,
            &format!("\n{}\n\n", content.trim_end()),
        )
        .with_context(|| format!("the generated region {name} of {file}"))
    }

    /// Writes `value` at each of `places`: a file, and the words before and
    /// after the value in it.
    pub fn put(&mut self, value: &str, places: &[(&str, &str, &str)]) -> Result<()> {
        for (file, before, after) in places {
            if self.has(file) {
                self.value(file, before, after, value)?;
            }
        }
        Ok(())
    }

    /// Writes `value` between the words `before` and `after` of `file`.
    fn value(&mut self, file: &str, before: &str, after: &str, value: &str) -> Result<()> {
        let text = self.text(file)?;
        let at = text.find(before).map(|at| at + before.len());
        let held = at.and_then(|at| text[at..].split(after).next());
        let written = if held.is_some_and(|held| held.contains('\n')) {
            Err(anyhow::anyhow!("no {after} after {before} on its line"))
        } else {
            within(text, before, after, value)
        };
        if let Err(error) = written {
            self.problems.push(format!(
                "{file} restates {value} in a sentence rewritten since (crates/arp4-cli/examples/sync_docs/facts.rs and values.rs): {error:#}"
            ));
        }
        Ok(())
    }
}

/// Puts `value` in place of what stands between `before`, which `text` holds
/// once, and the next `after`.
fn within(text: &mut String, before: &str, after: &str, value: &str) -> Result<()> {
    let count = text.matches(before).count();
    ensure!(count == 1, "expected {before} once, found it {count} times");
    let from = text.find(before).unwrap() + before.len();
    let length = text[from..]
        .find(after)
        .with_context(|| format!("no {after} after {before}"))?;
    text.replace_range(from..from + length, value);
    Ok(())
}

/// `names` as code, with `between` them.
pub fn codes(names: impl IntoIterator<Item = impl std::fmt::Display>, between: &str) -> String {
    names
        .into_iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(between)
}

/// The formats `names` as the extensions of their files.
pub fn extensions(names: &[impl std::fmt::Display]) -> String {
    codes(names.iter().map(|name| format!(".{name}")), " / ")
}

/// Brings the handwritten documents in step with the program.
pub fn update(
    documents: &mut Documents,
    tree: &Tree,
    cli: &clap::Command,
    source: &Source,
) -> Result<()> {
    const CLI: &str = "docs/reference/cli.md";
    documents.region(CLI, "operation-kinds", &operation_kinds(source)?)?;
    documents.region(
        "docs/guides/repository-layout.md",
        "initial-config",
        &format!(
            "```yaml\n# documents init が作成する .arp/config.yml\n{}```",
            serde_saphyr::to_string(&arp4_cli::project::initial_config("docs")?)?
        ),
    )?;
    documents.region("docs/guides/repository-layout.md", "settings", &settings()?)?;

    documents.region(
        "docs/development/requirements-and-design.md",
        "commands",
        &commands(cli),
    )?;

    // The lists of commands, and the formats told by code.
    documents.put(
        &paged_commands(tree, source)?,
        &[(
            CLI,
            "ページに分けて返すのは、次のコマンドである: ",
            "。一覧は",
        )],
    )?;
    documents.put(
        &plan_commands(tree, source)?,
        &[(CLI, "使えるのは `documents` の ", " です。")],
    )?;
    documents.put(
        &codes(rooted_commands(tree), "・"),
        &[(
            "surface/skills/arp4/references/import.md",
            "- `--root` は ",
            " で指定できる。",
        )],
    )?;
    documents.put(
        &extensions(&binary_formats(source)?),
        &[
            (
                "docs/guides/documents.md",
                "書き戻しはエラーにします。バイナリ形式（",
                "、または拡張子だけ",
            ),
            (
                "docs/guides/repository-layout.md",
                "バイナリ形式のOffice文書（",
                "）",
            ),
            (
                "surface/skills/arp4/references/formats.md",
                "書き戻せない。バイナリ形式（",
                "）",
            ),
        ],
    )
}

/// The table of the commands with what each does, a row for each group.
fn commands(cli: &clap::Command) -> String {
    fn rows(out: &mut String, command: &clap::Command, path: &str) {
        let below: Vec<_> = command
            .get_subcommands()
            .filter(|child| !child.is_hide_set() && child.get_name() != "help")
            .collect();
        let (groups, leaves): (Vec<_>, Vec<_>) =
            below.into_iter().partition(|child| child.has_subcommands());
        if !leaves.is_empty() {
            let names = codes(leaves.iter().map(|leaf| leaf.get_name()), "・");
            let group = if path.is_empty() {
                "（直下）".to_owned()
            } else {
                format!("`{path}`")
            };
            out.push_str(&format!("| {group} | {names} |\n"));
        }
        for group in groups {
            let path = format!("{path} {}", group.get_name());
            rows(out, group, path.trim_start());
        }
    }
    let mut out = String::from("| 区分 | コマンド |\n| --- | --- |\n");
    rows(&mut out, cli, "");
    out
}

/// The table of the kinds of operation `mappings.yml` records.
fn operation_kinds(source: &Source) -> Result<String> {
    let mappings = arp4_cli::schema("mappings").context("mappings contract")?;
    let positioned = source.texts("documents/operation_edit.rs", "POSITIONED")?;
    let copied = source.texts("documents/worksheet_edit.rs", "COPIED")?;
    let mut out = String::from(
        "| 種類 | 内容 | 必須 | 任意 | 位置で指定 | 複製に写す |\n| --- | --- | --- | --- | --- | --- |\n",
    );
    let mut listed = Vec::new();
    let kinds = mappings
        .pointer("/properties/operations/items/oneOf")
        .and_then(Value::as_array)
        .context("the operations of the mappings contract")?;
    for kind in kinds {
        let properties = kind["properties"].as_object().context("properties")?;
        let names: Vec<String> = match properties["kind"].get("const") {
            Some(name) => vec![serde_json::from_value(name.clone())?],
            None => serde_json::from_value(properties["kind"]["enum"].clone())?,
        };
        let description = kind["description"]
            .as_str()
            .with_context(|| format!("the contract does not describe the operation {names:?}"))?;
        // Its first sentence: the rest is in the reference of the contract.
        let description = first_sentence(description);
        let required: Vec<&str> = kind["required"]
            .as_array()
            .context("required")?
            .iter()
            .filter_map(Value::as_str)
            // Every operation has these.
            .filter(|name| !["id", "kind", "reason"].contains(name))
            .collect();
        let optional = properties.keys().filter(|name| {
            !["id", "kind", "reason"].contains(&name.as_str()) && !required.contains(&name.as_str())
        });
        let of = |list: &[String]| {
            let held = names.iter().filter(|name| list.contains(name)).count();
            ensure!(
                held == 0 || held == names.len(),
                "the kinds {names:?} differ, so one row cannot tell them"
            );
            Ok(if held > 0 { "○" } else { "" })
        };
        writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} |",
            codes(&names, "<br>"),
            cell(description),
            codes(&required, "・"),
            codes(optional, "・"),
            of(&positioned)?,
            of(&copied)?,
        )?;
        listed.extend(names);
    }
    for name in positioned.iter().chain(&copied) {
        ensure!(
            listed.contains(name),
            "the contract has no operation {name}, which the program names"
        );
    }
    Ok(out)
}

/// `text` up to its first full stop outside parentheses.
fn first_sentence(text: &str) -> &str {
    let mut depth = 0;
    for (at, letter) in text.char_indices() {
        match letter {
            '（' => depth += 1,
            '）' => depth -= 1,
            '。' if depth == 0 => return &text[..at],
            _ => {}
        }
    }
    text
}

/// The table of the settings of `.arp/config.yml`.
fn settings() -> Result<String> {
    fn rows(out: &mut String, schema: &Value, prefix: &str) -> Result<()> {
        for (name, setting) in schema["properties"].as_object().context("settings")? {
            let name = format!("{prefix}{name}");
            if setting.get("properties").is_some() {
                rows(out, setting, &format!("{name}."))?;
                continue;
            }
            let values = if let Some(value) = setting.get("const") {
                codes([value], "")
            } else if let Some(values) = setting["enum"].as_array() {
                codes(values.iter().filter_map(Value::as_str), "・")
            } else {
                let kind = &setting["type"];
                let kinds: Vec<&str> = match kind.as_array() {
                    Some(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
                    None => kind.as_str().into_iter().collect(),
                };
                let value = match kinds.first() {
                    Some(&"array") => "文字列のリスト".to_owned(),
                    Some(&"string") => "文字列".to_owned(),
                    Some(&("integer" | "number")) => {
                        match (setting.get("minimum"), setting.get("maximum")) {
                            (Some(least), Some(most)) => format!("{least}〜{most} の数値"),
                            (Some(least), None) => format!("{least} 以上の数値"),
                            (None, Some(most)) => format!("{most} 以下の数値"),
                            (None, None) => "数値".to_owned(),
                        }
                    }
                    _ => anyhow::bail!("the setting {name} is of the type {kind}"),
                };
                if kinds.contains(&"null") {
                    format!("{value}、または `null`")
                } else {
                    value
                }
            };
            let default = match setting.get("default") {
                Some(Value::String(text)) => format!("`{text}`"),
                Some(value) => format!("`{value}`"),
                None if setting.get("const").is_some() => String::new(),
                None => "`documents init` の `--sources`".to_owned(),
            };
            writeln!(out, "| `{name}` | {values} | {default} |")?;
        }
        Ok(())
    }
    let schema = arp4_cli::schema("project-config").context("project-config contract")?;
    let mut out = String::from("| 設定 | 値 | 既定値 |\n| --- | --- | --- |\n");
    rows(&mut out, &schema, "")?;
    Ok(out)
}

/// The commands whose result comes in pages, as `paged` of arguments.rs
/// tells them.
fn paged_commands(tree: &Tree, source: &Source) -> Result<String> {
    let text = source.body("arguments.rs", "fn paged(")?;
    let variant = Regex::new(
        r"\b(Spec|Workflow|Document|Operation)Command::([A-Za-z]+)(?:\s*\{\s*(out|pointer): None)?",
    )?;
    let mut listed = Vec::new();
    for found in variant.captures_iter(text) {
        let group = match &found[1] {
            "Spec" => "spec",
            "Workflow" => "spec workflow",
            "Document" => "documents",
            _ => "documents operations",
        };
        let path = format!("{group} {}", separated(&found[2], '-'));
        let (_, holds_commands) = tree
            .get(&path)
            .with_context(|| format!("arguments.rs pages {path}, which is no command"))?;
        if *holds_commands {
            continue;
        }
        let without = found
            .get(3)
            .map(|option| format!("（`--{}` なし）", option.as_str()));
        listed.push(format!("`{path}`{}", without.unwrap_or_default()));
    }
    ensure!(!listed.is_empty(), "paged of arguments.rs names no command");
    Ok(listed.join("、"))
}

/// The commands a plan of `documents edit` runs: those `edit_result` of
/// main.rs takes, and the values.
fn plan_commands(tree: &Tree, source: &Source) -> Result<String> {
    let text = source.body("main.rs", "fn edit_result(")?;
    let variant = Regex::new(r"\bDocumentCommand::([A-Za-z]+)")?;
    let mut listed = Vec::new();
    for found in variant.captures_iter(text) {
        let name = separated(&found[1], '-');
        ensure!(
            tree.contains_key(&format!("documents {name}")),
            "edit_result takes {name}, which is no command"
        );
        listed.push(name);
    }
    ensure!(
        !listed.is_empty(),
        "edit_result of main.rs names no command"
    );
    listed.push("values".to_owned());
    Ok(codes(listed, "・"))
}

/// The shortest names of the commands that take `--root`. `spec workflow`
/// takes it at another place, which the sentence after the list tells.
fn rooted_commands(tree: &Tree) -> Vec<&String> {
    let mut listed: Vec<&String> = Vec::new();
    for (path, (options, _)) in tree {
        if options.contains("root")
            && path != "spec workflow"
            && !path.starts_with("spec workflow ")
            && !listed
                .iter()
                .any(|above| path.starts_with(&format!("{above} ")))
        {
            listed.push(path);
        }
    }
    listed
}

/// The binary Office formats, from the match that names what replaces each.
fn binary_formats(source: &Source) -> Result<Vec<String>> {
    let text = source.body("document_source.rs", "fn binary_office_replacement(")?;
    let format = Regex::new(r#""([a-z]+)""#)?;
    let listed: Vec<String> = format
        .captures_iter(text)
        .map(|found| found[1].to_owned())
        .collect();
    ensure!(
        !listed.is_empty()
            && listed
                .iter()
                .all(|name| arp4_cli::document_source::binary_office_replacement(name).is_some()),
        "binary_office_replacement names {listed:?}, not all of them binary formats"
    );
    Ok(listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn documents(text: &str) -> BTreeMap<String, String> {
        BTreeMap::from([("a.md".to_owned(), text.to_owned())])
    }

    #[test]
    fn a_value_is_replaced_between_its_words_and_the_rest_is_kept() {
        let mut files = documents("一度に10行まで。\n別に10件。\n");
        let mut held = Documents {
            root: Path::new("."),
            files: &mut files,
            problems: Vec::new(),
        };
        held.value("a.md", "一度に", "行まで", "500").unwrap();
        assert_eq!(files["a.md"], "一度に500行まで。\n別に10件。\n");
    }

    #[test]
    fn a_sentence_rewritten_or_repeated_is_refused() {
        for text in [
            "最大10行。\n",
            "一度に\n10行まで\n",
            "一度に10行まで。一度に10行まで。\n",
        ] {
            let mut files = documents(text);
            let mut held = Documents {
                root: Path::new("."),
                files: &mut files,
                problems: Vec::new(),
            };
            held.value("a.md", "一度に", "行まで", "500").unwrap();
            assert_eq!(held.problems.len(), 1);
            assert_eq!(files["a.md"], text);
        }
    }

    #[test]
    fn only_a_file_the_distribution_leaves_out_may_be_missing() {
        let mut files = documents("一度に10行まで。\n");
        let mut held = Documents {
            root: Path::new("no such folder"),
            files: &mut files,
            problems: Vec::new(),
        };
        let development = ("docs/development/a.md", "一度に", "行まで");
        held.put("500", &[("a.md", "一度に", "行まで"), development])
            .unwrap();
        held.region("build/README.md", "x", "新しい").unwrap();
        assert!(held.put("500", &[("docs/guides/a.md", "a", "b")]).is_err());
        assert_eq!(files["a.md"], "一度に500行まで。\n");
    }

    #[test]
    fn a_region_keeps_its_markers() {
        let mut files =
            documents("前\n<!-- generated:x:start -->\n古い\n<!-- generated:x:end -->\n後\n");
        let mut held = Documents {
            root: Path::new("."),
            files: &mut files,
            problems: Vec::new(),
        };
        held.region("a.md", "x", "新しい").unwrap();
        held.region("a.md", "x", "新しい").unwrap();
        assert_eq!(
            files["a.md"],
            "前\n<!-- generated:x:start -->\n\n新しい\n\n<!-- generated:x:end -->\n後\n"
        );
    }

    #[test]
    fn a_description_ends_at_its_sentence_not_within_parentheses() {
        assert_eq!(
            first_sentence("写す（a。bも写す）。次の文"),
            "写す（a。bも写す）"
        );
        assert_eq!(first_sentence("句点なし"), "句点なし");
    }
}
