//! A VBA project storage (MS-OVBA) as Excel saves it into `xl/vbaProject.bin`,
//! with module sources in Shift_JIS (code page 932).
use std::io::{Cursor, Write};

/// A compressed container holding `data` as literal bytes only.
fn compressed(data: &[u8]) -> Vec<u8> {
    // A chunk holds at most 4098 bytes: its header, and a flag byte per 8 literals.
    assert!(data.len() <= 3640, "the test source fits in one chunk");
    let mut chunk = vec![];
    for group in data.chunks(8) {
        chunk.push(0);
        chunk.extend_from_slice(group);
    }
    let header = 0xB000 | (chunk.len() as u16 + 2 - 3);
    let mut out = vec![1];
    out.extend_from_slice(&header.to_le_bytes());
    out.extend_from_slice(&chunk);
    out
}

fn record(dir: &mut Vec<u8>, id: u16, data: &[u8]) {
    dir.extend_from_slice(&id.to_le_bytes());
    dir.extend_from_slice(&(data.len() as u32).to_le_bytes());
    dir.extend_from_slice(data);
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// The project storage with `modules` as (name, source) pairs.
pub fn vba_project(modules: &[(&str, &str)]) -> Vec<u8> {
    let sjis = |text: &str| encoding_rs::SHIFT_JIS.encode(text).0.into_owned();
    let mut dir = vec![];
    record(&mut dir, 0x0001, &3u32.to_le_bytes());
    record(&mut dir, 0x0003, &932u16.to_le_bytes());
    record(&mut dir, 0x0004, b"VBAProject");
    // PROJECTVERSION: its size field says 4 and 6 bytes follow it.
    dir.extend_from_slice(&[0x09, 0x00, 0x04, 0x00, 0x00, 0x00]);
    dir.extend_from_slice(&[0x5E, 0x01, 0x00, 0x00, 0x05, 0x00]);
    record(&mut dir, 0x000F, &(modules.len() as u16).to_le_bytes());
    record(&mut dir, 0x0013, &0xFFFFu16.to_le_bytes());
    let mut file = cfb::CompoundFile::create(Cursor::new(vec![])).unwrap();
    file.create_storage("/VBA").unwrap();
    // The performance cache before each module's source, as Excel writes one.
    let cache = [0xCCu8; 16];
    for (name, source) in modules {
        record(&mut dir, 0x0019, &sjis(name));
        record(&mut dir, 0x0047, &utf16(name));
        record(&mut dir, 0x001A, &sjis(name));
        record(&mut dir, 0x0032, &utf16(name));
        record(&mut dir, 0x0031, &(cache.len() as u32).to_le_bytes());
        record(&mut dir, 0x0021, &[]);
        record(&mut dir, 0x002B, &[]);
        let source = format!(
            "Attribute VB_Name = \"{name}\"\r\n{}",
            source.replace('\n', "\r\n")
        );
        let mut stream = file.create_stream(format!("/VBA/{name}")).unwrap();
        stream.write_all(&cache).unwrap();
        stream.write_all(&compressed(&sjis(&source))).unwrap();
    }
    record(&mut dir, 0x0010, &[]);
    file.create_stream("/VBA/dir")
        .unwrap()
        .write_all(&compressed(&dir))
        .unwrap();
    file.flush().unwrap();
    file.into_inner().into_inner()
}
