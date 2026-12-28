//! Read-only interpretations of Office/PDF text and visual objects. Never used by writeback.
use crate::data::{Rejection, array, encoded, hash, immutable, read, string, under, write};
use crate::extraction::{Cell, CellKind, Extraction, Sheet};
use anyhow::{Context, Result, bail, ensure};
use clap::{Subcommand, ValueEnum};
use foldhash::{HashMap, HashSet};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
pub(crate) mod align;
mod carry;
mod context;
mod corrections;
mod edit;
mod grid;
mod inference;
mod model;
pub(crate) mod picture_text;
mod policy;
mod rebase;
mod relations;
pub use grid::Axes;
pub use model::{Element, ElementCell, Role, Structure, TextState};
pub use policy::{policy as requirement_policy, requirements};

pub fn schema() -> Value {
    serde_json::from_str(include_str!(
        "../../../contracts/document-structure-schema.json"
    ))
    .unwrap()
}

pub fn empty_corrections(extraction: &Extraction, extraction_hash: &str) -> Value {
    corrections::empty(extraction, extraction_hash)
}

pub fn validate_corrections(value: &Value) -> Result<()> {
    corrections::validate_journal(value)
}

/// Replays the correction `journal` on `extraction`, whose cells it names by
/// the identities of their rows and columns in `axes`.
pub fn replay_corrections(
    root: &Path,
    journal: &Value,
    extraction: &Extraction,
    axes: &Axes,
) -> Result<(Structure, Value)> {
    rebase::rebase(
        root,
        journal,
        extraction,
        &crate::extraction::hash(extraction)?,
        true,
        axes,
    )
}

/// The visuals of `extraction` with those the correction `journal` (null
/// for none) records in place, as [`replay_corrections`] gives them, without
/// inferring the tables of the extraction: what a content page writes of its
/// pictures.
pub fn replay_visuals(journal: &Value, extraction: &Extraction) -> Result<Vec<Value>> {
    rebase::visuals(journal, extraction)
}

/// [`replay_corrections`] for an extraction whose canonical hash the caller has
/// verified, such as the key of an inspected document.
pub fn replay_verified_corrections(
    root: &Path,
    journal: &Value,
    extraction: &Extraction,
    extraction_hash: &str,
    axes: &Axes,
) -> Result<(Structure, Value)> {
    rebase::rebase(root, journal, extraction, extraction_hash, true, axes)
}

/// [`replay_verified_corrections`] on the extraction of an earlier version of
/// the original, which has changed since: the interpretation the new version's
/// import carries from.
pub fn replay_earlier_corrections(
    root: &Path,
    journal: &Value,
    extraction: &Extraction,
    extraction_hash: &str,
    axes: &Axes,
) -> Result<(Structure, Value)> {
    rebase::rebase(root, journal, extraction, extraction_hash, false, axes)
}

/// How the row and column operations between two versions of an original
/// are known when an interpretation is carried from one to the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carrier {
    /// `documents apply` wrote them, so their positions and counts are exact.
    Apply,
    /// The original was edited outside ARP; they were found by aligning the
    /// rows and columns of the two extractions by their values.
    Alignment,
}

impl Carrier {
    pub fn name(self) -> &'static str {
        match self {
            Self::Apply => "apply",
            Self::Alignment => "alignment",
        }
    }
}

/// The row and column operations that turn the sheets of the extraction
/// `before` into those of `after`, found by aligning their values, for an
/// original edited outside ARP.
pub fn align_operations(
    before: &Extraction,
    after: &Extraction,
) -> Result<Vec<crate::excel::StructuralOperation>> {
    align::operations(before, after)
}

/// The addresses of the headings of each cell of `sheet`, by its address, as
/// the tables inferred from the sheet give them.
pub(crate) fn headings(
    sheet: &crate::extraction::Sheet,
) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
    inference::headings(sheet)
}

/// Carries `structure`, the interpretation of the extraction `before`, onto
/// `after`, the extraction of the original changed by `operations`. Returns
/// the correction journal for `after`, naming its cells by `axes`, and the
/// record of what moved, was added, removed or changed, and whether the review
/// was kept.
pub fn carry_corrections(
    root: &Path,
    structure: &Structure,
    before: &Extraction,
    after: &Extraction,
    operations: &[crate::excel::StructuralOperation],
    carrier: Carrier,
    axes: &Axes,
) -> Result<(Value, Value)> {
    carry::carry(root, structure, before, after, operations, carrier, axes)
}

/// The correction journal of `structure` on `extraction`, which names cells by
/// the identities of their rows and columns in `axes`.
pub fn record_corrections(
    root: &Path,
    extraction: &Extraction,
    structure: &Value,
    axes: &Axes,
) -> Result<Value> {
    corrections::record(root, extraction, structure, axes)
}

#[derive(Clone, ValueEnum)]
pub enum Decision {
    Accepted,
    Rejected,
}

#[derive(Subcommand)]
pub enum StructureCommand {
    /// Render an element or visual's Excel range to PNG and register it as
    /// evidence.
    ///
    /// Requires Windows and desktop Excel; does not save changes to the
    /// workbook.
    Render {
        #[arg(long)]
        extraction: PathBuf,
        #[arg(long)]
        structure: PathBuf,
        /// The ID of the element or visual to show, as read gives it.
        #[arg(long)]
        element: String,
        /// The ID the new region takes; omitted, the element's ID with the
        /// first number no region has, as sheet-1-table-1-region-1.
        #[arg(long)]
        id: Option<String>,
        /// New PNG path in the project outside .arp/; omitted,
        /// evidence/<document ID>/<region ID>.png (the reply's image_path).
        #[arg(long)]
        image: Option<String>,
        /// A1 range; omitted uses the visual's cell anchors, or the element sheet's UsedRange.
        #[arg(long)]
        range: Option<String>,
        #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=600))]
        timeout: u64,
    },
    /// Create a read-only interpretation YAML from Excel, DOCX, PPTX, PDF or HTML extraction.
    Init {
        #[arg(long)]
        extraction: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Validate source/image versions, cell references and review freshness.
    Check {
        #[arg(long)]
        extraction: PathBuf,
        #[arg(long)]
        structure: PathBuf,
    },
    /// Read a document's structure interpretation beside its original.
    ///
    /// Read the interpretation with the original: each sheet with its
    /// elements, whose cells hold the original's value and format beside their
    /// role and headers, its compact drawings and its visuals, and the
    /// verified image paths. A document too large for one response lists its
    /// sheets (sheets_listed) to read with --sheet; --full returns all of it.
    Read {
        #[arg(long)]
        extraction: PathBuf,
        #[arg(long)]
        structure: PathBuf,
        /// Return this sheet alone; repeat for several.
        #[arg(long)]
        sheet: Vec<String>,
        /// With one --sheet, return the cells in this range, as A1:H200, and
        /// the drawings anchored in it: for a sheet too large for one
        /// response (elements_listed).
        #[arg(long, requires = "sheet")]
        range: Option<String>,
        /// All sheets whatever the size, as --full gives.
        #[arg(skip)]
        whole: bool,
    },
    /// Batch upsert/remove elements and visuals against the revision returned
    /// by read.
    ///
    /// Validate the whole interpretation and reset review only when content
    /// changes.
    Edit {
        #[arg(long)]
        extraction: PathBuf,
        #[arg(long)]
        structure: PathBuf,
        /// JSON or YAML request matching structure schema --edit.
        #[arg(long)]
        input: PathBuf,
        /// Return validated before/after differences without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Register an existing PNG region on an element or visual; does not render Excel.
    Region {
        #[arg(long)]
        extraction: PathBuf,
        #[arg(long)]
        structure: PathBuf,
        /// The ID of the element or visual the image shows, as read gives it.
        #[arg(long)]
        element: String,
        /// The ID the new region takes; omitted, the element's ID with the
        /// first number no region has, as sheet-1-table-1-region-1.
        #[arg(long)]
        id: Option<String>,
        /// Repository-relative PNG path; keep evidence outside disposable work/cache directories.
        #[arg(long)]
        image: String,
        /// Cell range the image shows. Required for an element or a visual on a
        /// sheet; omitted for a visual not on a sheet, such as a Word picture.
        #[arg(long)]
        range: Option<String>,
        /// Normalized x,y,width,height in the supplied full image.
        #[arg(long, value_delimiter = ',', num_args = 4, default_value = "0,0,1,1")]
        bbox: Vec<f64>,
    },
    /// Record an actual review of this exact interpretation, including image hashes.
    Review {
        #[arg(long)]
        extraction: PathBuf,
        #[arg(long)]
        structure: PathBuf,
        #[arg(long, value_enum)]
        decision: Decision,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        reason: String,
    },
    /// Save the authoritative interpretation schema.
    Schema {
        #[arg(long)]
        out: PathBuf,
        /// Save the batch editing request schema instead of the interpretation schema.
        #[arg(long)]
        edit: bool,
    },
}

/// The hash a review binds: of the structure without its review, as
/// encoded, a cell at a time.
pub fn content_hash(structure: &Structure) -> String {
    crate::data::hash_encoded_lazy(structure.lazy(Some("review")))
        .expect("typed cells always encode")
}

/// [`content_hash`] of a structure given as JSON.
pub fn json_content_hash(value: &Value) -> String {
    // Hashed as encoded, without copying the structure to leave the review out.
    crate::data::hash_encoded_without(value, "review")
}

/// Gives the structure `value`, given as JSON, of a document moved to the
/// ID `document` with its original at the project path `path` that ID and
/// path. A review of the structure as it was stays one of it: nothing else
/// of it changes.
pub fn relocate(value: &mut Value, document: &str, path: &str) {
    let reviewed = value["review"]["content_hash"].is_string()
        && value["review"]["content_hash"] == json_content_hash(value);
    value["document"] = json!(document);
    value["source"]["path"] = json!(path);
    if reviewed {
        value["review"]["content_hash"] = json!(json_content_hash(value));
    }
}

/// The review hash ([`content_hash`]) `structure` has as the structure of
/// the document `document` with its original at the project path `path`.
pub fn content_hash_at(structure: &mut Structure, document: &str, path: &str) -> String {
    let saved = (
        std::mem::replace(&mut structure["document"], json!(document)),
        std::mem::replace(&mut structure["source"]["path"], json!(path)),
    );
    let hash = content_hash(structure);
    structure["document"] = saved.0;
    structure["source"]["path"] = saved.1;
    hash
}

fn validate_schema(value: &Value) -> Result<()> {
    // Compiled once: every replay validates the interpretation.
    static VALIDATOR: std::sync::LazyLock<jsonschema::Validator> = std::sync::LazyLock::new(|| {
        jsonschema::validator_for(&schema()).expect("embedded structure schema compiles")
    });
    let errors: Vec<_> = VALIDATOR
        .iter_errors(value)
        .map(|e| e.to_string())
        .collect();
    ensure!(
        errors.is_empty(),
        "invalid document structure: {}",
        errors.join("; ")
    );
    Ok(())
}

fn range(value: &str) -> Result<((u32, u32), (u32, u32))> {
    let (a, b) = value.split_once(':').unwrap_or((value, value));
    let a = crate::excel::coordinate(a)?;
    let b = crate::excel::coordinate(b)?;
    ensure!(a.0 <= b.0 && a.1 <= b.1, "reversed cell range");
    Ok((a, b))
}

fn contains(range: ((u32, u32), (u32, u32)), point: (u32, u32)) -> bool {
    (range.0.0..=range.1.0).contains(&point.0) && (range.0.1..=range.1.1).contains(&point.1)
}

/// `image` as a region holds it: relative to the project root, with `/`.
/// A path given whole, as agents give the path of a file they will open, is
/// taken when it lies in the project; one outside it is refused.
fn project_image(root: &Path, image: &str) -> Result<String> {
    let slashed = image.replace('\\', "/");
    if !Path::new(image).is_absolute() && !slashed.contains(':') {
        return Ok(slashed);
    }
    let plain = |path: &str| {
        path.replace('\\', "/")
            .trim_start_matches("//?/")
            .trim_end_matches('/')
            .to_owned()
    };
    let base = plain(&root.to_string_lossy());
    let given = plain(image);
    let inside = given.len() > base.len() + 1
        && given.is_char_boundary(base.len())
        && given[..base.len()].eq_ignore_ascii_case(&base)
        && given.as_bytes()[base.len()] == b'/';
    if !inside {
        return Err(Rejection(json!({"code":"invalid_request",
            "message":format!("--image takes the path of a PNG inside the project, relative to its root, as evidence/order-table.png: {image} is outside {base}")})).into());
    }
    Ok(given[base.len() + 1..].to_owned())
}

fn image_path(root: &Path, image: &str) -> Result<PathBuf> {
    let path = under(root, image)?;
    let relative = path
        .strip_prefix(root)?
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    ensure!(
        !relative.starts_with(".arp/cache/") && !relative.starts_with(".arp/work/"),
        "visual evidence must not be stored in disposable cache/work directories"
    );
    Ok(path)
}

fn png(root: &Path, image: &str) -> Result<Vec<u8>> {
    let path = image_path(root, image)?;
    ensure!(
        image.to_ascii_lowercase().ends_with(".png"),
        "visual evidence requires a PNG path"
    );
    ensure!(
        fs::metadata(&path)?.len() <= 64 * 1024 * 1024,
        "PNG exceeds size budget"
    );
    let bytes = fs::read(path)?;
    crate::excel::validate_image_asset("assets/evidence.png", &bytes)?;
    ensure!(
        bytes.len() >= 33
            && &bytes[12..16] == b"IHDR"
            && u32::from_be_bytes(bytes[16..20].try_into()?) > 0
            && u32::from_be_bytes(bytes[20..24].try_into()?) > 0,
        "PNG dimensions missing"
    );
    Ok(bytes)
}

fn extraction(path: &Path) -> Result<Extraction> {
    let value = crate::extraction::read(path)?;
    let extension = Path::new(string(&value["source"]["path"])?)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    ensure!(
        crate::document_source::structure_formats().contains(&extension.as_str()),
        "document structure requires Excel, Word, PPTX, PDF or HTML extraction"
    );
    context::assets(path, &value)?;
    Ok(value)
}

pub fn initialize(root: &Path, extraction: &Extraction) -> Result<Structure> {
    let extraction_hash = crate::extraction::hash(extraction)?;
    let value = inferred(root, extraction, &extraction_hash)?;
    ready_hashed(root, extraction, &extraction_hash, &value, true)?;
    Ok(value)
}

/// The unreviewed interpretation inferred from `extraction`, whose hash the caller supplies.
/// [`infer`] saved in the project's cache: every status, check, edit and
/// search refresh replays the corrections on the inferred interpretation, and
/// inferring the tables of a large sheet takes seconds. It depends on nothing
/// but the extraction, which `extraction_hash` names with the document and
/// original it records apart, and the program.
fn inferred(root: &Path, extraction: &Extraction, extraction_hash: &str) -> Result<Structure> {
    let arp = root.join(".arp");
    if !arp.is_dir() {
        return infer(extraction, extraction_hash);
    }
    let directory = crate::data::under(&arp, "cache/structure")?;
    let key = crate::data::hash(&crate::data::encoded(&json!({
        "program":crate::data::program()?,"extraction":extraction_hash,
        "document":extraction["document_id"],"source":extraction["source"]})));
    let path = directory.join(format!("{key}.json"));
    // Read as it is parsed: a large sheet's file, read whole first, took
    // nearly as much as the interpretation besides it.
    if let Some(saved) = std::fs::File::open(&path).ok().and_then(|file| {
        serde_json::from_reader(std::io::BufReader::with_capacity(1 << 16, file)).ok()
    }) {
        return Ok(saved);
    }
    let value = infer(extraction, extraction_hash)?;
    // An interpretation that cannot be saved is inferred again next time.
    // Written as it is encoded: a large sheet's took as much as the
    // interpretation itself.
    if crate::data::replace_cache_streamed(&path, |out| Ok(serde_json::to_writer(out, &value)?))
        .is_ok()
    {
        crate::data::keep_newest(&directory, INFERRED_KEPT);
    }
    Ok(value)
}

/// The inferred interpretations a project keeps.
const INFERRED_KEPT: usize = 16;

fn infer(extraction: &Extraction, extraction_hash: &str) -> Result<Structure> {
    let fields = json!({"schema_version":1,"document":extraction["document_id"],"source":{"path":extraction["source"]["path"],"sha256":extraction["source"]["sha256"]},
        "extraction_hash":extraction_hash,"regions":[],"visuals":policy::visuals(extraction)?,"review":{"status":"pending"}});
    Ok(Structure::new(fields, inference::elements(extraction)?))
}

/// What validation lists as unresolved, by state, as check and read tell it:
/// the cells whose role is unassigned and the visuals without a reading as
/// lists of IDs, and the cells not read by their element. A new
/// interpretation lists each of its cells.
fn unresolved_by_state(entries: &Value) -> Value {
    let mut states = serde_json::Map::new();
    for entry in entries.as_array().into_iter().flatten() {
        let state = entry["state"].as_str().unwrap_or("").to_owned();
        let group = states.entry(state).or_insert_with(|| json!({}));
        match (
            entry["element"].as_str(),
            entry.get("cell"),
            entry.get("visual"),
        ) {
            (Some(element), Some(cell), None) => {
                let cells = &mut group["elements"][element];
                if cells.is_null() {
                    *cells = json!([]);
                }
                cells.as_array_mut().unwrap().push(cell.clone());
            }
            (None, Some(id), None) | (None, None, Some(id)) => {
                let key = if entry.get("cell").is_some() {
                    "cells"
                } else {
                    "visuals"
                };
                if group[key].is_null() {
                    group[key] = json!([]);
                }
                group[key].as_array_mut().unwrap().push(id.clone());
            }
            _ => {
                let mut rest = entry.clone();
                if let Some(rest) = rest.as_object_mut() {
                    rest.remove("state");
                }
                if group["entries"].is_null() {
                    group["entries"] = json!([]);
                }
                group["entries"].as_array_mut().unwrap().push(rest);
            }
        }
    }
    Value::Object(states)
}

/// Validity is distinct from readiness: pending/unreadable cells remain inspectable.
pub fn validate(root: &Path, extraction: &Extraction, value: &Value) -> Result<Value> {
    validate_schema(value)?;
    validate_structure(root, extraction, &Structure::from_value(value.clone())?)
}

/// [`validate`] of a structure held typed.
pub fn validate_structure(
    root: &Path,
    extraction: &Extraction,
    structure: &Structure,
) -> Result<Value> {
    validate_hashed(
        root,
        extraction,
        &crate::extraction::hash(extraction)?,
        structure,
        true,
    )
}

/// [`validate`] against the already computed hash of `extraction`. `current`
/// requires the original to be still the one extracted; an earlier version's
/// interpretation, read to carry it onto the new one, is validated without.
fn validate_hashed(
    root: &Path,
    extraction: &Extraction,
    extraction_hash: &str,
    value: &Structure,
    current: bool,
) -> Result<Value> {
    let mut unresolved = Unresolved {
        listed: true,
        ..Unresolved::default()
    };
    let (reviewed, fingerprint) = verify(
        root,
        extraction,
        extraction_hash,
        value,
        current,
        &mut unresolved,
    )?;
    let fingerprint = fingerprint.expect("a listing verification hashes the content");
    Ok(
        json!({"valid":true,"ready":reviewed && unresolved.count == 0,"review_current":value["review"]["content_hash"] == fingerprint,
        "content_hash":fingerprint,"unresolved":unresolved.entries}),
    )
}

/// Whether `value` is ready, validated as [`validate_hashed`] validates it
/// but without listing what is unresolved: replay reads only this, and a new
/// interpretation of a large document lists each of its cells.
fn ready_hashed(
    root: &Path,
    extraction: &Extraction,
    extraction_hash: &str,
    value: &Structure,
    current: bool,
) -> Result<bool> {
    let mut unresolved = Unresolved::default();
    let (reviewed, _) = verify(
        root,
        extraction,
        extraction_hash,
        value,
        current,
        &mut unresolved,
    )?;
    Ok(reviewed && unresolved.count == 0)
}

/// What validation finds unresolved: counted, and listed when `listed`.
#[derive(Default)]
struct Unresolved {
    listed: bool,
    count: usize,
    entries: Vec<Value>,
}

impl Unresolved {
    fn push(&mut self, entry: impl FnOnce() -> Value) {
        self.count += 1;
        if self.listed {
            self.entries.push(entry());
        }
    }
}

/// The checks of [`validate_hashed`], noting in `unresolved` what is left to
/// resolve. Returns whether the review is accepted for the content, and the
/// content's hash when `unresolved` lists or the review is accepted.
fn verify(
    root: &Path,
    extraction: &Extraction,
    extraction_hash: &str,
    value: &Structure,
    current: bool,
    unresolved: &mut Unresolved,
) -> Result<(bool, Option<String>)> {
    value.check(validate_schema)?;
    relations::validate_elements(&value.elements, &value.fields)?;
    ensure!(
        value["document"] == extraction["document_id"]
            && value["source"]["path"] == extraction["source"]["path"]
            && value["source"]["sha256"] == extraction["source"]["sha256"]
            && value["extraction_hash"] == extraction_hash,
        "structure/extraction version mismatch"
    );
    if current {
        let original = under(root, string(&value["source"]["path"])?)?;
        // Read a part at a time: an original can be large.
        ensure!(
            crate::data::hash_file(&original, false)? == value["source"]["sha256"],
            "original changed; re-import and reinterpret"
        );
    }
    let sheets: BTreeMap<_, _> = extraction
        .sheets
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s))
        .collect();
    let mut regions = BTreeMap::new();
    for r in array(&value["regions"])? {
        let id = string(&r["id"])?;
        ensure!(regions.insert(id, r).is_none(), "duplicate region ID");
        // A region without a sheet is an image of a visual not on a sheet; the
        // visual checks bind it, and no element can use it.
        if let Some(sheet) = r.get("sheet") {
            ensure!(sheets.contains_key(string(sheet)?), "unknown region sheet");
            range(string(&r["range"])?)?;
        }
        ensure!(
            r["source_sha256"] == value["source"]["sha256"],
            "image region belongs to another original version"
        );
        ensure!(
            hash(&png(root, string(&r["image"])?)?) == r["image_sha256"],
            "image hash mismatch"
        );
        let b: Vec<_> = array(&r["bbox"])?
            .iter()
            .map(|n| n.as_f64().unwrap())
            .collect();
        ensure!(
            b[2] > 0.0 && b[3] > 0.0 && b[0] + b[2] <= 1.0 && b[1] + b[3] <= 1.0,
            "image bbox outside image"
        );
    }
    let elements = &value.elements;
    let mut ids = repeated_ids(elements).then(|| {
        let cell_count: usize = elements.iter().map(|e| e.cells.len()).sum();
        HashSet::with_capacity_and_hasher(elements.len() + cell_count, Default::default())
    });
    for entry in policy::validate_visuals(extraction, &value.fields)? {
        unresolved.push(|| entry);
    }
    // Built once per sheet: a sheet holds many elements, each looking up its cells.
    let mut sheet_cells: HashMap<&str, SheetCells<'_>> = HashMap::default();
    for element in elements {
        let id = string(&element["id"])?;
        ensure!(
            ids.as_mut().is_none_or(|ids| ids.insert(id)),
            "duplicate element/cell ID"
        );
        let sheet_name = string(&element["sheet"])?;
        let sheet = sheets.get(sheet_name).context("unknown element sheet")?;
        let original_cells = sheet_cells
            .entry(sheet_name)
            .or_insert_with(|| SheetCells::new(sheet));
        let cells = &element.cells;
        // The cells by ID, the last of an ID: their places in the order of
        // their IDs, as an element of a large table has a cell for each of its
        // values.
        let mut by_id: Vec<u32> = (0..cells.len() as u32).collect();
        by_id.sort_unstable_by(|&a, &b| {
            cells[a as usize]
                .id()
                .cmp(cells[b as usize].id())
                .then(b.cmp(&a))
        });
        by_id.dedup_by(|a, b| cells[*a as usize].id() == cells[*b as usize].id());
        let local = |id: &str| {
            by_id
                .binary_search_by(|&at| (*cells[at as usize].id()).cmp(id))
                .ok()
                .map(|at| by_id[at] as usize)
        };
        let evidence: Vec<_> = array(&element["evidence"])?
            .iter()
            .map(|id| {
                let r = *regions.get(string(id)?).context("unknown image region")?;
                ensure!(r["sheet"] == sheet_name, "image region on different sheet");
                range(string(&r["range"])?)
            })
            .collect::<Result<_>>()?;
        let vision = element["reading"]["method"] == "vision";
        if vision {
            ensure!(
                !evidence.is_empty(),
                "vision reading requires image evidence"
            );
        }
        for cell in cells {
            let id = cell.id();
            ensure!(
                ids.as_mut().is_none_or(|ids| ids.insert(id)),
                "duplicate element/cell ID: {id}"
            );
            let address = cell.address();
            let point = crate::excel::coordinate(address)?;
            let found = original_cells.find(address, point);
            ensure!(
                original_cells.own(address, found),
                "cell belongs to multiple elements: {id}"
            );
            if vision {
                ensure!(
                    evidence.iter().any(|r| contains(*r, point)),
                    "vision cell outside supplied image regions: {id}"
                );
            }
            let original = found.map(|at| original_cells.cell(at));
            let text = original.map(|c| c.value());
            match cell.text_state {
                TextState::Read => ensure!(
                    text.is_some_and(|t| !t.is_null() && t.as_str().is_none_or(|s| !s.is_empty()))
                        || original.is_some_and(|c| c.formula().is_some()),
                    "read cell has no captured text; OCR cannot become an exact source quote: {id}"
                ),
                TextState::Empty => ensure!(
                    text.is_none_or(|t| t.is_null() || t == "")
                        && original.is_none_or(|c| c.formula().is_none()),
                    "empty cell contains original content: {id}"
                ),
                _ => unresolved.push(
                    || json!({"element":element["id"],"cell":id,"state":cell.text_state.as_str()}),
                ),
            }
            if cell.role == Role::Unassigned {
                unresolved.push(|| json!({"cell":id,"state":"unassigned_role"}));
            }
            for header in &cell.headers {
                let h = local(header).with_context(|| {
                    format!("header must reference a cell in the same element: {header} of {id}")
                })?;
                ensure!(
                    cells[h].role.heads(),
                    "header target is not a header: {header}, a header of {id}, must be a row_header or column_header"
                );
            }
        }
        // Iterative traversal avoids recursive overflow for deeply nested
        // headers. A cell is finished once all its headers are, and is not
        // followed again, so a header repeated down a long table is read once
        // rather than from every record; a header still on the path is a cycle.
        // Whether there is a cycle does not depend on the order cells are visited.
        // Cells are visited in their order, which reads them where they lie in
        // memory, and the path keeps the headers of each cell on it.
        // Each cell by its place: not yet visited, on the path, or finished.
        let (on_path, finished) = (1u8, 2u8);
        let mut visited = vec![0u8; cells.len()];
        let mut path: Vec<(usize, usize)> = vec![];
        for start in 0..cells.len() {
            if visited[start] != 0 {
                continue;
            }
            visited[start] = on_path;
            path.push((start, 0));
            while let Some(top) = path.last_mut() {
                let (current, next) = *top;
                let Some(h) = cells[current].headers.get(next) else {
                    visited[current] = finished;
                    path.pop();
                    continue;
                };
                top.1 += 1;
                let h = local(h).expect("the headers of the cells are checked above");
                ensure!(
                    visited[h] != on_path,
                    "cyclic header relationship: {}",
                    cells[h].id()
                );
                if visited[h] == 0 {
                    visited[h] = on_path;
                    path.push((h, 0));
                }
            }
        }
    }
    // A structure edit cannot silently drop captured cells, including formulas/notes.
    for (name, sheet) in &sheets {
        for (at, cell) in sheet.cells.iter().enumerate() {
            ensure!(
                sheet_cells
                    .get(name)
                    .is_some_and(|cells| cells.owns(at as u32)),
                "structure omits original cell {}!{}",
                name,
                json!(cell.address())
            );
        }
    }
    // Hashed only to be listed or to accept a review: the structure of a
    // large sheet has a cell for each of its values.
    let accepted = value["review"]["status"] == "accepted";
    let fingerprint = (unresolved.listed || accepted).then(|| content_hash(value));
    let reviewed = accepted && value["review"]["content_hash"].as_str() == fingerprint.as_deref();
    Ok((reviewed, fingerprint))
}

/// Whether two IDs of the elements and their cells may be the same: whether
/// two have the same hash. A large table has an ID for each of its values,
/// and their hashes in order take a fraction of the room a set of the IDs
/// takes; the set is made, to find which ID repeats first, only when two
/// hashes are the same. An element ID that is not text is left to the checks.
fn repeated_ids(elements: &[Element]) -> bool {
    let cell_count: usize = elements.iter().map(|e| e.cells.len()).sum();
    may_repeat(
        elements.len() + cell_count,
        elements.iter().flat_map(|element| {
            element["id"]
                .as_str()
                .into_iter()
                .chain(element.cells.iter().map(|cell| cell.id()))
        }),
    )
}

/// Whether two of `count` texts `texts` may be the same: whether two have
/// the same hash, which their hashes in order tell in a fraction of the room
/// a set of the texts takes.
fn may_repeat<'a>(count: usize, texts: impl Iterator<Item = &'a str>) -> bool {
    use std::hash::BuildHasher;
    let state = foldhash::fast::FixedState::default();
    let mut hashes = Vec::with_capacity(count);
    hashes.extend(texts.map(|text| state.hash_one(text)));
    hashes.sort_unstable();
    hashes.windows(2).any(|pair| pair[0] == pair[1])
}

/// The cells of a sheet by address, the last of an address, with whether an
/// element owns each: found by halves among them in order, as a large sheet
/// has a cell for each of its values, and a map of them took several times
/// the room.
struct SheetCells<'a> {
    sheet: &'a Sheet,
    /// The cells by the row and column their addresses name, when each names
    /// one no other cell's does: compared as numbers rather than as text.
    places: Option<Places>,
    /// The cells in the order of their addresses otherwise.
    addresses: Vec<u32>,
    /// Whether an element owns each cell, by its number.
    owned: Vec<bool>,
    /// The addresses owned that no cell of the sheet has.
    others: HashSet<&'a str>,
}

/// The rows and columns of the cells of a sheet, in order, and the cell of
/// each: a sheet lists its cells in that order, and then the place of each in
/// the order is its number.
struct Places {
    keys: Vec<u64>,
    /// The number of the cell of each, when the cells are in another order.
    cells: Option<Vec<u32>>,
}

/// The row and column of a cell, as one number in their order.
fn place_key((column, row): (u32, u32)) -> u64 {
    (u64::from(row) << 32) | u64::from(column)
}

impl<'a> SheetCells<'a> {
    fn new(sheet: &'a Sheet) -> Self {
        let cells = &sheet.cells;
        let places = cells
            .iter()
            .map(|cell| Some(place_key(crate::excel::coordinate(cell.address()).ok()?)))
            .collect::<Option<Vec<_>>>()
            .map(|keys| {
                if keys.is_sorted() {
                    return Places { keys, cells: None };
                }
                let mut pairs: Vec<(u64, u32)> = keys.into_iter().zip(0..).collect();
                pairs.sort_unstable();
                let (keys, cells) = pairs.into_iter().unzip();
                Places {
                    keys,
                    cells: Some(cells),
                }
            })
            .filter(|places| places.keys.windows(2).all(|pair| pair[0] != pair[1]));
        let addresses = if places.is_some() {
            vec![]
        } else {
            let address = |at: u32| cells.get(at as usize).expect("a cell").address();
            let mut order: Vec<u32> = (0..cells.len() as u32).collect();
            order.sort_unstable_by(|&a, &b| address(a).cmp(address(b)).then(b.cmp(&a)));
            order.dedup_by(|a, b| address(*a) == address(*b));
            order
        };
        Self {
            sheet,
            places,
            addresses,
            owned: vec![false; cells.len()],
            others: HashSet::default(),
        }
    }

    fn cell(&self, at: u32) -> Cell<'a> {
        self.sheet
            .cells
            .get(at as usize)
            .expect("a cell of the sheet")
    }

    /// The number of the cell at `address`, the row and column `point`.
    fn find(&self, address: &str, point: (u32, u32)) -> Option<u32> {
        match &self.places {
            Some(places) => {
                let at = places.keys.binary_search(&place_key(point)).ok()?;
                let at = places.cells.as_ref().map_or(at as u32, |cells| cells[at]);
                (self.cell(at).address() == address).then_some(at)
            }
            None => self.find_address(address),
        }
    }

    fn find_address(&self, address: &str) -> Option<u32> {
        let at = self
            .addresses
            .binary_search_by(|&at| self.cell(at).address().cmp(address))
            .ok()?;
        Some(self.addresses[at])
    }

    /// Notes that an element owns `address`, the cell `found` if any: whether
    /// none did.
    fn own(&mut self, address: &'a str, found: Option<u32>) -> bool {
        match found {
            Some(at) => !std::mem::replace(&mut self.owned[at as usize], true),
            None => self.others.insert(address),
        }
    }

    /// Whether an element owns the address of the cell numbered `at`.
    fn owns(&self, at: u32) -> bool {
        let found = match self.places {
            Some(_) => Some(at),
            None => self.find_address(self.cell(at).address()),
        };
        found.is_some_and(|at| self.owned[at as usize])
    }
}

pub fn execute(root: &Path, command: StructureCommand) -> Result<Value> {
    match command {
        StructureCommand::Edit {
            extraction,
            structure,
            input,
            dry_run,
        } => edit::execute(root, &extraction, &structure, &input, dry_run),
        StructureCommand::Render {
            extraction: path,
            structure,
            element,
            id,
            image,
            range: cell_range,
            timeout,
        } => {
            let ext = extraction(&path)?;
            let image = image.map(|image| project_image(root, &image)).transpose()?;
            ensure!(
                crate::document_source::is_excel(&policy::extension(&ext)),
                "automatic rendering requires Excel; register externally rendered PNGs with structure region"
            );
            let before = read(&structure, None)?;
            validate(root, &ext, &before)?;
            let collection = target_collection(&before, &element)?;
            let id = region_id(&before, &element, id)?;
            let image = match image {
                Some(image) => image,
                None => default_image(string(&before["document"])?, &id),
            };
            let e = array(&before[collection])?
                .iter()
                .find(|e| e["id"] == element)
                .context("unknown element")?;
            let cell_range = if cell_range.is_none() && collection == "visuals" {
                Some(context::visual_range(&ext, e)?)
            } else {
                cell_range
            };
            if let Some(r) = &cell_range {
                range(r)?;
            }
            let image_file = image_path(root, &image)?;
            ensure!(
                image.to_ascii_lowercase().ends_with(".png") && !image_file.exists(),
                "render requires a new PNG path"
            );
            let original = under(root, string(&before["source"]["path"])?)?;
            let place = crate::excel::SheetPlace {
                sheet: string(&e["sheet"])?,
                range: cell_range.as_deref(),
                rows: None,
                widen: false,
            };
            let (bytes, rendering) = crate::excel::render(&original, &place, timeout, false)?;
            let actual_range = string(&rendering["range"])?;
            range(actual_range)?;
            ensure!(
                read(&structure, None)? == before,
                "structure changed during rendering; output discarded"
            );
            validate(root, &ext, &before)?;
            immutable(&image_file, &bytes)?;
            // Bind to the sheet actually rendered, not to an element reloaded
            // after another editor might have moved it to a different sheet.
            let mut adopted = before.clone();
            adopted[collection]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|e| e["id"] == element)
                .unwrap()["evidence"]
                .as_array_mut()
                .unwrap()
                .push(json!(id));
            adopted["regions"].as_array_mut().unwrap().push(json!({
                "id":id,"sheet":rendering["sheet"],"range":actual_range,"image":image,
                "image_sha256":hash(&bytes),"source_sha256":before["source"]["sha256"],"bbox":[0.0,0.0,1.0,1.0]
            }));
            adopted["review"] = json!({"status":"pending"});
            let mut result = validate(root, &ext, &adopted)?;
            ensure!(
                read(&structure, None)? == before,
                "structure changed before image registration; PNG was saved but not registered"
            );
            write(&structure, &adopted)?;
            // What an edit after this one names: the region changed it.
            result["revision"] = json!(hash(&encoded(&adopted)));
            result["rendering"] = rendering;
            result["region"] = json!(id);
            result["image_path"] = json!(image_file);
            result["image_sha256"] = json!(hash(&bytes));
            Ok(result)
        }
        StructureCommand::Schema { out, edit } => {
            let schema = if edit { edit::schema() } else { schema() };
            immutable(&out, &encoded(&schema))?;
            Ok(json!({"schema":out}))
        }
        StructureCommand::Init {
            extraction: path,
            out,
        } => {
            let ext = extraction(&path)?;
            ensure!(!out.exists(), "structure output already exists");
            let structure = initialize(root, &ext)?;
            crate::data::write_lazy(&out, structure.lazy(None))?;
            Ok(json!({"structure":out,"state":"needs_review"}))
        }
        StructureCommand::Check {
            extraction: path,
            structure,
        } => {
            let ext = extraction(&path)?;
            let value = read(&structure, None)?;
            let mut report = validate(root, &ext, &value)?;
            report["revision"] = json!(hash(&encoded(&value)));
            report["unresolved"] = unresolved_by_state(&report["unresolved"]);
            Ok(report)
        }
        StructureCommand::Read {
            extraction: path,
            structure,
            sheet,
            range,
            whole,
        } => {
            let ext = extraction(&path)?;
            let value = read(&structure, None)?;
            let mut report = validate(root, &ext, &value)?;
            report["revision"] = json!(hash(&encoded(&value)));
            report["unresolved"] = unresolved_by_state(&report["unresolved"]);
            context::read(
                root,
                &path,
                &ext,
                value,
                &mut report,
                &sheet,
                range.as_deref(),
                whole,
            )?;
            Ok(report)
        }
        StructureCommand::Region {
            extraction: path,
            structure,
            element,
            id,
            image,
            range: cell_range,
            bbox,
        } => {
            let ext = extraction(&path)?;
            let image = project_image(root, &image)?;
            let mut value = read(&structure, None)?;
            validate(root, &ext, &value)?;
            let collection = target_collection(&value, &element)?;
            let id = region_id(&value, &element, id)?;
            let image_hash = hash(&png(root, &image)?);
            let e = value[collection]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|e| e["id"] == element)
                .context("unknown element")?;
            // A visual not on a sheet (a Word picture) has no range to show:
            // its region is an image of the picture itself.
            let place = match (&e["sheet"], cell_range) {
                (Value::Null, None) => None,
                (Value::Null, Some(_)) => bail!("{element} is not on a sheet; omit --range"),
                (_, None) => bail!("--range is required for {element}, which is on a sheet"),
                (sheet, Some(cell_range)) => Some((sheet.clone(), cell_range)),
            };
            e["evidence"].as_array_mut().unwrap().push(json!(id));
            let mut region = json!({"id":id,"image":image,"image_sha256":image_hash,
                "source_sha256":value["source"]["sha256"],"bbox":bbox});
            if let Some((sheet, cell_range)) = place {
                region["sheet"] = sheet;
                region["range"] = json!(cell_range);
            }
            value["regions"].as_array_mut().unwrap().push(region);
            value["review"] = json!({"status":"pending"});
            let mut report = validate(root, &ext, &value)?;
            write(&structure, &value)?;
            report["revision"] = json!(hash(&encoded(&value)));
            report["region"] = json!(id);
            Ok(report)
        }
        StructureCommand::Review {
            extraction: path,
            structure,
            decision,
            actor,
            reason,
        } => {
            let ext = extraction(&path)?;
            let mut value = read(&structure, None)?;
            let report = validate(root, &ext, &value)?;
            if matches!(decision, Decision::Accepted) {
                let unresolved = array(&report["unresolved"])?;
                if !unresolved.is_empty() {
                    // The first of them, by state: a new interpretation lists
                    // each of its cells.
                    const LISTED: usize = 40;
                    let listed: Vec<Value> = unresolved.iter().take(LISTED).cloned().collect();
                    return Err(Rejection(json!({"code":"unresolved_remain",
                        "message":"accepted is recorded for an interpretation with nothing unresolved, and unresolved lists what remains: cells whose role is unassigned, cells not examined or unreadable, visuals without a reading. They are resolved with spec structure edit, which is the author's work; a reviewer returns them to the author, or records --decision rejected with them as the reason",
                        "unresolved_total":unresolved.len(),
                        "unresolved":unresolved_by_state(&json!(listed))})).into());
                }
            }
            value["review"] = json!({"status":if matches!(decision,Decision::Accepted) {"accepted"} else {"rejected"},"content_hash":json_content_hash(&value),"actor":actor,"reason":reason});
            let report = validate(root, &ext, &value)?;
            write(&structure, &value)?;
            Ok(report)
        }
    }
}

fn target_collection(value: &Value, id: &str) -> Result<&'static str> {
    let matches: Vec<_> = ["elements", "visuals"]
        .into_iter()
        .filter(|key| {
            value[*key]
                .as_array()
                .is_some_and(|items| items.iter().any(|e| e["id"] == id))
        })
        .collect();
    if matches.is_empty() {
        // The IDs it could be, as far as a reply holds them.
        const LISTED: usize = 60;
        let ids: Vec<&Value> = ["elements", "visuals"]
            .into_iter()
            .flat_map(|key| value[key].as_array().into_iter().flatten())
            .map(|e| &e["id"])
            .collect();
        return Err(Rejection(json!({"code":"target_not_found",
            "message":format!("--element takes the ID of an element or a visual of the interpretation, as spec structure read gives them, and {id} is none of them"),
            "accepted":ids.iter().take(LISTED).collect::<Vec<_>>(),
            "accepted_total":ids.len()})).into());
    }
    ensure!(
        matches.len() == 1,
        "{id} is the ID of both an element and a visual"
    );
    Ok(matches[0])
}

/// Where the image of the new region `id` of `document` goes when no path is
/// given: by the document ID, as originals of one name lie in many folders.
fn default_image(document: &str, id: &str) -> String {
    format!("evidence/{document}/{id}.png")
}

/// The ID of the region a command adds to `structure` for `element`: `given`,
/// refused when a region has it, or the element's ID with the first number
/// no region has.
fn region_id(structure: &Value, element: &str, given: Option<String>) -> Result<String> {
    let regions = array(&structure["regions"])?;
    let Some(id) = given else {
        return Ok((1..)
            .map(|n| format!("{element}-region-{n}"))
            .find(|id| !regions.iter().any(|r| r["id"] == *id))
            .unwrap());
    };
    ensure!(
        !id.trim().is_empty() && id == id.trim(),
        "nonempty, trimmed region ID required"
    );
    if let Some(region) = regions.iter().find(|r| r["id"] == id) {
        return Err(Rejection(json!({"code":"region_exists",
            "message":format!("--id names the region this command adds, and {id} is a region already, which region gives: open its image instead of drawing the same range again. For another image, leave --id out"),
            "region":{"id":id,"image":region["image"],"sheet":region["sheet"],"range":region["range"]}})).into());
    }
    Ok(id)
}

/// Attach reviewed interpretations as context without replacing any original source text.
pub fn apply(
    root: &Path,
    paths: &[PathBuf],
    extractions: &[PathBuf],
    input: &mut crate::specifications::Input,
) -> Result<()> {
    let mut seen = BTreeSet::new();
    // The extractions read so far, by the first of each document: each is
    // read in order once while looking for one, rather than again for each
    // structure, and only the one found is kept.
    let mut documents: HashMap<String, usize> = HashMap::default();
    let mut read_up_to = 0;
    for path in paths {
        let value = read(path, None)?;
        validate_schema(&value)?;
        let document = string(&value["document"])?;
        ensure!(
            seen.insert(document.to_owned()),
            "duplicate document structure"
        );
        let mut found = None;
        if let Some(&at) = documents.get(document) {
            found = Some((at, crate::extraction::read(&extractions[at])?));
        }
        while found.is_none() && read_up_to < extractions.len() {
            let at = read_up_to;
            let ext = crate::extraction::read(&extractions[at])?;
            read_up_to += 1;
            if let Some(id) = ext["document_id"].as_str() {
                documents.entry(id.to_owned()).or_insert(at);
            }
            if ext["document_id"] == document {
                found = Some((at, ext));
            }
        }
        let (at, ext) = found.context("structure document missing from capture")?;
        context::assets(&extractions[at], &ext)?;
        attach(root, &ext, &value, input)?;
    }
    Ok(())
}

pub fn attach(
    root: &Path,
    extraction: &Extraction,
    structure: &Value,
    input: &mut crate::specifications::Input,
) -> Result<()> {
    let document = string(&structure["document"])?;
    ensure!(
        extraction["document_id"] == document,
        "structure document missing from capture"
    );
    let report = validate(root, extraction, structure)?;
    ensure!(
        report["ready"] == true,
        "structure requires current accepted review and complete reading"
    );
    input.revisions.insert(
        document.into(),
        hash(&encoded(&Value::Array(vec![
            extraction.to_value(),
            structure.clone(),
        ]))),
    );
    input.structures.insert(document.into(), structure.clone());
    Ok(())
}

pub fn sheet_context(value: &Value, sheet: &str) -> Value {
    json!({"document":value["document"],"source":value["source"],"review":value["review"],
        "elements":value["elements"].as_array().unwrap().iter().filter(|e| e["sheet"] == sheet).collect::<Vec<_>>(),
        "regions":value["regions"].as_array().unwrap().iter().filter(|r| r["sheet"].is_null() || r["sheet"] == sheet).collect::<Vec<_>>(),
        "visuals":value["visuals"].as_array().unwrap().iter().filter(|v| v["sheet"].is_null() || v["sheet"] == sheet).collect::<Vec<_>>()})
}

pub fn validate_snapshot(document: &str, value: &Value) -> Result<()> {
    validate_schema(value)?;
    relations::validate_elements(array(&value["elements"])?, value)?;
    ensure!(
        value["document"] == document
            && value["review"]["status"] == "accepted"
            && value["review"]["content_hash"] == json_content_hash(value),
        "invalid or stale structure snapshot"
    );
    ensure!(
        array(&value["visuals"])?.iter().all(policy::visual_ready),
        "unresolved visual/OCR snapshot"
    );
    for element in array(&value["elements"])? {
        for cell in array(&element["cells"])? {
            ensure!(
                cell["role"] != "unassigned"
                    && ["read", "empty"].contains(&string(&cell["text_state"])?),
                "unresolved structure snapshot"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(id: &str, cells: &[&str]) -> Element {
        Element::from_value(json!({"id":id,"kind":"table","sheet":"S","cells":cells.iter().map(|cell|
            json!({"id":cell,"address":"A1","role":"data","headers":[],"text_state":"read"})).collect::<Vec<_>>()}))
        .unwrap()
    }

    #[test]
    fn images_of_originals_of_one_name_go_to_folders_of_their_own() {
        assert_eq!(
            default_image("販売/a.xlsx", "r1"),
            "evidence/販売/a.xlsx/r1.png"
        );
        assert_ne!(
            default_image("販売/a.xlsx", "r1"),
            default_image("購買/a.xlsx", "r1")
        );
    }

    #[test]
    fn ids_repeat_only_when_two_are_the_same_across_elements_and_cells() {
        let unique = [element("t1", &["c1", "c2"]), element("t2", &["c3"])];
        assert!(!repeated_ids(&unique));
        assert!(repeated_ids(&[element("t1", &["c1", "c1"])]));
        assert!(repeated_ids(&[element("t1", &["c1"]), element("c1", &[])]));
        assert!(repeated_ids(&[element("t1", &[]), element("t2", &["t1"])]));
    }

    #[test]
    fn a_sheet_finds_its_cells_by_place_in_any_order_and_by_address_when_places_repeat() {
        let extraction = crate::extraction::sample(json!({"sheets":[
            {"name":"Rows","cells":[{"address":"A1"},{"address":"B1"},{"address":"A2"}]},
            {"name":"Shuffled","cells":[{"address":"B2"},{"address":"A1"},{"address":"A2"}]},
            {"name":"Repeated","cells":[{"address":"A1"},{"address":"B1"},{"address":"A1"}]}
        ]}));
        let find = |cells: &SheetCells, address: &str| {
            cells.find(address, crate::excel::coordinate(address).unwrap())
        };
        let rows = SheetCells::new(&extraction.sheets[0]);
        assert!(rows.places.as_ref().is_some_and(|p| p.cells.is_none()));
        assert_eq!(
            ["A1", "B1", "A2", "B2"].map(|a| find(&rows, a)),
            [Some(0), Some(1), Some(2), None]
        );
        let shuffled = SheetCells::new(&extraction.sheets[1]);
        assert!(shuffled.places.as_ref().is_some_and(|p| p.cells.is_some()));
        assert_eq!(
            ["B2", "A1", "A2", "B1"].map(|a| find(&shuffled, a)),
            [Some(0), Some(1), Some(2), None]
        );
        let mut repeated = SheetCells::new(&extraction.sheets[2]);
        assert!(repeated.places.is_none());
        assert_eq!(find(&repeated, "A1"), Some(2));
        assert!(repeated.own("A1", Some(2)));
        assert!(repeated.owns(0) && !repeated.owns(1) && repeated.owns(2));
    }
}
