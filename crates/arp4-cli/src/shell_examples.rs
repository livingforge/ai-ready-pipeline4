//! The commands the skill and custom agent manuscripts show, written once and
//! given for PowerShell, bash or both. `skills install` renders the bundled
//! manuscripts for the shells the project chose with `--shell`, `build.rs`
//! renders them to refuse a mistaken one at build time, and `sync_docs` to
//! check the commands they name; it uses nothing beyond `std` so that the
//! build script can include it.
//!
//! In a manuscript, `{{run: STEPS}}` becomes `PowerShell `…`、bash `…``, and a
//! fenced block whose info string is `run` becomes a `powershell` block and a
//! `bash` block, each line of it rendered as STEPS. For one shell, the inline
//! form is that shell's command alone and the block that shell's block alone.
//! STEPS are steps joined by
//! ` && ` (the next runs only when this one succeeded) or ` ; ` (the next
//! runs either way). A step is one of:
//!
//! - `arp4 ARGS`: the executable in the project's root, called by a path
//!   without quotes or the PowerShell call operator `&`. A host that approves
//!   commands by their first word can then approve the executable itself:
//!   VS Code takes `&` for the first word, and the rule it saves matches no
//!   command.
//! - `write FILE 'TEXT'`: writes TEXT and a line end to FILE, in UTF-8.
//!
//! Windows PowerShell 5.1 has no `&&`, so a step that runs only after a
//! success is written `; if ($?) { … }`: `$?` stays false past an `if` whose
//! block did not run, so every later step is skipped too.
//!
//! A manuscript that calls the executable or writes a file in either shell's
//! own words outside these forms is refused, so that no command is given for
//! one shell only.

/// The shells a manuscript's commands are given for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shells {
    PowerShell,
    Bash,
    #[default]
    Both,
}

/// `text` with every `{{run: …}}` and every `run` block given for
/// `for_shells`.
pub fn render(text: &str, for_shells: Shells) -> Result<String, String> {
    let mut out = String::new();
    let mut block: Option<(String, Vec<String>)> = None;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\r', '\n']);
        let ending = &line[bare.len()..];
        if let Some((indent, lines)) = &mut block {
            if bare.trim_start() == "```" {
                let mut shells = (Vec::new(), Vec::new());
                for line in lines.iter() {
                    let (powershell, bash) = commands(line)?;
                    shells.0.push(powershell);
                    shells.1.push(bash);
                }
                let given = [
                    ("PowerShell", "powershell", &shells.0, Shells::PowerShell),
                    ("bash", "bash", &shells.1, Shells::Bash),
                ];
                let given: Vec<_> = given
                    .into_iter()
                    .filter(|(.., shell)| [*shell, Shells::Both].contains(&for_shells))
                    .collect();
                for (at, (label, language, lines, _)) in given.iter().enumerate() {
                    if at > 0 {
                        out.push('\n');
                    }
                    if given.len() > 1 {
                        out.push_str(&format!("{indent}{label}:\n\n"));
                    }
                    out.push_str(&format!("{indent}```{language}\n"));
                    for line in lines.iter() {
                        out.push_str(&format!("{indent}{line}\n"));
                    }
                    out.push_str(&format!("{indent}```\n"));
                }
                block = None;
            } else {
                let line = bare.strip_prefix(indent.as_str()).unwrap_or(bare).trim();
                if !line.is_empty() {
                    lines.push(line.to_owned());
                }
            }
            continue;
        }
        let trimmed = bare.trim_start();
        if trimmed == "```run" {
            block = Some((bare[..bare.len() - trimmed.len()].to_owned(), Vec::new()));
            continue;
        }
        out.push_str(&inline(bare, for_shells)?);
        out.push_str(ending);
    }
    if block.is_some() {
        return Err("a ```run block is not closed".to_owned());
    }
    Ok(out)
}

/// A line with each `{{run: …}}` in it given for `shells`.
fn inline(line: &str, shells: Shells) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find("{{run:") {
        plain(&rest[..start])?;
        out.push_str(&rest[..start]);
        let body = &rest[start + "{{run:".len()..];
        let end = outside_quotes(body, "}}")
            .ok_or_else(|| format!("`{{{{run:` is not closed: {line}"))?;
        let (powershell, bash) = commands(body[..end].trim())?;
        out.push_str(&match shells {
            Shells::PowerShell => format!("`{powershell}`"),
            Shells::Bash => format!("`{bash}`"),
            Shells::Both => format!("PowerShell `{powershell}`、bash `{bash}`"),
        });
        rest = &body[end + 2..];
    }
    plain(rest)?;
    out.push_str(rest);
    Ok(out)
}

/// Refuses text that writes a command in one shell's own words.
fn plain(text: &str) -> Result<(), String> {
    for words in [
        "& '",
        "& \"",
        "Set-Content",
        ".\\arp4.exe",
        "./arp4.exe",
        "if ($?)",
    ] {
        if text.contains(words) {
            return Err(format!(
                "write the command with {{{{run: …}}}} so that it is given for both shells: {text}"
            ));
        }
    }
    Ok(())
}

/// The first byte offset of `needle` in `text` outside single and double
/// quotes.
fn outside_quotes(text: &str, needle: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (at, c) in text.char_indices() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if text[at..].starts_with(needle) => return Some(at),
            None => {}
        }
    }
    None
}

/// STEPS as one PowerShell and one bash command line.
fn commands(steps: &str) -> Result<(String, String), String> {
    let mut powershell = String::new();
    let mut bash = String::new();
    let mut rest = steps;
    // How the step about to be written follows the one before it.
    let mut after: Option<&str> = None;
    loop {
        let next = [" && ", " ; "]
            .into_iter()
            .filter_map(|separator| outside_quotes(rest, separator).map(|at| (at, separator)))
            .min();
        let (step, following) = match next {
            Some((at, separator)) => (&rest[..at], Some((separator, at + separator.len()))),
            None => (rest, None),
        };
        let (step_powershell, step_bash) = step_commands(step.trim(), steps)?;
        match after {
            None => {
                powershell.push_str(&step_powershell);
                bash.push_str(&step_bash);
            }
            Some(separator) => {
                if separator == " && " {
                    powershell.push_str(&format!("; if ($?) {{ {step_powershell} }}"));
                    bash.push_str(&format!(" && {step_bash}"));
                } else {
                    powershell.push_str(&format!("; {step_powershell}"));
                    bash.push_str(&format!("; {step_bash}"));
                }
            }
        }
        match following {
            Some((separator, skip)) => {
                after = Some(separator);
                rest = &rest[skip..];
            }
            None => break,
        }
    }
    for line in [&powershell, &bash] {
        if line.contains('`') {
            return Err(format!("a command cannot hold a backtick: {steps}"));
        }
    }
    Ok((powershell, bash))
}

/// One step for PowerShell and for bash.
fn step_commands(step: &str, steps: &str) -> Result<(String, String), String> {
    if let Some(arguments) = step.strip_prefix("arp4 ") {
        return Ok((
            format!(".\\arp4.exe {arguments}"),
            format!("./arp4.exe {arguments}"),
        ));
    }
    if let Some(rest) = step.strip_prefix("write ") {
        let (file, text) = rest
            .split_once(' ')
            .ok_or_else(|| format!("`write` takes a file and a text: {steps}"))?;
        let inner = text
            .strip_prefix('\'')
            .and_then(|t| t.strip_suffix('\''))
            .filter(|inner| !inner.contains('\''))
            .ok_or_else(|| {
                format!("`write` takes its text in single quotes, with none inside: {steps}")
            })?;
        return Ok((
            format!("Set-Content -Encoding utf8 {file} '{inner}'"),
            format!("printf '%s\\n' '{inner}' > {file}"),
        ));
    }
    Err(format!(
        "a step is `arp4 …` or `write <file> '<text>'`, not `{step}`: {steps}"
    ))
}

#[cfg(test)]
mod tests {
    use super::{Shells, render};

    #[test]
    fn a_call_gives_the_executable_by_a_bare_path_in_both_shells() {
        assert_eq!(
            render("呼ぶ: {{run: arp4 …}}。", Shells::Both).unwrap(),
            "呼ぶ: PowerShell `.\\arp4.exe …`、bash `./arp4.exe …`。"
        );
    }

    #[test]
    fn steps_after_a_success_are_skipped_in_powershell_by_the_last_status() {
        assert_eq!(
            render("{{run: write v1.json '{\"a\": \"x ; y && z\"}' ; arp4 documents values d --input v1.json && arp4 documents rows insert d --reason \"<理由>\" && arp4 documents status}}", Shells::Both).unwrap(),
            "PowerShell `Set-Content -Encoding utf8 v1.json '{\"a\": \"x ; y && z\"}'; .\\arp4.exe documents values d --input v1.json; if ($?) { .\\arp4.exe documents rows insert d --reason \"<理由>\" }; if ($?) { .\\arp4.exe documents status }`、bash `printf '%s\\n' '{\"a\": \"x ; y && z\"}' > v1.json; ./arp4.exe documents values d --input v1.json && ./arp4.exe documents rows insert d --reason \"<理由>\" && ./arp4.exe documents status`"
        );
    }

    #[test]
    fn a_text_holding_braces_closes_at_the_braces_outside_its_quotes() {
        assert_eq!(
            render(
                "例: {{run: write r.yml '- {版数: \"1.3\"}'}}。",
                Shells::Both
            )
            .unwrap(),
            "例: PowerShell `Set-Content -Encoding utf8 r.yml '- {版数: \"1.3\"}'`、bash `printf '%s\\n' '- {版数: \"1.3\"}' > r.yml`。"
        );
    }

    #[test]
    fn a_run_block_becomes_a_block_for_each_shell_at_its_indent() {
        let text =
            "- 例:\n\n  ```run\n  arp4 documents script run a.xlsx --file d.py\n  ```\n\n  後\n";
        assert_eq!(
            render(text, Shells::Both).unwrap(),
            "- 例:\n\n  PowerShell:\n\n  ```powershell\n  .\\arp4.exe documents script run a.xlsx --file d.py\n  ```\n\n  bash:\n\n  ```bash\n  ./arp4.exe documents script run a.xlsx --file d.py\n  ```\n\n  後\n"
        );
    }

    #[test]
    fn for_one_shell_only_its_command_and_its_block_are_given() {
        let text = "呼ぶ: {{run: arp4 a && arp4 b}}。\n\n  ```run\n  arp4 c\n  ```\n後\n";
        assert_eq!(
            render(text, Shells::PowerShell).unwrap(),
            "呼ぶ: `.\\arp4.exe a; if ($?) { .\\arp4.exe b }`。\n\n  ```powershell\n  .\\arp4.exe c\n  ```\n後\n"
        );
        assert_eq!(
            render(text, Shells::Bash).unwrap(),
            "呼ぶ: `./arp4.exe a && ./arp4.exe b`。\n\n  ```bash\n  ./arp4.exe c\n  ```\n後\n"
        );
    }

    #[test]
    fn text_without_commands_is_kept_as_it_is() {
        let text = "a `documents search` b\r\n```python\nrun(\"rows insert\")\n```\n";
        assert_eq!(render(text, Shells::Both).unwrap(), text);
    }

    #[test]
    fn a_command_in_one_shells_words_is_refused() {
        for text in [
            "PowerShell `& '.\\arp4.exe' documents status`",
            "`./arp4.exe documents status`",
            "`Set-Content -Encoding utf8 a.json '{}'`",
            "`a; if ($?) { b }`",
        ] {
            let error = render(text, Shells::Both).unwrap_err();
            assert!(error.contains("{{run: …}}"), "{text}: {error}");
        }
    }

    #[test]
    fn malformed_steps_are_refused() {
        for text in [
            "{{run: arp4 documents status",
            "{{run: git status}}",
            "{{run: write a.json {}}}",
            "{{run: write a.json 'it''s'}}",
            "```run\narp4 documents status\n",
        ] {
            assert!(render(text, Shells::Both).is_err(), "{text}");
        }
    }
}
