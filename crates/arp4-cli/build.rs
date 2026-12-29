use std::{
    env, fs,
    path::{Path, PathBuf},
};

// Only Both is rendered here: the other shells are for `skills install`.
#[allow(dead_code)]
#[path = "src/shell_examples.rs"]
mod shell_examples;

fn read(path: &Path) -> String {
    println!("cargo:rerun-if-changed={}", path.display());
    fs::read_to_string(path)
        .unwrap()
        .replace("\r\n", "\n")
        .trim()
        .to_owned()
}

/// A manuscript as it is bundled: its commands stay in the notation that
/// `skills install` gives for the shells the project chose. Rendering it here
/// refuses a mistaken one at build time.
fn manuscript(path: &Path) -> String {
    let mut text = read(path);
    // `{{include:<name>}}` on a line of its own is a text several skills
    // share, written once in surface/shared.
    while let Some(at) = text.find("{{include:") {
        let end = at + text[at..].find("}}").expect("an include is closed") + 2;
        let name = &text[at + "{{include:".len()..end - 2];
        let shared = Path::new(&env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../surface/shared")
            .join(format!("{name}.md"));
        text.replace_range(at..end, &read(&shared));
    }
    if let Err(e) = shell_examples::render(&text, shell_examples::Shells::Both) {
        panic!("{}: {e}", path.display());
    }
    text
}

/// A description as one double-quoted string, which YAML front matter and
/// TOML read alike. Written bare, a colon and space in it (`原本文書: Excel`)
/// would break the front matter and the host would not load the file.
fn quoted(description: &str) -> String {
    assert!(
        !description.contains('\n'),
        "a description is one line: {description}"
    );
    let quoted = format!("{description:?}");
    // Rust writes `\u{..}` for characters it will not show, which neither
    // YAML nor TOML reads.
    assert!(
        !quoted.contains("\\u{"),
        "a description holds a character that cannot be quoted: {description}"
    );
    quoted
}

fn emit(out: &Path, assets: &mut String, path: &str, body: &str) {
    let file = format!("asset-{}.txt", assets.lines().count());
    fs::write(out.join(&file), body).unwrap();
    assets.push_str(&format!("Asset {{ path: {path:?}, body: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}\")) }},\n"));
}

const AGENTS: [&str; 4] = [
    "arp4-worker",
    "arp4-reviewer",
    "arp4-structure-worker",
    "arp4-structure-reviewer",
];

/// Where the host keeps the definition of a custom agent, from the project root.
fn agent_path(agent: &str, name: &str) -> String {
    match agent {
        "codex" => format!(".codex/agents/{name}.toml"),
        "github" => format!(".github/agents/{name}.agent.md"),
        _ => format!(".{agent}/agents/{name}.md"),
    }
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut assets = String::new();
    println!("cargo:rerun-if-changed=src/shell_examples.rs");
    for (agent, skill_root) in [
        ("claude", ".claude/skills"),
        ("github", ".github/skills"),
        ("codex", ".agents/skills"),
    ] {
        for skill in ["arp4", "arp4-edit", "arp4-spec"] {
            let dir = root.join("surface/skills").join(skill);
            println!("cargo:rerun-if-changed={}", dir.display());
            let read = |name: &str| read(&dir.join(name));
            let fragment = |text: String| {
                text.lines()
                    .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let common = format!(
                "name: {skill}\ndescription: {}",
                quoted(&read("description.txt"))
            );
            let platform = fragment(read(&format!("frontmatter.{agent}.yaml")));
            // `{{agent:<name>}}` in a skill is the link to that agent's
            // definition on this host, from a file `up` folders below the
            // project root.
            let linked = |mut text: String, up: usize| {
                for name in AGENTS {
                    text = text.replace(
                        &format!("{{{{agent:{name}}}}}"),
                        &format!("{}{}", "../".repeat(up), agent_path(agent, name)),
                    );
                }
                assert!(!text.contains("{{agent:"), "unknown agent in {skill}");
                text
            };
            let body = linked(manuscript(&dir.join("body.md")), 3);
            let front = [common, platform]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            emit(
                &out,
                &mut assets,
                &format!("{skill_root}/{skill}/SKILL.md"),
                &format!("---\n{front}\n---\n\n{body}\n"),
            );
            let references = dir.join("references");
            if references.is_dir() {
                let mut paths: Vec<_> = fs::read_dir(references)
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .collect();
                paths.sort();
                for path in paths {
                    assert!(path.is_file(), "skill references must be files");
                    let name = path.file_name().unwrap().to_str().unwrap();
                    emit(
                        &out,
                        &mut assets,
                        &format!("{skill_root}/{skill}/references/{name}"),
                        &format!("{}\n", linked(manuscript(&path), 4)),
                    );
                }
            }
        }
        let common = manuscript(&root.join("surface/agents/common.md"));
        for name in AGENTS {
            let dir = root.join("surface/agents").join(name);
            let description = quoted(&read(&dir.join("description.txt")));
            let body = if name.starts_with("arp4-structure-") {
                format!("{}\n", manuscript(&dir.join("body.md")))
            } else {
                format!("{}\n\n{common}\n", manuscript(&dir.join("body.md")))
            };
            let (path, content) = if agent == "codex" {
                assert!(
                    !body.contains("'''"),
                    "agent instructions contain TOML literal delimiter"
                );
                (
                    agent_path(agent, name),
                    format!(
                        "name = {name:?}\ndescription = {description}\ndeveloper_instructions = '''\n{body}'''\n"
                    ),
                )
            } else {
                // What a delegated agent needs and no more: files to read
                // the task's material and write its reply, and a shell for
                // the CLI. It gets no tool to delegate further or to reach
                // the network. Codex takes no such grant in an agent's file:
                // its agents run under the session's sandbox and approvals.
                let platform = if agent == "github" {
                    "tools: [\"read\", \"edit\", \"search\", \"execute\"]\nuser-invocable: false\n"
                } else {
                    "tools: Read, Write, Edit, Glob, Grep, Bash, PowerShell\n"
                };
                (
                    agent_path(agent, name),
                    format!(
                        "---\nname: {name}\ndescription: {description}\n{platform}---\n\n{body}"
                    ),
                )
            };
            emit(&out, &mut assets, &path, &content);
        }
    }
    fs::write(out.join("bundled_assets.rs"), format!("vec![\n{assets}]\n")).unwrap();
}
