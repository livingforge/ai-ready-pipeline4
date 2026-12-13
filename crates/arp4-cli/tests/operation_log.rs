//! The operation log: what `.arp/log` records of the commands that change a
//! project, and what it leaves out.
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn arp(root: &Path, args: &[&str]) -> (bool, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(args)
        .arg("--root")
        .arg(root)
        .env_remove("ARP4_ACTOR")
        .env_remove("ARP4_SESSION")
        .output()
        .unwrap();
    let answer = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stdout)));
    (output.status.success(), answer)
}

/// The lines of the project's log, in the order written.
fn lines(root: &Path) -> Vec<Value> {
    let folder = root.join(".arp/log");
    let mut files: Vec<_> = match fs::read_dir(&folder) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
            .collect(),
        Err(_) => return vec![],
    };
    files.sort();
    files
        .iter()
        .flat_map(|path| {
            fs::read_to_string(path)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect::<Vec<Value>>()
        })
        .collect()
}

fn project() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("docs")).unwrap();
    fs::write(temp.path().join("docs/note.txt"), "first line\n").unwrap();
    let (ok, _) = arp(temp.path(), &["documents", "init"]);
    assert!(ok);
    temp
}

#[test]
fn changing_commands_are_recorded_with_who_and_how_they_ended() {
    let temp = project();
    let root = temp.path();
    let (ok, _) = arp(root, &["documents", "import", "docs/note.txt", "--adopt"]);
    assert!(ok);
    let (ok, _) = arp(
        root,
        &["documents", "review", "note.txt", "--reviewer", "佐藤"],
    );
    assert!(ok);

    let written = lines(root);
    let commands: Vec<&str> = written
        .iter()
        .map(|record| record["command"].as_str().unwrap())
        .collect();
    assert_eq!(
        commands,
        ["documents init", "documents import", "documents review"]
    );
    for record in &written {
        arp4_cli::data::validate("operation-record", record).unwrap();
        assert_eq!(record["outcome"], "done", "{record}");
        assert_eq!(record["version"], env!("CARGO_PKG_VERSION"));
    }
    let review = &written[2];
    assert_eq!(review["actor"], "佐藤");
    assert_eq!(review["document"], "note.txt");
    // Given no session, the commands that follow each other share the one
    // the CLI issued to the first.
    for record in &written {
        assert_eq!(record["session_source"], "issued", "{record}");
        assert_eq!(record["session"], written[0]["session"], "{record}");
    }
    assert_eq!(written[0]["session"].as_str().unwrap().len(), 36);
    // Every record has its own ID.
    assert_ne!(written[0]["id"], written[1]["id"]);
}

#[test]
fn reading_commands_and_dry_runs_leave_the_log_as_it_is() {
    let temp = project();
    let root = temp.path();
    let (ok, _) = arp(root, &["documents", "import", "docs/note.txt", "--adopt"]);
    assert!(ok);
    let before = lines(root).len();
    for command in [
        &["documents", "status"][..],
        &["documents", "check"],
        &["documents", "search", "first"],
        &["documents", "log"],
        &["documents", "extraction-read", "note.txt"],
        // Without --dry-run this one is recorded, also when it is refused.
        &[
            "documents",
            "operations",
            "remove",
            "note.txt",
            "--id",
            "absent",
            "--dry-run",
        ],
    ] {
        arp(root, command);
    }
    assert_eq!(lines(root).len(), before);
}

#[test]
fn a_command_that_fails_is_recorded_as_failed_with_its_error() {
    let temp = project();
    let root = temp.path();
    let (ok, _) = arp(
        root,
        &["documents", "review", "absent.txt", "--reviewer", "佐藤"],
    );
    assert!(!ok);
    let written = lines(root);
    let record = written.last().unwrap();
    assert_eq!(record["command"], "documents review");
    assert_eq!(record["outcome"], "failed");
    assert!(
        record["detail"]
            .as_str()
            .unwrap()
            .contains("document not found"),
        "{record}"
    );
    arp4_cli::data::validate("operation-record", record).unwrap();

    // A check for trouble reads the records that did not end done.
    let all = arp(root, &["documents", "log"]).1;
    let troubled = arp(
        root,
        &[
            "documents",
            "log",
            "--outcome",
            "failed",
            "--outcome",
            "refused",
        ],
    )
    .1;
    let outcomes = |listed: &Value| -> Vec<String> {
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["outcome"].as_str().unwrap().to_owned())
            .collect()
    };
    assert!(outcomes(&all).contains(&"done".to_owned()), "{all}");
    assert_eq!(outcomes(&troubled), ["failed"], "{troubled}");
}

#[test]
fn the_caller_names_the_actor_and_the_session_by_environment() {
    let temp = project();
    let root = temp.path();
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "import", "docs/note.txt", "--adopt", "--root"])
        .arg(root)
        .env("ARP4_ACTOR", "nightly-import")
        .env("ARP4_SESSION", "run-42")
        .output()
        .unwrap();
    assert!(output.status.success());
    let written = lines(root);
    let record = written.last().unwrap();
    assert_eq!(record["actor"], "nightly-import");
    assert_eq!(record["session"], "run-42");
    assert_eq!(record["session_source"], "given");

    // A command given no session does not join the one a caller named.
    let (ok, _) = arp(
        root,
        &["documents", "review", "note.txt", "--reviewer", "佐藤"],
    );
    assert!(ok);
    let written = lines(root);
    let record = written.last().unwrap();
    assert_eq!(record["session_source"], "issued");
    assert_ne!(record["session"], "run-42");
    assert_ne!(record["session"], written[0]["session"]);
}

/// Sets the time the newest record of the log ended.
fn set_last_time(root: &Path, at: &str) {
    let mut files: Vec<_> = fs::read_dir(root.join(".arp/log"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    files.sort();
    let path = files.last().unwrap();
    let text = fs::read_to_string(path).unwrap();
    let mut records: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    records.last_mut().unwrap()["at"] = at.into();
    let lines: Vec<String> = records.iter().map(|record| record.to_string()).collect();
    fs::write(path, lines.join("\n") + "\n").unwrap();
}

#[test]
fn an_issued_session_ends_when_no_command_follows_and_log_reads_one_session() {
    let temp = project();
    let root = temp.path();
    let (ok, _) = arp(root, &["documents", "import", "docs/note.txt", "--adopt"]);
    assert!(ok);
    // The work before is long over: the next command begins a session.
    set_last_time(root, "2026-01-01T00:00:00Z");
    let (ok, _) = arp(
        root,
        &["documents", "review", "note.txt", "--reviewer", "佐藤"],
    );
    assert!(ok);
    let (ok, _) = arp(
        root,
        &["documents", "review", "absent.txt", "--reviewer", "佐藤"],
    );
    assert!(!ok);
    let written = lines(root);
    let (earlier, later) = (&written[1]["session"], &written[2]["session"]);
    assert_eq!(written[0]["session"], *earlier);
    assert_ne!(earlier, later);
    assert_eq!(written[3]["session"], *later);

    let commands = |listed: &Value| -> Vec<String> {
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["command"].as_str().unwrap().to_owned())
            .collect()
    };
    let of_later = arp(
        root,
        &["documents", "log", "--session", later.as_str().unwrap()],
    )
    .1;
    assert_eq!(
        commands(&of_later),
        ["documents review", "documents review"]
    );
    let of_earlier = arp(
        root,
        &["documents", "log", "--session", earlier.as_str().unwrap()],
    )
    .1;
    assert_eq!(
        commands(&of_earlier),
        ["documents init", "documents import"]
    );
    // --since leaves out the import moved to the start of the year.
    let recent = arp(root, &["documents", "log", "--since", "2026-06-01"]).1;
    assert_eq!(recent["page"]["total"], 3, "{recent}");

    // What a check for trouble reads: the counts of what the log holds.
    let (ok, counted) = arp(root, &["documents", "log", "--summary"]);
    assert!(ok);
    assert_eq!(counted["records"], 4, "{counted}");
    assert_eq!(
        counted["outcomes"],
        serde_json::json!({"done": 3, "refused": 0, "failed": 1})
    );
    assert_eq!(counted["actors"], serde_json::json!({"佐藤": 2}));
    assert_eq!(counted["without_actor"], 2);
    assert_eq!(counted["sessions"], 2);
    assert_eq!(counted["first_at"], "2026-01-01T00:00:00Z");
    let (ok, refused) = arp(root, &["documents", "log", "--since", "yesterday"]);
    assert!(!ok, "{refused}");
}

#[test]
fn a_record_that_cannot_be_written_is_told_by_exit_code_and_on_standard_error() {
    let temp = project();
    let root = temp.path();
    // The log's folder cannot be made where a file has its name.
    fs::remove_dir_all(root.join(".arp/log")).unwrap();
    fs::write(root.join(".arp/log"), "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "import", "docs/note.txt", "--adopt", "--root"])
        .arg(root)
        .env_remove("ARP4_SESSION")
        .output()
        .unwrap();
    // The command did its work and says so; the exit code tells that the
    // log has no record of it.
    assert_eq!(output.status.code(), Some(3));
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["ok"], true, "{answer}");
    let told: Value = String::from_utf8_lossy(&output.stderr)
        .lines()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .expect("a line of JSON on standard error");
    assert_eq!(told["code"], "operation_log_not_written");
    assert_eq!(told["record"]["command"], "documents import");
    assert_eq!(told["record"]["outcome"], "done");
    arp4_cli::data::validate("operation-record", &told["record"]).unwrap();

    // A command that failed keeps its own exit code.
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args([
            "documents",
            "review",
            "absent.txt",
            "--reviewer",
            "佐藤",
            "--root",
        ])
        .arg(root)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn log_lists_the_newest_first_and_by_document() {
    let temp = project();
    let root = temp.path();
    fs::write(root.join("docs/other.txt"), "second\n").unwrap();
    for name in ["note.txt", "other.txt"] {
        let (ok, _) = arp(
            root,
            &["documents", "import", &format!("docs/{name}"), "--adopt"],
        );
        assert!(ok);
        let (ok, _) = arp(root, &["documents", "review", name, "--reviewer", "佐藤"]);
        assert!(ok);
    }
    let (ok, all) = arp(root, &["documents", "log"]);
    assert!(ok);
    let items = all["items"].as_array().unwrap();
    assert_eq!(all["page"]["total"], 5);
    assert_eq!(items[0]["command"], "documents review");
    assert_eq!(items[0]["document"], "other.txt");
    assert_eq!(items[4]["command"], "documents init");

    let (ok, one) = arp(root, &["documents", "log", "note.txt"]);
    assert!(ok);
    let items = one["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["command"], "documents review");
    assert_eq!(items[0]["document"], "note.txt");
}

#[test]
fn a_long_argument_is_cut_and_passwords_are_never_on_the_line() {
    let temp = project();
    let root = temp.path();
    let long = "x".repeat(2_000);
    // The command is refused or fails; what matters is what the log keeps.
    arp(
        root,
        &["documents", "review", "note.txt", "--reviewer", &long],
    );
    let written = lines(root);
    let record = written.last().unwrap();
    let kept = record["arguments"][4].as_str().unwrap();
    assert_eq!(kept.chars().count(), 501);
    assert!(kept.ends_with('…'));
    // unprotect reads passwords from standard input only: the option takes
    // no value, so no password can be given, or recorded, as an argument.
    let (ok, answer) = arp(
        root,
        &[
            "documents",
            "unprotect",
            "docs",
            "--approved-by",
            "佐藤",
            "--password-stdin=secret",
        ],
    );
    assert!(!ok);
    assert_eq!(answer["error"]["code"], "invalid_arguments");
    assert!(
        !fs::read_to_string(
            root.join(".arp/log").join(
                fs::read_dir(root.join(".arp/log"))
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name())
                    .find(|name| name.to_string_lossy().ends_with(".jsonl"))
                    .unwrap()
            )
        )
        .unwrap()
        .contains("secret")
    );
}

#[test]
fn the_logs_of_two_branches_merge_as_the_lines_of_both() {
    let temp = project();
    let attributes = fs::read_to_string(temp.path().join(".arp/log/.gitattributes")).unwrap();
    assert_eq!(attributes, "*.jsonl merge=union\n");
}
