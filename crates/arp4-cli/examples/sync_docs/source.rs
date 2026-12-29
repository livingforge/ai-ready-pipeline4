//! What the program's own source defines and nothing it exports tells: private
//! constants, the codes of its errors, the states a function gives. Each is
//! read by its name, so that a constant renamed or moved fails the generation
//! instead of leaving an old value in the documents.
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

/// The source files of the program by their path below `crates/arp4-cli/src`,
/// without their tests and comments.
pub struct Source {
    files: BTreeMap<String, String>,
    /// The names of the tests and of the tools beside the program, which the
    /// documents name too; none where the tests are not distributed.
    tools: Option<BTreeSet<String>>,
    /// The program with its tests as they are written; none where the tests
    /// are not distributed.
    whole: Option<String>,
    /// How many tests there are, and how many of them an ordinary run leaves
    /// out.
    tests: Option<(u64, u64)>,
    /// The codes the integration tests see in the answers.
    answered: BTreeSet<String>,
}

/// The file that routes the diagnostics of `spec check` to who repairs them.
const REPAIRS: &str = "specifications/validation.rs";

/// Diagnostics of `spec check`, who repairs them and the fields to repair.
pub type Repair = (Vec<String>, String, Vec<String>);

impl Source {
    pub fn read(root: &Path) -> Result<Self> {
        let folder = root.join("crates/arp4-cli/src");
        let mut files = BTreeMap::new();
        for path in super::files_below(&folder, "rs")? {
            let name = super::from_root(&folder, &path);
            // `documents/search/tests.rs` is a module of tests by itself.
            if name == "tests.rs" || name.ends_with("/tests.rs") {
                continue;
            }
            files.insert(name, program_text(&fs::read_to_string(&path)?));
        }
        let tests = root.join("crates/arp4-cli/tests");
        let answered = answered_codes(&tests)?;
        let (tools, tests, whole) = if tests.is_dir() {
            let function = Regex::new(r"\bfn ([a-z0-9_]+)")?;
            let mut names = BTreeSet::new();
            let (mut count, mut ignored) = (0, 0);
            let mut whole = String::new();
            let examples = root.join("crates/arp4-cli/examples");
            for folder in [folder, tests, examples.clone()] {
                for path in super::files_below(&folder, "rs")? {
                    let text = fs::read_to_string(&path)?;
                    names.extend(function.captures_iter(&text).map(|f| f[1].to_owned()));
                    if folder != examples {
                        let of = |attribute: &str| {
                            text.lines()
                                .filter(|line| line.trim_start().starts_with(attribute))
                                .count() as u64
                        };
                        count += of("#[test]");
                        ignored += of("#[ignore");
                        whole.push_str(&text);
                    }
                    names.extend(path.file_stem().map(|s| s.to_string_lossy().into_owned()));
                }
            }
            for extension in ["py", "ps1"] {
                for path in super::files_below(&root.join("build"), extension)? {
                    names.extend(path.file_stem().map(|s| s.to_string_lossy().into_owned()));
                }
            }
            (Some(names), Some((count, ignored)), Some(whole))
        } else {
            (None, None, None)
        };
        Ok(Self {
            files,
            tools,
            tests,
            whole,
            answered,
        })
    }

    #[cfg(test)]
    pub fn of(files: &[(&str, &str)]) -> Self {
        Self {
            files: files
                .iter()
                .map(|(name, text)| ((*name).to_owned(), program_text(text)))
                .collect(),
            tools: Some(BTreeSet::new()),
            tests: None,
            answered: BTreeSet::new(),
            whole: Some(files.iter().map(|(_, text)| *text).collect()),
        }
    }

    fn file(&self, file: &str) -> Result<&str> {
        self.files
            .get(file)
            .map(String::as_str)
            .with_context(|| format!("no source file {file}"))
    }

    /// Whether the program or a test of it writes `text` as a string of its
    /// own. Without the tests it is not told, and taken to be so.
    pub fn writes(&self, text: &str) -> bool {
        let quoted = format!("\"{text}\"");
        self.whole
            .as_ref()
            .is_none_or(|whole| whole.contains(&quoted))
    }

    /// The modules of the program: those of its root, and the parts of the
    /// workflow. A folder is the module of its files.
    pub fn modules(&self) -> Vec<String> {
        let mut found = BTreeSet::new();
        for file in self.files.keys() {
            let path = file.trim_end_matches(".rs");
            let module = match path.split_once('/') {
                Some(("workflow", part)) if part != "mod" => part.split('/').next().unwrap_or(part),
                Some((folder, _)) => folder,
                // The two entries of the program.
                None if ["lib", "main"].contains(&path) => continue,
                None => path,
            };
            found.insert(module.to_owned());
        }
        found.into_iter().collect()
    }

    /// The initializer of the constant `name` of `file`, which defines it once.
    fn constant(&self, file: &str, name: &str) -> Result<&str> {
        let pattern = Regex::new(&format!(r"\b(?:const|static) {name}: [^=]+=\s*([^;]+);"))?;
        // An array type holds a semicolon, never an equals sign.
        let found: Vec<_> = pattern.captures_iter(self.file(file)?).collect();
        ensure!(
            found.len() == 1,
            "{file} defines the constant {name} {} times; name the one the documents restate",
            found.len()
        );
        Ok(found[0].get(1).unwrap().as_str())
    }

    /// The whole number the constant `name` of `file` holds: a number, or
    /// products and shifts of numbers.
    pub fn number(&self, file: &str, name: &str) -> Result<u64> {
        let text = self.constant(file, name)?;
        evaluated(text).with_context(|| format!("{name} of {file} is no plain number: {text}"))
    }

    /// The numbers written in the constant `name` of `file`, in order and as a
    /// document writes them: `[1.2, 6.0]` gives 1.2 and 6.
    pub fn numbers(&self, file: &str, name: &str) -> Result<Vec<String>> {
        let pattern = Regex::new(r"\b[0-9][0-9_]*(?:\.[0-9]+)?")?;
        let found: Vec<_> = pattern
            .find_iter(self.constant(file, name)?)
            .map(|found| {
                let number = found.as_str().replace('_', "");
                match number.split_once('.') {
                    Some((whole, part)) if part.bytes().all(|digit| digit == b'0') => {
                        whole.to_owned()
                    }
                    _ => number,
                }
            })
            .collect();
        ensure!(!found.is_empty(), "{name} of {file} holds no number");
        Ok(found)
    }

    /// What the first group of `pattern` finds in `file`, each once, in the
    /// order it is found first.
    pub fn matches(&self, file: &str, pattern: &str) -> Result<Vec<String>> {
        once(self.file(file)?, pattern).with_context(|| file.to_owned())
    }

    /// What the first group of `pattern` finds in the files whose path starts
    /// with `start`.
    pub fn matches_below(&self, start: &str, pattern: &str) -> Result<Vec<String>> {
        let texts: Vec<_> = self
            .files
            .iter()
            .filter(|(file, _)| file.starts_with(start))
            .map(|(_, text)| text.as_str())
            .collect();
        once(&texts.join("\n"), pattern).with_context(|| start.to_owned())
    }

    /// What the first group of `pattern` finds between `from`, which `file`
    /// holds once, and the next `to`.
    pub fn found(&self, file: &str, from: &str, to: &str, pattern: &str) -> Result<Vec<String>> {
        once(self.part(file, from, to)?, pattern).with_context(|| format!("{from} of {file}"))
    }

    /// The variants of the enum `name` of `file`, as serde writes them with
    /// underscores.
    pub fn variants(&self, file: &str, name: &str) -> Result<Vec<String>> {
        let found = self.found(
            file,
            &format!("enum {name} {{"),
            "\n}",
            r"(?m)^    ([A-Z][A-Za-z]*)\b",
        )?;
        Ok(found
            .iter()
            .map(|name| super::separated(name, '_'))
            .collect())
    }

    /// How many tests there are, and how many of them an ordinary run leaves
    /// out; none where the tests are not distributed.
    pub fn tests(&self) -> Option<(u64, u64)> {
        self.tests
    }

    /// The texts the constant `name` of `file` lists.
    pub fn texts(&self, file: &str, name: &str) -> Result<Vec<String>> {
        let found = texts_in(self.constant(file, name)?);
        ensure!(!found.is_empty(), "{name} of {file} lists no text");
        Ok(found)
    }

    /// The first of each pair the constant `name` of `file` lists.
    pub fn firsts(&self, file: &str, name: &str) -> Result<Vec<String>> {
        let pattern = Regex::new(r#"\(\s*"([^"]+)"\s*,"#)?;
        let found: Vec<_> = pattern
            .captures_iter(self.constant(file, name)?)
            .map(|found| found[1].to_owned())
            .collect();
        ensure!(!found.is_empty(), "{name} of {file} lists no pair");
        Ok(found)
    }

    /// The texts written between `from` and the next `to` in `file`, which
    /// holds `from` once.
    pub fn between(&self, file: &str, from: &str, to: &str) -> Result<Vec<String>> {
        Ok(texts_in(self.part(file, from, to)?))
    }

    fn part(&self, file: &str, from: &str, to: &str) -> Result<&str> {
        let text = self.file(file)?;
        ensure!(
            text.matches(from).count() == 1,
            "{file} does not hold exactly one {from}"
        );
        let rest = text.split_once(from).unwrap().1;
        let (within, _) = rest
            .split_once(to)
            .with_context(|| format!("no {to} after {from} in {file}"))?;
        Ok(within)
    }

    /// The body of the function that starts with `head` in `file`.
    pub fn body(&self, file: &str, head: &str) -> Result<&str> {
        let text = self.file(file)?;
        ensure!(
            text.matches(head).count() == 1,
            "{file} does not hold exactly one {head}"
        );
        let rest = text.split_once(head).unwrap().1;
        Ok(rest.split("\n}").next().unwrap_or(rest))
    }

    /// The text each value the constant `name` of `file` lists has in its
    /// field `field`.
    pub fn fields(&self, file: &str, name: &str, field: &str) -> Result<Vec<String>> {
        let pattern = Regex::new(&format!(r#"\b{field}: "([^"]+)""#))?;
        let found: Vec<_> = pattern
            .captures_iter(self.constant(file, name)?)
            .map(|found| found[1].to_owned())
            .collect();
        ensure!(!found.is_empty(), "{name} of {file} has no {field}");
        Ok(found)
    }

    /// Who puts each diagnostic of a specification right, and the fields to
    /// change: the arms of the match in specifications/validation.rs.
    pub fn repairs(&self) -> Result<Vec<Repair>> {
        let file = REPAIRS;
        let text = self.file(file)?;
        let (_, rest) = text
            .split_once("let (action, fields): (&str, &[&str]) = match code {")
            .with_context(|| format!("no match of the repairs in {file}"))?;
        let arms = rest.split("_ => (").next().unwrap_or_default();
        let arm =
            Regex::new(r#"((?:\|?\s*"[a-z_]+"\s*)+)=>\s*\{?\s*\("([a-z_]+)",\s*&\[([^\]]*)\]\)"#)?;
        let found: Vec<_> = arm
            .captures_iter(arms)
            .map(|arm| (texts_in(&arm[1]), arm[2].to_owned(), texts_in(&arm[3])))
            .collect();
        ensure!(
            found.len() == arms.matches("=>").count(),
            "an arm of the repairs in {file} is not read"
        );
        Ok(found)
    }

    /// The codes of errors and diagnostics, each with the files that give it.
    pub fn codes(&self) -> Result<BTreeMap<String, BTreeSet<String>>> {
        // A code is the member `code`, or the first argument of a function
        // that makes a refusal, whichever name the module gives it.
        let given = Regex::new(
            r#"(?:"code"\s*:\s*|\["code"\]\s*=\s*json!\(\s*|\b(?:rejection|refusal|refuse|issue|response::error)\(\s*|\b(?:self|losses)\.add(?:_many)?\(\s*)"([a-z][a-z0-9_]*)""#,
        )?;
        // A code given a name is used by it: `pub const TEXT_NOT_UTF8: &str`.
        let named =
            Regex::new(r#"\bconst ([A-Z0-9_]+): &str = "([a-z][a-z0-9]*(?:_[a-z0-9]+)+)";"#)?;
        let mut codes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (file, text) in &self.files {
            for found in given.captures_iter(text) {
                codes
                    .entry(found[1].to_owned())
                    .or_default()
                    .insert(file.clone());
            }
            for found in named.captures_iter(text) {
                let used = Regex::new(&format!(
                    r#"(?:"code"\s*:\s*|\b(?:rejection|refusal|refuse|issue)\(\s*)(?:[a-z_]+::)*{}\b"#,
                    &found[1]
                ))?;
                if self.files.values().any(|text| used.is_match(text)) {
                    codes
                        .entry(found[2].to_owned())
                        .or_default()
                        .insert(file.clone());
                }
            }
        }
        // Those a function of several outcomes gives are routed there by name.
        if self.files.contains_key(REPAIRS) {
            for code in self.repairs()?.into_iter().flat_map(|(codes, ..)| codes) {
                codes.entry(code).or_default().insert(REPAIRS.to_owned());
            }
        }
        let unread: Vec<_> = self
            .answered
            .iter()
            .filter(|code| !codes.contains_key(*code))
            .map(String::as_str)
            .collect();
        ensure!(
            unread.is_empty(),
            "the tests see codes the list of codes leaves out: {}. Write each where its refusal is made as a text of its own, not put together, in a form `codes` of sync_docs/source.rs reads",
            unread.join(", ")
        );
        Ok(codes)
    }

    /// Every name a document could mean: the words of the source, its
    /// variants as they are written out (`CalendarDate` is calendar_date),
    /// the tests and the tools. None where the tests are not distributed, so
    /// that the documents name some the tree does not have.
    pub fn words(&self) -> Result<Option<BTreeSet<String>>> {
        let Some(tools) = &self.tools else {
            return Ok(None);
        };
        let word = Regex::new(r"[A-Za-z_][A-Za-z0-9_]*")?;
        let mut words = tools.clone();
        for text in self.files.values() {
            for found in word.find_iter(text) {
                let name = found.as_str();
                if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    words.insert(super::separated(name, '_'));
                }
                words.insert(name.to_owned());
            }
        }
        Ok(Some(words))
    }
}

/// The codes the integration tests in `folder` compare a member `code` of an
/// answer with; none where the tests are not distributed.
fn answered_codes(folder: &Path) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    if folder.is_dir() {
        let compared = Regex::new(r#"\["code"\]\s*(?:,|==)\s*"([a-z][a-z0-9_]*)""#)?;
        for path in super::files_below(folder, "rs")? {
            let text = fs::read_to_string(&path)?;
            found.extend(compared.captures_iter(&text).map(|code| code[1].to_owned()));
        }
    }
    Ok(found)
}

/// `text` without its test module and its line comments, whose names are no
/// part of what the program does.
fn program_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let text = text
        .split("\n#[cfg(test)]\nmod tests {")
        .next()
        .unwrap_or_default();
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the first group of `pattern` finds in `text`, each once.
fn once(text: &str, pattern: &str) -> Result<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for one in Regex::new(pattern)?.captures_iter(text) {
        if !found.iter().any(|before| *before == one[1]) {
            found.push(one[1].to_owned());
        }
    }
    ensure!(!found.is_empty(), "nothing is written as {pattern}");
    Ok(found)
}

fn texts_in(text: &str) -> Vec<String> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

fn evaluated(text: &str) -> Option<u64> {
    text.split("<<")
        .map(|part| {
            part.split('*').try_fold(1u64, |product, number| {
                product.checked_mul(number.trim().replace('_', "").parse().ok()?)
            })
        })
        .reduce(|left, right| left?.checked_shl(right?.try_into().ok()?))?
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
const MOST: usize = 5_00;
pub(super) const BYTES: u64 = 16 * 1024;
const PART: usize = 1 << 16;
const KINDS: [&str; 2] = [
    // "commented_out",
    "one",
    "two",
];
const SIZES: [f64; 2] = [1.25, 6.0];
const WAIT: Duration = Duration::from_secs(30 * 60);
enum Stage {
    Open,
    /// Kept.
    GlobalReview,
}
const PAIRS: [(&str, &str); 2] = [("first", "a text, longer"), ("second", "b")];
pub const NOT_READ: &str = "not_read";
fn f() {
    let state = if a { "reviewed" } else { "needs_review" };
    return Err(rejection(
        "taken_place",
        format!("x"),
    ));
    json!({"code":"other_code","message":"m"});
    json!({"code": source::NOT_READ});
}

#[cfg(test)]
mod tests {
    const MOST: usize = 1;
    fn g() { rejection("only_a_test", "x"); }
}
"#;

    #[test]
    fn constants_are_read_by_name_and_a_missing_one_is_refused() {
        let source = Source::of(&[("a.rs", FILE)]);
        assert_eq!(source.number("a.rs", "MOST").unwrap(), 500);
        assert_eq!(source.number("a.rs", "BYTES").unwrap(), 16384);
        assert_eq!(source.number("a.rs", "PART").unwrap(), 65536);
        assert_eq!(source.texts("a.rs", "KINDS").unwrap(), ["one", "two"]);
        assert_eq!(source.firsts("a.rs", "PAIRS").unwrap(), ["first", "second"]);
        assert!(source.number("a.rs", "GONE").is_err());
        assert!(source.number("b.rs", "MOST").is_err());
        assert!(source.number("a.rs", "KINDS").is_err());
    }

    #[test]
    fn numbers_variants_and_patterns_are_read_in_the_order_written() {
        let source = Source::of(&[("a.rs", FILE)]);
        assert_eq!(source.numbers("a.rs", "SIZES").unwrap(), ["1.25", "6"]);
        assert_eq!(source.numbers("a.rs", "WAIT").unwrap(), ["30", "60"]);
        assert!(source.numbers("a.rs", "KINDS").is_err());
        assert_eq!(
            source.variants("a.rs", "Stage").unwrap(),
            ["open", "global_review"]
        );
        let code = r#""([a-z]+_code|taken_place)""#;
        assert_eq!(
            source.matches("a.rs", code).unwrap(),
            ["taken_place", "other_code"]
        );
        assert_eq!(source.matches_below("a", code).unwrap().len(), 2);
        assert_eq!(
            source.found("a.rs", "json!({", "}", code).ok(),
            None,
            "the start stands twice"
        );
        assert!(source.matches("a.rs", "(only_a_test)").is_err());
    }

    #[test]
    fn codes_and_states_are_those_of_the_program_not_of_its_tests() {
        let source = Source::of(&[("a.rs", FILE)]);
        let codes = source.codes().unwrap();
        assert_eq!(
            codes.keys().map(String::as_str).collect::<Vec<_>>(),
            ["not_read", "other_code", "taken_place"]
        );
        // A code the tests see and the list leaves out is told.
        let mut source = source;
        source.answered.insert("put_together".into());
        assert!(
            source
                .codes()
                .unwrap_err()
                .to_string()
                .contains("put_together")
        );
        assert_eq!(
            source.between("a.rs", "let state =", ";").unwrap(),
            ["reviewed", "needs_review"]
        );
    }
}
