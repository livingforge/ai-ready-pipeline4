use arp4_cli::skills::{self, Agent, CustomAgents};
use std::{fs, process::Command};

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_arp4"))
}

fn record(root: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(root.join(".arp/skills.json")).unwrap()).unwrap()
}

fn bundled_body(path: &str) -> &'static [u8] {
    skills::bundled()
        .iter()
        .find(|asset| asset.path == path)
        .unwrap()
        .body
}

#[test]
fn installs_embedded_skills_with_empty_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("日本語 project/nested");
    let result = binary()
        .env("PATH", "")
        .args([
            "skills",
            "install",
            "--custom-agents",
            "structure,spec",
            "--root",
        ])
        .arg(&root)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for asset in skills::bundled() {
        assert_eq!(fs::read(root.join(asset.path)).unwrap(), asset.body);
    }
    assert_eq!(
        record(&root),
        serde_json::json!({"schema_version": "1", "bundle": skills::bundle_hash()})
    );
    assert!(!root.join(".arp/runtime").exists());
}

#[test]
fn selection_and_repeat_install_preserve_other_agent() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(
        skills::install(temp.path(), Agent::Github, &[])
            .unwrap()
            .files,
        18
    );
    assert!(!temp.path().join(".claude").exists());
    let before = fs::read(temp.path().join(".arp/skills.json")).unwrap();
    let again = skills::install(temp.path(), Agent::Github, &[]).unwrap();
    assert!(again.written.is_empty() && again.removed.is_empty());
    assert_eq!(
        before,
        fs::read(temp.path().join(".arp/skills.json")).unwrap()
    );
    skills::install(temp.path(), Agent::Claude, &[]).unwrap();
    // The host installed before stays beside the one added.
    for path in [
        ".github/skills/arp4/SKILL.md",
        ".claude/skills/arp4/SKILL.md",
    ] {
        assert!(temp.path().join(path).is_file(), "{path}");
    }
}

#[test]
fn codex_installs_agents_and_skill_references_without_overwriting_host_config() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join(".codex")).unwrap();
    let config = temp.path().join(".codex/config.toml");
    fs::write(&config, "# personal settings\n").unwrap();
    let both = [CustomAgents::Structure, CustomAgents::Spec];
    assert_eq!(
        skills::install(temp.path(), Agent::Codex, &both)
            .unwrap()
            .files,
        22
    );
    for path in [
        ".agents/skills/arp4/SKILL.md",
        ".agents/skills/arp4/references/import.md",
        ".agents/skills/arp4/references/layout-edits.md",
        ".agents/skills/arp4/references/orchestration.md",
        ".agents/skills/arp4/references/structure-interpretation.md",
        ".codex/agents/arp4-worker.toml",
        ".codex/agents/arp4-reviewer.toml",
        ".codex/agents/arp4-structure-worker.toml",
        ".codex/agents/arp4-structure-reviewer.toml",
    ] {
        assert!(temp.path().join(path).is_file(), "missing {path}");
    }
    assert!(!temp.path().join(".claude").exists());
    assert!(!temp.path().join(".github").exists());
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "# personal settings\n"
    );
    // An edited agent is replaced, with no copy kept; the host's own
    // configuration is not arp4's and stays.
    let path = ".codex/agents/arp4-reviewer.toml";
    fs::write(temp.path().join(path), "# personal reviewer\n").unwrap();
    let synced = skills::install(temp.path(), Agent::Codex, &[]).unwrap();
    assert_eq!(synced.written, [path]);
    assert!(!temp.path().join(".arp/backup").exists());
    assert_eq!(
        fs::read(temp.path().join(path)).unwrap(),
        bundled_body(path)
    );
    assert_eq!(fs::read_to_string(config).unwrap(), "# personal settings\n");
}

#[test]
fn custom_agents_are_installed_only_when_asked_for_and_then_kept_in_step() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let install = |extra: &[&str]| {
        let output = binary()
            .args(["skills", "install", "--agent", "claude", "--root"])
            .arg(root)
            .args(extra)
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    // The skill alone: nothing in the folder the host lists agents from,
    // and one folder among its skills.
    install(&[]);
    assert!(!root.join(".claude/agents").exists());
    let skills: Vec<_> = fs::read_dir(root.join(".claude/skills"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(skills, ["arp4"]);
    let agents = || {
        let mut names: Vec<_> = fs::read_dir(root.join(".claude/agents"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let added = install(&["--custom-agents", "spec"]);
    assert_eq!(agents(), ["arp4-reviewer.md", "arp4-worker.md"]);
    assert_eq!(added["written"].as_array().unwrap().len(), 2);
    // Kept in step by upgrade without naming the set, and the other set is
    // not added.
    fs::write(
        root.join(".claude/agents/arp4-worker.md"),
        "edited
",
    )
    .unwrap();
    let synced = skills::upgrade(root, true).unwrap();
    assert_eq!(synced.written, [".claude/agents/arp4-worker.md"]);
    assert_eq!(agents(), ["arp4-reviewer.md", "arp4-worker.md"]);
    install(&["--custom-agents", "structure"]);
    assert_eq!(agents().len(), 4);
    // Deleted files take a set out.
    for name in ["arp4-reviewer.md", "arp4-worker.md"] {
        fs::remove_file(root.join(".claude/agents").join(name)).unwrap();
    }
    install(&[]);
    assert_eq!(
        agents(),
        ["arp4-structure-reviewer.md", "arp4-structure-worker.md"]
    );
}

#[test]
fn a_structure_view_tells_whom_to_hand_it_and_whether_they_are_installed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/document-roundtrip/fixtures/order.xlsx"
        ),
        root.join("docs/order.xlsx"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = binary()
            .args(args)
            .arg("--root")
            .arg(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    run(&["documents", "init"]);
    run(&["documents", "import", "docs/order.xlsx", "--adopt"]);
    run(&["skills", "install", "--agent", "claude"]);
    let view = |name: &str| {
        let out = root.join(".arp/work").join(name);
        run(&[
            "documents",
            "structure-read",
            "order.xlsx",
            "--out",
            out.to_str().unwrap(),
        ])["delegate"]
            .clone()
    };
    // Without the agents: who they are, and that they are to be asked for.
    let delegate = view("first.yml");
    assert_eq!(delegate["worker"], "arp4-structure-worker");
    assert_eq!(delegate["reviewer"], "arp4-structure-reviewer");
    let extraction = delegate["extraction"].as_str().unwrap();
    assert!(root.join(extraction).is_file(), "{extraction}");
    assert!(
        delegate["missing"]
            .as_str()
            .unwrap()
            .contains("--custom-agents structure")
    );
    assert!(delegate.get("installed").is_none());
    // The agents of the other work are not these.
    run(&[
        "skills",
        "install",
        "--agent",
        "claude",
        "--custom-agents",
        "spec",
    ]);
    assert!(view("second.yml").get("missing").is_some());
    run(&[
        "skills",
        "install",
        "--agent",
        "claude",
        "--custom-agents",
        "structure",
    ]);
    let delegate = view("third.yml");
    assert_eq!(delegate["installed"], serde_json::json!(["claude"]));
    assert!(delegate.get("missing").is_none());
    // Without --out the view goes where structure-save removes it from, and
    // a view left there is not written over.
    let managed = ".arp/work/structure/order.xlsx.yml";
    let read = run(&["documents", "structure-read", "order.xlsx"]);
    assert_eq!(read["structure"], managed);
    assert!(root.join(managed).is_file());
    let again = binary()
        .args(["documents", "structure-read", "order.xlsx", "--root"])
        .arg(root)
        .output()
        .unwrap();
    assert_eq!(again.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&again.stdout).contains("already at"));
    // The spec structure commands name that view and the document's
    // extraction by the document's ID, or by the path of its original, and
    // structure-save saves it without --input.
    let structure = |args: &[&str]| {
        let output = binary()
            .current_dir(root)
            .args(["spec", "structure"])
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let by_id = structure(&["read", "order.xlsx", "--sheet", "受注"]);
    assert_eq!(by_id["ok"], true, "{by_id}");
    assert_eq!(by_id["document"], "order.xlsx", "{by_id}");
    let by_path = structure(&["check", "docs/order.xlsx"]);
    assert_eq!(by_path["revision"], by_id["revision"], "{by_path}");
    // Or by the ID without its extension, when one document alone has it.
    let by_stem = structure(&["check", "order"]);
    assert_eq!(by_stem["revision"], by_id["revision"], "{by_stem}");
    let both = structure(&["read", "order.xlsx", "--structure", managed]);
    assert_eq!(both["error"]["code"], "invalid_arguments", "{both}");
    let saved = run(&["documents", "structure-save", "order.xlsx"]);
    assert_eq!(saved["state"], "saved", "{saved}");
    assert!(!root.join(managed).exists());
    // Without a view, the command taking one is told.
    let missing = structure(&["read", "order.xlsx"]);
    assert_eq!(
        missing["error"]["code"], "structure_view_missing",
        "{missing}"
    );
    assert_eq!(
        missing["error"]["next_actions"],
        serde_json::json!(["arp4 documents structure-read order.xlsx"]),
        "{missing}"
    );
}

#[test]
fn none_does_not_create_files() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(
        skills::install(temp.path(), Agent::None, &[])
            .unwrap()
            .files,
        0
    );
    let root = temp.path().join("missing/nested");
    let result = binary()
        .args(["skills", "install", "--agent", "none", "--root"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn file_cannot_be_used_as_project_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::write(&root, b"user file").unwrap();
    for path in [&root, &root.join("nested")] {
        let result = binary()
            .args(["skills", "install", "--root"])
            .arg(path)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
    }
    assert_eq!(fs::read(&root).unwrap(), b"user file");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn a_copy_of_this_build_with_crlf_is_not_an_edit() {
    let temp = tempfile::tempdir().unwrap();
    let path = ".github/skills/arp4/SKILL.md";
    skills::install(temp.path(), Agent::Github, &[]).unwrap();
    let crlf = String::from_utf8(bundled_body(path).to_vec())
        .unwrap()
        .replace('\n', "\r\n");
    fs::write(temp.path().join(path), &crlf).unwrap();
    let synced = skills::install(temp.path(), Agent::Github, &[]).unwrap();
    assert!(synced.written.is_empty() && synced.removed.is_empty());
    assert_eq!(fs::read_to_string(temp.path().join(path)).unwrap(), crlf);
}

#[test]
fn files_no_longer_bundled_are_removed_edited_or_not() {
    let temp = tempfile::tempdir().unwrap();
    let both = [CustomAgents::Structure, CustomAgents::Spec];
    skills::install(temp.path(), Agent::Github, &both).unwrap();
    // An earlier build wrote these; this one bundles none of them.
    let retired = ".github/skills/arp4-retired/SKILL.md";
    let edited = ".github/agents/arp4-retired.agent.md";
    let outside = "docs/arp4-notes.md";
    for (path, body) in [
        (retired, "old skill"),
        (edited, "old agent"),
        (outside, "notes"),
    ] {
        let file = temp.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, body).unwrap();
    }
    fs::write(temp.path().join(edited), "my agent").unwrap();
    let synced = skills::install(temp.path(), Agent::Claude, &[]).unwrap();
    assert_eq!(synced.removed, [edited, retired]);
    assert!(!temp.path().join(".github/skills/arp4-retired").exists());
    assert!(!temp.path().join(edited).exists());
    assert!(!temp.path().join(".arp/backup").exists());
    assert_eq!(fs::read(temp.path().join(outside)).unwrap(), b"notes");
    // The other host's files stay installed.
    assert!(
        temp.path()
            .join(".github/agents/arp4-worker.agent.md")
            .is_file()
    );
    assert!(temp.path().join(".github/skills/arp4/SKILL.md").is_file());
}

#[test]
fn upgrade_tells_first_and_brings_the_hosts_the_project_has_in_step() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    // Folders copied over the project by hand: an earlier installation's
    // record, an old reference and no record of what was copied.
    let retired = ".claude/skills/arp4/references/operations.md";
    for (path, body) in [
        (".claude/skills/arp4/SKILL.md", "my skill\n"),
        (retired, "my notes\n"),
        (".arp/installed-skills.json", "{}"),
    ] {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, body).unwrap();
    }
    let upgrade = |apply: bool| {
        let mut command = binary();
        command.args(["upgrade", "--root"]).arg(root);
        if apply {
            command.arg("--apply");
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let planned = upgrade(false);
    assert_eq!(planned["state"], "planned");
    assert_eq!(planned["skills"]["hosts"], serde_json::json!(["claude"]));
    assert_eq!(planned["skills"]["removed"], serde_json::json!([retired]));
    assert_eq!(planned["next_actions"][0], "arp4 upgrade --apply");
    assert_eq!(
        fs::read_to_string(root.join(".claude/skills/arp4/SKILL.md")).unwrap(),
        "my skill\n"
    );
    assert!(!root.join(".arp/skills.json").exists());
    let applied = upgrade(true);
    assert_eq!(applied["state"], "upgraded");
    // The edited skill is replaced; no copy of it is kept.
    assert_eq!(
        fs::read(root.join(".claude/skills/arp4/SKILL.md")).unwrap(),
        bundled_body(".claude/skills/arp4/SKILL.md")
    );
    assert!(!root.join(".arp/backup").exists());
    assert!(!root.join(retired).exists());
    assert!(!root.join(".arp/installed-skills.json").exists());
    assert!(!root.join(".github").exists());
    assert_eq!(record(root)["bundle"], skills::bundle_hash());
    assert_eq!(upgrade(false)["state"], "current");
}

#[test]
fn responses_in_a_project_tell_that_its_skills_are_not_this_builds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let run = |args: &[&str]| {
        let output = binary()
            .args(args)
            .arg("--root")
            .arg(root)
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    run(&["documents", "init"]);
    skills::install(root, Agent::Github, &[]).unwrap();
    assert!(
        run(&["documents", "status"])
            .get("skills_outdated")
            .is_none()
    );
    // An earlier build's file left beside this build's.
    let retired = root.join(".github/skills/arp4/references/operations.md");
    fs::write(&retired, "old\n").unwrap();
    // The record tells this build installed them: a file added by hand
    // since is found by upgrade, not by every command.
    assert!(
        run(&["documents", "status"])
            .get("skills_outdated")
            .is_none()
    );
    fs::remove_file(root.join(".arp/skills.json")).unwrap();
    let status = run(&["documents", "status"]);
    assert!(
        status["skills_outdated"]
            .as_str()
            .unwrap()
            .contains("arp4 upgrade")
    );
    // Refusals tell it too.
    let refused = run(&["documents", "view", "missing.xlsx"]);
    assert_eq!(refused["ok"], false);
    assert!(refused.get("skills_outdated").is_some());
    run(&["upgrade", "--apply"]);
    assert!(
        run(&["documents", "status"])
            .get("skills_outdated")
            .is_none()
    );
}

#[test]
fn a_broken_record_is_written_again() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join(".arp")).unwrap();
    fs::write(temp.path().join(".arp/skills.json"), b"not JSON").unwrap();
    skills::install(temp.path(), Agent::Claude, &[]).unwrap();
    assert_eq!(record(temp.path())["bundle"], skills::bundle_hash());
    assert!(temp.path().join(".claude/skills/arp4/SKILL.md").is_file());
}

#[test]
fn active_lock_prevents_another_installation() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".arp")).unwrap();
    let lock = temp.path().join(".arp/skills.lock");
    fs::write(&lock, b"another installer").unwrap();
    assert!(skills::install(temp.path(), Agent::All, &[]).is_err());
    assert_eq!(fs::read(lock).unwrap(), b"another installer");
    assert!(!temp.path().join(".github").exists());
}

#[test]
fn doctor_and_schemas_work_with_empty_path() {
    let result = binary().env("PATH", "").args(["doctor"]).output().unwrap();
    assert!(result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["release_ready"], false);
    assert_eq!(report["capabilities"]["excel_import"], true);
    assert_eq!(report["capabilities"]["excel_structural_writeback"], true);
    // The prose limitations repeat the skill; only --full includes them.
    assert!(report.get("limitations").is_none());
    let full = binary()
        .env("PATH", "")
        .args(["doctor", "--full"])
        .output()
        .unwrap();
    let full: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    assert!(full["limitations"][0].is_string());
    // Without names the capabilities told in a sentence are named, not
    // written out; every capability is one or the other.
    let all = full["capabilities"].as_object().unwrap();
    let shown = report["capabilities"].as_object().unwrap();
    let described = report["described"].as_array().unwrap();
    assert!(!described.is_empty() && shown.values().all(|value| !value.is_string()));
    assert_eq!(shown.len() + described.len(), all.len());
    for (name, value) in all {
        if value.is_string() {
            assert!(described.contains(&serde_json::json!(name)), "{name}");
        } else {
            assert_eq!(&shown[name], value, "{name}");
        }
    }
    assert!(result.stdout.len() < 6 * 1024, "{}", result.stdout.len());
    // Words of names return the capabilities holding them, whole.
    let named = binary().args(["doctor", "html", "Fonts"]).output().unwrap();
    assert!(named.status.success());
    let named: serde_json::Value = serde_json::from_slice(&named.stdout).unwrap();
    let named = named["capabilities"].as_object().unwrap();
    assert_eq!(named["html_import"], all["html_import"]);
    assert_eq!(named["document_fonts"], all["document_fonts"]);
    assert!(
        named
            .keys()
            .all(|name| name.contains("html") || name.contains("fonts"))
    );
    let none = binary()
        .args(["doctor", "nothing-of-the-kind"])
        .output()
        .unwrap();
    assert_eq!(none.status.code(), Some(2));
    let result = binary()
        .env("PATH", "")
        .args(["documents", "schema", "mappings"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(schema["kind"], "mappings");
    assert!(result.stdout.len() <= 16 * 1024);
    assert!(
        schema["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "schema_version")
    );
    let result = binary()
        .args([
            "documents",
            "schema",
            "mappings",
            "--pointer",
            "/properties/schema_version",
        ])
        .output()
        .unwrap();
    assert!(result.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(schema["schema"]["const"], "1");

    // The list tells a fixed value and a choice of values with the type, and
    // a pointer is taken without the leading slash a POSIX shell on Windows
    // rewrites into a file path.
    let listed = |kind: &str| -> serde_json::Value {
        let result = binary()
            .args(["documents", "schema", kind])
            .output()
            .unwrap();
        serde_json::from_slice(&result.stdout).unwrap()
    };
    let list = listed("value-edits");
    let property = |name: &str| {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()
            .clone()
    };
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["name"] != "schema_version")
    );
    assert_eq!(
        property("reason"),
        serde_json::json!({"name":"reason","required":true,"type":"string"})
    );
    assert!(
        list["detail"]
            .as_str()
            .unwrap()
            .contains("--pointer properties/<name>")
    );
    for pointer in [
        "properties/edits/items/properties/cell",
        "/properties/edits/items/properties/cell",
    ] {
        let result = binary()
            .args(["documents", "schema", "value-edits", "--pointer", pointer])
            .output()
            .unwrap();
        assert!(result.status.success(), "{pointer}");
        let schema: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(schema["pointer"], "/properties/edits/items/properties/cell");
        assert_eq!(schema["schema"]["type"], "string");
    }
    // A pointer that names no node tells how far it does and what is there.
    for (pointer, found, member) in [
        (
            "properties/edits/items/properties/nope",
            "/properties/edits/items/properties",
            "cell",
        ),
        ("C:/Program Files/Git/properties/edits", "", "properties"),
    ] {
        let result = binary()
            .args(["documents", "schema", "value-edits", "--pointer", pointer])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{pointer}");
        let response: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        let error = &response["error"];
        assert_eq!(error["code"], "schema_pointer_not_found", "{response}");
        assert_eq!(error["pointer"], format!("/{pointer}"));
        assert_eq!(error["found"], found);
        assert!(
            error["members"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!(member)),
            "{response}"
        );
        assert!(
            error["hint"]
                .as_str()
                .unwrap()
                .contains("properties/<name>")
        );
    }
}

#[test]
fn unsupported_commands_and_unknown_schemas_fail() {
    for args in [
        vec!["documents", "import", "missing.xlsx"],
        vec!["documents", "schema", "unknown"],
        vec!["skills", "install", "--agent", "unknown"],
    ] {
        let output = binary().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stderr.is_empty());
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["ok"], false);
        assert!(response["error"]["code"].is_string());
    }
}

#[test]
fn agent_output_rejects_ambiguous_options_and_bounds_argument_errors() {
    for args in [
        vec!["documents", "status", "--limit", "0"],
        vec!["documents", "status", "--offset", "1", "--full"],
        vec!["documents", "import", "missing.xlsx", "--offset", "1"],
        vec!["doctor", "--format", "markdown"],
        vec!["doctor", "--include-hashes=true"],
    ] {
        let output = binary().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.len() <= 16 * 1024);
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["ok"], false);
    }
    let output = binary().args(["doctor", "--bogus"]).output().unwrap();
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let message = response["error"]["message"].as_str().unwrap();
    assert!(message.contains("--bogus"), "{message}");
    assert!(!message.contains("For more information"), "{message}");
    let output = binary().arg("日本語".repeat(2000)).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["code"], "invalid_arguments");
    assert_eq!(response["error"]["truncated"], true);
    assert!(response["error"]["message"].as_str().unwrap().len() <= 1024);
}

#[test]
fn options_without_effect_are_accepted_and_reported() {
    let response = |args: &[&str]| {
        let output = binary().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let ignored = |response: &serde_json::Value| -> Vec<String> {
        response["ignored_options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|note| note["option"].as_str().unwrap().to_owned())
            .collect()
    };
    for args in [
        &["doctor", "--root", "."][..],
        &["doctor", "--root=."],
        &["--root", ".", "doctor"],
    ] {
        assert_eq!(ignored(&response(args)), ["--root"], "{args:?}");
    }
    let report = response(&[
        "doctor",
        "--include-hashes",
        "--format=json",
        "--limit",
        "3",
    ]);
    assert_eq!(
        ignored(&report),
        ["--include-hashes", "--format", "--limit"]
    );
    assert!(report["capabilities"].is_object());
    assert!(response(&["doctor"]).get("ignored_options").is_none());
}

#[test]
fn rejected_options_name_what_the_command_takes() {
    let rejected = |args: &[&str]| {
        let output = binary().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["error"]["code"], "invalid_arguments");
        response["error"].clone()
    };
    let error = rejected(&["spec", "check", "--root", "."]);
    assert_eq!(error["command"], "spec check");
    assert_eq!(error["argument"], "--root");
    let accepted = error["accepted"].as_array().unwrap();
    assert!(
        accepted.contains(&serde_json::json!("--input <INPUT>")),
        "{accepted:?}"
    );
    assert!(error.get("hint").is_none());
    // The root and the run of a workflow are taken after the subcommand too:
    // the command is refused for having no run there, not for its arguments.
    let output = binary()
        .args([
            "spec", "workflow", "status", "--root", ".", "--run-id", "none",
        ])
        .current_dir(tempfile::tempdir().unwrap().path())
        .output()
        .unwrap();
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_ne!(response["error"]["code"], "invalid_arguments", "{response}");
    let error = rejected(&["documents", "rows"]);
    assert_eq!(
        error["subcommands"],
        serde_json::json!(["insert", "delete", "move"])
    );
    // A dropped option that turns out to matter leaves the first error to report.
    let error = rejected(&["doctor", "--root", ".", "--offset", "1"]);
    assert!(error["message"].as_str().unwrap().contains("--offset"));
    let error = rejected(&["doctor", "--root", ".", "--bogus"]);
    assert_eq!(error["argument"], "--bogus");
    let error = rejected(&["spec", "check", "--root", ".", "--input", "x"]);
    assert_eq!(error["argument"], "--root");
}

#[test]
fn mistaken_subcommands_and_proposals_name_the_command_meant() {
    // The first commands weak models tried in the agent evaluation.
    let hint = |args: &[&str]| {
        let output = binary().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["error"]["code"], "invalid_arguments", "{response}");
        response["error"]["hint"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    assert!(hint(&["documents", "list"]).contains("`documents status`"));
    let read = hint(&["documents", "read", "order.xlsx"]);
    assert!(
        read.contains("`documents extraction-read <ID> --out <file>.json`"),
        "{read}"
    );
    assert!(hint(&["status"]).contains("run `documents status`"));
    let view = hint(&["documents", "view", "order.xlsx", "--format", "md", "--out"]);
    assert!(
        view.contains("writes .arp/view/<document>.html (.md with --format md)"),
        "{view}"
    );
    let sheets = hint(&["documents", "sheets", "order.xlsx"]);
    assert!(
        sheets.contains("(add, copy, delete, rename) first"),
        "{sheets}"
    );
    let twice = hint(&[
        "documents",
        "values",
        "order.xlsx",
        "order.xlsx",
        "--proposal",
        "--input",
        "x",
    ]);
    assert!(twice.contains("--proposal takes no value"), "{twice}");
    let diff = hint(&["documents", "diff", "--document", "order.xlsx"]);
    assert!(diff.contains("`documents diff <ID> --proposal`"), "{diff}");
    assert!(hint(&["documents", "bogus"]).is_empty());
}

#[test]
fn a_missing_document_tells_the_id_to_give() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("docs")).unwrap();
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/document-roundtrip/fixtures");
    for name in ["order.xlsx", "order.docx"] {
        fs::copy(fixtures.join(name), root.join("docs").join(name)).unwrap();
    }
    let run = |args: &[&str]| {
        let output = binary().current_dir(root).args(args).output().unwrap();
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    run(&["documents", "init"]);
    // Before any import, an original is told not imported, with its import.
    let unread = run(&["documents", "status", "order.xlsx"]);
    assert_eq!(unread["items"][0]["state"], "not_imported", "{unread}");
    assert_eq!(
        unread["next_actions"],
        serde_json::json!(["arp4 documents import docs/order.xlsx --adopt"])
    );
    // Read by the path of its original before import, it is told its import.
    let unread = run(&["documents", "extraction-read", "docs/order.xlsx"]);
    assert!(
        unread["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains(
                "docs/order.xlsx is not imported: `documents import docs/order.xlsx --adopt`"
            )),
        "{unread}"
    );
    let imported = run(&["documents", "import", "docs/order.xlsx", "--adopt"]);
    assert_eq!(imported["state"], "adopted_as_extracted", "{imported}");
    // Imported again, it is unchanged and gives the same base.
    let again = run(&["documents", "import", "docs/order.xlsx", "--adopt"]);
    assert_eq!(again["state"], "unchanged", "{again}");
    assert_eq!(again["base"], imported["base"], "{again}");
    assert!(
        imported["base"]
            .as_str()
            .is_some_and(|base| base.len() == 64)
            && imported["source_sha256"].is_string(),
        "{imported}"
    );
    run(&["documents", "import", "docs/order.docx"]);
    let message = |args: &[&str]| run(args)["error"]["message"].as_str().unwrap().to_owned();
    let out = root.join("read.json");
    let out = out.to_str().unwrap();
    // The path an original was imported by names it as its document ID does.
    for given in ["docs/order.xlsx", "./docs/order.xlsx"] {
        let read = run(&["documents", "extraction-read", given, "--sheet", "受注"]);
        assert_eq!(read["document_id"], "order.xlsx", "{read}");
        // What is the same for every workbook is left to --full and --out;
        // the sheet's font, which a cell without its own is in, stays.
        for key in ["parser", "schema_version", "source", "findings", "assets"] {
            assert!(read.get(key).is_none(), "{key}: {read}");
        }
        assert!(read["print_settings"].is_array(), "{read}");
        assert!(read["sheets"][0]["cell_font"].is_object(), "{read}");
    }
    let cell = run(&[
        "documents",
        "extraction-read",
        "order.xlsx",
        "--sheet",
        "受注",
        "--cell",
        "A1",
    ]);
    assert_eq!(
        cell["sheets"][0]["cells"].as_array().unwrap().len(),
        1,
        "{cell}"
    );
    assert!(cell.get("print_settings").is_none(), "{cell}");
    assert!(cell["sheets"][0].get("part").is_none(), "{cell}");
    assert!(cell["sheets"][0]["cell_font"].is_object(), "{cell}");
    let full = run(&[
        "documents",
        "extraction-read",
        "order.xlsx",
        "--sheet",
        "受注",
        "--cell",
        "A1",
        "--full",
    ]);
    assert_eq!(full["findings"][0]["code"], "R001", "{full}");
    assert!(
        full["parser"].is_string() && full["print_settings"].is_array(),
        "{full}"
    );
    let read = run(&[
        "documents",
        "rows",
        "insert",
        "docs/order.xlsx",
        "--sheet",
        "受注",
        "--after",
        "2",
        "--reason",
        "r",
        "--dry-run",
    ]);
    assert_eq!(read["document_id"], "order.xlsx", "{read}");
    for (args, expected) in [
        (
            vec![
                "documents",
                "extraction-read",
                "order.xlsx",
                "--proposal",
                "--out",
                out,
            ],
            "order.xlsx is adopted and has no proposal: leave out --proposal",
        ),
        (
            vec![
                "documents",
                "extraction-read",
                "order.docx",
                "--adopted",
                "--out",
                out,
            ],
            "order.docx is not adopted yet: leave out --adopted",
        ),
        (
            vec!["documents", "adopt", "order.xlsx"],
            "order.xlsx is adopted already and has no proposal to adopt",
        ),
        (
            vec![
                "documents",
                "record",
                "order.docx",
                "--model",
                "m",
                "--actor",
                "a",
                "--prompt",
                "Change the price",
            ],
            "--prompt names the file that holds the prompt the proposal was formed with, and Change the price is no file",
        ),
    ] {
        let found = message(&args);
        assert!(found.contains(expected), "{args:?}: {found}");
    }
    // A proposal import made that nobody changed is adopted as extracted,
    // with no record.
    let adopted = run(&["documents", "adopt", "order.docx"]);
    assert_eq!(adopted["state"], "adopted_as_extracted", "{adopted}");
    // A member the request does not take is told to be removed.
    let check = run(&["documents", "check", "order.xlsx", "--include-hashes"]);
    let item = &check["items"][0];
    let request = |version: serde_json::Value| {
        let mut value = serde_json::json!({"actor":"a","reason":"r","base":item["content"],
            "source_sha256":item["source_sha256"],
            "edits":[{"sheet":"受注","cell":"C2","before":1200.5,"after":1500}]});
        value["schema_version"] = version;
        let path = root.join("edit.json");
        fs::write(&path, value.to_string()).unwrap();
        message(&[
            "documents",
            "values",
            "order.xlsx",
            "--input",
            path.to_str().unwrap(),
        ])
    };
    let found = request(serde_json::json!("1"));
    assert!(
        found.contains("remove schema_version; the contract does not take it"),
        "{found}"
    );
    // A name without its extension is told the document it names.
    let stem = run(&["documents", "status", "order"]);
    assert_eq!(
        stem["items"][0]["error"],
        "no document or folder of that ID; the documents of that name are order.docx, order.xlsx",
        "{stem}"
    );
    // elements-read writes the pages named, by sheet name or page ID, alone.
    for (page, name) in [
        ("受注", "elements-sheet.json"),
        ("sheet-1", "elements-page.json"),
        ("1", "elements-number.json"),
    ] {
        let path = root.join(name);
        let written = run(&[
            "documents",
            "elements-read",
            "order.xlsx",
            "--sheet",
            page,
            "--out",
            path.to_str().unwrap(),
        ]);
        assert_eq!(written["pages"], 1, "{written}");
        let elements: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            elements["pages"].as_object().unwrap().len(),
            1,
            "{elements}"
        );
    }
    // Without --out, a page of the reading is returned, each cell in the
    // sheet edits name.
    let read_cells = |reply: &serde_json::Value| -> Vec<(String, serde_json::Value)> {
        let sheets = reply["sheets"].as_array().unwrap().iter();
        sheets
            .flat_map(|sheet| {
                let name = sheet["name"].as_str().unwrap().to_owned();
                let cells = sheet["cells"].as_array().unwrap().iter();
                cells.map(move |cell| (name.clone(), cell.clone()))
            })
            .collect()
    };
    let cells = run(&["documents", "extraction-read", "order.xlsx", "--limit", "2"]);
    assert_eq!(cells["state"], "read", "{cells}");
    // A reading tells the base of a value edit, as import --adopt did.
    let check = run(&["documents", "check", "order.xlsx", "--include-hashes"]);
    for key in ["base", "source_sha256"] {
        let held = if key == "base" { "content" } else { key };
        assert_eq!(cells[key], check["items"][0][held], "{key}: {cells}");
    }
    assert_eq!(cells["page"]["next_offset"], 2, "{cells}");
    // It gives the request of a value edit with its base filled in.
    assert_eq!(cells["value_edit"]["base"], cells["base"], "{cells}");
    assert_eq!(cells["value_edit"]["source_sha256"], cells["source_sha256"]);
    assert!(
        cells["value_edit"]["edits"][0].get("cell").is_some(),
        "{cells}"
    );
    assert!(
        cells["next_actions"][0]
            .as_str()
            .is_some_and(|action| action.starts_with("arp4 documents values order.xlsx --input")),
        "{cells}"
    );
    let items = read_cells(&cells);
    assert_eq!(items.len(), 2);
    assert!(
        items.iter().all(|(sheet, cell)| sheet == "受注"
            && cell["address"].is_string()
            && cell.get("sheet").is_none()),
        "{cells}"
    );
    // A limit above a page's hundred items reads as a hundred.
    let wide = run(&[
        "documents",
        "extraction-read",
        "order.xlsx",
        "--limit",
        "500",
    ]);
    assert_eq!(wide["state"], "read", "{wide}");
    assert!(read_cells(&wide).len() <= 100, "{wide}");
    // --cell reads the cells at those addresses alone.
    let cell = run(&["documents", "extraction-read", "order.xlsx", "--cell", "e2"]);
    let items = read_cells(&cell);
    assert_eq!(items.len(), 1, "{cell}");
    assert_eq!(items[0].1["address"], "E2", "{cell}");
    assert_eq!(items[0].0, "受注", "{cell}");
    let two = run(&[
        "documents",
        "extraction-read",
        "order.xlsx",
        "--cell",
        "A2,C2",
    ]);
    assert_eq!(read_cells(&two).len(), 2, "{two}");
    // A cell of the original is read by the element ID elements-read gives.
    let element = run(&[
        "documents",
        "extraction-read",
        "order.xlsx",
        "--cell",
        "cell_r2_E",
    ]);
    assert_eq!(read_cells(&element), items, "{element}");
    let other = run(&[
        "documents",
        "extraction-read",
        "order.xlsx",
        "--cell",
        "table_x",
    ]);
    assert!(
        other["error"]["message"]
            .as_str()
            .is_some_and(|message| message
                .contains("or the element ID of a cell of the original, as cell_r1_A")),
        "{other}"
    );
    // An address no page holds a value at is listed, and the others read.
    let missing = run(&[
        "documents",
        "extraction-read",
        "order.xlsx",
        "--cell",
        "E2,Z99",
    ]);
    assert_eq!(missing["ok"], true, "{missing}");
    assert_eq!(read_cells(&missing).len(), 1, "{missing}");
    assert_eq!(missing["missing"], serde_json::json!(["Z99"]), "{missing}");
    // extraction-read takes --sheet as elements-read does.
    let page = run(&[
        "documents",
        "extraction-read",
        "order.xlsx",
        "--sheet",
        "1",
        "--limit",
        "2",
    ]);
    assert_eq!(read_cells(&page)[0].0, "受注", "{page}");
    let elements = run(&[
        "documents",
        "elements-read",
        "order.xlsx",
        "--sheet",
        "受注",
    ]);
    assert!(
        elements["value_edit"]["edits"][0].get("element").is_some(),
        "{elements}"
    );
    // Each element is in its page, which names it.
    let pages = elements["pages"].as_object().unwrap();
    assert_eq!(pages.len(), 1, "{elements}");
    assert_eq!(pages["sheet-1"]["name"], "受注", "{elements}");
    let items = pages["sheet-1"]["element_metadata"].as_array().unwrap();
    assert!(
        !items.is_empty() && items.iter().all(|element| element.get("sheet").is_none()),
        "{elements}"
    );
    // The plan of an export needs no review; an output outside the project is
    // told where it goes.
    let plan = run(&["documents", "export", "order.xlsx"]);
    assert_eq!(plan["state"], "planned", "{plan}");
    let outside = std::env::temp_dir().join("arp4-outside.xlsx");
    let found = message(&[
        "documents",
        "export",
        "order.xlsx",
        "--reviewer",
        "fixture",
        "--out",
        outside.to_str().unwrap(),
    ]);
    assert!(
        found.contains("is outside the project: give --out .arp/cache/export/arp4-outside.xlsx"),
        "{found}"
    );
    // One in the project but not in its folder is told the same file there.
    let found = message(&[
        "documents",
        "export",
        "order.xlsx",
        "--reviewer",
        "fixture",
        "--out",
        root.join("order-export.xlsx").to_str().unwrap(),
    ]);
    assert!(
        found.contains(
            "order-export.xlsx is not one: give --out .arp/cache/export/order-export.xlsx"
        ),
        "{found}"
    );
    // An output there already is told the first name beside it that is free.
    let again = [
        "documents",
        "export",
        "order.xlsx",
        "--reviewer",
        "fixture",
        "--out",
        ".arp/cache/export/order-export.xlsx",
        "--no-render",
    ];
    let written = run(&again);
    assert_eq!(written["state"], "written", "{written}");
    let found = message(&again);
    assert!(
        found.contains("exists already")
            && found.contains("give --out alone")
            && found.contains("or --out .arp/cache/export/order-export-2.xlsx"),
        "{found}"
    );
    let missing = root.join("elements-missing.json");
    let found = message(&[
        "documents",
        "elements-read",
        "order.xlsx",
        "--sheet",
        "slide-9",
        "--out",
        missing.to_str().unwrap(),
    ]);
    assert!(
        found.contains(
            "order.xlsx has no page slide-9: give --sheet a page's name or number; its pages are 1: 受注"
        ),
        "{found}"
    );
    assert!(!missing.exists());
    // A command taking the document by its ID alone is told to leave out
    // --adopted and --proposal.
    for flag in ["--adopted", "--proposal"] {
        let refused = run(&["documents", "export", "order.xlsx", flag]);
        assert_eq!(
            refused["error"]["hint"],
            format!(
                "`documents export` names the document by its ID alone and takes no {flag}: leave it out"
            ),
            "{refused}"
        );
    }
    // view is told that it writes every page.
    let refused = run(&[
        "documents",
        "view",
        "order.xlsx",
        "--format",
        "md",
        "--sheet",
        "受注",
    ]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("writes the whole document to one file")),
        "{refused}"
    );
    // search is told that its words are its arguments.
    let refused = run(&["documents", "search", "order.xlsx", "--query", "商品"]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("`documents search 保持する商品`")),
        "{refused}"
    );
    // A key of a search reply's documents is told for what it is.
    let refused = run(&["documents", "extraction-read", "d3"]);
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("d3 is no document ID but, in a search reply")),
        "{refused}"
    );
    let refused = run(&["documents", "view", "d3", "--format", "md"]);
    assert!(
        refused["failed"][0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("d3 is no document ID but, in a search reply")),
        "{refused}"
    );
    // export is told that the reason goes to apply.
    let refused = run(&[
        "documents",
        "export",
        "order.xlsx",
        "--reviewer",
        "r",
        "--reason",
        "",
    ]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("`documents export` takes no --reason")),
        "{refused}"
    );
    // status is told that it always gives its summary.
    let refused = run(&["documents", "status", "--summary"]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("always gives summary")),
        "{refused}"
    );
    // A reading is told to name its sheet or page with --sheet.
    for flag in ["--page", "--slide"] {
        let refused = run(&["documents", "elements-read", "order.xlsx", flag, "1"]);
        assert!(
            refused["error"]["hint"]
                .as_str()
                .is_some_and(|hint| hint.contains(&format!("give --sheet in place of {flag}"))),
            "{refused}"
        );
    }
    // The hint of a document read by a name it does not have names no
    // option the readings lack.
    let refused = run(&["documents", "read", "order.xlsx"]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("--sheet") && !hint.contains("--page")),
        "{refused}"
    );
    // A search and a structure view are told that they take no sheet, and
    // import that it takes one original or folder.
    let refused = run(&["documents", "search", "x", "--sheet", "S"]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("--document <ID>")),
        "{refused}"
    );
    let refused = run(&["documents", "structure-read", "order.xlsx", "--sheet", "S"]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("spec structure read <ID> --sheet")),
        "{refused}"
    );
    let refused = run(&["documents", "import", "docs/a.xlsx", "docs/b.xlsx"]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("one original or one folder")),
        "{refused}"
    );
    // review is told that the reason goes to apply.
    let refused = run(&[
        "documents",
        "review",
        "order.xlsx",
        "--reviewer",
        "r",
        "--reason",
        "x",
    ]);
    assert!(
        refused["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("leave out --reason")),
        "{refused}"
    );
}

#[test]
fn argument_mistakes_are_counted_in_the_project_cache() {
    let temp = tempfile::tempdir().unwrap();
    let init = binary()
        .args(["documents", "init", "--root"])
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(init.status.success());
    for args in [
        &["spec", "check", "--root", "."][..],
        &["spec", "check", "--root", "."],
        &["doctor", "--root", "."],
    ] {
        binary()
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
    }
    let counts: serde_json::Value = serde_json::from_slice(
        &fs::read(temp.path().join(".arp/cache/argument-errors.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        counts,
        serde_json::json!({"rejected":{"spec check --root":2},"ignored":{"doctor --root":1}})
    );
    let outside = tempfile::tempdir().unwrap();
    binary()
        .args(["doctor", "--root", "."])
        .current_dir(outside.path())
        .output()
        .unwrap();
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn record_write_failure_rolls_back_changed_skills() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = tempfile::tempdir().unwrap();
    skills::install(temp.path(), Agent::Claude, &[]).unwrap();
    let marker = temp.path().join(".arp/skills.json");
    // A record of another build: the installation has it to write again.
    fs::write(&marker, b"{}").unwrap();
    let before = fs::read(&marker).unwrap();
    let _guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&marker)
        .unwrap();
    assert!(skills::install(temp.path(), Agent::Github, &[]).is_err());
    assert!(!temp.path().join(".github").exists());
    assert_eq!(fs::read(&marker).unwrap(), before);
    assert!(!temp.path().join(".arp/skills.lock").exists());
}

#[cfg(windows)]
#[test]
fn directory_junction_cannot_redirect_installation() {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let junction = temp.path().join(".github");
    let status = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&junction)
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let result = skills::install(temp.path(), Agent::Github, &[]);
    fs::remove_dir(&junction).unwrap();
    assert!(result.unwrap_err().to_string().contains("link"));
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn init_tells_in_the_project_folder_how_its_documents_are_read() {
    let temp = tempfile::tempdir().unwrap();
    let init = || {
        let output = binary()
            .args(["documents", "init", "--root"])
            .arg(temp.path())
            .output()
            .unwrap();
        assert!(output.status.success());
    };
    init();
    let readme = temp.path().join(".arp/README.md");
    let text = fs::read_to_string(&readme).unwrap();
    assert!(text.contains("arp4 documents search"), "{text}");
    // A README the user has changed is kept.
    fs::write(&readme, "ours\n").unwrap();
    init();
    assert_eq!(fs::read_to_string(&readme).unwrap(), "ours\n");
}

/// The frontmatter of a bundled agent file, as its lines.
fn frontmatter(body: &[u8]) -> Vec<&str> {
    let text = std::str::from_utf8(body).unwrap();
    let rest = text.strip_prefix("---\n").unwrap();
    rest[..rest.find("\n---\n").unwrap()].lines().collect()
}

#[test]
fn delegated_agents_are_granted_files_and_a_shell_and_nothing_else() {
    let mut claude = 0;
    let mut github = 0;
    for asset in skills::bundled() {
        if asset.path.starts_with(".claude/agents/") {
            let lines = frontmatter(asset.body);
            let tools = lines
                .iter()
                .find_map(|line| line.strip_prefix("tools: "))
                .unwrap_or_else(|| panic!("{} grants every tool", asset.path));
            let mut granted: Vec<&str> = tools.split(", ").collect();
            granted.sort_unstable();
            // No Agent (a delegated agent does not delegate further), no
            // WebFetch or WebSearch, no MCP tool.
            assert_eq!(
                granted,
                [
                    "Bash",
                    "Edit",
                    "Glob",
                    "Grep",
                    "PowerShell",
                    "Read",
                    "Write"
                ],
                "{}",
                asset.path
            );
            claude += 1;
        } else if asset.path.starts_with(".github/agents/") {
            let lines = frontmatter(asset.body);
            assert!(
                lines.contains(&r#"tools: ["read", "edit", "search", "execute"]"#),
                "{}: {lines:?}",
                asset.path
            );
            assert!(lines.contains(&"user-invocable: false"), "{}", asset.path);
            github += 1;
        }
    }
    assert_eq!((claude, github), (4, 4));
}
