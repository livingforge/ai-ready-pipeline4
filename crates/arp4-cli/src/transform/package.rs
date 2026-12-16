//! What the writers of new Office files share: the parts of an Open XML
//! package, text as XML, and the images a file can hold.
use anyhow::Result;
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

pub(super) const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
pub(super) const RELATIONSHIPS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// The parts of a package, in the order they are written.
#[derive(Default)]
pub(super) struct Package {
    parts: Vec<(String, Vec<u8>)>,
}

impl Package {
    /// Adds the XML part `name`, `body` after the XML declaration.
    pub(super) fn xml(&mut self, name: &str, body: &str) {
        self.parts
            .push((name.to_owned(), format!("{XML}\n{body}").into_bytes()));
    }

    pub(super) fn part(&mut self, name: &str, bytes: Vec<u8>) {
        self.parts.push((name.to_owned(), bytes));
    }

    /// The relationships part `name` of the relationships `targets`: each
    /// its ID, the end of its type and its target.
    pub(super) fn relationships(&mut self, name: &str, targets: &[(String, &str, String)]) {
        let mut body = String::from(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        );
        for (id, kind, target) in targets {
            let kind = if kind.starts_with("http") {
                (*kind).to_owned()
            } else {
                format!("{RELATIONSHIPS}/{kind}")
            };
            body.push_str(&format!(
                r#"<Relationship Id="{id}" Type="{kind}" Target="{}"/>"#,
                escape(target)
            ));
        }
        body.push_str("</Relationships>");
        self.xml(name, &body);
    }

    /// The package as a ZIP file.
    pub(super) fn finish(self) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in &self.parts {
            zip.start_file(name.as_str(), SimpleFileOptions::default())?;
            zip.write_all(bytes)?;
        }
        Ok(zip.finish()?.into_inner())
    }
}

/// `text` as XML text or an attribute value: the characters XML gives a
/// meaning escaped, and those XML 1.0 has no place for left out.
pub(super) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if u32::from(c) < 0x20 || matches!(u32::from(c), 0xFFFE | 0xFFFF) => {}
            c => out.push(c),
        }
    }
    out
}

/// An image a new Office file holds as it is: its extension, its content
/// type and its size in pixels.
pub(super) struct Image {
    pub(super) extension: &'static str,
    pub(super) content_type: &'static str,
    pub(super) width: u32,
    pub(super) height: u32,
}

/// What `bytes` are as an image a new Office file holds: a PNG, JPEG or GIF
/// stating its size; none for another format, such as SVG or a metafile.
pub(super) fn image(bytes: &[u8]) -> Option<Image> {
    let be16 = |at: usize| {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let (extension, content_type, (width, height)) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let number = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        if bytes.get(12..16)? != b"IHDR" {
            return None;
        }
        ("png", "image/png", (number(16)?, number(20)?))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        let le16 = |at: usize| {
            Some(u32::from(u16::from_le_bytes(
                bytes.get(at..at + 2)?.try_into().ok()?,
            )))
        };
        ("gif", "image/gif", (le16(6)?, le16(8)?))
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        // The frame header of the first start-of-frame segment.
        let mut at = 2;
        let size = loop {
            if *bytes.get(at)? != 0xff {
                return None;
            }
            let marker = *bytes.get(at + 1)?;
            if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                break (be16(at + 7)?, be16(at + 5)?);
            }
            if matches!(marker, 0xd0..=0xd9 | 0x01 | 0xff) {
                at += if marker == 0xff { 1 } else { 2 };
                continue;
            }
            at += 2 + be16(at + 2)? as usize;
        };
        ("jpeg", "image/jpeg", size)
    } else {
        return None;
    };
    (width > 0 && height > 0).then_some(Image {
        extension,
        content_type,
        width,
        height,
    })
}

/// The bytes of the image asset `asset` of the folder `records` of a
/// document's records, with what it is as an image; none for an asset not
/// kept, outside the folder, or of a format a new file does not hold.
pub(super) fn asset(records: &std::path::Path, asset: &str) -> Option<(Vec<u8>, Image)> {
    // A step naming a drive (`C:`) would replace the folder it is joined to.
    let inside = asset
        .split('/')
        .all(|step| !step.is_empty() && step != ".." && step != "." && !step.contains(['\\', ':']));
    if !inside {
        return None;
    }
    let bytes = std::fs::read(records.join(asset)).ok()?;
    let image = image(&bytes)?;
    Some((bytes, image))
}

/// The width of `text` in ems, a wide character one em and another six
/// tenths: the letters and digits of the fonts written are about so wide,
/// and a width taken too narrow breaks a line the estimate has not counted.
pub(super) fn ems(text: &str) -> f64 {
    text.chars()
        .map(|c| if crate::excel::wide(c) { 1.0 } else { 0.6 })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_of_an_image_is_read_from_its_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([0, 0, 1, 0, 0, 0, 0, 0x80, 8, 2, 0, 0, 0]);
        let read = image(&png).unwrap();
        assert_eq!((read.extension, read.width, read.height), ("png", 256, 128));
        let gif = b"GIF89a\x10\x00\x20\x00".to_vec();
        let read = image(&gif).unwrap();
        assert_eq!((read.extension, read.width, read.height), ("gif", 16, 32));
        // SOI, APP0 of four bytes, then a baseline frame of 3 by 5.
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc0, 0, 11, 8, 0, 5, 0, 3,
        ];
        let read = image(&jpeg).unwrap();
        assert_eq!((read.extension, read.width, read.height), ("jpeg", 3, 5));
        assert!(image(b"<svg/>").is_none());
        assert_eq!(escape("a<b&\"c\"\u{1}\n"), "a&lt;b&amp;&quot;c&quot;\n");
    }

    /// A PNG's signature and header, `width` by `height`.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes
    }

    #[test]
    fn an_asset_is_read_from_the_folder_of_the_records_alone() {
        let folder = tempfile::tempdir().unwrap();
        let records = folder.path().join("records");
        std::fs::create_dir_all(records.join("pictures")).unwrap();
        std::fs::write(records.join("pictures/a.png"), png(4, 3)).unwrap();
        std::fs::write(records.join("pictures/a.svg"), "<svg/>").unwrap();
        let outside = folder.path().join("outside.png");
        std::fs::write(&outside, png(4, 3)).unwrap();
        let (bytes, image) = asset(&records, "pictures/a.png").unwrap();
        assert_eq!((image.width, image.height), (4, 3));
        assert_eq!(bytes, png(4, 3));
        let absolute = outside.to_str().unwrap().replace('\\', "/");
        for name in [
            "pictures/a.svg",
            "pictures/lost.png",
            "../outside.png",
            "pictures/../../outside.png",
            "pictures\\a.png",
            "/pictures/a.png",
            "",
            &absolute,
        ] {
            assert!(asset(&records, name).is_none(), "{name}");
        }
    }
}
