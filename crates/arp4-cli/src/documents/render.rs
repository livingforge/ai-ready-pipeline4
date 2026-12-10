//! Rendering an exported candidate to PNG images, so that its layout is looked
//! at before `apply`: an Excel sheet or range by Excel, a Word or PowerPoint
//! document as Office saves it as PDF, and a PDF as Windows renders it. Export
//! renders the places it changed; `render` renders another place.
use super::*;

/// The part of a candidate to render: an Excel `sheet` and `range`, or the
/// `page` of another document, from 1.
pub struct RenderPlace<'a> {
    pub sheet: Option<&'a str>,
    pub range: Option<&'a str>,
    pub page: u32,
}

impl Store {
    /// Renders the place of `candidate`, a file export wrote for the document
    /// `id` with its report beside it, to the new PNG file `out`.
    pub fn render_candidate(
        &self,
        id: &str,
        candidate: &Path,
        out: &Path,
        place: RenderPlace<'_>,
        timeout: u64,
    ) -> Result<Value> {
        self.document(id)?;
        let candidate = if candidate.is_absolute() {
            candidate.to_owned()
        } else {
            std::env::current_dir()?.join(candidate)
        };
        let relative = crate::data::plain(&candidate)
            .strip_prefix(&self.root)
            .context("candidate must be inside project .arp/cache/export")?
            .to_string_lossy()
            .replace('\\', "/");
        let candidate = under(&self.root, &relative)?;
        ensure!(
            candidate.starts_with(self.arp.join("cache/export")),
            "candidate must be an export inside .arp/cache/export"
        );
        let extension = candidate
            .extension()
            .context("missing candidate extension")?
            .to_string_lossy()
            .to_lowercase();
        let report_path = candidate.with_extension(format!(
            "{}.report.json",
            candidate.extension().unwrap().to_string_lossy()
        ));
        let report: Value = serde_json::from_slice(
            &fs::read(&report_path).context("the candidate has no export report beside it")?,
        )?;
        let bytes = fs::read(&candidate)?;
        let output_sha256 = hash(&bytes);
        ensure!(
            report["document_id"] == id && report["output_sha256"] == output_sha256.as_str(),
            "the candidate is not the file its export report describes for {id}"
        );
        ensure!(
            !out.exists(),
            "render output already exists: {}",
            out.display()
        );
        ensure!(
            out.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png")),
            "render output must be a .png file"
        );
        ensure!(
            (1..=600).contains(&timeout),
            "timeout must be 1..600 seconds"
        );
        let mut result =
            json!({"document_id":id,"candidate":relative,"output_sha256":output_sha256});
        let png = if crate::document_source::EXCEL_FORMATS.contains(&extension.as_str()) {
            let sheet = place
                .sheet
                .context("--sheet names the worksheet to render")?;
            // An export asks Excel to calculate the formulas whose results it
            // left out, as Excel does opening the workbook.
            let recalculate = report["requires_excel_recalculation"] == true;
            let (png, rendered) =
                excel::render(&candidate, sheet, place.range, timeout, recalculate)?;
            result["recalculated"] = json!(recalculate);
            result["sheet"] = json!(sheet);
            result["range"] = rendered["range"].clone();
            png
        } else {
            ensure!(
                place.sheet.is_none() && place.range.is_none(),
                "--sheet and --range render Excel workbooks; give --page for other documents"
            );
            ensure!(
                !crate::document_source::HTML_FORMATS.contains(&extension.as_str()),
                "{HTML_UNRENDERED}"
            );
            let pdf = pdf_of(&candidate, &extension, bytes, timeout)?;
            let rendered = crate::pdf_render::render(&pdf, place.page, timeout)?;
            result["page"] = json!(place.page);
            result["pages"] = json!(rendered.pages);
            rendered.png
        };
        save_png(out, &png, &mut result)?;
        result["state"] = json!("rendered");
        Ok(result)
    }

    /// Renders the places the export `report` changed in `candidate`, the file
    /// it wrote, to PNG files beside it: for a workbook each changed sheet,
    /// around its changed cells, or whole when rows, columns or shapes changed;
    /// for another document its first pages. A place that cannot be rendered
    /// is listed under `failures`, with why, and the export stands.
    pub fn render_export(&self, candidate: &Path, report: &Value, timeout: u64) -> Value {
        let extension = candidate
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let image = |index: usize| {
            candidate.with_extension(format!(
                "{}.{}.png",
                candidate.extension().unwrap_or_default().to_string_lossy(),
                index + 1
            ))
        };
        let mut images = vec![];
        let mut failures = vec![];
        if crate::document_source::HTML_FORMATS.contains(&extension.as_str()) {
            return json!({"images":[],"skipped":HTML_UNRENDERED});
        }
        if crate::document_source::EXCEL_FORMATS.contains(&extension.as_str()) {
            let recalculate = report["requires_excel_recalculation"] == true;
            // What failed because the desktop was not shown fails the same
            // way for the places after it, which are not tried.
            let mut hidden: Option<Value> = None;
            for (index, (sheet, range)) in changed_places(report).into_iter().enumerate() {
                let mut place = json!({"sheet":sheet,"range":range});
                if let Some(error) = &hidden {
                    place["error"] = error.clone();
                    failures.push(place);
                    continue;
                }
                let rendered =
                    excel::render(candidate, &sheet, range.as_deref(), timeout, recalculate)
                        .and_then(|(png, rendered)| {
                            place["range"] = rendered["range"].clone();
                            save_png(&image(index), &png, &mut place)
                        });
                match rendered {
                    Ok(()) => images.push(place),
                    Err(error) => {
                        let place = failure(place, &error);
                        if place["error"]["desktop_shown"] == false {
                            hidden = Some(place["error"].clone());
                        }
                        failures.push(place);
                    }
                }
            }
            return json!({"images":images,"failures":failures});
        }
        let pdf = fs::read(candidate)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| pdf_of(candidate, &extension, bytes, timeout));
        let pdf = match pdf {
            Ok(pdf) => pdf,
            Err(error) => return json!({"images":[],"failures":[failure(json!({}), &error)]}),
        };
        let mut pages = 1;
        let mut page = 1;
        while page <= pages.min(RENDERED_PAGES) {
            let mut place = json!({"page":page});
            let rendered = crate::pdf_render::render(&pdf, page, timeout).and_then(|rendered| {
                pages = rendered.pages;
                save_png(&image(page as usize - 1), &rendered.png, &mut place)
            });
            match rendered {
                Ok(()) => images.push(place),
                Err(error) => {
                    failures.push(failure(place, &error));
                    break;
                }
            }
            page += 1;
        }
        let mut result = json!({"images":images,"failures":failures,"pages":pages});
        if pages > RENDERED_PAGES {
            result["unrendered_pages"] = json!(format!(
                "pages {}..{pages} are not rendered; render one with documents render --candidate <file> --page <page> --out <png>",
                RENDERED_PAGES + 1
            ));
        }
        result
    }
}

const HTML_UNRENDERED: &str =
    "HTML candidates are not rendered; open the exported HTML in a browser and check how it shows";

/// The pages of a document other than a workbook that export renders.
const RENDERED_PAGES: u32 = 10;

/// The rows above and below, and the columns right of, the changed cells of a
/// sheet that export renders with them; it renders from column A, where rows
/// are labelled.
const MARGIN_ROWS: u32 = 5;
const MARGIN_COLUMNS: u32 = 2;

/// The sheets an export report changes, each with the range around its changed
/// cells, or none to render its used range when rows, columns or a shape
/// changed there, or a change names no cell.
fn changed_places(report: &Value) -> Vec<(String, Option<String>)> {
    let mut places: BTreeMap<String, Option<(u32, u32, u32)>> = BTreeMap::new();
    let whole = |places: &mut BTreeMap<_, _>, sheet: &str| {
        places.insert(sheet.to_owned(), None);
    };
    for field in ["changes", "formula_changes", "font_changes"] {
        for change in report[field].as_array().into_iter().flatten() {
            let Some(sheet) = change["sheet"].as_str() else {
                continue;
            };
            let Some((column, row)) = change["cell"]
                .as_str()
                .and_then(|cell| excel::coordinate(cell).ok())
            else {
                whole(&mut places, sheet);
                continue;
            };
            match places.entry(sheet.to_owned()) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(Some((row, row, column)));
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    if let Some((top, bottom, right)) = entry.get_mut() {
                        *top = (*top).min(row);
                        *bottom = (*bottom).max(row);
                        *right = (*right).max(column);
                    }
                }
            }
        }
    }
    for operation in report["operations"].as_array().into_iter().flatten() {
        if let Some(sheet) = operation["sheet"].as_str() {
            whole(&mut places, sheet);
        }
    }
    places
        .into_iter()
        .map(|(sheet, area)| {
            let range = area.and_then(|(top, bottom, right)| {
                let right = excel::column_name((right + MARGIN_COLUMNS).min(16384)).ok()?;
                Some(format!(
                    "A{}:{right}{}",
                    top.saturating_sub(MARGIN_ROWS).max(1),
                    (bottom + MARGIN_ROWS).min(1048576)
                ))
            });
            (sheet, range)
        })
        .collect()
}

/// A place that was not rendered, with why: the rejection the renderer gave,
/// or its error.
fn failure(mut place: Value, error: &anyhow::Error) -> Value {
    match rejection(error) {
        Some(rejection) => place["error"] = rejection.clone(),
        None => place["error"] = json!({"message":format!("{error:#}")}),
    }
    place
}

/// The PDF of a candidate: a PDF as it is, a Word or PowerPoint document as
/// Office saves it.
fn pdf_of(candidate: &Path, extension: &str, bytes: Vec<u8>, timeout: u64) -> Result<Vec<u8>> {
    if extension == "pdf" {
        return Ok(bytes);
    }
    // Office opens a copy in the short temporary folder, as the Excel render
    // does, so a long project path does not stop it.
    let stage = tempfile::tempdir()?;
    crate::office_pdf::convert(candidate, stage.path(), timeout)
}

/// Saves `png` to the new file `out`, and its path and size to `result`.
fn save_png(out: &Path, png: &[u8], result: &mut Value) -> Result<()> {
    ensure!(
        png.len() >= 24 && png.starts_with(b"\x89PNG\r\n\x1a\n") && &png[12..16] == b"IHDR",
        "the renderer gave no PNG image"
    );
    result["width"] = json!(u32::from_be_bytes(png[16..20].try_into()?));
    result["height"] = json!(u32::from_be_bytes(png[20..24].try_into()?));
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    immutable(out, png)?;
    result["image"] = json!(out);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_renders_each_changed_sheet_around_its_cells_or_whole() {
        let report = json!({
            "changes":[
                {"sheet":"受注","cell":"C2"},
                {"sheet":"受注","cell":"E9"},
                {"sheet":"図","shape":"矢印"}
            ],
            "formula_changes":[{"sheet":"集計","cell":"B40"}],
            "font_changes":[],
            "operations":[{"sheet":"行","kind":"insert_rows","at":3,"count":1}]
        });
        assert_eq!(
            changed_places(&report),
            [
                ("受注".to_owned(), Some("A1:G14".to_owned())),
                ("図".to_owned(), None),
                ("行".to_owned(), None),
                ("集計".to_owned(), Some("A35:D45".to_owned())),
            ]
        );
        // A sheet whose rows changed is rendered whole, cells changed or not.
        let report = json!({
            "changes":[{"sheet":"受注","cell":"C2"}],
            "operations":[{"sheet":"受注","kind":"delete_rows","at":3,"count":1}]
        });
        assert_eq!(changed_places(&report), [("受注".to_owned(), None)]);
    }
}
