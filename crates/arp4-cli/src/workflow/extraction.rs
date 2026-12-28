//! Source-preserving extraction partitions. Shared context never counts as disposed text.
use super::*;
use foldhash::HashMap;
use std::cell::OnceCell;

/// The sources a partition is given as context: the first of its sheet, and
/// the last before it.
const CONTEXT_SOURCES: usize = 8;

pub fn reply_schema() -> Value {
    reply_schema_for(false)
}

/// The reply schema of an extraction task. A partition or an incremental
/// scope leaves relationships to the linking stage; a whole document may
/// give its local links.
pub fn reply_schema_for(links: bool) -> Value {
    let mut full = crate::semantic_contract::reply_schema();
    if !links {
        for field in ["requirements", "related"] {
            full["$defs"]["classification"]["properties"][field]["maxItems"] = json!(0);
        }
    }
    let defs = full.as_object_mut().unwrap().remove("$defs").unwrap();
    json!({"$defs":defs,"oneOf":[full,{"type":"object","additionalProperties":false,"required":["packet","document","request_tables","reason"],"properties":{
        "packet":{"type":"string"},"document":{"type":"string"},"request_tables":{"type":"array","minItems":1,"uniqueItems":true,"items":{"type":"integer","minimum":0}},"reason":{"type":"string","minLength":1}}}]})
}

pub fn task_text(packet: &Value) -> String {
    format!(
        "{}\nExtract claims for scope.sources only; scope.context provides context but is not an extraction target. Keys belong to this partition; omit relationships until the linking stage after all partitions are assembled. Context rows are candidates, not confirmed headers. In this packet, sources.tables merges and structure cover only the scope's cells and the headers they name; omitted_cells counts element cells left out. If context is insufficient, return ONLY packet, document, request_tables (indexes into sources.tables), reason to request additional table context. Do not guess or exclude an unexplained claim.\nReply schema: {}\n{}",
        crate::semantic::PROMPT,
        reply_schema(),
        packet
    )
}

pub fn document_task_text(packet: &Value, modules: &Value) -> String {
    format!(
        "{}\n\n{}\n\nProject module vocabulary: {}\nReply schema: {}",
        crate::semantic::PROMPT,
        packet,
        modules,
        crate::semantic_contract::reply_schema()
    )
}

pub fn partitions(
    packet: &Value,
    declared: &[Value],
    max_chars: usize,
    max_sources: usize,
    max_bytes: usize,
    modules: &Value,
) -> Result<Vec<Value>> {
    if !declared.is_empty() {
        return Ok(declared.to_vec());
    }
    let rows = arr(&packet["sources"]["rows"])?;
    let max_sources = if max_sources == 0 {
        usize::MAX
    } else {
        max_sources
    };
    let max_chars = if max_chars == 0 {
        usize::MAX
    } else {
        max_chars
    };
    if rows.len() <= max_sources
        && document_task_text(packet, modules).len() <= max_bytes
        && rows
            .iter()
            .map(|r| r[4].as_str().unwrap_or("").chars().count())
            .sum::<usize>()
            <= max_chars
    {
        return Ok(vec![]);
    }
    let tables = arr(&packet["sources"]["tables"])?;
    let mut sheets: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for row in rows {
        let table = &tables[row[1].as_u64().context("table index required")? as usize];
        sheets
            .entry(table["sheet"].to_string())
            .or_default()
            .push(row);
    }
    // A task is its fixed text and the packet, so only the packet is measured.
    let fixed = task_text(&Value::Null).len() - "null".len();
    let scoper = Scoper::new(packet, modules);
    let mut result = Vec::new();
    for sheet in sheets.values() {
        let mut start = 0;
        while start < sheet.len() {
            // The sources the source and character limits allow.
            let mut limit = start;
            let mut chars = 0;
            while limit < sheet.len() && limit - start < max_sources {
                let size = s(&sheet[limit][4])?.chars().count();
                if limit > start && chars + size > max_chars {
                    break;
                }
                chars += size;
                limit += 1;
            }
            // The most of them within the byte limit. A task only grows as sources
            // are added (a context row that becomes a source is already in the
            // packet), so bisection finds it without building a packet per source.
            let bytes = |end: usize| -> Result<usize> {
                Ok(fixed + scoper.scoped(&region(sheet, start, end))?.to_string().len())
            };
            let first = bytes(start + 1)?;
            ensure!(
                first <= max_bytes,
                "extraction source and context exceed byte limit ({first} > {max_bytes}); increase --extract-max-bytes or provide an explicit region plan"
            );
            let (mut fits, mut exceeds) = (start + 1, limit + 1);
            while exceeds - fits > 1 {
                let middle = fits + (exceeds - fits) / 2;
                if bytes(middle)? <= max_bytes {
                    fits = middle;
                } else {
                    exceeds = middle;
                }
            }
            result.push(region(sheet, start, fits));
            start = fits;
        }
    }
    Ok(result)
}

fn region(sheet: &[&Value], start: usize, end: usize) -> Value {
    let targets: BTreeSet<_> = sheet[start..end].iter().map(|r| r[0].to_string()).collect();
    let context: BTreeSet<_> = sheet
        .iter()
        .take(CONTEXT_SOURCES)
        .chain(sheet[start.saturating_sub(CONTEXT_SOURCES)..start].iter())
        .map(|r| r[0].to_string())
        .filter(|r| !targets.contains(r))
        .collect();
    json!({"sources":sheet[start..end].iter().map(|r|r[0].clone()).collect::<Vec<_>>(),
        "context":context.iter().map(|r|serde_json::from_str::<Value>(r).unwrap()).collect::<Vec<_>>()})
}

#[cfg(test)]
mod sizing_tests;

pub fn scoped_packet(packet: &Value, region: &Value, modules: &Value) -> Result<Value> {
    Scoper::new(packet, modules).scoped(region)
}

/// A packet indexed for the scoped packets of many regions: its rows by
/// reference, and each table's structure cells and merged ranges. Each index
/// is made where a scoped packet first reads what it covers, so a scoped
/// packet fails as [`scoped_packet`] fails; a region then costs what it
/// shows rather than the whole packet.
pub struct Scoper<'a> {
    packet: &'a Value,
    modules: &'a Value,
    /// The rows of each reference, in packet order.
    rows: OnceCell<HashMap<&'a str, Vec<usize>>>,
    shown: ShownTables<'a>,
}

/// The structure and merged ranges of each table of a packet, indexed when a
/// table is first shown, for showing the tables of many scopes.
pub(super) struct ShownTables<'a> {
    structures: OnceCell<Vec<OnceCell<Structure<'a>>>>,
    merges: OnceCell<Vec<OnceCell<Merges<'a>>>>,
}

/// The value `make` gives, kept in `cell`; a failure is not kept.
fn cached<T>(cell: &OnceCell<T>, make: impl FnOnce() -> Result<T>) -> Result<&T> {
    if let Some(value) = cell.get() {
        return Ok(value);
    }
    let value = make()?;
    Ok(cell.get_or_init(|| value))
}

impl<'a> Scoper<'a> {
    pub fn new(packet: &'a Value, modules: &'a Value) -> Self {
        Self {
            packet,
            modules,
            rows: OnceCell::new(),
            shown: ShownTables::new(),
        }
    }

    pub fn scoped(&self, region: &Value) -> Result<Value> {
        let packet = self.packet;
        let wanted: BTreeSet<_> = arr(&region["sources"])?
            .iter()
            .chain(arr(&region["context"])?)
            .map(|r| s(r))
            .collect::<Result<_>>()?;
        // Copied without its rows, of which only the region's are kept.
        let mut result = Value::Object(
            packet
                .as_object()
                .context("packet must be an object")?
                .iter()
                .filter(|(key, _)| *key != "sources")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
        let mut sources: Map<String, Value> = packet["sources"]
            .as_object()
            .context("packet sources must be an object")?
            .iter()
            .filter(|(key, _)| *key != "rows" && *key != "tables")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let all = arr(&packet["sources"]["rows"])?;
        let by_ref = self.rows.get_or_init(|| {
            let mut by_ref = HashMap::<&str, Vec<usize>>::default();
            for (i, row) in all.iter().enumerate() {
                by_ref
                    .entry(row[0].as_str().unwrap_or(""))
                    .or_default()
                    .push(i);
            }
            by_ref
        });
        let mut positions: Vec<usize> = wanted
            .iter()
            .filter_map(|r| by_ref.get(r))
            .flatten()
            .copied()
            .collect();
        positions.sort_unstable();
        let rows: Vec<&Value> = positions.into_iter().map(|i| &all[i]).collect();
        sources.insert(
            "tables".into(),
            json!(self.shown_tables(arr(&packet["sources"]["tables"])?, &rows)?),
        );
        sources.insert("rows".into(), json!(rows));
        result["sources"] = Value::Object(sources);
        result["parent_packet"] = packet["packet"].clone();
        result["scope"] = region.clone();
        result["modules"] = self.modules.clone();
        result.as_object_mut().unwrap().remove("packet");
        result["packet"] = json!(hash(&encode(&result)));
        Ok(result)
    }

    /// The packet's tables as a partition shows them. A table's merges and structure
    /// describe the whole sheet; a partition keeps the structure cells for its rows
    /// and the headers they name, headers of headers included, and the merges
    /// covering any of those cells, so a partition of a large sheet stays small.
    /// `omitted_cells` counts the element cells left out. Table indexes are kept for
    /// `request_tables`.
    fn shown_tables(&self, tables: &'a [Value], rows: &[&Value]) -> Result<Vec<Value>> {
        let all: Vec<usize> = (0..tables.len()).collect();
        self.shown.of(tables, rows, &all)
    }
}

impl<'a> ShownTables<'a> {
    pub(super) fn new() -> Self {
        Self {
            structures: OnceCell::new(),
            merges: OnceCell::new(),
        }
    }

    /// The tables `which` of `tables`, in that order, as `rows` show them:
    /// each one's structure and merges kept to the cells of the rows on its
    /// sheet and the headers they name, as [`Scoper`] shows a partition's.
    pub(super) fn of(
        &self,
        tables: &'a [Value],
        rows: &[&Value],
        which: &[usize],
    ) -> Result<Vec<Value>> {
        let mut shown = SheetCells::new();
        for row in rows {
            let table = &tables[row[1].as_u64().context("table index required")? as usize];
            if let Some(sheet) = table["sheet"].as_str() {
                shown
                    .entry(sheet.to_owned())
                    .or_default()
                    .insert(s(&row[2])?.to_owned());
            }
        }
        let structures = self
            .structures
            .get_or_init(|| tables.iter().map(|_| OnceCell::new()).collect());
        let mut result = Vec::with_capacity(which.len());
        let mut covered = shown.clone();
        for &i in which {
            let (table, index) = (&tables[i], &structures[i]);
            let mut trimmed: Map<String, Value> = obj(table)?
                .iter()
                .filter(|(key, _)| *key != "merges" && *key != "structure")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            if let Some(structure) = table.get("structure") {
                let index = cached(index, || Structure::new(structure))?;
                trimmed.insert(
                    "structure".into(),
                    index.shown(structure, &shown, &mut covered)?,
                );
            }
            result.push(trimmed);
        }
        let merged = self
            .merges
            .get_or_init(|| tables.iter().map(|_| OnceCell::new()).collect());
        for (&i, trimmed) in which.iter().zip(&mut result) {
            let (table, index) = (&tables[i], &merged[i]);
            let Some(merges) = table.get("merges") else {
                continue;
            };
            let cells = table["sheet"]
                .as_str()
                .and_then(|sheet| covered.get(sheet))
                .into_iter()
                .flatten()
                .map(|address| crate::excel::coordinate(address).map(|(column, row)| (row, column)))
                .collect::<Result<BTreeSet<_>>>()?;
            let index = cached(index, || Merges::new(merges))?;
            trimmed.insert("merges".into(), Value::Array(index.covering(&cells)));
        }
        Ok(result.into_iter().map(Value::Object).collect())
    }
}

/// Cell addresses by sheet name.
type SheetCells = BTreeMap<String, BTreeSet<String>>;

/// The cells of a table's structure by address and by ID.
struct Structure<'a> {
    elements: &'a [Value],
    /// The headers and the nested-table context named for each cell ID, by its last cell.
    headers: BTreeMap<&'a str, &'a Value>,
    contexts: BTreeMap<&'a str, &'a Value>,
    /// The IDs of the cells at each address of each sheet.
    at: HashMap<(&'a str, &'a str), Vec<&'a str>>,
    /// The (element, cell) positions of the cells with each ID.
    with_id: HashMap<&'a str, Vec<(usize, usize)>>,
}

impl<'a> Structure<'a> {
    fn new(structure: &'a Value) -> Result<Self> {
        let elements = arr(&structure["elements"])?;
        let mut index = Self {
            elements,
            headers: BTreeMap::new(),
            contexts: BTreeMap::new(),
            at: HashMap::default(),
            with_id: HashMap::default(),
        };
        for (e, element) in elements.iter().enumerate() {
            let sheet = s(&element["sheet"])?;
            for (c, cell) in arr(&element["cells"])?.iter().enumerate() {
                let id = s(&cell["id"])?;
                index.headers.insert(id, &cell["headers"]);
                if let Some(context) = element.get("parent").map(|p| &p["context"]) {
                    index.contexts.insert(id, context);
                }
                let address = s(&cell["address"])?;
                index.at.entry((sheet, address)).or_default().push(id);
                index.with_id.entry(id).or_default().push((e, c));
            }
        }
        Ok(index)
    }

    /// `structure` reduced to the cells at `shown`, the headers they name and the
    /// context cells of the tables they are nested in; the kept cells are added to `covered`.
    fn shown(
        &self,
        structure: &Value,
        shown: &SheetCells,
        covered: &mut SheetCells,
    ) -> Result<Value> {
        let mut kept: BTreeSet<&str> = BTreeSet::new();
        for (sheet, addresses) in shown {
            for address in addresses {
                if let Some(ids) = self.at.get(&(sheet.as_str(), address.as_str())) {
                    kept.extend(ids.iter().copied());
                }
            }
        }
        let headers = &self.headers;
        let mut pending: Vec<&str> = kept.iter().copied().collect();
        while let Some(id) = pending.pop() {
            for header in [headers.get(id), self.contexts.get(id)]
                .into_iter()
                .flatten()
                .filter_map(|h| h.as_array())
                .flatten()
            {
                let header = s(header)?;
                if headers.contains_key(header) && kept.insert(header) {
                    pending.push(header);
                }
            }
        }
        // The kept cells by element, in order.
        let mut positions: Vec<(usize, usize)> = kept
            .iter()
            .filter_map(|id| self.with_id.get(id))
            .flatten()
            .copied()
            .collect();
        positions.sort_unstable();
        let mut shown_elements = Vec::new();
        for group in positions.chunk_by(|a, b| a.0 == b.0) {
            let element = &self.elements[group[0].0];
            let all = arr(&element["cells"])?;
            let cells: Vec<&Value> = group.iter().map(|&(_, c)| &all[c]).collect();
            let sheet = covered.entry(s(&element["sheet"])?.to_owned()).or_default();
            for cell in &cells {
                sheet.insert(s(&cell["address"])?.to_owned());
            }
            let mut shown_element: Map<String, Value> = obj(element)?
                .iter()
                .filter(|(key, _)| *key != "cells")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let omitted = all.len() - cells.len();
            shown_element.insert("cells".into(), json!(cells));
            if omitted > 0 {
                shown_element.insert("omitted_cells".into(), json!(omitted));
            }
            shown_elements.push(Value::Object(shown_element));
        }
        let retained: BTreeSet<String> = shown_elements
            .iter()
            .filter_map(|e| e["id"].as_str().map(str::to_owned))
            .collect();
        for element in &mut shown_elements {
            if let Some(descriptions) = element["descriptions"].as_array_mut() {
                descriptions.retain(|id| id.as_str().is_some_and(|id| retained.contains(id)));
            }
            // A context naming no shown cell leaves its parent out of the scope.
            if element["parent"]["element"]
                .as_str()
                .is_some_and(|parent| !retained.contains(parent))
            {
                element.as_object_mut().unwrap().remove("parent");
            }
        }
        let mut result: Map<String, Value> = obj(structure)?
            .iter()
            .filter(|(key, _)| *key != "elements")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        result.insert("elements".into(), Value::Array(shown_elements));
        Ok(Value::Object(result))
    }
}

/// A table's merged ranges, found by the cells they cover.
struct Merges<'a> {
    merges: &'a [Value],
    /// (top, bottom, left, right, position) of each nonempty range, by top row.
    spans: Vec<(u32, u32, u32, u32, usize)>,
    /// The last bottom row under each node of a binary tree over `spans`.
    bottoms: Vec<u32>,
    leaves: usize,
}

impl<'a> Merges<'a> {
    fn new(merges: &'a Value) -> Result<Self> {
        let merges = arr(merges)?;
        let mut spans = Vec::new();
        for (i, merge) in merges.iter().enumerate() {
            let (from, to) = s(merge)?.split_once(':').context("merge range required")?;
            let (from, to) = (
                crate::excel::coordinate(from)?,
                crate::excel::coordinate(to)?,
            );
            if from.0 <= to.0 && from.1 <= to.1 {
                spans.push((from.1, to.1, from.0, to.0, i));
            }
        }
        spans.sort_unstable();
        let leaves = spans.len().next_power_of_two();
        let mut bottoms = vec![0; 2 * leaves];
        for (i, span) in spans.iter().enumerate() {
            bottoms[leaves + i] = span.1;
        }
        for node in (1..leaves).rev() {
            bottoms[node] = bottoms[2 * node].max(bottoms[2 * node + 1]);
        }
        Ok(Self {
            merges,
            spans,
            bottoms,
            leaves,
        })
    }

    /// The ranges covering any of `cells` (row, column), in their order.
    fn covering(&self, cells: &BTreeSet<(u32, u32)>) -> Vec<Value> {
        let mut kept = BTreeSet::new();
        for &(row, column) in cells {
            // The ranges starting at or above the row that reach down to it.
            let end = self.spans.partition_point(|span| span.0 <= row);
            let mut pending = vec![(1, 0, self.leaves)];
            while let Some((node, low, high)) = pending.pop() {
                if low >= end || self.bottoms[node] < row {
                    continue;
                }
                if high - low == 1 {
                    let span = self.spans[low];
                    if span.2 <= column && column <= span.3 {
                        kept.insert(span.4);
                    }
                    continue;
                }
                let middle = (low + high) / 2;
                pending.push((2 * node, low, middle));
                pending.push((2 * node + 1, middle, high));
            }
        }
        kept.into_iter().map(|i| self.merges[i].clone()).collect()
    }
}

fn selector_source(value: &Value) -> Result<&str> {
    s(if value.is_string() {
        value
    } else {
        &value["source"]
    })
}

pub fn validate_scope(reply: &Value, packet: &Value) -> Result<()> {
    let Some(scope) = packet.get("scope") else {
        return Ok(());
    };
    let targets: BTreeSet<_> = arr(&scope["sources"])?
        .iter()
        .map(s)
        .collect::<Result<_>>()?;
    let allowed: BTreeSet<_> = targets
        .iter()
        .copied()
        .chain(
            arr(&scope["context"])?
                .iter()
                .map(s)
                .collect::<Result<Vec<_>>>()?,
        )
        .collect();
    for item in arr(&reply["items"])? {
        for field in ["requirements", "related"] {
            ensure!(
                item["classification"]
                    .get(field)
                    .is_none_or(|value| value.as_array().is_some_and(Vec::is_empty)),
                "partition extraction cannot contain links; complete them in the linking stage"
            );
        }
        let evidence = arr(&item["evidence"])?;
        ensure!(
            evidence
                .iter()
                .any(|e| selector_source(e).is_ok_and(|s| targets.contains(s))),
            "partition item needs evidence from an owned source"
        );
        for e in evidence
            .iter()
            .chain(
                item["condition"]["evidence"]
                    .as_array()
                    .into_iter()
                    .flatten(),
            )
            .chain(
                ["basis", "unit_basis", "semantics_basis"]
                    .iter()
                    .filter_map(|k| item["value"].get(k)),
            )
        {
            ensure!(
                allowed.contains(selector_source(e)?),
                "partition cites source outside supplied context"
            );
        }
    }
    for exclusion in arr(&reply["exclusions"])? {
        ensure!(
            targets.contains(selector_source(&exclusion["evidence"])?),
            "shared context must not be excluded by this partition"
        );
    }
    Ok(())
}

impl Workflow {
    pub(super) fn expand_extraction(&self, task: &Task, reply: &Value) -> Result<Task> {
        let scoped = self.artifact(&task.packet)?;
        ensure!(
            reply["packet"] == scoped["packet"] && reply["document"] == scoped["document"],
            "stale extraction context request"
        );
        let mut region = scoped
            .get("scope")
            .context("complete document already supplied")?
            .clone();
        let full = self.store.json(s(
            &self.state.packets[task.document.as_deref().context("task document required")?]
        )?)?;
        let tables = arr(&full["sources"]["tables"])?;
        let requested: BTreeSet<usize> = arr(&reply["request_tables"])?
            .iter()
            .map(|v| {
                v.as_u64()
                    .map(|v| v as usize)
                    .context("table index required")
            })
            .collect::<Result<_>>()?;
        ensure!(
            requested.iter().all(|i| *i < tables.len()),
            "unknown extraction context table"
        );
        let targets: BTreeSet<String> = arr(&region["sources"])?
            .iter()
            .map(|v| s(v).map(str::to_owned))
            .collect::<Result<_>>()?;
        let mut context: BTreeSet<String> = arr(&region["context"])?
            .iter()
            .map(|v| s(v).map(str::to_owned))
            .collect::<Result<_>>()?;
        let before = context.len();
        for row in arr(&full["sources"]["rows"])? {
            if requested.contains(&(row[1].as_u64().unwrap() as usize))
                && !targets.contains(s(&row[0])?)
            {
                context.insert(s(&row[0])?.to_owned());
            }
        }
        ensure!(context.len() > before, "requested context already supplied");
        region["context"] = json!(context);
        let packet = scoped_packet(&full, &region, &self.state.modules)?;
        let mut meta = json!({"document":task.document,"packet":self.store.put_json(&packet)?});
        for key in ["partition", "base", "incremental", "context"] {
            if let Some(value) = serde_json::to_value(task)?.get(key) {
                meta[key] = value.clone();
            }
        }
        let text = if task.incremental == Some(true) {
            // Keep the original identity instructions and previous items when adding context.
            format!(
                "{}\nUpdated packet (use this packet and scope): {}",
                String::from_utf8(self.store.get(task.task.as_str())?)?,
                packet
            )
        } else {
            task_text(&packet)
        };
        self.task(Stage::Extract, text.as_bytes(), meta)
    }

    pub(super) fn extraction_candidate(&self, tasks: &[Task]) -> Result<Value> {
        let mut by_doc: BTreeMap<String, Vec<&Task>> = BTreeMap::new();
        for task in tasks {
            by_doc
                .entry(
                    task.document
                        .as_deref()
                        .context("task document required")?
                        .to_owned(),
                )
                .or_default()
                .push(task);
        }
        let mut next = self.state.replies.clone();
        let mut vocabulary = None;
        for (doc, tasks) in by_doc {
            if tasks.len() == 1 && tasks[0].incremental == Some(true) {
                let task = tasks[0];
                let merged = incremental::merge(
                    &self.artifact(&task.base)?,
                    &self.artifact(&task.reply)?,
                    &self.artifact(&task.packet)?,
                )?;
                next[&doc] = json!(self.store.put_json(&merged)?);
                continue;
            }
            if tasks.len() == 1 && tasks[0].partition.is_none() {
                next[&doc] = json!(tasks[0].reply);
                continue;
            }
            let packet = self.store.json(s(&self.state.packets[&doc])?)?;
            let mut merged = json!({"packet":packet["packet"],"document":doc,"modules":{},"items":[],"exclusions":[],"open_issues":[]});
            for task in tasks {
                let reply = self.artifact(&task.reply)?;
                let prefix = format!("p{}_", task.partition.context("partition id required")?);
                for (slug, name) in obj(&reply["modules"])? {
                    ensure!(
                        merged["modules"].get(slug).is_none_or(|old| old == name),
                        "module vocabulary conflict: {slug}; update a corrected reply with a consistent name"
                    );
                    merged["modules"][slug] = name.clone();
                }
                for item in arr(&reply["items"])? {
                    let mut item = item.clone();
                    item["key"] = json!(format!("{prefix}{}", s(&item["key"])?));
                    merged["items"].as_array_mut().unwrap().push(item);
                }
                merged["exclusions"]
                    .as_array_mut()
                    .unwrap()
                    .extend(arr(&reply["exclusions"])?.clone());
                merged["open_issues"]
                    .as_array_mut()
                    .unwrap()
                    .extend(arr(&reply["open_issues"])?.clone());
            }
            // The vocabulary is read once for every merged document.
            if vocabulary.is_none() {
                vocabulary = Some(self.module_vocabulary()?);
            }
            self.validate_reply_with(vocabulary.as_ref().unwrap(), &merged)?;
            next[&doc] = json!(self.store.put_json(&merged)?);
        }
        if tasks.iter().any(|task| task.incremental == Some(true)) {
            self.repair_missing_links(&mut next)?;
        }
        self.validate_replies(&next)?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A partition owning `s1` and `s2` with `s3` as shared context.
    fn partition() -> Value {
        json!({"scope":{"sources":["s1","s2"],"context":["s3"]}})
    }

    fn claim(evidence: Value) -> Value {
        json!({"key":"a","evidence":evidence,"condition":{"basis":"unspecified"},"value":{"kind":"text","text":"x"},
            "classification":{"requirements":[],"related":[]}})
    }

    fn scoped_reply(items: Vec<Value>, exclusions: Vec<Value>) -> Value {
        json!({"items":items,"exclusions":exclusions})
    }

    fn refusal(reply: &Value) -> String {
        format!("{:#}", validate_scope(reply, &partition()).unwrap_err())
    }

    #[test]
    fn a_packet_without_a_scope_takes_any_reply() {
        let reply = scoped_reply(
            vec![claim(json!(["s9"]))],
            vec![json!({"evidence":"s8","reason":"Decoration"})],
        );
        assert!(validate_scope(&reply, &json!({"packet":"whole"})).is_ok());
    }

    #[test]
    fn a_partition_item_needs_evidence_from_a_source_it_owns() {
        let context_only = scoped_reply(vec![claim(json!(["s3"]))], vec![]);
        assert!(refusal(&context_only).contains("needs evidence from an owned source"));
        let none = scoped_reply(vec![claim(json!([]))], vec![]);
        assert!(refusal(&none).contains("needs evidence from an owned source"));
        // Context may back a claim that an owned source states.
        let both = scoped_reply(
            vec![claim(json!(["s2", {"source":"s3","quote":"header"}]))],
            vec![],
        );
        assert!(validate_scope(&both, &partition()).is_ok());
    }

    #[test]
    fn a_partition_may_cite_nothing_outside_its_sources_and_context() {
        let outside = json!({"source":"s9","quote":"x"});
        let mut cases = vec![];
        cases.push(claim(json!(["s1", outside])));
        let mut condition = claim(json!(["s1"]));
        condition["condition"] = json!({"basis":"stated","text":"x","evidence":[outside]});
        cases.push(condition);
        for field in ["basis", "unit_basis", "semantics_basis"] {
            let mut value = claim(json!(["s1"]));
            value["value"][field] = outside.clone();
            cases.push(value);
        }
        for item in cases {
            let reply = scoped_reply(vec![item.clone()], vec![]);
            assert!(
                refusal(&reply).contains("cites source outside supplied context"),
                "{item}"
            );
        }
        let mut within = claim(json!(["s1"]));
        within["condition"] = json!({"basis":"stated","text":"x","evidence":["s3"]});
        within["value"]["basis"] = json!("s3");
        assert!(validate_scope(&scoped_reply(vec![within], vec![]), &partition()).is_ok());
    }

    /// Shared context belongs to another partition, which disposes of it.
    #[test]
    fn a_partition_may_not_exclude_its_shared_context() {
        let excluded = |evidence: Value| {
            scoped_reply(
                vec![],
                vec![json!({"evidence":evidence,"reason":"Decoration"})],
            )
        };
        assert!(
            refusal(&excluded(json!("s3")))
                .contains("shared context must not be excluded by this partition")
        );
        assert!(
            refusal(&excluded(json!({"source":"s3","quote":"★"})))
                .contains("shared context must not be excluded")
        );
        assert!(
            validate_scope(&excluded(json!({"source":"s2","quote":"★"})), &partition()).is_ok()
        );
    }

    /// Links wait for the linking stage, when every partition is assembled.
    #[test]
    fn a_partition_item_may_not_link_to_other_items() {
        for field in ["requirements", "related"] {
            let mut item = claim(json!(["s1"]));
            item["classification"][field] = json!(["b"]);
            assert!(
                refusal(&scoped_reply(vec![item], vec![]))
                    .contains("partition extraction cannot contain links"),
                "{field}"
            );
        }
    }

    fn rows(sheets: &[(usize, usize)]) -> Value {
        let mut rows = vec![];
        for &(table, count) in sheets {
            for _ in 0..count {
                let n = rows.len() + 1;
                rows.push(json!([
                    format!("s{n}"),
                    table,
                    format!("A{n}"),
                    "value",
                    "text"
                ]));
            }
        }
        json!({"packet":"fixture","document":"doc",
            "sources":{"tables":[{"sheet":"A"},{"sheet":"B"}],"rows":rows}})
    }

    fn names(values: &Value) -> BTreeSet<String> {
        arr(values)
            .unwrap()
            .iter()
            .map(|v| s(v).unwrap().to_owned())
            .collect()
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|&n| n.to_owned()).collect()
    }

    #[test]
    fn declared_partitions_are_taken_as_they_are() {
        let declared = vec![json!({"sources":["s2"],"context":[]})];
        assert_eq!(
            partitions(&rows(&[(0, 30)]), &declared, 0, 1, 1, &json!({})).unwrap(),
            declared
        );
    }

    /// Each partition holds one sheet's rows, and its context is the first
    /// rows of the sheet and those just before it, never its own sources.
    #[test]
    fn partitions_keep_to_one_sheet_and_carry_the_rows_before_them_as_context() {
        let packet = rows(&[(0, 10), (1, 3), (0, 1)]);
        let regions = partitions(&packet, &[], 0, 4, usize::MAX, &json!({})).unwrap();
        let sources: Vec<BTreeSet<String>> = regions.iter().map(|r| names(&r["sources"])).collect();
        assert_eq!(
            sources,
            [
                set(&["s1", "s2", "s3", "s4"]),
                set(&["s5", "s6", "s7", "s8"]),
                set(&["s9", "s10", "s14"]),
                set(&["s11", "s12", "s13"]),
            ]
        );
        assert_eq!(
            names(&regions[0]["context"]),
            set(&["s5", "s6", "s7", "s8"])
        );
        assert_eq!(
            names(&regions[1]["context"]),
            set(&["s1", "s2", "s3", "s4"])
        );
        assert_eq!(
            names(&regions[2]["context"]),
            set(&["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8"])
        );
        assert_eq!(names(&regions[3]["context"]), BTreeSet::new());
        for region in &regions {
            assert!(names(&region["sources"]).is_disjoint(&names(&region["context"])));
        }
    }

    #[test]
    fn a_small_document_needs_no_partitions() {
        assert!(
            partitions(&rows(&[(0, 5), (1, 5)]), &[], 0, 10, usize::MAX, &json!({}))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            partitions(&rows(&[(0, 5), (1, 5)]), &[], 0, 9, usize::MAX, &json!({}))
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn a_row_without_a_table_index_cannot_be_partitioned() {
        let mut packet = rows(&[(0, 3)]);
        packet["sources"]["rows"][1][1] = json!("A");
        assert!(partitions(&packet, &[], 0, 1, usize::MAX, &json!({})).is_err());
    }

    fn full_packet() -> Value {
        json!({"packet":"full","document":"doc","sources":{"tables":[{"sheet":"A"},{"sheet":"B"}],
            "rows":[["s1",0,"A1","value","one"],["s2",0,"A2","value","two"],["s3",1,"A1","value","three"]]}})
    }

    /// A run whose document `doc` is the full packet above, with a partition
    /// task over `region`.
    fn requesting(root: &Path, region: Value) -> (Workflow, Task, Value) {
        let store = Store::open(root).unwrap();
        let full = full_packet();
        let scoped = scoped_packet(&full, &region, &json!({})).unwrap();
        let task = serde_json::from_value(json!({"id":"t","stage":"extract","state":"pending",
            "task":store.put(b"instructions").unwrap(),"document":"doc",
            "packet":store.put_json(&scoped).unwrap(),"partition":0}))
        .unwrap();
        let flow = Workflow {
            state: WorkflowState {
                packets: json!({"doc":store.put_json(&full).unwrap()}),
                ..WorkflowState::test_state()
            },
            store,
            validation_cache: Default::default(),
        };
        (flow, task, scoped)
    }

    fn request(scoped: &Value, tables: Value) -> Value {
        json!({"packet":scoped["packet"],"document":"doc","request_tables":tables,"reason":"Headers are on another sheet"})
    }

    #[test]
    fn requested_tables_join_the_context_but_never_the_sources() {
        let temp = tempfile::tempdir().unwrap();
        let (flow, task, scoped) = requesting(temp.path(), json!({"sources":["s1"],"context":[]}));
        let expanded = flow
            .expand_extraction(&task, &request(&scoped, json!([0, 1])))
            .unwrap();
        assert_eq!(expanded.partition, Some(0));
        assert_eq!(expanded.document.as_deref(), Some("doc"));
        assert_eq!(expanded.state, TaskState::Pending);
        let packet = flow.artifact(&expanded.packet).unwrap();
        assert_eq!(packet["scope"]["sources"], json!(["s1"]));
        assert_eq!(packet["scope"]["context"], json!(["s2", "s3"]));
        assert_eq!(packet["sources"]["rows"].as_array().unwrap().len(), 3);
        assert_eq!(packet["parent_packet"], "full");
        let text = String::from_utf8(flow.store.get(&expanded.task).unwrap()).unwrap();
        assert!(text.contains(s(&packet["packet"]).unwrap()));
    }

    #[test]
    fn a_context_request_must_add_rows_of_known_tables_to_the_current_packet() {
        let temp = tempfile::tempdir().unwrap();
        let (flow, task, scoped) =
            requesting(temp.path(), json!({"sources":["s1","s2"],"context":[]}));
        for (reply, message) in [
            (
                request(&json!({"packet":"another"}), json!([1])),
                "stale extraction context request",
            ),
            (
                request(&scoped, json!([2])),
                "unknown extraction context table",
            ),
            (
                request(&scoped, json!([0])),
                "requested context already supplied",
            ),
        ] {
            let error = flow.expand_extraction(&task, &reply).unwrap_err();
            assert!(format!("{error:#}").contains(message), "{message}");
        }
    }

    #[test]
    fn a_whole_document_task_cannot_ask_for_more_context() {
        let temp = tempfile::tempdir().unwrap();
        let (flow, mut task, _) = requesting(temp.path(), json!({"sources":["s1"],"context":[]}));
        task.packet = Some(flow.store.put_json(&full_packet()).unwrap());
        let error = flow
            .expand_extraction(&task, &request(&full_packet(), json!([1])))
            .unwrap_err();
        assert!(format!("{error:#}").contains("complete document already supplied"));
    }

    /// A run over a document of two sources with complete partition tasks
    /// whose replies are `replies`.
    fn partitioned(root: &Path, replies: &[Value]) -> (Workflow, Vec<Task>) {
        let store = Store::open(root).unwrap();
        let sources: Vec<Value> = ["enabled", "visible"]
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let location = format!("/sheets/0/cells/{i}/value");
                json!({"id":hash(&crate::data::encoded(&json!(["doc", location]))),
                    "document":"doc","location":location,"text":text,
                    "context":{"sheet":"表","cell":format!("A{}", i + 1),"row":i + 1,"column":1,"number_format":"General"}})
            })
            .collect();
        let input = json!({"schema_version":1,"structure_requirements":{"doc":[]},
            "revisions":{"doc":"a".repeat(64)},"warnings":[],"sources":sources});
        let typed: crate::specifications::Input = serde_json::from_value(input.clone()).unwrap();
        let packet = crate::semantic::packet(&typed, "doc").unwrap();
        let tasks = replies
            .iter()
            .enumerate()
            .map(|(i, reply)| {
                serde_json::from_value(json!({"id":format!("t{i}"),"stage":"extract","state":"complete",
                    "task":"unused","document":"doc","partition":i,"reply":store.put_json(reply).unwrap()}))
                .unwrap()
            })
            .collect();
        let flow = Workflow {
            state: WorkflowState {
                input: store.put_json(&input).unwrap(),
                packets: json!({"doc":store.put_json(&packet).unwrap()}),
                ..WorkflowState::test_state()
            },
            store,
            validation_cache: Default::default(),
        };
        (flow, tasks)
    }

    fn partition_reply(alias: &str, text: &str, module: &str, issue: &str) -> Value {
        json!({"packet":"partition","document":"doc","modules":{"app":module},"exclusions":[],"open_issues":[issue],
            "items":[{"key":"a","name":"a","section":"process","subject":"画面","property":"状態",
                "condition":{"basis":"unspecified"},"value":{"kind":"text","text":text},
                "statement":text,"evidence":[alias],
                "classification":{"category":"specification","module":"app","requirements":[],"related":[]}}]})
    }

    /// Partitions choose their keys alone, so the same key from two of them
    /// names two items.
    #[test]
    fn partition_replies_merge_under_keys_prefixed_by_their_partition() {
        let temp = tempfile::tempdir().unwrap();
        let (flow, tasks) = partitioned(
            temp.path(),
            &[
                partition_reply("s1", "enabled", "Application", "first"),
                partition_reply("s2", "visible", "Application", "second"),
            ],
        );
        let next = flow.extraction_candidate(&tasks).unwrap();
        let merged = flow.store.json(s(&next["doc"]).unwrap()).unwrap();
        let keys: Vec<&Value> = arr(&merged["items"])
            .unwrap()
            .iter()
            .map(|i| &i["key"])
            .collect();
        assert_eq!(keys, [&json!("p0_a"), &json!("p1_a")]);
        assert_eq!(
            merged["packet"],
            flow.store
                .json(s(&flow.state.packets["doc"]).unwrap())
                .unwrap()["packet"]
        );
        assert_eq!(merged["open_issues"], json!(["first", "second"]));
        assert_eq!(merged["modules"], json!({"app":"Application"}));
    }

    #[test]
    fn partitions_naming_one_module_differently_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let (flow, tasks) = partitioned(
            temp.path(),
            &[
                partition_reply("s1", "enabled", "Application", "first"),
                partition_reply("s2", "visible", "Another application", "second"),
            ],
        );
        let error = flow.extraction_candidate(&tasks).unwrap_err();
        assert!(format!("{error:#}").contains("module vocabulary conflict: app"));
    }

    /// Merged partitions are assessed as one reply: a source no partition
    /// states or excludes is reported as uncovered.
    #[test]
    fn merged_partitions_report_a_source_none_of_them_disposes_of() {
        let temp = tempfile::tempdir().unwrap();
        let (flow, tasks) = partitioned(
            temp.path(),
            &[
                partition_reply("s1", "enabled", "Application", "first"),
                partition_reply("s1", "enabled", "Application", "second"),
            ],
        );
        let next = flow.extraction_candidate(&tasks).unwrap();
        let issues = flow.validate_replies(&next).unwrap();
        assert!(
            arr(&issues)
                .unwrap()
                .iter()
                .any(|issue| issue["code"] == "uncovered_text"),
            "{issues}"
        );
    }
}
