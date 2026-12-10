use arp4_cli::data::hash;
use serde_json::json;
use std::{fs, process::Command};

#[test]
fn configured_export_discovers_parent_config_and_publishes_historical_run() {
    let temp = tempfile::tempdir().unwrap();
    let child = temp.path().join("nested");
    fs::create_dir(&child).unwrap();
    arp4_cli::project::init(temp.path(), "docs").unwrap();
    let root = temp.path().join(".arp/work/workflow/current");
    fs::create_dir_all(root.join("objects")).unwrap();
    let digest = hash(b"completed design");
    fs::write(
        root.join(format!("objects/{digest}.json")),
        b"completed design",
    )
    .unwrap();
    let state = json!({"engine":"arp4-rust","version":1,"binary_hash":"historical","status":"complete","exports":{"design.md":digest}});
    fs::write(root.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_arp4"))
            .current_dir(&child)
            .args(args)
            .output()
            .unwrap()
    };
    let result = run(&["spec", "workflow", "export"]);
    assert!(
        result.status.success(),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let output = temp.path().join(".arp/cache/output/design.md");
    assert_eq!(fs::read_to_string(&output).unwrap(), "completed design");
    let mut incomplete = state;
    incomplete["status"] = json!("blocked");
    fs::write(
        root.join("state.json"),
        serde_json::to_vec(&incomplete).unwrap(),
    )
    .unwrap();
    assert!(!run(&["spec", "workflow", "export"]).status.success());
    assert_eq!(fs::read_to_string(output).unwrap(), "completed design");
    assert!(
        !run(&["spec", "workflow", "--run-id", "../outside", "export"])
            .status
            .success()
    );
}

#[test]
fn discovery_stops_at_nested_git_repository_and_worktree_boundaries() {
    let temp = tempfile::tempdir().unwrap();
    arp4_cli::project::init(temp.path(), "docs").unwrap();
    let child = temp.path().join("child");
    fs::create_dir(&child).unwrap();
    assert_eq!(
        arp4_cli::project::discover(&child).unwrap(),
        dunce::canonicalize(temp.path()).unwrap()
    );
    fs::write(child.join(".git"), "gitdir: ../elsewhere").unwrap();
    assert!(arp4_cli::project::discover(&child).is_err());
    fs::remove_file(child.join(".git")).unwrap();
    fs::create_dir(child.join(".git")).unwrap();
    assert!(arp4_cli::project::discover(&child).is_err());
    arp4_cli::project::init(&child, "specifications").unwrap();
    assert_eq!(
        arp4_cli::project::discover(&child).unwrap(),
        dunce::canonicalize(child).unwrap()
    );
}

#[test]
fn initialization_only_creates_arp_and_rejects_external_sources() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("docs")).unwrap();
    fs::write(temp.path().join("docs/README.md"), "existing").unwrap();
    assert!(arp4_cli::project::init(temp.path(), "../outside").is_err());
    assert!(arp4_cli::project::init(temp.path(), "C:/outside").is_err());
    arp4_cli::project::init(temp.path(), "docs").unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("docs/README.md")).unwrap(),
        "existing"
    );
    assert!(!temp.path().join("AGENTS.md").exists());
    assert!(!temp.path().join("knowledge").exists());
    assert!(!temp.path().join("arp4.toml").exists());
}
