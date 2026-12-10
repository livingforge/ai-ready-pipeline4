//! Import reads text originals (.txt, .md, .csv, .tsv) in UTF-8 alone.
//! `documents convert` writes one in another encoding over in UTF-8 once the
//! user approves, reading it in the encoding named or found, without ever
//! replacing a byte.
use arp4_cli::documents::Store;
use encoding_rs::{EUC_JP, Encoding, SHIFT_JIS};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const REQUIREMENTS: &str = "要件一覧\r\n1. ログイン画面を表示する\r\n2. ﾊﾝｶｸの帳票を出力する\r\n";
const ORDERS: &str = "番号,品名,数量\r\n001,ボールペン,10\r\n";

fn encoded(encoding: &'static Encoding, text: &str) -> Vec<u8> {
    let (bytes, _, unmappable) = encoding.encode(text);
    assert!(!unmappable);
    bytes.into_owned()
}

fn utf16le(text: &str) -> Vec<u8> {
    [0xFEFFu16]
        .into_iter()
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn project() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    (temp, store)
}

fn write(store: &Store, name: &str, bytes: &[u8]) {
    let path = store.root.join("docs").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn read(store: &Store, name: &str) -> Vec<u8> {
    fs::read(store.root.join("docs").join(name)).unwrap()
}

fn cli(root: &Path, args: &[&str]) -> (bool, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    let reply = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.success(), reply)
}

#[test]
fn import_skips_text_not_in_utf8_and_points_to_convert() {
    let (_temp, store) = project();
    let raw = encoded(SHIFT_JIS, REQUIREMENTS);
    write(&store, "req.txt", &raw);
    let error = store.import(Path::new("req.txt")).unwrap_err();
    let payload = arp4_cli::data::rejection(&error).unwrap();
    assert_eq!(payload["code"], "text_not_utf8");
    assert!(
        payload["message"]
            .as_str()
            .unwrap()
            .contains("documents convert")
    );
    let folder = store
        .import_folder(Path::new("docs"), false, &Default::default())
        .unwrap();
    assert_eq!(folder["skipped"][0]["document_id"], "req.txt");
    assert_eq!(folder["failed"], json!([]));
    assert_eq!(read(&store, "req.txt"), raw);
    assert!(store.ids("changes", None).unwrap().is_empty());
}

#[test]
fn convert_writes_each_text_original_in_utf8_with_its_encoding_and_lines() {
    let (_temp, store) = project();
    write(&store, "texts/req.txt", &encoded(SHIFT_JIS, REQUIREMENTS));
    write(&store, "texts/req.md", &encoded(EUC_JP, REQUIREMENTS));
    write(&store, "texts/orders.csv", &utf16le(ORDERS));
    write(&store, "texts/utf8.txt", REQUIREMENTS.as_bytes());
    // Kanji alone read in both Shift_JIS and EUC-JP.
    let kanji = encoded(EUC_JP, "仕様");
    write(&store, "texts/kanji.txt", &kanji);
    let result = store.convert(Path::new("texts"), None).unwrap();
    assert_eq!(
        result["converted"],
        json!([
            {"document_id":"texts/orders.csv","format":"csv","encoding":"utf-16le","bom":true,
                "sample":["番号,品名,数量","001,ボールペン,10"]},
            {"document_id":"texts/req.md","format":"md","encoding":"euc-jp","bom":false,
                "sample":["要件一覧","1. ログイン画面を表示する","2. ﾊﾝｶｸの帳票を出力する"]},
            {"document_id":"texts/req.txt","format":"txt","encoding":"shift_jis","bom":false,
                "sample":["要件一覧","1. ログイン画面を表示する","2. ﾊﾝｶｸの帳票を出力する"]},
        ])
    );
    assert_eq!(result["failed"][0]["document_id"], "texts/kanji.txt");
    assert_eq!(result["failed"][0]["code"], "encoding_ambiguous");
    assert_eq!(
        result["failed"][0]["candidates"][1],
        json!({"encoding":"euc-jp","sample":["仕様"]})
    );
    assert_eq!(read(&store, "texts/req.txt"), REQUIREMENTS.as_bytes());
    assert_eq!(read(&store, "texts/req.md"), REQUIREMENTS.as_bytes());
    assert_eq!(
        read(&store, "texts/orders.csv"),
        [b"\xEF\xBB\xBF".as_slice(), ORDERS.as_bytes()].concat()
    );
    assert_eq!(read(&store, "texts/utf8.txt"), REQUIREMENTS.as_bytes());
    assert_eq!(read(&store, "texts/kanji.txt"), kanji);
    assert!(!store.arp.join("work").exists());
    let folder = store
        .import_folder(Path::new("texts"), false, &Default::default())
        .unwrap();
    assert_eq!(
        folder["imported"],
        json!([
            "texts/orders.csv",
            "texts/req.md",
            "texts/req.txt",
            "texts/utf8.txt"
        ])
    );
    assert_eq!(folder["skipped"][0]["document_id"], "texts/kanji.txt");
    // The user names the encoding that reads right.
    let named = store
        .convert(Path::new("texts/kanji.txt"), Some(EUC_JP))
        .unwrap();
    assert_eq!(named["converted"][0]["encoding"], "euc-jp");
    assert_eq!(read(&store, "texts/kanji.txt"), "仕様".as_bytes());
    let error = store
        .convert(Path::new("texts/kanji.txt"), None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("is UTF-8 already"), "{error}");
}

#[test]
fn a_named_encoding_that_does_not_read_the_original_changes_nothing() {
    let (_temp, store) = project();
    let raw = encoded(SHIFT_JIS, REQUIREMENTS);
    write(&store, "req.txt", &raw);
    let error = store
        .convert(Path::new("req.txt"), Some(EUC_JP))
        .unwrap_err();
    assert_eq!(
        arp4_cli::data::rejection(&error).unwrap()["code"],
        "encoding_unknown"
    );
    assert_eq!(read(&store, "req.txt"), raw);
}

#[test]
fn an_original_over_the_limit_in_utf8_is_not_converted() {
    let (_temp, store) = project();
    // 1 MiB in Shift_JIS takes about 1.5 MiB in UTF-8.
    let raw = encoded(SHIFT_JIS, &"ログイン画面を表示する\r\n".repeat(43_690));
    assert!(raw.len() <= 1024 * 1024);
    write(&store, "big.txt", &raw);
    crate::support::configure(&store.root, "max_text_original_mib", json!(1));
    let error = store.convert(Path::new("big.txt"), None).unwrap_err();
    assert!(
        format!("{error:#}")
            .contains("big.txt takes 2 MiB, over the 1 MiB that max_text_original_mib"),
        "{error:#}"
    );
    assert_eq!(read(&store, "big.txt"), raw);
    crate::support::configure(&store.root, "max_text_original_mib", json!(2));
    store.convert(Path::new("big.txt"), None).unwrap();
    assert_ne!(read(&store, "big.txt"), raw);
}

#[test]
fn the_command_takes_the_encoding_and_the_approval() {
    let (_temp, store) = project();
    let root = store.root.to_str().unwrap();
    let kanji = encoded(EUC_JP, "仕様");
    write(&store, "kanji.txt", &kanji);
    let (ok, reply) = cli(
        &store.root,
        &[
            "documents",
            "convert",
            "kanji.txt",
            "--approved-by",
            "user",
            "--root",
            root,
        ],
    );
    assert!(!ok);
    assert_eq!(reply["error"]["code"], "encoding_ambiguous", "{reply}");
    assert_eq!(reply["error"]["candidates"][0]["encoding"], "shift_jis");
    assert_eq!(read(&store, "kanji.txt"), kanji);
    let (ok, reply) = cli(
        &store.root,
        &[
            "documents",
            "convert",
            "kanji.txt",
            "--approved-by",
            "user",
            "--encoding",
            "EUC-JP",
            "--root",
            root,
        ],
    );
    assert!(ok, "{reply}");
    assert_eq!(reply["state"], "converted");
    assert_eq!(reply["approved_by"], "user");
    assert_eq!(read(&store, "kanji.txt"), "仕様".as_bytes());
    let (ok, reply) = cli(
        &store.root,
        &[
            "documents",
            "convert",
            "kanji.txt",
            "--approved-by",
            "user",
            "--encoding",
            "utf-8",
            "--root",
            root,
        ],
    );
    assert!(!ok);
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not UTF-8"),
        "{reply}"
    );
}
