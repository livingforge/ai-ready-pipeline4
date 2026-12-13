use crate::support::document_fixture;
use crate::support::hard_cases;
use arp4_cli::{
    data,
    documents::{
        Store,
        search::{FormatFilter, SearchOptions, SearchResult},
    },
};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path, process::Command};

struct Project {
    _temp: tempfile::TempDir,
    store: Store,
}

#[test]
#[ignore = "manual search performance measurement"]
fn benchmark_repeated_batch_queries() {
    use std::time::Instant;

    let p = Project::new();
    for i in 0..60 {
        let path = p.store.root.join("docs").join(format!("doc-{i:03}.md"));
        fs::write(
            &path,
            format!("# Document {i}\n\n{}", "common evidence line\n".repeat(30)),
        )
        .unwrap();
        p.store.import(&path).unwrap();
        p.store
            .record(
                &format!("doc-{i:03}.md"),
                "test",
                "test",
                &p.store.root.join("prompt.txt"),
            )
            .unwrap();
        p.store.adopt(&format!("doc-{i:03}.md")).unwrap();
    }
    p.store.refresh_search_index(false).unwrap();
    let queries = ["common"; 32];
    let mut elapsed = Vec::new();
    for _ in 0..7 {
        let started = Instant::now();
        let batch = p
            .store
            .search_many(
                &queries,
                SearchOptions {
                    limit: Some(20),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(batch.results.len(), 32);
        assert!(
            batch
                .results
                .iter()
                .all(|r| r.total == batch.results[0].total && r.items == batch.results[0].items)
        );
        elapsed.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    elapsed.sort_by(f64::total_cmp);
    eprintln!(
        "repeated_batch_median_ms={:.2} hits={}",
        elapsed[3],
        p.search("common").total
    );
    let absent: Vec<_> = (0..32).map(|i| format!("absent{i}")).collect();
    let absent: Vec<_> = absent.iter().map(String::as_str).collect();
    let mut elapsed = Vec::new();
    for _ in 0..7 {
        let started = Instant::now();
        let batch = p
            .store
            .search_many(&absent, SearchOptions::default())
            .unwrap();
        assert!(batch.results.iter().all(|result| result.total == 0));
        elapsed.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    elapsed.sort_by(f64::total_cmp);
    eprintln!("distinct_absent_batch_median_ms={:.2}", elapsed[3]);
}

#[test]
fn search_refreshes_a_missing_or_stale_index_first() {
    let p = Project::new();
    let index = p.store.arp.join("cache/search/index.sqlite");
    assert!(!index.exists());
    let empty = p.search("alpha");
    assert!(empty.index_refreshed);
    assert_eq!((empty.total, empty.indexed_documents), (0, 0));
    assert!(index.exists());

    // A document adopted since is indexed by the next search.
    let path = p.store.root.join("docs/a.md");
    fs::write(&path, "alpha\n").unwrap();
    p.store.import(&path).unwrap();
    p.store
        .record("a.md", "test", "test", &p.store.root.join("prompt.txt"))
        .unwrap();
    p.store.adopt("a.md").unwrap();
    let first = p.search("alpha");
    assert!(first.index_refreshed);
    assert_eq!((first.total, first.refreshed_documents), (1, 1));
    // Nothing changed: the index is read as it is.
    let index_before = fs::read(&index).unwrap();
    let again = p.search("alpha");
    assert!(!again.index_refreshed);
    assert_eq!(again.revision, first.revision);
    assert_eq!(fs::read(&index).unwrap(), index_before);
    let response = p.cli(&["search", "alpha"], true);
    assert_eq!(response["summary"]["source_checked_this_search"], false);

    // An original changed outside ARP refreshes the index first.
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, "bravo\n").unwrap();
    let response = p.cli(&["search", "alpha"], true);
    assert_eq!(response["summary"]["source_checked_this_search"], true);
    assert_eq!(response["summary"]["refreshed_documents"], 1);
    let current = p.search("alpha");
    assert!(!current.index_refreshed);
    assert_ne!(current.revision, first.revision);
    assert_eq!(current.items[0]["state"]["source_current"], false);

    // A change keeping the size and modification time is found by an
    // explicit refresh, which reads every byte.
    fs::write(&path, "alpha\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    p.search("alpha");
    fs::write(&path, "bravo\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let kept = p.search("alpha");
    assert!(!kept.index_refreshed);
    assert_eq!(kept.items[0]["state"]["source_current"], true);
    let update = p.cli(&["search-refresh"], true);
    assert_eq!(update["refreshed_documents"], 1);
    assert_eq!(p.search("alpha").items[0]["state"]["source_current"], false);

    // A removed document leaves the index with the next search.
    fs::remove_file(&path).unwrap();
    p.store.remove("a.md", false).unwrap();
    let removed = p.search("alpha");
    assert!(removed.index_refreshed);
    assert_eq!((removed.total, removed.indexed_documents), (0, 0));
}

#[test]
fn batch_matches_single_search_and_pins_order_and_evidence() {
    let p = Project::new();
    p.add(
        "a.md",
        "# API\n\nauthentication required\n\ntimeout 30 seconds\n",
    );
    let texts = [
        "authentication",
        "timeout",
        "absentneedle",
        "authentication",
    ];
    let batch = p
        .store
        .search_many(&texts, SearchOptions::default())
        .unwrap();
    assert_eq!(batch.results.len(), texts.len());
    assert!(batch.results.iter().all(|r| r.refreshed_documents == 0));
    for (text, result) in texts.iter().zip(&batch.results) {
        let single = p.search(text);
        assert_eq!(single.items, result.items);
        assert_eq!(single.total, result.total);
        assert_eq!(single.revision, result.revision);
        assert_eq!(single.query_terms, result.query_terms);
    }
    let options = || SearchOptions {
        limit: Some(1),
        revision: Some(&batch.revision),
        ..Default::default()
    };
    assert!(p.store.search_many(&texts, options()).is_ok());
    assert!(
        p.store
            .search_many(&["timeout", "authentication"], options())
            .is_err()
    );
    // A changed original refreshes the index, and the revision with it.
    fs::write(p.store.root.join("docs/a.md"), "changed original").unwrap();
    assert!(p.store.search_many(&texts, options()).is_err());
    let fresh = p
        .store
        .search_many(&texts, SearchOptions::default())
        .unwrap();
    assert_eq!(fresh.results[0].items[0]["state"]["source_current"], false);
    assert!(p.store.search_many(&[], SearchOptions::default()).is_err());
    assert!(
        p.store
            .search_many(&["timeout"; 33], SearchOptions::default())
            .is_err()
    );
    assert!(
        p.store
            .search_many(&["timeout", " "], SearchOptions::default())
            .is_err()
    );
}

#[test]
fn batch_cli_keeps_every_query_and_reports_partial_failure() {
    let p = Project::new();
    p.add("a.md", "authentication timeout\n");
    let result = p.cli(
        &[
            "search",
            "authentication",
            "missingneedle",
            "--full",
            "--profile",
        ],
        true,
    );
    data::validate("search-batch", &result).unwrap();
    assert_eq!(result["queries"][0]["query"], "authentication");
    assert_eq!(result["queries"][1]["page"]["total"], 0);
    let revision = result["revision"].as_str().unwrap();
    let page = p.cli(
        &[
            "search",
            "authentication",
            "missingneedle",
            "--limit",
            "1",
            "--revision",
            revision,
        ],
        true,
    );
    assert_eq!(page["revision"], revision);
    assert!(page["summary"].is_object());
    assert!(page["queries"][0].get("summary").is_none());
    let compact = &page["queries"][0]["items"][0];
    for key in ["score", "match", "extraction_sha256", "extraction_path"] {
        assert!(compact.get(key).is_none(), "{key}");
    }
    assert!(compact["sources"][0].get("text").is_none());
    assert!(compact["text"].is_string());
    let full = &result["queries"][0]["items"][0];
    assert!(full.get("extraction_sha256").is_none());
    for item in [compact, full] {
        assert!(item["state"].get("source_sha256").is_none());
        assert!(item["state"].get("content_sha256").is_none());
    }
    assert!(result["queries"][0]["revision"].is_string());
    let score = result["queries"][0]["items"][0]["score"].as_f64().unwrap();
    assert_eq!(format!("{score:.2e}").parse::<f64>().unwrap(), score);
    let mut args = vec!["search"];
    args.extend(["authentication"; 32]);
    let many = p.cli(&args, true);
    assert_eq!(many["queries"].as_array().unwrap().len(), 32);
    fs::write(
        p.store.document("a.md").unwrap().join("extraction.json"),
        "{}",
    )
    .unwrap();
    p.store.refresh_search_index(false).unwrap();
    let failed = p.cli(&["search", "authentication", "timeout"], false);
    assert_eq!(failed["failed"].as_array().unwrap().len(), 1);
    for query in failed["queries"].as_array().unwrap() {
        assert_eq!(query["ok"], false);
        assert!(query.get("failed").is_none());
        assert_eq!(query["page"]["total"], 0);
    }
}

#[cfg(any(windows, unix))]
#[test]
fn directory_links_are_rejected_even_after_cache_warmup() {
    let p = Project::new();
    p.add("a.md", "認証を確認。\n");
    p.add("b.md", "認証を維持。\n");
    assert_eq!(p.search("認証").total, 2);
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "検索対象外").unwrap();
    let link = p.store.document("a.md").unwrap().join("linked");
    #[cfg(windows)]
    {
        let result = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    p.store.refresh_search_index(false).unwrap();
    let result = p.search("認証");
    #[cfg(windows)]
    fs::remove_dir(&link).unwrap();
    #[cfg(unix)]
    fs::remove_file(&link).unwrap();
    assert_eq!(result.total, 1);
    assert_eq!(result.items[0]["document_id"], "b.md");
    assert_eq!(result.failed.len(), 1);
    assert!(
        result.failed[0]["reason"]
            .as_str()
            .unwrap()
            .contains("links are not allowed")
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("secret.txt")).unwrap(),
        "検索対象外"
    );
}

#[test]
fn parallel_integrity_preserves_order_and_excludes_only_invalid_documents() {
    let p = Project::new();
    for i in 0..12 {
        p.add(
            &format!("group/doc-{i:02}.md"),
            &format!("認証の条件 {i}。\n"),
        );
    }
    let first = p.search("認証");
    assert_eq!(first.total, 12);
    assert_eq!(first.refreshed_documents, 0);
    for _ in 0..3 {
        let again = p.search("認証");
        assert_eq!(again.refreshed_documents, 0);
        assert_eq!(again.revision, first.revision);
        assert_eq!(again.items, first.items);
    }
    fs::remove_file(
        p.store
            .document("group/doc-03.md")
            .unwrap()
            .join("formation.json"),
    )
    .unwrap();
    fs::write(
        p.store.root.join("docs/group/doc-08.md"),
        "認可の条件 8。\n",
    )
    .unwrap();
    let refreshed = p.store.refresh_search_index(false).unwrap();
    assert_eq!(refreshed.refreshed_documents, 1);
    let checked = p.search("認証");
    assert_eq!(checked.total, 11);
    assert_eq!(checked.failed.len(), 1);
    assert_eq!(checked.failed[0]["document_id"], "group/doc-03.md");
    assert_eq!(checked.refreshed_documents, 0);
    assert_eq!(
        checked
            .items
            .iter()
            .find(|i| i["document_id"] == "group/doc-08.md")
            .unwrap()["state"]["source_current"],
        false
    );
}

#[test]
fn profiling_preserves_stdout_and_accounts_for_elapsed_time() {
    let p = Project::new();
    p.add("profile.md", "タイムアウトは30秒。\n");
    p.search("タイムアウト");
    let expected = p.cli(&["search", "タイムアウト", "--limit", "1"], true);
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(&p.store.root)
        .args(["search", "タイムアウト", "--limit", "1", "--profile"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        expected
    );
    let timing: Value = serde_json::from_slice(&output.stderr).unwrap();
    data::validate("search-profile", &timing).unwrap();
    let sum: f64 = [
        "setup_ms",
        "integrity_ms",
        "index_update_ms",
        "sql_ms",
        "response_ms",
        "other_ms",
    ]
    .iter()
    .map(|k| timing[k].as_f64().unwrap())
    .sum();
    assert!((sum - timing["total_ms"].as_f64().unwrap()).abs() < 0.001);
    assert!(timing["integrity_ms"].as_f64().unwrap() > 0.0);
    assert!(timing["sql_ms"].as_f64().unwrap() > 0.0);
    assert!(timing["response_ms"].as_f64().unwrap() > 0.0);
}

#[test]
fn identical_size_and_timestamp_changes_still_invalidate_cached_references() {
    let p = Project::new();
    p.add("a.md", "認証は必須。\n");
    p.search("認証");
    let source = p.store.root.join("docs/a.md");
    let modified = fs::metadata(&source).unwrap().modified().unwrap();
    let length = fs::metadata(&source).unwrap().len();
    fs::write(&source, "認可は必須。\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&source)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(fs::metadata(&source).unwrap().len(), length);
    p.store.refresh_search_index(false).unwrap();
    let result = p.search("認証");
    assert_eq!(result.refreshed_documents, 0);
    assert_eq!(result.items[0]["state"]["source_current"], false);
    assert_eq!(p.search("認証").refreshed_documents, 0);

    let extraction = p.store.document("a.md").unwrap().join("extraction.json");
    let modified = fs::metadata(&extraction).unwrap().modified().unwrap();
    let raw = fs::read_to_string(&extraction).unwrap();
    let changed = raw.replace("認証", "認可");
    assert_ne!(raw, changed);
    assert_eq!(raw.len(), changed.len());
    fs::write(&extraction, changed).unwrap();
    fs::File::options()
        .write(true)
        .open(&extraction)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    p.store.refresh_search_index(false).unwrap();
    let result = p.search("認証");
    assert_eq!(result.failed.len(), 1);
    assert_eq!(result.total, 0);
}

#[test]
fn repeated_passages_are_deferred_without_losing_sources_or_paging() {
    let p = Project::new();
    p.add("a.md", "# 設計\n\nタイムアウトは30秒。\n\nタイムアウトは30秒。\n\nタイムアウトは30秒。\n\nタイムアウトは60秒。\n");
    p.add("b.md", "タイムアウトは30秒。\n");
    let all = p.search("タイムアウト");
    assert_eq!(all.total, 5);
    let first: std::collections::BTreeSet<_> = all.items[..3]
        .iter()
        .map(|i| {
            (
                i["document_id"].as_str().unwrap(),
                i["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(first.len(), 3);
    let locations: std::collections::BTreeSet<_> = all
        .items
        .iter()
        .map(|i| {
            (
                i["document_id"].as_str().unwrap(),
                i["sources"][0]["pointer"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(locations.len(), 5);
    for offset in 0..5 {
        let page = p
            .store
            .search(
                "タイムアウト",
                SearchOptions {
                    offset,
                    limit: Some(1),
                    revision: Some(&all.revision),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(page.total, 5);
        assert_eq!(page.items, all.items[offset..offset + 1]);
    }
    for (offset, limit) in [(5, Some(1)), (99, Some(1)), (0, Some(0))] {
        let empty = p
            .store
            .search(
                "タイムアウト",
                SearchOptions {
                    offset,
                    limit,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(empty.total, 5);
        assert!(empty.items.is_empty());
    }
}

#[test]
fn disposable_schema_is_recreated_and_contentless_index_supports_updates() {
    let p = Project::new();
    p.add("a.md", "認証を確認。\n");
    let first = p.search("認証");
    let path = p.store.arp.join("cache/search/index.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE metadata SET signature='invalidated-test-cache'", [])
        .unwrap();
    drop(db);
    // An index another version made is made again by the next search.
    let remade = p.search("認証");
    assert!(remade.index_refreshed);
    assert_eq!(remade.refreshed_documents, 1);
    assert_eq!(remade.items, first.items);
    p.store.refresh_search_index(true).unwrap();
    let rebuilt = p.search("認証");
    assert_eq!(rebuilt.refreshed_documents, 0);
    assert_eq!(first.items, rebuilt.items);
    let db = rusqlite::Connection::open(&path).unwrap();
    let redundant_tables: usize = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='terms_content'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(redundant_tables, 0);
    drop(db);
    fs::write(p.store.root.join("docs/a.md"), "認可を確認。\n").unwrap();
    p.adopt("a.md");
    assert_eq!(p.search("認証").total, 0);
    assert_eq!(p.search("認可").total, 1);
}
impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::init(temp.path(), "docs").unwrap();
        fs::write(
            store.root.join("prompt.txt"),
            "Test fixture, no model invocation",
        )
        .unwrap();
        Self { _temp: temp, store }
    }
    fn add(&self, id: &str, text: &str) {
        let path = self.store.root.join("docs").join(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        self.adopt(id);
    }
    fn adopt(&self, id: &str) {
        self.store
            .import(&self.store.root.join("docs").join(id))
            .unwrap();
        self.store
            .record(id, "test", "test", &self.store.root.join("prompt.txt"))
            .unwrap();
        self.store.adopt(id).unwrap();
        self.store.refresh_search_index(false).unwrap();
    }
    fn search(&self, text: &str) -> SearchResult {
        self.store.search(text, SearchOptions::default()).unwrap()
    }
    fn cli(&self, args: &[&str], ok: bool) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
            .args(["documents", "--root"])
            .arg(&self.store.root)
            .args(args)
            .output()
            .unwrap();
        let value: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
        assert_eq!(output.status.success(), ok, "{value}");
        value
    }
}

#[test]
fn japanese_terms_headings_identifiers_and_normalization() {
    let p = Project::new();
    p.add("api/order.md", "# 注文登録\n\nタイムアウトは30秒。\n\nPOST /v1/orders で受注を登録する。\n\n認証に失敗すると401を返す。\n");
    p.add("other.md", "# 他の処理\n\nユーザー認証の失敗を記録する。\n\ncreate_order_detail は管理専用。\n\n認証失敗時のログを保存する。\n");
    let result = p.search("注文登録 タイムアウト");
    assert!(result.failed.is_empty());
    assert_eq!(result.items[0]["text"], "タイムアウトは30秒。");
    assert_eq!(result.items[0]["sources"][0]["position"]["line_start"], 3);
    assert_eq!(result.items[0]["source_path"], "docs/api/order.md");
    assert_eq!(result.items[0]["state"]["source_current"], true);
    assert_eq!(
        result.items[0]["state"]["content_differs_from_extraction"],
        false
    );
    assert!(p.search("受注").total > 0); // 2-character query
    assert!(p.search("秒").total > 0); // 1-character query
    assert_eq!(p.search("ＰＯＳＴ").items[0]["document_id"], "api/order.md");
    assert_eq!(
        p.search("/v1/orders").items[0]["match"]["exact_identifier"],
        true
    );
    let ranked = p.search("認証失敗");
    assert!(
        ranked.items[0]["text"]
            .as_str()
            .unwrap()
            .contains("認証失敗")
    );
    assert_eq!(p.search("タイムアウト").refreshed_documents, 0);
    assert!(p.search("\" OR *").items.is_empty()); // Literal query, never FTS syntax.
}

#[test]
fn ids_match_whole_instead_of_digit_by_digit() {
    let p = Project::new();
    let mut csv = String::from("従業員ID,上長ID,入社日\n");
    for i in 1..=50 {
        let boss = if i == 30 { 12 } else { 1 };
        csv += &format!("E{i:05},E{boss:05},2015/04/{:02}\n", 1 + i % 28);
    }
    p.add("staff.csv", &csv);
    // Only the rows holding the ID: its own and the one it heads. Every row
    // holds an e and the digits 0, 1 and 2 somewhere.
    let result = p.search("E00012");
    assert_eq!(result.total, 2, "{:?}", result.items);
    assert!(
        result
            .items
            .iter()
            .all(|item| item["match"]["exact_identifier"] == true)
    );
    assert!(
        result
            .items
            .iter()
            .all(|item| item.get("heading_only").is_none())
    );
    // Part of an ID still finds the IDs holding it.
    assert_eq!(p.search("E0004").total, 10);
}

#[test]
fn text_on_either_side_of_whitespace_never_reads_as_one() {
    let p = Project::new();
    p.add("a.md", "ab bc\n");
    assert_eq!(p.search("abc").total, 0);
    assert_eq!(p.search("bc").total, 1);
}

#[test]
fn project_synonyms_expand_only_explicit_terms_and_keep_exact_first() {
    let p = Project::new();
    p.add("timeout.md", "タイムアウトは30秒。\n");
    p.add("expiry.md", "時間切れは60秒。\n");
    assert_eq!(p.search("タイムアウト").total, 1);
    document_fixture::write(
        &p.store.arp.join("search-synonyms.yml"),
        &json!({"schema_version":"1","groups":[["タイムアウト","時間切れ"]]}),
    )
    .unwrap();
    let expanded = p.search("タイムアウト");
    assert_eq!(expanded.total, 2);
    assert_eq!(expanded.items[0]["document_id"], "timeout.md");
    assert!(expanded.query_terms[0].contains(&"時間切れ".to_owned()));
    assert_eq!(expanded.refreshed_documents, 0); // Query-time expansion.
    document_fixture::write(
        &p.store.arp.join("search-synonyms.yml"),
        &json!({"schema_version":"1","groups":[["bad term","x"]]}),
    )
    .unwrap();
    assert!(p.store.search("x", SearchOptions::default()).is_err());
}

#[test]
fn index_tracks_source_changes_reimport_removal_and_invalid_evidence() {
    let p = Project::new();
    p.add("a.md", "認証は必須。\n");
    let initial = p.search("認証");
    let original_hash = initial.items[0]["state"]["source_sha256"].clone();
    fs::write(p.store.root.join("docs/a.md"), "認可が必要。\n").unwrap();
    let changed = p.search("認証");
    assert!(changed.index_refreshed);
    assert_eq!(changed.items[0]["state"]["source_current"], false);
    assert_eq!(changed.items[0]["state"]["source_sha256"], original_hash);
    p.store.refresh_search_index(false).unwrap();
    assert!(
        p.store
            .search(
                "認証",
                SearchOptions {
                    revision: Some(&initial.revision),
                    ..Default::default()
                }
            )
            .is_err()
    );
    p.adopt("a.md");
    assert_eq!(p.search("認証").total, 0);
    assert_eq!(p.search("認可").total, 1);
    let extraction = p.store.document("a.md").unwrap().join("extraction.json");
    let mut raw = fs::read(&extraction).unwrap();
    raw.push(b' ');
    fs::write(extraction, raw).unwrap();
    p.store.refresh_search_index(false).unwrap();
    let invalid = p.search("認可");
    assert_eq!(invalid.total, 0);
    assert_eq!(invalid.failed.len(), 1);
    let response = p.cli(&["search", "認可"], false);
    assert_eq!(response["error"]["code"], "partial_search");
    fs::remove_file(p.store.root.join("docs/a.md")).unwrap();
    p.store.remove("a.md", false).unwrap();
    p.store.refresh_search_index(false).unwrap();
    let removed = p.search("認可");
    assert_eq!(removed.total, 0);
    assert_eq!(removed.indexed_documents, 0);
}

#[test]
fn cli_scope_pagination_revision_and_rebuild() {
    let p = Project::new();
    p.add("a/one.md", "認証の設計。\n\n認証の例外。\n");
    p.add("a/two.md", "認証の処理。\n");
    p.add("ab/three.md", "認証の履歴。\n");
    let page = p.cli(&["search", "認証", "--document", "a", "--limit", "1"], true);
    assert_eq!(page["page"]["total"], 3);
    assert_eq!(page["page"]["returned"], 1);
    let revision = page["revision"].as_str().unwrap();
    let next = p.cli(
        &[
            "search",
            "認証",
            "--document",
            "a",
            "--limit",
            "1",
            "--offset",
            "1",
            "--revision",
            revision,
        ],
        true,
    );
    assert_ne!(page["items"][0]["sources"], next["items"][0]["sources"]);
    p.cli(&["search-refresh", "--rebuild"], true);
    let all = p.cli(&["search", "認証", "--document", "a", "--full"], true);
    assert_eq!(all["revision"], page["revision"]);
    assert_eq!(all["items"].as_array().unwrap().len(), 3);
    p.add("a/one.md", "認証の変更。\n");
    p.cli(
        &[
            "search",
            "認証",
            "--document",
            "a",
            "--offset",
            "1",
            "--revision",
            revision,
        ],
        false,
    );
    assert!(
        p.store
            .search(
                "認証",
                SearchOptions {
                    document: Some("../"),
                    ..Default::default()
                }
            )
            .is_err()
    );
}

fn workbook(path: &Path) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, body) in [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="API設計" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>処理</t></is></c><c r="B1" t="inlineStr"><is><t>タイムアウト</t></is></c><c r="C1" t="inlineStr"><is><t>単位</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>注文登録</t></is></c><c r="B2"><v>30</v></c><c r="C2" t="inlineStr"><is><t>秒</t></is></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>履歴照会</t></is></c><c r="B3"><v>60</v></c><c r="C3" t="inlineStr"><is><t>秒</t></is></c></row></sheetData></worksheet>"#,
        ),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        let body = if name == "xl/worksheets/sheet1.xml" {
            body.replace("<worksheet xmlns=", "<worksheet xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns=")
                .replace("</worksheet>","<tableParts count=\"1\"><tablePart r:id=\"table1\"/></tableParts></worksheet>")
        } else {
            body.to_owned()
        };
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.start_file(
        "xl/worksheets/_rels/sheet1.xml.rels",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="table1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table" Target="../tables/table1.xml"/></Relationships>"#).unwrap();
    zip.start_file(
        "xl/tables/table1.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="Api" displayName="Api" ref="A1:C3" headerRowCount="1"><tableColumns count="3"><tableColumn id="1" name="処理"/><tableColumn id="2" name="タイムアウト"/><tableColumn id="3" name="単位"/></tableColumns></table>"#.as_bytes()).unwrap();
    zip.finish().unwrap();
}

/// A workbook whose table A1:B5 holds a date, a percentage, a formula with
/// its result in a custom format, and a formula saved without its result.
fn formatted_workbook(path: &Path, date1904: bool) {
    let day = if date1904 { 46_305 - 1_462 } else { 46_305 };
    let workbook_pr = if date1904 {
        r#"<workbookPr date1904="1"/>"#
    } else {
        ""
    };
    let parts = [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.to_owned(),
        ),
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.to_owned(),
        ),
        (
            "xl/workbook.xml",
            format!(r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{workbook_pr}<sheets><sheet name="改訂" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#.to_owned(),
        ),
        (
            "xl/styles.xml",
            r##"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0&quot;円&quot;"/></numFmts><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="14" fontId="0" fillId="0" borderId="0"/><xf numFmtId="9" fontId="0" fillId="0" borderId="0"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0"/></cellXfs></styleSheet>"##.to_owned(),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>項目</t></is></c><c r="B1" t="inlineStr"><is><t>値</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>改訂日</t></is></c><c r="B2" s="1"><v>{day}</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>達成率</t></is></c><c r="B3" s="2"><v>0.5</v></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>金額</t></is></c><c r="B4" s="3"><f>1000+500</f><v>1500</v></c></row><row r="5"><c r="A5" t="inlineStr"><is><t>未計算</t></is></c><c r="B5"><f>B4*2</f></c></row></sheetData><tableParts count="1"><tablePart r:id="table1"/></tableParts></worksheet>"#),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="table1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table" Target="../tables/table1.xml"/></Relationships>"#.to_owned(),
        ),
        (
            "xl/tables/table1.xml",
            r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="Rev" displayName="Rev" ref="A1:B5" headerRowCount="1"><tableColumns count="2"><tableColumn id="1" name="項目"/><tableColumn id="2" name="値"/></tableColumns></table>"#.to_owned(),
        ),
    ];
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, body) in parts {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn workbook_cells_read_as_their_number_formats_show_them() {
    let p = Project::new();
    formatted_workbook(&p.store.root.join("docs/rev.xlsx"), false);
    formatted_workbook(&p.store.root.join("docs/mac.xlsx"), true);
    p.adopt("rev.xlsx");
    p.adopt("mac.xlsx");
    let hit = |document: &str, query: &str| {
        let result = p.search(query);
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        result
            .items
            .iter()
            .find(|item| item["document_id"] == document)
            .unwrap_or_else(|| panic!("{query} in {document}: {:?}", result.items))
            .clone()
    };
    let source = |hit: &Value, address: &str| {
        hit["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["address"] == address)
            .unwrap()
            .clone()
    };
    let date = hit("rev.xlsx", "2026/10/10");
    assert_eq!(date["values"], json!(["改訂日", "2026/10/10"]));
    assert_eq!(source(&date, "B2")["value"], 46_305);
    // The 1904 date system shows the same day for a serial 1462 smaller.
    assert_eq!(
        hit("mac.xlsx", "改訂日")["values"],
        json!(["改訂日", "2026/10/10"])
    );
    assert_eq!(hit("rev.xlsx", "50%")["values"], json!(["達成率", "50%"]));
    let amount = hit("rev.xlsx", "1,500円");
    assert_eq!(amount["values"], json!(["金額", "1,500円"]));
    let formula = source(&amount, "B4");
    assert_eq!(formula["formula"], "1000+500");
    assert_eq!(formula["value"], 1500);
    assert!(formula["pointer"].as_str().unwrap().ends_with("/value"));
    // A formula saved without its result has no text to show.
    let missing = hit("rev.xlsx", "未計算");
    assert_eq!(missing["values"], json!(["未計算", null]));
    assert_eq!(missing["unread"], json!({"B5":"uncalculated"}));
    // The formulas of a row are told by address, whether calculated or not.
    assert_eq!(missing["formulas"], json!({"B5":"B4*2"}));
    assert_eq!(amount["formulas"], json!({"B4":"1000+500"}));
    assert!(date.get("formulas").is_none());
    assert!(
        p.search("1000+500")
            .items
            .iter()
            .all(|item| !item["text"].as_str().unwrap().contains("1000+500"))
    );
    let mut passage = missing.clone();
    for key in ["state", "score", "match", "extraction_path"] {
        passage.as_object_mut().unwrap().remove(key);
    }
    data::validate("search-passage", &passage).unwrap();
}

#[test]
fn table_headers_join_values_and_unexported_edits_do_not_replace_evidence() {
    let p = Project::new();
    workbook(&p.store.root.join("docs/api.xlsx"));
    p.adopt("api.xlsx");
    let result = p.search("注文登録 タイムアウト");
    assert!(result.failed.is_empty(), "{:?}", result.failed);
    assert_eq!(result.total, 1);
    let hit = &result.items[0];
    assert_eq!(hit["row"], 2);
    assert_eq!(hit["values"], json!(["注文登録", 30, "秒"]));
    assert_eq!(
        hit["table"]["columns"],
        json!([
            {"column":"A","headers":["処理"]},
            {"column":"B","headers":["タイムアウト"]},
            {"column":"C","headers":["単位"]}
        ])
    );
    assert!(
        hit["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["address"] == "B2")
    );
    let path = p
        .store
        .document("api.xlsx")
        .unwrap()
        .join("content/API設計.yml");
    let mut content = document_fixture::read(&path, None).unwrap();
    content["blocks"]["table-1"]["rows"]["r2"]["A"] = json!("決済実行");
    document_fixture::write(&path, &content).unwrap();
    p.store.refresh_search_index(false).unwrap();
    let result = p.search("注文登録");
    assert_eq!(
        result.items[0]["state"]["content_differs_from_extraction"],
        true
    );
    assert_eq!(result.items[0]["state"]["reviewed"], false);
    assert_eq!(p.search("決済実行").total, 0);
}

#[test]
fn nested_table_context_lists_the_outer_headings_first() {
    let p = Project::new();
    let case = hard_cases::cases()
        .into_iter()
        .find(|case| case.id == "N01")
        .unwrap();
    fs::write(
        p.store.root.join("docs/nested.xlsx"),
        hard_cases::workbook(vec![("N01".into(), case.sheet)]),
    )
    .unwrap();
    p.adopt("nested.xlsx");
    let result = p.search("E002 顧客コードは8桁で入力してください");
    assert!(result.failed.is_empty(), "{:?}", result.failed);
    let hit = &result.items[0];
    // The parent's header above the child, then the parent's record with
    // its own headers; the child's columns name only the child's headers.
    assert_eq!(hit["table"]["headings"], json!(["入力チェック"]));
    assert_eq!(
        hit["table"]["within"],
        json!([
            {"headers":["No"],"text":"1"},
            {"headers":["項目名"],"text":"顧客コード"},
            {"headers":["型"],"text":"文字列(8)"}
        ])
    );
    let columns: Vec<_> = hit["table"]["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["column"].as_str().unwrap(), c["headers"].clone()))
        .collect();
    assert_eq!(
        columns,
        [
            ("D", json!(["チェック種別"])),
            ("E", json!(["条件"])),
            ("F", json!(["エラーメッセージ"]))
        ]
    );
    assert_eq!(
        hit["values"],
        json!(["桁数", "8桁以外", "E002 顧客コードは8桁で入力してください"])
    );
    let passage = {
        let mut passage = hit.clone();
        for key in ["state", "score", "match", "extraction_path"] {
            passage.as_object_mut().unwrap().remove(key);
        }
        passage
    };
    data::validate("search-passage", &passage).unwrap();
}

#[test]
fn rows_of_one_table_share_one_listed_table() {
    let p = Project::new();
    workbook(&p.store.root.join("docs/api.xlsx"));
    p.adopt("api.xlsx");
    let result = p.cli(&["search", "秒"], true);
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{result}");
    assert_eq!(items[0]["table_ref"], items[1]["table_ref"]);
    for item in items {
        // The row's document and its cells' text are in the listed table and values.
        for key in [
            "table",
            "document",
            "document_id",
            "title",
            "text",
            "sources",
            "state",
        ] {
            assert!(item.get(key).is_none(), "{key}: {item}");
        }
    }
    assert_eq!(items[0]["values"], json!(["注文登録", 30, "秒"]));
    assert_eq!(items[1]["values"], json!(["履歴照会", 60, "秒"]));
    let listed = result["tables"].as_object().unwrap();
    assert_eq!(listed.len(), 1, "{result}");
    let table = &listed[items[0]["table_ref"].as_str().unwrap()];
    assert_eq!(table["sheet"], "API設計");
    // The table names its document by the reference the response lists it
    // under, once.
    for key in ["document_id", "source_path", "state", "structure_reviewed"] {
        assert!(table.get(key).is_none(), "{key}: {table}");
    }
    let documents = result["documents"].as_object().unwrap();
    assert_eq!(documents.len(), 1, "{result}");
    let document = &documents[table["document"].as_str().unwrap()];
    assert_eq!(document["document_id"], "api.xlsx");
    assert_eq!(document["source_path"], "docs/api.xlsx");
    // The state tells whether the document is reviewed, and what is not as
    // it is for a document in order.
    assert_eq!(document["state"], json!({"reviewed":false}));
    assert!(document["structure_reviewed"].is_boolean());
    // The columns and their headers are lists in the order of the values.
    assert_eq!(table["columns"], json!(["A", "B", "C"]));
    assert_eq!(
        table["column_headers"],
        json!([["処理"], ["タイムアウト"], ["単位"]])
    );
    let full = p.cli(&["search", "秒", "--full"], true);
    let item = &full["items"][0];
    assert!(item["sources"][0]["text"].is_string());
    let listed = full["tables"][item["table_ref"].as_str().unwrap()]["document"]
        .as_str()
        .unwrap();
    let document = &full["documents"][listed];
    assert_eq!(document["document_id"], "api.xlsx");
    assert!(document["extraction_path"].is_string());
    // --full tells every member of the state and where the text lies.
    assert_eq!(document["state"]["source_current"], true);
    assert_eq!(document["state"]["source_missing"], false);
    assert!(item["sources"][0]["pointer"].is_string());
}

#[test]
fn hits_name_their_document_which_the_response_lists_once() {
    let p = Project::new();
    p.add(
        "api/order.md",
        "# 注文\n\n注文を登録する。\n\n注文を取り消す。\n",
    );
    p.add("api/stock.md", "# 在庫\n\n注文に在庫を引き当てる。\n");
    let result = p.cli(&["search", "注文"], true);
    let items = result["items"].as_array().unwrap();
    assert!(items.len() >= 3, "{result}");
    let documents = result["documents"].as_object().unwrap();
    assert_eq!(documents.len(), 2, "{result}");
    for item in items {
        // What holds of the whole document is not repeated on its hits.
        for key in ["document_id", "source_path", "state", "structure_reviewed"] {
            assert!(item.get(key).is_none(), "{key}: {item}");
        }
        let document = &documents[item["document"].as_str().unwrap()];
        let id = document["document_id"].as_str().unwrap();
        assert!(["api/order.md", "api/stock.md"].contains(&id), "{result}");
        assert_eq!(document["source_path"], format!("docs/{id}"));
        assert_eq!(document["state"], json!({"reviewed":false}));
        assert_eq!(document["structure_reviewed"], false);
        // The sheet and cell tell where the text is; where it lies in the
        // stored extraction is for --full.
        let source = &item["sources"][0];
        assert!(source["address"].is_string() && source["sheet"].is_string());
        for key in ["pointer", "start", "end"] {
            assert!(source.get(key).is_none(), "{key}: {item}");
        }
        // The title is where the hit lies in its document.
        let title = item["title"].as_str().unwrap();
        assert!(title.starts_with("text"), "{item}");
        assert!(!title.contains(id) && !title.ends_with(" / "), "{item}");
        assert!(item["sources"][0]["position"]["line_start"].is_u64());
    }

    // A batch lists the documents once for all its queries, and only those
    // its hits name.
    let batch = p.cli(&["search", "取り消す", "引き当てる", "登録"], true);
    data::validate("search-batch", &batch).unwrap();
    let documents = batch["documents"].as_object().unwrap();
    assert_eq!(documents.len(), 2, "{batch}");
    for query in batch["queries"].as_array().unwrap() {
        assert!(query.get("documents").is_none(), "{query}");
        for item in query["items"].as_array().unwrap() {
            assert!(documents.contains_key(item["document"].as_str().unwrap()));
            assert!(item.get("state").is_none(), "{item}");
        }
    }
    let one = p.cli(&["search", "取り消す", "無関係の語"], true);
    let listed: Vec<&Value> = one["documents"]
        .as_object()
        .unwrap()
        .values()
        .map(|document| &document["document_id"])
        .collect();
    assert_eq!(listed, [&json!("api/order.md")]);

    // What is not as usual of a document is told: its original changed.
    fs::write(
        p.store.root.join("docs/api/stock.md"),
        "# 在庫\n\n書き換えた。\n",
    )
    .unwrap();
    let changed = p.cli(&["search", "引き当てる"], true);
    let document = &changed["documents"][changed["items"][0]["document"].as_str().unwrap()];
    assert_eq!(
        document["state"],
        json!({"reviewed":false,"source_current":false}),
        "{changed}"
    );
}

#[test]
fn hits_matching_only_their_headings_follow_one_per_group() {
    let p = Project::new();
    p.add(
        "order.md",
        "# 注文登録

入力を受け付ける。

在庫を引き当てる。

確認画面を表示する。

## 取消

取消理由を記録する。

在庫を戻す。

# 補足

注文登録は営業日のみ。
",
    );
    let result = p.search("注文登録");
    let hits: Vec<_> = result
        .items
        .iter()
        .map(|item| {
            (
                item["text"].as_str().unwrap(),
                item["heading_only"]["group_hits"].as_u64(),
            )
        })
        .collect();
    assert_eq!(result.total, hits.len());
    // Body hits first; then the first hit of each heading group, then the rest.
    let body: Vec<_> = hits
        .iter()
        .take_while(|(_, group)| group.is_none())
        .collect();
    assert!(
        body.iter()
            .any(|(text, _)| *text == "注文登録は営業日のみ。"),
        "{hits:?}"
    );
    assert_eq!(body.len(), 2, "{hits:?}");
    // Under 注文登録 and under 注文登録 / 取消 (with its heading line).
    let headed = &result.items[body.len()..];
    assert_eq!(headed.len(), 6, "{hits:?}");
    assert!(
        headed
            .iter()
            .all(|item| item["heading_only"]["group_hits"] == 3)
    );
    assert_ne!(headed[0]["title"], headed[1]["title"]);
    assert!(
        headed[2..]
            .iter()
            .all(|item| item["title"] == headed[0]["title"] || item["title"] == headed[1]["title"])
    );
}

#[test]
fn long_unicode_blocks_preserve_source_offsets_and_contracts() {
    let p = Project::new();
    let body = format!(
        "{}注文登録タイムアウト{}",
        "あ😀".repeat(800),
        "い".repeat(500)
    );
    p.add("long.md", &body);
    let result = p.search("タイムアウト");
    assert!(result.total > 0);
    for item in result.items {
        data::validate("search-state", &item["state"]).unwrap();
        let mut passage = item.clone();
        for key in ["state", "score", "match", "extraction_path"] {
            passage.as_object_mut().unwrap().remove(key);
        }
        data::validate("search-passage", &passage).unwrap();
        let source = &item["sources"][0];
        let start = source["start"].as_u64().unwrap() as usize;
        let end = source["end"].as_u64().unwrap() as usize;
        assert_eq!(
            source["text"],
            body.chars()
                .skip(start)
                .take(end - start)
                .collect::<String>()
        );
    }
}

#[test]
fn missing_adoption_records_are_excluded_and_broken_cache_is_rebuildable() {
    let p = Project::new();
    p.add("valid.md", "設計を参照する。\n");
    p.add("invalid.md", "設計を変更する。\n");
    p.store.review("invalid.md", "test").unwrap();
    assert_eq!(p.search("設計").total, 2);
    let dir = p.store.document("invalid.md").unwrap();
    fs::remove_file(dir.join("formation.json")).unwrap();
    fs::remove_file(dir.join("review.json")).unwrap();
    p.store.refresh_search_index(false).unwrap();
    let result = p.search("設計");
    assert_eq!(result.total, 1);
    assert_eq!(result.failed.len(), 1);
    assert_eq!(result.items[0]["document_id"], "valid.md");
    fs::write(
        p.store.arp.join("cache/search/index.sqlite"),
        b"broken cache",
    )
    .unwrap();
    assert!(p.store.search("設計", SearchOptions::default()).is_err());
    p.store.refresh_search_index(true).unwrap();
    let result = p.search("設計");
    assert_eq!(result.total, 1);
    assert_eq!(result.failed.len(), 1);
}

/// A workbook whose table A1:C4 has a bold 14-point Meiryo UI header, a red
/// value (B2), a value red in part only (B3), an italic underlined name in a
/// filled cell (A3), a struck-through dark red value (B4) and a unit whose
/// only run is struck through (C4), with a red note outside the table (E6)
/// and a shape of italic text.
fn colored_workbook(path: &Path) {
    let parts = [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="API設計" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
        ),
        (
            "xl/styles.xml",
            r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="4"><font><sz val="11"/><name val="游ゴシック"/></font><font><sz val="11"/><color rgb="FFFF0000"/><name val="游ゴシック"/></font><font><b/><sz val="14"/><name val="Meiryo UI"/></font><font><strike/><sz val="11"/><color rgb="FFC00000"/><name val="游ゴシック"/></font><font><i/><u/><sz val="11"/><name val="游ゴシック"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFFFFF00"/></patternFill></fill></fills><borders count="1"><border/></borders><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" applyFont="1"/><xf numFmtId="0" fontId="2" fillId="0" borderId="0" applyFont="1"/><xf numFmtId="0" fontId="3" fillId="0" borderId="0" applyFont="1"/><xf numFmtId="0" fontId="4" fillId="2" borderId="0" applyFont="1" applyFill="1"/></cellXfs></styleSheet>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" s="2" t="inlineStr"><is><t>処理</t></is></c><c r="B1" s="2" t="inlineStr"><is><t>タイムアウト</t></is></c><c r="C1" s="2" t="inlineStr"><is><t>単位</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>注文登録</t></is></c><c r="B2" s="1"><v>30</v></c><c r="C2" t="inlineStr"><is><t>秒</t></is></c></row><row r="3"><c r="A3" s="4" t="inlineStr"><is><t>履歴照会</t></is></c><c r="B3" t="inlineStr"><is><r><t>60</t></r><r><rPr><color rgb="FFFF0000"/></rPr><t>（変更）</t></r></is></c><c r="C3" t="inlineStr"><is><t>秒</t></is></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>在庫引当</t></is></c><c r="B4" s="3"><v>90</v></c><c r="C4" t="inlineStr"><is><r><rPr><strike/></rPr><t>秒</t></r></is></c></row><row r="6"><c r="E6" s="1" t="inlineStr"><is><t>赤字は変更箇所</t></is></c></row></sheetData><drawing r:id="d1"/><tableParts count="1"><tablePart r:id="table1"/></tableParts></worksheet>"#,
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="table1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table" Target="../tables/table1.xml"/><Relationship Id="d1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#,
        ),
        (
            "xl/tables/table1.xml",
            r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="Api" displayName="Api" ref="A1:C4" headerRowCount="1"><tableColumns count="3"><tableColumn id="1" name="処理"/><tableColumn id="2" name="タイムアウト"/><tableColumn id="3" name="単位"/></tableColumns></table>"#,
        ),
        (
            "xl/drawings/drawing1.xml",
            r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:twoCellAnchor><xdr:from><xdr:col>6</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>8</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>3</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Note"/><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"/></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="ja-JP" i="1"/><a:t>図形の</a:t></a:r><a:r><a:rPr lang="ja-JP" i="1" b="1"/><a:t>注記</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#,
        ),
    ];
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, body) in parts {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn format_filters_keep_hits_with_text_in_the_format() {
    let p = Project::new();
    colored_workbook(&p.store.root.join("docs/api.xlsx"));
    p.adopt("api.xlsx");
    p.add("notes.md", "変更は秒単位で記録する。\n");
    let search = |args: &[&str]| {
        let mut all = vec!["search"];
        all.extend(args);
        all.push("--full");
        p.cli(&all, true)
    };
    // Each hit's row and the cells (a shape's text by its pointer) with
    // characters in the format.
    let hits = |result: &Value| -> Vec<(Value, Value)> {
        result["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                let places: Vec<Value> = item["formatted"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|place| place.get("address").unwrap_or(&place["pointer"]).clone())
                    .collect();
                (item["row"].clone(), json!(places))
            })
            .collect()
    };
    // A format alone keeps document order; a family takes in dark red, and
    // only the cells in the format are listed. B3, red in part, is one.
    let red = search(&["--color", "red"]);
    assert_eq!(
        hits(&red),
        vec![
            (json!(2), json!(["B2"])),
            (json!(3), json!(["B3"])),
            (json!(4), json!(["B4"])),
            (Value::Null, json!(["E6"]))
        ]
    );
    assert!(red["items"][0].get("score").is_none());
    assert_eq!(red["query_terms"], json!([]));
    // Each cell gives the characters in the format, their text and their
    // whole format: of B3 only what follows 60 is red.
    let font = json!({"latin":"游ゴシック","east_asian":"游ゴシック","size":11});
    let format = |color: &str| {
        let mut format = font.clone();
        format["color"] = json!(color);
        format
    };
    assert_eq!(
        red["items"][1]["formatted"],
        json!([{"pointer":"/sheets/0/cells/7/value","address":"B3","spans":[
            {"start":2,"end":6,"text":"（変更）","format":format("FF0000")}]}])
    );
    let mut struck = format("C00000");
    struck["strike"] = json!(true);
    assert_eq!(
        red["items"][2]["formatted"][0]["spans"],
        json!([{"start":0,"end":2,"text":"90","format":struck}])
    );
    let black = search(&["--color", "auto", "--document", "api.xlsx"]);
    let row = black["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["row"] == 3)
        .unwrap();
    assert_eq!(
        row["formatted"][1],
        json!({"pointer":"/sheets/0/cells/7/value","address":"B3","spans":[
            {"start":0,"end":2,"text":"60","format":format("auto")}]})
    );
    let stored = p
        .store
        .search(
            "",
            SearchOptions {
                format: FormatFilter::new(&["red".into()], &[], None, &[]).unwrap(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(stored.total, 4);
    for item in stored.items {
        assert!(
            item["sources"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s.get("formats").is_none())
        );
        let mut passage = item.clone();
        for key in ["state", "extraction_path"] {
            passage.as_object_mut().unwrap().remove(key);
        }
        data::validate("search-passage", &passage).unwrap();
    }
    assert_eq!(
        hits(&search(&["--color", "#ff0000"])),
        vec![
            (json!(2), json!(["B2"])),
            (json!(3), json!(["B3"])),
            (Value::Null, json!(["E6"]))
        ]
    );
    assert_eq!(
        hits(&search(&["--strike", "--color", "C00000"])),
        vec![(json!(4), json!(["B4"]))]
    );
    // Every condition holds for the same characters: none are bold and red.
    assert_eq!(search(&["--bold", "--color", "red"])["page"]["total"], 0);
    let header = vec![(json!(1), json!(["A1", "B1", "C1"]))];
    assert_eq!(hits(&search(&["--bold", "--size", "12.."])), header);
    assert_eq!(hits(&search(&["--font", "meiryo ui"])), header);
    // With a query the format filters its hits, which keep their ranking.
    assert_eq!(search(&["秒"])["page"]["total"], 4);
    let ranked = search(&["秒", "--color", "red"]);
    assert_eq!(
        hits(&ranked),
        vec![
            (json!(2), json!(["B2"])),
            (json!(4), json!(["B4"])),
            (json!(3), json!(["B3"]))
        ]
    );
    assert!(ranked["items"][0]["score"].is_number());
    assert_eq!(
        hits(&search(&["秒", "--strike"])),
        vec![(json!(4), json!(["B4", "C4"]))]
    );
    // The cell font marks a cell, and so do runs that all show a mark.
    let name = vec![(json!(3), json!(["A3"]))];
    // A shape's text is marked as a cell is.
    assert_eq!(
        hits(&search(&["--italic"])),
        vec![
            (json!(3), json!(["A3"])),
            (Value::Null, json!(["/sheets/0/drawings/0/text"]))
        ]
    );
    // The shape's hit names the ID the drawings commands take.
    let shape = search(&["図形の注記"]);
    let shape = shape["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "drawing")
        .unwrap_or_else(|| panic!("{shape}"));
    assert_eq!(
        shape["sources"][0]["drawing"], "xl/drawings/drawing1.xml#2",
        "{shape}"
    );
    assert_eq!(hits(&search(&["--underline", "--fill"])), name);
    assert_eq!(search(&["--italic", "--strike"])["page"]["total"], 0);
    assert_eq!(search(&["--highlight"])["page"]["total"], 0);
    // Paging pins the filter.
    let page = p.cli(&["search", "--color", "red", "--limit", "1"], true);
    let revision = page["revision"].as_str().unwrap();
    assert_eq!(page["page"]["next_offset"], 1);
    p.cli(
        &[
            "search",
            "--color",
            "red",
            "--limit",
            "1",
            "--offset",
            "1",
            "--revision",
            revision,
        ],
        true,
    );
    p.cli(
        &[
            "search",
            "--color",
            "blue",
            "--limit",
            "1",
            "--offset",
            "1",
            "--revision",
            revision,
        ],
        false,
    );
    p.cli(&["search"], false);
    p.cli(&["search", "--color", "crimson"], false);
    p.cli(&["search", "--color", "mixed"], false);
    p.cli(&["search", "--size", "12..10"], false);
}

#[test]
fn formats_no_passage_is_in_leave_the_index_on_refresh() {
    let p = Project::new();
    let path = p.store.root.join("docs/api.xlsx");
    colored_workbook(&path);
    p.adopt("api.xlsx");
    let formats = || {
        let db = rusqlite::Connection::open(p.store.arp.join("cache/search/index.sqlite")).unwrap();
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        (
            count("SELECT count(*) FROM formats"),
            count("SELECT count(DISTINCT format) FROM passage_formats"),
        )
    };
    let (stored, used) = formats();
    assert_eq!(stored, used);
    assert!(stored > 0);
    // Removing the document leaves no format behind.
    fs::remove_file(&path).unwrap();
    p.cli(&["remove", "api.xlsx"], true);
    p.store.refresh_search_index(false).unwrap();
    assert_eq!(formats(), (0, 0));
    assert_eq!(
        p.cli(&["search", "--color", "red"], true)["page"]["total"],
        0
    );
}

/// Writes an Office file of `parts`, each a name and its XML.
fn zipped(path: &Path, parts: &[(&str, &str)]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, body) in parts {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn format_filters_find_text_in_the_format_in_part() {
    let p = Project::new();
    // Cells whose second letter alone is bold, struck through, or red and
    // 14 points, and cells bold and struck through as a whole.
    zipped(
        &p.store.root.join("docs/parts.xlsx"),
        &[
            (
                "[Content_Types].xml",
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
            ),
            (
                "xl/styles.xml",
                r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="3"><font><sz val="11"/><name val="游ゴシック"/></font><font><b/><sz val="11"/><name val="游ゴシック"/></font><font><strike/><sz val="11"/><name val="游ゴシック"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellXfs count="3"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" applyFont="1"/><xf numFmtId="0" fontId="2" fillId="0" borderId="0" applyFont="1"/></cellXfs></styleSheet>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><r><t>x</t></r><r><rPr><b/></rPr><t>x</t></r><r><t>x</t></r></is></c></row><row r="3"><c r="A3" t="inlineStr"><is><r><t>仕</t></r><r><rPr><strike/></rPr><t>様</t></r><r><t>書</t></r></is></c></row><row r="5"><c r="A5" t="inlineStr"><is><r><t>y</t></r><r><rPr><sz val="14"/><color rgb="FFFF0000"/><name val="游ゴシック"/></rPr><t>y</t></r><r><t>y</t></r></is></c></row><row r="7"><c r="A7" s="1" t="inlineStr"><is><t>zzz</t></is></c></row><row r="9"><c r="A9" s="2" t="inlineStr"><is><t>www</t></is></c></row></sheetData></worksheet>"#,
            ),
        ],
    );
    p.adopt("parts.xlsx");
    // Paragraphs whose second letter alone is bold or struck through.
    zipped(
        &p.store.root.join("docs/parts.docx"),
        &[
            (
                "[Content_Types].xml",
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
            ),
            (
                "word/document.xml",
                r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>k</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>k</w:t></w:r><w:r><w:t>k</w:t></w:r></w:p><w:p><w:r><w:t>j</w:t></w:r><w:r><w:rPr><w:strike/></w:rPr><w:t>j</w:t></w:r><w:r><w:t>j</w:t></w:r></w:p></w:body></w:document>"#,
            ),
        ],
    );
    p.adopt("parts.docx");
    let texts = |args: &[&str]| -> Vec<Value> {
        let mut all = vec!["search"];
        all.extend(args);
        all.push("--full");
        p.cli(&all, true)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["text"].clone())
            .collect()
    };
    for (query, mark) in [
        ("xxx", "--bold"),
        ("仕様書", "--strike"),
        ("kkk", "--bold"),
        ("jjj", "--strike"),
        ("zzz", "--bold"),
        ("www", "--strike"),
    ] {
        assert_eq!(texts(&[query, mark]), vec![json!(query)], "{query} {mark}");
    }
    // By format alone, hits come in document order; each gives the
    // characters in the format.
    assert_eq!(
        texts(&["--bold"]),
        vec![json!("kkk"), json!("xxx"), json!("zzz")]
    );
    let spans = |args: &[&str]| -> Vec<Value> {
        let mut all = vec!["search"];
        all.extend(args);
        all.push("--full");
        p.cli(&all, true)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                let spans = item["formatted"][0]["spans"].as_array().unwrap();
                json!(
                    spans
                        .iter()
                        .map(|span| json!([span["start"], span["end"], span["text"]]))
                        .collect::<Vec<_>>()
                )
            })
            .collect()
    };
    assert_eq!(
        spans(&["--bold"]),
        vec![
            json!([[1, 2, "k"]]),
            json!([[1, 2, "x"]]),
            json!([[0, 3, "zzz"]])
        ]
    );
    assert_eq!(
        spans(&["--strike"]),
        vec![
            json!([[1, 2, "j"]]),
            json!([[1, 2, "様"]]),
            json!([[0, 3, "www"]])
        ]
    );
    assert_eq!(
        texts(&["--strike"]),
        vec![json!("jjj"), json!("仕様書"), json!("www")]
    );
    // The red letter is 14 points; the others are black and 11 points.
    for filter in [
        &["--color", "red"][..],
        &["--size", "14.."],
        &["--color", "red", "--size", "14"],
        &["yyy", "--color", "black", "--size", "11"],
    ] {
        assert_eq!(texts(filter), vec![json!("yyy")], "{filter:?}");
    }
    assert_eq!(
        spans(&[
            "--color",
            "black",
            "--size",
            "11",
            "--document",
            "parts.xlsx"
        ])[2],
        json!([[0, 1, "y"], [2, 3, "y"]])
    );
    // Every condition holds for the same characters.
    assert_eq!(
        texts(&["--color", "red", "--size", "..11"]),
        Vec::<Value>::new()
    );
    assert_eq!(texts(&["yyy", "--bold"]), Vec::<Value>::new());
}

#[test]
fn search_formats_lists_each_value_with_its_hits_and_cells() {
    let p = Project::new();
    colored_workbook(&p.store.root.join("docs/api.xlsx"));
    p.adopt("api.xlsx");
    p.add("notes.md", "変更は秒単位で記録する。\n");
    let listed = p.cli(&["search-formats", "--full"], true);
    let items = listed["items"].as_array().unwrap();
    for item in items {
        data::validate("search-format", item).unwrap();
    }
    let find = |property: &str, value: Value| {
        items
            .iter()
            .find(|item| item["property"] == property && item["value"] == value)
            .unwrap_or_else(|| panic!("{property} {value}: {items:?}"))
            .clone()
    };
    assert_eq!(
        find("color", json!("FF0000")),
        json!({"property":"color","value":"FF0000","family":"red","hits":3,"cells":3})
    );
    assert_eq!(find("color", json!("C00000"))["family"], "red");
    // B3, red after its first two letters, counts as red and as automatic;
    // a cell in two formats of one font counts once in it.
    assert_eq!(
        find("color", json!("auto")),
        json!({"property":"color","value":"auto","family":"black","hits":4,"cells":10})
    );
    assert_eq!(find("font", json!("游ゴシック"))["cells"], 10);
    assert!(items.iter().all(|item| item["value"] != "mixed"));
    assert_eq!(
        find("font", json!("Meiryo UI")),
        json!({"property":"font","value":"Meiryo UI","hits":1,"cells":3})
    );
    assert_eq!(find("size", json!(14))["cells"], 3);
    assert_eq!(find("bold", json!(true))["cells"], 3);
    assert_eq!(find("strike", json!(true))["hits"], 1);
    assert_eq!(find("strike", json!(true))["cells"], 2);
    assert_eq!(
        find("italic", json!(true)),
        json!({"property":"italic","value":true,"hits":2,"cells":2})
    );
    assert_eq!(find("fill", json!(true))["cells"], 1);
    // Colors come first, the most hits first among them.
    assert_eq!(items[0]["property"], "color");
    assert!(items.windows(2).all(|pair| {
        pair[0]["property"] != pair[1]["property"]
            || pair[0]["hits"].as_u64() >= pair[1]["hits"].as_u64()
    }));
    // Markdown text has no font; another scope lists nothing.
    assert_eq!(
        p.cli(&["search-formats", "--document", "notes.md"], true)["items"],
        json!([])
    );
    assert_eq!(listed["failed"], json!([]));
}

#[test]
fn later_pages_read_the_saved_ranking_until_the_next_refresh() {
    let p = Project::new();
    p.add(
        "order.md",
        "# 注文登録\n\n入力を受け付ける。\n\n在庫を引き当てる。\n\n注文登録は営業日のみ。\n\n注文登録を取り消す。\n",
    );
    colored_workbook(&p.store.root.join("docs/api.xlsx"));
    p.adopt("api.xlsx");
    let rankings = p.store.arp.join("cache/search/rankings");
    let red = || FormatFilter::new(&["red".into()], &[], None, &[]).unwrap();
    for (query, format) in [("注文登録", FormatFilter::default()), ("", red())] {
        let options = || SearchOptions {
            format: format.clone(),
            ..Default::default()
        };
        let all = p.store.search(query, options()).unwrap();
        assert!(all.total >= 3, "{query}: {}", all.total);
        // Page by page, each page after the first from the saved ranking,
        // the hits, scores and heading groups are those of one search.
        let mut paged = vec![];
        while paged.len() < all.total {
            let page = p
                .store
                .search(
                    query,
                    SearchOptions {
                        offset: paged.len(),
                        limit: Some(2),
                        revision: Some(&all.revision),
                        ..options()
                    },
                )
                .unwrap();
            assert_eq!(page.total, all.total);
            paged.extend(page.items);
        }
        assert_eq!(paged, all.items);
    }
    assert!(
        any_heading_only(
            &p.store
                .search("注文登録", SearchOptions::default())
                .unwrap()
        ),
        "the query should reach hits matching only their headings"
    );
    assert_eq!(fs::read_dir(&rankings).unwrap().count(), 2);
    // A refresh may number passages anew: it removes every saved ranking.
    p.store.refresh_search_index(true).unwrap();
    assert!(!rankings.exists());
    assert!(p.store.arp.join("cache/search/index.sqlite").exists());
    let page = p
        .store
        .search(
            "注文登録",
            SearchOptions {
                offset: 2,
                limit: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        page.items,
        p.store
            .search("注文登録", SearchOptions::default())
            .unwrap()
            .items[2..4]
    );
}

/// Whether some hit matched only its headings.
fn any_heading_only(result: &SearchResult) -> bool {
    result
        .items
        .iter()
        .any(|item| item.get("heading_only").is_some())
}

#[test]
fn slide_shape_text_is_found_once_and_its_description_still_is() {
    let p = Project::new();
    let original = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.pptx"),
    )
    .unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(original)).unwrap();
    let mut zip =
        zip::ZipWriter::new(fs::File::create(p.store.root.join("docs/deck.pptx")).unwrap());
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut bytes = vec![];
        std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        if entry.name().unwrap() == "ppt/slides/slide1.xml" {
            let text_box = r#"<p:sp><p:nvSpPr><p:cNvPr id="9" name="Note" descr="凡例の説明"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="ja-JP" i="1"/><a:t>再送は三回まで</a:t></a:r></a:p></p:txBody></p:sp>"#;
            bytes = String::from_utf8(bytes)
                .unwrap()
                .replacen("</p:spTree>", &format!("{text_box}</p:spTree>"), 1)
                .into_bytes();
        }
        zip.start_file(
            entry.name().unwrap(),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap();
    p.adopt("deck.pptx");
    // The paragraph is a cell of the slide; the shape does not repeat it.
    let text = p.search("再送");
    assert_eq!(text.total, 1);
    assert_eq!(text.items[0]["kind"], "block");
    let italic = p.cli(&["search", "--italic"], true);
    assert_eq!(italic["page"]["total"], 1);
    assert_eq!(italic["items"][0]["text"], "再送は三回まで");
    // The shape's description is in no cell, and is found on the shape.
    let description = p.search("凡例");
    assert_eq!(description.total, 1);
    assert_eq!(description.items[0]["kind"], "drawing");
    assert_eq!(
        description.items[0]["sources"][0]["pointer"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next(),
        Some("description")
    );
    // A slide's shape is edited by the slide commands, not by drawing ID.
    assert!(
        description.items[0]["sources"][0].get("drawing").is_none(),
        "{:?}",
        description.items[0]
    );
}

#[test]
fn a_short_line_alone_shows_the_line_under_it() {
    let p = Project::new();
    let long = "受注データは13か月でアーカイブする。".repeat(20);
    p.add(
        "policy.md",
        &format!("保持期間について\n\n{long}\n\nこの段落は見出しではなく、四十字を超える長さを持つ本文の段落として書かれているものである。\n\n末尾の行\n"),
    );
    let heading = &p.search("保持期間").items[0];
    assert_eq!(heading["text"], "保持期間について");
    // Up to 200 characters of the next line, marked when cut.
    let below = heading["below"].as_str().unwrap();
    assert!(below.starts_with("受注データは13か月"), "{below}");
    assert_eq!(below.chars().count(), 201);
    assert!(below.ends_with('…'));
    // A long line is no heading, and the last line has none under it.
    assert!(p.search("四十字").items[0].get("below").is_none());
    assert!(p.search("末尾の行").items[0].get("below").is_none());
    // What is under a line is shown with it, not searched as its own.
    assert!(
        p.search("アーカイブ")
            .items
            .iter()
            .all(|item| item["text"] != "保持期間について")
    );
}
