//! The commands replies suggest, written so that they run as printed, in
//! bash and in PowerShell alike, in the folder the command given ran in.
//! Every reply writes a command that holds a value with [`suggest`] or
//! [`again`], and a value beside `<placeholders>` with [`word`].
use std::{collections::HashSet, ffi::OsStr, sync::OnceLock};

/// The project root the command line gave with --root, which the commands
/// suggested name too: without it they would look for the project of the
/// working folder, and find none or another.
static ROOT: OnceLock<String> = OnceLock::new();

/// Records the --root the command line gave, as it gave it.
pub fn set_root(root: &OsStr) {
    let _ = ROOT.set(root.to_string_lossy().into_owned());
}

/// The document the command line names where it takes one of the two the
/// project holds of it, with the option that names that one.
struct Chosen {
    document: String,
    which: &'static str,
    /// The commands taking such an option, each followed by it, as
    /// `documents diff --proposal`: read of the command line where a reply
    /// suggests a command of the document.
    takers: fn() -> HashSet<String>,
}
static CHOSEN: OnceLock<Chosen> = OnceLock::new();

/// Has the commands suggested of `document` name the one of its proposal and
/// its adopted document the command takes, with `which` (`--proposal` or
/// `--adopted`), as far as `takers` hold them: without it, a command is
/// refused where the project holds both.
pub fn choose(document: &str, which: &'static str, takers: fn() -> HashSet<String>) {
    let _ = CHOSEN.set(Chosen {
        document: document.to_owned(),
        which,
        takers,
    });
}

/// The option naming the document chosen that the command `words` of
/// `operands` takes and `options` do not give.
fn chosen(words: &str, operands: &[&str], options: &str) -> Option<&'static str> {
    static TAKERS: OnceLock<HashSet<String>> = OnceLock::new();
    let chosen = CHOSEN.get()?;
    let taken = operands.first() == Some(&chosen.document.as_str())
        && !options
            .split(' ')
            .any(|option| ["--proposal", "--adopted"].contains(&option))
        && TAKERS
            .get_or_init(chosen.takers)
            .contains(&format!("{words} {}", chosen.which));
    taken.then_some(chosen.which)
}

/// The `documents`, `spec`, `upgrade` or `skills` command named by `words`, of the
/// `operands` (IDs and paths as they are) and with `options` as written, their
/// values by [`word`] and their placeholders in `<>`.
pub fn suggest(words: &str, operands: &[&str], options: &str) -> String {
    let options = match chosen(words, operands, options) {
        Some(which) => format!("{which} {options}").trim_end().to_owned(),
        None => options.to_owned(),
    };
    written(words, operands, &options, ROOT.get().map(String::as_str))
}

fn written(words: &str, operands: &[&str], options: &str, root: Option<&str>) -> String {
    let mut parts = vec!["arp4".to_owned(), words.to_owned()];
    // A name that begins as an option does is told from one by the `--`
    // before it, after which no option can stand.
    let last = operands.iter().any(|operand| operand.starts_with('-'));
    let operands = || operands.iter().map(|operand| word(operand));
    if !last {
        parts.extend(operands());
    }
    if !options.is_empty() {
        parts.push(options.to_owned());
    }
    if let Some(root) = root {
        parts.push(option("--root", root));
    }
    if last {
        parts.push("--".into());
        parts.extend(operands());
    }
    parts.join(" ")
}

/// The command given again: its `arguments` (without the program), with the
/// `options` added as written, before the `--` after which none can stand.
pub fn again(arguments: &[String], options: &[String]) -> String {
    let end = arguments
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(arguments.len());
    let (before, after) = arguments.split_at(end);
    let mut parts = vec!["arp4".to_owned()];
    parts.extend(before.iter().map(|argument| word(argument)));
    parts.extend_from_slice(options);
    parts.extend(after.iter().map(|argument| word(argument)));
    parts.join(" ")
}

/// The option `name` given `value`, joined to it where the value begins as an
/// option does, which it would be read as apart.
pub fn option(name: &str, value: &str) -> String {
    if value.starts_with('-') {
        word(&format!("{name}={value}"))
    } else {
        format!("{name} {}", word(value))
    }
}

/// `text` as one word of a command: bare when neither shell reads anything
/// into it, in double quotes, in single quotes where the shells read
/// something inside double ones, and, for the few no form common to both
/// shells holds (a `"`, or a `'` with a `$`), as the shell in use takes it.
pub fn word(text: &str) -> String {
    let has = |characters: &str| text.contains(|c| characters.contains(c));
    let plain = |c: char| {
        if c.is_ascii() {
            c.is_ascii_alphanumeric() || "._-/:=+#".contains(c)
        } else {
            !c.is_whitespace() && !c.is_control() && !"‘’‚‛“”„–—―".contains(c)
        }
    };
    // PowerShell splits a word such as -a.b in two, and a # begins a comment.
    let begins = text.starts_with('#') || text.starts_with('-') && !text.starts_with("--");
    if !text.is_empty() && !begins && text.chars().all(plain) {
        return text.to_owned();
    }
    let ends_in_backslash = text.ends_with('\\');
    if !text.is_empty() && !has("\"$`!“”„") && !ends_in_backslash && !text.contains("\\\\") {
        return format!("\"{text}\"");
    }
    let spaced = text.contains(char::is_whitespace);
    if !text.is_empty() && !has("\"'‘’‚‛") && !(ends_in_backslash && spaced) {
        return format!("'{text}'");
    }
    if posix_shell() {
        posix_word(text)
    } else {
        powershell_word(text)
    }
}

/// Whether the command was run from bash or the like: always but on Windows,
/// where Git Bash sets both variables and PowerShell neither.
fn posix_shell() -> bool {
    !cfg!(windows)
        || ["MSYSTEM", "SHELL"]
            .iter()
            .any(|name| std::env::var_os(name).is_some())
}

/// `text` as bash takes it.
pub fn posix_word(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `text` as PowerShell takes it: in single quotes each quote PowerShell ends
/// them with is doubled. Windows PowerShell hands a `"` to the program
/// unescaped, puts the word in quotes of its own when it holds a space, and
/// drops an empty one: they are written as the program reads them.
pub fn powershell_word(text: &str) -> String {
    if text.is_empty() {
        return "'\"\"'".into();
    }
    let mut out = String::from("'");
    let mut backslashes = 0;
    for c in text.chars() {
        if c == '"' {
            out.push_str(&"\\".repeat(backslashes + 1));
        }
        if "'‘’‚‛".contains(c) {
            out.push(c);
        }
        out.push(c);
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
    }
    if text.contains(char::is_whitespace) {
        out.push_str(&"\\".repeat(backslashes));
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_quoted_so_that_both_shells_take_it_whole() {
        for (text, expected) in [
            ("設計/仕様-v1.0_最新（案）・改.xlsx", None),
            ("--at=A1", None),
            ("xl/drawing1.xml#7", None),
            ("#tag", Some("\"#tag\"")),
            ("予算 表.xlsx", Some("\"予算 表.xlsx\"")),
            ("予算　表.xlsx", Some("\"予算　表.xlsx\"")),
            ("仕様(1).xlsx", Some("\"仕様(1).xlsx\"")),
            ("A&B;c.xlsx", Some("\"A&B;c.xlsx\"")),
            ("it's.xlsx", Some("\"it's.xlsx\"")),
            ("a{b},#1.xlsx", Some("\"a{b},#1.xlsx\"")),
            ("a>b", Some("\"a>b\"")),
            ("@a.txt", Some("\"@a.txt\"")),
            ("-a.txt", Some("\"-a.txt\"")),
            (r"C:\work\設計", Some(r#""C:\work\設計""#)),
            (r"\\server\設計", Some(r"'\\server\設計'")),
            ("原価$A.xlsx", Some("'原価$A.xlsx'")),
            ("a`b!.xlsx", Some("'a`b!.xlsx'")),
            ("“引用”", Some("'“引用”'")),
        ] {
            assert_eq!(word(text), expected.unwrap_or(text));
        }
        for (text, posix, powershell) in [
            ("it's $x", r"'it'\''s $x'", "'it''s $x'"),
            (r#"a "b\""#, r#"'a "b\"'"#, r#"'a \"b\\\"'"#),
            ("“it’s”", "'“it’s”'", "'“it’’s”'"),
            (r"C:\a b\", r"'C:\a b\'", r"'C:\a b\\'"),
            ("", "''", "'\"\"'"),
        ] {
            assert_eq!(posix_word(text), posix);
            assert_eq!(powershell_word(text), powershell);
            assert_eq!(word(text), if posix_shell() { posix } else { powershell });
        }
    }

    #[test]
    fn a_command_names_its_root_and_a_name_that_begins_as_an_option() {
        assert_eq!(
            written("documents adopt", &["a (1).md"], "", Some("../b c")),
            "arp4 documents adopt \"a (1).md\" --root \"../b c\""
        );
        assert_eq!(
            written("documents export", &["-a.md"], "--out", Some("p")),
            "arp4 documents export --out --root p -- \"-a.md\""
        );
        assert_eq!(
            written("documents status", &[], "", Some("-p (1)")),
            "arp4 documents status \"--root=-p (1)\""
        );
        assert_eq!(
            written("upgrade", &[], "--apply", None),
            "arp4 upgrade --apply"
        );
        let given = |text: &str| -> Vec<String> { text.split(' ').map(str::to_owned).collect() };
        assert_eq!(
            again(
                &given("documents search --limit 1 -- a&b"),
                &["--offset 1".into()]
            ),
            "arp4 documents search --limit 1 --offset 1 -- \"a&b\""
        );
    }

    /// A command of the document the line names one of the two of names it too.
    #[test]
    fn a_command_of_the_document_chosen_names_the_one_of_the_two() {
        choose("選んだ/a.xlsx", "--adopted", || {
            HashSet::from(["documents operations remove --adopted".to_owned()])
        });
        for (words, operands, options, expected) in [
            (
                "documents operations remove",
                ["選んだ/a.xlsx", "x"],
                "",
                "選んだ/a.xlsx x --adopted",
            ),
            (
                "documents operations remove",
                ["選んだ/a.xlsx", "x"],
                "--proposal",
                "選んだ/a.xlsx x --proposal",
            ),
            (
                "documents operations remove",
                ["b.xlsx", "x"],
                "",
                "b.xlsx x",
            ),
            (
                "documents move",
                ["選んだ/a.xlsx", "x"],
                "--actor <a>",
                "選んだ/a.xlsx x --actor <a>",
            ),
        ] {
            assert_eq!(
                suggest(words, &operands, options),
                format!("arp4 {words} {expected}")
            );
        }
    }

    /// No reply forms a command around a value but through this module.
    #[test]
    fn commands_with_values_are_written_here_alone() {
        fn sources(folder: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|end| end == "rs") {
                    found.push(path);
                }
            }
        }
        let mut files = vec![];
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        sources(&folder, &mut files);
        assert!(files.len() > 100);
        let mut bare = vec![];
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap();
            let program = text.split("\nmod tests {").next().unwrap();
            for (at, line) in program.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for (start, name) in line
                    .match_indices("arp4 ")
                    .chain(line.match_indices("documents "))
                {
                    // The words, options and placeholders after the name
                    // up to the first value.
                    let rest = &line[start + name.len()..];
                    let words = rest.trim_start_matches(|c: char| {
                        c.is_ascii_lowercase() || " -<>=.".contains(c)
                    });
                    let named = &rest[..rest.len() - words.len()];
                    let first = named.split(' ').next().unwrap_or_default();
                    if words.starts_with('{')
                        && named.ends_with([' ', '='])
                        && (name == "arp4 " || COMMANDS.contains(&first))
                    {
                        bare.push(format!("{}:{}: {}", path.display(), at + 1, line.trim()));
                    }
                }
            }
        }
        assert!(
            bare.is_empty(),
            "write these commands with suggested::suggest, which quotes their values and names --root:\n{}",
            bare.join("\n")
        );
    }

    /// The documents commands of one document a message may name.
    const COMMANDS: [&str; 41] = [
        "adopt",
        "apply",
        "approve",
        "cells",
        "check",
        "columns",
        "compare",
        "conditional-formats",
        "convert",
        "diff",
        "discard",
        "drawings",
        "edit",
        "elements-read",
        "export",
        "extraction-read",
        "format",
        "history",
        "images",
        "import",
        "links",
        "move",
        "notes",
        "operations",
        "record",
        "remove",
        "render",
        "review",
        "rows",
        "script",
        "shapes",
        "sheets",
        "slides",
        "status",
        "structure-read",
        "structure-save",
        "supersede",
        "tables",
        "validations",
        "values",
        "versions",
    ];
}
