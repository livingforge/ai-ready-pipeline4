use super::*;

/// A compared file: YAML/JSON text, parsed only when the other side differs, or an
/// asset's hash. A large workbook's mappings.yml is mostly unchanged between versions.
enum DiffFile {
    Text(String),
    Hash(String),
}

impl DiffFile {
    fn value(&self, name: &str) -> Result<Value> {
        match self {
            Self::Text(text) => parse(text, name.ends_with(".json")),
            Self::Hash(hash) => Ok(json!(hash)),
        }
    }
}

fn compare(before: &Value, after: &Value, path: &str, out: &mut Vec<Value>) {
    if before == after {
        return;
    }
    if let (Some(a), Some(b)) = (before.as_object(), after.as_object()) {
        let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
        for k in keys {
            let p = format!("{path}/{k}");
            match (a.get(k), b.get(k)) {
                (Some(x), Some(y)) => compare(x, y, &p, out),
                (x, y) => out.push(json!({"path":p,"before":x,"after":y,"kind":if x.is_none(){"added"}else{"removed"}})),
            }
        }
    } else if let (Some(a), Some(b)) = (before.as_array(), after.as_array()) {
        if a.iter().chain(b).all(|v| v["id"].is_string()) {
            let index = |rows: &[Value]| -> Value {
                Value::Object(
                    rows.iter()
                        .map(|v| (v["id"].as_str().unwrap().to_owned(), v.clone()))
                        .collect(),
                )
            };
            compare(&index(a), &index(b), path, out);
            let ids = |rows: &[Value]| -> Value {
                json!(rows.iter().map(|v| &v["id"]).collect::<Vec<_>>())
            };
            if ids(a) != ids(b) {
                out.push(json!({"path":format!("{path}/order"),"before":ids(a),"after":ids(b),"kind":"changed"}));
            }
        } else if path.starts_with("/content/") {
            compare_items(a, b, path, out);
        } else {
            out.push(json!({"path":path,"before":before,"after":after,"kind":"changed"}));
        }
    } else {
        out.push(json!({"path":path,"before":before,"after":after,"kind":"changed"}));
    }
}

impl Store {
    /// Refuses the comparison of the proposal of `id` with an adopted document
    /// that can no longer be read, with the commands that go on without it.
    pub(super) fn ensure_proposal_comparable(&self, id: &str) -> Result<()> {
        match self.lost_comparison(id)? {
            None => Ok(()),
            Some((message, next)) => Err(Rejection(
                json!({"code":"extraction_missing","message":message,"next_actions":next}),
            )
            .into()),
        }
    }
    /// How the text extraction `after` changes the passages of the adopted
    /// document at `current`, with the registry records citing them: the
    /// source_impact of a proposal. None unless both are text extractions.
    pub(super) fn source_impact(
        &self,
        current: &Path,
        after: &Extraction,
    ) -> Result<Option<Value>> {
        let native_text = |e: &Extraction| {
            e["parser"]
                .as_str()
                .is_some_and(|p| p.contains(";native-text/"))
        };
        // Only then is the current one read.
        if !current.exists() || !native_text(after) {
            return Ok(None);
        }
        let before = self.inspect_records(current, false, false)?.0.extraction;
        if !native_text(&before) {
            return Ok(None);
        }
        let registry_path = under(&self.arp, "registry")?;
        let registry = if registry_path.join("registry.json").exists() {
            Some(crate::registry::load(&registry_path)?)
        } else {
            None
        };
        Ok(Some(crate::source_impact::compare(
            &before,
            after,
            registry.as_ref(),
        )?))
    }
}

/// The changes between the items `a` and `b` of a content array, a table's
/// rows above all: equal items pair, those between pair by the values they
/// share, and the rest are added or removed. A paired item's changes are
/// told under its index in `b`, with the record it changes in `row`, a
/// removed one's under its index in `a`. A row added to a version is so one
/// item, not the table before and after.
fn compare_items(a: &[Value], b: &[Value], path: &str, out: &mut Vec<Value>) {
    use crate::document_structure::align::{Step, align};
    let values = |items: &[Value]| -> Vec<Vec<String>> {
        items
            .iter()
            .map(|item| match item {
                Value::Object(fields) => fields
                    .iter()
                    .map(|(k, v)| format!("{k}\u{1f}{v}"))
                    .collect(),
                Value::Array(cells) => cells.iter().map(Value::to_string).collect(),
                other => vec![other.to_string()],
            })
            .collect()
    };
    for step in align(&values(a), &values(b)) {
        match step {
            Step::Pair(i, j) => {
                let at = out.len();
                compare(&a[i], &b[j], &format!("{path}/{j}"), out);
                // A record's change names its row, which a position alone
                // does not: agents read the table again to say whose it was.
                // A record is a table row, its values all plain; the element
                // holding the table is none. One of a single value, such as
                // a paragraph's text, is the change itself.
                let record = b[j].as_object().is_some_and(|fields| {
                    fields.len() > 1 && fields.values().all(|v| !v.is_object() && !v.is_array())
                });
                if record {
                    for change in &mut out[at..] {
                        change["row"] = b[j].clone();
                    }
                }
            }
            Step::Delete(i) => out.push(
                json!({"path":format!("{path}/{i}"),"before":a[i],"after":null,"kind":"removed"}),
            ),
            Step::Insert(j) => out.push(
                json!({"path":format!("{path}/{j}"),"before":null,"after":b[j],"kind":"added"}),
            ),
        }
    }
}

/// The content files of `files` that `others` holds none of the same name,
/// with the page each is of.
fn pages_alone<'a>(
    files: &'a BTreeMap<String, DiffFile>,
    others: &BTreeMap<String, DiffFile>,
) -> Result<Vec<(Option<String>, &'a String)>> {
    files
        .iter()
        .filter(|(name, _)| name.starts_with("content/") && !others.contains_key(*name))
        .map(|(name, file)| {
            Ok((
                file.value(name)?["page_id"].as_str().map(str::to_owned),
                name,
            ))
        })
        .collect()
}

/// The changes between two sets of files, in file name order.
fn compare_files(
    before: &BTreeMap<String, DiffFile>,
    after: &BTreeMap<String, DiffFile>,
) -> Result<Vec<Value>> {
    let mut out = vec![];
    // The extraction is read only to place the layouts; its changes are the
    // original's, which re-importing reports.
    let names: BTreeSet<_> = before
        .keys()
        .chain(after.keys())
        .filter(|name| *name != "extraction.json")
        .collect();
    // A page renamed, as a sheet a later version names otherwise, is the
    // content file of one name before and of another after: the two of one
    // page are compared under the later name, and its title tells the
    // rename, rather than the page removed and added whole.
    let removed: HashMap<String, &String> = pages_alone(before, after)?
        .into_iter()
        .filter_map(|(page, name)| Some((page?, name)))
        .collect();
    let renamed: HashMap<&String, &String> = pages_alone(after, before)?
        .into_iter()
        .filter_map(|(page, name)| Some((name, *removed.get(&page?)?)))
        .collect();
    for name in names {
        let path = format!("/{name}");
        if renamed.values().any(|earlier| *earlier == name) {
            continue;
        }
        let earlier = renamed.get(name).map_or(name, |earlier| *earlier);
        match (before.get(earlier), after.get(name)) {
            (Some(DiffFile::Text(a)), Some(DiffFile::Text(b))) if a == b => {}
            (Some(a), Some(b)) => compare(&a.value(earlier)?, &b.value(name)?, &path, &mut out),
            (a, b) => {
                let (x, y) = (
                    a.map(|a| a.value(name)).transpose()?,
                    b.map(|b| b.value(name)).transpose()?,
                );
                out.push(json!({"path":path,"before":x,"after":y,"kind":if x.is_none(){"added"}else{"removed"}}));
            }
        }
    }
    Ok(out)
}

fn semantic_changes(
    before: &BTreeMap<String, DiffFile>,
    after: &BTreeMap<String, DiffFile>,
) -> Result<Vec<Value>> {
    let value = |files: &BTreeMap<String, DiffFile>, name: &str| -> Result<Value> {
        files
            .get(name)
            .map(|file| file.value(name))
            .transpose()
            .map(|v| v.unwrap_or(Value::Null))
    };
    let (a, b) = (value(before, "layout.yml")?, value(after, "layout.yml")?);
    if a.is_null() || b.is_null() {
        return Ok(vec![]);
    }
    ensure!(
        a["schema_version"] == identity::LAYOUT_VERSION
            && b["schema_version"] == identity::LAYOUT_VERSION,
        "semantic diff requires layout.yml version {} on both sides; commit the re-imported documents first",
        identity::LAYOUT_VERSION
    );
    let mut out = vec![];
    let bm = complete_mappings(value(before, "mappings.yml")?);
    let am = complete_mappings(value(after, "mappings.yml")?);
    let source_changed = value(before, "document.yml")?["source"]["sha256"]
        != value(after, "document.yml")?["source"]["sha256"];
    // An empty history is not stored. The IDs of the earlier one are looked
    // up, not scanned for each operation of the later one.
    let earlier: BTreeSet<&str> = a["history"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|old| old["id"].as_str())
        .collect();
    // The pending operations of the earlier version the later one no longer
    // holds, found once rather than for each operation of the history.
    let taken: Vec<&Value> = bm["operations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|old| {
            source_changed
                && !am["operations"]
                    .as_array()
                    .is_some_and(|remaining| remaining.iter().any(|entry| entry["id"] == old["id"]))
        })
        .collect();
    let history: Vec<_> = b["history"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| {
            !o["id"].as_str().is_some_and(|id| earlier.contains(id))
                || taken.iter().any(|old| {
                    [
                        "id",
                        "kind",
                        "sheet",
                        "at",
                        "count",
                        "to",
                        "style_from",
                        "style_rows",
                        "style_above",
                        "merges",
                        "range",
                        "shift",
                    ]
                    .iter()
                    .all(|key| old[*key] == o[*key])
                })
        })
        .cloned()
        .collect();
    let history = json!(history);
    let op_values = if history.as_array().is_some_and(|o| !o.is_empty()) {
        &history
    } else {
        // Newly recorded operations prove a transition. Applied pending operations
        // are selected from history above; unchanged pending work proves no move.
        &Value::Array(
            am["operations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|operation| {
                    !bm["operations"]
                        .as_array()
                        .is_some_and(|old| old.contains(operation))
                })
                .cloned()
                .collect(),
        )
    };
    let sheets = b["sheets"]
        .as_object()
        .context("layout sheets missing")?
        .values()
        .map(|s| json!({"name":s["name"]}))
        .collect::<Vec<_>>();
    let operations = excel::parse_operations(
        op_values.as_array().map(Vec::as_slice).unwrap_or(&[]),
        &sheets,
    )?;
    for operation in &operations {
        if matches!(operation.kind, excel::OperationKind::MoveColumns { .. }) {
            out.push(json!({"kind":"column_moved","sheet":operation.sheet,"operation_id":operation.id,"from":operation.at,"count":operation.count,"to":match operation.kind{excel::OperationKind::MoveColumns{to}=>to,_=>unreachable!()}}));
        }
    }
    // Rows and columns are stored as their keys; place them as each version's
    // pending operations do.
    let extraction = |files: &BTreeMap<String, DiffFile>| -> Result<Extraction> {
        let Some(DiffFile::Text(text)) = files.get("extraction.json") else {
            bail!("extraction.json missing");
        };
        crate::extraction::parse(text, &value(files, "document.yml")?)
    };
    fn text(files: &BTreeMap<String, DiffFile>) -> Result<&str> {
        match files.get("layout.yml") {
            Some(DiffFile::Text(text)) => Ok(text),
            _ => bail!("layout.yml missing"),
        }
    }
    drop((a, b));
    let a = identity::placed(text(before)?, &extraction(before)?, &bm)?;
    let b = identity::placed(text(after)?, &extraction(after)?, &am)?;
    let names: BTreeSet<&String> = before
        .keys()
        .chain(after.keys())
        .filter(|n| n.starts_with("content/"))
        .collect();
    // The content files of each page on both sides, by page: the first page
    // compared reads every file, the others only theirs.
    let mut contents: Option<HashMap<String, Vec<&String>>> = None;
    for (page, sheet) in &b.sheets {
        let Some(previous) = a.sheets.get(page) else {
            out.push(json!({"kind":"ambiguous_correspondence","page":page,"reason":"sheet identities differ"}));
            continue;
        };
        for (axis, added, removed) in [
            ("columns", "column_added", "column_removed"),
            ("rows", "row_added", "row_removed"),
        ] {
            let (ac, bc) = (previous.axis(axis), sheet.axis(axis));
            for id in ac.keys().chain(bc.keys()).collect::<BTreeSet<_>>() {
                match (ac.get(id),bc.get(id)) {
                    (None,Some(target)) => out.push(json!({"kind":added,"page":page,"identity":id,"position":target.position})),
                    (Some(target),None) => out.push(json!({"kind":removed,"page":page,"identity":id,"position":target.position})),
                    (Some(x),Some(y)) if x.position != y.position => out.push(json!({"kind":"reference_position_changed","page":page,"axis":axis,"identity":id,"before":x.position,"after":y.position})),
                    _=>{}
                }
            }
        }
        let on_page: Vec<&String> = match &contents {
            Some(contents) => contents.get(page.as_str()).cloned().unwrap_or_default(),
            None => names.iter().copied().collect(),
        };
        let mut by_page: HashMap<String, Vec<&String>> = HashMap::default();
        for name in on_page {
            let (x, y) = (value(before, name)?, value(after, name)?);
            if contents.is_none()
                && let Some(id) = x["page_id"].as_str()
                && x["page_id"] == y["page_id"]
            {
                by_page.entry(id.to_owned()).or_default().push(name);
            }
            if x["page_id"] != *page || y["page_id"] != *page {
                continue;
            }
            let x = elements::decode(&x, &a)?;
            let y = elements::decode(&y, &b)?;
            let (ar, br) = (
                &x["blocks"]["table-1"]["rows"],
                &y["blocks"]["table-1"]["rows"],
            );
            let mut changes = vec![];
            compare(ar, br, "", &mut changes);
            for mut change in changes {
                change["kind"] = json!("value_changed");
                change["page"] = json!(page);
                out.push(change);
            }
            let (af, bf) = (
                &x["blocks"]["formulas"]["rows"],
                &y["blocks"]["formulas"]["rows"],
            );
            let mut changes = vec![];
            compare(af, bf, "", &mut changes);
            for mut change in changes {
                let equivalent = change["before"]
                    .as_str()
                    .zip(change["after"].as_str())
                    .is_some_and(|(before, after)| {
                        excel::formula_reference_equivalent(
                            before.trim_start_matches('='),
                            after.trim_start_matches('='),
                            sheet["name"].as_str().unwrap_or(""),
                            &operations,
                        )
                    });
                change["kind"] = json!(if equivalent {
                    "formula_reference_changed"
                } else {
                    "formula_changed"
                });
                change["equivalence_proven"] = json!(equivalent);
                change["page"] = json!(page);
                out.push(change);
            }
        }
        if contents.is_none() {
            contents = Some(by_page);
        }
    }
    Ok(out)
}

/// The pictures the stored `extraction` names that no folder keeps, named
/// and hashed as those of the `assets/` folder.
fn unkept_pictures(extraction: &str) -> Result<Vec<(String, DiffFile)>> {
    Ok(crate::extraction::pictures(extraction.as_bytes())?
        .into_iter()
        .filter(|picture| !crate::asset_files::kept(&picture.path))
        .map(|picture| {
            (
                format!("assets/{}", picture.path),
                DiffFile::Hash(picture.sha256),
            )
        })
        .collect())
}

impl Store {
    fn diff_files(&self, dir: Option<&Path>) -> Result<BTreeMap<String, DiffFile>> {
        let mut out = BTreeMap::new();
        let Some(dir) = dir else { return Ok(out) };
        if !self.management(dir)?.join("document.yml").exists() {
            return Ok(out);
        }
        for (name, path) in self.logical(dir)? {
            if name.starts_with("content/")
                || name == "mappings.yml"
                || name == "document.yml"
                || name == "layout.yml"
            {
                out.insert(name, DiffFile::Text(fs::read_to_string(&path)?));
            } else if name.starts_with("assets/") {
                out.insert(name, DiffFile::Hash(hash(&fs::read(&path)?)));
            }
        }
        // The extraction the document names, among those of the project.
        let extraction = fs::read_to_string(crate::extraction::file_of(dir)?)?;
        out.extend(unkept_pictures(&extraction)?);
        out.insert("extraction.json".into(), DiffFile::Text(extraction));
        Ok(out)
    }
    pub fn diff(&self, proposal: Option<&str>, document: Option<&str>) -> Result<Value> {
        self.compare(proposal, document, true)
    }

    /// The differences [`Store::diff`] gives, with the semantic changes only
    /// when `semantic`: a page of changes shows none of them.
    pub(super) fn compare(
        &self,
        proposal: Option<&str>,
        document: Option<&str>,
        semantic: bool,
    ) -> Result<Value> {
        let mut comparisons = vec![];
        let source_impact;
        let changed;
        let pairs = if let Some(id) = proposal {
            let p = self.proposal(id)?;
            self.ensure_proposal_comparable(id)?;
            let after = self.inspect_records(&p, false, false)?.0.extraction;
            let plan = read(&p.join("proposal.json"), Some("proposal"))?;
            let current = self.document(string(&plan["document_id"])?)?;
            let held = self.fingerprint(&current)?;
            changed = !self.holds_base(&current, held.as_deref(), &plan)?;
            source_impact = self.source_impact(&current, &after)?;
            vec![("current_to_proposal", Some(current), Some(p))]
        } else {
            let id = document.context("document or proposal required")?;
            let current = self.structure_dir(id, false)?;
            self.inspect_records(&current, false, false)?;
            let relative = current
                .strip_prefix(&self.root)?
                .to_string_lossy()
                .replace('\\', "/");
            let no_baseline = |why: &str| -> anyhow::Error {
                Rejection(json!({"code":"no_git_baseline","message":format!("documents diff <document> compares the document with the last Git commit, and {why}. To see what is pending without it, use documents operations list <document> and documents export <document> (the plan, without --out); then go on to documents review; to compare later, commit the .arp folder to Git before editing")})).into()
            };
            let git = |args: &[&str]| -> Result<Vec<u8>> {
                let output = std::process::Command::new("git")
                    .arg("-C")
                    .arg(&self.root)
                    .args(args)
                    .output()
                    .context("Git is required for document history")?;
                if !output.status.success() {
                    let told = String::from_utf8_lossy(&output.stderr);
                    return Err(no_baseline(&format!(
                        "the project folder is no Git repository or has no commit ({})",
                        told.lines().next().unwrap_or("git failed")
                    )));
                }
                Ok(output.stdout)
            };
            let mut before = BTreeMap::new();
            let tree = git(&[
                "ls-tree",
                "-r",
                "--name-only",
                "-z",
                "HEAD",
                "--",
                &relative,
            ])?;
            // Compared with nothing, the whole document would read as added.
            if tree.is_empty() {
                return Err(no_baseline(&format!(
                    "that commit holds no document {id}: it was imported since, or moved since from another ID"
                )));
            }
            for path in tree
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
            {
                let path = std::str::from_utf8(path)?;
                let name = path
                    .strip_prefix(&format!("{relative}/"))
                    .context("unexpected Git path")?;
                if name.starts_with("content/")
                    || name == "mappings.yml"
                    || name == "document.yml"
                    || name == "layout.yml"
                {
                    let raw = git(&["show", &format!("HEAD:./{path}")])?;
                    before.insert(name.to_owned(), DiffFile::Text(String::from_utf8(raw)?));
                } else if name.starts_with("assets/") {
                    let raw = git(&["show", &format!("HEAD:./{path}")])?;
                    before.insert(name.to_owned(), DiffFile::Hash(hash(&raw)));
                }
            }
            // The extraction the committed document named, among those
            // committed with it.
            if let Some(DiffFile::Text(meta)) = before.get("document.yml") {
                let meta = parse(meta, false).context("document.yml at HEAD")?;
                let store = under(&self.arp, crate::extraction::STORE)?;
                let file = crate::extraction::file_in(&store, string(&meta["extraction"])?)?;
                let file = file
                    .strip_prefix(&self.root)?
                    .to_string_lossy()
                    .replace('\\', "/");
                let raw = git(&["show", &format!("HEAD:./{file}")]).map_err(|_| {
                    no_baseline(&format!(
                        "that commit holds the document {id} without its extraction {file}"
                    ))
                })?;
                let raw = String::from_utf8(raw)?;
                before.extend(unkept_pictures(&raw)?);
                before.insert("extraction.json".to_owned(), DiffFile::Text(raw));
            }
            let after = self.diff_files(Some(&current))?;
            let changes = compare_files(&before, &after)?;
            let mut comparison = json!({"kind":"git_to_current", "changes":changes});
            if semantic {
                comparison["semantic_changes"] = json!(semantic_changes(&before, &after)?);
            }
            return Ok(
                json!({"schema_version":"1", "implementation":"rust", "comparisons":[comparison], "authority_changed":false}),
            );
        };
        for (label, left, right) in pairs {
            let before = self.diff_files(left.as_deref())?;
            let after = self.diff_files(right.as_deref())?;
            let changes = compare_files(&before, &after)?;
            let mut comparison = json!({"kind":label,"changes":changes});
            if semantic {
                comparison["semantic_changes"] = json!(semantic_changes(&before, &after)?);
            }
            comparisons.push(comparison);
        }
        if let Some(impact) = source_impact {
            comparisons.push(impact);
        }
        Ok(
            json!({"schema_version":"1","implementation":"rust","comparisons":comparisons,"authority_changed":changed}),
        )
    }
}

#[cfg(test)]
mod performance_tests {
    use super::*;

    #[test]
    fn identical_pending_moves_are_not_semantic_changes() {
        let files = BTreeMap::from([
            (
                "layout.yml".into(),
                DiffFile::Text(
                    json!({
                        "schema_version":identity::LAYOUT_VERSION,
                        "structure_sha256":"0".repeat(64),
                        "sheets":{"sheet-1":{"name":"Sheet", "rows":[], "columns":[], "element_metadata":[],
                            "metadata_sha256":hash_encoded(&json!([]))}}
                    })
                    .to_string(),
                ),
            ),
            (
                "mappings.yml".into(),
                DiffFile::Text(
                    json!({"operations":[{
                        "id":"move", "kind":"move_columns", "sheet":"Sheet",
                        "at":3, "count":1, "to":1, "reason":"fixture"
                    }]})
                    .to_string(),
                ),
            ),
            (
                "document.yml".into(),
                DiffFile::Text(
                    json!({"document_id":"book.xlsx","source":{"path":"docs/book.xlsx","sha256":"a".repeat(64)}})
                        .to_string(),
                ),
            ),
            (
                "extraction.json".into(),
                DiffFile::Text(
                    json!({"parser":"arp4-rust/1.0.0-alpha.1;cells/1","schema_version":"8",
                        "sheets":[{"name":"Sheet","part":"xl/worksheets/sheet1.xml","state":"visible","merges":[],"cells":[],"fonts":[],"styles":[]}]})
                    .to_string(),
                ),
            ),
        ]);
        assert!(semantic_changes(&files, &files).unwrap().is_empty());
        let equivalent = files
            .iter()
            .map(|(name, file)| {
                let value = file.value(name).unwrap();
                (
                    name.clone(),
                    DiffFile::Text(serde_json::to_string_pretty(&value).unwrap()),
                )
            })
            .collect();
        assert!(semantic_changes(&files, &equivalent).unwrap().is_empty());
    }

    #[test]
    #[ignore]
    fn measure_diff_files() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::init(temp.path(), "sources").unwrap();
        let dir = store.arp.join("documents/bench");
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(dir.join("document.yml"), "benchmark").unwrap();
        let bytes = vec![42u8; 256 * 1024];
        for i in 0..48 {
            fs::write(dir.join(format!("assets/{i:03}.bin")), &bytes).unwrap();
        }
        let start = std::time::Instant::now();
        let files = store.diff_files(Some(&dir)).unwrap();
        assert_eq!(files.len(), 49);
        eprintln!(
            "diff_files_ms={:.3} files={}",
            start.elapsed().as_secs_f64() * 1000.0,
            files.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(count: usize) -> Vec<Value> {
        (1..=count)
            .map(|n| json!({"No":n,"名前":format!("項目{n}"),"備考":""}))
            .collect()
    }

    #[test]
    fn a_table_of_a_later_version_tells_its_rows_added_removed_and_changed() {
        let before = rows(500);
        let mut after = before.clone();
        after[300]["備考"] = json!("変更");
        after.remove(400);
        after.insert(100, json!({"No":0,"名前":"追加","備考":""}));
        let mut out = vec![];
        compare(
            &json!({"rows":before}),
            &json!({"rows":after}),
            "/content/一覧.yml",
            &mut out,
        );
        assert_eq!(
            out,
            [
                json!({"path":"/content/一覧.yml/rows/100","before":null,
                    "after":{"No":0,"名前":"追加","備考":""},"kind":"added"}),
                json!({"path":"/content/一覧.yml/rows/301/備考","before":"",
                    "after":"変更","kind":"changed",
                    "row":{"No":301,"名前":"項目301","備考":"変更"}}),
                json!({"path":"/content/一覧.yml/rows/400","before":{"No":401,"名前":"項目401","備考":""},
                    "after":null,"kind":"removed"}),
            ]
        );
    }

    #[test]
    fn a_page_renamed_is_compared_under_its_later_name() {
        let page = |title: &str, value: &str| {
            DiffFile::Text(
                json!({"page_id":"sheet-1","title":title,"rows":[{"ID":"a","A":"x"},{"ID":"b","A":value}]})
                    .to_string(),
            )
        };
        let before = BTreeMap::from([("content/台帳.yml".to_owned(), page("台帳", "1"))]);
        let after = BTreeMap::from([("content/一覧.yml".to_owned(), page("一覧", "2"))]);
        let out = compare_files(&before, &after).unwrap();
        assert_eq!(
            out,
            [
                json!({"path":"/content/一覧.yml/rows/1/A","before":"1","after":"2",
                    "kind":"changed","row":{"ID":"b","A":"2"}}),
                json!({"path":"/content/一覧.yml/title","before":"台帳","after":"一覧",
                    "kind":"changed"}),
            ]
        );
    }

    #[test]
    fn a_row_changed_in_a_table_element_is_told_with_its_row_alone() {
        let page = |value: &str| {
            json!({"elements":[{"table":{"columns":["ID","値"],
                "rows":[{"ID":"a","値":"1"},{"ID":"b","値":value}]}}]})
        };
        let mut out = vec![];
        compare(&page("2"), &page("3"), "/content/表.yml", &mut out);
        assert_eq!(
            out,
            [
                json!({"path":"/content/表.yml/elements/0/table/rows/1/値","before":"2",
                "after":"3","kind":"changed","row":{"ID":"b","値":"3"}})
            ]
        );
    }

    #[test]
    fn a_paragraph_changed_is_told_without_a_row() {
        let page = |text: &str| json!({"elements":[{"text":"見出し"},{"text":text}]});
        let mut out = vec![];
        compare(
            &page("前日から復旧する"),
            &page("直近から復旧する"),
            "/content/text.yml",
            &mut out,
        );
        assert_eq!(
            out,
            [
                json!({"path":"/content/text.yml/elements/1/text","before":"前日から復旧する",
                "after":"直近から復旧する","kind":"changed"})
            ]
        );
    }

    #[test]
    fn arrays_outside_the_content_are_compared_whole() {
        let mut out = vec![];
        compare(
            &json!([1, 2]),
            &json!([1, 2, 3]),
            "/mappings.yml/x",
            &mut out,
        );
        assert_eq!(
            out,
            [json!({"path":"/mappings.yml/x","before":[1,2],"after":[1,2,3],"kind":"changed"})]
        );
    }
}
