//! Import leaves originals that open only with their protection removed
//! alone. `documents unprotect`, or import where the project lets it, removes
//! the encryption of Office originals and saves them over unencrypted.
use crate::support::office_encryption;

use anyhow::bail;
use arp4_cli::{
    document_source::encryption::{self, Protection},
    documents::{Store, Unprotection},
    rights_management::Unprotected,
};
use office_encryption::Hash;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// The password of the Excel-encrypted fixture (see make_encrypted.ps1).
const PASSWORD: &str = "ARP 暗号 4";

type Remove = fn(&Path, &Path) -> anyhow::Result<Unprotected>;

fn encrypted_fixture(name: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/encrypted")
            .join(name),
    )
    .unwrap()
}

fn plain(name: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures")
            .join(name),
    )
    .unwrap()
}

fn project() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    (temp, store)
}

/// A project whose configuration lets import remove the protection of
/// originals.
fn project_unprotecting() -> (tempfile::TempDir, Store) {
    let (temp, store) = project();
    crate::support::configure(temp.path(), "protected_originals", json!("unprotect"));
    (temp, store)
}

/// A one-page PDF that opens with the password `user` only.
fn password_pdf() -> Vec<u8> {
    use lopdf::{Document, Object, Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font =
        doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 72 720 Td (secret) Tj ET".to_vec(),
    ));
    let page = doc.add_object(dictionary! {
        "Type"=>"Page",
        "Parent"=>pages,
        "Contents"=>content,
        "MediaBox"=>vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources"=>dictionary! {"Font"=>dictionary! {"F1"=>font}},
    });
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", catalog);
    let id = Object::string_literal("0123456789abcdef");
    doc.trailer.set("ID", vec![id.clone(), id]);
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner",
        user_password: "user",
        key_length: 128,
        permissions: lopdf::Permissions::PRINTABLE,
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    let mut bytes = vec![];
    doc.save_to(&mut bytes).unwrap();
    bytes
}

fn original(store: &Store, name: &str) -> PathBuf {
    store.root.join("docs").join(name)
}

fn with_password() -> Unprotection {
    Unprotection::new(vec!["wrong".into(), PASSWORD.into()])
}

/// The address and value of every cell the import extracted; a formula cell
/// gives its formula, as Excel saves the values it calculated.
fn cells(result: &Value) -> Vec<(String, Value)> {
    let proposal = Path::new(result["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json"))
        .unwrap()
        .to_value();
    extraction["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|sheet| sheet["cells"].as_array().unwrap())
        .map(|cell| {
            let value = if cell["type"] == "formula" {
                &cell["formula"]
            } else {
                &cell["value"]
            };
            (cell["address"].as_str().unwrap().to_owned(), value.clone())
        })
        .collect()
}

#[test]
fn excel_encrypted_workbook_decrypts_with_its_password() {
    let raw = encrypted_fixture("order.xlsx");
    assert_eq!(encryption::protection(&raw), Some(Protection::Password));
    let package = encryption::decrypt(&raw, &["wrong".into(), PASSWORD.into()]).unwrap();
    assert!(package.starts_with(b"PK\x03\x04"));
    assert_eq!(encryption::protection(&package), None);
}

#[test]
fn import_leaves_protected_originals_alone() {
    let (_temp, store) = project();
    fs::create_dir_all(original(&store, "orders")).unwrap();
    let originals = [
        ("orders/encrypted.xlsx", encrypted_fixture("order.xlsx")),
        ("orders/labelled.docx", office_encryption::rights_managed()),
        ("orders/locked.pdf", password_pdf()),
    ];
    for (name, bytes) in &originals {
        fs::write(original(&store, name), bytes).unwrap();
    }
    fs::write(original(&store, "orders/plain.docx"), plain("order.docx")).unwrap();
    // Passwords and Office are not used: the project does not let import.
    let unprotection = Unprotection::with_rights_management(
        vec![PASSWORD.into(), "user".into()],
        office_removes_a_label,
    );
    let result = store
        .import_folder(Path::new("orders"), false, &unprotection)
        .unwrap();
    assert_eq!(result["imported"], json!(["orders/plain.docx"]));
    assert_eq!(result["failed"], json!([]));
    assert_eq!(result["unprotected"], json!([]));
    let skipped: Vec<(&str, &str)> = result["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["document_id"].as_str().unwrap(),
                item["protection"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        skipped,
        [
            ("orders/encrypted.xlsx", "password"),
            ("orders/labelled.docx", "rights_management"),
            ("orders/locked.pdf", "password"),
        ]
    );
    for (name, bytes) in &originals {
        let error = format!(
            "{:#}",
            store
                .import_with(Path::new(name), false, &unprotection)
                .unwrap_err()
        );
        assert!(error.contains("is not imported"), "{name}: {error}");
        assert_eq!(&fs::read(original(&store, name)).unwrap(), bytes, "{name}");
    }
    assert_eq!(store.ids("changes", None).unwrap(), ["orders/plain.docx"]);
}

#[test]
fn protected_originals_are_listed_with_how_their_protection_is_removed() {
    let (_temp, store) = project();
    fs::create_dir_all(original(&store, "orders")).unwrap();
    fs::write(
        original(&store, "orders/encrypted.xlsx"),
        encrypted_fixture("order.xlsx"),
    )
    .unwrap();
    fs::write(
        original(&store, "labelled.docx"),
        office_encryption::rights_managed(),
    )
    .unwrap();
    fs::write(original(&store, "locked.pdf"), password_pdf()).unwrap();
    fs::write(original(&store, "plain.docx"), plain("order.docx")).unwrap();
    store.import(Path::new("plain.docx")).unwrap();
    assert_eq!(
        json!(store.protected(None).unwrap()),
        json!([
            {"document_id":"labelled.docx","format":"docx","protection":"rights_management","removal":"office"},
            {"document_id":"locked.pdf","format":"pdf","protection":"password","removal":"manual"},
            {"document_id":"orders/encrypted.xlsx","format":"xlsx","protection":"password","removal":"password"},
        ])
    );
    assert_eq!(
        json!(store.protected(Some(Path::new("orders"))).unwrap()),
        json!([{"document_id":"orders/encrypted.xlsx","format":"xlsx","protection":"password","removal":"password"}])
    );
    assert_eq!(
        json!(store.protected(Some(Path::new("plain.docx"))).unwrap()),
        json!([])
    );
}

#[test]
fn unprotect_saves_an_approved_original_unencrypted_for_import() {
    let (_temp, store) = project();
    let path = original(&store, "order.xlsx");
    fs::write(&path, encrypted_fixture("order.xlsx")).unwrap();
    fs::write(original(&store, "plain.xlsx"), plain("order.xlsx")).unwrap();
    let result = store
        .unprotect(Path::new("order.xlsx"), &with_password())
        .unwrap();
    assert_eq!(
        result,
        json!({"unprotected":[{"document_id":"order.xlsx","protection":"password"}],
            "not_removable":[],"failed":[]})
    );
    assert_eq!(encryption::protection(&fs::read(&path).unwrap()), None);
    assert_eq!(json!(store.protected(None).unwrap()), json!([]));
    let imported = store.import(Path::new("order.xlsx")).unwrap();
    let unencrypted = store.import(Path::new("plain.xlsx")).unwrap();
    assert_eq!(cells(&imported), cells(&unencrypted));
    let error = store
        .unprotect(Path::new("plain.xlsx"), &with_password())
        .unwrap_err()
        .to_string();
    assert!(error.contains("plain.xlsx is not protected"), "{error}");
}

#[test]
fn unprotect_of_a_folder_keeps_what_it_cannot_unprotect() {
    let (_temp, store) = project();
    fs::create_dir_all(original(&store, "orders")).unwrap();
    let other = office_encryption::agile(&plain("order.docx"), "another", Hash::Sha512, 256);
    let pdf = password_pdf();
    fs::write(
        original(&store, "orders/encrypted.xlsx"),
        encrypted_fixture("order.xlsx"),
    )
    .unwrap();
    fs::write(original(&store, "orders/other.docx"), &other).unwrap();
    fs::write(original(&store, "orders/locked.pdf"), &pdf).unwrap();
    fs::write(original(&store, "orders/plain.docx"), plain("order.docx")).unwrap();
    let result = store
        .unprotect(Path::new("orders"), &with_password())
        .unwrap();
    assert_eq!(
        result["unprotected"],
        json!([{"document_id":"orders/encrypted.xlsx","protection":"password"}])
    );
    assert_eq!(
        result["not_removable"][0]["document_id"],
        "orders/locked.pdf"
    );
    assert_eq!(result["failed"][0]["document_id"], "orders/other.docx");
    let reason = result["failed"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("none of the 2 password(s)"), "{reason}");
    assert_eq!(
        fs::read(original(&store, "orders/other.docx")).unwrap(),
        other
    );
    assert_eq!(
        fs::read(original(&store, "orders/locked.pdf")).unwrap(),
        pdf
    );
    assert_eq!(
        fs::read(original(&store, "orders/plain.docx")).unwrap(),
        plain("order.docx")
    );
    // A protected PDF named is refused: ARP does not remove its encryption.
    let error = store
        .unprotect(Path::new("orders/locked.pdf"), &with_password())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("does not remove the encryption of a PDF"),
        "{error}"
    );
}

#[test]
fn import_saves_a_password_encrypted_workbook_unencrypted_where_the_project_lets_it() {
    let (_temp, store) = project_unprotecting();
    fs::write(
        original(&store, "order.xlsx"),
        encrypted_fixture("order.xlsx"),
    )
    .unwrap();
    fs::write(original(&store, "plain.xlsx"), plain("order.xlsx")).unwrap();
    let result = store
        .import_with(Path::new("order.xlsx"), false, &with_password())
        .unwrap();
    assert_eq!(result["unprotected"], json!({"protection":"password"}));
    let saved = fs::read(original(&store, "order.xlsx")).unwrap();
    assert!(saved.starts_with(b"PK\x03\x04"));
    assert_eq!(encryption::protection(&saved), None);
    let unencrypted = store.import(Path::new("plain.xlsx")).unwrap();
    assert_eq!(cells(&result), cells(&unencrypted));
    // The original is unencrypted now, so importing it again needs no password.
    let again = store.import(Path::new("order.xlsx")).unwrap();
    assert_eq!(again["state"], "unchanged");
}

#[test]
fn word_and_powerpoint_originals_decrypt_with_agile_and_standard_encryption() {
    let (_temp, store) = project_unprotecting();
    let cases = [
        (
            "order.docx",
            "order.docx",
            office_encryption::agile(&plain("order.docx"), PASSWORD, Hash::Sha512, 256),
        ),
        (
            "order.pptx",
            "order.pptx",
            office_encryption::agile(&plain("order.pptx"), PASSWORD, Hash::Sha1, 128),
        ),
        (
            "standard.docx",
            "order.docx",
            office_encryption::standard(&plain("order.docx"), PASSWORD),
        ),
    ];
    for (name, source, encrypted) in cases {
        fs::write(original(&store, name), encrypted).unwrap();
        let result = store
            .import_with(Path::new(name), false, &with_password())
            .unwrap();
        assert_eq!(result["unprotected"]["protection"], "password", "{name}");
        assert_eq!(
            fs::read(original(&store, name)).unwrap(),
            plain(source),
            "{name}"
        );
        assert!(!cells(&result).is_empty(), "{name}");
    }
}

#[test]
fn encrypted_originals_that_cannot_be_decrypted_stay_unchanged() {
    let (_temp, store) = project_unprotecting();
    let path = original(&store, "order.docx");
    let package = plain("order.docx");
    let encrypted = office_encryption::agile(&package, PASSWORD, Hash::Sha512, 256);
    // Change one encrypted byte of the package, found after its size field.
    let size = (package.len() as u64).to_le_bytes();
    let start = encrypted
        .windows(8)
        .position(|w| w == size)
        .expect("the package size field");
    let mut tampered = encrypted.clone();
    tampered[start + 8 + 100] ^= 1;
    for (bytes, unprotection, expected) in [
        (&encrypted, Unprotection::default(), "--password-stdin"),
        (
            &encrypted,
            Unprotection::new(vec!["wrong".into()]),
            "none of the 1 password(s)",
        ),
        (&tampered, with_password(), "integrity check"),
    ] {
        fs::write(&path, bytes).unwrap();
        let error = format!(
            "{:#}",
            store
                .import_with(Path::new("order.docx"), false, &unprotection)
                .unwrap_err()
        );
        assert!(error.contains(expected), "{expected}: {error}");
        assert_eq!(&fs::read(&path).unwrap(), bytes);
        assert!(store.ids("changes", None).unwrap().is_empty());
    }
}

fn office_removes_a_label(original: &Path, stage: &Path) -> anyhow::Result<Unprotected> {
    let project = original.parent().unwrap().parent().unwrap();
    assert!(stage.is_dir() && stage.starts_with(project.join(".arp/work")));
    assert_eq!(
        encryption::protection(&fs::read(original)?),
        Some(Protection::RightsManagement)
    );
    Ok(Unprotected {
        bytes: plain("order.docx"),
        removed: vec!["sensitivity_label".into()],
    })
}

fn office_refuses(_: &Path, _: &Path) -> anyhow::Result<Unprotected> {
    bail!(
        "Office refused to remove the sensitivity label; the label policy or the signed-in account's rights do not allow it"
    )
}

fn office_keeps_the_protection(_: &Path, _: &Path) -> anyhow::Result<Unprotected> {
    Ok(Unprotected {
        bytes: office_encryption::rights_managed(),
        removed: vec![],
    })
}

#[test]
fn unprotect_removes_rights_management_protection_by_office() {
    let (_temp, store) = project();
    let path = original(&store, "order.docx");
    let protected = office_encryption::rights_managed();
    fs::write(&path, &protected).unwrap();
    let refused = Unprotection::with_rights_management(vec![], office_refuses);
    let error = format!(
        "{:#}",
        store
            .unprotect(Path::new("order.docx"), &refused)
            .unwrap_err()
    );
    assert!(error.contains("label policy"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), protected);
    let unprotection = Unprotection::with_rights_management(vec![], office_removes_a_label);
    let result = store
        .unprotect(Path::new("order.docx"), &unprotection)
        .unwrap();
    assert_eq!(
        result["unprotected"],
        json!([{"document_id":"order.docx","protection":"rights_management","removed":["sensitivity_label"]}])
    );
    assert_eq!(fs::read(&path).unwrap(), plain("order.docx"));
    assert!(!store.arp.join("work").exists());
}

#[test]
fn rights_management_protection_is_removed_by_office() {
    let (_temp, store) = project_unprotecting();
    let path = original(&store, "order.docx");
    fs::write(&path, office_encryption::rights_managed()).unwrap();
    let unprotection = Unprotection::with_rights_management(vec![], office_removes_a_label);
    let result = store
        .import_with(Path::new("order.docx"), false, &unprotection)
        .unwrap();
    assert_eq!(
        result["unprotected"],
        json!({"protection":"rights_management","removed":["sensitivity_label"]})
    );
    assert_eq!(fs::read(&path).unwrap(), plain("order.docx"));
    assert!(!store.arp.join("work").exists());
}

#[test]
fn rights_management_failures_leave_the_original_protected() {
    let (_temp, store) = project_unprotecting();
    let path = original(&store, "order.docx");
    let protected = office_encryption::rights_managed();
    fs::write(&path, &protected).unwrap();
    for (remove, expected) in [
        (office_refuses as Remove, "label policy"),
        (
            office_keeps_the_protection as Remove,
            "not an Open XML package",
        ),
    ] {
        let unprotection = Unprotection::with_rights_management(vec![], remove);
        let error = format!(
            "{:#}",
            store
                .import_with(Path::new("order.docx"), false, &unprotection)
                .unwrap_err()
        );
        assert!(error.contains(expected), "{expected}: {error}");
        assert_eq!(fs::read(&path).unwrap(), protected);
        assert!(!store.arp.join("work").exists());
    }
}

#[test]
fn folder_import_lists_the_originals_it_unprotected() {
    let (_temp, store) = project_unprotecting();
    fs::create_dir_all(original(&store, "orders")).unwrap();
    fs::write(
        original(&store, "orders/encrypted.xlsx"),
        encrypted_fixture("order.xlsx"),
    )
    .unwrap();
    fs::write(original(&store, "orders/plain.docx"), plain("order.docx")).unwrap();
    let result = store
        .import_folder(Path::new("orders"), false, &with_password())
        .unwrap();
    assert_eq!(
        result["imported"],
        json!(["orders/encrypted.xlsx", "orders/plain.docx"])
    );
    assert_eq!(
        result["unprotected"],
        json!([{"document_id":"orders/encrypted.xlsx","protection":"password"}])
    );
    assert_eq!(result["failed"], json!([]));
}

/// Runs the Office worker that removes rights management protection on
/// unprotected originals: each application opens the copy, reads its
/// permission and label, and saves it as the same format. Removing real
/// protection needs a rights management tenant and is checked by hand.
#[test]
#[ignore = "requires Windows with desktop Excel, Word and PowerPoint"]
fn native_office_worker_saves_unprotected_copies() {
    let temp = tempfile::tempdir().unwrap();
    for name in ["order.xlsx", "order.docx", "order.pptx"] {
        let original = temp.path().join(name);
        fs::write(&original, plain(name)).unwrap();
        let stage = temp.path().join(format!("stage-{name}"));
        fs::create_dir(&stage).unwrap();
        let saved = arp4_cli::rights_management::remove(&original, &stage)
            .unwrap_or_else(|error| panic!("{name}: {error:#}"));
        assert!(saved.removed.is_empty(), "{name}: {:?}", saved.removed);
        assert!(saved.bytes.starts_with(b"PK\x03\x04"), "{name}");
        assert_eq!(fs::read(&original).unwrap(), plain(name), "{name}");
    }
}

fn cli(root: &Path, args: &[&str], stdin: &str, success: bool) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{args:?}: stdout={}, stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(output.status.success(), success, "{args:?}: {result}");
    result
}

fn message(result: &Value) -> &str {
    result["error"]["message"].as_str().unwrap()
}

#[test]
fn cli_unprotects_with_passwords_from_standard_input_once_approved() {
    let (_temp, store) = project();
    let path = original(&store, "order.xlsx");
    let encrypted = encrypted_fixture("order.xlsx");
    fs::write(&path, &encrypted).unwrap();
    let refused = cli(&store.root, &["import", "order.xlsx"], "", false);
    assert!(
        message(&refused).contains("documents unprotect"),
        "{refused}"
    );
    let input = format!("wrong\r\n{PASSWORD}\r\n");
    let refused = cli(
        &store.root,
        &["import", "order.xlsx", "--password-stdin"],
        &input,
        false,
    );
    assert!(
        message(&refused).contains("protected_originals"),
        "{refused}"
    );
    let folder = cli(&store.root, &["import", "docs"], "", true);
    assert_eq!(folder["skipped"][0]["document_id"], "order.xlsx");
    assert_eq!(folder["skipped"][0]["protection"], "password");
    assert_eq!(fs::read(&path).unwrap(), encrypted);

    let listed = cli(&store.root, &["protected"], "", true);
    assert_eq!(
        listed["items"],
        json!([{"document_id":"order.xlsx","format":"xlsx","protection":"password","removal":"password"}])
    );

    let approved = [
        "unprotect",
        "order.xlsx",
        "--password-stdin",
        "--approved-by",
    ];
    let empty = cli(
        &store.root,
        &[&approved[..], &["Sato"]].concat(),
        "\r\n",
        false,
    );
    assert!(message(&empty).contains("read no password"), "{empty}");
    let unnamed = cli(
        &store.root,
        &[&approved[..], &[" "]].concat(),
        &input,
        false,
    );
    assert!(message(&unnamed).contains("--approved-by"), "{unnamed}");
    assert_eq!(fs::read(&path).unwrap(), encrypted);
    let unprotected = cli(
        &store.root,
        &[&approved[..], &["Sato"]].concat(),
        &input,
        true,
    );
    assert_eq!(unprotected["state"], "unprotected");
    assert_eq!(unprotected["approved_by"], "Sato");
    assert_eq!(unprotected["unprotected"][0]["document_id"], "order.xlsx");
    assert_eq!(encryption::protection(&fs::read(&path).unwrap()), None);
    let imported = cli(&store.root, &["import", "order.xlsx"], "", true);
    assert_eq!(imported["state"], "needs_record");
}

#[test]
fn cli_import_reads_passwords_where_the_project_lets_it_unprotect() {
    let (_temp, store) = project_unprotecting();
    let path = original(&store, "order.xlsx");
    fs::write(&path, encrypted_fixture("order.xlsx")).unwrap();
    let refused = cli(&store.root, &["import", "order.xlsx"], "", false);
    assert!(message(&refused).contains("--password-stdin"), "{refused}");
    let input = format!("wrong\r\n{PASSWORD}\r\n");
    let imported = cli(
        &store.root,
        &["import", "order.xlsx", "--password-stdin"],
        &input,
        true,
    );
    assert_eq!(imported["state"], "needs_record");
    assert_eq!(imported["unprotected"]["protection"], "password");
    assert_eq!(encryption::protection(&fs::read(&path).unwrap()), None);
}
