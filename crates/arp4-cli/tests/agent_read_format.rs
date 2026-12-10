use arp4_cli::{agent_format::AgentFormat, data, project};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn cli(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn configuration_defaults_selects_and_validates_reading_format() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(
        project::agent_read_format(temp.path()).unwrap(),
        AgentFormat::Toon
    );
    project::init(temp.path(), "docs").unwrap();
    let path = temp.path().join(".arp/config.yml");
    let mut config = data::read(&path, None).unwrap();
    assert_eq!(config["agent_read_format"], "toon");
    config.as_object_mut().unwrap().remove("agent_read_format");
    data::write(&path, &config).unwrap();
    assert_eq!(
        project::agent_read_format(temp.path()).unwrap(),
        AgentFormat::Toon
    );
    config["agent_read_format"] = json!("json");
    data::write(&path, &config).unwrap();
    assert_eq!(
        project::agent_read_format(temp.path()).unwrap(),
        AgentFormat::Json
    );
    config["agent_read_format"] = json!("toml");
    data::write(&path, &config).unwrap();
    assert!(project::open(temp.path()).is_err());
    assert!(project::agent_read_format(temp.path()).is_err());
}

#[test]
fn default_agent_reads_toon_but_control_and_submission_remain_json() {
    let temp = tempfile::tempdir().unwrap();
    project::init(temp.path(), "docs").unwrap();
    let input = json!({"schema_version":1,"structure_requirements":{"doc":[]},"revisions":{"doc":"a".repeat(64)},
        "sources":[{"id":data::hash(&data::encoded(&json!(["doc","/lines/0"]))),"document":"doc","location":"/lines/0",
        "text":"ログインは有効。条件と例外を保持する。","context":{"sheet":"仕様","row":1,"column":1,"cell":"A1","number_format":"General"}}],"warnings":[]});
    data::write(&temp.path().join("input.json"), &input).unwrap();
    let init = cli(
        temp.path(),
        &["spec", "workflow", "init", "--input", "input.json"],
    );
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stdout)
    );
    let status: Value = serde_json::from_slice(&init.stdout).unwrap();
    let task = status["tasks"][0]["task_ref"].as_str().unwrap();
    let read_args = [
        "spec",
        "workflow",
        "read",
        "--task",
        task,
        "--pointer",
        "packet",
        "--max-bytes",
        "4096",
    ];
    let reading = cli(temp.path(), &read_args);
    assert!(
        reading.status.success(),
        "{}",
        String::from_utf8_lossy(&reading.stdout)
    );
    let text = String::from_utf8(reading.stdout).unwrap();
    assert!(text.contains("format: toon"), "{text}");
    assert!(text.contains("ログインは有効"), "{text}");
    assert!(text.len() <= 4096);
    assert!(serde_json::from_str::<Value>(&text).is_err());
    let validation = cli(
        temp.path(),
        &[
            "spec",
            "workflow",
            "validate-reply",
            "--task",
            task,
            "--json",
            "{}",
        ],
    );
    assert!(!validation.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&validation.stdout).unwrap()["ok"],
        false
    );

    let packet = cli(
        temp.path(),
        &[
            "spec",
            "semantic",
            "packet",
            "--root",
            temp.path().to_str().unwrap(),
            "--input",
            "input.json",
            "--document",
            "doc",
            "--out",
            "task.txt",
        ],
    );
    assert!(
        packet.status.success(),
        "{}",
        String::from_utf8_lossy(&packet.stdout)
    );
    let task_text = fs::read_to_string(temp.path().join("task.txt")).unwrap();
    assert!(task_text.contains("following toon evidence"));
    assert!(task_text.contains("sources:"));

    let path = temp.path().join(".arp/config.yml");
    let mut config = data::read(&path, None).unwrap();
    config["agent_read_format"] = json!("json");
    data::write(&path, &config).unwrap();
    let reading = cli(temp.path(), &read_args);
    assert!(reading.status.success());
    let read: Value = serde_json::from_slice(&reading.stdout).unwrap();
    assert_eq!(read["format"], "json");
    assert_eq!(read["value"]["document"], "doc");
    let packet = cli(
        temp.path(),
        &[
            "spec",
            "semantic",
            "packet",
            "--input",
            "input.json",
            "--document",
            "doc",
            "--out",
            "task-json.txt",
        ],
    );
    assert!(packet.status.success());
    assert!(
        fs::read_to_string(temp.path().join("task-json.txt"))
            .unwrap()
            .contains("following json evidence")
    );
}
