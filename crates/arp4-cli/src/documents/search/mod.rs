//! Local, derived full-text index. It never substitutes edited YAML for source
//! evidence. A refresh checks canonical bytes and reindexes changed documents.
//! A search reads the saved snapshot, refreshing it first when there is none,
//! this version did not make it, or the files it was made from were added,
//! removed or changed size or modification time since.
mod analyzer;
mod bodies;
mod corpus;
mod embedding;
mod format;
mod found;
mod places;
mod prepare;
mod ranking;
mod stamp;
mod timing;
pub use format::FormatFilter;
pub use places::{Places, places};
pub(super) use stamp::READ_BUFFER_SIZE;
use std::time::Instant;
pub use timing::SearchTimings;
use timing::Timer;

use super::*;
use analyzer::{Query, dictionary, grams, holds, holds_part, normalize, pairs, words};
use bodies::Bodies;
use foldhash::HashSet;
use found::{Finder, Texts, Weighed};
use prepare::{Blocks, Made};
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
    /// What a query that found nothing found in part.
    pub near: Option<Near>,
    /// The passages nearest in meaning to a query that found nothing.
    pub similar: Option<Similar>,
}

/// The parts of a query no passage holds whole (its terms, or the words of
/// its one term) with the passages that hold each, and the first passages
/// that hold some of them; each of those names the parts its text holds
/// (`near.parts`).
#[derive(Clone)]
pub struct Near {
    pub parts: Vec<(String, usize)>,
    pub items: Vec<Value>,
}

/// How long a refresh of the index waits for another, in seconds.
const REFRESH_WAIT: u64 = 600;
/// The threads that make passages at most.
const MOST_READERS: usize = 8;
/// The size of a page of the index file. A block of passages takes about 5 KB:
/// a page holds three, and a search of many hits reads fewer pages. With 4 KiB
/// pages the index of 305 real workbooks was 2% larger and a search of 20,000
/// hits took a tenth longer.
const PAGE_SIZE: usize = 16 * 1024;

/// The passages [`Near`] shows.
const NEAR_ITEMS: i64 = 5;

/// The passages whose vectors point most as the vector of a query no
/// passage holds does, the most alike first; each tells how alike
/// (`similarity`). There are some whatever the query asks, also for what
/// the documents say nothing of: they are where to look, not hits.
#[derive(Clone)]
pub struct Similar {
    pub items: Vec<Value>,
}

/// The passages [`Similar`] shows.
const SIMILAR_ITEMS: usize = 5;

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
            "{SQL}{}{}{}{}{}{}{}{}{}{}{}{}",
            include_str!("mod.rs"),
            include_str!("bodies.rs"),
            include_str!("corpus.rs"),
            include_str!("analyzer.rs"),
            include_str!("embedding.rs"),
            // The vectors an index holds are those of the model at hand.
            embedding::identity(),
            include_str!("format.rs"),
            include_str!("prepare.rs"),
            include_str!("ranking.rs"),
            include_str!("stamp.rs"),
            include_str!("../../excel/number_format.rs"),
            env!("CARGO_PKG_VERSION")
        )
        .as_bytes(),
    )
}

/// The first 16 bytes of the SHA-256 of `parts`, each with its length before
/// it, so that parts joined otherwise give another digest.
fn digest(parts: &[&str]) -> [u8; 16] {
    use sha2::Digest;
    let mut digest = sha2::Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    let mut out = [0; 16];
    out.copy_from_slice(&digest.finalize()[..16]);
    out
}

/// What an error says first where the index does not read as this version
/// wrote it: [`damaged`] knows it by that.
const INVALID: &str = "invalid search index; run documents search-refresh --rebuild";

/// Whether `error` came of an index file that is damaged, or that SQLite
/// cannot write: made anew, it is as good as before.
fn damaged(error: &anyhow::Error) -> bool {
    use rusqlite::{Error, ErrorCode, ffi};
    // A failure of the full-text tables, or of a function of ours that reads
    // the index, is told by its words alone.
    let of_sqlite = |failure: &ffi::Error, message: &str| {
        matches!(
            failure.code,
            ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt | ErrorCode::ReadOnly
        ) || [
            INVALID,
            "invalid fts5 file format",
            "vtable constructor failed",
            "no such table",
        ]
        .iter()
        .any(|words| message.contains(words))
    };
    error
        .chain()
        .any(|cause| match cause.downcast_ref::<Error>() {
            Some(Error::SqliteFailure(failure, message)) => {
                of_sqlite(failure, message.as_deref().unwrap_or_default())
            }
            Some(Error::SqlInputError { error, msg, .. }) => of_sqlite(error, msg),
            // A row the index does not have, or a value of another type.
            Some(
                Error::QueryReturnedNoRows
                | Error::InvalidColumnType(..)
                | Error::FromSqlConversionFailure(..)
                | Error::Utf8Error(..)
                | Error::IntegralValueOutOfRange(..),
            ) => true,
            Some(_) => false,
            None => cause.to_string() == INVALID,
        })
}

/// Whether `error` came of a file another program held, or that could not be
/// read for another reason than its content: it may read a moment later.
fn unreadable_now(error: &anyhow::Error) -> bool {
    let held = crate::data::rejection(error).is_some_and(|told| told["code"] == "file_in_use");
    held || error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
            error.raw_os_error().is_some() && error.kind() != std::io::ErrorKind::NotFound
        })
    })
}

/// SQL that holds when passage `p` is in the scope bound to `param`, as
/// [`within`] decides it; an empty scope holds every passage.
fn in_scope(param: &str) -> String {
    format!(
        "({param}='' OR p.document IN (SELECT number FROM documents WHERE id={param} OR substr(id,1,length({param})+1)={param}||'/'))"
    )
}

/// SQL that holds when the text of the passage `passage` is in one of the
/// formats whose IDs `param` lists. The sets that hold one are found once for
/// a query: they are few.
fn in_formats(passage: &str, param: &str) -> String {
    format!(
        "{passage}.format_set IN (SELECT s.id FROM format_sets s WHERE EXISTS (SELECT 1 FROM json_each(s.formats) f WHERE f.value IN (SELECT value FROM json_each({param}))))"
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
        .context(INVALID)?;
    ensure!(
        saved == signature,
        "another version of ARP refreshed the search index while searching; search again"
    );
    Ok((
        corpus_revision,
        serde_json::from_str(&failed).context(INVALID)?,
        indexed_at_unix,
        indexed_documents,
    ))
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

/// How the names of headings, table headers and folders stand for terms of
/// a query, as [`assist`] found.
#[derive(Clone, Copy, PartialEq)]
enum Assist {
    /// No name holds a term: the texts hold the query whole.
    No,
    /// Names hold some terms; the texts hold the others.
    Partly,
    /// Names hold every term: headings and folders may hold the query with
    /// no text.
    Wholly,
}

/// The SQL of a search with a query (`query`) or by format alone: ranking
/// its hits, counting them, and counting the passages they stand for. Each
/// ranked row starts with the columns [`Ranked::read`] reads, then the
/// number of hits; a `paged` ranking adds the passage and its document's
/// state and stops at the limit.
///
/// Parameters: with a query, the scope (1), the wanted format IDs as JSON or
/// null (2), the query as an identifier (3) and normalized (4) and the key of
/// the whole query (5), and the texts found in `found_rows`, which [`assist`]
/// writes; by format alone, the format IDs (1) and the scope (2). A paged
/// ranking takes the limit last; the counts take the others.
///
/// A text holds a term in its body. The headings, table headers and folders
/// a passage is under hold terms too, each indexed once and not with every
/// passage under it; `assisted` tells whether they hold terms of this query,
/// and the functions [`assist`] set tell which. A passage is a hit when each
/// term is in its text or in one of its names, and some term in its text.
/// Where the names alone hold every term, the passages under the same
/// headings of a document are one hit, the first of them, that tells how
/// many they are; so is a document whose folders hold every term and of
/// which nothing else is a hit. A term of a file's name would give every
/// passage of the file otherwise.
fn ranking_sql(query: bool, paged: bool, assisted: Assist) -> (String, String, String) {
    let (page, limit) = if paged {
        (
            ",p.block,p.slot,p.document",
            if query { " LIMIT ?6" } else { " LIMIT ?3" },
        )
    } else {
        ("", "")
    };
    let joined = if paged {
        " JOIN passages p ON p.id=r.id"
    } else {
        ""
    };
    if query {
        let scope = in_scope("?1");
        let formatted = |passage: &str| format!("(?2 IS NULL OR {})", in_formats(passage, "?2"));
        // The folder of a document, for the functions [`assist`] set.
        let folder =
            |document: &str| format!("(SELECT folder FROM documents WHERE number={document})");
        let body_block = bodies::body_block();
        // The joins are made in the order written (CROSS JOIN): starting
        // from every passage instead, as SQLite chose for texts found in a
        // temporary table, took five times as long.
        let held = if assisted == Assist::No {
            format!(
                "SELECT p.id,p.document,p.repetition_group,p.heading_group,found.cost AS cost,0 AS pathed,
                identified(t.body,b.bodies,?3) AS exact,
                phrased(t.body,b.bodies,?4,?5) AS phrase,
                instr(h.title,?4)>0 OR holds(h.title,?5) AS heading,
                0 AS headed,0 AS folder,1 AS hits
                FROM (SELECT id,cost FROM temp.found_rows) found CROSS JOIN passages p ON p.text=found.id
                    CROSS JOIN texts t ON t.id=found.id {body_block} CROSS JOIN titles h ON h.id=t.title
                WHERE {scope} AND {}",
                formatted("p")
            )
        } else {
            // A text is left before its passages are read where no folder
            // could make up for what it, its heading and its headers lack
            // (`nameable`); each passage then, where its document's folder
            // does not (`named`, the number of terms the folder alone holds).
            // A text that holds no term whole (`unbodied`), words of one
            // at most, is no hit itself where its names alone hold the
            // query: its group is the hit.
            let named = format!(
                "named(found.mask,t.title,t.context,{})",
                folder("p.document")
            );
            let (headed, ungrouped) = if assisted == Assist::Wholly {
                (
                    "unbodied(found.mask)",
                    format!(
                        " AND NOT (unbodied(found.mask) AND named(0,t.title,t.context,NULL) IS NOT NULL)
                    AND NOT (unbodied(found.mask) AND named(0,t.title,t.context,{}) IS NOT NULL)",
                        folder("p.document")
                    ),
                )
            } else {
                ("0", String::new())
            };
            format!(
                "SELECT p.id,p.document,p.repetition_group,p.heading_group,
                found.cost+name_cost(t.title,t.context) AS cost,
                {named} AS pathed,
                identified(t.body,b.bodies,?3) AS exact,
                phrased(t.body,b.bodies,?4,?5) AS phrase,
                instr(h.title,?4)>0 OR holds(h.title,?5) AS heading,
                {headed} AS headed,0 AS folder,1 AS hits
                FROM (SELECT id,cost,mask FROM temp.found_rows) found CROSS JOIN texts t ON t.id=found.id
                    CROSS JOIN passages p ON p.text=found.id {body_block} CROSS JOIN titles h ON h.id=t.title
                WHERE nameable(found.mask,t.title,t.context) AND {scope} AND {}
                    AND {named} IS NOT NULL{ungrouped}",
                formatted("p")
            )
        };
        let unheld = if assisted == Assist::Wholly {
            // The passages of a group or a document that are no hits
            // themselves: the first of them and their number, which the
            // group tells where no format is asked for and none of them is
            // a hit. The passages that hold words of a term only, with
            // names that do not hold the query alone, are one hit for those
            // under the same headings too.
            let titled = format!("titled(p.title,p.context,{})", folder("p.document"));
            let rest = format!(
                "FROM passages q WHERE q.document=p.document AND q.heading_group=p.id AND {} AND q.id NOT IN (SELECT id FROM held)",
                formatted("q")
            );
            let whole = format!(
                "FROM passages q WHERE q.document=p.document AND {}",
                formatted("q")
            );
            format!(
                ", tally AS MATERIALIZED (
                SELECT heading_group AS grp,count(*) AS hits FROM held GROUP BY heading_group
            ), grouped AS MATERIALIZED (
                SELECT p.document,p.title,
                    CASE WHEN ?2 IS NULL AND y.grp IS NULL THEN p.first ELSE (SELECT min(q.id) {rest}) END AS first,
                    CASE WHEN ?2 IS NULL THEN p.passages-coalesce(y.hits,0) ELSE (SELECT count(*) {rest}) END AS hits,
                    name_cost(p.title,p.context) AS cost,
                    {titled} AS pathed
                FROM groups p LEFT JOIN tally y ON y.grp=p.id
                WHERE {scope} AND {titled} IS NOT NULL
            ), foldered AS MATERIALIZED (
                SELECT CASE WHEN ?2 IS NULL THEN min(p.first) ELSE (SELECT min(q.id) {whole}) END AS first,
                    CASE WHEN ?2 IS NULL THEN sum(p.passages) ELSE (SELECT count(*) {whole}) END AS hits
                FROM groups p
                WHERE p.document IN (SELECT document FROM temp.folder_documents) AND {scope}
                    AND p.document NOT IN (SELECT document FROM held)
                    AND p.document NOT IN (SELECT document FROM grouped WHERE hits>0)
                GROUP BY p.document
            ), matches AS MATERIALIZED (
                SELECT * FROM held WHERE NOT headed
                UNION ALL SELECT id,document,repetition_group,heading_group,cost,pathed,exact,phrase,heading,1,0,hits
                    FROM (SELECT id,document,repetition_group,heading_group,cost,pathed,exact,phrase,heading,
                            row_number() OVER (PARTITION BY heading_group ORDER BY exact DESC,phrase DESC,heading DESC,cost,id) AS nth,
                            count(*) OVER (PARTITION BY heading_group) AS hits
                        FROM held WHERE headed)
                    WHERE nth=1
                UNION ALL SELECT q.id,q.document,q.repetition_group,q.heading_group,g.cost,g.pathed,0,0,
                    instr(h.title,?4)>0 OR holds(h.title,?5),1,0,g.hits
                    FROM grouped g CROSS JOIN passages q ON q.id=g.first CROSS JOIN titles h ON h.id=g.title
                    WHERE g.hits>0
                UNION ALL SELECT q.id,q.document,q.repetition_group,q.heading_group,0.0,99,0,0,0,1,1,w.hits
                    FROM foldered w CROSS JOIN passages q ON q.id=w.first WHERE w.hits>0
            )"
            )
        } else {
            ", matches AS MATERIALIZED (SELECT * FROM held)".to_owned()
        };
        // Materialize BM25 while the FTS cursor is active, before window ranking.
        // Repeated text with the same header text is deferred, never discarded:
        // different sheets/positions remain addressable through normal paging.
        // The hits no text of which holds a term follow the others.
        let matches = format!("WITH held AS MATERIALIZED ({held}){unheld}");
        (
            format!(
                "{matches}, ranked AS MATERIALIZED (
                SELECT *,row_number() OVER (
                    PARTITION BY document,repetition_group
                    ORDER BY exact DESC,phrase DESC,heading DESC,cost,id
                ) AS repetition
                FROM matches
            ) SELECT r.id,0.0-r.cost,r.exact,r.phrase,r.heading,r.headed,r.hits,r.folder,
                     (SELECT count(*) FROM ranked){page}
            FROM ranked r JOIN documents d ON d.number=r.document{joined}
            ORDER BY r.headed,r.pathed,
                r.exact DESC,r.phrase DESC,r.heading DESC,r.repetition,r.cost,d.id,r.id{limit}"
            ),
            format!("{matches} SELECT count(*) FROM matches"),
            format!("{matches} SELECT coalesce(sum(hits),0) FROM matches"),
        )
    } else {
        // Without a query nothing ranks the hits: they keep the order of the
        // documents and of each document's passages.
        let filter = format!(
            "FROM passages p WHERE {} AND {}",
            in_formats("p", "?1"),
            in_scope("?2")
        );
        let joined = if paged {
            " JOIN passages p ON p.id=m.id"
        } else {
            ""
        };
        (
            format!(
                "WITH matches AS MATERIALIZED (SELECT p.id,p.document {filter})
            SELECT m.id,NULL,0,0,0,0,0,0,(SELECT count(*) FROM matches){page}
            FROM matches m JOIN documents d ON d.number=m.document{joined} ORDER BY d.id,m.id{limit}"
            ),
            format!("SELECT count(*) {filter}"),
            String::new(),
        )
    }
}

/// The expressions of a query that names are looked for: the texts that
/// hold each are marked by a bit.
const NAMED_UNITS: usize = 62;

/// The names that may stand for one expression in the query the index is
/// asked; an expression more names hold is asked of each text found instead.
/// The index looks through every name of an expression for each text: with
/// 128, searches of terms of several words took a third of the time without
/// (32 did nothing); with 512, a term a thousand table headers hold took
/// eight times as long.
const NAMES: usize = 128;

/// How much a heading or the headers of a table that hold a term add to the
/// cost of the passages under them, for one of the cost of a text. The
/// judged queries rank much the same from 1 to 4, and worse with none.
const NAME_WEIGHT: f64 = 2.0;

/// What holds the terms of a query apart from the texts. A term is held in
/// one of its ways, each some expressions that must all hold, here a bit
/// each: its words, which may be one in the text and another in a heading,
/// or its pairs of characters.
#[derive(Default)]
struct Names {
    /// The ways of each term a name holds part of.
    terms: Vec<Vec<u64>>,
    /// The expressions each heading holds and what it adds to the cost.
    titles: HashMap<i64, (u64, f64)>,
    /// Those the headers of each table hold.
    contexts: HashMap<i64, (u64, f64)>,
    /// Those each folder holds.
    folders: HashMap<i64, u64>,
}

impl Names {
    /// The number of terms that `folders` alone complete for what holds
    /// `held` (a text and its names), or none where a term is not held.
    fn pathed(&self, held: u64, folders: u64) -> Option<i64> {
        let mut pathed = 0;
        for ways in &self.terms {
            if ways.iter().any(|way| way & !held == 0) {
                continue;
            }
            if ways.iter().any(|way| way & !(held | folders) == 0) {
                pathed += 1;
            } else {
                return None;
            }
        }
        Some(pathed)
    }

    fn held(&self, mask: i64, title: i64, context: i64) -> u64 {
        mask as u64
            | self.titles.get(&title).map_or(0, |held| held.0)
            | self.contexts.get(&context).map_or(0, |held| held.0)
    }
}

/// Finds the texts to choose the hits of a query from, and what holds its
/// terms apart from the texts, for [`ranking_sql`] to read. The texts are in
/// `found_rows`, each with its cost, which BM25 adds up expression by
/// expression ([`Finder::write`]): where no name holds part of a term, the
/// texts that hold every term; where names do, those that hold every term
/// no name holds part of and at least one expression of the others, each
/// with the expressions it holds (`mask`). The SQL functions tell of a passage whether
/// names make up for what its text lacks: `nameable(mask,title,context)`
/// whether some folder could, `named(mask,title,context,folder)` how many
/// terms its folder alone completes (null where a term is not held),
/// `titled(title,context,folder)` the same of a heading group no text of
/// which is asked (null too where the folder completes every term),
/// `unbodied(mask)` whether a text holds no term whole and
/// `name_cost(title,context)` what the names add to the cost.
/// `folder_documents` are the documents whose folders hold every term.
fn assist(db: &Connection, finder: &mut Finder, query: &Query) -> Result<Assist> {
    db.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS found_rows(id INTEGER PRIMARY KEY,cost REAL NOT NULL,mask INTEGER NOT NULL);
         CREATE TEMP TABLE IF NOT EXISTS folder_documents(document INTEGER PRIMARY KEY);
         DELETE FROM temp.found_rows; DELETE FROM temp.folder_documents;",
    )?;
    let mut names = Names::default();
    let mut plain: Vec<usize> = vec![];
    let mut units: Vec<&str> = vec![];
    // The names that hold each expression, as the rows of the index name
    // them, and the terms names hold part of, each way the expressions it is
    // made of.
    let mut tokens: Vec<Vec<String>> = vec![];
    let mut named: Vec<(usize, Vec<Vec<usize>>)> = vec![];
    for (term, ways) in query.ways.iter().enumerate() {
        let mut distinct: Vec<&str> = ways.iter().flatten().map(String::as_str).collect();
        distinct.sort_unstable();
        distinct.dedup();
        // The names that hold each expression of the term.
        let mut held: Vec<(usize, u8, i64, f64)> = vec![];
        if units.len() + distinct.len() <= NAMED_UNITS {
            for (at, unit) in distinct.iter().enumerate() {
                for (kind, table) in [(1, "headings"), (2, "headers"), (3, "paths")] {
                    let mut statement = db.prepare_cached(&format!(
                        "SELECT rowid,bm25({table},0.15,3.0,1.0,1.5) FROM {table} WHERE {table} MATCH ?1"
                    ))?;
                    let mut rows = statement.query([unit])?;
                    while let Some(row) = rows.next()? {
                        held.push((at, kind, row.get(0)?, row.get(1)?));
                    }
                }
            }
        }
        if held.is_empty() {
            plain.push(term);
            continue;
        }
        let first = units.len();
        tokens.resize(first + distinct.len(), vec![]);
        for (at, kind, id, score) in held {
            let bit = 1u64 << (first + at);
            tokens[first + at].push(format!("{}{id}", ['h', 'c', 'f'][usize::from(kind) - 1]));
            match kind {
                1 | 2 => {
                    let names = if kind == 1 {
                        &mut names.titles
                    } else {
                        &mut names.contexts
                    };
                    let entry = names.entry(id).or_insert((0, 0.0));
                    entry.0 |= bit;
                    entry.1 += NAME_WEIGHT * score;
                }
                // The names of folders are no part of the cost.
                _ => *names.folders.entry(id).or_insert(0) |= bit,
            }
        }
        let ways: Vec<Vec<usize>> = ways
            .iter()
            .map(|way| {
                way.iter()
                    .map(|unit| first + distinct.iter().position(|other| other == unit).unwrap())
                    .collect()
            })
            .collect();
        names.terms.push(
            ways.iter()
                .map(|way| way.iter().fold(0, |mask, unit| mask | 1u64 << unit))
                .collect(),
        );
        named.push((term, ways));
        units.extend(distinct);
    }
    if names.terms.is_empty() {
        // The texts hold the query whole.
        let found = finder.whole(db, query)?;
        let mut weighed = Weighed::default();
        weighed.whole(query);
        finder.write(db, &weighed, &found, &[])?;
        return Ok(Assist::No);
    }
    // The texts to choose from: each term in one of its ways, each
    // expression of the way in the text or in a name its row of
    // `text_names` names (its heading, the headers of its table and the
    // folders that hold it). An expression too many names hold is left out, for the
    // functions to tell of each text found.
    let mut held = vec![];
    for unit in &units {
        held.push(finder.unit(db, query, unit)?);
    }
    let mut wide: Vec<Option<Texts>> = vec![];
    for (unit, tokens) in tokens.iter().enumerate() {
        wide.push(if tokens.is_empty() {
            Some(held[unit].as_ref().clone())
        } else if tokens.len() > NAMES {
            None
        } else {
            Some(found::or(&held[unit], &finder.named(db, tokens)?))
        });
    }
    let mut plains = vec![];
    for term in &plain {
        plains.push(finder.term(db, query, *term)?);
    }
    let base = found::all(plains.iter().cloned());
    let mut wanted = plains;
    for (_, ways) in &named {
        let ways: Vec<Vec<&Texts>> = ways
            .iter()
            .map(|way| way.iter().filter_map(|unit| wide[*unit].as_ref()).collect())
            .collect();
        if ways.iter().all(|way| !way.is_empty()) {
            wanted.push(found::any(
                ways.into_iter()
                    .filter_map(|way| found::all(way.into_iter().cloned())),
            ));
        }
    }
    let mut found = match found::all(wanted) {
        Some(found) => found,
        None => found::any(held.iter().map(|held| held.as_ref().clone())),
    };
    // A text that holds no term whole is no hit where its names alone hold
    // the query, for its group or its document is: such texts are left out
    // here already. A row may name a folder that holds the text in another
    // document only; the passages of a text are asked one by one after.
    if plain.is_empty() && tokens.iter().all(|tokens| tokens.len() <= NAMES) {
        let mut alone = Some(vec![]);
        for (_, ways) in &named {
            let mut sets = vec![];
            for way in ways
                .iter()
                .filter(|way| way.iter().all(|unit| !tokens[*unit].is_empty()))
            {
                let mut names = vec![];
                for unit in way {
                    names.push(finder.named(db, &tokens[*unit])?.as_ref().clone());
                }
                sets.extend(found::all(names));
            }
            match (&mut alone, sets.is_empty()) {
                (Some(alone), false) => alone.push(found::any(sets)),
                _ => alone = None,
            }
        }
        if let Some(alone) = alone.and_then(found::all) {
            let mut whole = vec![];
            for (term, _) in &named {
                whole.push(finder.term(db, query, *term)?);
            }
            let whole = found::any(whole);
            found = found::or(&found::not(&found, &alone), &found::and(&found, &whole));
        }
    }
    // The expressions each text found holds, a bit each.
    let mut masks = vec![0i64; found.len()];
    for (at, held) in held.iter().enumerate() {
        let held = match &base {
            Some(base) => found::and(base, held),
            None => held.as_ref().clone(),
        };
        for id in found::and(&found, &held) {
            masks[found.binary_search(&id).unwrap()] |= 1i64 << at;
        }
    }
    // What the terms no name holds part of weigh, as those terms; what
    // the expressions of the others do, each where the text holds it.
    let mut weighed = Weighed::default();
    for term in &plain {
        weighed.term(query, *term);
    }
    for unit in &units {
        weighed.unit(query, unit);
    }
    finder.write(db, &weighed, &found, &masks)?;
    if plain.is_empty() {
        let folders: Vec<i64> = names
            .folders
            .iter()
            .filter(|(_, held)| names.pathed(0, **held).is_some())
            .map(|(folder, _)| *folder)
            .collect();
        db.execute(
            "INSERT INTO temp.folder_documents SELECT number FROM documents WHERE folder IN (SELECT value FROM json_each(?1))",
            [serde_json::to_string(&folders)?],
        )?;
    }
    let assisted = if plain.is_empty() {
        Assist::Wholly
    } else {
        Assist::Partly
    };
    let names = std::sync::Arc::new(names);
    let flags = rusqlite::functions::FunctionFlags::SQLITE_UTF8;
    let every_folder = names.folders.values().fold(0, |all, held| all | held);
    let told = names.clone();
    db.create_scalar_function("nameable", 3, flags, move |context| {
        let held = told.held(context.get(0)?, context.get(1)?, context.get(2)?);
        Ok(told.pathed(held, every_folder).is_some())
    })?;
    let told = names.clone();
    db.create_scalar_function("named", 4, flags, move |context| {
        let held = told.held(context.get(0)?, context.get(1)?, context.get(2)?);
        let folder: Option<i64> = context.get(3)?;
        let folders = folder
            .and_then(|folder| told.folders.get(&folder))
            .map_or(0, |held| *held);
        Ok(told.pathed(held, folders))
    })?;
    let told = names.clone();
    db.create_scalar_function("titled", 3, flags, move |context| {
        let held = told.held(0, context.get(0)?, context.get(1)?);
        let folder: Option<i64> = context.get(2)?;
        let folders = folder
            .and_then(|folder| told.folders.get(&folder))
            .map_or(0, |held| *held);
        Ok(told
            .pathed(held, folders)
            .filter(|pathed| (*pathed as usize) < told.terms.len()))
    })?;
    let told = names.clone();
    db.create_scalar_function("unbodied", 1, flags, move |context| {
        let mask = context.get::<i64>(0)? as u64;
        Ok(!told
            .terms
            .iter()
            .any(|ways| ways.iter().any(|way| way & !mask == 0)))
    })?;
    db.create_scalar_function("name_cost", 2, flags, move |context| {
        let title: i64 = context.get(0)?;
        let headers: i64 = context.get(1)?;
        Ok(names.titles.get(&title).map_or(0.0, |held| held.1)
            + names.contexts.get(&headers).map_or(0.0, |held| held.1))
    })?;
    Ok(assisted)
}

/// A passage's title without the folders of its document: the title starts
/// with the document's ID, and the folders are found by `paths`.
fn unfoldered<'a>(title: &'a str, document: &str) -> &'a str {
    match document.rsplit_once('/') {
        Some((folders, _)) => title
            .strip_prefix(folders)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(title),
        None => title,
    }
}

/// The region images the indexed documents read, project paths.
fn indexed_images(db: &Connection) -> Result<BTreeSet<String>> {
    let mut images = BTreeSet::new();
    let mut statement = db.prepare("SELECT refs FROM documents")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let refs: Value = serde_json::from_str(&row.get::<_, String>(0)?).context(INVALID)?;
        for image in refs["images"].as_array().into_iter().flatten() {
            images.insert(string(image)?.to_owned());
        }
    }
    Ok(images)
}

/// Removes a document and its passages. The texts, headings and vectors no
/// passage holds any more stay until [`delete_unheld`]: a document indexed
/// again takes those it still holds as they are.
fn delete_document(db: &Connection, id: &str) -> Result<()> {
    let Some(number) = db
        .query_row("SELECT number FROM documents WHERE id = ?1", [id], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    delete_passages(db, number)?;
    db.execute("DELETE FROM documents WHERE number = ?1", [number])?;
    Ok(())
}

fn delete_passages(db: &Connection, document: i64) -> Result<()> {
    db.execute("DELETE FROM passages WHERE document = ?1", [document])?;
    db.execute("DELETE FROM groups WHERE document = ?1", [document])?;
    Ok(())
}

/// Removes the texts, headings, bodies, vectors, blocks and the values of
/// formats no passage holds, and the vectors a document that failed left unmade. A
/// block goes with the last of the documents of the same content that hold
/// it.
fn delete_unheld(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DELETE FROM blocks WHERE id NOT IN (SELECT block FROM passages);
         DELETE FROM terms WHERE rowid IN (SELECT id FROM texts WHERE id NOT IN (SELECT text FROM passages));
         DELETE FROM pairs WHERE rowid IN (SELECT id FROM texts WHERE id NOT IN (SELECT text FROM passages));
         DELETE FROM text_pairs WHERE id NOT IN (SELECT text FROM passages);
         DELETE FROM text_names WHERE rowid IN (SELECT id FROM texts WHERE id NOT IN (SELECT text FROM passages));
         DELETE FROM texts WHERE id NOT IN (SELECT text FROM passages);
         DELETE FROM headings WHERE rowid IN (SELECT id FROM titles WHERE id NOT IN (SELECT title FROM texts));
         DELETE FROM titles WHERE id NOT IN (SELECT title FROM texts);
         DELETE FROM headers WHERE rowid IN (SELECT id FROM contexts WHERE id NOT IN (SELECT context FROM texts));
         DELETE FROM contexts WHERE id NOT IN (SELECT context FROM texts);
         DELETE FROM vectors WHERE id NOT IN (SELECT vector FROM passages WHERE vector IS NOT NULL);
         DELETE FROM format_values WHERE id NOT IN (SELECT format_values FROM passages WHERE format_values IS NOT NULL);
         DELETE FROM paths WHERE rowid IN (SELECT id FROM folders WHERE id NOT IN (SELECT folder FROM documents WHERE folder IS NOT NULL));
         DELETE FROM folders WHERE id NOT IN (SELECT folder FROM documents WHERE folder IS NOT NULL);",
    )?;
    bodies::delete_unheld(db)
}

/// The texts whose rows a refresh writes at its end, when the folders whose
/// documents hold them are known.
#[derive(Default)]
struct Named {
    /// Those it added, which have no row yet.
    fresh: BTreeSet<i64>,
    /// Those of the index that a folder their row does not name came to hold.
    again: BTreeSet<i64>,
    /// The texts whose rows named a folder before, by the folder.
    rows: HashMap<i64, HashSet<i64>>,
}

impl Named {
    /// Notes that a document in `folder` holds `text`.
    fn held_in(&mut self, db: &Connection, text: i64, folder: Option<i64>) -> Result<()> {
        let Some(folder) = folder else {
            return Ok(());
        };
        if self.fresh.contains(&text) || self.again.contains(&text) {
            return Ok(());
        }
        let rows = match self.rows.entry(folder) {
            std::collections::hash_map::Entry::Occupied(rows) => rows.into_mut(),
            std::collections::hash_map::Entry::Vacant(rows) => rows.insert(
                db.prepare_cached("SELECT rowid FROM text_names WHERE text_names MATCH ?1")?
                    .query_map([format!("f{folder}")], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?,
            ),
        };
        if !rows.contains(&text) {
            self.again.insert(text);
        }
        Ok(())
    }
}

/// What the passages of the document `id` are made of, its files hashing to
/// `content` as [`stamp::Stamp::content`] hashes them, as the index keeps it:
/// with the document's name, which its passages hold in their titles.
fn content_key(content: &str, id: &str) -> String {
    let name = id.rsplit('/').next().unwrap_or(id);
    hash(&encoded(&json!([content, name])))
}

/// Gives the document numbered `document`, in `folder`, the passages of the
/// document numbered `source`, of the same content and name, as reading it
/// would have given them: the same texts, vectors, blocks and formats, in
/// the same order, under groups of its own. `named` is told the texts its
/// folder holds.
fn copy_passages(
    db: &Connection,
    source: i64,
    document: i64,
    folder: Option<i64>,
    next_group: &mut i64,
    named: &mut Named,
) -> Result<()> {
    type Row = (
        i64,
        Option<i64>,
        i64,
        i64,
        i64,
        i64,
        Option<i64>,
        Option<i64>,
    );
    let passages = db
        .prepare("SELECT text,vector,block,slot,repetition_group,heading_group,format_set,format_values FROM passages WHERE document=?1 ORDER BY id")?
        .query_map([source], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<Row>>>()?;
    // Each group of the source: the ID of the document's, its first passage
    // and number of passages.
    let mut groups: HashMap<i64, (i64, i64, i64)> = HashMap::default();
    for (text, vector, block, slot, repetition_group, group, formats, values) in passages {
        let group = groups.entry(group).or_insert_with(|| {
            *next_group += 1;
            (*next_group - 1, 0, 0)
        });
        named.held_in(db, text, folder)?;
        db.prepare_cached("INSERT INTO passages(document,text,vector,block,slot,repetition_group,heading_group,format_set,format_values) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)")?
            .execute(params![document, text, vector, block, slot, repetition_group, group.0, formats, values])?;
        let passage = db.last_insert_rowid();
        if group.2 == 0 {
            group.1 = passage;
        }
        group.2 += 1;
    }
    for (of, (group, first, passages)) in groups {
        db.prepare_cached("INSERT INTO groups(id,document,title,context,first,passages) SELECT ?1,?2,title,context,?3,?4 FROM groups WHERE id=?5")?
            .execute(params![group, document, first, passages, of])?;
    }
    Ok(())
}

/// The ID of `value` in `table`, which holds each value of `column` once,
/// and whether it was added now. `known` holds the IDs asked before.
fn interned(
    db: &Connection,
    known: &mut HashMap<String, i64>,
    table: &str,
    column: &str,
    value: &str,
) -> Result<(i64, bool)> {
    if let Some(id) = known.get(value) {
        return Ok((*id, false));
    }
    let new = db
        .prepare_cached(&format!(
            "INSERT OR IGNORE INTO {table}({column}) VALUES (?1)"
        ))?
        .execute([value])?
        == 1;
    let id = db
        .prepare_cached(&format!("SELECT id FROM {table} WHERE {column}=?1"))?
        .query_row([value], |r| r.get(0))?;
    known.insert(value.to_owned(), id);
    Ok((id, new))
}

/// Writes the rows of a text: in `terms` the words of its body (normalized),
/// in `pairs` its pairs of characters, in `text_pairs` the number of each,
/// and in `text_names` the names it is under ([`store_names`]).
fn store_terms(db: &Connection, text: i64, terms: &Terms, names: &str) -> Result<()> {
    db.prepare_cached("INSERT INTO terms(rowid,body,title,context) VALUES (?1,?2,'','')")?
        .execute(params![text, terms.words])?;
    db.prepare_cached("INSERT INTO pairs(rowid,grams) VALUES (?1,?2)")?
        .execute(params![text, terms.pairs])?;
    db.prepare_cached("INSERT OR REPLACE INTO text_pairs(id,pairs,words) VALUES (?1,?2,?3)")?
        .execute(params![text, terms.count as i64, terms.word_count as i64])?;
    store_names(db, text, names)
}

/// Writes the row of `text_names` of a text: its heading and the headers of
/// its table, indexed once each and not with every text under them
/// ([`store_name`]), and the folders whose documents hold the text.
fn store_names(db: &Connection, text: i64, names: &str) -> Result<()> {
    db.prepare_cached("INSERT INTO text_names(rowid,names) VALUES (?1,?2)")?
        .execute(params![text, names])?;
    Ok(())
}

/// The names a text is under, as its row of `text_names` holds them, or
/// nothing where the text left the index.
fn names_of(db: &Connection, text: i64) -> Result<Option<String>> {
    let Some((title, context)) = db
        .prepare_cached("SELECT title,context FROM texts WHERE id=?1")?
        .query_row([text], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        .optional()?
    else {
        return Ok(None);
    };
    let mut names = format!("h{title} c{context}");
    let mut statement =
        db.prepare_cached("SELECT DISTINCT d.folder FROM passages p JOIN documents d ON d.number=p.document WHERE p.text=?1 AND d.folder IS NOT NULL ORDER BY d.folder")?;
    let mut rows = statement.query([text])?;
    while let Some(row) = rows.next()? {
        names.push_str(&format!(" f{}", row.get::<_, i64>(0)?));
    }
    Ok(Some(names))
}

/// The words of a text's body, as its row of `terms` holds them, and its
/// pairs of characters, as its row of `pairs` does, each with their number.
struct Terms {
    words: String,
    word_count: usize,
    pairs: String,
    count: usize,
}

impl Terms {
    fn of(body: &str) -> Self {
        let (pairs, count) = pairs(body);
        let words = words(body);
        Self {
            word_count: words.split_whitespace().count(),
            words,
            pairs,
            count,
        }
    }
}

/// The texts whose rows of `terms` are made together, on several threads.
const TERMS_AT_ONCE: usize = 4096;

/// Writes the rows of `texts` ([`store_terms`]). A refresh writes them at
/// its end: a row of the index is written whole, and the folders of a text
/// are known once every document is read. The texts that left the index
/// since are passed over. Making the terms took half of writing them (6 of
/// 13 s for 167,000 texts of real workbooks): they are made on several
/// threads, [`TERMS_AT_ONCE`] texts at a time, and written on this one.
fn store_terms_of(db: &Connection, bodies: &Bodies, texts: &BTreeSet<i64>) -> Result<()> {
    let texts: Vec<i64> = texts.iter().copied().collect();
    for chunk in texts.chunks(TERMS_AT_ONCE) {
        let mut read = Vec::with_capacity(chunk.len());
        for text in chunk {
            if let Some(names) = names_of(db, *text)?
                && let Some(body) = bodies.of_text(db, *text, |body| body.0.clone())?
            {
                read.push((*text, body, names));
            }
        }
        let terms = crate::data::in_order(&read, |(_, body, _)| Terms::of(body));
        for ((text, _, names), terms) in read.iter().zip(terms) {
            store_terms(db, *text, &terms, names)?;
        }
    }
    Ok(())
}

/// Writes again the rows of `text_names` of `texts` indexed before, which
/// documents in more folders hold now. A row is taken out first: half the
/// rows of `terms` written twice left the index half as large again and its
/// searches twice as slow.
fn store_names_of(db: &Connection, texts: &BTreeSet<i64>) -> Result<()> {
    for text in texts {
        if let Some(names) = names_of(db, *text)? {
            db.prepare_cached("DELETE FROM text_names WHERE rowid=?1")?
                .execute([text])?;
            store_names(db, *text, &names)?;
        }
    }
    Ok(())
}

/// Writes the row of a name (normalized) in its index: a heading in
/// `headings`, the headers of a table in `headers`, the names of a folder in
/// `paths`. `column` is the column of `terms` the name was in.
fn store_name(db: &Connection, table: &str, column: &str, id: i64, name: &str) -> Result<()> {
    db.prepare_cached(&format!(
        "INSERT INTO {table}(rowid,grams,{column}) VALUES (?1,?2,?3)"
    ))?
    .execute(params![id, grams(name), words(name)])?;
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
        let scope = self.adopted_scope(options.document)?;
        let options = SearchOptions {
            document: scope.as_deref(),
            ..options
        };
        self.with_sound_index(|rebuild| self.search_many_internal(texts, &options, false, rebuild))
    }

    /// What `read` gives of the index; where the index is damaged
    /// ([`damaged`]), what it gives making it anew first (`true`): the index
    /// is a cache, which loses nothing by that.
    fn with_sound_index<T>(&self, read: impl Fn(bool) -> Result<T>) -> Result<T> {
        match read(false) {
            Err(error) if damaged(&error) => {}
            other => return other,
        }
        // Of the commands that meet the damage at once, one makes the index
        // anew; the others wait and then find it sound.
        let turn = fs::File::create(under(&self.arp, "cache/search/rebuild.lock")?)?;
        turn.lock()?;
        match read(false) {
            Err(error) if damaged(&error) => read(true),
            other => other,
        }
    }

    /// The hash of every file the document in `dir` is made from: its own,
    /// its original and region images, and the configuration (`config_hash`).
    pub(super) fn document_stamp(
        &self,
        dir: &Path,
        config_hash: &str,
        buffer: &mut [u8],
    ) -> Result<String> {
        Ok(self.search_stamp(dir, config_hash, None, buffer)?.files)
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
    /// [`Self::search_index_current`]), or makes it anew (`rebuild`), giving
    /// what the refresh did.
    fn refresh_stale_search_index(&self, rebuild: bool) -> Result<Option<SearchRefreshResult>> {
        if !rebuild && self.search_index_current()? {
            return Ok(None);
        }
        Ok(Some(self.refreshed_index(rebuild)?))
    }

    /// Each font color, theme color, font name, size and emphasis of the text
    /// indexed in `scope` (every document for none), with the hits a search
    /// filtering by it alone returns and the cells in it. The index is
    /// refreshed first when it is stale, as for a search.
    pub fn search_formats(&self, scope: Option<&str>) -> Result<FormatInventory> {
        let scope = self.adopted_scope(scope)?;
        self.with_sound_index(|rebuild| self.inventory(scope.as_deref(), rebuild))
    }

    fn inventory(&self, scope: Option<&str>, rebuild: bool) -> Result<FormatInventory> {
        let refreshed = self.refresh_stale_search_index(rebuild)?;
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
                "SELECT p.id,v.counts FROM passages p JOIN format_values v ON v.id=p.format_values WHERE {}",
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
                .filter(|failure| {
                    within(
                        failure["document_id"].as_str().unwrap_or(""),
                        scope.unwrap_or(""),
                    )
                })
                .collect(),
            indexed_documents,
            indexed_at_unix,
            refreshed: refreshed.map(|r| r.refreshed_documents),
        })
    }

    /// Reconcile canonical files with the disposable index, reading every
    /// byte of them; with `rebuild`, or where it is damaged, make it anew.
    pub fn refresh_search_index(&self, rebuild: bool) -> Result<SearchRefreshResult> {
        if rebuild {
            return self.refreshed_index(true);
        }
        self.with_sound_index(|rebuild| self.refreshed_index(rebuild))
    }

    fn refreshed_index(&self, rebuild: bool) -> Result<SearchRefreshResult> {
        let options = SearchOptions {
            limit: Some(0),
            ..Default::default()
        };
        let result = self.search_many_internal(&["index"], &options, true, rebuild)?;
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
        options: &SearchOptions<'_>,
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
        let checking = Instant::now();
        let auto = if refresh {
            None
        } else {
            self.refresh_stale_search_index(rebuild)?
        };
        let refreshing = auto.as_ref().map_or_default(|_| checking.elapsed());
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
            crate::data::remove_held_file(&path, "make the search index anew")?;
            remove_empty_directories(path.parent().unwrap(), &self.arp);
        }
        if refresh {
            fs::create_dir_all(path.parent().unwrap())?;
        }
        crate::data::ensure_not_held(&path, "open the search index")?;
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
        if !refresh {
            // What a search with the help of folders finds is kept for the
            // one query ([`assist`]); in a file it took as long again.
            db.execute_batch("PRAGMA temp_store=MEMORY;")?;
        }
        db.create_scalar_function(
            "holds",
            2,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |context| {
                let text = context.get_raw(0).as_str()?;
                let keys = context.get_raw(1).as_str()?;
                Ok(holds(text, keys))
            },
        )?;
        let bodies = Bodies::default();
        bodies.register(&db)?;
        db.busy_timeout(if refresh {
            std::time::Duration::from_secs(REFRESH_WAIT)
        } else {
            std::time::Duration::from_secs(5)
        })?;
        let signature = signature();
        if refresh {
            // The page size applies to a new index file, and to an older one
            // when the VACUUM below rebuilds it for a new signature.
            db.execute_batch(&format!(
                "PRAGMA page_size={PAGE_SIZE}; PRAGMA journal_mode=DELETE; PRAGMA cache_size=-8192; PRAGMA temp_store=FILE;",
            ))?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let saved: Option<String> = tx
                .query_row("SELECT signature FROM metadata", [], |r| r.get(0))
                .optional()
                .unwrap_or(None);
            if saved.as_deref() != Some(&signature) {
                // Every table goes, those another version made too: the
                // virtual tables first, which take their own tables with them.
                for virtual_table in [true, false] {
                    let names = tx
                        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND (sql LIKE 'CREATE VIRTUAL%')=?1")?
                        .query_map([virtual_table], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    for name in names {
                        tx.execute_batch(&format!(
                            "DROP TABLE IF EXISTS \"{}\"",
                            name.replace('"', "\"\"")
                        ))?;
                    }
                }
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
        timings.setup = started.elapsed().saturating_sub(refreshing);
        let integrity_started = Instant::now();
        let mut embedding_time = std::time::Duration::ZERO;
        let selected = |id: &str| within(id, options.document.unwrap_or(""));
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
                // Whether a document left the index or was indexed again.
                let mut changed = false;
                // Whether a document may be read at the next search that could
                // not be now.
                let mut again = false;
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
                        changed = true;
                    }
                }
                let mut failed = vec![];
                let mut refreshed = 0;
                let mut known_formats: HashMap<String, i64> = HashMap::default();
                let mut known_titles: HashMap<String, i64> = HashMap::default();
                let mut known_contexts: HashMap<String, i64> = HashMap::default();
                let mut known_folders: HashMap<String, i64> = HashMap::default();
                let mut known_values: HashMap<String, i64> = HashMap::default();
                let mut known_sets: HashMap<String, i64> = HashMap::default();
                let mut named = Named::default();
                // The passages under the same heading and headers of a
                // document are a group, numbered through the index.
                let mut next_group: i64 =
                    tx.query_row("SELECT coalesce(max(id),0)+1 FROM groups", [], |r| r.get(0))?;
                let mut next_block: i64 =
                    tx.query_row("SELECT coalesce(max(id),0)+1 FROM blocks", [], |r| r.get(0))?;
                let mut added = bodies::Writer::new(&tx)?;
                let mut stamps = BTreeMap::new();
                // With the model at hand, each passage is given its vector.
                let embedded = !embedding::identity().is_empty();
                // BM25 uses corpus-wide frequencies. Refresh the same complete corpus for
                // every scope so ranking never depends on which folder was searched first.
                let checked: Vec<(&String, Result<stamp::Stamp>)> = ids
                    .iter()
                    .zip(self.search_stamps(&ids, &base, &config_hash, &cached)?)
                    .collect();
                // A changed document of the same content and name as one
                // indexed before it takes that one's passages and is not
                // read: one left as it was, or one written before it in this
                // refresh. Of 305 real workbooks, 149 were copies of others.
                let indexed: HashMap<String, String> = tx
                    .prepare("SELECT id,content FROM documents")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                let unchanged = |id: &String, stamp: &stamp::Stamp| {
                    cached.get(id).map(|(files, _)| files) == Some(&stamp.files)
                };
                let mut given: BTreeSet<&String> = checked
                    .iter()
                    .filter_map(|(id, checked)| {
                        let stamp = checked.as_ref().ok()?;
                        unchanged(id, stamp).then(|| indexed.get(*id)).flatten()
                    })
                    .collect();
                let keys: Vec<Option<String>> = checked
                    .iter()
                    .map(|(id, checked)| {
                        checked
                            .as_ref()
                            .ok()
                            .filter(|stamp| !unchanged(id, stamp))
                            .map(|stamp| content_key(&stamp.content, id))
                    })
                    .collect();
                let mut planned = Vec::with_capacity(checked.len());
                for ((id, checked), key) in checked.iter().zip(&keys) {
                    let copied = key.as_ref().is_some_and(|key| !given.insert(key));
                    planned.push((*id, checked, copied));
                }
                // A changed document is read and made into passages on a
                // thread of its own, and written on this one in the order of
                // the documents, so that the index numbers its rows as one
                // thread would. Reading took nine tenths of a refresh of
                // real workbooks (305 documents, 2 minutes). A thread reads
                // at most two documents ahead of the one written: a large
                // workbook read takes hundreds of MB.
                let workers = std::thread::available_parallelism()
                    .map_or(1, usize::from)
                    .min(MOST_READERS);
                prepare::in_order_taken(
                    &planned,
                    workers,
                    workers * 2,
                    |(id, checked, copied)| -> Option<Result<Made>> {
                        // IDs were enumerated from actual directory entries. Do not repeat
                        // the sibling-name scan used when accepting a user-supplied ID.
                        let stamp = checked.as_ref().ok()?;
                        if unchanged(id, stamp) {
                            return None;
                        }
                        // Revalidate paths before reading a changed document for indexing.
                        Some(under(&base, id).and_then(|dir| {
                            if *copied {
                                self.placed(&dir, &config_hash, &stamp.files)
                                    .map(Made::Placed)
                            } else {
                                self.prepare(id, &dir, &config_hash, &stamp.files, embedded)
                                    .map(Made::Read)
                            }
                        }))
                    },
                    |index, made| {
                        let (id, checked, _) = &planned[index];
                        let result = (|| -> Result<()> {
                            let stamp = checked.as_ref().map_err(|error| {
                                again |= unreadable_now(error);
                                anyhow::anyhow!(reason(error))
                            })?;
                            if let Some(made) = made {
                                let made = made?;
                                let _timer = Timer::new(&mut timings.index_update);
                                delete_document(&tx, id)?;
                                changed = true;
                                let key = keys[index].as_deref().unwrap_or_default();
                                let made = match made {
                                    // The document that was to give the
                                    // passages failed: this one is read.
                                    Made::Placed(state) => match tx
                                        .query_row(
                                            "SELECT number FROM documents WHERE content=?1 ORDER BY number LIMIT 1",
                                            [key],
                                            |r| r.get(0),
                                        )
                                        .optional()?
                                    {
                                        Some(source) => Made::Copied { source, state },
                                        None => Made::Read(self.prepare(
                                            id,
                                            &under(&base, id)?,
                                            &config_hash,
                                            &stamp.files,
                                            embedded,
                                        )?),
                                    },
                                    made => made,
                                };
                                // The passages name the document by its number,
                                // so its row comes first; what is known of it
                                // only once it is indexed is set below.
                                let folder = match id.rsplit_once('/') {
                                    Some((path, _)) => {
                                        let (folder, new) = interned(
                                            &tx,
                                            &mut known_folders,
                                            "folders",
                                            "path",
                                            path,
                                        )?;
                                        if new {
                                            let names = normalize(&path.replace('/', " "));
                                            store_name(&tx, "paths", "title", folder, &names)?;
                                        }
                                        Some(folder)
                                    }
                                    None => None,
                                };
                                tx.execute(
                                    "INSERT INTO documents(id,folder,fingerprint,state,refs,source,content) VALUES (?1,?2,'','','',?3,'')",
                                    params![id, folder, stamp.references.source],
                                )?;
                                let document = tx.last_insert_rowid();
                                let state = match made {
                                    Made::Copied { source, state } => {
                                        copy_passages(
                                            &tx,
                                            source,
                                            document,
                                            folder,
                                            &mut next_group,
                                            &mut named,
                                        )?;
                                        state
                                    }
                                    Made::Placed(_) => {
                                        unreachable!("a placed document is copied or read above")
                                    }
                                    Made::Read(prepared) => {
                                        // The ID of each format of the document, by its place.
                                        let formats = prepared
                                            .formats
                                            .iter()
                                            .map(|format| {
                                                Ok(interned(
                                                    &tx,
                                                    &mut known_formats,
                                                    "formats",
                                                    "format",
                                                    format,
                                                )?
                                                .0)
                                            })
                                            .collect::<Result<Vec<i64>>>()?;
                                        // Each group: its ID, first passage and
                                        // number of passages.
                                        let mut groups: HashMap<(i64, i64), (i64, i64, i64)> =
                                            HashMap::default();
                                        // What the model is yet to read: the row of each
                                        // vector and the text it is of.
                                        let mut unread: Vec<(i64, &str)> = vec![];
                                        for passage in &prepared.passages {
                                            // The heading and the headers are indexed
                                            // once for all the passages under them.
                                            let (heading, new) = interned(
                                                &tx,
                                                &mut known_titles,
                                                "titles",
                                                "title",
                                                &passage.title,
                                            )?;
                                            if new {
                                                store_name(
                                                    &tx,
                                                    "headings",
                                                    "title",
                                                    heading,
                                                    &passage.title,
                                                )?;
                                            }
                                            let (headings, new) = interned(
                                                &tx,
                                                &mut known_contexts,
                                                "contexts",
                                                "context",
                                                &passage.context,
                                            )?;
                                            if new {
                                                store_name(
                                                    &tx,
                                                    "headers",
                                                    "context",
                                                    headings,
                                                    &passage.context,
                                                )?;
                                            }
                                            let group = groups
                                                .entry((heading, headings))
                                                .or_insert_with(|| {
                                                    next_group += 1;
                                                    (next_group - 1, 0, 0)
                                                });
                                            let heading_group = group.0;
                                            // A text another passage holds is indexed already.
                                            let body = added.id(
                                                &tx,
                                                &passage.digest,
                                                &passage.body,
                                                &passage.identifiers,
                                            )?;
                                            let held: Option<i64> = tx
                                                .prepare_cached(
                                                    "SELECT id FROM texts WHERE body=?1 AND title=?2 AND context=?3",
                                                )?
                                                .query_row([body, heading, headings], |r| r.get(0))
                                                .optional()?;
                                            let text = match held {
                                                Some(text) => {
                                                    // Its row names the folders that hold
                                                    // it: another one is added at the end.
                                                    named.held_in(&tx, text, folder)?;
                                                    text
                                                }
                                                None => {
                                                    tx.prepare_cached("INSERT INTO texts(title,body,context) VALUES (?1,?2,?3)")?
                                                .execute([heading, body, headings])?;
                                                    let text = tx.last_insert_rowid();
                                                    // Its row of the index is written at the end,
                                                    // when the folders that hold it are known.
                                                    named.fresh.insert(text);
                                                    text
                                                }
                                            };
                                            // So is a vector of what the model read before.
                                            let vector = match &passage.read {
                                                Some((read, digest)) => {
                                                    let held: Option<i64> = tx
                                                .prepare_cached(
                                                    "SELECT id FROM vectors WHERE digest=?1",
                                                )?
                                                .query_row([&digest[..]], |r| r.get(0))
                                                .optional()?;
                                                    Some(match held {
                                                        Some(vector) => vector,
                                                        None => {
                                                            tx.prepare_cached("INSERT INTO vectors(digest,vector) VALUES (?1,x'')")?
                                                        .execute([&digest[..]])?;
                                                            let vector = tx.last_insert_rowid();
                                                            unread.push((vector, read));
                                                            vector
                                                        }
                                                    })
                                                }
                                                None => None,
                                            };
                                            let values = match &passage.values {
                                                Some(values) => Some(
                                                    interned(
                                                        &tx,
                                                        &mut known_values,
                                                        "format_values",
                                                        "counts",
                                                        values,
                                                    )?
                                                    .0,
                                                ),
                                                None => None,
                                            };
                                            let mut within: Vec<i64> = passage
                                                .formats
                                                .iter()
                                                .map(|place| formats[*place])
                                                .collect();
                                            within.sort_unstable();
                                            let within = if within.is_empty() {
                                                None
                                            } else {
                                                Some(
                                                    interned(
                                                        &tx,
                                                        &mut known_sets,
                                                        "format_sets",
                                                        "formats",
                                                        &serde_json::to_string(&within)?,
                                                    )?
                                                    .0,
                                                )
                                            };
                                            // Prepared once for every passage.
                                            tx.prepare_cached("INSERT INTO passages(document,text,vector,block,slot,repetition_group,heading_group,format_set,format_values) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)")?
                                        .execute(params![
                                            document,
                                            text,
                                            vector,
                                            next_block + i64::try_from(passage.block)?,
                                            passage.slot,
                                            passage.repetition_group,
                                            heading_group,
                                            within,
                                            values
                                        ])?;
                                            let passage_id = tx.last_insert_rowid();
                                            if group.2 == 0 {
                                                group.1 = passage_id;
                                            }
                                            group.2 += 1;
                                        }
                                        // The blocks name the formats of their passages
                                        // by their places in the document's.
                                        let formats = serde_json::to_string(&formats)?;
                                        for packed in &prepared.blocks {
                                            tx.prepare_cached(
                                        "INSERT INTO blocks(id,passages,formats) VALUES (?1,?2,?3)",
                                    )?
                                    .execute(params![next_block, packed, formats])?;
                                            next_block += 1;
                                        }
                                        for ((heading, headings), (group, first, passages)) in
                                            groups
                                        {
                                            tx.prepare_cached("INSERT INTO groups(id,document,title,context,first,passages) VALUES (?1,?2,?3,?4,?5,?6)")?
                                        .execute(params![group, document, heading, headings, first, passages])?;
                                        }
                                        if !unread.is_empty() {
                                            let started = Instant::now();
                                            let (rows, texts): (Vec<i64>, Vec<String>) = unread
                                                .into_iter()
                                                .map(|(row, text)| (row, text.to_owned()))
                                                .unzip();
                                            let vectors = embedding::passages(&texts)?;
                                            embedding_time += started.elapsed();
                                            for (row, vector) in rows.into_iter().zip(vectors) {
                                                tx.prepare_cached(
                                                    "UPDATE vectors SET vector=?2 WHERE id=?1",
                                                )?
                                                .execute(params![row, vector])?;
                                            }
                                        }
                                        prepared.state
                                    }
                                };
                                tx.execute(
                                    "UPDATE documents SET fingerprint=?2,state=?3,refs=?4,content=?5 WHERE number=?1",
                                    params![
                                        document,
                                        stamp.files,
                                        state.to_string(),
                                        serde_json::to_string(&stamp.references)?,
                                        key
                                    ],
                                )?;
                                refreshed += 1;
                            }
                            stamps.insert((*id).clone(), stamp.files.clone());
                            Ok(())
                        })();
                        if let Err(error) = result {
                            // The index failed, not the document.
                            if damaged(&error) {
                                return Err(error);
                            }
                            again |= unreadable_now(&error);
                            // Never return old cached hits for a now-invalid document.
                            let _timer = Timer::new(&mut timings.index_update);
                            delete_document(&tx, id)?;
                            // Nor leave a vector unmade for a later document
                            // to take as made.
                            tx.execute("DELETE FROM vectors WHERE length(vector)=0", [])?;
                            changed = true;
                            failed.push(json!({"document_id":id,"reason":reason(&error)}));
                        }
                        Ok(())
                    },
                )?;
                {
                    // Formats no passage is in any more go, so that the table
                    // keeps the formats of the documents, not of their history.
                    let _timer = Timer::new(&mut timings.index_update);
                    tx.execute_batch(
                        "DELETE FROM format_sets WHERE id NOT IN (SELECT format_set FROM passages WHERE format_set IS NOT NULL);
                         DELETE FROM formats WHERE id NOT IN (SELECT f.value FROM format_sets s, json_each(s.formats) f);",
                    )?;
                    added.store(&tx)?;
                    if changed {
                        delete_unheld(&tx)?;
                    }
                    store_terms_of(&tx, &bodies, &named.fresh)?;
                    store_names_of(&tx, &named.again)?;
                }
                let indexed_at_unix = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_secs();
                let corpus_revision = hash(&encoded(
                    &json!({"index":signature,"documents":stamps,"failed":failed}),
                ));
                // No listing equals an empty one: the next search refreshes
                // again, as no file tells that the document can be read.
                let files = if again {
                    String::new()
                } else {
                    self.search_files(listing, &indexed_images(&tx)?)?
                };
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
        // The vectors were made while the index was updated.
        timings.embedding = embedding_time;
        timings.integrity = integrity_started
            .elapsed()
            .saturating_sub(timings.index_update);
        timings.index_update = timings.index_update.saturating_sub(embedding_time) + refreshing;
        // The formats the filter keeps; the formats table holds few rows.
        let formats = if options.format.is_empty() {
            None
        } else {
            let started = Instant::now();
            let mut wanted = BTreeMap::new();
            let mut statement = tx.prepare("SELECT id,format FROM formats")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let format: Value =
                    serde_json::from_str(&row.get::<_, String>(1)?).context(INVALID)?;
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
        let mut blocks = Blocks::new(&tx);
        let mut finder = Finder::new(bodies);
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
                    near: results[index].near.clone(),
                    similar: results[index].similar.clone(),
                });
                continue;
            }
            let sql_started = Instant::now();
            let mut values: Vec<rusqlite::types::Value> = match &query {
                Some(query) => vec![
                    scope.to_owned().into(),
                    format_ids.clone().into(),
                    query.identifier.clone().into(),
                    query.normalized.clone().into(),
                    query.phrase_key.clone().into(),
                ],
                None => vec![format_ids.clone().into(), scope.to_owned().into()],
            };
            let counted = if query.is_some() { 5 } else { 2 };
            // Whether names hold some of the query's terms.
            let assisted = match &query {
                Some(query) => assist(&tx, &mut finder, query)?,
                None => Assist::No,
            };
            let mut hits: Vec<(Ranked, (i64, usize), i64)> = vec![];
            let total = if options.offset == 0 {
                // The first page ranks with its passages, keeping only the
                // hits it shows.
                let (sql, count, _) = ranking_sql(query.is_some(), true, assisted);
                values.push(options.limit.map_or(-1, |limit| limit as i64).into());
                let mut statement = tx.prepare(&sql)?;
                let mut rows = statement.query(rusqlite::params_from_iter(&values))?;
                let mut total = None;
                while let Some(row) = rows.next()? {
                    total.get_or_insert(row.get::<_, usize>(8)?);
                    hits.push((
                        Ranked::read(row)?,
                        (row.get(9)?, row.get(10)?),
                        row.get(11)?,
                    ));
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
                            let (sql, _, _) = ranking_sql(query.is_some(), false, assisted);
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
                    .prepare("SELECT id,block,slot,document FROM passages WHERE id IN (SELECT value FROM json_each(?1))")?
                    .query_map([serde_json::to_string(&ids)?], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            ((r.get::<_, i64>(1)?, r.get::<_, usize>(2)?), r.get::<_, i64>(3)?),
                        ))
                    })?
                    .collect::<rusqlite::Result<HashMap<_, _>>>()?;
                for hit in page {
                    let (place, state) = passages.remove(&hit.id).context(
                        "saved search ranking names a passage the index lacks; search again",
                    )?;
                    hits.push((hit, place, state));
                }
                total
            };
            // Nothing holds the whole query: look for its parts apart.
            let mut near_hits = vec![];
            let mut near_parts = vec![];
            if let Some(query) = query.as_ref().filter(|_| total == 0 && options.offset == 0) {
                // The passages shown hold a part in their text; a part
                // names alone hold is counted.
                let (sql, _, _) = ranking_sql(true, true, Assist::No);
                let mut found = vec![];
                for part in query.parts() {
                    let part_query = Query::new(&part, &dictionary)?;
                    let (_, _, held) =
                        ranking_sql(true, true, assist(&tx, &mut finder, &part_query)?);
                    let hits: usize = tx.query_row(
                        &held,
                        rusqlite::params![
                            scope,
                            format_ids,
                            part_query.identifier,
                            part_query.normalized,
                            part_query.phrase_key
                        ],
                        |r| r.get(0),
                    )?;
                    near_parts.push((part, hits));
                    if hits > 0 {
                        found.push(part_query);
                    }
                }
                if !found.is_empty() {
                    // The texts that hold one of the parts whole.
                    tx.execute("DELETE FROM temp.found_rows", [])?;
                    let mut held = vec![];
                    for part in &found {
                        held.push(finder.whole(&tx, part)?);
                    }
                    let mut weighed = Weighed::default();
                    for part in &found {
                        weighed.whole(part);
                    }
                    finder.write(&tx, &weighed, &found::any(held), &[])?;
                    let mut statement = tx.prepare(&sql)?;
                    let mut rows = statement.query(rusqlite::params![
                        scope,
                        format_ids,
                        query.identifier,
                        query.normalized,
                        "",
                        NEAR_ITEMS
                    ])?;
                    while let Some(row) = rows.next()? {
                        near_hits.push((
                            Ranked::read(row)?,
                            (row.get(9)?, row.get(10)?),
                            row.get(11)?,
                        ));
                    }
                }
            }
            timings.sql += sql_started.elapsed();
            // Nothing holds the query: the passages that say most nearly
            // what it says, where the model is at hand.
            let mut similar_hits = vec![];
            if query.is_some()
                && total == 0
                && options.offset == 0
                && !embedding::identity().is_empty()
            {
                let started = Instant::now();
                let asked = embedding::query(text)?;
                timings.embedding += started.elapsed();
                let started = Instant::now();
                // How alike each vector is; the passages that share one
                // are as alike.
                let mut likeness: HashMap<i64, f32> = HashMap::default();
                let mut statement = tx.prepare("SELECT id,vector FROM vectors")?;
                let mut rows = statement.query([])?;
                while let Some(row) = rows.next()? {
                    let vector = row.get_ref(1)?.as_blob()?;
                    if vector.len() == embedding::WIDTH {
                        likeness.insert(row.get(0)?, embedding::similarity(&asked, vector));
                    }
                }
                drop(rows);
                drop(statement);
                // The most alike of each text a document repeats.
                let mut alike: HashMap<(i64, i64), (f32, i64)> = HashMap::default();
                let mut statement = tx.prepare(&format!(
                    "SELECT p.id,p.vector,p.document,p.repetition_group FROM passages p WHERE p.vector IS NOT NULL AND {} AND (?2 IS NULL OR {})",
                    in_scope("?1"),
                    in_formats("p", "?2")
                ))?;
                let mut rows = statement.query(rusqlite::params![scope, format_ids])?;
                while let Some(row) = rows.next()? {
                    let id: i64 = row.get(0)?;
                    let Some(&similarity) = likeness.get(&row.get(1)?) else {
                        continue;
                    };
                    let held = alike
                        .entry((row.get(2)?, row.get(3)?))
                        .or_insert((similarity, id));
                    if similarity > held.0 {
                        *held = (similarity, id);
                    }
                }
                drop(rows);
                drop(statement);
                let mut alike: Vec<(f32, i64)> = alike.into_values().collect();
                alike.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
                alike.truncate(SIMILAR_ITEMS);
                for (similarity, id) in alike {
                    let (block, slot, document): (i64, usize, i64) = tx.query_row(
                        "SELECT block,slot,document FROM passages WHERE id=?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )?;
                    similar_hits.push((id, similarity, (block, slot), document));
                }
                timings.sql += started.elapsed();
            }
            let response_started = Instant::now();
            let mut items = Vec::with_capacity(hits.len());
            let near_start = hits.len();
            hits.extend(near_hits);
            let shown = |item: &mut Value| -> Result<()> {
                mark_formats(item, formats.as_ref());
                // The file the document shares with those of originals with
                // the same content.
                item["extraction_path"] = json!(format!(
                    ".arp/{}/{}.json",
                    crate::extraction::STORE,
                    string(&item["extraction_sha256"])?
                ));
                Ok(())
            };
            let similar = if similar_hits.is_empty() {
                None
            } else {
                let mut similar_items = Vec::with_capacity(similar_hits.len());
                // A passage that also holds a part of the query is shown
                // once, here.
                let ids: Vec<i64> = similar_hits.iter().map(|hit| hit.0).collect();
                let mut at = 0;
                hits.retain(|(hit, _, _)| {
                    at += 1;
                    at <= near_start || !ids.contains(&hit.id)
                });
                for (_, similarity, (block, slot), document) in similar_hits {
                    let mut item = blocks.passage(block, slot, document)?;
                    item["similarity"] = json!((f64::from(similarity) * 1000.0).round() / 1000.0);
                    shown(&mut item)?;
                    similar_items.push(item);
                }
                Some(Similar {
                    items: similar_items,
                })
            };
            for (hit, (block, slot), document) in hits {
                let mut item = blocks.passage(block, slot, document)?;
                if let Some(score) = hit.score {
                    item["score"] = json!(score);
                    item["match"] = json!({"exact_identifier":hit.exact,"phrase_in_body":hit.phrase,"phrase_in_title":hit.heading});
                    if let Some(group_hits) = hit.group_hits {
                        if hit.folder {
                            item["folder_only"] = json!({"passages":group_hits});
                        } else {
                            item["heading_only"] = json!({"group_hits":group_hits});
                        }
                    }
                }
                shown(&mut item)?;
                items.push(item);
            }
            let near = (!near_parts.is_empty()).then(|| {
                let mut near_items = items.split_off(near_start);
                for item in &mut near_items {
                    let text = item["text"].as_str().unwrap_or_default();
                    item["near"] = json!({"parts": near_parts
                        .iter()
                        .filter(|(part, _)| holds_part(text, part))
                        .map(|(part, _)| part)
                        .collect::<Vec<_>>()});
                }
                Near {
                    parts: near_parts,
                    items: near_items,
                }
            });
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
                near,
                similar,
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
    fn digests_tell_how_parts_are_split() {
        assert_eq!(digest(&["ab", "c"]), digest(&["ab", "c"]));
        assert_ne!(digest(&["ab", "c"]), digest(&["a", "bc"]));
        assert_ne!(digest(&["ab", ""]), digest(&["", "ab"]));
    }
}
