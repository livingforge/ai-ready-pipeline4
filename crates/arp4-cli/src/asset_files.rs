//! How the pictures an import takes from an original are kept in the
//! `assets/` folder of its document.
//!
//! A metafile (EMF, WMF) is kept compressed, as `<name>.gz`: it is a list of
//! drawing records, often with an uncompressed bitmap, that the original
//! held compressed, and nothing reads it but ARP. Every other picture is
//! kept as it is, under its name: a reader opens it from the folder.
//!
//! The extraction names a picture by its name and the hash of its bytes, not
//! by how it is kept, and so does the fingerprint of the document: neither
//! changes with the compression.

use anyhow::{Context, Result};
use std::{
    borrow::Cow,
    io::{Read, Write},
    path::Path,
};

/// What follows the name of a picture kept compressed.
const PACKED: &str = ".gz";

/// Whether the picture named `name` is kept compressed.
pub fn packed(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(extension.to_ascii_lowercase().as_str(), "emf" | "wmf")
    })
}

/// The name of the file that keeps the picture named `name`.
pub fn stored_name(name: &str) -> Cow<'_, str> {
    if packed(name) {
        Cow::Owned(format!("{name}{PACKED}"))
    } else {
        Cow::Borrowed(name)
    }
}

/// The name of the picture the file named `stored` keeps.
pub fn name_of(stored: &str) -> &str {
    match stored.strip_suffix(PACKED) {
        Some(name) if packed(name) => name,
        _ => stored,
    }
}

/// The bytes of the file that keeps the picture `name`, whose bytes are
/// `bytes`. The same bytes give the same file: no time and no name is
/// written.
pub fn stored<'a>(name: &str, bytes: &'a [u8]) -> Result<Cow<'a, [u8]>> {
    if !packed(name) {
        return Ok(Cow::Borrowed(bytes));
    }
    let mut encoder = flate2::write::GzEncoder::new(
        Vec::with_capacity(bytes.len() / 8),
        flate2::Compression::default(),
    );
    encoder.write_all(bytes)?;
    Ok(Cow::Owned(encoder.finish()?))
}

/// The bytes of the picture that `kept`, the bytes of the file named
/// `stored`, keeps.
pub fn picture(stored: &str, kept: Vec<u8>) -> Result<Vec<u8>> {
    if name_of(stored) == stored {
        return Ok(kept);
    }
    let mut bytes = Vec::with_capacity(kept.len() * 8);
    flate2::read::GzDecoder::new(kept.as_slice())
        .read_to_end(&mut bytes)
        .with_context(|| format!("{stored} is not a compressed picture"))?;
    Ok(bytes)
}

/// The bytes of the picture the file at `path` keeps.
pub fn read_stored(path: &Path) -> Result<Vec<u8>> {
    let kept = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    picture(
        &path.file_name().unwrap_or_default().to_string_lossy(),
        kept,
    )
}

/// The file of `folder`, the `assets/` folder of a document, that keeps the
/// picture named `name`.
pub fn file(folder: &Path, name: &str) -> std::path::PathBuf {
    folder.join(stored_name(name).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_metafile_is_kept_compressed_and_read_back_as_it_was() {
        let bytes: Vec<u8> = (0..40_000u32).flat_map(|i| (i % 7).to_le_bytes()).collect();
        for name in ["image-001.emf", "sub/Image.WMF"] {
            let kept = stored(name, &bytes).unwrap();
            assert!(kept.len() < bytes.len() / 10, "{name} is compressed");
            assert_eq!(
                kept,
                stored(name, &bytes).unwrap(),
                "the same file each time"
            );
            let file = stored_name(name);
            assert_eq!(file, format!("{name}.gz"));
            assert_eq!(name_of(&file), name);
            assert_eq!(picture(&file, kept.into_owned()).unwrap(), bytes);
        }
    }

    #[test]
    fn other_pictures_are_kept_as_they_are() {
        for name in ["image-001.png", "photo.jpeg", "notes.gz", "archive.png.gz"] {
            assert_eq!(stored_name(name), name);
            assert_eq!(name_of(name), name);
            assert_eq!(stored(name, b"bytes").unwrap().as_ref(), b"bytes");
            assert_eq!(picture(name, b"bytes".to_vec()).unwrap(), b"bytes");
        }
    }

    #[test]
    fn a_file_that_is_not_compressed_under_a_compressed_name_is_refused() {
        let error = picture("image-001.emf.gz", b"plain".to_vec()).unwrap_err();
        assert!(format!("{error:#}").contains("is not a compressed picture"));
    }
}
