//! Originals made to harm whoever reads them: an XML part that declares
//! entities, a package with more parts than a document has or parts that
//! inflate past what an original may hold, and a PDF of too many pages or of
//! a page that inflates past what a page may hold.
use lopdf::{Document, Object, Stream, dictionary};
use serde_json::Value;
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    process::Command,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn fixture(name: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures")
            .join(name),
    )
    .unwrap()
}

/// `package` with each part passed through `change`, and `extra` empty parts
/// added.
fn repacked(package: &[u8], change: impl Fn(&str, Vec<u8>) -> Vec<u8>, extra: usize) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(package)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        out.start_file(&name, options).unwrap();
        out.write_all(&change(&name, bytes)).unwrap();
    }
    for index in 0..extra {
        out.start_file(format!("customXml/filler{index}.xml"), options)
            .unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// Imports `bytes` as `docs/<name>` of a new project; the import's answer,
/// and the project.
fn import(name: &str, bytes: &[u8]) -> (Value, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("docs")).unwrap();
    fs::write(temp.path().join("docs").join(name), bytes).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_arp4"))
            .args(args)
            .arg("--root")
            .arg(temp.path())
            .output()
            .unwrap()
    };
    assert!(run(&["documents", "init"]).status.success());
    let output = run(&["documents", "import", &format!("docs/{name}"), "--adopt"]);
    let answer = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stdout)));
    (answer, temp)
}

/// Whether any file ARP wrote below the project holds `text`.
fn written(root: &Path, text: &str) -> bool {
    fn walk(folder: &Path, text: &[u8]) -> bool {
        fs::read_dir(folder).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, text)
            } else {
                fs::read(&path)
                    .unwrap()
                    .windows(text.len())
                    .any(|window| window == text)
            }
        })
    }
    walk(&root.join(".arp"), text.as_bytes())
}

#[test]
fn a_word_part_declaring_an_entity_is_refused_and_no_outside_file_is_read() {
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    fs::write(&secret, "KEPT-OUTSIDE-THE-PROJECT").unwrap();
    let address = format!(
        "file:///{}",
        secret.display().to_string().replace('\\', "/")
    );
    let package = repacked(
        &fixture("order.docx"),
        |name, bytes| {
            if name != "word/document.xml" {
                return bytes;
            }
            let text = String::from_utf8(bytes).unwrap();
            let body = text.find("<w:document").unwrap();
            // An external entity, and its use in the first paragraph's text.
            let declared = format!(
                "{}<!DOCTYPE doc [<!ENTITY outside SYSTEM \"{address}\">]>{}",
                &text[..body],
                &text[body..]
            );
            declared.replacen("<w:t>", "<w:t>&outside;", 1).into_bytes()
        },
        0,
    );
    let (answer, project) = import("order.docx", &package);
    assert_eq!(
        answer["error"]["message"], "XML with DTD detected",
        "{answer}"
    );
    assert!(
        !project.path().join(".arp/documents/order.docx").exists(),
        "{answer}"
    );
    assert!(!written(project.path(), "KEPT-OUTSIDE-THE-PROJECT"));
}

#[test]
fn a_package_of_more_parts_than_a_document_has_is_refused() {
    for name in ["order.docx", "order.xlsx", "order.pptx"] {
        let package = repacked(&fixture(name), |_, bytes| bytes, 10_001);
        let (answer, project) = import(name, &package);
        assert_eq!(answer["ok"], false, "{name}: {answer}");
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .contains("archive exceeds size budget"),
            "{name}: {answer}"
        );
        assert!(
            !project.path().join(".arp/documents").join(name).exists(),
            "{name}: {answer}"
        );
    }
}

/// A package whose parts inflate to more than an original may hold is
/// refused by the sizes it declares, before any part is read.
#[test]
fn a_package_inflating_past_the_size_budget_is_refused() {
    let mut archive = ZipArchive::new(Cursor::new(fixture("order.docx"))).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        out.start_file(&name, options).unwrap();
        out.write_all(&bytes).unwrap();
    }
    // 513 MiB of zeros: a few hundred kilobytes in the package.
    out.start_file("word/media/filler.bin", options).unwrap();
    let zeros = vec![0u8; 1024 * 1024];
    for _ in 0..513 {
        out.write_all(&zeros).unwrap();
    }
    let package = out.finish().unwrap().into_inner();
    assert!(package.len() < 4 * 1024 * 1024, "{}", package.len());
    let (answer, project) = import("order.docx", &package);
    assert_eq!(answer["ok"], false, "{answer}");
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("archive exceeds size budget"),
        "{answer}"
    );
    assert!(
        !project.path().join(".arp/documents/order.docx").exists(),
        "{answer}"
    );
}

/// A PDF of `pages` pages, each drawing the content stream `content`.
fn pdf(pages: usize, content: Stream) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let content = doc.add_object(content);
    let kids: Vec<Object> = (0..pages)
        .map(|_| {
            Object::Reference(doc.add_object(dictionary! {
                "Type"=>"Page","Parent"=>tree,"Contents"=>content,
                "MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()],
            }))
        })
        .collect();
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>kids,"Count"=>pages as i64}),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn a_pdf_of_more_pages_than_the_budget_is_refused() {
    let (answer, project) = import(
        "pages.pdf",
        &pdf(10_001, Stream::new(dictionary! {}, b"q Q".to_vec())),
    );
    assert_eq!(answer["ok"], false, "{answer}");
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("PDF page count exceeds budget"),
        "{answer}"
    );
    assert!(
        !project.path().join(".arp/documents/pages.pdf").exists(),
        "{answer}"
    );
}

/// A page whose content stream inflates past what a page may hold is not
/// read: the PDF is refused and nothing of it is kept.
#[test]
fn a_pdf_page_inflating_past_the_stream_budget_is_refused() {
    let mut content = Stream::new(dictionary! {}, vec![b' '; 33 * 1024 * 1024]);
    content.compress().unwrap();
    let bytes = pdf(1, content);
    assert!(bytes.len() < 1024 * 1024, "{}", bytes.len());
    let (answer, project) = import("stream.pdf", &bytes);
    assert_eq!(answer["ok"], false, "{answer}");
    assert!(
        !project.path().join(".arp/documents/stream.pdf").exists(),
        "{answer}"
    );
}
