use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;

/// What a refresh finds of a document's files.
pub(super) struct Stamp {
    /// The hash of every file a refresh reads for the document: another
    /// means that the document changed.
    pub files: String,
    pub references: References,
    /// The hash of the same files without what places the document: its ID
    /// and the path of its original in `document.yml`, `formation.json`,
    /// which hashes the structure with them, and the original, which tells
    /// only whether the document is current. Documents of the same name
    /// whose files hash alike in this way have the same passages.
    pub content: String,
}
pub(in crate::documents) const READ_BUFFER_SIZE: usize = 64 * 1024;
/// The threads that read documents for their stamps at most.
const MOST_READERS: usize = 4;

fn hash_file(path: &Path, buffer: &mut [u8]) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut digest = Sha256::new();
    loop {
        let n = match file.read(buffer) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_hash_matches_whole_file_across_buffer_boundaries() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source.bin");
        let mut buffer = vec![0; READ_BUFFER_SIZE];
        for length in [
            0,
            1,
            READ_BUFFER_SIZE - 1,
            READ_BUFFER_SIZE,
            READ_BUFFER_SIZE * 3 + 7,
        ] {
            let raw: Vec<_> = (0..length).map(|i| (i % 251) as u8).collect();
            fs::write(&path, &raw).unwrap();
            assert_eq!(hash_file(&path, &mut buffer).unwrap(), hash(&raw));
        }
    }
}

/// Only parsed references are cached. Every referenced file is still read and
/// hashed on every explicit index refresh, including changes that preserve size and mtime.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct References {
    descriptor: String,
    pub source: String,
    images: Vec<String>,
    /// The hash of `document.yml` without the document's ID and the path of
    /// its original.
    placeless: String,
}

impl Store {
    /// Hash independent documents concurrently, with bounded read buffers and
    /// no SQLite access from workers. Results stay in the original ID order.
    pub(super) fn search_stamps(
        &self,
        ids: &[String],
        base: &Path,
        config_hash: &str,
        cached: &BTreeMap<String, (String, String)>,
    ) -> Result<Vec<Result<Stamp>>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MOST_READERS)
            .min(ids.len());
        std::thread::scope(|scope| {
            let handles: Vec<_> = ids
                .chunks(ids.len().div_ceil(workers))
                .map(|chunk| {
                    scope.spawn(move || {
                        let mut buffer = vec![0; READ_BUFFER_SIZE];
                        chunk
                            .iter()
                            .map(|id| {
                                document_id(id)?;
                                let dir = under(base, id)?;
                                let refs = cached
                                    .get(id)
                                    .map(|(_, refs)| serde_json::from_str(refs))
                                    .transpose()?;
                                self.search_stamp(&dir, config_hash, refs, &mut buffer)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut results = Vec::with_capacity(ids.len());
            for handle in handles {
                results.extend(
                    handle
                        .join()
                        .map_err(|_| anyhow::anyhow!("search integrity worker panicked"))?,
                );
            }
            Ok(results)
        })
    }

    pub(super) fn search_stamp(
        &self,
        dir: &Path,
        config_hash: &str,
        previous: Option<References>,
        buffer: &mut [u8],
    ) -> Result<Stamp> {
        let mut hashes = BTreeMap::new();
        for (name, path) in self.logical(dir)? {
            hashes.insert(name, hash_file(&path, buffer)?);
        }
        // The extraction the document names, which is no file of its folder.
        hashes.insert(
            "extraction.json".into(),
            hash_file(&crate::extraction::file_of(dir)?, buffer)?,
        );
        let descriptor = hash(&encoded(&json!([
            hashes.get("document.yml"),
            hashes.get("mappings.yml")
        ])));
        let references = if let Some(previous) = previous.filter(|r| r.descriptor == descriptor) {
            previous
        } else {
            let mut meta = read(&dir.join("document.yml"), Some("document"))?;
            let mappings = read(&dir.join("mappings.yml"), None)?;
            let source = string(&meta["source"]["path"])?.to_owned();
            if let Some(meta) = meta.as_object_mut() {
                meta.remove("document_id");
            }
            if let Some(source) = meta.get_mut("source").and_then(Value::as_object_mut) {
                source.remove("path");
            }
            References {
                descriptor,
                placeless: hash(&encoded(&meta)),
                source,
                images: mappings["interpretation"]["regions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|region| Ok(string(&region["image"])?.to_owned()))
                    .collect::<Result<_>>()?,
            }
        };
        hashes.insert(
            "@original".into(),
            self.original(&references.source)?
                .map(|p| hash_file(&p, buffer))
                .transpose()?
                .unwrap_or_default(),
        );
        hashes.insert("@config".into(), config_hash.to_owned());
        // An image gone stamps as an original gone does: the document stays
        // searchable, with an interpretation that is not ready.
        for image in &references.images {
            let path = under(&self.root, image)?;
            let held = path.is_file().then(|| hash_file(&path, buffer));
            hashes.insert(
                format!("@region/{image}"),
                held.transpose()?.unwrap_or_default(),
            );
        }
        let files = hash(&encoded(&json!(hashes)));
        for placed in ["document.yml", "formation.json", "@original"] {
            hashes.remove(placed);
        }
        hashes.insert("@document".into(), references.placeless.clone());
        Ok(Stamp {
            files,
            content: hash(&encoded(&json!(hashes))),
            references,
        })
    }
}

/// The name, size and modification time of each file a refresh reads, as a
/// search compares them with the index before reading it. Reading only the
/// folders' entries keeps the comparison cheap: the bytes are hashed by a
/// refresh alone, which a difference here starts.
pub(super) type Listing = Vec<(String, u64, u128)>;

/// The entries of the folder `dir` with their metadata, which on Windows the
/// folder's listing carries: no file is opened. A link is listed as an entry,
/// not followed: the refresh refuses the document holding it.
fn entries(dir: &Path) -> Result<Vec<(PathBuf, fs::Metadata)>> {
    let mut entries = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        entries.push((entry.path(), entry.metadata()?));
    }
    Ok(entries)
}

fn listed(name: String, meta: &fs::Metadata) -> (String, u64, u128) {
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_nanos());
    (name, meta.len(), modified)
}

impl Store {
    /// The [`Listing`] of the adopted documents' records, of their originals
    /// and of the project configuration, without the region images.
    pub(super) fn search_listing(&self) -> Result<Listing> {
        let mut listing = Listing::new();
        let config = under(&self.arp, "config.yml")?;
        listing.push(listed("@config".into(), &fs::metadata(&config)?));
        let base = under(&self.arp, "documents")?;
        let mut ids = vec![];
        // The folders are read a depth at a time, those of one depth on
        // several threads: a project has a folder or two for each document.
        let mut level = if base.is_dir() {
            vec![base.clone()]
        } else {
            vec![]
        };
        while !level.is_empty() {
            let mut next = vec![];
            for read in crate::data::in_order(&level, |dir| entries(dir)) {
                for (path, meta) in read? {
                    if meta.is_dir() && !is_link(&meta) {
                        next.push(path);
                        continue;
                    }
                    let name = path
                        .strip_prefix(&base)?
                        .to_string_lossy()
                        .replace('\\', "/");
                    if let Some(id) = name.strip_suffix("/document.yml") {
                        ids.push(id.to_owned());
                    }
                    listing.push(listed(name, &meta));
                }
            }
            level = next;
        }
        // The extractions the documents name, which they share: one listing.
        let extractions = under(&self.arp, crate::extraction::STORE)?;
        if extractions.is_dir() {
            for (path, meta) in entries(&extractions)? {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                listing.push(listed(format!("@extraction/{name}"), &meta));
            }
        }
        // The originals, by the folder each is in: one listing a folder. Their
        // paths are joined, not checked a component at a time as `under`
        // does: a refresh checks each path it reads.
        let sources = self.sources()?;
        let mut folders: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
        for id in &ids {
            let path = sources.join(id);
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            folders
                .entry(path.parent().unwrap_or(&self.root).to_owned())
                .or_default()
                .insert(name);
        }
        let folders: Vec<_> = folders.into_iter().collect();
        let read = crate::data::in_order(&folders, |(folder, _)| {
            // A folder gone leaves its originals out, as missing.
            if folder.is_dir() {
                entries(folder)
            } else {
                Ok(vec![])
            }
        });
        for ((_, names), read) in folders.iter().zip(read) {
            for (path, meta) in read? {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if meta.is_file() && names.contains(name.as_ref()) {
                    let name = path
                        .strip_prefix(&self.root)?
                        .to_string_lossy()
                        .replace('\\', "/");
                    listing.push(listed(format!("@original/{name}"), &meta));
                }
            }
        }
        listing.sort();
        Ok(listing)
    }

    /// The hash a search compares with the one the index keeps: of
    /// `listing` and of the region images `images`, project paths.
    pub(super) fn search_files(
        &self,
        mut listing: Listing,
        images: &BTreeSet<String>,
    ) -> Result<String> {
        for image in images {
            if let Ok(meta) = fs::metadata(under(&self.root, image)?) {
                listing.push(listed(format!("@region/{image}"), &meta));
            }
        }
        Ok(hash(&encoded(&json!(listing))))
    }
}
