//! Local, derived full-text index. It never substitutes edited YAML for source
//! evidence. A refresh checks canonical bytes and reindexes changed documents.
//! A search reads the saved snapshot, refreshing it first when there is none,
//! this version did not make it, or the files it was made from were added,
//! removed or changed size or modification time since.
mod analyzer;
mod corpus;
mod format;
mod ranking;
mod stamp;
mod timing;
pub use format::FormatFilter;
pub(super) use stamp::READ_BUFFER_SIZE;
use std::io::{Read, Write};
use std::time::Instant;
pub use timing::SearchTimings;
use timing::Timer;

use super::*;
use analyzer::{Query, dictionary, grams, identifiers, normalize, words};
use ranking::Ranked;
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Default)]
pub struct SearchOptions<'a> {
    pub document: Option<&'a str>,
    pub synonyms: Option<&'a Path>,
    pub offset: usize,
    pub limit: Option<usize>,
    pub revision: Option<&'a str>,
    /// Only passages with text in this format; with it, an empty query
    /// searches by format alone.
    pub format: FormatFilter,
}

pub struct BatchSearchResult {
    pub timings: SearchTimings,
    pub results: Vec<SearchResult>,
    pub revision: String,
}

pub struct SearchResult {
    pub timings: SearchTimings,
    pub items: Vec<Value>,
    pub total: usize,
    pub revision: String,
    pub failed: Vec<Value>,
    pub indexed_documents: usize,
    pub refreshed_documents: usize,
    /// Whether this search refreshed the index first, reading every byte.
    pub index_refreshed: bool,
    pub indexed_at_unix: u64,
    pub query_terms: Vec<Vec<String>>,
}

/// The formats of the indexed text, as [`Store::search_formats`] lists them.
pub struct FormatInventory {
    pub items: Vec<Value>,
    pub failed: Vec<Value>,
    pub indexed_documents: usize,
    pub indexed_at_unix: u64,
    /// The documents the refresh before listing reindexed, when there was one.
    pub refreshed: Option<usize>,
}

pub struct SearchRefreshResult {
    pub indexed_documents: usize,
    pub refreshed_documents: usize,
    pub failed: Vec<Value>,
    pub indexed_at_unix: u64,
}

/// Numbers the distinct pairs of texts of a document's passages, in the
/// order they first come, to group the passages that share them. Held by
/// their digests: the pairs themselves, a copy of the text and headings of
/// every passage, took most of what the index held besides the document.
#[derive(Default)]
struct Groups(HashMap<[u8; 16], i64>);

impl Groups {
    fn number(&mut self, first: &str, second: &str) -> Result<i64> {
        use sha2::Digest;
        let mut digest = sha2::Sha256::new();
        digest.update((first.len() as u64).to_le_bytes());
        digest.update(first);
        digest.update(second);
        let key: [u8; 16] = digest.finalize()[..16].try_into()?;
        let next = i64::try_from(self.0.len() + 1)?;
        Ok(*self.0.entry(key).or_insert(next))
    }
}

const SQL: &str = include_str!("../../../../../contracts/document-search.sql");

fn signature() -> String {
    hash(
        format!(
            "{SQL}{}{}{}{}{}{}{}{}",
            include_str!("mod.rs"),
            include_str!("corpus.rs"),
            include_str!("analyzer.rs"),
            include_str!("format.rs"),
            include_str!("ranking.rs"),
            include_str!("stamp.rs"),
            include_str!("../../excel/number_format.rs"),
            env!("CARGO_PKG_VERSION")
        )
        .as_bytes(),
    )
}

/// A passage as stored: JSON, deflate-compressed. A table row repeats its
/// keys, sheet and headers for every cell, which compresses several times over.
/// The JSON is compressed whole: written straight into the encoder, it went
/// through the compressor a few bytes at a time. One `encoder` packs every
/// passage, reset after each: making its state anew took longer than packing.
fn pack(passage: &Value, encoder: &mut Packer) -> Result<Vec<u8>> {
    encoder.write_all(&serde_json::to_vec(passage)?)?;
    Ok(encoder.reset(Vec::new())?)
}

type Packer = flate2::write::DeflateEncoder<Vec<u8>>;

fn packer() -> Packer {
    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast())
}

fn unpack(stored: &[u8]) -> Result<Value> {
    let mut json = vec![];
    flate2::read::DeflateDecoder::new(stored).read_to_end(&mut json)?;
    Ok(serde_json::from_slice(&json)?)
}

/// Whether the document `id` is in `scope`, a document or folder ID; without
/// a scope every document is.
fn within(id: &str, scope: Option<&str>) -> bool {
    scope.is_none_or(|scope| {
        id == scope || id.strip_prefix(scope).is_some_and(|s| s.starts_with('/'))
    })
}

/// SQL that holds when passage `p` is in the scope bound to `param`, as
/// [`within`] decides it; an empty scope holds every passage.
fn in_scope(param: &str) -> String {
    format!(
        "({param}='' OR p.document={param} OR substr(p.document,1,length({param})+1)={param}||'/')"
    )
}

/// The metadata of a saved index this version made: its corpus revision,
/// failed documents, last refresh and number of documents.
fn snapshot(db: &Connection, signature: &str) -> Result<(String, Vec<Value>, u64, usize)> {
    let (saved, failed, indexed_at_unix, corpus_revision, indexed_documents): (
        String,
        String,
        u64,
        String,
        usize,
    ) = db
        .query_row(
            "SELECT signature,failed,refreshed_unix,corpus_revision,indexed_documents FROM metadata",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .context("invalid search index; run documents search-refresh --rebuild")?;
    ensure!(
        saved == signature,
        "another version of ARP refreshed the search index while searching; search again"
    );
    Ok((
        corpus_revision,
        serde_json::from_str(&failed)?,
        indexed_at_unix,
        indexed_documents,
    ))
}

/// Moves the format of each part of each source of `passage` into the
/// `formats` table, leaving its ID in its place, and gives the formats the
/// passage's text is in and the values of format properties it shows. A
/// source continuing a value from an earlier fragment is counted with that
/// fragment.
fn store_formats(
    db: &Connection,
    known: &mut HashMap<String, i64>,
    passage: &mut Value,
) -> Result<(BTreeSet<i64>, format::Values)> {
    let mut ids = BTreeSet::new();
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
            let id = match known.get(&key) {
                Some(id) => *id,
                None => {
                    db.execute("INSERT OR IGNORE INTO formats(format) VALUES (?1)", [&key])?;
                    let id =
                        db.query_row("SELECT id FROM formats WHERE format=?1", [&key], |r| {
                            r.get(0)
                        })?;
                    known.insert(key, id);
                    id
                }
            };
            ids.insert(id);
            stored.push(json!([part[0], part[1], id]));
        }
        source["formats"] = json!(stored);
    }
    Ok((ids, values))
}

/// Takes the format IDs out of a hit's sources and, when the search filters
/// by format, lists in `formatted` each source with text in a `wanted`
/// format (by ID): its pointer, a cell's address, and each part of its text
/// in one, with its characters and format.
fn mark_formats(item: &mut Value, wanted: Option<&BTreeMap<i64, Value>>) {
    let mut formatted: Vec<Value> = vec![];
    for source in item["sources"].as_array_mut().into_iter().flatten() {
        let Some(Value::Array(parts)) = source.as_object_mut().and_then(|s| s.remove("formats"))
        else {
            continue;
        };
        let Some(wanted) = wanted else {
            continue;
        };
        // A part lies in the source's value; the source holds the
        // characters from its start.
        let offset = source["start"].as_u64().unwrap_or(0) as usize;
        let chars: Vec<char> = source["text"].as_str().unwrap_or("").chars().collect();
        let spans: Vec<Value> = parts
            .iter()
            .filter_map(|part| {
                let format = wanted.get(&part[2].as_i64()?)?;
                let (start, end) = (part[0].as_u64()? as usize, part[1].as_u64()? as usize);
                let text: String = chars
                    .get(start.saturating_sub(offset)..end.saturating_sub(offset))?
                    .iter()
                    .collect();
                Some(json!({"start":start,"end":end,"text":text,"format":format}))
            })
            .collect();
        if spans.is_empty() {
            continue;
        }
        let mut place = json!({"pointer":source["pointer"],"spans":spans});
        if let Some(address) = source["address"].as_str().filter(|a| !a.is_empty()) {
            place["address"] = json!(address);
        }
        formatted.push(place);
    }
    if wanted.is_some() {
        item["formatted"] = json!(formatted);
    }
}

/// The SQL ranking the hits of a search with a query (`query`) or by format
/// alone, and the SQL counting them. Each ranked row starts with the columns
/// [`Ranked::read`] reads, then the number of hits; a `paged` ranking adds
/// the passage and its document's state and stops at the limit.
///
/// Parameters: with a query, the FTS expression (1), the scope (2), the
/// wanted format IDs as JSON or null (3), the query as an identifier (4) and
/// normalized (5) and its terms as JSON (6); by format alone, the format IDs
/// (1) and the scope (2). A paged ranking takes the limit last. The count
/// takes the first three with a query, the first two without.
fn ranking_sql(query: bool, paged: bool) -> (String, String) {
    let (page, limit) = if paged {
        (
            ",p.payload,d.state",
            if query { " LIMIT ?7" } else { " LIMIT ?3" },
        )
    } else {
        ("", "")
    };
    if query {
        let filter = format!(
            "FROM terms JOIN passages p ON p.id=terms.rowid WHERE terms MATCH ?1 AND {} AND (?3 IS NULL OR EXISTS (SELECT 1 FROM passage_formats f WHERE f.passage=p.id AND f.format IN (SELECT value FROM json_each(?3))))",
            in_scope("?2")
        );
        let joined = if paged {
            " JOIN passages p ON p.id=r.id JOIN documents d ON d.id=r.document"
        } else {
            ""
        };
        // Materialize BM25 while the FTS cursor is active, before window ranking.
        // Count the same candidates for a nonempty page instead of running MATCH twice.
        // Repeated text with the same header text is deferred, never discarded:
        // different sheets/positions remain addressable through normal paging.
        // Hits whose body holds no query term matched only their headings;
        // they follow the body hits, one per heading group before the rest.
        (
            format!(
                "WITH matches AS MATERIALIZED (
            SELECT p.id,p.document,p.repetition_group,p.heading_group,
                bm25(terms,3.0,1.0,1.5,0.15) AS cost,
                instr(p.identifiers,?4)>0 AS exact, instr(p.body,?5)>0 AS phrase,
                instr(p.title,?5)>0 AS heading,
                NOT EXISTS (SELECT 1 FROM json_each(?6) WHERE instr(p.body,value)>0) AS headed
                {filter}
            ), ranked AS (
                SELECT *,row_number() OVER (
                    PARTITION BY document,repetition_group
                    ORDER BY exact DESC,phrase DESC,heading DESC,cost,id
                ) AS repetition,
                row_number() OVER (
                    PARTITION BY headed,document,heading_group
                    ORDER BY exact DESC,phrase DESC,heading DESC,cost,id
                ) AS deferral,
                count(*) OVER (PARTITION BY headed,document,heading_group) AS group_hits
                FROM matches
            ) SELECT r.id,-r.cost,r.exact,r.phrase,r.heading,r.headed,r.group_hits,
                     (SELECT count(*) FROM matches){page}
            FROM ranked r{joined}
            ORDER BY r.headed,CASE WHEN r.headed THEN r.deferral ELSE 1 END,
                r.exact DESC,r.phrase DESC,r.heading DESC,r.repetition,r.cost,r.document,r.id{limit}"
            ),
            format!("SELECT count(*) {filter}"),
        )
    } else {
        // Without a query nothing ranks the hits: they keep the order of the
        // documents and of each document's passages.
        let filter = format!(
            "FROM passage_formats f JOIN passages p ON p.id=f.passage WHERE f.format IN (SELECT value FROM json_each(?1)) AND {}",
            in_scope("?2")
        );
        let joined = if paged {
            " JOIN passages p ON p.id=m.id JOIN documents d ON d.id=m.document"
        } else {
            ""
        };
        (
            format!(
                "WITH matches AS MATERIALIZED (SELECT DISTINCT p.id,p.document {filter})
            SELECT m.id,NULL,0,0,0,0,0,(SELECT count(*) FROM matches){page}
            FROM matches m{joined} ORDER BY m.document,m.id{limit}"
            ),
            format!("SELECT count(*) FROM (SELECT DISTINCT p.id {filter})"),
        )
    }
}

/// The region images the indexed documents read, project paths.
fn indexed_images(db: &Connection) -> Result<BTreeSet<String>> {
    let mut images = BTreeSet::new();
    let mut statement = db.prepare("SELECT refs FROM documents")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let refs: Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
        for image in refs["images"].as_array().into_iter().flatten() {
            images.insert(string(image)?.to_owned());
        }
    }
    Ok(images)
}

fn delete_document(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM passage_formats WHERE passage IN (SELECT id FROM passages WHERE document = ?1)",
        [id],
    )?;
    db.execute(
        "DELETE FROM passage_values WHERE passage IN (SELECT id FROM passages WHERE document = ?1)",
        [id],
    )?;
    db.execute(
        "DELETE FROM terms WHERE rowid IN (SELECT id FROM passages WHERE document = ?1)",
        [id],
    )?;
    db.execute("DELETE FROM passages WHERE document = ?1", [id])?;
    db.execute("DELETE FROM documents WHERE id = ?1", [id])?;
    Ok(())
}

impl Store {
    pub fn search(&self, text: &str, options: SearchOptions<'_>) -> Result<SearchResult> {
        let batch = self.search_many(&[text], options)?;
        let mut result = batch.results.into_iter().next().unwrap();
        result.timings = batch.timings;
        Ok(result)
    }

    /// Search every query against the same saved index transaction.
    pub fn search_many(
        &self,
        texts: &[&str],
        options: SearchOptions<'_>,
    ) -> Result<BatchSearchResult> {
        self.search_many_internal(texts, options, false, false)
    }

    /// The hash of every file the document in `dir` is made from: its own,
    /// its original and region images, and the configuration (`config_hash`).
    pub(super) fn document_stamp(
        &self,
        dir: &Path,
        config_hash: &str,
        buffer: &mut [u8],
    ) -> Result<String> {
        Ok(self.search_stamp(dir, config_hash, None, buffer)?.0)
    }

    /// Whether the saved index can be read as it is: this version made it,
    /// and the files it was made from have the names, sizes and modification
    /// times they had. A missing or unreadable index cannot.
    fn search_index_current(&self) -> Result<bool> {
        let path = under(&self.arp, "cache/search/index.sqlite")?;
        if !path.is_file() {
            return Ok(false);
        }
        let listing = self.search_listing()?;
        let Ok(db) = Connection::open_with_flags(
            crate::data::verbatim(&path)?,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) else {
            return Ok(false);
        };
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        distrust_schema(&db)?;
        let saved = db
            .query_row("SELECT signature,files FROM metadata", [], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .ok();
        let Some((saved, files)) = saved else {
            return Ok(false);
        };
        if saved != signature() {
            return Ok(false);
        }
        Ok(self.search_files(listing, &indexed_images(&db)?)? == files)
    }

    /// Refreshes the index unless it can be read as it is (see
    /// [`Self::search_index_current`]), giving what the refresh did.
    fn refresh_stale_search_index(&self) -> Result<Option<SearchRefreshResult>> {
        if self.search_index_current()? {
            return Ok(None);
        }
        Ok(Some(self.refresh_search_index(false)?))
    }

    /// Each font color, theme color, font name, size and emphasis of the text
    /// indexed in `scope` (every document for none), with the hits a search
    /// filtering by it alone returns and the cells in it. The index is
    /// refreshed first when it is stale, as for a search.
    pub fn search_formats(&self, scope: Option<&str>) -> Result<FormatInventory> {
        if let Some(scope) = scope {
            document_id(scope)?;
        }
        let refreshed = self.refresh_stale_search_index()?;
        // SQLite gives Windows the path as it is.
        let path = crate::data::verbatim(&under(&self.arp, "cache/search/index.sqlite")?)?;
        let mut db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .context("search index unavailable; run documents search-refresh --rebuild")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        distrust_schema(&db)?;
        let tx = db.transaction()?;
        let (_, failed, indexed_at_unix, indexed_documents) = snapshot(&tx, &signature())?;
        let rows = tx
            .prepare(&format!(
                "SELECT v.passage,v.counts FROM passage_values v JOIN passages p ON p.id=v.passage WHERE {}",
                in_scope("?1")
            ))?
            .query_map([scope.unwrap_or("")], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(FormatInventory {
            items: format::inventory(rows)?,
            failed: failed
                .into_iter()
                .filter(|failure| within(failure["document_id"].as_str().unwrap_or(""), scope))
                .collect(),
            indexed_documents,
            indexed_at_unix,
            refreshed: refreshed.map(|r| r.refreshed_documents),
        })
    }

    /// Reconcile canonical files with the disposable index, reading every
    /// byte of them.
    pub fn refresh_search_index(&self, rebuild: bool) -> Result<SearchRefreshResult> {
        let result = self.search_many_internal(
            &["index"],
            SearchOptions {
                limit: Some(0),
                ..Default::default()
            },
            true,
            rebuild,
        )?;
        let search = result.results.into_iter().next().unwrap();
        Ok(SearchRefreshResult {
            indexed_documents: search.indexed_documents,
            refreshed_documents: search.refreshed_documents,
            failed: search.failed,
            indexed_at_unix: search.indexed_at_unix,
        })
    }

    fn search_many_internal(
        &self,
        texts: &[&str],
        options: SearchOptions<'_>,
        refresh: bool,
        rebuild: bool,
    ) -> Result<BatchSearchResult> {
        ensure!(
            !texts.is_empty() && texts.len() <= 32,
            "provide between 1 and 32 queries"
        );
        let started = Instant::now();
        let mut timings = SearchTimings::default();
        // A search reads the index once it is current, refreshing it first.
        let auto = if refresh {
            None
        } else {
            self.refresh_stale_search_index()?
        };
        let index_refreshed = refresh || auto.is_some();
        let default_dictionary = under(&self.arp, "search-synonyms.yml")?;
        let synonyms = if refresh {
            None
        } else {
            options.synonyms.or_else(|| {
                default_dictionary
                    .is_file()
                    .then_some(default_dictionary.as_path())
            })
        };
        let dictionary = dictionary(synonyms)?;
        let queries = texts
            .iter()
            .map(|text| {
                if !options.format.is_empty() && normalize(text).is_empty() {
                    Ok(None)
                } else {
                    Query::new(text, &dictionary).map(Some)
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let path = under(&self.arp, "cache/search/index.sqlite")?;
        for suffix in ["-journal", "-wal", "-shm"] {
            under(&self.arp, &format!("cache/search/index.sqlite{suffix}"))?;
        }
        if refresh && rebuild && path.exists() {
            fs::remove_file(&path)?;
            remove_empty_directories(path.parent().unwrap(), &self.arp);
        }
        if refresh {
            fs::create_dir_all(path.parent().unwrap())?;
        }
        // SQLite gives Windows the path as it is.
        let path = crate::data::verbatim(&path)?;
        let mut db = if refresh {
            Connection::open(&path).context("open search index")?
        } else {
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .context("search index unavailable; run documents search-refresh --rebuild")?
        };
        // Searches can refresh at once: a refresh waits for the one before it
        // rather than failing, and then finds the documents it indexed.
        distrust_schema(&db)?;
        db.busy_timeout(if refresh {
            std::time::Duration::from_secs(600)
        } else {
            std::time::Duration::from_secs(5)
        })?;
        let signature = signature();
        if refresh {
            // A table row of a few KiB leaves most of a 4 KiB page empty; 16 KiB
            // pages hold several. It applies to a new index file, and to an older
            // one when the VACUUM below rebuilds it for a new signature.
            db.execute_batch(
                "PRAGMA page_size=16384; PRAGMA journal_mode=DELETE; PRAGMA cache_size=-8192; PRAGMA temp_store=FILE;",
            )?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let saved: Option<String> = tx
                .query_row("SELECT signature FROM metadata", [], |r| r.get(0))
                .optional()
                .unwrap_or(None);
            if saved.as_deref() != Some(&signature) {
                tx.execute_batch("DROP TABLE IF EXISTS terms; DROP TABLE IF EXISTS passage_formats; DROP TABLE IF EXISTS passage_values; DROP TABLE IF EXISTS formats; DROP TABLE IF EXISTS passages; DROP TABLE IF EXISTS documents; DROP TABLE IF EXISTS metadata;")?;
                tx.execute_batch(SQL)?;
                tx.execute(
                    "INSERT INTO metadata VALUES (?1,'[]',0,'',0,'')",
                    [&signature],
                )?;
            }
            tx.commit()?;
            if saved.is_some() && saved.as_deref() != Some(&signature) {
                db.execute_batch("VACUUM")?;
            }
        }
        let tx = if refresh {
            db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?
        } else {
            db.transaction()?
        };
        timings.setup = started.elapsed();
        let integrity_started = Instant::now();
        if let Some(scope) = options.document {
            document_id(scope)?;
        }
        let selected = |id: &str| within(id, options.document);
        let (corpus_revision, indexed_documents, failed, refreshed, indexed_at_unix, config_hash) =
            if refresh {
                // Listed before any byte is read: a file changed while the
                // refresh reads it differs from the listing, and the next
                // search refreshes again.
                let listing = self.search_listing()?;
                let base = under(&self.arp, "documents")?;
                let config_hash = hash(&fs::read(under(&self.arp, "config.yml")?)?);
                let ids = self.ids("documents", None)?;
                let live: BTreeSet<_> = ids.iter().collect();
                if let Some(scope) = options.document {
                    // Validate scope even when the corpus is empty.
                    under(&under(&self.arp, "documents")?, scope)?;
                }
                let cached = tx
                    .prepare("SELECT id,fingerprint,refs FROM documents")?
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            (r.get::<_, String>(1)?, r.get::<_, String>(2)?),
                        ))
                    })?
                    .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
                for id in cached.keys() {
                    if !live.contains(id) {
                        let _timer = Timer::new(&mut timings.index_update);
                        delete_document(&tx, id)?;
                    }
                }
                let mut failed = vec![];
                let mut refreshed = 0;
                let mut known_formats = HashMap::default();
                let mut stamps = BTreeMap::new();
                // BM25 uses corpus-wide frequencies. Refresh the same complete corpus for
                // every scope so ranking never depends on which folder was searched first.
                let checked = self.search_stamps(&ids, &base, &config_hash, &cached)?;
                let mut read_buffer = vec![0; stamp::READ_BUFFER_SIZE];
                for (id, checked) in ids.iter().zip(checked) {
                    let result = (|| -> Result<()> {
                        // IDs were enumerated from actual directory entries. Do not repeat
                        // the sibling-name scan used when accepting a user-supplied ID.
                        let (stamp, references) = checked?;
                        if cached.get(id).map(|(stamp, _)| stamp) != Some(&stamp) {
                            // Revalidate paths before reading a changed document for indexing.
                            let dir = under(&base, id)?;
                            let (inspected, _) = self.inspect_records(&dir, false, false)?;
                            self.formation(&dir)?;
                            let _timer = Timer::new(&mut timings.index_update);
                            // Each passage is stored as it is made. A build or
                            // check failing below leaves the rows written so far,
                            // which the failure removes with the rest.
                            delete_document(&tx, id)?;
                            let mut repetition_groups = Groups::default();
                            let mut heading_groups = Groups::default();
                            let mut encoder = packer();
                            corpus::build(self, &inspected, |mut passage| {
                                let (formats, values) =
                                    store_formats(&tx, &mut known_formats, &mut passage)?;
                                let title = normalize(string(&passage["title"])?);
                                let body = normalize(string(&passage["text"])?);
                                let context = normalize(&corpus::headings(&passage));
                                let repetition_group = repetition_groups.number(&body, &context)?;
                                let heading_group = heading_groups.number(&title, &context)?;
                                let identifiers = identifiers(string(&passage["text"])?);
                                // Prepared once for every passage.
                                tx.prepare_cached("INSERT INTO passages(document,payload,title,body,repetition_group,heading_group,identifiers) VALUES (?1,?2,?3,?4,?5,?6,?7)")?
                                    .execute(params![id, pack(&passage, &mut encoder)?, title, body, repetition_group, heading_group, identifiers])?;
                                let passage_id = tx.last_insert_rowid();
                                tx.prepare_cached("INSERT INTO terms(rowid,title,body,context,grams) VALUES (?1,?2,?3,?4,?5)")?
                                    .execute(params![passage_id, words(&title), words(&body), words(&context), grams(&format!("{title}\n{body}\n{context}"))])?;
                                for format in formats {
                                    tx.prepare_cached(
                                        "INSERT INTO passage_formats(passage,format) VALUES (?1,?2)",
                                    )?
                                    .execute(params![passage_id, format])?;
                                }
                                if let Some(values) = values.stored() {
                                    tx.prepare_cached(
                                        "INSERT INTO passage_values(passage,counts) VALUES (?1,?2)",
                                    )?
                                    .execute(params![passage_id, values])?;
                                }
                                Ok(())
                            })?;
                            let state = search_state(&inspected)?;
                            ensure!(
                                self.search_stamp(&dir, &config_hash, None, &mut read_buffer)?
                                    .0
                                    == stamp,
                                "document changed while indexing; retry search-refresh"
                            );
                            tx.execute(
                                "INSERT INTO documents VALUES (?1,?2,?3,?4)",
                                params![
                                    id,
                                    stamp,
                                    state.to_string(),
                                    serde_json::to_string(&references)?
                                ],
                            )?;
                            refreshed += 1;
                        }
                        stamps.insert(id.clone(), stamp);
                        Ok(())
                    })();
                    if let Err(error) = result {
                        // Never return old cached hits for a now-invalid document.
                        let _timer = Timer::new(&mut timings.index_update);
                        delete_document(&tx, id)?;
                        failed.push(json!({"document_id":id,"reason":format!("{error:#}")}));
                    }
                }
                {
                    // Formats no passage is in any more go, so that the table
                    // keeps the formats of the documents, not of their history.
                    let _timer = Timer::new(&mut timings.index_update);
                    tx.execute(
                        "DELETE FROM formats WHERE id NOT IN (SELECT format FROM passage_formats)",
                        [],
                    )?;
                }
                let indexed_at_unix = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_secs();
                let corpus_revision = hash(&encoded(
                    &json!({"index":signature,"documents":stamps,"failed":failed}),
                ));
                let files = self.search_files(listing, &indexed_images(&tx)?)?;
                tx.execute(
                "UPDATE metadata SET failed=?1,refreshed_unix=?2,corpus_revision=?3,indexed_documents=?4,files=?5",
                params![serde_json::to_string(&failed)?, indexed_at_unix, corpus_revision, stamps.len(), files],
            )?;
                (
                    corpus_revision,
                    stamps.len(),
                    failed,
                    refreshed,
                    indexed_at_unix,
                    Some(config_hash),
                )
            } else {
                let (corpus_revision, failed, indexed_at_unix, indexed_documents) =
                    snapshot(&tx, &signature)?;
                (
                    corpus_revision,
                    indexed_documents,
                    failed,
                    auto.as_ref().map_or(0, |auto| auto.refreshed_documents),
                    indexed_at_unix,
                    None,
                )
            };
        timings.integrity = integrity_started
            .elapsed()
            .saturating_sub(timings.index_update);
        // The formats the filter keeps; the formats table holds few rows.
        let formats = if options.format.is_empty() {
            None
        } else {
            let started = Instant::now();
            let mut wanted = BTreeMap::new();
            let mut statement = tx.prepare("SELECT id,format FROM formats")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let format: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
                if options.format.matches(&format) {
                    wanted.insert(row.get::<_, i64>(0)?, format);
                }
            }
            timings.sql += started.elapsed();
            Some(wanted)
        };
        let format_ids = formats
            .as_ref()
            .map(|wanted| serde_json::to_string(&wanted.keys().collect::<Vec<_>>()))
            .transpose()?;
        let scope = options.document.unwrap_or("");
        let rankings = under(&self.arp, "cache/search/rankings")?;
        let mut results: Vec<SearchResult> = Vec::with_capacity(texts.len());
        let mut query_cache: BTreeMap<_, usize> = BTreeMap::new();
        for (text, query) in texts.iter().zip(queries) {
            let revision_started = Instant::now();
            let terms = query
                .as_ref()
                .map(|query| query.groups.clone())
                .unwrap_or_default();
            let revision = hash(&encoded(
                &json!({"corpus":corpus_revision,"query":text,"scope":options.document,"terms":terms,
                    "format":options.format.describe()}),
            ));
            timings.integrity += revision_started.elapsed();
            let cache_key = query.as_ref().map(|query| {
                (
                    query.expression.clone(),
                    query.identifier.clone(),
                    query.normalized.clone(),
                )
            });
            if let Some(&index) = query_cache.get(&cache_key) {
                let items = results[index].items.clone();
                let total = results[index].total;
                results.push(SearchResult {
                    timings: SearchTimings::default(),
                    items,
                    total,
                    revision,
                    failed: failed
                        .iter()
                        .filter(|failure| selected(failure["document_id"].as_str().unwrap()))
                        .cloned()
                        .collect(),
                    indexed_documents,
                    refreshed_documents: refreshed,
                    index_refreshed,
                    indexed_at_unix,
                    query_terms: terms,
                });
                continue;
            }
            let sql_started = Instant::now();
            let mut values: Vec<rusqlite::types::Value> = match &query {
                Some(query) => vec![
                    query.expression.clone().into(),
                    scope.to_owned().into(),
                    format_ids.clone().into(),
                    query.identifier.clone().into(),
                    query.normalized.clone().into(),
                    serde_json::to_string(&query.groups.concat())?.into(),
                ],
                None => vec![format_ids.clone().into(), scope.to_owned().into()],
            };
            let counted = if query.is_some() { 3 } else { 2 };
            let mut hits: Vec<(Ranked, Vec<u8>, String)> = vec![];
            let total = if options.offset == 0 {
                // The first page ranks with its passages, keeping only the
                // hits it shows.
                let (sql, count) = ranking_sql(query.is_some(), true);
                values.push(options.limit.map_or(-1, |limit| limit as i64).into());
                let mut statement = tx.prepare(&sql)?;
                let mut rows = statement.query(rusqlite::params_from_iter(&values))?;
                let mut total = None;
                while let Some(row) = rows.next()? {
                    total.get_or_insert(row.get::<_, usize>(7)?);
                    hits.push((Ranked::read(row)?, row.get(8)?, row.get(9)?));
                }
                drop(rows);
                drop(statement);
                // An empty page (including a limit of 0) still needs its exact
                // total. This path is uncommon and keeps normal pages to one MATCH.
                match total {
                    Some(total) => total,
                    None => tx.query_row(
                        &count,
                        rusqlite::params_from_iter(&values[..counted]),
                        |r| r.get(0),
                    )?,
                }
            } else {
                // A later page reads its hits from the ranking saved for this
                // revision, ranking every hit and saving them only when none is.
                let key = ranking::key(&revision, indexed_at_unix);
                let (total, page) =
                    match ranking::load(&rankings, &key, options.offset, options.limit) {
                        Some(saved) => saved,
                        None => {
                            let (sql, _) = ranking_sql(query.is_some(), false);
                            let ranked = tx
                                .prepare(&sql)?
                                .query_map(rusqlite::params_from_iter(&values), Ranked::read)?
                                .collect::<rusqlite::Result<Vec<_>>>()?;
                            ranking::save(&rankings, &key, &ranked);
                            let start = options.offset.min(ranked.len());
                            let end = options.limit.map_or(ranked.len(), |limit| {
                                start.saturating_add(limit).min(ranked.len())
                            });
                            (ranked.len(), ranked[start..end].to_vec())
                        }
                    };
                let ids: Vec<i64> = page.iter().map(|hit| hit.id).collect();
                let mut passages = tx
                    .prepare("SELECT p.id,p.payload,d.state FROM passages p JOIN documents d ON d.id=p.document WHERE p.id IN (SELECT value FROM json_each(?1))")?
                    .query_map([serde_json::to_string(&ids)?], |r| {
                        Ok((r.get::<_, i64>(0)?, (r.get::<_, Vec<u8>>(1)?, r.get::<_, String>(2)?)))
                    })?
                    .collect::<rusqlite::Result<HashMap<_, _>>>()?;
                for hit in page {
                    let (payload, state) = passages.remove(&hit.id).context(
                        "saved search ranking names a passage the index lacks; search again",
                    )?;
                    hits.push((hit, payload, state));
                }
                total
            };
            timings.sql += sql_started.elapsed();
            let response_started = Instant::now();
            let mut items = Vec::with_capacity(hits.len());
            for (hit, payload, state) in hits {
                let mut item = unpack(&payload)?;
                item["state"] = serde_json::from_str(&state)?;
                if let Some(score) = hit.score {
                    item["score"] = json!(score);
                    item["match"] = json!({"exact_identifier":hit.exact,"phrase_in_body":hit.phrase,"phrase_in_title":hit.heading});
                    if let Some(group_hits) = hit.group_hits {
                        item["heading_only"] = json!({"group_hits":group_hits});
                    }
                }
                mark_formats(&mut item, formats.as_ref());
                item["extraction_path"] = json!(format!(
                    ".arp/documents/{}/extraction.json",
                    string(&item["document_id"])?
                ));
                items.push(item);
            }
            timings.response += response_started.elapsed();
            query_cache.insert(cache_key, results.len());
            results.push(SearchResult {
                timings: SearchTimings::default(),
                items,
                total,
                revision,
                failed: failed
                    .iter()
                    .filter(|failure| selected(failure["document_id"].as_str().unwrap()))
                    .cloned()
                    .collect(),
                indexed_documents,
                refreshed_documents: refreshed,
                index_refreshed,
                indexed_at_unix,
                query_terms: terms,
            });
        }
        let integrity_started = Instant::now();
        let revision = if results.len() == 1 {
            results[0].revision.clone()
        } else {
            hash(&encoded(&json!(
                results.iter().map(|r| &r.revision).collect::<Vec<_>>()
            )))
        };
        if let Some(expected) = options.revision {
            ensure!(
                expected == revision,
                "search revision changed; restart at offset 0 without --revision"
            );
        }
        if let Some(config_hash) = config_hash {
            ensure!(
                hash(&fs::read(under(&self.arp, "config.yml")?)?) == config_hash,
                "project configuration changed while refreshing search index; retry"
            );
        }
        timings.integrity += integrity_started.elapsed();
        {
            let _timer = Timer::new(&mut timings.index_update);
            tx.commit()?;
            if refresh {
                ranking::clear(&rankings, &self.arp)?;
            }
        }
        Ok(BatchSearchResult {
            timings,
            results,
            revision,
        })
    }
}

fn search_state(inspected: &Inspection) -> Result<Value> {
    let edited = inspected.content_edited;
    Ok(
        json!({"source_sha256":inspected.meta["source"]["sha256"],"source_current":inspected.source_current,
        "source_missing":inspected.source_missing,"reviewed":inspected.reviewed,"content_differs_from_extraction":edited,
        "content_sha256":inspected.fingerprint}),
    )
}

/// Has `db` take the schema of the index file as data. The index is a file
/// of the workspace, which another hand may have written: its views and
/// triggers may then call no function or virtual table that reaches beyond
/// the query, and the tables SQLite keeps for itself are not written.
fn distrust_schema(db: &Connection) -> Result<()> {
    use rusqlite::config::DbConfig;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    Ok(())
}

#[cfg(test)]
mod performance_tests {
    use super::*;
    use std::{hint::black_box, time::Instant};

    #[test]
    #[ignore = "manual performance measurement"]
    fn benchmark_batch_revision_hashes() {
        let stamps: BTreeMap<_, _> = (0..5000)
            .map(|i| (format!("doc/{i:05}"), format!("{i:064x}")))
            .collect();
        let failed: Vec<Value> = vec![];
        let mut old = Vec::new();
        let mut new = Vec::new();
        for _ in 0..5 {
            let started = Instant::now();
            for i in 0..32 {
                black_box(hash(&encoded(
                    &json!({"index":"signature","documents":stamps,"failed":failed,
                    "query":format!("term{i}"),"scope":null,"terms":[[format!("term{i}")]]}),
                )));
            }
            old.push(started.elapsed().as_secs_f64() * 1000.0);
            let started = Instant::now();
            let corpus = hash(&encoded(
                &json!({"index":"signature","documents":stamps,"failed":failed}),
            ));
            for i in 0..32 {
                black_box(hash(&encoded(
                    &json!({"corpus":corpus,"query":format!("term{i}"),
                    "scope":null,"terms":[[format!("term{i}")]]}),
                )));
            }
            new.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        old.sort_by(f64::total_cmp);
        new.sort_by(f64::total_cmp);
        eprintln!(
            "revision_hashes_old_ms={:.2} shared_ms={:.2}",
            old[2], new[2]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pair seen before takes its number; a new one the next, even when
    /// its texts joined read as another pair's.
    #[test]
    fn passages_sharing_their_texts_share_a_group() -> Result<()> {
        let mut groups = Groups::default();
        assert_eq!(groups.number("body", "heading")?, 1);
        assert_eq!(groups.number("other", "heading")?, 2);
        assert_eq!(groups.number("body", "heading")?, 1);
        assert_eq!(groups.number("ab", "c")?, 3);
        assert_eq!(groups.number("a", "bc")?, 4);
        assert_eq!(groups.number("", "")?, 5);
        assert_eq!(groups.number("ab", "c")?, 3);
        Ok(())
    }

    #[test]
    fn passages_packed_by_one_encoder_are_packed_as_by_new_ones() {
        let passages: Vec<Value> = (0..3)
            .map(
                |i| json!({"title":format!("表{i}"),"text":"在庫引当のタイムアウト".repeat(i + 1)}),
            )
            .collect();
        let mut encoder = packer();
        for passage in &passages {
            let packed = pack(passage, &mut encoder).unwrap();
            assert_eq!(packed, pack(passage, &mut packer()).unwrap());
            assert_eq!(&unpack(&packed).unwrap(), passage);
        }
    }
}
