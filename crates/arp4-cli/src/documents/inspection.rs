use super::*;
use foldhash::{HashMap, HashSet};

/// Why an edit reaching outside the document is refused, and what to do.
const OUTSIDE_REFUSED: &str = "edits do not write what reaches outside the document unless external_references of .arp/config.yml is allow, which the user sets; tell the user what was asked for and leave the setting as it is";

/// Checks the text of a formula an edit gives, without its `=`: that it
/// reaches nothing outside the workbook, unless `outside` lets it, and that
/// Excel reads it. What it reaches is told first, as no other notation of
/// such a formula is taken either.
pub(super) fn check_formula(formula: &str, outside: bool) -> Result<()> {
    if !outside && let Some(reached) = excel::external_reference(formula) {
        bail!("the formula ={formula} reaches {reached}: {OUTSIDE_REFUSED}");
    }
    excel::check_formula(formula)
}

/// The refusal of a command that takes a reviewed document, which `document`
/// is not. The command may take several, as a capture does.
fn not_reviewed(document: &str) -> anyhow::Error {
    Rejection(json!({"code":"not_reviewed","document_id":document,"message":"the document is not reviewed as it stands: it was never reviewed, or an edit after its review changed it (every edit calls for a review again); run documents review <document> --reviewer <name>, then this command again. The reviewer is whoever checks the document: checking a change the user asked you to make, give your own name (the agent doing the work) and do not stop to ask the user for one"})).into()
}

impl Store {
    pub fn inspect(&self, dir: &Path, require_reviewed: bool) -> Result<Inspection> {
        if !require_reviewed && let Some(left) = self.left(dir)? {
            return Ok(left);
        }
        self.inspect_with(dir, require_reviewed, &BTreeMap::new())
    }
    /// Inspects the document as it would be with the files in `planned` (by
    /// name, like `mappings.yml`) written or removed, so an edit is validated
    /// before anything is written.
    pub(super) fn inspect_with(
        &self,
        dir: &Path,
        require_reviewed: bool,
        planned: &Planned,
    ) -> Result<Inspection> {
        Ok(self
            .inspect_layout(dir, require_reviewed, planned, &Keep::default())?
            .0)
    }
    /// [`Store::inspect_with`] together with what `keep` asks for of what the
    /// inspection read. Otherwise the layout is dropped as soon as the pages
    /// are read: it is as large as the extraction. Files an inspection by this
    /// program found valid before are read but not validated again.
    pub(super) fn inspect_layout(
        &self,
        dir: &Path,
        require_reviewed: bool,
        planned: &Planned,
        keep: &Keep<'_>,
    ) -> Result<(Inspection, Kept)> {
        let files = self
            .file_hashes_with(dir, planned)?
            .ok_or_else(|| self.not_found(dir))?;
        let known = self.known_inspection(&fingerprint_of(&files));
        self.inspect_files(dir, &files, require_reviewed, planned, keep, known, true)
    }
    /// [`Store::inspect`] for a command that reads none of the content values,
    /// fonts and mapping entries, which are left empty, with the layout when
    /// `layout` asks for it. Files an inspection by this program found valid
    /// before, by the hash of every one of them, are not validated again, nor
    /// are their content pages read: validating a large workbook takes seconds.
    /// What is not in the files is checked as every inspection checks it: the
    /// document's place and ID, its original and its review.
    pub(super) fn inspect_records(
        &self,
        dir: &Path,
        require_reviewed: bool,
        layout: bool,
    ) -> Result<(Inspection, Option<Layout>)> {
        let files = self.file_hashes(dir)?.ok_or_else(|| self.not_found(dir))?;
        let known = self.known_inspection(&fingerprint_of(&files));
        let keep = Keep {
            layout,
            ..Default::default()
        };
        let (mut inspected, kept) = self.inspect_files(
            dir,
            &files,
            require_reviewed,
            &Planned::new(),
            &keep,
            known,
            false,
        )?;
        inspected.release_content();
        Ok((inspected, kept.layout))
    }
    /// The inspection of the files whose hashes are `files`; with `known`, what
    /// an earlier inspection found of the same files, which are then not
    /// validated again. Unless `with_content` asks for the content values, fonts
    /// and mapping entries, known files are not read past their records.
    #[allow(clippy::too_many_arguments)]
    fn inspect_files(
        &self,
        dir: &Path,
        files: &serde_json::Map<String, Value>,
        require_reviewed: bool,
        planned: &Planned,
        keep: &Keep<'_>,
        mut known: Option<Known>,
        with_content: bool,
    ) -> Result<(Inspection, Kept)> {
        let fp = fingerprint_of(files);
        let metadata = self.management(dir)?;
        let meta = read(&metadata.join("document.yml"), Some("document"))?;
        let id = string(&meta["document_id"])?;
        let entry = if dir.join("proposal.json").is_file() {
            self.entry("changes", id)?
        } else {
            self.document(id)?
        };
        ensure!(entry == dir, "document path identity mismatch");
        ensure!(
            meta["source"]["path"] == self.source_path(id)?,
            "document source does not match its ID; re-import the original"
        );
        let ext_key = string(&meta["extraction"])?;
        // The file hash is the hash of the canonical encoding ARP wrote, which the key names.
        ensure!(
            files["extraction.json"] == ext_key,
            "extraction integrity failure"
        );
        let extraction = if known.is_some() {
            crate::extraction::read_known_record(&metadata)?
        } else {
            crate::extraction::read_record(&metadata)?
        };
        // Read once for the axes and the layout, which each read it.
        let stored_layout = identity::read_stored(dir, planned)?;
        let (axes, axes_digest) = stored_layout.axes()?;
        // The extraction takes its document and original from this document.yml
        // when it is read; the extraction key above ties it to the file.
        let layout = if with_content || known.is_none() || keep.layout {
            Some(identity::load_stored(
                stored_layout,
                dir,
                &extraction,
                planned,
            )?)
        } else {
            None
        };
        let original = self.original(string(&meta["source"]["path"])?)?;
        let source_missing = original.is_none();
        let source_current = original
            .map(|original| {
                // Read a part at a time: an original can be large.
                Ok::<_, anyhow::Error>(
                    crate::data::hash_file(&original, false)? == meta["source"]["sha256"],
                )
            })
            .transpose()?
            .unwrap_or(false);
        if !with_content && let Some(known) = known.take() {
            debug_assert!(keep.pages.is_empty(), "known files read no content page");
            let mut mappings = complete_mappings(read_planned(
                "mappings.yml",
                &metadata.join("mappings.yml"),
                planned,
                "mappings",
            )?);
            if mappings.get("interpretation").is_none() {
                mappings["interpretation"] =
                    crate::document_structure::empty_corrections(&extraction, ext_key);
            }
            // As with_default_entries leaves them: the entries are its own.
            mappings["entries"] = json!([]);
            let (extraction, original) = with_added_sheets(extraction, &mappings["operations"])?;
            let reviewed = self.reviewed(&metadata, dir, &fp, planned)?;
            if require_reviewed && !reviewed {
                self.ensure_original_of(&meta, source_current)?;
                return Err(not_reviewed(id));
            }
            return Ok((
                Inspection {
                    meta,
                    extraction,
                    original,
                    mappings,
                    operated: None,
                    entries: Entries::default(),
                    content: ContentFields::default(),
                    page_files: known.page_files,
                    fingerprint: fp,
                    reviewed,
                    source_current,
                    source_missing,
                    axes,
                    axes_digest,
                    structure_sha256: known.structure_sha256,
                    pending: known.pending,
                    content_edited: known.content_edited,
                },
                Kept {
                    layout,
                    pages: BTreeMap::new(),
                },
            ));
        }
        let layout = layout.expect("loaded for an inspection validating the files");
        let mut stored = complete_mappings(read_planned(
            "mappings.yml",
            &metadata.join("mappings.yml"),
            planned,
            "mappings",
        )?);
        // The sheets operations add are read as sheets of the workbook.
        let (extraction, original) = with_added_sheets(extraction, &stored["operations"])?;
        // Every file besides the records and assets is a content page, read once here.
        let mut content_pages = vec![];
        let mut page_files = BTreeMap::new();
        for (name, path) in self.planned_files(dir, planned)? {
            if name.starts_with("assets/")
                || RECORDS.contains(&name.as_str())
                || name == "proposal.json"
            {
                continue;
            }
            ensure!(
                name.starts_with("content/") && (name.ends_with(".yml") || name.ends_with(".yaml")),
                "unmanaged document file: {name}"
            );
            // Held typed: as JSON, the rows of a page took several times its values.
            let page = match planned.get(&name) {
                Some(Some(bytes)) => {
                    identity::runtime_grid(std::str::from_utf8(bytes)?, &layout, &extraction)
                }
                _ => identity::runtime_grid(
                    &fs::read_to_string(&path)
                        .with_context(|| format!("read {}", path.display()))?,
                    &layout,
                    &extraction,
                ),
            }
            .with_context(|| name.clone())?;
            page_files.insert(string(&page.fields["page_id"])?.to_owned(), name);
            content_pages.push(page);
        }
        let structure_sha256 = layout["structure_sha256"].as_str().map(str::to_owned);
        let formula_places = identity::formula_places(&layout)?;
        let layout = keep.layout.then_some(layout);
        // A journal recording nothing is not stored: it is the one of this
        // extraction.
        if stored.get("interpretation").is_none() {
            stored["interpretation"] =
                crate::document_structure::empty_corrections(&extraction, ext_key);
        }
        // Checked like the original, with the pages slide operations delete or add.
        let operated = operated_extraction(&extraction, &stored["operations"])?;
        let (mappings, entries) = with_default_entries(stored, &operated)?;
        // What the files hold is checked unless known valid; read, it is
        // made into the inspection either way.
        let validate = known.is_none();
        let journal = &mappings["interpretation"];
        if validate {
            crate::document_structure::validate_corrections(journal)?;
        }
        if validate && !structure_format(&meta)? {
            ensure!(
                journal["elements"].as_array().is_some_and(Vec::is_empty)
                    && journal["readings"].as_array().is_some_and(Vec::is_empty)
                    && journal["cell_states"].as_array().is_some_and(Vec::is_empty)
                    && journal["visuals"].as_array().is_some_and(Vec::is_empty)
                    && journal["regions"].as_array().is_some_and(Vec::is_empty),
                "text document cannot contain structure corrections"
            );
        }
        let native_text = extraction["parser"]
            .as_str()
            .is_some_and(|p| p.contains(";native-text/"));
        let text_format = extraction["parser"]
            .as_str()
            .is_some_and(|p| !p.contains(";cells/"));
        // Word, PowerPoint and HTML lay paragraphs and table rows out as rows,
        // which row operations insert and delete, and PowerPoint slides are
        // copied and deleted; other text formats keep their structure.
        let laid_out = extraction["parser"].as_str().is_some_and(|p| {
            p.contains(";word-blocks/")
                || p.contains(";slide-blocks/")
                || p.contains(";html-blocks/")
        });
        let presentation = Path::new(string(&meta["source"]["path"])?)
            .extension()
            .is_some_and(|extension| {
                extension
                    .to_str()
                    .is_some_and(|e| crate::document_source::is_powerpoint(&e.to_ascii_lowercase()))
            });
        ensure!(
            !validate
                || array(&mappings["operations"])?.iter().all(|o| {
                    if crate::document_source::is_presentation_operation(o) {
                        presentation
                    } else {
                        !text_format
                            || laid_out
                                && matches!(o["kind"].as_str(), Some("insert_rows" | "delete_rows"))
                    }
                }),
            "row operations apply to Excel, Word, PowerPoint and HTML documents, column and image operations to Excel only, and slide and shape operations to PowerPoint only"
        );
        if validate && let Cow::Owned(operated) = &operated {
            ensure_slide_pages(&extraction, operated, &content_pages)?;
        }
        let operations =
            excel::parse_operations(array(&mappings["operations"])?, &operated.sheets)?;
        excel::parse_image_operations(array(&mappings["operations"])?, &operated.sheets)?;
        crate::document_source::parse_shape_operations(array(&mappings["operations"])?)?;
        excel::parse_picture_operations(array(&mappings["operations"])?, &operated.sheets)?;
        // The images of the operations; without one, only the operation can
        // be taken back.
        let images = match validate {
            true => self.recorded_images(dir, id, array(&mappings["operations"])?),
            false => Ok(()),
        };
        if !keep.lost_images {
            images
                .as_ref()
                .map_err(|lost| sheet_edit::rejection("invalid_asset", lost.as_str()))?;
        }
        let mut entries = entries;
        shift_entries(&mut entries, &operated, &operations)?;
        let (mappings, entries) = regenerate_mappings(
            mappings,
            entries,
            &operated,
            &content_pages,
            &operations,
            &formula_places,
        )?;
        // The pages give their values and fonts up; nothing reads them after.
        // Validating the content takes the values out of the pages but those kept.
        let mut content = Self::validate_content(&entries, &operated, content_pages, keep.pages)?;
        let kept_pages = std::mem::take(&mut content.kept);
        if validate {
            let outside = self.external_references()? == crate::project::ExternalReferences::Allow;
            if !outside {
                // The addresses the links of each sheet go to already.
                let links = std::cell::LazyCell::new(|| {
                    let mut links: HashMap<&str, HashSet<String>> = HashMap::default();
                    for sheet in &extraction.sheets {
                        if let Some(name) = sheet["name"].as_str() {
                            let links = links.entry(name).or_default();
                            for link in sheet.items("links") {
                                links.extend(link["url"].as_str().map(str::to_owned));
                            }
                        }
                    }
                    links
                });
                for operation in array(&mappings["operations"])? {
                    if operation["kind"] == "set_link"
                        && let Some(url) = operation["url"].as_str()
                        && !operation["sheet"].as_str().is_some_and(|sheet| {
                            links.get(sheet).is_some_and(|links| links.contains(url))
                        })
                    {
                        bail!(
                            "the link of operation {} goes to {url}: {}",
                            operation["id"].as_str().unwrap_or("?"),
                            OUTSIDE_REFUSED
                        );
                    }
                }
            }
            validate_coverage(
                &operated,
                &mappings,
                &entries,
                &content,
                &operations,
                native_text,
                text_format,
                (!outside).then_some(&formula_places),
            )?;
        }
        let fields = content.fields;
        if validate {
            for asset in array(&extraction["assets"])? {
                let name = string(&asset["path"])?;
                ensure!(
                    !crate::asset_files::kept(name)
                        || hash(&fs::read(under(dir, &format!("assets/{name}"))?)?)
                            == asset["sha256"],
                    "asset evidence changed"
                );
            }
        }
        let reviewed = self.reviewed(&metadata, dir, &fp, planned)?;
        if require_reviewed && !reviewed {
            // No review makes up for an original that changed.
            self.ensure_original_of(&meta, source_current)?;
            return Err(not_reviewed(id));
        }
        let (pending, content_edited) = match &known {
            Some(known) => (known.pending, known.content_edited),
            None => (
                entries
                    .iter(&operated)
                    .filter(|e| e.writeback().is_ok_and(|w| w == "pending"))
                    .count(),
                content_edited(&extraction, &mappings, &entries, &operated, &fields)?,
            ),
        };
        // The defaults are read from the extraction the operations leave.
        let operated = match operated {
            Cow::Owned(operated) => Some(operated),
            Cow::Borrowed(_) => None,
        };
        if validate && images.is_ok() {
            self.save_known_inspection(
                &fp,
                &Known {
                    pending,
                    content_edited,
                    page_files: page_files.clone(),
                    structure_sha256: structure_sha256.clone(),
                },
            );
        }
        Ok((
            Inspection {
                meta,
                extraction,
                original,
                mappings,
                operated,
                entries,
                content: fields,
                page_files,
                fingerprint: fp,
                reviewed,
                source_current,
                source_missing,
                axes,
                axes_digest,
                structure_sha256,
                pending,
                content_edited,
            },
            Kept {
                layout,
                pages: kept_pages,
            },
        ))
    }
    /// Checks the images the recorded `operations` of the document `id` in
    /// `dir` add; the error names the operation of the first one that is
    /// missing or no image, and the ways out.
    pub(super) fn recorded_images(
        &self,
        dir: &Path,
        id: &str,
        operations: &[Value],
    ) -> std::result::Result<(), String> {
        let logical = self.logical(dir).map_err(|error| format!("{error:#}"))?;
        for operation in operations {
            let (Some(asset), Some(operation)) =
                (operation["asset"].as_str(), operation["id"].as_str())
            else {
                continue;
            };
            if let Err(error) = image_asset(&logical, asset) {
                let mut options = format!("--id {operation}");
                if dir.join("proposal.json").is_file() {
                    options.push_str(" --proposal");
                }
                return Err(format!(
                    "{error:#}: the recorded operation {operation} shows this image. Put the file back in {}, or take the operation back with {}",
                    dir.strip_prefix(&self.root)
                        .unwrap_or(dir)
                        .join("assets")
                        .display()
                        .to_string()
                        .replace('\\', "/"),
                    suggest("documents operations remove", &[id], &options)
                ));
            }
        }
        Ok(())
    }
    /// Whether the review of the document in `dir`, whose management folder
    /// is `metadata`, is of its content as `fingerprint` names it. A review
    /// another version of ARP recorded has lapsed.
    fn reviewed(
        &self,
        metadata: &Path,
        dir: &Path,
        fingerprint: &str,
        planned: &Planned,
    ) -> Result<bool> {
        let Some(r) = reading::recorded_review(&metadata.join("review.json"))? else {
            return Ok(false);
        };
        let (_, key) = self.formation(dir)?;
        ensure!(r["formation"] == key, "review/formation identity mismatch");
        self.names_content(dir, &r, "content", fingerprint, planned)
    }
    /// Where what an inspection found of the files `fingerprint` names is kept:
    /// valid for this program and the shared settings it read them with.
    fn known_path(&self, fingerprint: &str) -> Result<PathBuf> {
        let config = hash(&fs::read(under(&self.arp, "config.yml")?)?);
        let key = hash(&encoded(
            &json!({"program":crate::data::program()?,"config":config,"files":fingerprint}),
        ));
        under(&self.arp, &format!("cache/inspection/{key}.json"))
    }
    /// What an inspection by this program found of the files `fingerprint`
    /// names, when one found them valid; none when nothing readable is kept.
    fn known_inspection(&self, fingerprint: &str) -> Option<Known> {
        let bytes = fs::read(self.known_path(fingerprint).ok()?).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
    /// Keeps `known` for the valid files `fingerprint` names, with the newest
    /// others. An inspection that cannot keep it still answers.
    fn save_known_inspection(&self, fingerprint: &str, known: &Known) {
        let Ok(path) = self.known_path(fingerprint) else {
            return;
        };
        if let Ok(bytes) = serde_json::to_vec(known)
            && crate::data::replace_cache(&path, &bytes).is_ok()
            && let Some(directory) = path.parent()
        {
            crate::data::keep_newest(directory, KNOWN_KEPT);
        }
    }
}

/// The inspections kept; saving another removes the oldest.
const KNOWN_KEPT: usize = 64;

/// The summaries of structure replays kept for the status rows.
const SUMMARIES_KEPT: usize = 64;

/// What an inspection found of valid files besides what it reads of them
/// again: what [`Store::inspect_records`] gives without reading the content.
#[derive(serde::Serialize, serde::Deserialize)]
struct Known {
    pending: usize,
    content_edited: bool,
    page_files: BTreeMap<String, String>,
    structure_sha256: Option<String>,
}

/// The cells of an extraction by sheet name and address: the cells of the
/// sheets of each name in the order of their addresses, found by halves. A
/// large workbook has a cell for each of its values, and a map of them took
/// six times the room of this order.
struct CellIndex<'a> {
    extraction: &'a Extraction,
    /// The sheet and cell numbers of the cells of the sheets of each name.
    names: HashMap<&'a str, Vec<(u32, u32)>>,
}

impl<'a> CellIndex<'a> {
    fn new(extraction: &'a Extraction) -> Result<Self> {
        let mut names: HashMap<&str, Vec<(u32, u32)>> = HashMap::default();
        for (si, sheet) in extraction.sheets.iter().enumerate() {
            let cells = names.entry(string(&sheet["name"])?).or_default();
            cells.extend((0..sheet.cells.len() as u32).map(|ci| (si as u32, ci)));
        }
        let address = |at| indexed(extraction, at).address();
        for cells in names.values_mut() {
            cells.sort_unstable_by(|&a, &b| address(a).cmp(address(b)));
            ensure!(
                cells
                    .windows(2)
                    .all(|pair| address(pair[0]) != address(pair[1])),
                "duplicate extraction cell"
            );
        }
        Ok(Self { extraction, names })
    }

    fn cell(&self, at: (u32, u32)) -> crate::extraction::Cell<'a> {
        indexed(self.extraction, at)
    }

    fn address(&self, at: (u32, u32)) -> &'a str {
        self.cell(at).address()
    }

    /// Where the cell `address` of the sheet `sheet` is in the order of the
    /// cells of the sheets of its name.
    fn place(&self, sheet: &str, address: &str) -> Option<usize> {
        let cells = self.names.get(sheet)?;
        cells
            .binary_search_by(|&at| self.address(at).cmp(address))
            .ok()
    }

    fn get(&self, sheet: &str, address: &str) -> Option<crate::extraction::Cell<'a>> {
        let place = self.place(sheet, address)?;
        Some(self.cell(self.names[sheet][place]))
    }

    fn len(&self) -> usize {
        self.names.values().map(Vec::len).sum()
    }
}

/// The cell numbered `ci` of the sheet numbered `si` of `extraction`.
fn indexed(extraction: &Extraction, (si, ci): (u32, u32)) -> crate::extraction::Cell<'_> {
    extraction.sheets[si as usize]
        .cells
        .get(ci as usize)
        .expect("an indexed cell is a cell of its sheet")
}

/// Whether the content differs from the extraction: a row or column
/// operation is pending, a value or formula written back to a cell is not the
/// one the extraction holds there, or a cell it leaves empty is given one.
fn content_edited(
    extraction: &Extraction,
    mappings: &Value,
    entries: &Entries,
    operated: &Extraction,
    fields: &ContentFields,
) -> Result<bool> {
    if !array(&mappings["operations"])?.is_empty() {
        return Ok(true);
    }
    let originals = CellIndex::new(extraction)?;
    for (index, entry) in entries.iter(operated).enumerate() {
        let formula = match entry.writeback() {
            Ok("cell") => false,
            Ok("formula" | "new_formula") => true,
            _ => continue,
        };
        let Some(MappingTarget::Cell { sheet, cell }) = entry.target()? else {
            continue;
        };
        let Some(Field { value, .. }) = fields.get(index) else {
            continue;
        };
        let differs = match originals.get(sheet, cell) {
            None => !value.is_null(),
            Some(old) if formula => {
                value.as_str().and_then(|text| text.strip_prefix('=')) != old.formula()
            }
            Some(old) => old.value() != *value,
        };
        if differs {
            return Ok(true);
        }
    }
    Ok(false)
}
impl Store {
    /// The structure interpretation and its replay report: the extraction with the
    /// document's corrections replayed. None for text formats and a changed original.
    /// Replaying infers every table of the extraction, so only commands reading the
    /// structure ask for it.
    pub fn interpretation(
        &self,
        inspected: &Inspection,
    ) -> Result<Option<(crate::document_structure::Structure, Value)>> {
        if !inspected.source_current {
            return Ok(None);
        }
        self.recorded_interpretation(inspected)
    }
    /// [`Store::interpretation`] of the original the document was made from,
    /// whether or not that original has changed since.
    pub(super) fn recorded_interpretation(
        &self,
        inspected: &Inspection,
    ) -> Result<Option<(crate::document_structure::Structure, Value)>> {
        if !structure_format(&inspected.meta)? {
            return Ok(None);
        }
        self.replayed(inspected).map(Some)
    }
    /// The corrections of the document replayed on its extraction, of any
    /// format, with their report. Only an original as it was extracted is
    /// read, to check that it is: what the records hold of an earlier one is
    /// read from them alone.
    pub(super) fn replayed(
        &self,
        inspected: &Inspection,
    ) -> Result<(crate::document_structure::Structure, Value)> {
        let replay = if inspected.source_current {
            crate::document_structure::replay_verified_corrections
        } else {
            crate::document_structure::replay_earlier_corrections
        };
        // Inspection verified the extraction against this key.
        replay(
            &self.root,
            &inspected.mappings["interpretation"],
            inspected.original_extraction(),
            string(&inspected.meta["extraction"])?,
            &inspected.axes,
        )
    }
    /// The structure interpretation of the document, whose original must be
    /// the one it was made from, and its replay report ([`Store::interpretation`]).
    pub fn current_interpretation(
        &self,
        inspected: &Inspection,
    ) -> Result<(crate::document_structure::Structure, Value)> {
        self.ensure_original(inspected)?;
        self.interpretation(inspected)?.ok_or_else(|| {
            super::structure_view::no_structure(
                inspected.meta["document_id"]
                    .as_str()
                    .unwrap_or("the document"),
            )
        })
    }
    /// Refuses an edit of a document no export would write: one whose
    /// original is not the one it was made from ([`Store::ensure_original`]),
    /// or is digitally signed.
    pub(super) fn ensure_editable(&self, inspected: &Inspection) -> Result<()> {
        self.ensure_original(inspected)?;
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        if crate::document_source::is_office(&import::extension(&source)) {
            crate::document_source::ensure_original_unsigned(&source).map_err(|error| {
                sheet_edit::rejection("writeback_refused", format!("{error:#}"))
            })?;
        }
        Ok(())
    }
    /// Refuses a document whose original is not the one it was made from,
    /// with what brings it up to date.
    pub(super) fn ensure_original(&self, inspected: &Inspection) -> Result<()> {
        self.ensure_original_of(&inspected.meta, inspected.source_current)
    }
    /// [`Store::ensure_original`] of the document or proposal `meta`
    /// describes, whose original is the one it was made from when `current`.
    pub(super) fn ensure_original_of(&self, meta: &Value, current: bool) -> Result<()> {
        let Some((message, next)) = self.original_since(meta, current)? else {
            return Ok(());
        };
        let mut payload = json!({"code":"source_changed","message":message});
        if !next.is_empty() {
            payload["next_actions"] = json!(next);
        }
        Err(Rejection(payload).into())
    }
    /// What became of the original of the document `meta` describes since it
    /// was made from it, and the commands that bring the document up to date;
    /// none while the original is the same, as `current` tells.
    pub(super) fn original_since(
        &self,
        meta: &Value,
        current: bool,
    ) -> Result<Option<(String, Vec<String>)>> {
        if current {
            return Ok(None);
        }
        let path = string(&meta["source"]["path"])?;
        let id = string(&meta["document_id"])?;
        let Some(original) = self.original(path)? else {
            return Ok(Some((
                format!(
                    "the original {path} is missing since it was imported; put it back at that place, or take the document to it with documents move if it was moved, then run the command again"
                ),
                vec![],
            )));
        };
        // The version of the original there now may wait as a proposal, which
        // another import leaves as it is.
        let proposed = self
            .entry("changes", id)
            .map(|dir| dir.join("document.yml"))
            .ok()
            .filter(|meta| meta.is_file())
            .and_then(|meta| read(&meta, None).ok())
            .map(|meta| meta["source"]["sha256"].clone());
        Ok(Some(
            if proposed.is_some()
                && proposed == Some(json!(crate::data::hash_file(&original, false)?))
            {
                (
                    format!(
                        "the original {path} changed since this document was made from it, and its new version waits as the proposal of {id}: adopt it, or name it with --proposal where the command takes that"
                    ),
                    vec![suggest("documents status", &[id], "")],
                )
            } else {
                let import = suggest("documents import", &[path], "--adopt");
                (
                    format!(
                        "the original {path} changed since it was imported; run `{import}`, then run the command again on the document, or on its proposal where the import keeps the work of the document from it"
                    ),
                    vec![import],
                )
            },
        ))
    }
    /// What a status row reads of [`Store::interpretation`]: whether it is
    /// ready, the number of conflicts of its replay and the digest of its
    /// elements. Replaying infers and checks every table, so the summary is
    /// saved under what the replay reads, as the correction journal, the
    /// extraction, the stored rows and columns, the original and the program,
    /// and reused while they are the same, as after an edit of values or rows.
    /// A journal with image regions also reads their files and is replayed
    /// every time.
    fn structure_summary(&self, inspected: &Inspection) -> Result<Option<Value>> {
        let compute = || -> Result<Value> {
            let Some((structure, report)) = self.interpretation(inspected)? else {
                return Ok(Value::Null);
            };
            Ok(json!({"ready":report["ready"] == true,
                "conflicts":report["conflicts"].as_array().map(Vec::len).unwrap_or(0),
                "digest":elements::interpretation_digest(&structure.elements)?}))
        };
        let journal = &inspected.mappings["interpretation"];
        let summary = if !inspected.source_current
            || journal["regions"].as_array().is_some_and(|r| !r.is_empty())
        {
            compute()?
        } else {
            let inputs = json!({"document":inspected.meta["document_id"],
                "source":inspected.meta["source"],"extraction":inspected.meta["extraction"],
                "journal":journal,"axes":inspected.axes_digest});
            self.cached_result("structure-status", &inputs, SUMMARIES_KEPT, compute)?
        };
        Ok((!summary.is_null()).then_some(summary))
    }
    fn validate_content(
        entries: &Entries,
        extraction: &Extraction,
        pages: Vec<elements::GridPage>,
        keep: &[&str],
    ) -> Result<ValidatedContent> {
        // Positioned entries by page and block, so that each table block does not
        // scan every entry of a document with many sheets, slides or pages.
        // The entries by number: their positions are read again where they
        // are used, as a large sheet has an entry for each cell.
        let mut positioned: BTreeMap<(&str, &str), Vec<u32>> = BTreeMap::new();
        for (index, e) in entries.iter(extraction).enumerate() {
            if e.position()?.is_some() {
                positioned
                    .entry((e.page()?, e.block()?))
                    .or_default()
                    .push(u32::try_from(index)?);
            }
        }
        let mut fields = ContentFields::new(entries.len());
        // The page, block and field of each entry given a value that may
        // repeat another's.
        let mut keyed = HashSet::default();
        let mut kept_pages = BTreeMap::new();
        let mut expected = BTreeMap::new();
        let mut page_ids = BTreeSet::new();
        for mut page in pages {
            let page_id = string(&page.fields["page_id"])?.to_owned();
            ensure!(page_ids.insert(page_id.clone()), "duplicate page ID");
            // Values are moved into the fields rather than copied, but those of a
            // page kept, which the page keeps too, and each font of the page is
            // shared by the fields that have it.
            let kept = keep.contains(&page.fields["title"].as_str().unwrap_or(""));
            let font_table = match kept {
                true => page.font_table.clone(),
                false => std::mem::take(&mut page.font_table),
            };
            let font_table: Vec<Arc<Value>> = match font_table {
                Value::Array(fonts) => fonts.into_iter().map(Arc::new).collect(),
                _ => vec![],
            };
            // The notes, and the blocks of rows: those titled and those of values.
            let mut blocks: BTreeSet<String> = page.titles.keys().cloned().collect();
            blocks.extend(page.values.iter().map(|v| v.block.to_string()));
            let mut page_blocks = blocks.clone();
            page_blocks.insert("extraction-notes".into());
            expected.insert(page_id.clone(), page_blocks);
            for block in blocks {
                let start = page.values.partition_point(|v| *v.block < *block);
                let rows = &mut page.values[start..];
                let end = rows.partition_point(|v| *v.block == *block);
                let rows = &mut rows[..end];
                // Whether each value is an entry's, by its place among the
                // values in order, which is their position's.
                let mut consumed = vec![false; rows.len()];
                let block_entries = positioned
                    .get(&(page_id.as_str(), block.as_str()))
                    .map_or(&[][..], Vec::as_slice);
                for &index in block_entries {
                    let index = index as usize;
                    let e = entries.get(index, extraction);
                    let pos = e.position()?.context("table entry position missing")?;
                    let (row, col) = (pos.row, pos.column);
                    let at = rows
                        .binary_search_by(|v| (&*v.row, &*v.column).cmp(&(row, col)))
                        .ok()
                        .context("missing table position")?;
                    ensure!(
                        !std::mem::replace(&mut consumed[at], true),
                        "duplicate table position"
                    );
                    let value = &mut rows[at];
                    ensure!(
                        kind(&value.value) != "object"
                            && (value.value.is_null() || kind(&value.value) == pos.kind),
                        "table type/value mismatch"
                    );
                    ensure!(!e.field_is_null(), "table field required");
                    let font = match value.font {
                        None => None,
                        Some(index) => Some(Arc::clone(
                            font_table
                                .get(index as usize)
                                .with_context(|| format!("unknown font index {index}"))?,
                        )),
                    };
                    let field = Field {
                        value: match kept {
                            true => value.value.clone(),
                            false => value.value.take(),
                        },
                        font,
                    };
                    ensure!(
                        e.unique()
                            || keyed.insert((e.page()?, e.block()?, e.field().unwrap_or(""))),
                        "duplicate table field"
                    );
                    fields.set(index, field);
                }
                ensure!(consumed.iter().all(|&c| c), "unmapped table value");
            }
            if kept {
                kept_pages.insert(page_id, page);
            }
        }
        ensure!(!page_ids.is_empty(), "content is empty");
        Ok(ValidatedContent {
            fields,
            expected,
            kept: kept_pages,
        })
    }
    pub fn status(
        &self,
        id: Option<&str>,
        proposal: Option<&str>,
        require_reviewed: bool,
    ) -> Result<Value> {
        let mut dirs = vec![];
        if let Some(p) = proposal {
            dirs.push((p.to_owned(), self.proposal(p)?))
        } else if let Some(id) = id {
            let typed = id.replace('\\', "/");
            let mut id = typed.trim_end_matches('/').to_owned();
            let mut adopted = self.ids("documents", Some(&id))?;
            let mut proposed = self.ids("changes", Some(&id))?;
            // The path of an original, or of a folder of originals, is taken
            // as its ID.
            if adopted.is_empty()
                && proposed.is_empty()
                && let Ok((_, original)) = self.resolve(Path::new(&typed))
                && !original.is_empty()
            {
                adopted = self.ids("documents", Some(&original))?;
                proposed = self.ids("changes", Some(&original))?;
                id = original;
            }
            if adopted.len() == 1 && adopted[0] == id {
                // An adopted document alone: its proposal is read with --proposal.
                dirs.push((id.clone(), self.document(&id)?));
            } else if adopted.is_empty() && proposed.is_empty() {
                // An original not imported yet is told as such, with the
                // path that imports it: agents asked status before import.
                if let Ok((path, original)) = self.resolve(Path::new(&typed))
                    && path.is_file()
                {
                    let shown = path
                        .strip_prefix(&self.root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let (reason, next) = self.import_step(&path, &original)?;
                    let mut row = json!({"document_id":original,"state":"not_imported","original":shown,"next":next});
                    if let Some(reason) = reason {
                        row["reason"] = json!(reason);
                    }
                    return Ok(json!([row]));
                }
                return Ok(json!([{"document_id":id,"state":"invalid",
                    "error":self.unknown_id(&id)?}]));
            } else {
                // A folder, or a document not adopted yet, shown by its proposal.
                for id in adopted {
                    dirs.push((id.clone(), self.document(&id)?));
                }
                for id in proposed {
                    dirs.push((id.clone(), self.proposal(&id)?));
                }
            }
        } else {
            for id in self.ids("documents", None)? {
                dirs.push((id.clone(), self.document(&id)?));
            }
            for id in self.ids("changes", None)? {
                dirs.push((id.clone(), self.proposal(&id)?));
            }
        }
        Ok(json!(self.states(&dirs, require_reviewed)?))
    }

    /// The document or folder ID that `given` names among the documents
    /// `known`: that ID, or the path of an original or of a folder of
    /// originals as import takes it, from the project root or absolute; empty
    /// for the sources folder itself, below which every document lies. None
    /// when no document of `known` is at or below it.
    pub(super) fn scope_among(&self, given: &str, known: &BTreeSet<String>) -> Option<String> {
        let holds = |scope: &str| {
            let below = format!("{scope}/");
            known.contains(scope)
                || known
                    .range(below.clone()..)
                    .next()
                    .is_some_and(|id| id.starts_with(&below))
        };
        let given = given.replace('\\', "/");
        let typed = given.trim_start_matches("./").trim_end_matches('/');
        if typed.is_empty() {
            return None;
        }
        if holds(typed) {
            return Some(typed.to_owned());
        }
        // The path from the project root, also of an original that is gone.
        if let Some(folder) = self.sources_folder()
            && let Some(rest) = typed.strip_prefix(&format!("{folder}/"))
            && holds(rest)
        {
            return Some(rest.to_owned());
        }
        // The path in other letters, or absolute.
        let (_, id) = self.resolve(Path::new(&given)).ok()?;
        (holds(&id) || (id.is_empty() && !known.is_empty())).then_some(id)
    }

    /// The scope `given` names among the adopted documents ([`within`]), as a
    /// search or a check of their links takes it: refused where it holds
    /// none, as finding nothing there would read as nothing being there.
    pub(super) fn adopted_scope(&self, given: Option<&str>) -> Result<Option<String>> {
        let Some(given) = given else {
            return Ok(None);
        };
        // One document is found without listing them all.
        if self.holds("documents", given) {
            return Ok(Some(given.to_owned()));
        }
        let adopted = self.ids("documents", None)?.into_iter().collect();
        if let Some(scope) = self.scope_among(given, &adopted) {
            return Ok((!scope.is_empty()).then_some(scope));
        }
        let proposed = self.ids("changes", None)?.into_iter().collect();
        let refusal = match self.scope_among(given, &proposed) {
            Some(scope) => {
                // A folder's proposals are adopted together.
                let adopt = match scope.as_str() {
                    "" => suggest("documents adopt", &[], "--all"),
                    scope => suggest("documents adopt", &[scope], ""),
                };
                json!({"code":"document_not_found",
                    "message":format!("{given} is imported but not adopted: what is not adopted is not searched or checked; adopt it with `{adopt}`"),
                    "next_actions":[adopt]})
            }
            None => {
                let (message, next) = self.no_scope(given)?;
                let mut refusal = json!({"code":"document_not_found","message":message});
                if !next.is_empty() {
                    refusal["next_actions"] = json!(next);
                }
                refusal
            }
        };
        Err(Rejection(refusal).into())
    }

    /// Why `given` names no document, proposal or folder of them, with what
    /// to do or to name instead; and the commands importing it, where it is an
    /// original or a folder of originals none of which is imported.
    pub(super) fn no_scope(&self, given: &str) -> Result<(String, Vec<String>)> {
        if let Ok((path, id)) = self.resolve(Path::new(given)) {
            if let Some(reason) = self.superseded_reason(&id) {
                return Ok((reason, vec![]));
            }
            if path.is_file()
                && let (Some(reason), next) = self.import_step(&path, &id)?
            {
                return Ok((
                    format!("the original is not imported: {reason}{}", commands(&next)),
                    next,
                ));
            }
            // The sources folder itself is told as any unknown name is.
            if path.is_file() || (path.is_dir() && !id.is_empty()) {
                let what = match path.is_file() {
                    true => "the original is not imported",
                    false => "no original in that folder is imported",
                };
                let path = path.strip_prefix(&self.root).unwrap_or(&path);
                let path = path.to_string_lossy().replace('\\', "/");
                let import = suggest("documents import", &[&path], "--adopt");
                return Ok((format!("{what}; run `{import}` first"), vec![import]));
            }
        }
        let typed = given.replace('\\', "/");
        let typed = typed.trim_start_matches("./").trim_end_matches('/');
        Ok((self.unknown_id(typed)?, vec![]))
    }

    /// Why `id` names no document, proposal or folder of them, with what to
    /// name instead.
    fn unknown_id(&self, id: &str) -> Result<String> {
        let known = self.known_ids()?;
        if known.is_empty() {
            return Ok(
                "no document is imported; run documents import <original or folder> --adopt"
                    .to_owned(),
            );
        }
        Ok(super::not_among(&known, id))
    }

    /// The status row of the document or proposal in `dir`: its state, and the
    /// blockers or error that keep it from the next step.
    pub(super) fn state(&self, id: &str, dir: &Path, require_reviewed: bool) -> Value {
        let inspected = self
            .inspect_records(dir, require_reviewed, false)
            .map(|(inspected, _)| inspected);
        self.state_of(id, dir, inspected)
    }

    /// [`Store::state`] from an inspection of the document or proposal in
    /// `dir` already made, as an edit makes of the content it writes.
    pub(super) fn state_of(&self, id: &str, dir: &Path, inspected: Result<Inspection>) -> Value {
        let is_proposal = dir.join("proposal.json").is_file();
        let inspected = (|| -> Result<Value> {
            let mut r = inspected?;
            let pending = r.pending;
            r.release_content();
            // A rule no formula is read from, which the writer refuses, is
            // told here and not first by the export. The document opens with
            // it, so that documents operations remove can take it back.
            if let Some(operations) = r.mappings["operations"].as_array() {
                excel::parse_cell_object_operations(operations, &r.extraction.sheets)?;
            }
            let summary = self.structure_summary(&r)?;
            // The tables of the element metadata are those of the
            // interpretation the layout was classified from; the replay infers
            // tables with this version of ARP.
            let structure_outdated = summary
                .as_ref()
                .map(|summary| r.structure_sha256.as_deref() != summary["digest"].as_str());
            let formation = self.management(dir)?.join("formation.json");
            let (recorded, extracted) = if formation.exists() {
                let (f, _) = self.formation(dir)?;
                (
                    self.names_content(dir, &f, "content", &r.fingerprint, &Planned::new())?,
                    adoption::formed_by_arp(&f),
                )
            } else {
                ensure!(is_proposal, "formation missing from adopted document");
                (false, false)
            };
            let mut blockers = vec![];
            if r.source_missing {
                blockers.push("source_missing");
            } else if !r.source_current {
                blockers.push("source_changed");
            }
            if pending > 0 {
                blockers.push("unresolved_mappings");
            }
            let mut no_changes = false;
            if is_proposal {
                let plan = read(&dir.join("proposal.json"), Some("proposal"))?;
                ensure!(
                    plan["document_id"] == r.meta["document_id"],
                    "proposal identity mismatch"
                );
                let current = self.document(string(&r.meta["document_id"])?)?;
                let held = self.fingerprint(&current)?;
                if !self.holds_base(&current, held.as_deref(), &plan)? {
                    blockers.push("authority_changed");
                }
                no_changes = held.as_ref() == Some(&r.fingerprint);
            }
            let state = if !blockers.is_empty() {
                "blocked"
            } else if is_proposal {
                if recorded {
                    "ready_to_adopt"
                } else {
                    "needs_record"
                }
            } else if r.reviewed {
                "reviewed"
            } else if extracted && recorded {
                // Adopted as import extracted it, or as apply extracted the
                // original it wrote, with no edits to review.
                "adopted_as_extracted"
            } else {
                "needs_review"
            };
            Ok(
                json!({"document_id":r.meta["document_id"],"directory":dir,"reviewed":r.reviewed,
                "source_current":r.source_current,"content":r.fingerprint,"source_sha256":r.meta["source"]["sha256"],"pending":pending,
                "structure_ready":summary.as_ref().is_some_and(|summary| summary["ready"] == true),
                "structure_conflicts":summary.as_ref().map(|summary| summary["conflicts"].clone()),
                "structure_outdated":structure_outdated,
                "state":state,"blockers":blockers,"no_changes":no_changes}),
            )
        })();
        let mut row = match inspected {
            Ok(row) => row,
            Err(e) => {
                json!({"document_id":id,"directory":dir,"state":"invalid","error":reason(&e)})
            }
        };
        if is_proposal {
            row["proposal"] = json!(true);
        }
        row
    }
}

/// What an inspection keeps of what it read besides its result.
#[derive(Default)]
pub(super) struct Keep<'a> {
    /// The layout, placed under the pending operations.
    pub(super) layout: bool,
    /// The content pages with these titles, the names of their sheets.
    pub(super) pages: &'a [&'a str],
    /// Read the document though the image of a recorded operation is missing
    /// or no image, for the command that takes such an operation back.
    pub(super) lost_images: bool,
}

/// What an inspection kept, as [`Keep`] asked.
#[derive(Default)]
pub(super) struct Kept {
    pub(super) layout: Option<Layout>,
    /// The content pages by page ID, as the writer reads them.
    pub(super) pages: BTreeMap<String, elements::GridPage>,
}

struct ValidatedContent {
    fields: ContentFields,
    /// The blocks of each page, by page ID, each the field of an entry
    /// without a field. Every value is expected too.
    expected: BTreeMap<String, BTreeSet<String>>,
    /// The pages kept, whole, by page ID.
    kept: BTreeMap<String, elements::GridPage>,
}

/// The drawings of the sheets by the name of their sheet and their ID, the
/// first of those that share both.
fn drawings_by_id(extraction: &Extraction) -> HashMap<(&str, &str), &Value> {
    let mut drawings = HashMap::default();
    for sheet in &extraction.sheets {
        let Some(name) = sheet["name"].as_str() else {
            continue;
        };
        for drawing in sheet["drawings"].as_array().into_iter().flatten() {
            if let Some(id) = drawing["id"].as_str() {
                drawings.entry((name, id)).or_insert(drawing);
            }
        }
    }
    drawings
}

#[allow(clippy::too_many_arguments)]
fn validate_coverage(
    extraction: &Extraction,
    mappings: &Value,
    entries: &Entries,
    content: &ValidatedContent,
    operations: &[excel::StructuralOperation],
    native_text: bool,
    text_format: bool,
    inside_only: Option<&identity::FormulaPlaces>,
) -> Result<()> {
    let fields = &content.fields;
    // The formulas reaching outside the workbook that moves of rows leave
    // elsewhere, found when an edit writes one.
    let moved = std::cell::OnceCell::new();
    // Whether the formula `text` an edit writes at the target of `entry` may
    // reach outside the workbook: any may where the project allows it, and
    // where `inside_only` gives the places of the formulas, one of the
    // original that went with its row. True of one reaching nothing there.
    let may_reach = |entry: EntryRef<'_>, text: &str| -> Result<bool> {
        let Some(places) = inside_only else {
            return Ok(true);
        };
        if excel::external_reference(text).is_none() {
            return Ok(true);
        }
        let (Some(target), Some(position)) = (entry.target()?, entry.position()?) else {
            return Ok(false);
        };
        let (MappingTarget::Cell { sheet, .. }
        | MappingTarget::InsertionRow { sheet, .. }
        | MappingTarget::InsertionColumn { sheet, .. }
        | MappingTarget::Shape { sheet, .. }) = target;
        let Some(address) = target.shown_at(operations)? else {
            return Ok(false);
        };
        // The operations after the one the text is written after move it.
        let from = places
            .get(entry.page()?)
            .and_then(|places| places.get(position.row))
            .and_then(|(_, _, written_after)| written_after.as_deref())
            .and_then(|id| operations.iter().position(|operation| operation.id == id))
            .map_or(0, |at| at + 1);
        let shown = (
            sheet.to_owned(),
            excel::coordinate(&address)?,
            excel::rewrite_formula(text, sheet, &operations[from..])?,
        );
        if moved.get().is_none() {
            let _ = moved.set(super::move_edit::external_formulas(extraction, operations)?);
        }
        Ok(moved.get().is_some_and(|moved| moved.contains(&shown)))
    };
    let expected = |page: &str, block: &str| {
        content
            .expected
            .get(page)
            .is_some_and(|blocks| blocks.contains(block))
    };
    // Every cell is placed through the pending operations; each row and
    // column is mapped once.
    let coordinates = excel::CoordinateMap::new(operations);
    // Every entry looks up its target, and a large workbook has an entry per cell.
    let cells = CellIndex::new(extraction)?;
    let sheet_names: HashSet<&str> = extraction
        .sheets
        .iter()
        .map(|sheet| string(&sheet["name"]))
        .collect::<Result<_>>()?;
    // The entries with a value, those of them whose field is no expected
    // block's, the expected blocks entries name, and the entries that name
    // neither, which fail below. Only the page, block and field of an entry
    // that may repeat another's are kept: a large workbook has an entry per
    // cell.
    let mut named = 0;
    let mut named_fields = 0;
    let mut actual = HashSet::default();
    let mut strays = HashSet::default();
    let mut keyed = HashSet::default();
    // New table column names by sheet and cell, checked for duplicates below.
    let mut header_edits = HashMap::default();
    // Whether each cell is covered, by its place in `cells`.
    let mut covered: HashMap<&str, Vec<bool>> = cells
        .names
        .iter()
        .map(|(name, list)| (*name, vec![false; list.len()]))
        .collect();
    let mut cover = |sheet: &str, place: usize| {
        let bit = &mut covered
            .get_mut(sheet)
            .expect("a covered cell's sheet is indexed")[place];
        !std::mem::replace(bit, true)
    };
    // The drawings by sheet name and ID, made for the first shape looked up:
    // a sheet may hold thousands, each with an entry.
    let drawings = std::cell::LazyCell::new(|| drawings_by_id(extraction));
    let mut destinations = HashSet::default();
    // Written positions are checked against the merges as they stand after
    // the operations: an insertion inside a merge grows it over the new
    // cells, and a merge taken apart hides none.
    let mut merges = BTreeMap::new();
    let mut computed = BTreeMap::new();
    let recorded = mappings["operations"].as_array();
    let merging =
        excel::parse_merge_operations(recorded.map_or(&[][..], Vec::as_slice), &extraction.sheets)?;
    for sheet in &extraction.sheets {
        merges.insert(
            string(&sheet["name"])?.to_owned(),
            excel::WrittenMerges::new(&sheet.fields, operations, &merging, false)?.into_value(),
        );
        computed.insert(
            string(&sheet["name"])?,
            excel::ComputedRanges::new(&sheet.fields)?,
        );
    }
    let merges = merges
        .iter()
        .map(|(name, merges)| Ok((name.as_str(), excel::Merges::new(merges)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    for (index, e) in entries.iter(extraction).enumerate() {
        let (page, block, field) = (e.page()?, e.block()?, e.field().unwrap_or(""));
        let value = fields.get(index).map(|field| &field.value);
        ensure!(!crate::data::blank(e.reason()?), "new text requires reason");
        let mapped_target = e.target()?;
        if let Some(MappingTarget::Cell { sheet, cell }) = mapped_target {
            if let Some(place) = cells.place(sheet, cell) {
                if native_text && let Some(value) = value {
                    ensure!(
                        *value == cells.get(sheet, cell).expect("a placed cell").value(),
                        "text content is a read-only derived view; edit the original and re-import with the same document ID"
                    );
                }
                cover(sheet, place);
            } else {
                // A workbook cell holding nothing in the original takes a value
                // or a formula.
                ensure!(
                    !text_format
                        && matches!(e.writeback()?, "cell" | "new_formula")
                        && sheet_names.contains(sheet)
                        && excel::coordinate(cell).is_ok(),
                    "missing Excel target"
                );
            }
        }
        match e.writeback()? {
            "excluded" => {
                let reason = e.reason()?;
                ensure!(!crate::data::blank(reason), "exclusion requires reason");
                // An excluded cell is never written, so an edit would be lost.
                if let (Some(MappingTarget::Cell { sheet, cell }), Some(value)) =
                    (&mapped_target, value)
                {
                    let source = cells.get(sheet, cell).context("missing Excel target")?;
                    let original = match source.formula() {
                        Some(formula) if e.position()?.is_some_and(|p| p.column == "formula") => {
                            json!(format!("={formula}"))
                        }
                        _ => source.value().to_json(),
                    };
                    ensure!(
                        *value == original
                            || (value.is_number() && value.as_f64() == original.as_f64()),
                        "{sheet}!{cell} is not written back ({reason}), so its value must stay {original}"
                    );
                }
            }
            "pending" => {}
            writeback @ ("cell" | "new_formula") => {
                let value = value.context("writeback requires field")?;
                ensure!(
                    !text_format || value.is_string(),
                    "text replacement must be a string; use an empty string to clear text"
                );
                // A formula given to a cell holding none, as Excel writes it.
                let new_formula = writeback == "new_formula";
                if new_formula {
                    let formula = value
                        .as_str()
                        .and_then(|v| v.strip_prefix('='))
                        .context("a new formula must be text starting with =")?;
                    check_formula(formula, may_reach(e, formula)?).context("new formula")?;
                    if let Some(MappingTarget::Cell { sheet, cell }) = &mapped_target {
                        ensure!(
                            cells
                                .get(sheet, cell)
                                .is_none_or(|source| source.kind() == CellKind::Null),
                            "{sheet}!{cell} holds a value; a new formula goes into a cell holding none"
                        );
                    }
                }
                let destination = match mapped_target.context("cell writeback requires target")? {
                    MappingTarget::Cell { sheet, cell } => {
                        // A cell the original leaves empty holds no value or type.
                        let source = cells.get(sheet, cell);
                        if let Some(source) = source {
                            ensure!(
                                !matches!(source.kind(), CellKind::Formula | CellKind::Error),
                                "formula/error cell cannot be overwritten"
                            );
                            ensure!(
                                value.is_null()
                                    || source.kind().as_str() == kind(value)
                                    || source.kind() == CellKind::Null,
                                "Excel target type mismatch"
                            );
                        }
                        let original = source.map_or(CellValue::Null, |source| source.value());
                        if new_formula {
                            computed
                                .get(sheet)
                                .context("missing Excel target sheet")?
                                .ensure_not_computed(cell)?;
                        } else if !text_format && *value != original {
                            let (column, row) = excel::coordinate(cell)?;
                            let book_sheet = extraction
                                .sheets
                                .iter()
                                .find(|s| s["name"] == sheet)
                                .context("missing Excel target sheet")?;
                            excel::ensure_table_label_edit(book_sheet, column, row, value)?;
                            if excel::table_label(book_sheet, column, row)?
                                .is_some_and(|(_, header)| header)
                            {
                                header_edits.insert((sheet, cell), value);
                            }
                            computed
                                .get(sheet)
                                .context("missing Excel target sheet")?
                                .ensure_not_computed(cell)?;
                        }
                        // A cell an operation deletes is removed from the content with
                        // it; one left behind would be an edit silently dropped.
                        let mapped = coordinates.map_point(sheet, cell)?
                            .with_context(|| {
                                format!(
                                    "{sheet}!{cell} is deleted by a delete_rows/delete_columns operation; remove it from the content too"
                                )
                            })?;
                        Some((sheet, mapped))
                    }
                    target @ (MappingTarget::InsertionRow { sheet, .. }
                    | MappingTarget::InsertionColumn { sheet, .. }) => {
                        let mapped = target
                            .shown_at(operations)?
                            .context("inserted cell without a place")?;
                        Some((sheet, excel::coordinate(&mapped)?))
                    }
                    MappingTarget::Shape { .. } => {
                        bail!("the text of a shape is written back with shape writeback")
                    }
                };
                if let Some((sheet, cell)) = destination {
                    merges
                        .get(sheet)
                        .context("missing Excel target sheet")?
                        .ensure_not_hidden_at(sheet, cell)?;
                    ensure!(
                        destinations.insert((sheet, cell)),
                        "duplicate writeback target"
                    );
                }
            }
            "operation" => {
                bail!("operation writeback entries are not supported; use operations")
            }
            "shape" => {
                let value = value.context("writeback requires field")?;
                let Some(MappingTarget::Shape { sheet, shape }) = mapped_target else {
                    bail!("shape writeback requires a shape target");
                };
                let old = drawings
                    .get(&(sheet, shape))
                    .with_context(|| format!("shape {shape} on {sheet} is missing"))?["text"]
                    .as_str()
                    .unwrap_or("");
                let new = value.as_str().with_context(|| {
                    format!("the text of shape {shape} on {sheet} must be text")
                })?;
                if new != old {
                    let lines = old.matches('\n').count();
                    ensure!(
                        !new.contains('\r') && new.matches('\n').count() == lines,
                        "the text of shape {shape} on {sheet} must keep its {lines} line break(s); lines and paragraphs of a shape cannot be added or removed, so edit them in Excel"
                    );
                }
            }
            "formula" => {
                let value = value.context("writeback requires field")?;
                let Some(MappingTarget::Cell { sheet, cell }) = mapped_target else {
                    bail!("formula writeback requires a cell target");
                };
                let source = cells.get(sheet, cell).context("missing Excel target")?;
                let formula = source
                    .formula()
                    .filter(|_| source.kind() == CellKind::Formula);
                let Some(formula) = formula else {
                    bail!(
                        "{sheet}!{cell} holds no formula; formula writeback replaces an existing formula"
                    );
                };
                if value.as_str() != Some(&format!("={formula}")) {
                    let formula = value
                        .as_str()
                        .and_then(|v| v.strip_prefix('='))
                        .with_context(|| {
                            format!("the formula of {sheet}!{cell} must be text starting with =")
                        })?;
                    check_formula(formula, may_reach(e, formula)?)
                        .with_context(|| format!("formula of {sheet}!{cell}"))?;
                    computed
                        .get(sheet)
                        .context("missing Excel target sheet")?
                        .ensure_not_computed(cell)?;
                    ensure!(
                        coordinates.map(sheet, cell)?.is_some(),
                        "{sheet}!{cell} is deleted by a delete_rows/delete_columns operation; restore its formula"
                    );
                }
            }
            other => bail!("unsupported writeback: {other}"),
        }
        let block_field = field.is_empty() && expected(page, block);
        let unique = (e.unique() || keyed.insert((page, block, field)))
            && if value.is_some() {
                named += 1;
                named_fields += usize::from(!block_field);
                true
            } else if block_field {
                actual.insert((page, block))
            } else {
                strays.insert((page, block, field))
            };
        ensure!(unique, "duplicate mapping");
    }
    if !header_edits.is_empty() {
        for sheet in &extraction.sheets {
            let name = string(&sheet["name"])?;
            excel::ensure_unique_table_headers(sheet, |cell| {
                header_edits
                    .get(&(name, cell))
                    .map(|value| (*value).clone())
                    .or_else(|| cells.get(name, cell).map(|c| c.value().to_json()))
            })?;
        }
    }
    // A field that is expected too is named as a field.
    let expected_count = content.expected.values().map(BTreeSet::len).sum::<usize>() + named_fields;
    ensure!(
        strays.is_empty() && named + actual.len() == expected_count,
        "mapping coverage mismatch"
    );
    for o in array(&mappings["omissions"])? {
        ensure!(
            !crate::data::blank(string(&o["reason"])?),
            "invalid omission"
        );
        let (sheet, cell) = target(&o["target"])?;
        ensure!(
            cells
                .place(sheet, cell)
                .is_some_and(|place| cover(sheet, place)),
            "invalid/duplicate omission target"
        );
    }
    for (sheet, list) in &cells.names {
        for (place, &at) in list.iter().enumerate() {
            if coordinates.map(sheet, cells.address(at))?.is_none() {
                cover(sheet, place);
            }
        }
    }
    ensure!(
        covered.values().flatten().all(|&covered| covered),
        "source coverage incomplete"
    );
    debug_assert_eq!(covered.values().map(Vec::len).sum::<usize>(), cells.len());
    Ok(())
}

/// Requires a content page for each page the slide operations leave (the
/// `operated` extraction) and none for a page they delete.
fn ensure_slide_pages(
    extraction: &Extraction,
    operated: &Extraction,
    pages: &[elements::GridPage],
) -> Result<()> {
    let kept: BTreeMap<&str, &str> = operated
        .sheets
        .iter()
        .map(|sheet| Ok((string(&sheet["page"])?, string(&sheet["name"])?)))
        .collect::<Result<_>>()?;
    let present: BTreeSet<&str> = pages
        .iter()
        .map(|page| string(&page.fields["page_id"]))
        .collect::<Result<_>>()?;
    for (index, sheet) in extraction.sheets.iter().enumerate() {
        let page = format!("sheet-{}", index + 1);
        ensure!(
            kept.contains_key(page.as_str()) || !present.contains(page.as_str()),
            "{} is deleted by a delete_slide operation; remove its content page {page} too",
            string(&sheet["name"])?
        );
    }
    for (page, name) in kept {
        ensure!(
            present.contains(page),
            "{name} has no content page {page}; add it, as documents slides insert does, or remove the operation that inserts {name}"
        );
    }
    Ok(())
}

pub(super) fn structure_format(meta: &Value) -> Result<bool> {
    let extension = Path::new(string(&meta["source"]["path"])?)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    Ok(crate::document_source::structure_formats().contains(&extension.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cell is found by its sheet's name and its address, the cells of
    /// sheets of one name together, and a cell twice under one name fails.
    #[test]
    fn the_cell_index_finds_cells_by_sheet_and_address() {
        let extraction = crate::extraction::sample(json!({"sheets":[
            {"name":"A","cells":[{"address":"B2","value":1},{"address":"A10","value":2}]},
            {"name":"B","cells":[{"address":"A1","value":3}]},
            {"name":"A","cells":[{"address":"C1","value":4}]}]}));
        let index = CellIndex::new(&extraction).unwrap();
        assert_eq!(index.len(), 4);
        let value = |sheet, address| index.get(sheet, address).map(|c| c.value().to_json());
        assert_eq!(value("A", "B2"), Some(json!(1)));
        assert_eq!(value("A", "A10"), Some(json!(2)));
        assert_eq!(value("A", "C1"), Some(json!(4)));
        assert_eq!(value("B", "A1"), Some(json!(3)));
        assert_eq!((value("B", "B2"), value("C", "A1")), (None, None));
        let twice = crate::extraction::sample(json!({"sheets":[
            {"name":"A","cells":[{"address":"A1"}]},{"name":"A","cells":[{"address":"A1"}]}]}));
        assert!(
            CellIndex::new(&twice)
                .err()
                .is_some_and(|e| e.to_string() == "duplicate extraction cell")
        );
    }

    /// A drawing is found by its sheet's name and its ID, the first of those
    /// that share both, over all sheets of one name.
    #[test]
    fn the_drawings_are_found_by_sheet_and_id() {
        let extraction = crate::extraction::sample(json!({"sheets":[
            {"name":"A","cells":[],"drawings":[{"id":"d#1","text":"a"},{"id":"d#1","text":"b"},{"text":"c"}]},
            {"name":"B","cells":[]},
            {"name":"A","cells":[],"drawings":[{"id":"d#1","text":"d"},{"id":"d#2","text":"e"}]}]}));
        let drawings = drawings_by_id(&extraction);
        let text = |sheet, id| drawings.get(&(sheet, id)).map(|d| d["text"].clone());
        assert_eq!(text("A", "d#1"), Some(json!("a")));
        assert_eq!(text("A", "d#2"), Some(json!("e")));
        assert_eq!((text("B", "d#1"), text("A", "d#3")), (None, None));
    }
}
