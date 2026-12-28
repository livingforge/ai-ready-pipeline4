mod mapping;
mod move_edit;
use mapping::*;
mod adoption;
mod approval;
pub use adoption::Batch;
mod compare;
mod diagrams;
mod diff;
mod export;
mod history;
/// The file --export or export --out stands for when given without one: the
/// original's name in .arp/cache/export, numbered past earlier exports.
pub const AUTO_EXPORT: &str = "<auto>";
mod import;
use import::{Carry, extension};
pub use import::{Converter, Remover, Unprotection};
mod inspection;
mod result_cache;
pub mod search;
mod sheet_edit;
mod status_cache;
mod table_add;
mod table_again;
#[cfg(test)]
mod test_project;
pub use setting_batch::{BatchRefusal, CellSetting, SettingBatch, Unwritten};
pub(crate) use sheet_edit::date_serial;
pub use sheet_edit::{Axis, EditKind, Position, SheetEdit, typed_date};
mod elements;
pub(crate) use elements::{CONTENT_VERSION, Description};
mod cell_edit;
mod copy_edit;
mod drawing_add;
mod drawing_edit;
mod export_confirmation;
mod format_edit;
mod identity;
mod image_edit;
mod layout;
mod link_check;
mod picture_edit;
pub(crate) use layout::{
    Layout, LayoutSheet, Line, Lines, Meta, MetaCell, MetaRow, MetaTableFields, MetaText, Short,
    metadata_from, metadata_value,
};
mod object_edit;
mod ocr_words;
mod operation_edit;
mod reading;
mod relocation;
mod render;
mod renumber;
mod script_store;
mod setting_batch;
pub use script_store::ScriptRun;
mod shape_edit;
mod slide_edit;
mod value_edit;
mod versions;
pub use versions::Supersession;
mod view;
pub use view::ViewFormat;
mod visual_elements;
mod visual_readings;
pub use cell_edit::CellRequest;
pub use compare::{changes_counted, comparison_report, sides_counted, three_way_report};
pub use copy_edit::{CopyRequest, Left};
pub use drawing_add::DrawingAddRequest;
pub use drawing_edit::DrawingRequest;
pub use format_edit::FormatRequest;
pub use history::{By, history_report};
pub use image_edit::ImageRequest;
pub use move_edit::MoveRequest;
pub use picture_edit::PictureRequest;
pub use table_add::{RecordsRequest, TableRequest};
mod worksheet_edit;
pub use object_edit::{Compared, ObjectRequest, invalid_rule, list_formula, rule_formula};
pub use render::RenderPlace;
pub use shape_edit::ShapeRequest;
pub use slide_edit::{SlideEdit, SlideEditKind};
pub use worksheet_edit::{SheetChangeEdit, WorksheetEdit};

use crate::{
    data::*,
    document_source::{Source, is_slide_operation, parse_slide_operations, slide_view},
    excel,
    extraction::{Cell, CellKind, CellValue, Extraction, Sheet},
};
use anyhow::{Context, Result, bail, ensure};
use foldhash::{HashMap, HashSet};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

const RECORDS: [&str; 6] = [
    "document.yml",
    "mappings.yml",
    "formation.json",
    "review.json",
    "prompt.txt",
    "layout.yml",
];

/// `<prefix>-<n>` with the first number no operation of `recorded` is named
/// by: neither as its ID nor as the start of one, `<prefix>-<n>-...`, as the
/// operations a move or a table records together are.
fn next_operation_id(recorded: &[Value], prefix: &str) -> String {
    let used: BTreeSet<u32> = recorded
        .iter()
        .filter_map(|operation| {
            let rest = operation["id"].as_str()?.strip_prefix(prefix)?;
            let number = rest.strip_prefix('-')?.split('-').next()?;
            // 02 is not the number 2 written here.
            number.parse().ok().filter(|_| !number.starts_with('0'))
        })
        .collect();
    let number = (1..).find(|number| !used.contains(number)).unwrap();
    format!("{prefix}-{number}")
}

/// [`next_operation_id`] for operations that insert rows or columns into the
/// document in `dir`: those applied before name their rows for good. Reads
/// the whole layout.
fn next_unapplied_id(dir: &Path, recorded: &[Value], prefix: &str) -> Result<String> {
    let mut reserved = recorded.to_vec();
    reserved.extend(identity::applied_operations(dir)?);
    Ok(next_operation_id(&reserved, prefix))
}

pub struct Store {
    pub root: PathBuf,
    pub arp: PathBuf,
}
pub struct Inspection {
    pub meta: Value,
    /// The extraction with the sheets operations add.
    pub extraction: Extraction,
    /// The extraction as the original gives it, when operations add sheets.
    original: Option<Extraction>,
    pub mappings: Value,
    /// The extraction as the slide operations of `mappings` leave it, when
    /// they change it: the default entries are of its cells.
    operated: Option<Extraction>,
    /// The complete mapping entries; `mappings` keeps none.
    entries: Entries,
    /// Content values and their fonts, by the entry each is the value of.
    pub content: ContentFields,
    /// Content file name by validated page ID.
    pub page_files: BTreeMap<String, String>,
    pub fingerprint: String,
    pub reviewed: bool,
    pub source_current: bool,
    pub source_missing: bool,
    /// The identities of the rows and columns of the extraction, which the
    /// correction journal names cells by.
    pub axes: crate::document_structure::Axes,
    /// The digest of the stored rows and columns `axes` is read from.
    axes_digest: String,
    /// The digest of the structure interpretation the layout's element
    /// metadata was classified from (`elements::interpretation_digest`).
    pub structure_sha256: Option<String>,
    /// The mapping entries still to be resolved before export.
    pub pending: usize,
    /// Whether the content differs from the extraction: an operation is
    /// pending or a value written back to a cell changed.
    pub content_edited: bool,
}
impl Inspection {
    /// The complete mapping entries, as mappings.yml writes them.
    pub fn entries_json(&self) -> Vec<Value> {
        self.entries().map(|e| e.json().into_owned()).collect()
    }

    /// The extraction as the original gives it, without the sheets
    /// operations add, which the structure interpretation is of.
    pub fn original_extraction(&self) -> &Extraction {
        self.original.as_ref().unwrap_or(&self.extraction)
    }

    /// The extraction the default entries are of.
    fn operated(&self) -> &Extraction {
        self.operated.as_ref().unwrap_or(&self.extraction)
    }

    /// The complete mapping entries, in order.
    pub(super) fn entries(&self) -> impl ExactSizeIterator<Item = EntryRef<'_>> {
        self.entries.iter(self.operated())
    }

    /// The mapping entry numbered `index`.
    pub(super) fn entry(&self, index: usize) -> EntryRef<'_> {
        self.entries.get(index, self.operated())
    }

    /// Lets go of the content values and fonts and the mapping entries, the
    /// largest parts besides the extraction, before a step that reads none of
    /// them, such as replaying the structure.
    pub(super) fn release_content(&mut self) {
        self.content = ContentFields::default();
        self.entries = Entries::default();
        self.operated = None;
    }
}

/// Content values and their fonts, by the number of the mapping entry each
/// is the value of. A large sheet has a value for each cell, and a map of
/// them by page, block and field took several times the room of the values.
#[derive(Clone, Debug, Default)]
pub struct ContentFields {
    fields: Vec<Option<Field>>,
}

impl ContentFields {
    /// Fields of `entries` entries, none with a value yet.
    pub(crate) fn new(entries: usize) -> Self {
        Self {
            fields: std::iter::repeat_with(|| None).take(entries).collect(),
        }
    }

    /// The value of the entry numbered `entry`, if it has one.
    pub fn get(&self, entry: usize) -> Option<&Field> {
        self.fields.get(entry)?.as_ref()
    }

    /// Gives the entry numbered `entry` the value `field`.
    pub(crate) fn set(&mut self, entry: usize, field: Field) {
        self.fields[entry] = Some(field);
    }

    pub fn values(&self) -> impl Iterator<Item = &Field> {
        self.fields.iter().flatten()
    }
}

impl std::ops::Index<usize> for ContentFields {
    type Output = Field;
    fn index(&self, entry: usize) -> &Field {
        self.get(entry).expect("no content field of the entry")
    }
}

/// A content value and its font, if the field has one (see `crate::fonts`).
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub value: Value,
    pub font: Option<Arc<Value>>,
}
fn nonempty(value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty(),
        "nonempty actor/model/reviewer required"
    );
    Ok(())
}

impl Store {
    /// The interpretation of the adopted document, or of its proposal, and the
    /// report of its replay: a view of the extraction plus the corrections in
    /// mappings.yml.
    pub fn structure(
        &self,
        id: &str,
        proposal: bool,
    ) -> Result<(crate::document_structure::Structure, Value)> {
        let dir = self.structure_dir(id, proposal)?;
        let (inspected, _) = self.inspect_records(&dir, false, false)?;
        self.interpretation(&inspected)?
            .context("document has no structure interpretation")
    }

    /// The element metadata of every page of the adopted document, or of its
    /// proposal, with the fonts it refers to resolved, the roles and headers
    /// of its table cells from the structure interpretation, and the visuals
    /// its references point to: what is read beside the body, as the
    /// `document-elements` contract.
    pub fn elements(&self, id: &str, proposal: bool) -> Result<Value> {
        Ok(self.elements_on(id, proposal, &[])?.0)
    }

    /// [`Store::elements`] of the pages of those IDs or sheet names `pages`
    /// alone; of every page when `pages` is empty. With it the base of a
    /// value edit of what it reads ([`edit_base`]).
    pub fn elements_on(
        &self,
        id: &str,
        proposal: bool,
        pages: &[String],
    ) -> Result<(Value, Value)> {
        let (layout, interpretation, base, values) =
            self.interpreted_layout(id, proposal, pages)?;
        let out =
            elements_view(id, proposal, &layout, &interpretation, Some(&values))?.into_value()?;
        validate("document-elements", &out)?;
        Ok((out, base))
    }

    /// The extraction of the adopted document, or of its proposal, in the
    /// form [`Store::write_extraction_view`] writes, with the base of a value
    /// edit of what it reads ([`edit_base`]).
    pub fn extraction_view(
        &self,
        id: &str,
        proposal: bool,
        pages: &[String],
    ) -> Result<(Value, Value)> {
        let dir = self.structure_dir(id, proposal)?;
        let records = self.inspect_records(&dir, false, false)?.0;
        let base = edit_base(&records);
        let original = records.original_extraction();
        if !records.content_edited
            && records.mappings["operations"]
                .as_array()
                .is_none_or(Vec::is_empty)
        {
            let extraction = extraction_pages(id, original, original, pages)?;
            return Ok((crate::extraction::reading(&extraction)?, base));
        }
        drop(records);
        // The cells as shown now are read with the content values, which the
        // inspection of the records leaves out, of the pages the slide and
        // sheet operations leave.
        let inspected = self.inspect(&dir, false)?;
        let extraction = extraction_pages(
            id,
            inspected.operated(),
            inspected.original_extraction(),
            pages,
        )?;
        let mut reading = crate::extraction::reading(&extraction)?;
        shown_reading(&dir, &inspected, &mut reading, || {
            self.written_workbook(&dir, &inspected)
        })?;
        Ok((reading, base))
    }

    /// Writes [`Store::elements`] to `out`, made as it is written and checked
    /// a part at a time; returns the number of its pages and the base of a
    /// value edit of what it writes ([`edit_base`]).
    /// With `pages`, only the pages of those IDs or sheet names are written.
    pub fn write_elements(
        &self,
        id: &str,
        proposal: bool,
        out: &Path,
        pages: &[String],
    ) -> Result<(usize, Value)> {
        let (layout, interpretation, base, values) =
            self.interpreted_layout(id, proposal, pages)?;
        check_elements(id, proposal, &layout, &interpretation, &values, |part| {
            validate("document-elements", part)
        })?;
        // A JSON file holds each element outside a table, and each column
        // and cell of a table, on one line.
        crate::data::write_lazy_lines(
            out,
            elements_view(id, proposal, &layout, &interpretation, Some(&values))?,
            &["cells", "columns"],
        )?;
        Ok((layout.sheets.len(), base))
    }

    /// The layout of the adopted document, or of its proposal, with the roles
    /// and headers the structure interpretation gives its table cells, of
    /// the pages `pages` name ([`keep_pages`]), and the value each element of
    /// them holds. The extraction and the interpretation are let go once
    /// they are in it.
    fn interpreted_layout(
        &self,
        id: &str,
        proposal: bool,
        pages: &[String],
    ) -> Result<(Layout, elements::Interpretation, Value, ElementValues)> {
        let dir = self.structure_dir(id, proposal)?;
        let (inspected, layout) = self.inspect_records(&dir, false, true)?;
        let mut layout = layout.context("layout kept")?;
        let interpretation = self.interpret(&inspected, &layout)?;
        keep_pages(id, &mut layout, pages)?;
        let values = ElementValues::read(&dir, &inspected, &layout)?;
        Ok((layout, interpretation, edit_base(&inspected), values))
    }

    /// The roles and headers the structure interpretation of the document
    /// `inspected` gives the table cells of its `layout`.
    fn interpret(
        &self,
        inspected: &Inspection,
        layout: &Layout,
    ) -> Result<elements::Interpretation> {
        // The interpretation of the stored extraction, as import classifies
        // the layout from, whether or not the original has changed since.
        let (structure, _) = crate::document_structure::replay_verified_corrections(
            &self.root,
            &inspected.mappings["interpretation"],
            inspected.original_extraction(),
            string(&inspected.meta["extraction"])?,
            &inspected.axes,
        )?;
        elements::interpret(layout, structure.elements)
    }

    /// Writes the extraction of the adopted document, or of its proposal, to
    /// `out` for reading, as the `extraction-view` contract has it
    /// ([`crate::extraction::write_reading`]); returns the base of a value
    /// edit of what it writes ([`edit_base`]).
    pub fn write_extraction_view(
        &self,
        id: &str,
        proposal: bool,
        out: &Path,
        pages: &[String],
    ) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect_records(&dir, false, false)?.0;
        let original = inspected.original_extraction();
        let extraction = extraction_pages(id, original, original, pages)?;
        crate::extraction::write_reading(&extraction, out)?;
        Ok(edit_base(&inspected))
    }

    /// Saves `structure` as the corrections of the adopted document, or of its
    /// proposal, before it is recorded and adopted.
    pub fn save_structure(&self, id: &str, structure: &Value, proposal: bool) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false)?;
        ensure!(
            inspected.source_current,
            "source changed; re-import before saving structure"
        );
        ensure!(
            self.interpretation(&inspected)?.is_some(),
            "document has no structure interpretation"
        );
        let journal = crate::document_structure::record_corrections(
            &self.root,
            inspected.original_extraction(),
            structure,
            &inspected.axes,
        )?;
        let (reconstructed, report) = crate::document_structure::replay_corrections(
            &self.root,
            &journal,
            inspected.original_extraction(),
            &inspected.axes,
        )?;
        ensure!(
            reconstructed.to_value() == *structure,
            "structure cannot be reproduced from corrections"
        );
        let path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&path)?;
        mappings["interpretation"] = journal;
        ensure!(
            self.fingerprint(&dir)?.as_deref() == Some(&inspected.fingerprint),
            "document changed while saving structure"
        );
        let mut planned = Planned::new();
        {
            let mut layout = identity::load(&dir, &inspected.extraction, &Planned::new())?;
            ensure!(
                array(&mappings["operations"])?.is_empty(),
                "apply row/column operations before changing element structure"
            );
            let mut classified =
                elements::classify(&mut layout, &inspected.extraction, &reconstructed.elements)?;
            // The pages write what is read of the visuals as saved now.
            visual_elements::read(
                &mut layout,
                inspected.original_extraction(),
                &mappings["interpretation"],
            )?;
            for name in inspected.page_files.values() {
                let page = self.read_content(&dir, name, &inspected.extraction)?;
                let groups = classified.remove(string(&page["page_id"])?);
                let body = elements::encode(page, &mut layout, groups)?;
                planned.insert(name.clone(), Some(elements::content_bytes(&body, &layout)?));
            }
            planned.insert(
                "layout.yml".into(),
                Some(identity::stored(layout, &inspected.extraction)?),
            );
        }
        planned.insert(
            "mappings.yml".into(),
            Some(stored_mappings(&path, &mappings)?),
        );
        self.inspect_with(&dir, false, &planned)?;
        self.commit(&dir, &planned, &inspected.fingerprint)?;
        Ok(report)
    }

    /// The folder of the document, or of its proposal, from the project
    /// root: what `spec structure` names the extraction by beside a
    /// structure view.
    pub fn extraction_file(&self, id: &str, proposal: bool) -> Result<String> {
        let path = self.structure_dir(id, proposal)?;
        let relative = path.strip_prefix(&self.root).unwrap_or(&path);
        Ok(relative.to_string_lossy().replace('\\', "/"))
    }

    /// The folder of the adopted document, or of its proposal, which is there.
    fn structure_dir(&self, id: &str, proposal: bool) -> Result<PathBuf> {
        let (dir, file) = if proposal {
            (self.proposal(id)?, "proposal.json")
        } else {
            (self.document(id)?, "document.yml")
        };
        if dir.join(file).is_file() {
            Ok(dir)
        } else {
            Err(self.not_found(&dir))
        }
    }

    pub fn init(root: &Path, sources: &str) -> Result<Self> {
        let root = crate::project::init(root, sources)?;
        Self::open(&root)
    }
    pub fn open(root: &Path) -> Result<Self> {
        let root = crate::project::open(root)?;
        let arp = under(&root, ".arp")?;
        Ok(Self { root, arp })
    }
    /// The directory holding the originals; document IDs are paths below it.
    pub fn sources(&self) -> Result<PathBuf> {
        let config = read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?;
        under(&self.root, string(&config["sources"])?)
    }
    /// The originals below the sources folder that are not documents.
    pub fn exclusion(&self) -> Result<crate::project::Exclusion> {
        crate::project::Exclusion::of(&read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?)
    }
    /// What import does with binary Office originals.
    pub fn binary_originals(&self) -> Result<crate::project::BinaryOriginals> {
        crate::project::BinaryOriginals::of(&read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?)
    }
    /// Whose word lets apply write a document's edits to its original.
    pub fn apply_approval(&self) -> Result<crate::project::ApplyApproval> {
        crate::project::ApplyApproval::of(&read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?)
    }
    /// Whether edits may write what reaches outside the document.
    pub fn external_references(&self) -> Result<crate::project::ExternalReferences> {
        crate::project::ExternalReferences::of(&read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?)
    }
    /// What import does with originals that open only with their protection
    /// removed.
    pub fn protected_originals(&self) -> Result<crate::project::ProtectedOriginals> {
        crate::project::ProtectedOriginals::of(&read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?)
    }
    /// Which of the pictures an original shows import leaves out of its
    /// assets.
    pub fn asset_limits(&self) -> Result<crate::project::AssetLimits> {
        crate::project::AssetLimits::of(&read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?)
    }
    /// The largest text original import reads.
    pub fn text_original_limit(&self) -> Result<crate::project::TextOriginalLimit> {
        crate::project::TextOriginalLimit::of(&read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?)
    }
    /// Fails when `path`, relative to the sources folder and ending with `/`
    /// for a folder, is excluded by the project configuration or, an
    /// original, is superseded by another version.
    pub(crate) fn ensure_included(&self, path: &str) -> Result<()> {
        if let Some(pattern) = self.exclusion()?.pattern(path) {
            bail!("{path} is excluded by the pattern {pattern} of exclude in .arp/config.yml");
        }
        if let Some(by) = self.superseded()?.get(path) {
            bail!(
                "{path} is superseded by {by} and is no document; documents supersede {path} --restore makes it one again"
            );
        }
        Ok(())
    }
    /// The original named by a document ID, if it exists under exactly that name.
    /// Windows and macOS would also open a file whose name differs in letter case.
    pub fn original(&self, relative: &str) -> Result<Option<PathBuf>> {
        let path = under(&self.root, relative)?;
        if !path.is_file() {
            return Ok(None);
        }
        let actual = crate::data::canonicalize(&path)?;
        let exact = actual
            .strip_prefix(&self.root)
            .is_ok_and(|p| p.to_string_lossy().replace('\\', "/") == relative);
        Ok(exact.then_some(path))
    }
    /// The IDs of the documents (`documents`) or proposals (`changes`) at or below `scope`.
    /// A directory holding the area's record is an entry; other directories are folders.
    pub fn ids(&self, area: &str, scope: Option<&str>) -> Result<Vec<String>> {
        let (marker, base) = match area {
            "documents" => ("document.yml", under(&self.arp, "documents")?),
            "changes" => ("proposal.json", under(&self.arp, "changes")?),
            _ => bail!("unknown document area: {area}"),
        };
        let mut out = vec![];
        let start = match scope {
            Some(scope) => under(&base, scope)?,
            None => base.clone(),
        };
        let mut pending = vec![start];
        while let Some(dir) = pending.pop() {
            if !dir.is_dir() {
                continue;
            }
            if dir != base && dir.join(marker).is_file() {
                out.push(
                    dir.strip_prefix(&base)?
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
                continue;
            }
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                let meta = entry.metadata()?;
                ensure!(!is_link(&meta), "links are not allowed: {}", path.display());
                if meta.is_dir() {
                    pending.push(path);
                }
            }
        }
        out.sort();
        Ok(out)
    }
    /// Removes the stored extractions no document and no proposal names any
    /// longer, as after one is removed, discarded or imported anew: the
    /// files of `.arp/extractions/` but those whose hash a `document.yml`
    /// records. Nothing is removed unless every one of them is read.
    /// Returns how many files it removed.
    pub fn sweep_extractions(&self) -> Result<usize> {
        let store = under(&self.arp, crate::extraction::STORE)?;
        if !store.is_dir() {
            return Ok(0);
        }
        let mut kept = BTreeSet::new();
        for area in ["documents", "changes"] {
            let base = under(&self.arp, area)?;
            for id in self.ids(area, None)? {
                let meta = read(&under(&base, &id)?.join("document.yml"), None)?;
                kept.insert(string(&meta["extraction"])?.to_owned());
            }
        }
        crate::extraction::sweep(&store, &kept)
    }
    pub fn document(&self, id: &str) -> Result<PathBuf> {
        self.entry("documents", id)
    }
    pub fn proposal(&self, id: &str) -> Result<PathBuf> {
        let dir = self.entry("changes", id)?;
        if !dir.join("proposal.json").is_file() {
            bail!("missing proposal: {id}; {}", self.whereabouts(id, true));
        }
        Ok(dir)
    }
    /// The proposal of `id` for `step`, which takes it: adopt, record or
    /// discard. An adopted document without one needs no such step: agents
    /// adopted again a document import --adopt had adopted.
    pub(crate) fn proposal_to(&self, id: &str, step: &str) -> Result<PathBuf> {
        let held = |area: &str, file: &str| {
            self.entry(area, id)
                .is_ok_and(|dir| dir.join(file).is_file())
        };
        if !held("changes", "proposal.json") && held("documents", "document.yml") {
            return Err(Rejection(json!({"code":"no_proposal","message":format!(
                "{id} is adopted already and has no proposal to {step}: read, edit or export the adopted document as it stands"
            )})).into());
        }
        self.proposal(id)
    }
    /// Whether a command on `id` names its proposal: as `proposal` (given
    /// --proposal) or `adopted` (given --adopted) say, or else whichever of the
    /// adopted document and the proposal is there. With both there, the
    /// command is refused unless it says which: agents named the adopted
    /// document for a proposal and the reverse.
    pub fn names_proposal(&self, id: &str, proposal: bool, adopted: bool) -> Result<bool> {
        if proposal || adopted {
            return Ok(proposal);
        }
        let held = |area: &str, file: &str| {
            self.entry(area, id)
                .is_ok_and(|dir| dir.join(file).is_file())
        };
        match (held("documents", "document.yml"), held("changes", "proposal.json")) {
            (true, true) => Err(Rejection(json!({"code":"ambiguous_document","message":format!(
                "{id} has an adopted document and a proposal: add --proposal for the proposal (an import not adopted yet, or edits before record), or --adopted for the adopted document"
            )})).into()),
            (false, true) => Ok(true),
            _ => Ok(false),
        }
    }
    /// Whether `area`, documents or changes, holds a document or proposal `id`.
    fn holds(&self, area: &str, id: &str) -> bool {
        let file = if area == "changes" {
            "proposal.json"
        } else {
            "document.yml"
        };
        self.entry(area, id)
            .is_ok_and(|dir| dir.join(file).is_file())
    }
    /// The folder of the originals, from the project root.
    fn sources_folder(&self) -> Option<String> {
        let sources = self.sources().ok()?;
        let folder = sources.strip_prefix(&self.root).ok()?;
        Some(folder.to_string_lossy().replace('\\', "/"))
    }
    /// The document ID of the original at `given`, its path from the project
    /// root, when `given` is no document or proposal ID itself and the original
    /// is imported: agents gave the path they imported for the ID. Or the
    /// one document whose ID is `given` and an extension.
    pub fn id_of_original(&self, given: &str) -> Option<String> {
        let held = |id: &str| self.holds("documents", id) || self.holds("changes", id);
        if held(given) {
            return None;
        }
        let given = given.replace('\\', "/");
        let given = given.trim_start_matches("./");
        if let Some(rest) = self
            .sources_folder()
            .and_then(|folder| given.strip_prefix(&format!("{folder}/")))
            && held(rest)
        {
            return Some(rest.to_owned());
        }
        // The ID without its extension, as agents shorten order.xlsx to
        // order: the one document or proposal of that name, if one alone.
        if given.is_empty() || given.contains('.') {
            return None;
        }
        let mut named: Vec<String> = ["documents", "changes"]
            .iter()
            .filter_map(|area| self.ids(area, None).ok())
            .flatten()
            .filter(|id| {
                id.rsplit_once('.')
                    .is_some_and(|(stem, extension)| stem == given && !extension.contains('/'))
            })
            .collect();
        named.sort();
        named.dedup();
        (named.len() == 1).then(|| named.remove(0))
    }
    /// Why the document or proposal (`proposal`) `id` names is not there, and
    /// what to give instead. Agents passed the original's path for the ID,
    /// `--proposal` for an adopted document, and the reverse.
    pub(crate) fn whereabouts(&self, id: &str, proposal: bool) -> String {
        let exists = |area: &str, id: &str| self.holds(area, id);
        let sources = self.sources().ok();
        let folder = self.sources_folder();
        if let Some(folder) = &folder
            && let Some(rest) = id.strip_prefix(&format!("{folder}/"))
            && (exists("documents", rest) || exists("changes", rest))
        {
            return format!("document IDs are paths below {folder}/: give {rest}");
        }
        if proposal && exists("documents", id) {
            return format!(
                "{id} is adopted and has no proposal: leave out --proposal to read or change the adopted document"
            );
        }
        if !proposal && exists("changes", id) {
            return format!(
                "{id} is not adopted yet: leave out --adopted to read or change its proposal, or adopt it first"
            );
        }
        let unprefixed = folder
            .as_ref()
            .and_then(|folder| id.strip_prefix(&format!("{folder}/")))
            .unwrap_or(id);
        if let Some(reason) = self.superseded_reason(unprefixed) {
            return reason;
        }
        match (&sources, &folder) {
            (Some(sources), Some(folder)) if sources.join(id).is_file() => {
                // Agents followed an import without --adopt to a proposal
                // they then had to record and adopt.
                format!(
                    "{id} is not imported: `documents import {folder}/{id} --adopt` imports and adopts it as extracted, to read and edit at once (without --adopt it is a proposal to form, record and adopt first)"
                )
            }
            // The path of an original not imported, as agents read it
            // before importing it.
            (Some(sources), Some(folder))
                if id
                    .strip_prefix(&format!("{folder}/"))
                    .is_some_and(|rest| sources.join(rest).is_file()) =>
            {
                let rest = &id[folder.len() + 1..];
                format!(
                    "{id} is not imported: `documents import {id} --adopt` imports and adopts it as extracted, to read and edit at once; its document ID is then {rest}"
                )
            }
            _ if search_key(id) => no_such_id(id),
            _ => "documents status lists the document IDs".into(),
        }
    }
    /// The error for a document or proposal folder `dir` that holds no document.
    pub(crate) fn not_found(&self, dir: &Path) -> anyhow::Error {
        for (area, proposal) in [("changes", true), ("documents", false)] {
            if let Ok(id) = dir.strip_prefix(self.arp.join(area)) {
                let id = id.to_string_lossy().replace('\\', "/");
                return anyhow::anyhow!("document not found: {}", self.whereabouts(&id, proposal));
            }
        }
        anyhow::anyhow!("document not found")
    }
    /// Fails when Git where the project is checked out cannot keep the
    /// records `names` of document `id`, or its `original`. The adopted
    /// document's folder is checked, as its path is longer than the proposal's.
    pub(super) fn check_record_paths<'a>(
        &self,
        id: &str,
        names: impl IntoIterator<Item = &'a str>,
        original: Option<&Path>,
    ) -> Result<()> {
        let folder = self.document(id)?;
        let mut limits = crate::path_limits::PathLimits::new(&self.root);
        for name in names {
            limits.check(&folder.join(name))?;
        }
        original.map_or(Ok(()), |original| limits.check(original))
    }
    fn entry(&self, area: &str, id: &str) -> Result<PathBuf> {
        document_id(id)?;
        let base = under(&self.arp, area)?;
        // Windows and macOS file names ignore case, so `spec` would open, and adopting
        // it would replace, the directory of an existing `Spec`.
        let mut dir = base.clone();
        for segment in id.split('/') {
            if !dir.is_dir() {
                break;
            }
            for entry in fs::read_dir(&dir)? {
                let name = entry?.file_name();
                let name = name.to_string_lossy();
                ensure!(
                    name == segment || name.to_lowercase() != segment.to_lowercase(),
                    "document ID {id} differs from existing {name} only in letter case"
                );
            }
            dir.push(segment);
        }
        under(&base, id)
    }
    pub fn management(&self, dir: &Path) -> Result<PathBuf> {
        Ok(dir.to_owned())
    }
    fn logical(&self, dir: &Path) -> Result<BTreeMap<String, PathBuf>> {
        files(dir)
    }
    /// The bytes of the image assets (`assets/…` paths) operations add.
    fn image_assets(&self, dir: &Path, assets: &[String]) -> Result<BTreeMap<String, Vec<u8>>> {
        let logical = self.logical(dir)?;
        let mut images = BTreeMap::new();
        for asset in assets {
            let path = logical
                .get(asset)
                .with_context(|| format!("image asset missing: {asset}"))?;
            let bytes = fs::read(path)?;
            excel::validate_image_asset(asset, &bytes)?;
            images.insert(asset.clone(), bytes);
        }
        Ok(images)
    }
    pub fn fingerprint(&self, dir: &Path) -> Result<Option<String>> {
        Ok(self.file_hashes(dir)?.map(|files| fingerprint_of(&files)))
    }
    /// Whether the hash `key` of `record`, a formation, review or proposal of
    /// the document in `dir`, names its content, whose fingerprint is `content`
    /// with the files in `planned`. A document moved while it held edits the
    /// record is not of keeps the record as it was, with the ID the record
    /// names it by: with the edits taken back, it holds what the record names
    /// but for that ID.
    fn names_content(
        &self,
        dir: &Path,
        record: &Value,
        key: &str,
        content: &str,
        planned: &Planned,
    ) -> Result<bool> {
        if record[key] == content {
            return Ok(true);
        }
        let Some(earlier) = record.get("moved_from") else {
            return Ok(false);
        };
        let id = string(&earlier["document_id"])?;
        let mut planned = planned.clone();
        let path = dir.join("document.yml");
        let mut meta = read_planned("document.yml", &path, &planned, "document")?;
        meta["document_id"] = json!(id);
        meta["source"]["path"] = json!(self.source_path(id)?);
        planned.insert("document.yml".into(), Some(serialized(&path, &meta)?));
        // The review of the structure interpretation binds the ID too.
        if let Some(review) = earlier.get("structure_review") {
            let path = dir.join("mappings.yml");
            let mut mappings = read_planned("mappings.yml", &path, &planned, "mappings")?;
            if let Some(hash) = mappings.pointer_mut("/interpretation/review/content_hash") {
                *hash = review.clone();
                planned.insert(
                    "mappings.yml".into(),
                    Some(stored_mappings(&path, &mappings)?),
                );
            }
        }
        Ok(self
            .file_hashes_with(dir, &planned)?
            .is_some_and(|files| record[key] == fingerprint_of(&files).as_str()))
    }
    /// The hash of each fingerprinted file, with line endings normalized in text files.
    /// Records written by ARP are canonical, so a record's hash is also the hash of
    /// its canonical encoding.
    fn file_hashes(&self, dir: &Path) -> Result<Option<serde_json::Map<String, Value>>> {
        self.file_hashes_with(dir, &BTreeMap::new())
    }
    /// The document's files as an edit leaves them: the files of `dir` with
    /// the files `planned` adds, less those it removes.
    fn planned_files(&self, dir: &Path, planned: &Planned) -> Result<BTreeMap<String, PathBuf>> {
        let mut files = self.logical(dir)?;
        for (name, bytes) in planned {
            if bytes.is_some() {
                if !files.contains_key(name) {
                    files.insert(name.clone(), under(dir, name)?);
                }
            } else {
                files.remove(name);
            }
        }
        Ok(files)
    }
    /// Like [`Self::file_hashes`], with the files in `planned` holding the given
    /// bytes, added or removed.
    fn file_hashes_with(
        &self,
        dir: &Path,
        planned: &Planned,
    ) -> Result<Option<serde_json::Map<String, Value>>> {
        if !self.management(dir)?.join("document.yml").exists() {
            return Ok(None);
        }
        let mut map = serde_json::Map::new();
        for (name, path) in self.planned_files(dir, planned)? {
            if [
                "review.json",
                "formation.json",
                "proposal.json",
                "prompt.txt",
            ]
            .contains(&name.as_str())
            {
                continue;
            }
            ensure!(
                !name
                    .strip_prefix("assets/")
                    .is_some_and(crate::migrate::taken_metafile),
                "{} keeps a copy of a picture its original holds, as an earlier build stored it; run arp4 upgrade --apply",
                dir.display()
            );
            // A file a part at a time.
            let text = hashed_as_text(&path);
            let hashed = match planned.get(&name) {
                Some(Some(bytes)) => crate::data::hash_normalized(bytes, text)?,
                _ => crate::data::hash_file(&path, text)?,
            };
            map.insert(name, json!(hashed));
        }
        // The extraction is no file of the folder: the documents of originals
        // with the same content share one, which each names by its hash. It
        // is hashed as the file it was, so that what the fingerprint names
        // is the same.
        let extraction = crate::extraction::file_of(&self.management(dir)?)?;
        map.insert(
            "extraction.json".to_owned(),
            json!(crate::data::hash_file(&extraction, true)?),
        );
        // Nor is a picture left in the original, which is named as those of
        // the folder.
        let reader = std::io::BufReader::new(fs::File::open(&extraction)?);
        for picture in crate::extraction::pictures(reader)? {
            if !crate::asset_files::kept(&picture.path) {
                map.insert(format!("assets/{}", picture.path), json!(picture.sha256));
            }
        }
        Ok(Some(map))
    }
}

/// Files an edit writes (Some) or removes (None), by name like `mappings.yml`.
type Planned = BTreeMap<String, Option<Vec<u8>>>;

/// The record `name` at `path`, or its planned bytes when an edit writes it.
fn read_planned(name: &str, path: &Path, planned: &Planned, schema: &str) -> Result<Value> {
    let Some(Some(bytes)) = planned.get(name) else {
        return read(path, Some(schema));
    };
    let value = parse(std::str::from_utf8(bytes)?, name.ends_with(".json"))
        .with_context(|| name.to_owned())?;
    validate(schema, &value)?;
    Ok(value)
}

/// `word` as one word of a command a reply suggests: quoted when it holds a
/// space or a quote.
pub fn command_word(word: &str) -> String {
    if word.contains([' ', '"']) {
        format!("\"{}\"", word.replace('"', "\\\""))
    } else {
        word.to_owned()
    }
}

/// Reads and validates the stored `layout.yml` at `path` of a document or
/// proposal, as its documents read it: its rows and columns placed under
/// the pending operations and its element metadata complete, with what the
/// stored form leaves out in place.
pub fn read_layout(path: &Path) -> Result<Value> {
    let dir = path.parent().context("layout has no document directory")?;
    let extraction = crate::extraction::read_record(dir)?;
    Ok(identity::load(dir, &extraction, &Planned::new())?.to_value())
}

/// Writes a layout as [`read_layout`] gives it to `layout.yml` at `path`, in
/// its stored form.
pub fn write_layout(path: &Path, layout: Value) -> Result<()> {
    let dir = path.parent().context("layout has no document directory")?;
    let extraction = crate::extraction::read_record(dir)?;
    replace(
        path,
        &identity::stored(Layout::from_value(layout)?, &extraction)?,
    )
}

/// The block, row and column of the grid of a layout `sheet` that the element
/// `id` writes to.
pub fn element_binding(sheet: &Value, id: &str) -> Result<(String, String, String)> {
    elements::Bindings::of(sheet)?.get(id)
}

/// The ID of the element of a layout `sheet` at `row` and `column` of `block`.
pub fn element_id(sheet: &Value, block: &str, row: &str, column: &str) -> Result<String> {
    elements::Bindings::id(sheet, block, row, column)
}

/// Replaces the font index of an element or table cell with the font: left
/// out when it is the page's `element_font`, `default`, and null for none on
/// a page with one.
fn resolve_font(sheet: &Value, element: &mut Value, default: Option<&Value>) -> Result<()> {
    let font = elements::font(sheet, element)?;
    match default {
        Some(default) if font == *default => {
            if let Some(element) = element.as_object_mut() {
                element.remove("font");
            }
        }
        Some(_) => element["font"] = font,
        None if !font.is_null() => element["font"] = font,
        None => {}
    }
    Ok(())
}

/// The font most of the text and formula elements and table cells of the
/// page `sheet` have, resolved: its `element_font`. None when most have no
/// font; of fonts as many have, the first in the page's fonts.
fn element_font(sheet: &LayoutSheet) -> Result<Option<Value>> {
    let mut counts: BTreeMap<Option<u64>, usize> = BTreeMap::new();
    for element in &sheet.metadata {
        match element {
            Meta::Table { rows, .. } => {
                for cell in rows.iter().flat_map(|row| &row.cells) {
                    let index = cell.font().and_then(|font| font.as_u64());
                    *counts.entry(index).or_default() += 1;
                }
            }
            Meta::Text(text) => {
                let index = text.get("font").and_then(Value::as_u64);
                *counts.entry(index).or_default() += 1;
            }
            Meta::Other(_) => {}
        }
    }
    let most = counts.values().copied().max().unwrap_or(0);
    let Some(Some(index)) = counts
        .into_iter()
        .find(|&(_, count)| count == most)
        .map(|(index, _)| index)
    else {
        return Ok(None);
    };
    Ok(Some(elements::font(&sheet.fields, &json!({"font":index}))?))
}

/// The `document-elements` read of `layout`, the interpreted layout of the
/// document `id` or of its proposal, made as it is written: the fonts of
/// every table cell resolved held several times the memory of the layout.
/// The base and source_sha256 a value edit of the document `inspected`
/// gives, which a reading returns: agents read the document, then ran check
/// for these alone. `values` tells whether documents values edits it: a text
/// document is edited in its original. `edited` tells whether its content
/// differs from what was extracted of the original, which a reading of the
/// extraction does not show.
/// Makes the cells of the `reading` of an extraction the cells the sheets
/// and pages show now: each at its address after the row, column and cell
/// operations recorded, with the value the content holds for it, without the
/// cells deleted or emptied, and with the cells given values since (those of
/// inserted rows and columns among them). A formula is the one the content
/// holds, its references where the cells they name are now, as export
/// writes it; one edited or given since has no value until Excel calculates
/// it. A value edit names a cell by the address read here. The merges and
/// tables of each sheet move with their cells; those operations add are not
/// listed. A number given since has the number format of its cell in the
/// workbook `written` with every change, which tells a date.
fn shown_reading(
    dir: &Path,
    inspected: &Inspection,
    reading: &mut Value,
    written: impl Fn() -> Result<excel::Workbook>,
) -> Result<()> {
    let operated = inspected.operated();
    let operations = excel::parse_operations(
        inspected.mappings["operations"]
            .as_array()
            .map_or(&[], Vec::as_slice),
        &operated.sheets,
    )?;
    if operations.is_empty() && !inspected.content_edited {
        return Ok(());
    }
    let mut pages = BTreeMap::new();
    let mut held = HashSet::default();
    for (index, sheet) in operated.sheets.iter().enumerate() {
        let name = string(&sheet["name"])?;
        pages.insert(identity::page_id(&sheet.fields, index), name);
        held.extend(sheet.cells.iter().map(|cell| (name, cell.address())));
    }
    let mut current: BTreeMap<(&str, &str), &Value> = BTreeMap::new();
    // What the cells given a value or a formula since show, by address.
    let mut added: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    let formulas = shown_formulas(dir, inspected, &operations)?;
    for ((sheet, address), formula) in &formulas {
        if !formula.original {
            let cell = json!({"address":address,"value":null,"formula":formula.now});
            added
                .entry(sheet.as_str())
                .or_default()
                .insert(address.clone(), cell);
        }
    }
    for (index, entry) in inspected.entries().enumerate() {
        if !matches!(entry.writeback(), Ok("cell")) {
            continue;
        }
        let Some(field) = inspected.content.get(index) else {
            continue;
        };
        if let Some(MappingTarget::Cell { sheet, cell }) = entry.target()?
            && held.contains(&(sheet, cell))
        {
            current.insert((sheet, cell), &field.value);
            continue;
        }
        if let Ok(page) = entry.page()
            && let Some(sheet) = pages.get(page)
            && !field.value.is_null()
            && let Some(target) = entry.target()?
            && let Ok(Some(address)) = target.shown_at(&operations)
        {
            let cell = json!({"address":address,"value":field.value});
            added.entry(*sheet).or_default().insert(address, cell);
        }
    }
    let sheets: Vec<&mut Value> = match reading.get_mut("sheets") {
        Some(Value::Array(sheets)) => sheets.iter_mut().collect(),
        Some(Value::Object(sheets)) => sheets.values_mut().collect(),
        _ => vec![],
    };
    let renamed = object_edit::renamed_sheets(inspected);
    let mut book: Option<Option<excel::Workbook>> = None;
    let coordinates = excel::CoordinateMap::new(&operations);
    for sheet in sheets {
        let Some(name) = sheet["name"].as_str().map(str::to_owned) else {
            continue;
        };
        let name = name.as_str();
        let own: Vec<&excel::StructuralOperation> = operations
            .iter()
            .filter(|operation| operation.sheet == name)
            .collect();
        if let Some(Value::Array(merges)) = sheet.get_mut("merges") {
            let mut moved = vec![];
            for range in merges.iter().filter_map(Value::as_str) {
                // A merge left with one cell is none.
                moved.extend(
                    excel::range_after(range, &own)?
                        .into_iter()
                        .filter(|range| range.contains(':'))
                        .map(|range| json!(range)),
                );
            }
            *merges = moved;
        }
        // A table reaches over the rows and columns inserted within it.
        if let Some(Value::Array(tables)) = sheet.get_mut("tables") {
            let mut shown = vec![];
            for mut table in std::mem::take(tables) {
                if let Some(range) = table["range"].as_str() {
                    match excel::range_after(range, &own)?.as_slice() {
                        [] => continue,
                        [now] => table["range"] = json!(now),
                        _ => {}
                    }
                }
                shown.push(table);
            }
            *tables = shown;
        }
        let Some(Value::Array(cells)) = sheet.get_mut("cells") else {
            continue;
        };
        if let Some(cells) = added.get_mut(name)
            && cells.values().any(|cell| cell["value"].is_number())
            // Changes the writer refuses are told by check, not here.
            && let Some(book) = book.get_or_insert_with(|| written().ok())
        {
            for (address, format) in book.number_formats(renamed.get(name).copied().unwrap_or(name))
            {
                if let Some(cell) = cells.get_mut(address)
                    && cell["value"].is_number()
                    && format != "General"
                {
                    cell["number_format"] = json!(format);
                }
            }
        }
        let mut shown = vec![];
        for mut cell in std::mem::take(cells) {
            let Some(address) = cell["address"].as_str().map(str::to_owned) else {
                shown.push(cell);
                continue;
            };
            let Some(now) = coordinates.map(name, &address)? else {
                continue;
            };
            if let Some(value) = current.get(&(name, address.as_str())) {
                if value.is_null() && cell.get("formula").is_none() {
                    continue;
                }
                if cell.get("formula").is_none() {
                    cell["value"] = (*value).clone();
                }
            }
            if let Some(text) = cell["formula"].as_str() {
                let (formula, edited) = match formulas.get(&(name.to_owned(), now.clone())) {
                    Some(formula) => (formula.now.clone(), formula.edited),
                    None => (excel::rewrite_formula(text, name, &operations)?, false),
                };
                cell["formula"] = json!(formula);
                if edited {
                    cell["value"] = Value::Null;
                }
            }
            cell["address"] = json!(now);
            shown.push(cell);
        }
        let taken: HashSet<String> = shown
            .iter()
            .filter_map(|cell| cell["address"].as_str().map(str::to_owned))
            .collect();
        shown.extend(
            added
                .remove(name)
                .unwrap_or_default()
                .into_iter()
                .filter(|(address, _)| !taken.contains(address))
                .map(|(_, cell)| cell),
        );
        shown.sort_by_cached_key(|cell| {
            cell["address"]
                .as_str()
                .and_then(|address| excel::coordinate(address).ok())
                .map(|(column, row)| (row, column))
        });
        *cells = shown;
    }
    Ok(())
}

/// A formula a sheet shows now.
struct ShownFormula {
    /// The formula as the content holds it, with its `=`.
    held: String,
    /// The formula with its references where the cells they name are now,
    /// without its `=`, as export writes it.
    now: String,
    /// Whether the cell holds a formula in the original.
    original: bool,
    /// Whether the content holds another formula than the original.
    edited: bool,
}

/// The formulas the content of a workbook holds that can be written back, by
/// sheet and the address `operations` leave each at. Reads every entry: made
/// once for a reading or a request.
fn shown_formulas(
    dir: &Path,
    inspected: &Inspection,
    operations: &[excel::StructuralOperation],
) -> Result<HashMap<(String, String), ShownFormula>> {
    let extraction = &inspected.extraction;
    let originals: HashMap<(&str, &str), &str> = extraction
        .sheets
        .iter()
        .flat_map(|sheet| {
            let name = sheet["name"].as_str().unwrap_or_default();
            sheet
                .cells
                .iter()
                .filter_map(move |cell| Some(((name, cell.address()), cell.formula()?)))
        })
        .collect();
    let positions: HashMap<&str, usize> = operations
        .iter()
        .enumerate()
        .map(|(index, operation)| (operation.id.as_str(), index))
        .collect();
    let mut places = None;
    let mut shown = HashMap::default();
    for (index, entry) in inspected.entries().enumerate() {
        if !matches!(entry.writeback(), Ok("formula" | "new_formula")) {
            continue;
        }
        let (Some(field), Some(target), Some(position)) = (
            inspected.content.get(index),
            entry.target()?,
            entry.position()?,
        ) else {
            continue;
        };
        let Some(held) = field.value.as_str() else {
            continue;
        };
        let (sheet, before) = match &target {
            MappingTarget::Cell { sheet, cell } => (*sheet, originals.get(&(*sheet, *cell))),
            MappingTarget::InsertionRow { sheet, .. }
            | MappingTarget::InsertionColumn { sheet, .. } => (*sheet, None),
            MappingTarget::Shape { .. } => continue,
        };
        let Ok(Some(address)) = target.shown_at(operations) else {
            continue;
        };
        let text = held.strip_prefix('=').unwrap_or(held);
        // Written as the cells stand after the operation it names, else as
        // the original's places give them.
        let from = if operations.is_empty() {
            0
        } else {
            let places = match &places {
                Some(places) => places,
                None => places.insert(identity::formula_places(&identity::load(
                    dir,
                    extraction,
                    &Planned::new(),
                )?)?),
            };
            places
                .get(entry.page()?)
                .and_then(|places| places.get(position.row))
                .and_then(|(_, _, frame)| positions.get(frame.as_deref()?))
                .map_or(0, |at| at + 1)
        };
        shown.insert(
            (sheet.to_owned(), address),
            ShownFormula {
                held: held.to_owned(),
                now: excel::rewrite_formula(text, sheet, &operations[from..])?,
                original: before.is_some(),
                edited: before.is_none_or(|before| *before != text),
            },
        );
    }
    Ok(shown)
}

fn edit_base(inspected: &Inspection) -> Value {
    let text = inspected.extraction["parser"]
        .as_str()
        .is_some_and(|parser| parser.split(';').any(|part| part == "native-text/1"));
    json!({"base":inspected.fingerprint,"source_sha256":inspected.meta["source"]["sha256"],
        "values":!text,"edited":inspected.content_edited})
}

/// Whether `id` is a key of the documents of a search reply, as `d1`.
fn search_key(id: &str) -> bool {
    id.strip_prefix('d')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Why `id` names no document or folder, when no document has its name:
/// agents gave a key of a search reply's documents as a document's ID.
fn no_such_id(id: &str) -> String {
    if search_key(id) {
        format!(
            "no document or folder of that ID: {id} is no document ID but, in a search reply, the key under documents of a document found, which that reply alone uses; give the document_id listed under it (documents status lists the document IDs)"
        )
    } else {
        "no document or folder of that ID; documents status lists the document IDs".to_owned()
    }
}

/// Keeps of `layout` the pages of those IDs or sheet names `pages`; every
/// page when `pages` is empty. A name no page has is refused with the pages.
fn keep_pages(id: &str, layout: &mut Layout, pages: &[String]) -> Result<()> {
    if pages.is_empty() {
        return Ok(());
    }
    // A page is named by its name, its ID, or its number: the Nth page is
    // `sheet-N`.
    let named = |name: &str, page: &str, sheet: &LayoutSheet| {
        name == page
            || sheet["name"].as_str() == Some(name)
            || (name.parse::<u32>().is_ok() && page == format!("sheet-{name}"))
    };
    for name in pages {
        if !layout
            .sheets
            .iter()
            .any(|(page, sheet)| named(name, page, sheet))
        {
            let mut all: Vec<(u32, &str, &str)> = layout
                .sheets
                .iter()
                .map(|(page, sheet)| {
                    let number = page
                        .strip_prefix("sheet-")
                        .and_then(|n| n.parse().ok())
                        .unwrap_or(u32::MAX);
                    (
                        number,
                        sheet["name"].as_str().unwrap_or(page),
                        page.as_str(),
                    )
                })
                .collect();
            all.sort();
            let all: Vec<String> = all
                .iter()
                .map(|(number, name, page)| match number {
                    &u32::MAX => format!("{name} ({page})"),
                    number => format!("{number}: {name}"),
                })
                .collect();
            return Err(no_page(id, name, &all));
        }
    }
    layout
        .sheets
        .retain(|page, sheet| pages.iter().any(|name| named(name, page, sheet)));
    Ok(())
}

/// The refusal of `--page name`, which names none of the pages `listed`.
fn no_page(id: &str, name: &str, listed: &[String]) -> anyhow::Error {
    anyhow::anyhow!(
        "{id} has no page {name}: give --sheet a page's name or number; its pages are {}",
        listed.join(", ")
    )
}

/// The sheets of `extraction` that `pages` name, by their name or their
/// number in the extraction `original` of the original (1 for the first), in
/// their order; every sheet without `pages`.
fn extraction_pages<'a>(
    id: &str,
    extraction: &'a crate::extraction::Extraction,
    original: &crate::extraction::Extraction,
    pages: &[String],
) -> Result<std::borrow::Cow<'a, crate::extraction::Extraction>> {
    if pages.is_empty() {
        return Ok(std::borrow::Cow::Borrowed(extraction));
    }
    let numbers: HashMap<&str, usize> = original
        .sheets
        .iter()
        .enumerate()
        .filter_map(|(index, sheet)| Some((sheet["name"].as_str()?, index + 1)))
        .collect();
    let named = |name: &str, sheet: &crate::extraction::Sheet| {
        let own = sheet["name"].as_str().unwrap_or("");
        own == name
            || numbers
                .get(own)
                .is_some_and(|number| name.parse() == Ok(*number))
    };
    for name in pages {
        if !extraction.sheets.iter().any(|sheet| named(name, sheet)) {
            let all: Vec<String> = extraction
                .sheets
                .iter()
                .map(|sheet| {
                    let own = sheet["name"].as_str().unwrap_or("");
                    match numbers.get(own) {
                        Some(number) => format!("{number}: {own}"),
                        None => own.to_owned(),
                    }
                })
                .collect();
            return Err(no_page(id, name, &all));
        }
    }
    let mut kept = extraction.clone();
    kept.sheets
        .retain(|sheet| pages.iter().any(|name| named(name, sheet)));
    Ok(std::borrow::Cow::Owned(kept))
}

fn elements_view<'a>(
    id: &'a str,
    proposal: bool,
    layout: &'a Layout,
    interpretation: &'a elements::Interpretation,
    values: Option<&'a ElementValues>,
) -> Result<Lazy<'a>> {
    Ok(Lazy::Object(vec![
        ("schema_version", Lazy::Value(json!("1"))),
        ("document_id", Lazy::Value(json!(id))),
        ("proposal", Lazy::Value(json!(proposal))),
        ("pages", elements_pages(layout, interpretation, values)?),
    ]))
}

/// The value each element of a document holds, as its content gives it:
/// agents read an element's ID, then read the document again for its text.
pub(super) struct ElementValues {
    /// The content page of each page read, by page ID.
    pages: HashMap<String, elements::GridPage>,
}

impl ElementValues {
    /// The values of the pages of `layout`, of the document `inspected` in
    /// `dir`: only their content pages are read, which an inspection of
    /// files it found valid before does not read.
    fn read(dir: &Path, inspected: &Inspection, layout: &Layout) -> Result<Self> {
        let mut pages = HashMap::default();
        for page in layout.sheets.keys() {
            let Some(name) = inspected.page_files.get(page) else {
                continue;
            };
            let path = dir.join(name);
            let text =
                fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
            let grid = identity::runtime_grid(&text, layout, &inspected.extraction)
                .with_context(|| name.clone())?;
            pages.insert(page.clone(), grid);
        }
        Ok(Self { pages })
    }

    /// The text, number or boolean the element `id` of `page`, looked up in
    /// `lookup`, holds; none when it holds none.
    fn value(
        &self,
        lookup: &identity::SheetLookup<'_>,
        page: &str,
        id: &str,
    ) -> Result<Option<Value>> {
        let Ok((block, row, column)) = lookup.binding(id)? else {
            return Ok(None);
        };
        // A cell holding a formula holds the formula there, not what it reads.
        if block == "formulas" {
            return Ok(None);
        }
        let Some((row, column)) = lookup.place(&block, &row, &column)? else {
            return Ok(None);
        };
        Ok(self
            .pages
            .get(page)
            .and_then(|grid| grid.get(&block, &row, &column))
            .map(|value| &value.value)
            .filter(|value| matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_)))
            .cloned())
    }
}

/// The values of one page of [`ElementValues`], with what looks up its
/// elements.
type PageValues<'a> = Option<std::rc::Rc<(&'a ElementValues, identity::SheetLookup<'a>, &'a str)>>;

/// `item`, an element or a table cell, with the value its ID holds in
/// `values`.
fn with_value(item: &mut Value, values: &PageValues<'_>) -> Result<()> {
    if let Some(values) = values
        && let Some(id) = item["id"].as_str()
        && let Some(value) = values.0.value(&values.1, values.2, id)?
    {
        item["value"] = value;
    }
    Ok(())
}

/// The `pages` of [`elements_view`]: what it reads of the document itself,
/// with the value of each element in `values`.
fn elements_pages<'a>(
    layout: &'a Layout,
    interpretation: &'a elements::Interpretation,
    values: Option<&'a ElementValues>,
) -> Result<Lazy<'a>> {
    let mut pages = vec![];
    for (page_id, sheet) in &layout.sheets {
        let found = &interpretation[page_id];
        let font = element_font(sheet)?;
        let mut members = vec![("name", Lazy::Borrowed(&sheet["name"]))];
        if let Some(font) = &font {
            members.push(("element_font", Lazy::Value(font.clone())));
        }
        let held: PageValues<'a> = values.map(|values| {
            std::rc::Rc::new((
                values,
                identity::SheetLookup::new(sheet, page_id),
                page_id.as_str(),
            ))
        });
        let metadata = Lazy::Items(Box::new(sheet.metadata.iter().map(move |element| {
            resolved_element(&sheet.fields, element, found, font.clone(), held.clone())
        })));
        members.push(("visuals", Lazy::Borrowed(&sheet["visuals"])));
        members.push(("element_metadata", metadata));
        pages.push((page_id.as_str(), Lazy::Object(members)));
    }
    Ok(Lazy::Object(pages))
}

/// The element metadata `element` of the layout `sheet` with its fonts
/// resolved, but those that are the page's `element_font`, `default`: those
/// of the cells of each row of a table, made row by row.
fn resolved_element<'a>(
    sheet: &'a Value,
    element: &'a Meta,
    found: &'a elements::Found,
    default: Option<Value>,
    values: PageValues<'a>,
) -> Result<Lazy<'a>> {
    let Some(rows) = element.records() else {
        // Only a text or formula element has a font.
        let text = matches!(element, Meta::Text(_));
        let default = default.filter(|_| text);
        let mut element = element.to_value();
        resolve_font(sheet, &mut element, default.as_ref())?;
        // A formula element's value is its formula, which the cell holds.
        if element["type"] == "text" {
            with_value(&mut element, &values)?;
        }
        // An element outside a table is short: one line of the file.
        return Ok(Lazy::Line(element));
    };
    // The cells of the table, which a cell's headers are among.
    let present: foldhash::HashSet<&str> = rows
        .iter()
        .flat_map(|row| &row.cells)
        .map(|cell| cell.id())
        .collect::<Result<_>>()?;
    let mut members = element
        .table_fields()
        .context("table metadata missing")?
        .lazy_members();
    members.push((
        "rows",
        Lazy::Items(Box::new(rows.iter().map(move |row| {
            let mut row = row.to_value();
            for cell in row["cells"].as_array_mut().context("table cells missing")? {
                elements::interpret_cell(cell, found, &present)?;
                resolve_font(sheet, cell, default.as_ref())?;
                with_value(cell, &values)?;
            }
            Ok(Lazy::Value(row))
        }))),
    ));
    Ok(Lazy::Object(members))
}

/// The elements or table rows [`check_elements`] checks together.
const ELEMENTS_PART: usize = 2048;

/// Checks [`elements_view`] of `layout` with `check` a part at a time: each
/// page with its visuals and no elements, then with at most
/// [`ELEMENTS_PART`] of its elements, and each table with at most as many of
/// its rows, as no part of the contract relates the items of a list.
fn check_elements(
    id: &str,
    proposal: bool,
    layout: &Layout,
    interpretation: &elements::Interpretation,
    values: &ElementValues,
    check: impl Fn(&Value) -> Result<()>,
) -> Result<()> {
    let read = |pages: serde_json::Map<String, Value>| {
        let mut out = json!({"schema_version":"1","document_id":id,"proposal":proposal});
        out["pages"] = Value::Object(pages);
        out
    };
    check(&read(serde_json::Map::new()))?;
    for (page_id, typed) in &layout.sheets {
        let sheet = &typed.fields;
        let found = &interpretation[page_id];
        let font = element_font(typed)?;
        let page = |metadata: Vec<Value>, visuals: Value| {
            let mut page = json!({"name":sheet["name"],"visuals":visuals});
            if let Some(font) = &font {
                page["element_font"] = font.clone();
            }
            page["element_metadata"] = Value::Array(metadata);
            read([(page_id.clone(), page)].into_iter().collect())
        };
        check(&page(vec![], sheet["visuals"].clone()))?;
        let held: PageValues<'_> = Some(std::rc::Rc::new((
            values,
            identity::SheetLookup::new(typed, page_id),
            page_id.as_str(),
        )));
        let mut batch = vec![];
        for element in &typed.metadata {
            let members = match resolved_element(sheet, element, found, font.clone(), held.clone())?
            {
                Lazy::Object(members) => members,
                other => {
                    batch.push(other.into_value()?);
                    if batch.len() == ELEMENTS_PART {
                        check(&page(std::mem::take(&mut batch), json!({})))?;
                    }
                    continue;
                }
            };
            let mut head = serde_json::Map::new();
            let mut rows = None;
            for (key, member) in members {
                match member {
                    Lazy::Items(items) if key == "rows" => rows = Some(items),
                    member => {
                        head.insert(key.to_owned(), member.into_value()?);
                    }
                }
            }
            let mut rows = rows.context("table rows missing")?.peekable();
            let mut first = true;
            while first || rows.peek().is_some() {
                first = false;
                let chunk = rows
                    .by_ref()
                    .take(ELEMENTS_PART)
                    .map(|row| row?.into_value())
                    .collect::<Result<Vec<_>>>()?;
                let mut table = Value::Object(head.clone());
                table["rows"] = Value::Array(chunk);
                check(&page(vec![table], json!({})))?;
            }
        }
        if !batch.is_empty() {
            check(&page(batch, json!({})))?;
        }
    }
    Ok(())
}

fn fingerprint_of(files: &serde_json::Map<String, Value>) -> String {
    hash(&encoded(&Value::Object(files.clone())))
}

/// Whether the file at `path` of a document is hashed for its fingerprint
/// as a text, with each CRLF as LF.
fn hashed_as_text(path: &Path) -> bool {
    ["md", "yml", "yaml", "json"].contains(&path.extension().and_then(|s| s.to_str()).unwrap_or(""))
}

#[cfg(test)]
mod shown_reading_tests {
    use super::sheet_edit::Position;
    use super::test_project::*;
    use super::*;

    /// The formulas read are those the workbook is written with: the
    /// original's with their references moved, the edited and the new ones.
    #[test]
    fn formulas_are_read_as_they_are_written() {
        let project = Project::orders();
        project
            .values(json!([
                {"sheet":"S","cell":"C2","before":"=B2*10","after":"=B2*11"},
                {"sheet":"S","cell":"B5","before":null,"after":"=SUM(B2:B3)","formula":true},
            ]))
            .unwrap();
        let as_written = |project: &Project, held: &[&str]| {
            for sheet in ["S", "T"] {
                assert_eq!(project.read(sheet), project.shown(sheet), "{sheet}");
            }
            let read = [project.read("S"), project.read("T")].concat();
            for cell in held {
                assert!(read.iter().any(|shown| shown == cell), "{cell}: {read:?}");
            }
        };
        as_written(&project, &["C2==B2*11", "C3==B3*10", "B5==SUM(B2:B3)"]);
        project
            .insert_rows("new", Position::After("2".into()), 1)
            .unwrap();
        as_written(
            &project,
            &["C2==B2*11", "C4==B4*10", "B6==SUM(B2:B4)", "A1==S!C4"],
        );
        // Formulas given and edited as they are read now, on another sheet
        // too; one the operations leave as it is needs no operation named.
        project
            .values(json!([
                {"sheet":"S","cell":"C3","before":null,"after":"=B4+B6","formula":true},
                {"sheet":"S","cell":"C4","before":"=B4*10","after":"=B4*12"},
                {"sheet":"T","cell":"A1","before":"=S!C4","after":"=S!C4+S!C2"},
            ]))
            .unwrap();
        as_written(&project, &["C3==B4+B6", "C4==B4*12", "A1==S!C4+S!C2"]);
        project
            .insert_rows("top", Position::After("1".into()), 2)
            .unwrap();
        as_written(
            &project,
            &["C5==B6+B8", "C6==B6*12", "B8==SUM(B4:B6)", "A1==S!C6+S!C4"],
        );
        project.delete_rows("gone", "6", 1).unwrap();
        as_written(&project, &["A1==S!#REF!+S!C4"]);
    }

    /// An edit whose `before` is the formula as the original writes it, as
    /// the content holds it, is of the original's places still.
    #[test]
    fn a_formula_is_edited_as_the_content_holds_it_too() {
        let project = Project::orders();
        project
            .insert_rows("new", Position::After("2".into()), 1)
            .unwrap();
        project
            .values(json!([{"sheet":"S","cell":"C4","before":"=B3*10","after":"=B3*12"}]))
            .unwrap();
        assert!(project.shown("S").contains(&"C4==B4*12".to_owned()));
        assert_eq!(project.read("S"), project.shown("S"));
    }

    /// A sheet added, with rows of its own, leaves the reading as it is.
    #[test]
    fn a_sheet_added_does_not_stand_in_the_way() {
        let project = Project::orders();
        let edit = WorksheetEdit {
            name: "写し".into(),
            from: Some("S".into()),
            next_to: None,
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
        };
        project.store.add_worksheet(BOOK, false, &edit).unwrap();
        let mut rows = sheet_edit(
            "rows",
            super::sheet_edit::Axis::Rows,
            super::sheet_edit::EditKind::Delete {
                from: "2".into(),
                count: 1,
            },
        );
        rows.sheet = "写し".into();
        project.store.edit_sheet(BOOK, false, &rows).unwrap();
        assert_eq!(project.read("S"), project.shown("S"));
    }

    /// The result the original keeps for a formula is not that of another.
    #[test]
    fn a_formula_edited_is_read_without_a_value() {
        let project = Project::orders();
        project
            .values(json!([
                {"sheet":"S","cell":"C2","before":"=B2*10","after":"=B2*11"},
            ]))
            .unwrap();
        let (reading, _) = project.store.extraction_view(BOOK, false, &[]).unwrap();
        let cell = |address: &str| {
            array(&reading["sheets"][0]["cells"])
                .unwrap()
                .iter()
                .find(|cell| cell["address"] == address)
                .unwrap()
                .clone()
        };
        assert_eq!(cell("C2")["formula"], "B2*11");
        assert!(cell("C2")["value"].is_null());
        assert!(!cell("C3")["value"].is_null());
    }
}

#[cfg(test)]
mod operation_id_tests {
    use super::*;

    #[test]
    fn operation_id_uses_first_gap_and_exact_prefix() {
        let recorded = vec![
            json!({"id":"add-rows-1"}),
            json!({"id":"add-rows-3"}),
            json!({"id":"add-rows-02"}),
            json!({"id":"add-columns-2"}),
            // The operations of one move share its number.
            json!({"id":"move-rows-1-insert"}),
            json!({"id":"move-rows-1-set-link-1"}),
            json!({"id":"move-rows-1-delete"}),
        ];
        assert_eq!(next_operation_id(&recorded, "add-rows"), "add-rows-2");
        assert_eq!(next_operation_id(&recorded, "move-rows"), "move-rows-2");
        assert_eq!(next_operation_id(&[], "add-slides"), "add-slides-1");
    }

    #[test]
    #[ignore = "manual operation ID performance measurement"]
    fn measure_operation_ids() {
        for count in [1_000, 4_000] {
            let recorded: Vec<_> = (1..=count)
                .map(|n| json!({"id":format!("add-rows-{n}")}))
                .collect();
            let mut times = vec![];
            for _ in 0..5 {
                let start = std::time::Instant::now();
                let id = next_operation_id(&recorded, "add-rows");
                times.push(start.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(id, format!("add-rows-{}", count + 1));
            }
            times.sort_by(f64::total_cmp);
            eprintln!("operation_ids count={count} median_ms={:.3}", times[2]);
        }
    }
}
