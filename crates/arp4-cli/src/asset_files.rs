//! Which of the pictures an import takes from an original are kept in the
//! `assets/` folder of its document.

/// Whether the picture named `name` is kept in the folder, where a reader
/// opens it. A metafile (EMF, WMF) is not: nothing opens one from there, the
/// original holds it, and the extraction names it with the hash of its bytes
/// and what was read in it.
pub fn kept(name: &str) -> bool {
    !name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(extension.to_ascii_lowercase().as_str(), "emf" | "wmf")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_but_a_metafile_is_kept() {
        for name in ["image-001.emf", "sub/Image.WMF"] {
            assert!(!kept(name), "{name}");
        }
        for name in ["image-001.png", "photo.jpeg", "emf", "notes.emf.png"] {
            assert!(kept(name), "{name}");
        }
    }
}
