use super::*;

/// The input of the extractions at `paths`. With `root`, the project's
/// cached interpretations are read for their structure requirements.
pub fn capture(paths: &[PathBuf], root: Option<&std::path::Path>) -> Result<Input> {
    let mut input = Input {
        schema_version: 1,
        revisions: BTreeMap::new(),
        sources: vec![],
        warnings: vec![],
        structures: BTreeMap::new(),
        structure_requirements: BTreeMap::new(),
        merges: BTreeMap::new(),
    };
    for path in paths {
        let source_count = input.sources.len();
        let extraction = crate::extraction::read(path)?;
        let document = string(&extraction["document_id"])?;
        let revision = crate::extraction::hash(&extraction)?;
        input.structure_requirements.insert(
            document.into(),
            crate::document_structure::requirements(
                &extraction,
                root.map(|root| (root, revision.as_str())),
            )?,
        );
        ensure!(
            input.revisions.insert(document.into(), revision).is_none(),
            "duplicate input document: {document}"
        );
        for finding in array(&extraction["findings"])? {
            input.warnings.push(format!("{document}: {finding}"));
        }
        // Capture scalar payloads with JSON pointers, retaining table/row context in locations.
        fn walk(value: &Value, pointer: String, document: &str, sources: &mut Vec<Source>) {
            match value {
                Value::Object(map) => {
                    for (key, value) in map {
                        walk(
                            value,
                            format!("{pointer}/{}", key.replace('~', "~0").replace('/', "~1")),
                            document,
                            sources,
                        );
                    }
                }
                Value::Array(values) => {
                    for (index, value) in values.iter().enumerate() {
                        walk(value, format!("{pointer}/{index}"), document, sources);
                    }
                }
                Value::Null => {}
                _ => {
                    let text = value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string());
                    if !text.trim().is_empty() {
                        sources.push(Source {
                            id: hash(&encoded(&json!([document, pointer]))),
                            document: document.into(),
                            location: pointer,
                            text,
                            context: None,
                        });
                    }
                }
            }
        }
        for (si, sheet) in extraction.sheets.iter().enumerate() {
            let merges: Vec<String> = array(&sheet["merges"])?
                .iter()
                .map(|v| Ok(string(v)?.to_owned()))
                .collect::<Result<_>>()?;
            if !merges.is_empty() {
                input
                    .merges
                    .entry(document.to_owned())
                    .or_default()
                    .insert(string(&sheet["name"])?.to_owned(), merges);
            }
            let mut cells = sheet
                .cells
                .iter()
                .enumerate()
                .map(|(i, c)| Ok((crate::excel::coordinate(c.address())?, i, c)))
                .collect::<Result<Vec<_>>>()?;
            cells.sort_by_key(|((column, row), _, _)| (*row, *column));
            for ((column, row), ci, cell) in cells {
                let formula = cell.formula().map_or(Value::Null, |f| json!(f));
                for (key, value) in [("value", &cell.value().to_json()), ("formula", &formula)] {
                    let start = input.sources.len();
                    walk(
                        value,
                        format!("/sheets/{si}/cells/{ci}/{key}"),
                        document,
                        &mut input.sources,
                    );
                    for source in &mut input.sources[start..] {
                        source.context = Some(CellContext {
                            sheet: string(&sheet["name"])?.into(),
                            cell: cell.address().to_string(),
                            row,
                            column,
                            number_format: cell.number_format().to_string(),
                            position: cell
                                .position()
                                .map(|p| serde_json::from_value(p.into_owned()))
                                .transpose()?,
                        });
                    }
                }
            }
            // Drawing text is native source text, not OCR and not a writable cell.
            // Its JSON pointer retains the object identity without inventing a cell address.
            // Notes and comments are native source text anchored to a cell but
            // not the cell's value; their pointer keeps them apart from it.
            for (ci, comment) in sheet["comments"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                walk(
                    &comment["text"],
                    format!("/sheets/{si}/comments/{ci}/text"),
                    document,
                    &mut input.sources,
                );
            }
            if let Some(drawings) = sheet["drawings"].as_array() {
                for (di, drawing) in drawings.iter().enumerate() {
                    for key in ["text", "description"] {
                        walk(
                            &drawing[key],
                            format!("/sheets/{si}/drawings/{di}/{key}"),
                            document,
                            &mut input.sources,
                        );
                    }
                }
            }
        }
        ensure!(
            input.sources.len() > source_count,
            "document has no extractable source text: {document}"
        );
        if !array(&extraction["assets"])?.is_empty() {
            input.warnings.push(format!(
                "{document}: assets require original-document inspection"
            ));
        }
    }
    // Stable document order, retaining sheet/row/column order within each document.
    input.sources.sort_by(|a, b| a.document.cmp(&b.document));
    ensure!(!input.sources.is_empty(), "no extractable source text");
    Ok(input)
}

pub fn load_input(path: &std::path::Path) -> Result<Input> {
    let input: Input = crate::data::read_as(path)?;
    ensure!(
        input.schema_version == 1 && !input.sources.is_empty(),
        "invalid input version or empty sources"
    );
    let mut ids = BTreeSet::new();
    validate_structure_requirements(&input)?;
    for (document, structure) in &input.structures {
        ensure!(
            input.revisions.contains_key(document),
            "unknown structure document"
        );
        crate::document_structure::validate_snapshot(document, structure)?;
    }
    for (document, sheets) in &input.merges {
        ensure!(
            input.revisions.contains_key(document)
                && sheets.values().all(|merges| !merges.is_empty()),
            "unknown merge document or empty merge list"
        );
    }
    for s in &input.sources {
        ensure!(
            ids.insert(&s.id)
                && input.revisions.contains_key(&s.document)
                && !s.text.trim().is_empty(),
            "invalid or duplicate source: {}",
            s.id
        );
        ensure!(
            s.id == hash(&encoded(&json!([s.document, s.location]))),
            "source identity mismatch"
        );
    }
    Ok(input)
}

pub fn validate_structure_requirements(input: &Input) -> Result<()> {
    ensure!(
        input
            .structure_requirements
            .keys()
            .eq(input.revisions.keys()),
        "structure requirements must account for every captured document; re-capture input"
    );
    let schema = crate::document_structure::schema();
    jsonschema::validator_for(&schema["$defs"]["capture_structure_requirements"])?
        .validate(&serde_json::to_value(&input.structure_requirements)?)
        .map_err(|error| {
            let told = crate::data::Violation::told(&error);
            anyhow::anyhow!("invalid structure requirements: {told}")
        })?;
    let mut lacking = vec![];
    for (document, reasons) in &input.structure_requirements {
        if !reasons.is_empty() {
            match input.structures.get(document) {
                Some(structure) => {
                    crate::document_structure::validate_snapshot(document, structure)?
                }
                None => lacking.push((document, reasons)),
            }
        }
    }
    if lacking.is_empty() {
        return Ok(());
    }
    // The first of them by name: a project may capture hundreds.
    const NAMED: usize = 10;
    let mut named: Vec<String> = lacking
        .iter()
        .take(NAMED)
        .map(|(document, reasons)| format!("{document} ({})", reasons.join(", ")))
        .collect();
    if lacking.len() > NAMED {
        named.push(format!("{} more", lacking.len() - NAMED));
    }
    Err(crate::data::Rejection(json!({"code":"structure_required",
        "message":format!("the input needs the reviewed structure of {}: capture again with --root <project> and --document naming each of them, which takes the structure saved with the adopted document. Where none is saved and accepted yet, that command is refused with the steps to it", named.join(", ")),
        "documents":lacking.iter().map(|(document, _)| document).collect::<Vec<_>>()}))
    .into())
}
pub fn load_model(path: &std::path::Path) -> Result<Model> {
    let value = read(path, None)?;
    ensure!(
        value["schema_version"] == 1,
        "model schema_version 1 required; regenerate using spec prompt/schema"
    );
    crate::data::formed(path, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extraction::Extraction;
    use std::path::Path;

    /// Writes the extraction of `document` with `sheets` (and `extra`
    /// members) among those of a project in `root` and its document.yml
    /// into the folder of the document, returning that folder.
    fn extraction(root: &Path, document: &str, sheets: Value, extra: Value) -> PathBuf {
        let source = json!({"path":format!("{document}.xlsx"),"sha256":"a".repeat(64)});
        let mut value = json!({"schema_version":"8","document_id":document,"source":source,
            "parser":"test","sheets":sheets,"findings":[],"assets":[]});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let typed = Extraction::from_value(value).unwrap();
        crate::extraction::document_folder(
            root,
            &crate::extraction::stored(&typed).unwrap(),
            &json!({"document_id":document,"source":source}),
        )
    }

    fn sheet(name: &str, cells: Value) -> Value {
        json!({"name":name,"part":"xl/worksheets/sheet1.xml","state":"visible","merges":[],"cells":cells})
    }

    fn locations(input: &Input) -> Vec<(&str, &str)> {
        input
            .sources
            .iter()
            .map(|s| (s.location.as_str(), s.text.as_str()))
            .collect()
    }

    #[test]
    fn cell_values_and_formulas_become_sources_in_row_order_with_their_grid_context() {
        let temp = tempfile::tempdir().unwrap();
        let path = extraction(
            temp.path(),
            "doc",
            json!([sheet(
                "設定",
                json!([
                    {"address":"B1","value":"右"},
                    {"address":"A2","value":3,"formula":"1+2","cached":3},
                    {"address":"A1","value":"左😀"},
                    {"address":"C1","value":null},
                    {"address":"C2","value":"  "}
                ])
            )]),
            json!({}),
        );
        let input = capture(&[path], None).unwrap();
        assert_eq!(
            locations(&input),
            [
                ("/sheets/0/cells/2/value", "左😀"),
                ("/sheets/0/cells/0/value", "右"),
                ("/sheets/0/cells/1/value", "3"),
                ("/sheets/0/cells/1/formula", "1+2"),
            ]
        );
        let formula = input.sources[3].context.as_ref().unwrap();
        assert_eq!(
            (
                formula.sheet.as_str(),
                formula.cell.as_str(),
                formula.row,
                formula.column
            ),
            ("設定", "A2", 2, 1)
        );
        for source in &input.sources {
            assert_eq!(source.id, hash(&encoded(&json!(["doc", source.location]))));
        }
        assert_eq!(input.schema_version, 1);
        // Whether these cells read as a table is the structure inference's
        // call; every captured document has an entry either way.
        assert!(input.structure_requirements.contains_key("doc"));
        assert!(input.revisions.contains_key("doc"));
        assert!(input.warnings.is_empty() && input.merges.is_empty());
    }

    #[test]
    fn notes_and_drawing_text_are_sources_without_a_cell() {
        let temp = tempfile::tempdir().unwrap();
        let mut with = sheet("表", json!([{"address":"A1","value":"本文"}]));
        with["comments"] = json!([{"address":"A1","kind":"note","author":null,"text":"注記"}]);
        with["drawings"] = json!([{"id":"d1","part":"xl/drawings/drawing1.xml","kind":"shape",
            "name":"図形","text":"図の文字","description":"代替テキスト",
            "anchor":{"kind":"oneCellAnchor","from":{"col":1,"row":1}}}]);
        let input = capture(
            &[extraction(temp.path(), "doc", json!([with]), json!({}))],
            None,
        )
        .unwrap();
        assert_eq!(
            locations(&input),
            [
                ("/sheets/0/cells/0/value", "本文"),
                ("/sheets/0/comments/0/text", "注記"),
                ("/sheets/0/drawings/0/text", "図の文字"),
                ("/sheets/0/drawings/0/description", "代替テキスト"),
            ]
        );
        assert!(input.sources[1..].iter().all(|s| s.context.is_none()));
    }

    #[test]
    fn a_document_of_only_blank_text_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let path = extraction(
            temp.path(),
            "doc",
            json!([sheet("表", json!([{"address":"A1","value":" \n"}]))]),
            json!({}),
        );
        assert_eq!(
            format!("{:#}", capture(&[path], None).unwrap_err()),
            "document has no extractable source text: doc"
        );
        assert_eq!(
            format!("{:#}", capture(&[], None).unwrap_err()),
            "no extractable source text"
        );
    }

    #[test]
    fn findings_assets_and_merges_are_recorded_for_their_document() {
        let temp = tempfile::tempdir().unwrap();
        let mut merged = sheet("表", json!([{"address":"A1","value":"本文"}]));
        merged["merges"] = json!(["A1:B1"]);
        let path = extraction(
            temp.path(),
            "doc",
            json!([merged, sheet("空", json!([{"address":"A1","value":"別"}]))]),
            json!({"findings":[{"level":"warning","code":"skipped","message":"図形未抽出"}],
                "assets":[{"path":"assets/a.png","sha256":"b".repeat(64)}]}),
        );
        let input = capture(&[path], None).unwrap();
        assert_eq!(input.warnings.len(), 2);
        assert!(
            input.warnings[0].starts_with("doc: {"),
            "{:?}",
            input.warnings
        );
        assert!(input.warnings[0].contains("図形未抽出"));
        assert_eq!(
            input.warnings[1],
            "doc: assets require original-document inspection"
        );
        assert_eq!(input.sheet_merges("doc", "表"), ["A1:B1"]);
        // A sheet without merges records none.
        assert_eq!(input.merges["doc"].len(), 1);
    }

    #[test]
    fn sources_are_ordered_by_document_whatever_the_order_of_the_extractions() {
        let temp = tempfile::tempdir().unwrap();
        let cells = |text: &str| {
            json!([sheet(
                "表",
                json!([{"address":"A1","value":text},{"address":"A2","value":"次"}])
            )])
        };
        let a = extraction(temp.path(), "a", cells("甲"), json!({}));
        let b = extraction(temp.path(), "b", cells("乙"), json!({}));
        let forward = capture(&[a.clone(), b.clone()], None).unwrap();
        let backward = capture(&[b, a.clone()], None).unwrap();
        let order = |input: &Input| -> Vec<(String, String)> {
            input
                .sources
                .iter()
                .map(|s| (s.document.clone(), s.text.clone()))
                .collect()
        };
        assert_eq!(
            order(&forward),
            [("a", "甲"), ("a", "次"), ("b", "乙"), ("b", "次")]
                .map(|(d, t)| (d.to_owned(), t.to_owned()))
        );
        assert_eq!(order(&backward), order(&forward));
        assert_eq!(
            format!("{:#}", capture(&[a.clone(), a], None).unwrap_err()),
            "duplicate input document: a"
        );
    }

    /// Saves `input` under `folder` and loads it again.
    fn reload(folder: &Path, input: &Value) -> Result<Input> {
        let path = folder.join("input.json");
        std::fs::write(&path, encoded(input)).unwrap();
        load_input(&path)
    }

    #[test]
    fn a_captured_input_loads_back_as_it_was_saved() {
        let temp = tempfile::tempdir().unwrap();
        let mut merged = sheet("表", json!([{"address":"A1","value":"本文"}]));
        merged["merges"] = json!(["A1:B1"]);
        let path = extraction(temp.path(), "doc", json!([merged]), json!({}));
        let captured = serde_json::to_value(capture(&[path], None).unwrap()).unwrap();
        let loaded = reload(temp.path(), &captured).unwrap();
        assert_eq!(serde_json::to_value(&loaded).unwrap(), captured);
    }

    #[test]
    fn loading_an_input_refuses_forged_or_inconsistent_sources() {
        let temp = tempfile::tempdir().unwrap();
        let location = "/sheets/0/cells/0/value";
        let valid = json!({"schema_version":1,"revisions":{"doc":"a".repeat(64)},
            "structure_requirements":{"doc":[]},"warnings":[],
            "sources":[{"id":hash(&encoded(&json!(["doc", location]))),"document":"doc",
                "location":location,"text":"本文"}]});
        reload(temp.path(), &valid).unwrap();
        let changed = |change: &dyn Fn(&mut Value)| {
            let mut input = valid.clone();
            change(&mut input);
            format!("{:#}", reload(temp.path(), &input).unwrap_err())
        };
        let id = valid["sources"][0]["id"].as_str().unwrap().to_owned();
        for (expected, change) in [
            (
                "invalid input version or empty sources".to_owned(),
                &(|i: &mut Value| i["schema_version"] = json!(2)) as &dyn Fn(&mut Value),
            ),
            (
                "invalid input version or empty sources".to_owned(),
                &|i: &mut Value| i["sources"] = json!([]),
            ),
            ("source identity mismatch".to_owned(), &|i: &mut Value| {
                i["sources"][0]["location"] = json!("/sheets/0/cells/1/value")
            }),
            (
                format!("invalid or duplicate source: {id}"),
                &|i: &mut Value| {
                    let copy = i["sources"][0].clone();
                    i["sources"].as_array_mut().unwrap().push(copy);
                },
            ),
            (
                format!("invalid or duplicate source: {id}"),
                &|i: &mut Value| i["sources"][0]["text"] = json!(" \t"),
            ),
            (
                "structure requirements must account for every captured document; re-capture input"
                    .to_owned(),
                &|i: &mut Value| i["revisions"]["other"] = json!("b".repeat(64)),
            ),
            (
                "unknown merge document or empty merge list".to_owned(),
                &|i: &mut Value| i["merges"] = json!({"other":{"表":["A1:B1"]}}),
            ),
            (
                "unknown merge document or empty merge list".to_owned(),
                &|i: &mut Value| i["merges"] = json!({"doc":{"表":[]}}),
            ),
        ] {
            assert_eq!(changed(change), expected);
        }
        // A member this version does not know is refused, not ignored.
        assert!(changed(&|i: &mut Value| i["extra"] = json!(1)).contains("unknown field"));
    }

    #[test]
    fn structure_requirements_must_name_every_document_with_known_reasons() {
        let input = |requirements: Value| -> Input {
            serde_json::from_value(
                json!({"schema_version":1,"revisions":{"doc":"a".repeat(64)},
                "structure_requirements":requirements,"warnings":[],"sources":[]}),
            )
            .unwrap()
        };
        validate_structure_requirements(&input(json!({"doc":[]}))).unwrap();
        let refused = |requirements: Value| {
            format!(
                "{:#}",
                validate_structure_requirements(&input(requirements)).unwrap_err()
            )
        };
        assert!(refused(json!({})).starts_with("structure requirements must account"));
        assert!(
            refused(json!({"doc":[], "other":[]}))
                .starts_with("structure requirements must account")
        );
        assert!(
            refused(json!({"doc":["spreadsheet"]})).starts_with("invalid structure requirements: ")
        );
        assert!(
            refused(json!({"doc":["table","table"]}))
                .starts_with("invalid structure requirements: ")
        );
        let error =
            validate_structure_requirements(&input(json!({"doc":["table","image"]}))).unwrap_err();
        let refusal = crate::data::rejection(&error).unwrap();
        assert_eq!(refusal["code"], "structure_required");
        assert_eq!(refusal["documents"], json!(["doc"]));
        let message = refusal["message"].as_str().unwrap();
        assert!(message.contains("doc (table, image)"), "{message}");
    }

    #[test]
    fn loading_a_model_of_another_schema_version_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("model.json");
        let model = json!({"schema_version":1,"input_hash":"a".repeat(64),"items":[],
            "exclusions":[],"audits":[],"decisions":[]});
        std::fs::write(&path, encoded(&model)).unwrap();
        assert_eq!(load_model(&path).unwrap().items.len(), 0);
        std::fs::write(&path, encoded(&json!({"schema_version":2}))).unwrap();
        assert_eq!(
            format!("{:#}", load_model(&path).unwrap_err()),
            "model schema_version 1 required; regenerate using spec prompt/schema"
        );
    }
}
