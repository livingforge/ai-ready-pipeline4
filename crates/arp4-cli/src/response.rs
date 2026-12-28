//! Agent-facing presentation only. Persisted evidence never passes through here.
use foldhash::HashMap;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

pub const MAX_RESPONSE_BYTES: usize = 16 * 1024;
/// The items of a page unless --limit gives another number.
pub const DEFAULT_ITEMS: u32 = 20;
/// The most items a page takes.
pub const MOST_ITEMS: u32 = 100;
const ITEM_BYTES: usize = 2048;
/// The most bytes of the message of an error that is a text alone.
const MESSAGE_BYTES: usize = 1024;
const PAGE_BYTES: usize = 12 * 1024;

#[derive(clap::Args, Default)]
pub struct Output {
    /// Return every detail, unpaged (spec workflow pages instead).
    #[arg(long, global = true, conflicts_with_all = ["limit", "offset"])]
    pub full: bool,
    /// Items per page: 20 by default (a reading's page holds as many as
    /// fit), at most 100.
    #[arg(long, global = true, value_parser = page_limit)]
    pub limit: Option<u32>,
    /// Zero-based offset of the page: page.next_offset of the page before.
    #[arg(long, global = true)]
    pub offset: Option<usize>,
    /// Options the command took without effect, reported with each response.
    #[arg(skip)]
    pub ignored: Vec<Value>,
}

/// A page's limit: a whole number from 1, read as 100 above it, as a page
/// holds at most 100 items.
fn page_limit(text: &str) -> Result<u32, String> {
    match text.parse::<u64>() {
        Ok(0) | Err(_) => Err(format!("{text} is not a whole number of items from 1")),
        Ok(limit) => Ok(limit.min(u64::from(MOST_ITEMS)) as u32),
    }
}

/// The length of the JSON of `value`, counted without writing it out.
pub fn bytes(value: &Value) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).expect("JSON value");
    count.0
}

/// The lengths of a query's hits and their sum.
type Hits = (Vec<usize>, usize);

/// The length of the JSON of a search batch by part, kept up to date as its
/// hits are dropped. An array or object is 2 bytes of brackets, its members
/// and a comma between each two.
struct BatchSizes {
    /// The batch with its queries, and any tables it lists, emptied.
    rest: usize,
    /// The length of each query, and of each of its hits with their sum
    /// when it has a list.
    queries: Vec<(usize, Option<Hits>)>,
    query_total: usize,
    /// The queries with hits by the length of their hit list, then position.
    by_hits: std::collections::BTreeSet<(usize, usize)>,
    /// The total length and number of the listed tables' entries.
    tables: Option<(usize, usize)>,
    /// How many hits refer to each table.
    refers: HashMap<String, usize>,
}

fn joined(total: usize, count: usize) -> usize {
    2 + total + count.saturating_sub(1)
}

fn entry(key: &str, value: &Value) -> usize {
    bytes(&Value::String(key.to_owned())) + 1 + bytes(value)
}

impl BatchSizes {
    fn new(value: &mut Value) -> Self {
        // A batch without tables gets them as null once a hit is dropped, as
        // looking them up inserts them; a batch that cannot fit is not kept.
        if value.get("tables").is_none() {
            value["tables"] = Value::Null;
        }
        let queries = std::mem::replace(&mut value["queries"], json!([]));
        let listed = value
            .get("tables")
            .is_some_and(Value::is_object)
            .then(|| std::mem::replace(&mut value["tables"], json!({})));
        let rest = bytes(value);
        value["queries"] = queries;
        let tables = listed.map(|listed| {
            let entries = listed.as_object().unwrap();
            let total = entries.iter().map(|(key, value)| entry(key, value)).sum();
            let count = entries.len();
            value["tables"] = listed;
            (total, count)
        });
        let mut sizes = Self {
            rest,
            queries: Vec::new(),
            query_total: 0,
            by_hits: Default::default(),
            tables,
            refers: HashMap::default(),
        };
        for (index, query) in value["queries"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let hits = query["items"].as_array().map(|items| {
                for item in items {
                    if let Some(table) = item["table_ref"].as_str() {
                        *sizes.refers.entry(table.to_owned()).or_default() += 1;
                    }
                }
                let hits: Vec<usize> = items.iter().map(bytes).collect();
                let sum = hits.iter().sum();
                (hits, sum)
            });
            let length = match &hits {
                Some((hits, sum)) => Self::without_hits(query) + joined(*sum, hits.len()),
                None => bytes(query),
            };
            if let Some((hits, sum)) = &hits
                && !hits.is_empty()
            {
                sizes.by_hits.insert((joined(*sum, hits.len()), index));
            }
            sizes.query_total += length;
            sizes.queries.push((length, hits));
        }
        sizes
    }
    /// The length of a query with a hit list, less that of the list.
    fn without_hits(query: &mut Value) -> usize {
        let items = std::mem::replace(&mut query["items"], json!([]));
        let length = bytes(query) - 2;
        query["items"] = items;
        length
    }
    /// The query whose hits are longest, the last of those as long.
    fn largest(&self) -> Option<usize> {
        self.by_hits.last().map(|&(_, index)| index)
    }
    /// `query`, at `index`, without its last hit and with its page updated.
    fn shortened(&mut self, query: &mut Value, index: usize) {
        let without = Self::without_hits(query);
        let (length, hits) = &mut self.queries[index];
        let (hits, sum) = hits.as_mut().unwrap();
        self.by_hits.remove(&(joined(*sum, hits.len()), index));
        *sum -= hits.pop().unwrap();
        let listed = joined(*sum, hits.len());
        if !hits.is_empty() {
            self.by_hits.insert((listed, index));
        }
        self.query_total = self.query_total - *length + without + listed;
        *length = without + listed;
    }
    /// Count one hit fewer referring to `table`; true when none is left.
    fn unrefer(&mut self, table: &str) -> bool {
        let count = self.refers.get_mut(table).unwrap();
        *count -= 1;
        *count == 0
    }
    fn referenced(&self, table: &str) -> bool {
        self.refers.get(table).is_some_and(|count| *count > 0)
    }
    /// The listed table `key` taken out.
    fn unlist(&mut self, key: &str, value: &Value) {
        let (total, count) = self.tables.as_mut().unwrap();
        *total -= entry(key, value);
        *count -= 1;
    }
    fn total(&self) -> usize {
        let queries = joined(self.query_total, self.queries.len()) - 2;
        let tables = self
            .tables
            .map_or(0, |(total, count)| joined(total, count) - 2);
        self.rest + queries + tables
    }
}

// Never shorten a value in place: missing data must be visibly distinguishable
// from a genuine short string, empty array, null, or object in the source.
fn bounded(mut value: Value, budget: usize) -> Value {
    if bytes(&value) <= budget {
        return value;
    }
    let original_bytes = bytes(&value);
    if !value.is_object() {
        return json!({"omitted":true,"bytes":original_bytes});
    }
    let mut omitted = match value.as_object_mut().unwrap().remove("omitted_fields") {
        Some(Value::Array(earlier)) => earlier,
        _ => Vec::new(),
    };
    // Each member is measured once: the object is its braces and its
    // members, `"key":value`, with a comma between each two.
    let mut members: Vec<(String, usize)> = value
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), bytes(v)))
        .collect();
    let total = |members: &[(String, usize)]| {
        1 + members.len()
            + members
                .iter()
                .map(|(k, v)| bytes(&json!(k)) + 1 + v)
                .sum::<usize>()
    };
    while total(&members).max(2) > budget.saturating_sub(512) {
        let largest = members
            .iter()
            .enumerate()
            .filter(|(_, (k, _))| !["ok", "state", "summary", "page"].contains(&k.as_str()))
            .max_by_key(|(_, (k, v))| k.len() + v)
            .map(|(at, _)| at);
        let Some(at) = largest else { break };
        let (key, _) = members.remove(at);
        value.as_object_mut().unwrap().remove(&key);
        omitted.push(json!(key));
    }
    value["omitted_fields"] = json!(omitted);
    if bytes(&value) > budget {
        return json!({"ok":value.get("ok"),"omitted":true,"bytes":original_bytes});
    }
    value
}

const TABLE_BYTES: usize = 4096;

/// Remove the fields named by `steps` in order, as far as needed to fit
/// `budget`, naming each removed one in `omitted_fields`.
fn shed(mut value: Value, steps: &[&'static str], budget: usize) -> Value {
    let mut omitted = Vec::new();
    for step in steps {
        if bytes(&value) <= budget {
            break;
        }
        let mut removed = false;
        match step.split_once("[].") {
            Some((list, field)) => {
                for entry in value[list].as_array_mut().into_iter().flatten() {
                    if let Some(entry) = entry.as_object_mut() {
                        removed |= entry.remove(field).is_some();
                    }
                }
            }
            None => {
                if let Some(object) = value.as_object_mut() {
                    removed = object.remove(*step).is_some();
                }
            }
        }
        if removed {
            omitted.push(*step);
            value["omitted_fields"] = json!(omitted);
        }
    }
    value
}

/// Fit one search hit, shedding what its pointers can recover before the
/// values and the row headers. A table row's table, listed once per
/// response, is fitted on its own and keeps its column headers last.
pub fn fit_search_item(mut item: Value) -> Value {
    // Room for the `index` that `Output::page` adds to a shortened item.
    const INDEX_BYTES: usize = 32;
    let table = item
        .as_object_mut()
        .and_then(|object| object.remove("table"));
    // Listed once per response, like the table; a table row's is its table's.
    let document = item
        .as_object_mut()
        .and_then(|object| object.remove("document"));
    let table_document = table
        .as_ref()
        .and_then(|table| table.get("document"))
        .cloned();
    let mut item = shed(
        item,
        &[
            "sources[].position",
            "below",
            "text",
            "sources",
            "formulas",
            "values",
            "row_context",
        ],
        ITEM_BYTES - INDEX_BYTES,
    );
    if let Some(mut table) = table {
        if let Some(table) = table.as_object_mut() {
            table.remove("document");
        }
        let mut table = shed(table, &["within", "headings", "columns"], TABLE_BYTES);
        if let Some(document) = table_document {
            table["document"] = document;
        }
        item["table"] = table;
    }
    if let Some(document) = document {
        item["document"] = document;
    }
    item
}

/// Documents and tables listed once per search response. A hit names its
/// document by a short reference under `document`; rows of the same table
/// under the same headers name the table, which names their document, by
/// `table_ref` instead of repeating it.
#[derive(Default)]
pub struct SearchTables {
    ids: HashMap<String, String>,
    listed: Map<String, Value>,
    /// The reference of each listed document by its ID.
    document_refs: HashMap<String, String>,
    documents: Map<String, Value>,
}

/// What a hit first lists, once the hit is kept on the page.
#[derive(Default)]
struct NewListed {
    /// A document by its ID, with its reference and entry.
    document: Option<(String, String, Value)>,
    table: Option<NewTable>,
}

/// A table first seen on a hit.
struct NewTable {
    key: String,
    id: String,
    table: Value,
}

impl NewListed {
    /// The length the listing adds to the response.
    fn bytes(&self) -> usize {
        let document = self
            .document
            .as_ref()
            .map_or(0, |(_, reference, document)| entry(reference, document) + 1);
        let table = self
            .table
            .as_ref()
            .map_or(0, |new| bytes(&new.table) + new.id.len() + 4);
        document + table
    }
}

impl SearchTables {
    /// The reference of the document entry `document`, which is listed under
    /// it once the hit is kept: `new` takes an entry not listed yet.
    fn refer(&self, document: Value, new: &mut NewListed) -> Value {
        let Some(id) = document["document_id"].as_str().map(str::to_owned) else {
            return document;
        };
        if let Some(reference) = self.document_refs.get(&id) {
            return json!(reference);
        }
        let reference = format!("d{}", self.document_refs.len() + 1);
        new.document = Some((id, reference.clone(), document));
        json!(reference)
    }

    /// Move a hit's document and table out of it, leaving their references.
    /// A hit outside a table gets no table reference.
    fn detach(&self, item: &mut Value) -> NewListed {
        let mut new = NewListed::default();
        let Some(object) = item.as_object_mut() else {
            return new;
        };
        if let Some(document) = object.remove("document") {
            let reference = self.refer(document, &mut new);
            object.insert("document".into(), reference);
        }
        let Some(mut table) = object.remove("table") else {
            return new;
        };
        if let Some(document) = table.as_object_mut().and_then(|t| t.remove("document")) {
            table["document"] = self.refer(document, &mut new);
        }
        let key = table.to_string();
        if let Some(id) = self.ids.get(&key) {
            item["table_ref"] = json!(id);
            return new;
        }
        let id = format!("t{}", self.ids.len() + 1);
        item["table_ref"] = json!(id);
        new.table = Some(NewTable { key, id, table });
        new
    }

    fn add(&mut self, new: NewListed) {
        if let Some((id, reference, document)) = new.document {
            self.document_refs.insert(id, reference.clone());
            self.documents.insert(reference, document);
        }
        if let Some(new) = new.table {
            self.ids.insert(new.key, new.id.clone());
            self.listed.insert(new.id, new.table);
        }
    }

    /// The documents and the tables by reference.
    pub fn into_values(self) -> (Value, Value) {
        (Value::Object(self.documents), Value::Object(self.listed))
    }
}

/// Take the documents no kept hit names out of a fitted search batch.
fn unlist_documents(value: &mut Value) {
    let mut named = foldhash::HashSet::default();
    for item in value["queries"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|query| query["items"].as_array().into_iter().flatten())
    {
        let id = match item["table_ref"].as_str() {
            Some(table) => &value["tables"][table]["document"],
            None => &item["document"],
        };
        if let Some(id) = id.as_str() {
            named.insert(id.to_owned());
        }
    }
    if let Some(documents) = value.get_mut("documents").and_then(Value::as_object_mut) {
        documents.retain(|id, _| named.contains(id));
    }
}

impl Output {
    /// Keep every query visible when a search batch exceeds the response budget.
    /// Drop trailing hits from the largest pages, preserving their pagination.
    pub fn fit_search_batch(&self, mut value: Value) -> Result<Value, Value> {
        if self.full || bytes(&value) + 16 <= MAX_RESPONSE_BYTES {
            return Ok(value);
        }
        value["detail"] = json!(
            "Some hits were omitted to fit the response. Read affected queries separately when items are omitted."
        );
        if !value["queries"].is_array() {
            return Ok(value);
        }
        // The length of the JSON is kept as hits are dropped, rather than
        // written out again for each: only the shortened query and the
        // tables it no longer refers to are measured again.
        let mut sizes = BatchSizes::new(&mut value);
        let mut first = true;
        loop {
            let Some(index) = sizes.largest() else {
                return Err(json!({"error":{"code":"search_response_too_large",
                    "message":"Use fewer or shorter queries to fit the search response."}}));
            };
            let query = &mut value["queries"][index];
            let dropped = query["items"].as_array_mut().unwrap().pop().unwrap();
            let returned = query["items"].as_array().unwrap().len();
            query["page"]["returned"] = json!(returned);
            let offset = query["page"]["offset"].as_u64().unwrap();
            let total = query["page"]["total"].as_u64().unwrap();
            query["page"]["next_offset"] = if returned == 0 {
                query["omitted_fields"] = json!(["items"]);
                Value::Null
            } else if offset + returned as u64 >= total {
                Value::Null
            } else {
                json!(offset + returned as u64)
            };
            sizes.shortened(query, index);
            // The tables no hit refers to any more: at first every unreferenced one.
            let unreferenced = dropped["table_ref"]
                .as_str()
                .filter(|table| sizes.unrefer(table))
                .map(str::to_owned);
            if let Some(listed) = value["tables"].as_object_mut() {
                if first {
                    let gone: Vec<String> = listed
                        .keys()
                        .filter(|id| !sizes.referenced(id))
                        .cloned()
                        .collect();
                    for id in gone {
                        let removed = listed.remove(&id).unwrap();
                        sizes.unlist(&id, &removed);
                    }
                } else if let Some(id) = unreferenced
                    && let Some(removed) = listed.remove(&id)
                {
                    sizes.unlist(&id, &removed);
                }
            }
            first = false;
            if sizes.total() + 16 <= MAX_RESPONSE_BYTES {
                unlist_documents(&mut value);
                return Ok(value);
            }
        }
    }

    pub fn page(&self, items: Vec<Value>) -> Value {
        self.page_with(items, None)
    }

    /// Page search hits, listing each table once in `tables`. A table counts
    /// toward the page budget only on the hit that first lists it.
    pub fn page_search(&self, items: Vec<Value>, tables: &mut SearchTables) -> Value {
        self.page_with(items, Some(tables))
    }

    fn page_with(&self, items: Vec<Value>, tables: Option<&mut SearchTables>) -> Value {
        let limit = self.limit.unwrap_or(DEFAULT_ITEMS) as usize;
        self.page_within(items, tables, (limit, PAGE_BYTES), &mut |_| 0)
    }

    /// A page of the items of a reading: without --limit as many as fit in
    /// `budget` bytes, each counted with the bytes `extra` gives for its
    /// index (the part of the reading it is listed in, the first time the
    /// page lists one). A page holds at least one item.
    pub fn page_reading(
        &self,
        items: Vec<Value>,
        budget: usize,
        extra: &mut dyn FnMut(usize) -> usize,
    ) -> Value {
        let limit = self.limit.map_or(usize::MAX, |limit| limit as usize);
        self.page_within(items, None, (limit, budget), extra)
    }

    fn page_within(
        &self,
        items: Vec<Value>,
        mut tables: Option<&mut SearchTables>,
        (limit, budget): (usize, usize),
        extra: &mut dyn FnMut(usize) -> usize,
    ) -> Value {
        let total = items.len();
        let offset = self.offset.unwrap_or(0).min(total);
        let limit = if self.full { total } else { limit };
        let mut selected = Vec::new();
        let mut used = 0;
        for (index, mut item) in items.into_iter().enumerate().skip(offset).take(limit) {
            let new = tables.as_deref().map(|t| t.detach(&mut item));
            let mut item = if self.full {
                item
            } else {
                bounded(item, ITEM_BYTES)
            };
            if item.get("omitted_fields").is_some() || item.get("omitted").is_some() {
                item["index"] = json!(index);
            }
            let listed = new.as_ref().map_or(0, NewListed::bytes);
            let size = bytes(&item) + 1 + listed + extra(index);
            if !self.full && !selected.is_empty() && used + size > budget {
                break;
            }
            used += size;
            if let (Some(tables), Some(new)) = (tables.as_deref_mut(), new) {
                tables.add(new);
            }
            selected.push(item);
        }
        let end = offset + selected.len();
        json!({"items":selected,"page":{"total":total,"offset":offset,"returned":end-offset,
            "next_offset":if end < total { Some(end) } else { None }}})
    }

    pub fn render(&self, mut value: Value, ok: bool) -> String {
        if !value.is_object() {
            value = json!({"items":value});
        }
        value["ok"] = json!(ok);
        self.note_ignored(&mut value);
        if !self.full {
            value = bounded(value, MAX_RESPONSE_BYTES - 1);
        }
        // A page that is not the last tells the command reading the next:
        // agents took the first page for all of it, or read --help to page.
        if let Some(next) = value["page"]["next_offset"].as_u64() {
            let arguments: Vec<String> = std::env::args().skip(1).collect();
            let revision = value["revision"].as_str().map(str::to_owned);
            value["page"]["next"] = json!(next_page(&arguments, next, revision.as_deref()));
        }
        ordered(&value)
    }

    pub fn emit(&self, value: Value, ok: bool) {
        println!("{}", self.render(value, ok));
    }

    /// List in a response written without [`Output::emit`] the options it
    /// ignored, and tell that the project's skills are not this build's.
    pub fn note_ignored(&self, value: &mut Value) {
        if !self.ignored.is_empty() {
            value["ignored_options"] = json!(self.ignored);
        }
        note_outdated_skills(value);
    }
}

/// Whether the skills of the project the command runs in are not those of
/// this build, as found before the command runs, and again once it has made
/// the project.
static SKILLS_OUTDATED: AtomicBool = AtomicBool::new(false);

/// Records whether the project's skills are not this build's: each response
/// then tells it, refusals too, as an agent that follows old skills is
/// likely to be refused.
pub fn set_skills_outdated(outdated: bool) {
    SKILLS_OUTDATED.store(outdated, Ordering::Relaxed);
}

fn note_outdated_skills(value: &mut Value) {
    if SKILLS_OUTDATED.load(Ordering::Relaxed) {
        value["skills_outdated"] = json!(
            "The arp4 skills and agents of this project are not this arp4's; either may be the newer. The documents are not the cause, and importing them again does not change it. Run arp4 upgrade, show the user what it would change, run arp4 upgrade --apply once they agree, and reload the skills."
        );
    }
}

/// The command reading the page after this one: the command as it was
/// given (`arguments`, without the program), at the offset `next`, and at
/// the `revision` of the index a search pages in.
fn next_page(arguments: &[String], next: u64, revision: Option<&str>) -> String {
    let mut words = vec!["arp4".to_owned()];
    let mut given = arguments.iter();
    let mut pinned = false;
    while let Some(argument) = given.next() {
        if argument == "--offset" {
            given.next();
            continue;
        }
        if argument.starts_with("--offset=") {
            continue;
        }
        pinned |= argument == "--revision" || argument.starts_with("--revision=");
        // An argument with a space, or none of the plain characters of a
        // word, is quoted for the shell that runs the command.
        words.push(
            if argument.is_empty() || argument.contains([' ', '"', '\'', '&', '|', ';']) {
                format!("\"{}\"", argument.replace('"', "\\\""))
            } else {
                argument.clone()
            },
        );
    }
    words.push(format!("--offset {next}"));
    if let (Some(revision), false) = (revision, pinned) {
        words.push(format!("--revision {revision}"));
    }
    words.join(" ")
}

/// The members written before the others, in this order: what tells how the
/// command ended and what to run next.
const FIRST: [&str; 5] = ["page", "ok", "state", "error", "next_actions"];
/// The members written after the others: the lists that grow with the
/// document, which a reader that cuts a long response short loses part of.
const LAST: [&str; 2] = ["items", "queries"];

/// The response as text, with the members of [`FIRST`] before the others and
/// those of [`LAST`] after them: agents cut nearly half of the responses
/// short (`| head -c 4000`), and lost what followed the items, such as the
/// next command, the tables of the hits and the template of an edit.
fn ordered(value: &Value) -> String {
    let Some(members) = value.as_object() else {
        return serde_json::to_string(value).expect("JSON value");
    };
    let first = FIRST.iter().filter(|key| members.contains_key(**key));
    let middle = members
        .keys()
        .map(String::as_str)
        .filter(|key| !FIRST.contains(key) && !LAST.contains(key));
    let last = LAST.iter().filter(|key| members.contains_key(**key));
    let mut text = String::from("{");
    for key in first.copied().chain(middle).chain(last.copied()) {
        if text.len() > 1 {
            text.push(',');
        }
        text.push_str(&serde_json::to_string(key).expect("JSON key"));
        text.push(':');
        text.push_str(&serde_json::to_string(&members[key]).expect("JSON value"));
    }
    text.push('}');
    text
}

pub fn omit_hashes(value: &mut Value, keys: &[&str], include: bool) {
    if !include {
        for key in keys {
            value.as_object_mut().unwrap().remove(*key);
        }
    }
}

/// Structured rejection: `error.code` comes from the payload and `error.diagnostics`
/// stays a JSON array. When the diagnostics do not fit the response budget, whole
/// entries are dropped from the end and `diagnostics_omitted` counts them; a
/// diagnostic is never cut in the middle.
pub fn reject(payload: &Value, ignored: &[Value]) {
    println!("{}", ordered(&rejection(payload, ignored)));
}

fn rejection(payload: &Value, ignored: &[Value]) -> Value {
    let mut error = payload.clone();
    let code = payload["code"].as_str().unwrap_or("operation_failed");
    error["code"] = json!(code);
    let mut response = json!({"ok":false});
    if !ignored.is_empty() {
        response["ignored_options"] = json!(ignored);
    }
    note_outdated_skills(&mut response);
    if let Some(diagnostics) = payload["diagnostics"].as_array() {
        let mut kept = Vec::new();
        let mut base = error.clone();
        base["diagnostics"] = json!([]);
        base["diagnostics_omitted"] = json!(diagnostics.len());
        response["error"] = base;
        let mut used = bytes(&response);
        for diagnostic in diagnostics {
            let size = bytes(diagnostic) + 1;
            if used + size > MAX_RESPONSE_BYTES - 1 {
                break;
            }
            used += size;
            kept.push(diagnostic.clone());
        }
        let omitted = diagnostics.len() - kept.len();
        error["diagnostics"] = json!(kept);
        if omitted > 0 {
            error["diagnostics_omitted"] = json!(omitted);
        }
    }
    response["error"] = error;
    response
}

/// An error response; `details` adds members to `error` beside the message.
pub fn error(code: &str, message: &str, details: Value, ignored: &[Value]) {
    // Error messages may include a complete source value or a schema dump.
    let end = message
        .char_indices()
        .map(|(i, _)| i)
        .take_while(|i| *i <= MESSAGE_BYTES)
        .last()
        .unwrap_or(0);
    let (message, truncated) = if message.len() > MESSAGE_BYTES {
        (&message[..end], true)
    } else {
        (message, false)
    };
    let mut error = json!({"code":code,"message":message,"truncated":truncated});
    if let Value::Object(details) = details {
        error.as_object_mut().unwrap().extend(details);
    }
    Output {
        ignored: ignored.to_vec(),
        ..Output::default()
    }
    .emit(json!({ "error": error }), false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_values_drop_the_members_whole_serialization_would() {
        // [`bounded`] as written first: every member measured again after
        // each one is dropped.
        fn by_serializing(mut value: Value, budget: usize) -> Value {
            let size = |value: &Value| serde_json::to_vec(value).unwrap().len();
            if size(&value) <= budget {
                return value;
            }
            let original_bytes = size(&value);
            if !value.is_object() {
                return json!({"omitted":true,"bytes":original_bytes});
            }
            let mut omitted = match value.as_object_mut().unwrap().remove("omitted_fields") {
                Some(Value::Array(earlier)) => earlier,
                _ => Vec::new(),
            };
            while size(&value) > budget.saturating_sub(512) {
                let largest = value
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(k, _)| !["ok", "state", "summary", "page"].contains(&k.as_str()))
                    .max_by_key(|(k, v)| k.len() + size(v))
                    .map(|(k, _)| k.clone());
                let Some(key) = largest else { break };
                value.as_object_mut().unwrap().remove(&key);
                omitted.push(json!(key));
            }
            value["omitted_fields"] = json!(omitted);
            if size(&value) > budget {
                return json!({"ok":value.get("ok"),"omitted":true,"bytes":original_bytes});
            }
            value
        }
        let long = |n: usize| "引用\"\\\n\u{1}".repeat(n);
        let values = [
            json!({}),
            json!([long(900)]),
            json!({"ok":true,"page":{"total":3},"a\"b":long(300),"日本":long(300),"b":long(300)}),
            json!({"tie":"x".repeat(1000),"tied":"x".repeat(999),"z":[long(50), {"k":long(50)}]}),
            json!({"state":long(2000),"summary":"s","omitted_fields":["earlier"],"x":long(10)}),
            json!({"items":(0..200).map(|i| json!({"i":i,"t":long(i % 7)})).collect::<Vec<_>>()}),
        ];
        for value in values {
            for budget in [600, 1500, 4096, MAX_RESPONSE_BYTES - 1] {
                assert_eq!(
                    bounded(value.clone(), budget),
                    by_serializing(value.clone(), budget),
                    "{budget}"
                );
            }
            assert_eq!(bytes(&value), serde_json::to_vec(&value).unwrap().len());
        }
    }

    /// A page that is not the last names the command reading the next, and
    /// a response is written with what tells its outcome first and its items last.
    #[test]
    fn a_page_tells_the_command_of_the_next_and_items_come_last() {
        let given = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            next_page(
                &given(&[
                    "documents",
                    "search",
                    "分納",
                    "--limit",
                    "100",
                    "--offset",
                    "100"
                ]),
                200,
                Some("abc")
            ),
            "arp4 documents search 分納 --limit 100 --offset 200 --revision abc"
        );
        assert_eq!(
            next_page(
                &given(&[
                    "documents",
                    "search",
                    "a b",
                    "--revision=abc",
                    "--offset=20"
                ]),
                40,
                Some("abc")
            ),
            "arp4 documents search \"a b\" --revision=abc --offset 40"
        );
        let text = ordered(&json!({"items":[1],"ok":true,"page":{"total":3},"zeta":1,
            "next_actions":["x"],"state":"read","base":"b"}));
        assert_eq!(
            text,
            r#"{"page":{"total":3},"ok":true,"state":"read","next_actions":["x"],"base":"b","zeta":1,"items":[1]}"#
        );
        assert_eq!(
            ordered(&json!({"ok":false,"a":1,"error":{"code":"c"}})),
            r#"{"ok":false,"error":{"code":"c"},"a":1}"#
        );
    }

    #[test]
    fn pages_fit_budget_and_advance_without_losing_items() {
        let rows: Vec<_> = (0..105)
            .map(|i| json!({"id":i,"after":if i % 2 == 0 { "日本語\n".repeat(1000) } else { "x".repeat(1500) }}))
            .collect();
        let mut output = Output {
            limit: Some(100),
            ..Output::default()
        };
        let mut seen = Vec::new();
        loop {
            let page = output.page(rows.clone());
            let rendered = output.render(page.clone(), true);
            assert!(rendered.len() < MAX_RESPONSE_BYTES);
            for row in page["items"].as_array().unwrap() {
                let id = row["id"].as_u64().unwrap();
                seen.push(id);
                if id % 2 == 0 {
                    assert_eq!(row["omitted_fields"], json!(["after"]));
                    assert!(row.get("after").is_none());
                } else {
                    assert_eq!(row["after"], "x".repeat(1500));
                }
            }
            let Some(next) = page["page"]["next_offset"].as_u64() else {
                break;
            };
            assert!(next > output.offset.unwrap_or(0) as u64);
            output.offset = Some(next as usize);
        }
        assert_eq!(seen, (0..105).collect::<Vec<_>>());
        let full = Output {
            full: true,
            ..Output::default()
        }
        .page(rows.clone());
        assert_eq!(full["items"], json!(rows));
    }

    #[test]
    fn rejection_keeps_whole_diagnostics_and_counts_dropped_ones() {
        let long: Vec<_> = (0..400)
            .map(|i| json!({"code":"schema_violation","path":format!("/items/{i}/value"),"message":"x".repeat(60)}))
            .collect();
        let payload = json!({"code":"reply_validation_failed","document":"doc","diagnostics":long,
            "next_action":"Correct the reported fields."});
        let rendered = rejection(&payload, &[]).to_string();
        assert!(rendered.len() < MAX_RESPONSE_BYTES, "{}", rendered.len());
        let value: Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["code"], "reply_validation_failed");
        assert_eq!(value["error"]["document"], "doc");
        assert!(value["error"].get("message").is_none());
        assert!(value["error"].get("truncated").is_none());
        let kept = value["error"]["diagnostics"].as_array().unwrap();
        let omitted = value["error"]["diagnostics_omitted"].as_u64().unwrap() as usize;
        assert!(kept.len() > 100 && kept.len() < 400);
        assert_eq!(kept.len() + omitted, 400);
        // Entries are dropped whole, from the end, in original order.
        for (i, diagnostic) in kept.iter().enumerate() {
            assert_eq!(diagnostic["path"], format!("/items/{i}/value"));
            assert_eq!(diagnostic["message"].as_str().unwrap().len(), 60);
        }
        let short = json!({"code":"reply_validation_failed","diagnostics":[{"path":"/a"}]});
        let value: Value = serde_json::from_str(&rejection(&short, &[]).to_string()).unwrap();
        assert_eq!(value["error"]["diagnostics"], json!([{"path":"/a"}]));
        assert!(value["error"].get("diagnostics_omitted").is_none());
        let no_code = json!({"diagnostics":[]});
        let value: Value = serde_json::from_str(&rejection(&no_code, &[]).to_string()).unwrap();
        assert_eq!(value["error"]["code"], "operation_failed");
    }

    #[test]
    fn oversized_single_response_and_empty_page_are_explicit() {
        let output = Output::default();
        let rendered = output.render(
            json!({"state":"recorded","actor":"a".repeat(100_000)}),
            true,
        );
        assert!(rendered.len() < MAX_RESPONSE_BYTES);
        let value: Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["state"], "recorded");
        assert_eq!(value["omitted_fields"], json!(["actor"]));
        assert_eq!(output.page(vec![])["page"]["next_offset"], Value::Null);
    }

    #[test]
    fn search_items_keep_values_and_table_headers_longest() {
        let table = json!({"element":"t","sheet":"S",
            "within":[{"headers":["項目名"],"text":"顧客コード".repeat(100)}],
            "columns":[{"column":"A","headers":["大項目","中項目"]}]});
        let item = json!({"document_id":"d","title":"d / S","kind":"row","text":"本文".repeat(250),
            "sources":[{"pointer":"/sheets/0/cells/9/value","sheet":"S","address":"A11",
                "position":{"headings":["見出し".repeat(20)]},"start":0,"end":600}],
            "table":table,"row":11,"values":["本文".repeat(250)]});
        let fitted = fit_search_item(item.clone());
        let mut rest = fitted.clone();
        rest.as_object_mut().unwrap().remove("table");
        assert!(bytes(&rest) < ITEM_BYTES);
        assert_eq!(
            fitted["omitted_fields"],
            json!(["sources[].position", "text"])
        );
        assert_eq!(fitted["values"], item["values"]);
        assert_eq!(fitted["sources"][0]["address"], "A11");
        // The table is fitted apart: its parent records go before its columns.
        assert!(bytes(&fitted["table"]) <= TABLE_BYTES);
        assert_eq!(fitted["table"]["columns"], table["columns"]);
        assert!(fitted["table"].get("omitted_fields").is_none());
        let mut wide = item.clone();
        wide["table"]["within"][0]["text"] = json!("顧客".repeat(2000));
        let fitted = fit_search_item(wide);
        assert_eq!(fitted["table"]["omitted_fields"], json!(["within"]));
        assert_eq!(fitted["table"]["columns"], table["columns"]);

        let mut huge = item.clone();
        huge["title"] = json!("t".repeat(3000));
        let page = Output::default()
            .page_search(vec![fit_search_item(huge)], &mut SearchTables::default());
        let kept = &page["items"][0];
        assert!(bytes(kept) <= ITEM_BYTES);
        assert_eq!(kept["index"], 0);
        assert_eq!(kept["table_ref"], "t1");
        assert_eq!(
            kept["omitted_fields"],
            json!(["sources[].position", "text", "sources", "values", "title"])
        );

        let short = json!({"text":"x","table":{"columns":[]}});
        assert_eq!(fit_search_item(short.clone()), short);
    }

    #[test]
    fn shared_tables_count_once_toward_the_page() {
        let table =
            json!({"element":"t","columns":[{"column":"A","headers":["見出し".repeat(150)]}]});
        let items: Vec<_> = (0..40)
            .map(|i| json!({"values":[format!("row {i}")],"table":table}))
            .collect();
        let output = Output {
            limit: Some(100),
            ..Output::default()
        };
        let inline = output.page(items.clone());
        let mut tables = SearchTables::default();
        let shared = output.page_search(items, &mut tables);
        let returned = shared["page"]["returned"].as_u64().unwrap();
        assert_eq!(returned, 40);
        assert!(inline["page"]["returned"].as_u64().unwrap() < returned);
        let listed = tables.into_values().1;
        assert_eq!(listed, json!({"t1":table}));
        let page = &shared["items"];
        assert!(
            page.as_array()
                .unwrap()
                .iter()
                .all(|i| i["table_ref"] == "t1" && i.get("table").is_none())
        );

        let mut tables = SearchTables::default();
        let distinct: Vec<_> = (0..2)
            .map(|i| json!({"text":"x".repeat(1200),"table":{"element":format!("t{i}")}}))
            .collect();
        let queries: Vec<_> = (0..16)
            .map(|i| {
                let mut query = output.page_search(
                    if i == 0 {
                        distinct.clone()
                    } else {
                        vec![json!({"text":"x".repeat(1200)})]
                    },
                    &mut tables,
                );
                query["query"] = json!(format!("q{i}"));
                query
            })
            .collect();
        let fitted = output
            .fit_search_batch(json!({"queries":queries,"tables":tables.into_values().1}))
            .unwrap();
        let kept = fitted["queries"][0]["items"].as_array().unwrap();
        let listed = fitted["tables"].as_object().unwrap();
        assert_eq!(listed.len(), kept.len(), "{fitted}");
        assert!(
            kept.iter()
                .all(|i| listed.contains_key(i["table_ref"].as_str().unwrap()))
        );
    }

    #[test]
    fn search_batch_keeps_query_list_when_hits_exceed_budget() {
        let queries: Vec<_> = (0..32)
            .map(|i| {
                json!({"query":format!("term{i}"),"ok":true,
                "items":[{"text":"x".repeat(1200)}],
                "page":{"total":2,"offset":0,"returned":1,"next_offset":1}})
            })
            .collect();
        let output = Output::default();
        let fitted = output
            .fit_search_batch(json!({"queries":queries,"revision":"r"}))
            .unwrap();
        let rendered: Value = serde_json::from_str(&output.render(fitted, true)).unwrap();
        let kept = rendered["queries"].as_array().unwrap();
        assert_eq!(kept.len(), 32);
        assert!(kept.iter().any(|q| q["omitted_fields"] == json!(["items"])));
        assert!(kept.iter().all(|q| q["query"].is_string()));
        assert!(kept.iter().all(|q| {
            q["page"]["returned"].as_u64().unwrap() == q["items"].as_array().unwrap().len() as u64
        }));
    }

    #[test]
    fn fitted_batches_match_serializing_after_each_dropped_hit() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        let output = Output::default();
        for _ in 0..60 {
            let queries: Vec<_> = (0..2 + next(24))
                .map(|q| {
                    let count = next(14);
                    let items: Vec<_> = (0..count)
                        .map(|_| {
                            let mut item = json!({"text":"語\"".repeat(1 + next(160))});
                            if next(3) > 0 {
                                item["table_ref"] = json!(format!("t{}", next(9)));
                            }
                            item
                        })
                        .collect();
                    let total = count + next(3);
                    let mut query = json!({"query":format!("q{q}"),"ok":true,"items":items,
                        "page":{"offset":next(3),"total":total,"returned":count,"next_offset":null}});
                    if next(10) == 0 {
                        query = json!({"query":format!("q{q}"),"ok":false,"error":"failed"});
                    }
                    query
                })
                .collect();
            let tables: Map<String, Value> = (0..12)
                .map(|t| (format!("t{t}"), json!({"sheet":"x".repeat(next(400))})))
                .collect();
            let mut batch = json!({"queries":queries,"revision":"r"});
            if next(4) > 0 {
                batch["tables"] = Value::Object(tables);
            }
            assert_eq!(
                output.fit_search_batch(batch.clone()),
                scanned_fit(&output, batch)
            );
        }
    }

    // The fitting as it was done before the lengths were kept: the whole batch
    // written out again after each dropped hit. Kept as the reference.
    fn scanned_fit(output: &Output, mut value: Value) -> Result<Value, Value> {
        use foldhash::HashSet;
        let this = output;
        if this.full {
            return Ok(value);
        }
        let mut shortened = false;
        while bytes(&value) + 16 > MAX_RESPONSE_BYTES {
            if !shortened {
                value["detail"] = json!(
                    "Some hits were omitted to fit the response. Read affected queries separately when items are omitted."
                );
            }
            let Some(queries) = value["queries"].as_array_mut() else {
                break;
            };
            let candidate = queries
                .iter()
                .enumerate()
                .filter(|(_, q)| q["items"].as_array().is_some_and(|items| !items.is_empty()))
                .max_by_key(|(_, q)| bytes(&q["items"]))
                .map(|(index, _)| index);
            let Some(index) = candidate else {
                return Err(json!({"error":{"code":"search_response_too_large",
                    "message":"Use fewer or shorter queries to fit the search response."}}));
            };
            let query = &mut queries[index];
            query["items"].as_array_mut().unwrap().pop();
            let returned = query["items"].as_array().unwrap().len();
            query["page"]["returned"] = json!(returned);
            let offset = query["page"]["offset"].as_u64().unwrap();
            let total = query["page"]["total"].as_u64().unwrap();
            query["page"]["next_offset"] = if returned == 0 {
                query["omitted_fields"] = json!(["items"]);
                Value::Null
            } else if offset + returned as u64 >= total {
                Value::Null
            } else {
                json!(offset + returned as u64)
            };
            shortened = true;
            let referenced: HashSet<String> = value["queries"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|q| q["items"].as_array().into_iter().flatten())
                .filter_map(|item| item["table_ref"].as_str().map(str::to_owned))
                .collect();
            if let Some(listed) = value["tables"].as_object_mut() {
                listed.retain(|id, _| referenced.contains(id));
            }
        }
        Ok(value)
    }
}
