//! What the engines read in the pictures of a project, kept in its cache for
//! the next import of the same picture: a document imported again after an
//! edit, or another that shows the same picture, is otherwise read anew at
//! some seconds a picture.
//!
//! Kept is what each call of an engine gave, under what it was given: the
//! pixels, the engine and its language. What is made of it by the words of
//! the document ([`super::Known`]) is made each time, as those words change
//! while the picture does not. A picture is a file, named by its bytes and
//! the program that read it.
use super::Lines;
use crate::data;
use anyhow::Result;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read as _,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

/// The pictures whose readings are kept; those read longest ago go first.
const PICTURES: usize = 2000;
/// The readings of one picture from which on those its last import did not
/// use are left out: parts of it are read again by where the words of the
/// document stand in it, and these change with the document.
const READINGS: usize = 1000;

/// The words of each line, and how far their text was found turned.
pub(super) type Reading = (Lines, f64);
/// A [`Reading`] with its numbers as their bits: written as decimals they
/// are read back a hair off.
type Exact = (Vec<Vec<(String, [u64; 4])>>, u64);

/// The readings of one picture. Without a file, as by default, each is made
/// anew and none is kept.
#[derive(Default)]
pub(super) struct Kept {
    file: Option<PathBuf>,
    readings: Mutex<Readings>,
}

#[derive(Default)]
struct Readings {
    all: BTreeMap<String, Value>,
    used: BTreeSet<String>,
    added: bool,
}

/// A picture an engine is given: its width, its height and its pixels.
pub(super) type Given<'a> = (usize, usize, &'a [u8]);

impl Kept {
    /// The readings kept in `folder` of the picture `bytes`: none where the
    /// file is missing or does not read back.
    pub(super) fn of(folder: Option<&Path>, bytes: &[u8]) -> Self {
        let file = folder.and_then(|folder| file_of(folder, bytes));
        let all = file.as_deref().and_then(stored).unwrap_or_default();
        Self {
            file,
            readings: Mutex::new(Readings {
                all,
                ..Readings::default()
            }),
        }
    }

    /// What `read` makes of the picture `given`, or what it made of it
    /// before. `engine` names what reads it and all else the reading depends
    /// on; where it cannot be named, the picture is read. A failure is not
    /// kept.
    pub(super) fn or_read<T: Serialize + DeserializeOwned, E>(
        &self,
        engine: impl FnOnce() -> Option<String>,
        given: Given<'_>,
        read: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(engine) = self.file.as_ref().and_then(|_| engine()) else {
            return read();
        };
        let (width, height, pixels) = given;
        let mut key = Sha256::new();
        key.update(format!("{engine}\0{width}x{height}\0"));
        key.update(pixels);
        let key = format!("{:x}", key.finalize());
        let lock = || self.readings.lock().unwrap_or_else(PoisonError::into_inner);
        let before = lock().all.get(&key).cloned();
        if let Some(before) = before.and_then(|value| serde_json::from_value(value).ok()) {
            lock().used.insert(key);
            return Ok(before);
        }
        let made = read()?;
        if let Ok(value) = serde_json::to_value(&made) {
            let mut readings = lock();
            readings.all.insert(key.clone(), value);
            readings.used.insert(key);
            readings.added = true;
        }
        Ok(made)
    }

    /// [`Self::or_read`] of words and where they stand.
    pub(super) fn or_read_words<E>(
        &self,
        engine: impl FnOnce() -> Option<String>,
        given: Given<'_>,
        read: impl FnOnce() -> Result<Reading, E>,
    ) -> Result<Reading, E> {
        self.or_read(engine, given, || read().map(exact)).map(told)
    }

    /// Keeps what was read for the next time. Best effort: a picture whose
    /// readings cannot be kept is read again.
    pub(super) fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let mut readings = self.readings.lock().unwrap_or_else(PoisonError::into_inner);
        if !readings.added {
            // Used now: it is not among the first to go.
            let _ = fs::File::options()
                .write(true)
                .open(file)
                .and_then(|file| file.set_modified(std::time::SystemTime::now()));
            return;
        }
        let Readings { all, used, added } = &mut *readings;
        if all.len() > READINGS {
            all.retain(|key, _| used.contains(key));
        }
        let written = data::replace_cache_streamed(file, |out| {
            let mut out = flate2::write::DeflateEncoder::new(out, flate2::Compression::fast());
            serde_json::to_writer(&mut out, all)?;
            out.finish()?;
            Ok(())
        });
        if written.is_ok() {
            *added = false;
            if let Some(folder) = file.parent() {
                data::keep_newest(folder, PICTURES);
            }
        }
    }
}

/// Whether `folder` keeps readings of the picture `bytes`.
pub(super) fn holds(folder: &Path, bytes: &[u8]) -> bool {
    file_of(folder, bytes).is_some_and(|file| file.is_file())
}

/// The file in `folder` of the readings of the picture `bytes`.
fn file_of(folder: &Path, bytes: &[u8]) -> Option<PathBuf> {
    let mut key = Sha256::new();
    key.update(data::program().ok()?);
    key.update([0]);
    key.update(bytes);
    Some(folder.join(format!("{:x}", key.finalize())))
}

fn stored(file: &Path) -> Option<BTreeMap<String, Value>> {
    let mut text = vec![];
    flate2::read::DeflateDecoder::new(fs::File::open(file).ok()?)
        .read_to_end(&mut text)
        .ok()?;
    serde_json::from_slice(&text).ok()
}

fn exact((lines, angle): Reading) -> Exact {
    let line = |line: Vec<(String, [f64; 4])>| {
        line.into_iter()
            .map(|(text, rect)| (text, rect.map(f64::to_bits)))
            .collect()
    };
    (lines.into_iter().map(line).collect(), angle.to_bits())
}

fn told((lines, angle): Exact) -> Reading {
    let line = |line: Vec<(String, [u64; 4])>| {
        line.into_iter()
            .map(|(text, rect)| (text, rect.map(f64::from_bits)))
            .collect()
    };
    (lines.into_iter().map(line).collect(), f64::from_bits(angle))
}

/// The size and time of each of the `files`, which change when a file is
/// replaced: none where one is missing.
pub(super) fn stamp(files: &[PathBuf]) -> Option<String> {
    files
        .iter()
        .map(|file| {
            let metadata = fs::metadata(file).ok()?;
            let modified = metadata.modified().ok()?;
            let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some(format!(
                "{}:{}:{}",
                file.display(),
                metadata.len(),
                since.as_nanos()
            ))
        })
        .collect::<Option<Vec<_>>>()
        .map(|stamps| stamps.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXELS: [u8; 16] = [7; 16];

    fn engine(name: &str) -> impl FnOnce() -> Option<String> {
        let name = name.to_owned();
        move || Some(name)
    }

    /// A reading whose numbers no short decimal gives.
    fn reading() -> Reading {
        let rect = [0.1 + 0.2, 1.0 / 3.0, f64::from(12.7f32), 5e-324];
        (vec![vec![("受注".to_owned(), rect)]], -0.1 / 3.0)
    }

    /// What the picture `bytes` is read as from `folder` by the engine
    /// `name`, and whether it was read anew.
    fn read(folder: &Path, bytes: &[u8], name: &str, pixels: &[u8]) -> (Reading, bool) {
        let kept = Kept::of(Some(folder), bytes);
        let mut anew = false;
        let given = (2, 2, pixels);
        let made = kept.or_read_words(engine(name), given, || {
            anew = true;
            anyhow::Ok(reading())
        });
        kept.save();
        (made.unwrap(), anew)
    }

    #[test]
    fn a_reading_is_kept_to_the_bit_for_the_same_picture_engine_and_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("ocr");
        assert_eq!(read(&folder, b"a", "windows", &PIXELS), (reading(), true));
        assert_eq!(read(&folder, b"a", "windows", &PIXELS), (reading(), false));
        // Another engine, other pixels or another picture is read.
        assert!(read(&folder, b"a", "models", &PIXELS).1);
        assert!(read(&folder, b"a", "windows", &[8; 16]).1);
        assert!(read(&folder, b"b", "windows", &PIXELS).1);
        // Those read beside it are kept with it.
        assert!(!read(&folder, b"a", "windows", &PIXELS).1);
        assert!(!read(&folder, b"a", "models", &PIXELS).1);
        // Which pictures it holds is known without reading them.
        assert!(holds(&folder, b"a") && holds(&folder, b"b") && !holds(&folder, b"c"));
    }

    #[test]
    fn a_file_that_does_not_read_back_is_read_anew_and_written_again() {
        let dir = tempfile::tempdir().unwrap();
        read(dir.path(), b"a", "windows", &PIXELS);
        let file = fs::read_dir(dir.path()).unwrap().next().unwrap().unwrap();
        fs::write(file.path(), b"not deflated").unwrap();
        assert!(read(dir.path(), b"a", "windows", &PIXELS).1);
        assert!(!read(dir.path(), b"a", "windows", &PIXELS).1);
    }

    #[test]
    fn a_failure_an_engine_not_named_and_a_reading_without_a_folder_are_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let given = (2, 2, &PIXELS[..]);
        let kept = Kept::of(Some(dir.path()), b"a");
        let failed = kept.or_read_words(engine("windows"), given, || anyhow::bail!("timed out"));
        assert!(failed.is_err());
        kept.or_read_words(|| None, given, || anyhow::Ok(reading()))
            .unwrap();
        kept.save();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let none = Kept::default();
        for _ in 0..2 {
            let mut anew = false;
            none.or_read_words(engine("windows"), given, || {
                anew = true;
                anyhow::Ok(reading())
            })
            .unwrap();
            assert!(anew);
        }
        none.save();
    }

    #[test]
    fn a_stamp_tells_a_replaced_file_and_none_where_one_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("model");
        fs::write(&file, b"one").unwrap();
        let before = stamp(std::slice::from_ref(&file)).unwrap();
        fs::write(&file, b"another").unwrap();
        assert_ne!(stamp(std::slice::from_ref(&file)).unwrap(), before);
        assert_eq!(stamp(&[file, dir.path().join("missing")]), None);
    }
}
