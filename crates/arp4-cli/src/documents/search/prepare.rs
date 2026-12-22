//! What a refresh makes of a document before it writes the index: read on
//! several threads, written on one in the order of the documents.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Condvar, Mutex};

use rusqlite::Connection;

use super::analyzer::{identifiers, normalize};
use super::*;

/// The passages stored together in a block. A table row repeats its keys,
/// sheet and headers for every cell, and the rows of a table one another's:
/// 32 packed together took under a quarter of what each packed alone did
/// (14.0 against 63.4 MB for 60,000 rows of real workbooks), 64 little less.
pub(super) const BLOCK: usize = 32;

/// A document as the index takes it: its passages, read and analyzed, and
/// the blocks they are stored in, packed. What the index numbers through
/// every document (headings, texts, formats, blocks) is left to the one
/// thread that writes it.
pub(super) struct Prepared {
    pub passages: Vec<Passage>,
    /// The blocks of the document, packed, in order.
    pub blocks: Vec<Vec<u8>>,
    /// The formats the passages are in, each once as the `formats` table
    /// holds it: a passage stored in a block names a format by its place
    /// here.
    pub formats: Vec<String>,
    /// The state of the document a hit reports.
    pub state: Value,
}

/// What a thread makes of a changed document for the index.
pub(super) enum Made {
    /// Its passages, read.
    Read(Prepared),
    /// The state of a document whose passages are to be those of one of the
    /// same content and name indexed before it.
    Placed(Value),
    /// The same, with the number of the document that gives the passages.
    Copied { source: i64, state: Value },
}

pub(super) struct Passage {
    /// The heading, without the folders of the document; normalized.
    pub title: String,
    pub body: String,
    /// The headers of its table, normalized.
    pub context: String,
    pub identifiers: String,
    /// Of the title, body, headers and identifiers: passages that share a
    /// text share it.
    pub digest: [u8; 16],
    pub repetition_group: i64,
    /// What the model reads of the passage and its digest, where the model
    /// is at hand.
    pub read: Option<(String, [u8; 16])>,
    /// The block of the document it is stored in and its place there.
    pub block: usize,
    pub slot: usize,
    /// The formats its text is in, by their place in [`Prepared::formats`].
    pub formats: BTreeSet<usize>,
    /// The values of format properties its text shows, as the index stores
    /// them.
    pub values: Option<String>,
}

impl Store {
    /// Reads the document of `id` in `dir` and makes its passages, checking
    /// that what was read is what `stamp` says.
    pub(super) fn prepare(
        &self,
        id: &str,
        dir: &Path,
        config_hash: &str,
        stamp: &str,
        embedded: bool,
    ) -> Result<Prepared> {
        let (inspected, _) = self.inspect_records(dir, false, false)?;
        self.formation(dir)?;
        let mut prepared = Prepared {
            passages: vec![],
            blocks: vec![],
            formats: vec![],
            state: search_state(&inspected)?,
        };
        let mut known_formats: HashMap<String, usize> = HashMap::default();
        let mut repetition_groups = Groups::default();
        let mut packing = Packing::new();
        corpus::build(self, &inspected, |mut passage| {
            let (formats, values) =
                local_formats(&mut known_formats, &mut prepared.formats, &mut passage);
            let title = normalize(unfoldered(string(&passage["title"])?, id));
            let body = normalize(string(&passage["text"])?);
            let context = normalize(&corpus::headings(&passage));
            let repetition_group = repetition_groups.number(&body, &context)?;
            let identifiers = identifiers(string(&passage["text"])?);
            let key = digest(&[&title, &body, &context, &identifiers]);
            let read = embedded.then(|| {
                let read = embedding::passage_text(&passage);
                let key = digest(&[&read]);
                (read, key)
            });
            let (block, slot) = packing.add(&mut prepared.blocks, &mut passage, id)?;
            prepared.passages.push(Passage {
                title,
                body,
                context,
                identifiers,
                digest: key,
                repetition_group,
                read,
                block,
                slot,
                formats,
                values: values.stored(),
            });
            Ok(())
        })?;
        packing.store(&mut prepared.blocks)?;
        self.unchanged(dir, config_hash, stamp)?;
        Ok(prepared)
    }

    /// The state of the document in `dir`, checked as [`Store::prepare`]
    /// checks it, for a document whose passages are copied from another of
    /// the same content and name. Of real workbooks, the check took a third
    /// of the time reading them and making their passages did.
    pub(super) fn placed(&self, dir: &Path, config_hash: &str, stamp: &str) -> Result<Value> {
        let (inspected, _) = self.inspect_records(dir, false, false)?;
        self.formation(dir)?;
        let state = search_state(&inspected)?;
        self.unchanged(dir, config_hash, stamp)?;
        Ok(state)
    }

    /// Fails unless what the document in `dir` holds is what `stamp` says.
    fn unchanged(&self, dir: &Path, config_hash: &str, stamp: &str) -> Result<()> {
        let mut buffer = vec![0; stamp::READ_BUFFER_SIZE];
        ensure!(
            self.search_stamp(dir, config_hash, None, &mut buffer)?
                .files
                == stamp,
            "document changed while indexing; retry search-refresh"
        );
        Ok(())
    }
}

/// Leaves out of `passage` what places its document, `document`: the ID and
/// the path of its original, which the index keeps with the document, and
/// the ID its title starts with. Documents of the same content then store
/// the same passages. [`placed`] undoes it.
fn placeless(passage: &mut Value, document: &str) -> Result<()> {
    let passage = passage
        .as_object_mut()
        .context("a passage is a JSON object")?;
    passage.remove("document_id");
    passage.remove("source_path");
    let title = passage
        .get_mut("title")
        .and_then(|title| match title {
            Value::String(title) => Some(title),
            _ => None,
        })
        .context("a passage has a title")?;
    ensure!(
        title.starts_with(document),
        "the title of a passage of {document} does not start with its ID"
    );
    title.drain(..document.len());
    Ok(())
}

/// Gives `passage`, as [`placeless`] left it, what places it in the document
/// `document` with its original at `source`.
fn placed(passage: &mut Value, document: &str, source: &str) {
    passage["title"] = json!(format!(
        "{document}{}",
        passage["title"].as_str().unwrap_or_default()
    ));
    passage["document_id"] = json!(document);
    passage["source_path"] = json!(source);
}

/// Moves the format of each part of each source of `passage` into
/// `formats`, the formats of its document, leaving its place there in its
/// stead, and gives the formats the passage's text is in and the values of
/// format properties it shows. A source continuing a value from an earlier
/// fragment is counted with that fragment.
fn local_formats(
    known: &mut HashMap<String, usize>,
    formats: &mut Vec<String>,
    passage: &mut Value,
) -> (BTreeSet<usize>, format::Values) {
    let mut places = BTreeSet::new();
    let mut values = format::Values::default();
    for source in passage["sources"].as_array_mut().into_iter().flatten() {
        let Some(Value::Array(parts)) = source.as_object_mut().and_then(|s| s.remove("formats"))
        else {
            continue;
        };
        values.add(parts.iter().map(|part| &part[2]), source["start"] == 0);
        let mut stored = Vec::with_capacity(parts.len());
        for part in parts {
            let key = part[2].to_string();
            let place = *known.entry(key).or_insert_with_key(|key| {
                formats.push(key.clone());
                formats.len() - 1
            });
            places.insert(place);
            stored.push(json!([part[0], part[1], place]));
        }
        source["formats"] = json!(stored);
    }
    (places, values)
}

/// The passages of a document as stored, a block of them at a time: each as
/// JSON on a line of its own (JSON written so holds no line break),
/// deflate-compressed together. One `encoder` packs every block, reset after
/// each: making its state anew took longer than packing.
struct Packing {
    encoder: flate2::write::DeflateEncoder<Vec<u8>>,
    /// The passages the block being filled holds.
    held: usize,
}

impl Packing {
    fn new() -> Self {
        Self {
            encoder: flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default()),
            held: 0,
        }
    }

    /// Adds a passage of the document `document` to the block being filled,
    /// the next of `blocks`, giving the block and the place in it that it
    /// took. The passage is left as [`placeless`] and [`compact`] make it.
    /// The JSON is written whole: written straight into the encoder, it went
    /// through the compressor a few bytes at a time.
    fn add(
        &mut self,
        blocks: &mut Vec<Vec<u8>>,
        passage: &mut Value,
        document: &str,
    ) -> Result<(usize, usize)> {
        placeless(passage, document)?;
        compact(passage);
        let mut json = serde_json::to_vec(passage)?;
        json.push(b'\n');
        self.encoder.write_all(&json)?;
        let place = (blocks.len(), self.held);
        self.held += 1;
        if self.held == BLOCK {
            self.store(blocks)?;
        }
        Ok(place)
    }

    /// Ends the block being filled, if it holds a passage; the next passage
    /// starts another.
    fn store(&mut self, blocks: &mut Vec<Vec<u8>>) -> Result<()> {
        if self.held > 0 {
            blocks.push(self.encoder.reset(Vec::new())?);
            self.held = 0;
        }
        Ok(())
    }
}

/// Writes the sources of `passage` shorter: a cell's pointer
/// (`/sheets/0/cells/72223/value`) as its sheet and how far its cell is from
/// the cell of the source before it (`[0, 1]`), and a cell's address
/// (`B3845`) as its column and how far its row is from the row before
/// (`["B", 0]`). The numbers rise from one cell to the next, and deflate
/// found little to repeat in them: they took a third of what the blocks
/// held. A pointer or an address written otherwise is left as it is.
/// [`expand`] undoes it.
fn compact(passage: &mut Value) {
    let (mut cell, mut row) = (0, 0);
    for source in passage["sources"].as_array_mut().into_iter().flatten() {
        if let Some((sheet, at)) = source["pointer"].as_str().and_then(cell_pointer) {
            source["pointer"] = json!([sheet, at - cell]);
            cell = at;
        }
        if let Some((column, at)) = source["address"].as_str().and_then(cell_address) {
            source["address"] = json!([column, at - row]);
            row = at;
        }
    }
}

/// The passage [`compact`] made `passage` from, with each format named by
/// its ID in the index: `formats` holds the ID of each format of the
/// document by its place.
fn expand(passage: &mut Value, formats: &[i64]) -> Result<()> {
    let (mut cell, mut row) = (0, 0);
    for source in passage["sources"].as_array_mut().into_iter().flatten() {
        if let Value::Array(pointer) = &source["pointer"] {
            let (Some(sheet), Some(step)) = (pointer[0].as_u64(), pointer[1].as_i64()) else {
                bail!("invalid search index; run documents search-refresh --rebuild");
            };
            cell += step;
            source["pointer"] = json!(format!("/sheets/{sheet}/cells/{cell}/value"));
        }
        if let Value::Array(address) = &source["address"] {
            let (Some(column), Some(step)) = (address[0].as_str(), address[1].as_i64()) else {
                bail!("invalid search index; run documents search-refresh --rebuild");
            };
            row += step;
            source["address"] = json!(format!("{column}{row}"));
        }
        for part in source["formats"].as_array_mut().into_iter().flatten() {
            let id = part[2]
                .as_u64()
                .and_then(|place| formats.get(place as usize))
                .context("invalid search index; run documents search-refresh --rebuild")?;
            part[2] = json!(id);
        }
    }
    Ok(())
}

/// The sheet and cell of a pointer to a cell's value, where writing them
/// back gives the pointer.
fn cell_pointer(pointer: &str) -> Option<(u64, i64)> {
    let (sheet, rest) = pointer.strip_prefix("/sheets/")?.split_once("/cells/")?;
    let cell = rest.strip_suffix("/value")?;
    Some((canonical(sheet)?, i64::try_from(canonical(cell)?).ok()?))
}

/// The column and row of a cell's address, where writing them back gives
/// the address.
fn cell_address(address: &str) -> Option<(&str, i64)> {
    let digits = address.find(|c: char| c.is_ascii_digit())?;
    let (column, row) = address.split_at(digits);
    if column.is_empty() || !column.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some((column, i64::try_from(canonical(row)?).ok()?))
}

/// A number written in decimal digits as Rust writes it: no sign, no
/// leading zero.
fn canonical(digits: &str) -> Option<u64> {
    let number: u64 = digits.parse().ok()?;
    (number.to_string() == digits).then_some(number)
}

/// The stored blocks a search has read, expanded, to take the passages it
/// returns from: the passages, a line each, and the IDs of the formats of
/// the document by their place; and of the documents of the passages taken,
/// the ID, the path of the original and the state, by number.
pub(super) struct Blocks<'a> {
    db: &'a Connection,
    read: HashMap<i64, (Vec<u8>, Vec<i64>)>,
    documents: HashMap<i64, (String, String, Value)>,
}

impl<'a> Blocks<'a> {
    /// The expanded blocks kept: the hits of a page lie in few.
    const KEPT: usize = 16;

    pub fn new(db: &'a Connection) -> Self {
        Self {
            db,
            read: HashMap::default(),
            documents: HashMap::default(),
        }
    }

    /// The passage of the document numbered `document` at `slot` of
    /// `block`, as a search returns it, with the state of its document.
    pub fn passage(&mut self, block: i64, slot: usize, document: i64) -> Result<Value> {
        let mut passage = self.stored(block, slot)?;
        if !self.documents.contains_key(&document) {
            let (id, source, state): (String, String, String) = self.db.query_row(
                "SELECT id,source,state FROM documents WHERE number=?1",
                [document],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            self.documents
                .insert(document, (id, source, serde_json::from_str(&state)?));
        }
        let (id, source, state) = &self.documents[&document];
        placed(&mut passage, id, source);
        passage["state"] = state.clone();
        Ok(passage)
    }

    /// The passage at `slot` of `block` as stored, its sources expanded.
    fn stored(&mut self, block: i64, slot: usize) -> Result<Value> {
        if !self.read.contains_key(&block) {
            if self.read.len() >= Self::KEPT {
                self.read.clear();
            }
            let (stored, formats): (Vec<u8>, String) = self.db.query_row(
                "SELECT passages,formats FROM blocks WHERE id=?1",
                [block],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let mut json = vec![];
            flate2::read::DeflateDecoder::new(&stored[..]).read_to_end(&mut json)?;
            self.read
                .insert(block, (json, serde_json::from_str(&formats)?));
        }
        let (json, formats) = &self.read[&block];
        let line = json
            .split(|byte| *byte == b'\n')
            .nth(slot)
            .filter(|line| !line.is_empty())
            .context("invalid search index; run documents search-refresh --rebuild")?;
        let mut passage = serde_json::from_slice(line)?;
        expand(&mut passage, formats)?;
        Ok(passage)
    }
}

/// Gives `take` the result of `work` on each of `items`, in their order,
/// with `work` done on up to `workers` threads. A thread starts an item only
/// while fewer than `ahead` items lie between it and the one `take` waits
/// for, so that what is made and not yet taken stays bounded. The first
/// error `take` returns ends the work and is returned; a panic in `work`
/// panics here.
pub(super) fn in_order_taken<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    ahead: usize,
    work: impl Fn(&T) -> R + Sync,
    mut take: impl FnMut(usize, R) -> Result<()>,
) -> Result<()> {
    let workers = workers.min(items.len());
    if workers <= 1 {
        for (index, item) in items.iter().enumerate() {
            take(index, work(item))?;
        }
        return Ok(());
    }
    // The next item to start, the one `take` waits for, and whether to stop.
    struct Progress {
        next: usize,
        taken: usize,
        stopped: bool,
    }
    let progress = Mutex::new(Progress {
        next: 0,
        taken: 0,
        stopped: false,
    });
    let moved = Condvar::new();
    let (send, receive) = mpsc::channel::<(usize, R)>();
    let ahead = ahead.max(workers);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let send = send.clone();
            let (progress, moved, work) = (&progress, &moved, &work);
            scope.spawn(move || {
                // A thread that panics stops the others: they would wait for
                // `take` to pass the item it never made.
                struct Panicking<'a>(&'a Mutex<Progress>, &'a Condvar);
                impl Drop for Panicking<'_> {
                    fn drop(&mut self) {
                        if std::thread::panicking() {
                            self.0.lock().unwrap_or_else(|e| e.into_inner()).stopped = true;
                            self.1.notify_all();
                        }
                    }
                }
                let _panicking = Panicking(progress, moved);
                loop {
                    let index = {
                        let mut state = progress.lock().unwrap();
                        while !state.stopped
                            && state.next < items.len()
                            && state.next >= state.taken + ahead
                        {
                            state = moved.wait(state).unwrap();
                        }
                        if state.stopped || state.next >= items.len() {
                            return;
                        }
                        state.next += 1;
                        state.next - 1
                    };
                    if send.send((index, work(&items[index]))).is_err() {
                        return;
                    }
                }
            });
        }
        // Only the threads hold a sender now: when every one has ended,
        // receiving fails instead of waiting.
        drop(send);
        let stop = |progress: &Mutex<Progress>| {
            progress.lock().unwrap().stopped = true;
            moved.notify_all();
        };
        let mut made: BTreeMap<usize, R> = BTreeMap::new();
        for index in 0..items.len() {
            let result = loop {
                if let Some(result) = made.remove(&index) {
                    break result;
                }
                match receive.recv() {
                    Ok((at, result)) => {
                        made.insert(at, result);
                    }
                    // A thread panicked: the scope panics with it.
                    Err(_) => return Ok(()),
                }
            };
            if let Err(error) = take(index, result) {
                stop(&progress);
                return Err(error);
            }
            progress.lock().unwrap().taken = index + 1;
            moved.notify_all();
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Passages come back as they went in, whichever block took them: a
    /// full one, the one after it, and the last; with the pointers and
    /// addresses of their cells, the IDs of their formats and what places
    /// their document. Read for a document of the same content, they come
    /// back as its own.
    #[test]
    fn passages_packed_in_blocks_are_read_back() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(SQL)?;
        let document = "営業/在庫.xlsx";
        for (number, id, state) in [(1, document, 1), (2, "経理/在庫.xlsx", 2)] {
            db.execute(
                "INSERT INTO documents(number,id,fingerprint,state,refs,source,content) VALUES (?1,?2,'',?3,'',?4,'')",
                rusqlite::params![number, id, json!({"n": state}).to_string(), format!("docs/{id}")],
            )?;
        }
        let source = |sheet: u64, cell: i64, address: &str, format: i64| {
            json!({"pointer":format!("/sheets/{sheet}/cells/{cell}/value"),"address":address,
                "formats":[[0,2,format]],"text":"在庫"})
        };
        let mut passages: Vec<Value> = (0..BLOCK as i64 + 3)
            .map(|i| {
                json!({"document_id":document,"source_path":"docs/営業/在庫.xlsx",
                "title":format!("{document} / 表{i}"),"text":"在庫引当の\nタイムアウト".repeat(i as usize % 3 + 1),
                "sources":[source(0, 72223 + i, &format!("B{}", 3845 + i), 13 + i % 2),
                    source(1, 9 - i, &format!("AA{}", 2 + i), 13)]})
            })
            .collect();
        // Written otherwise, a pointer or an address is kept as it is.
        passages.push(
            json!({"document_id":document,"source_path":"docs/営業/在庫.xlsx",
            "title":document,"sources":[
            {"pointer":"/sheets/0/cells/007/value","address":"b7"},
            {"pointer":"/paragraphs/3/text","address":null},
            {"pointer":"/sheets/0/cells/7/value","address":"C0"}]}),
        );
        let mut blocks = vec![];
        let mut packing = Packing::new();
        let mut places = vec![];
        let mut ids = vec![];
        let mut known = HashMap::default();
        let mut formats = vec![];
        for passage in &passages {
            let mut stored = passage.clone();
            local_formats(&mut known, &mut formats, &mut stored);
            places.push(packing.add(&mut blocks, &mut stored, document)?);
        }
        // A title that does not start with the document's ID is no title the
        // passage could be given back.
        let mut stray = json!({"title":"総務/在庫.xlsx / 表0","sources":[]});
        assert!(
            Packing::new()
                .add(&mut vec![], &mut stray, document)
                .is_err()
        );
        packing.store(&mut blocks)?;
        // The formats as the index numbers them.
        for format in &formats {
            ids.push(100 + format.parse::<i64>()?);
        }
        assert_eq!(places[BLOCK - 1], (0, BLOCK - 1));
        assert_eq!(places[BLOCK], (1, 0));
        assert_eq!(blocks.len(), 2);
        for (id, packed) in blocks.into_iter().enumerate() {
            db.execute(
                "INSERT INTO blocks(id,passages,formats) VALUES (?1,?2,?3)",
                rusqlite::params![id as i64 + 7, packed, serde_json::to_string(&ids)?],
            )?;
        }
        let mut read = Blocks::new(&db);
        for (passage, (block, slot)) in passages.iter().zip(&places).rev() {
            let mut expected = passage.clone();
            for source in expected["sources"].as_array_mut().into_iter().flatten() {
                for part in source["formats"].as_array_mut().into_iter().flatten() {
                    part[2] = json!(100 + part[2].as_i64().unwrap());
                }
            }
            expected["state"] = json!({"n": 1});
            assert_eq!(read.passage(*block as i64 + 7, *slot, 1)?, expected);
            let title = expected["title"]
                .as_str()
                .unwrap()
                .replace("営業/", "経理/");
            expected["title"] = json!(title);
            expected["document_id"] = json!("経理/在庫.xlsx");
            expected["source_path"] = json!("docs/経理/在庫.xlsx");
            expected["state"] = json!({"n": 2});
            assert_eq!(read.passage(*block as i64 + 7, *slot, 2)?, expected);
        }
        assert!(read.passage(8, 4, 1).is_err());
        assert!(read.passage(9, 0, 1).is_err());
        assert!(read.passage(7, 0, 3).is_err());
        Ok(())
    }

    /// Results are taken in the order of the items, however the threads
    /// finish them, and an error taking one stops the rest.
    #[test]
    fn results_are_taken_in_order_and_an_error_stops_them() -> Result<()> {
        let items: Vec<u64> = (0..200).collect();
        let work = |item: &u64| {
            std::thread::sleep(std::time::Duration::from_micros((item * 7919) % 300));
            item * 2
        };
        let mut taken = vec![];
        in_order_taken(&items, 6, 8, work, |index, result| {
            taken.push((index, result));
            Ok(())
        })?;
        assert_eq!(
            taken,
            items
                .iter()
                .map(|i| (*i as usize, i * 2))
                .collect::<Vec<_>>()
        );
        let mut count = 0;
        let error = in_order_taken(&items, 6, 8, work, |index, _| {
            count += 1;
            ensure!(index < 50, "stop at {index}");
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "stop at 50");
        assert_eq!(count, 51);
        Ok(())
    }

    /// A thread that panics stops the others instead of leaving them
    /// waiting, and the panic comes out.
    #[test]
    fn a_panic_in_the_work_comes_out() {
        let items: Vec<u64> = (0..100).collect();
        let outcome = std::panic::catch_unwind(|| {
            in_order_taken(
                &items,
                4,
                4,
                |item| {
                    assert_ne!(*item, 3, "item 3");
                    *item
                },
                |_, _| Ok(()),
            )
        });
        assert!(outcome.is_err());
    }
}
