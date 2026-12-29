//! Rendering an exported candidate to PNG images, so that its layout is looked
//! at before `apply`: an Excel sheet or range by Excel, a Word or PowerPoint
//! document as Office saves it as PDF, and a PDF as Windows renders it. Export
//! renders the places it changed; `render` renders another place.
use super::*;

/// The part of a candidate to render: an Excel `sheet` and `range`, or its
/// `rows`, such as "14, 27-28", alone with the heading of their table; or
/// the `page` of another document, from 1.
pub struct RenderPlace<'a> {
    pub sheet: Option<&'a str>,
    pub range: Option<&'a str>,
    pub rows: Option<&'a str>,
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
            let rows = place.rows.map(parse_rows).transpose()?;
            let headings = match &rows {
                Some(rows) => Headings::read(&candidate, &[sheet])?.over(sheet, rows),
                None => Headings::default().over(sheet, &[]),
            };
            let (png, rendered) = excel::render(
                &candidate,
                &excel::SheetPlace {
                    sheet,
                    range: place.range,
                    rows: rows.as_deref(),
                    heading: &headings.rows,
                    widen: false,
                },
                timeout,
                recalculate,
            )
            .map_err(|error| {
                let place = Some((sheet, rows.is_some()));
                Rejection(unrendered(&error, id, &candidate, place))
            })?;
            result["recalculated"] = json!(recalculate);
            result["sheet"] = json!(sheet);
            match &rows {
                Some(rows) => drawn_rows(&mut result, rows, &headings, &rendered),
                None => result["range"] = rendered["range"].clone(),
            }
            png
        } else {
            ensure!(
                place.sheet.is_none() && place.range.is_none() && place.rows.is_none(),
                "--sheet, --range and --rows render Excel workbooks; give --page for other documents"
            );
            ensure!(
                !crate::document_source::HTML_FORMATS.contains(&extension.as_str()),
                "{HTML_UNRENDERED}"
            );
            let pdf = pdf_of(&candidate, &extension, bytes, timeout)
                .map_err(|error| Rejection(unrendered(&error, id, &candidate, None)))?;
            let rendered =
                crate::pdf_render::render(&pdf, place.page, crate::pdf_render::READ, timeout)?;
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
        let id = report["document_id"].as_str().unwrap_or("<document>");
        // The command rendering a place left out.
        let render = |place: &str| render_command(id, candidate, place);
        // A place that was not rendered, with why.
        let failure = |mut place: Value, error: &anyhow::Error| {
            let sheet = place["sheet"].as_str();
            let sheet = sheet.map(|sheet| (sheet, place["rows"].is_string()));
            let error = unrendered(error, id, candidate, sheet);
            place["error"] = error;
            place
        };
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
            let places = changed_places(report);
            let (drawn, left) = places.split_at(places.len().min(RENDERED_PLACES));
            let alone: Vec<&str> = drawn
                .iter()
                .filter(|place| place.rows.is_some())
                .map(|place| place.sheet.as_str())
                .collect();
            // The places are drawn in one Excel; the worker tells each
            // place's failure, and one that keeps Excel from drawing any
            // fails them all.
            let rendered = Headings::read(candidate, &alone).and_then(|headings| {
                let headings: Vec<RowHeadings> = drawn
                    .iter()
                    .map(|place| headings.over(&place.sheet, place.rows.as_deref().unwrap_or(&[])))
                    .collect();
                let requested: Vec<excel::SheetPlace> = drawn
                    .iter()
                    .zip(&headings)
                    .map(|(place, headings)| excel::SheetPlace {
                        sheet: &place.sheet,
                        range: place.range.as_deref(),
                        rows: place.rows.as_deref(),
                        heading: &headings.rows,
                        widen: true,
                    })
                    .collect();
                let rendered = if requested.is_empty() {
                    vec![]
                } else {
                    excel::render_places(candidate, &requested, timeout, recalculate)?
                };
                Ok(rendered.into_iter().zip(headings).collect::<Vec<_>>())
            });
            match rendered {
                Ok(rendered) => {
                    for (index, (changed, (rendered, headings))) in
                        drawn.iter().zip(rendered).enumerate()
                    {
                        let mut place = changed.described();
                        match rendered.and_then(|(png, rendered)| {
                            match &changed.rows {
                                Some(rows) => drawn_rows(&mut place, rows, &headings, &rendered),
                                None => place["range"] = rendered["range"].clone(),
                            }
                            save_png(&image(index), &png, &mut place)
                        }) {
                            Ok(()) => images.push(place),
                            Err(error) => failures.push(failure(place, &error)),
                        }
                    }
                }
                Err(error) => {
                    for changed in drawn {
                        failures.push(failure(changed.described(), &error));
                    }
                }
            }
            let mut result = json!({"images":images,"failures":failures});
            if !left.is_empty() {
                result["unrendered"] = json!({
                    "places":left.iter().map(ChangedPlace::described).collect::<Vec<_>>(),
                    "render":format!("{} more places with changed cells are not rendered; render one with {} and its --range <range> or --rows <rows>", left.len(), render("--sheet <sheet>")),
                });
            }
            return result;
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
            let rendered =
                crate::pdf_render::render(&pdf, page, crate::pdf_render::LOOKED_OVER, timeout)
                    .and_then(|rendered| {
                        pages = rendered.pages;
                        save_png(&image(page as usize - 1), &rendered.png, &mut place)
                    });
            page += 1;
            match rendered {
                Ok(()) => images.push(place),
                Err(error) => {
                    failures.push(failure(place, &error));
                    break;
                }
            }
        }
        let mut result = json!({"images":images,"failures":failures,"pages":pages});
        // Those past the most drawn, or past one that failed.
        if page <= pages {
            result["unrendered_pages"] = json!(format!(
                "pages {page}..{pages} are not rendered; render one with {}",
                render("--page <page>")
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

/// The most rows from the first changed cell to the last that export draws in
/// one image, beside the margin rows: an image of more rows is shrunk until
/// its values cannot be read. Changed cells further apart are drawn as their
/// rows alone, this many changed rows to an image.
const PLACE_ROWS: u32 = 40;

/// The places of a workbook export draws; those after them are listed for
/// documents render, as the pages after the first of other documents are.
const RENDERED_PLACES: usize = 10;

/// A place of a sheet export draws: a range, none for the used range, or the
/// changed rows alone, with the columns of `range`.
#[derive(Clone, Debug, PartialEq)]
struct ChangedPlace {
    sheet: String,
    range: Option<String>,
    rows: Option<Vec<u32>>,
}

impl ChangedPlace {
    /// The place as the reply names it: its sheet and range, or its rows.
    fn described(&self) -> Value {
        match &self.rows {
            Some(rows) => json!({"sheet":self.sheet,"rows":rows_text(rows)}),
            None => json!({"sheet":self.sheet,"range":self.range}),
        }
    }
}

/// The places an export report changes, for each sheet: when the changed
/// cells lie within [`PLACE_ROWS`] rows, a range around them; when they lie
/// further apart, their rows alone, [`PLACE_ROWS`] to a place, drawn with
/// the heading of their table; or none to render its used range when rows,
/// columns or a shape changed there, or a change names no cell. The first
/// place of every sheet comes first, then the second of each, so that what
/// is drawn of them first shows every sheet.
fn changed_places(report: &Value) -> Vec<ChangedPlace> {
    // The changed cells of each sheet, (row, column), or none for the whole.
    let mut sheets: BTreeMap<String, Option<Vec<(u32, u32)>>> = BTreeMap::new();
    for field in ["changes", "formula_changes", "font_changes"] {
        for change in report[field].as_array().into_iter().flatten() {
            let Some(sheet) = change["sheet"].as_str() else {
                continue;
            };
            let entry = sheets
                .entry(sheet.to_owned())
                .or_insert_with(|| Some(vec![]));
            match change["cell"]
                .as_str()
                .and_then(|cell| excel::coordinate(cell).ok())
            {
                Some((column, row)) => {
                    if let Some(cells) = entry {
                        cells.push((row, column));
                    }
                }
                None => *entry = None,
            }
        }
    }
    let operations = || report["operations"].as_array().into_iter().flatten();
    let renames = |operation: &Value| {
        matches!(
            operation["kind"].as_str(),
            Some("delete_sheet" | "rename_sheet")
        )
    };
    for operation in operations().filter(|operation| !renames(operation)) {
        if let Some(sheet) = operation["sheet"].as_str() {
            sheets.insert(sheet.to_owned(), None);
        }
    }
    // The export deletes and renames sheets last: the changes name them as
    // the original does, the candidate holds them under their new names.
    for operation in operations().filter(|operation| renames(operation)) {
        let changed = operation["sheet"]
            .as_str()
            .and_then(|sheet| sheets.remove(sheet));
        if let (Some(changed), Some(name)) = (changed, operation["name"].as_str()) {
            sheets.insert(name.to_owned(), changed);
        }
    }
    let each: Vec<Vec<ChangedPlace>> = sheets
        .into_iter()
        .map(|(sheet, cells)| {
            let place = |range: Option<String>, rows: Option<Vec<u32>>| ChangedPlace {
                sheet: sheet.clone(),
                range,
                rows,
            };
            let Some(cells) = cells else {
                return vec![place(None, None)];
            };
            let ranges = near_rows(cells.clone());
            if ranges.len() <= 1 {
                return ranges
                    .into_iter()
                    .map(|range| place(Some(range), None))
                    .collect();
            }
            let right = cells.iter().map(|(_, column)| *column).max().unwrap_or(1);
            let Ok(right) = excel::column_name((right + MARGIN_COLUMNS).min(16384)) else {
                return vec![];
            };
            let mut rows: Vec<u32> = cells.iter().map(|(row, _)| *row).collect();
            rows.sort_unstable();
            rows.dedup();
            rows.chunks(PLACE_ROWS as usize)
                .map(|rows| {
                    let range = format!("A{}:{right}{}", rows[0], rows[rows.len() - 1]);
                    place(Some(range), Some(rows.to_vec()))
                })
                .collect()
        })
        .collect();
    let most = each.iter().map(Vec::len).max().unwrap_or(0);
    (0..most)
        .flat_map(|index| each.iter().filter_map(move |places| places.get(index)))
        .cloned()
        .collect()
}

/// The ranges around `cells`, (row, column), of one sheet: from column A,
/// where rows are labelled, to the right of the cells of the range, each
/// holding the cells of at most [`PLACE_ROWS`] rows with the margin rows above
/// and below them, a range starting below the one before it.
fn near_rows(mut cells: Vec<(u32, u32)>) -> Vec<String> {
    cells.sort_unstable();
    let mut groups: Vec<(u32, u32, u32)> = vec![];
    for (row, column) in cells {
        match groups.last_mut() {
            Some((top, bottom, right)) if row - *top < PLACE_ROWS => {
                *bottom = row;
                *right = (*right).max(column);
            }
            _ => groups.push((row, row, column)),
        }
    }
    let mut below = 0;
    groups
        .into_iter()
        .filter_map(|(top, bottom, right)| {
            let right = excel::column_name((right + MARGIN_COLUMNS).min(16384)).ok()?;
            // The margin above is what the range before does not show; the
            // changed rows themselves are always shown.
            let first = top
                .saturating_sub(MARGIN_ROWS)
                .max(1)
                .max((below + 1).min(top));
            let last = (bottom + MARGIN_ROWS).min(1048576);
            below = last;
            Some(format!("A{first}:{right}{last}"))
        })
        .collect()
}

/// Rows as the reply names them: "2, 14, 27-28".
fn rows_text(rows: &[u32]) -> String {
    let mut runs: Vec<(u32, u32)> = vec![];
    for &row in rows {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == row => *last = row,
            _ => runs.push((row, row)),
        }
    }
    runs.iter()
        .map(|&(first, last)| {
            if first == last {
                first.to_string()
            } else {
                format!("{first}-{last}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The most rows `documents render --rows` draws in one image.
const MOST_ROWS: usize = 200;

/// The rows `text` names as [`rows_text`] gives them, in order.
fn parse_rows(text: &str) -> Result<Vec<u32>> {
    let refused = || {
        anyhow::Error::new(Rejection(json!({"code":"invalid_rows","message":format!(
            "--rows {text} names rows of the sheet from 1, such as 14, 27-28; at most {MOST_ROWS}"
        )})))
    };
    let mut rows = vec![];
    for part in text.split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let (Ok(first), Ok(last)) = (first.trim().parse::<u32>(), last.trim().parse::<u32>())
        else {
            return Err(refused());
        };
        if first == 0 || first > last || last > 1_048_576 || last - first >= MOST_ROWS as u32 {
            return Err(refused());
        }
        rows.extend(first..=last);
    }
    rows.sort_unstable();
    rows.dedup();
    if rows.len() > MOST_ROWS {
        return Err(refused());
    }
    Ok(rows)
}

/// The rows of the column headings over the rows of some sheets of a
/// candidate, as the tables ARP reads in the file give them: after rows were
/// inserted or sheets renamed too, they are those of the file drawn.
#[derive(Default)]
struct Headings(Vec<(String, crate::document_structure::HeadingRows)>);

/// The headings over the rows of a place drawn alone.
struct RowHeadings {
    /// The heading rows of the tables the rows are in.
    rows: Vec<u32>,
    /// The rows under no heading: the image shows none for them, or that of
    /// a table they are not in.
    without: Vec<u32>,
}

impl Headings {
    /// Reads the workbook `candidate` whole, once for all its `sheets`; not
    /// at all for none.
    fn read(candidate: &Path, sheets: &[&str]) -> Result<Self> {
        if sheets.is_empty() {
            return Ok(Self::default());
        }
        let (read, _) = Source::open(candidate)?.into_extraction()?;
        let mut found = vec![];
        for sheet in &read {
            let name = sheet["name"].as_str().unwrap_or_default();
            if sheets.iter().any(|asked| excel::same_name(asked, name)) {
                found.push((
                    name.to_owned(),
                    crate::document_structure::heading_rows(sheet)?,
                ));
            }
        }
        Ok(Self(found))
    }

    /// The headings over `rows` of `sheet`.
    fn over(&self, sheet: &str, rows: &[u32]) -> RowHeadings {
        let mut heading = BTreeSet::new();
        let mut without = vec![];
        let found = (self.0.iter()).find(|(name, _)| excel::same_name(name, sheet));
        for row in rows {
            let over = found.map_or_else(BTreeSet::new, |(_, found)| found.over(*row));
            if over.is_empty() {
                without.push(*row);
            }
            heading.extend(over);
        }
        // A heading changed itself is under none, and is no other's row.
        without.retain(|row| !heading.contains(row));
        RowHeadings {
            rows: heading.into_iter().collect(),
            without,
        }
    }
}

/// Writes to `place` what the renderer drew of `rows`: its columns, the
/// heading rows it drew above them, the rows, and those of them under no
/// heading.
fn drawn_rows(place: &mut Value, rows: &[u32], headings: &RowHeadings, rendered: &Value) {
    let range = rendered["range"].as_str().unwrap_or_default();
    let letters =
        |cell: &str| -> String { cell.chars().take_while(char::is_ascii_alphabetic).collect() };
    if let Some((first, last)) = range.split_once(':') {
        place["columns"] = json!(format!("{}:{}", letters(first), letters(last)));
    }
    let heading: Vec<u32> = rendered["heading_rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row.as_u64().and_then(|row| u32::try_from(row).ok()))
        .collect();
    place["heading_rows"] = json!(rows_text(&heading));
    place["rows"] = json!(rows_text(rows));
    if !headings.without.is_empty() {
        place["rows_without_heading"] = json!(rows_text(&headings.without));
    }
}

/// The command that renders `place` of `candidate`, an export of the
/// document `id`, to a new image.
fn render_command(id: &str, candidate: &Path, place: &str) -> String {
    suggest(
        "documents render",
        &[id],
        &format!(
            "{} --out <new .png> {place}",
            option("--candidate", &candidate.to_string_lossy())
        ),
    )
}

/// Why a place of `candidate` was not rendered, for a workbook one of `sheet`
/// with whether its rows were to be drawn alone: the rejection the renderer
/// gave, or its error, always with the way to an image or to do without one
/// in `recovery`.
fn unrendered(
    error: &anyhow::Error,
    id: &str,
    candidate: &Path,
    sheet: Option<(&str, bool)>,
) -> Value {
    let mut payload = match rejection(error) {
        Some(rejection) => rejection.clone(),
        None => json!({"code":"render_failed","message":format!("{error:#}")}),
    };
    if payload["code"] == "render_budget_exceeded" {
        let (sheet, rows) = sheet.unwrap_or(("<sheet>", false));
        let command = |place: &str| {
            let place = format!("{} {place}", option("--sheet", sheet));
            render_command(id, candidate, &place)
        };
        let recovery = if rows {
            // The tiles hold the rows between those drawn too.
            let members = payload.as_object_mut().unwrap();
            members.remove("tiles");
            members.remove("tiles_needed");
            format!(
                "The rows drawn alone are too large together for one image: run {} for fewer of them at a time.",
                command("--rows <rows>")
            )
        } else {
            format!(
                "{} Run {} for each; with --rows <changed rows> in place of --range it draws those rows alone, under their headings.",
                payload["recovery"].as_str().unwrap_or_default(),
                command("--range <tile>")
            )
        };
        payload["recovery"] = json!(recovery);
    } else if payload["recovery"].is_null() {
        payload["recovery"] = json!(
            "ARP made no image of it, for what `message` says: open the exported file yourself, or have the user open it, and look at the changed places there."
        );
    }
    payload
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

    fn ranges(places: &[ChangedPlace]) -> Vec<String> {
        places
            .iter()
            .map(|place| match (&place.range, &place.rows) {
                (Some(range), Some(rows)) => format!("{}!{range} {}", place.sheet, rows_text(rows)),
                (Some(range), None) => format!("{}!{range}", place.sheet),
                (None, _) => place.sheet.clone(),
            })
            .collect()
    }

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
            ranges(&changed_places(&report)),
            ["受注!A1:G14", "図", "行", "集計!A35:D45"]
        );
        // A sheet whose rows changed is rendered whole, cells changed or not.
        let report = json!({
            "changes":[{"sheet":"受注","cell":"C2"}],
            "operations":[{"sheet":"受注","kind":"delete_rows","at":3,"count":1}]
        });
        assert_eq!(ranges(&changed_places(&report)), ["受注"]);
    }

    /// A deleted sheet is not in the candidate, and a renamed one has its new
    /// name there.
    #[test]
    fn export_renders_sheets_under_the_names_the_candidate_has() {
        let report = json!({
            "changes":[{"sheet":"受注","cell":"C20"},{"sheet":"旧","cell":"A1"}],
            "operations":[
                {"sheet":"受注","kind":"rename_sheet","name":"注文"},
                {"sheet":"図","kind":"rename_sheet","name":"絵"},
                {"sheet":"旧","kind":"delete_sheet"}
            ]
        });
        assert_eq!(ranges(&changed_places(&report)), ["注文!A15:E25"]);
        let report = json!({
            "changes":[],
            "operations":[
                {"sheet":"受注","kind":"insert_rows","at":3,"count":1},
                {"sheet":"受注","kind":"rename_sheet","name":"注文"}
            ]
        });
        assert_eq!(ranges(&changed_places(&report)), ["注文"]);
    }

    /// Cells changed far apart on a long sheet are drawn as their rows
    /// alone, PLACE_ROWS rows to an image, through the columns right of the
    /// cells changed on the sheet; cells near each other are drawn as a range
    /// around them, and the first place of every sheet comes before the
    /// second of any.
    #[test]
    fn export_renders_changed_cells_far_apart_as_their_rows_alone() {
        let cell = |sheet: &str, cell: String| json!({"sheet":sheet,"cell":cell});
        let mut changes: Vec<Value> = (0..10)
            .map(|n| cell("受注", format!("E{}", 2 + n * 200)))
            .collect();
        changes.extend(["D1000", "D1039", "D1040", "C1040"].map(|at| cell("受注", at.into())));
        changes.push(cell("顧客", "B7".into()));
        // 90 rows changed every 20 rows: three places of 40, 40 and 10 rows.
        changes.extend((0..90).map(|n| cell("明細", format!("B{}", 5 + n * 20))));
        let places = changed_places(&json!({"changes":changes}));
        assert_eq!(
            ranges(&places),
            [
                "受注!A2:G1802 2, 202, 402, 602, 802, 1000, 1002, 1039-1040, 1202, 1402, 1602, 1802",
                "明細!A5:D785 5, 25, 45, 65, 85, 105, 125, 145, 165, 185, 205, 225, 245, 265, 285, 305, 325, 345, 365, 385, 405, 425, 445, 465, 485, 505, 525, 545, 565, 585, 605, 625, 645, 665, 685, 705, 725, 745, 765, 785",
                "顧客!A2:D12",
                "明細!A805:D1585 805, 825, 845, 865, 885, 905, 925, 945, 965, 985, 1005, 1025, 1045, 1065, 1085, 1105, 1125, 1145, 1165, 1185, 1205, 1225, 1245, 1265, 1285, 1305, 1325, 1345, 1365, 1385, 1405, 1425, 1445, 1465, 1485, 1505, 1525, 1545, 1565, 1585",
                "明細!A1605:D1785 1605, 1625, 1645, 1665, 1685, 1705, 1725, 1745, 1765, 1785",
            ]
        );
        assert_eq!(
            places[0].described(),
            json!({"sheet":"受注","rows":"2, 202, 402, 602, 802, 1000, 1002, 1039-1040, 1202, 1402, 1602, 1802"})
        );
        assert_eq!(
            places[2].described(),
            json!({"sheet":"顧客","range":"A2:D12"})
        );
    }

    /// Rows drawn alone are drawn under the headings of their own tables: not
    /// the title above them, nor the filter or first row of another table.
    #[test]
    fn rows_alone_take_the_headings_of_their_own_tables() {
        const BOLD: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellXfs count="2"><xf/><xf fontId="1" applyFont="1"/></cellXfs></styleSheet>"#;
        // The heading of the second table is bold: the filter names no other.
        let text = |at: &str, bold: u32, text: &str| {
            format!(r#"<c r="{at}" s="{bold}" t="inlineStr"><is><t>{text}</t></is></c>"#)
        };
        let mut content = "<sheetData>".to_owned();
        for row in 1..=200u32 {
            let (a, b) = (format!("A{row}"), format!("B{row}"));
            let number = format!(r#"<c r="{b}"><v>{row}</v></c>"#);
            let cells = match row {
                1 => text(&a, 0, "品名") + &text(&b, 0, "数量"),
                62 => text(&a, 1, "コード") + &text(&b, 1, "単価"),
                // A row without a value, within the filter.
                45 => String::new(),
                2..60 => text(&a, 0, &format!("品{row}")) + &number,
                63..190 => text(&a, 0, &format!("C{row}")) + &number,
                200 => text(&a, 0, "注記"),
                _ => continue,
            };
            content += &format!(r#"<row r="{row}">{cells}</row>"#);
        }
        content += r#"</sheetData><autoFilter ref="A1:B59"/>"#;
        let temp = tempfile::tempdir().unwrap();
        let book = temp.path().join("b.xlsx");
        let package = crate::excel::test_workbook::Package::content(&content).styles(BOLD);
        fs::write(&book, package.bytes()).unwrap();
        let headings = Headings::read(&book, &["S"]).unwrap();
        let over = |rows: &[u32]| {
            let over = headings.over("S", rows);
            (rows_text(&over.rows), rows_text(&over.without))
        };
        assert_eq!(over(&[5, 40]), ("1".into(), String::new()));
        assert_eq!(over(&[70, 180]), ("62".into(), String::new()));
        assert_eq!(over(&[5, 70]), ("1, 62".into(), String::new()));
        assert_eq!(over(&[1, 5, 200]), ("1".into(), "200".into()));
        assert_eq!(over(&[200]), (String::new(), "200".into()));
        // The filter goes on past a row without a value, and past its end no
        // heading is known.
        assert_eq!(over(&[45, 46]), ("1".into(), String::new()));
        // Excel opens a sheet by its name in any case.
        assert_eq!(headings.over("s", &[70]).rows, [62]);
        // The reply tells the rows the image shows under a heading not theirs.
        let mut place = json!({});
        let rendered = json!({"range":"A1:B200","heading_rows":[1]});
        drawn_rows(
            &mut place,
            &[5, 200],
            &headings.over("S", &[5, 200]),
            &rendered,
        );
        assert_eq!(
            place,
            json!({"columns":"A:B","heading_rows":"1","rows":"5, 200","rows_without_heading":"200"})
        );
    }

    /// Whatever kept a place from being rendered, its failure has a code and
    /// says what to do, in commands that run as they are.
    #[test]
    fn a_failure_says_how_to_go_on_with_the_command_of_the_document() {
        let candidate = Path::new("C:/p/.arp/cache/export/受 注.xlsx");
        let plain = unrendered(&anyhow::anyhow!("no Word here"), "a.docx", candidate, None);
        assert_eq!(plain["code"], "render_failed");
        assert_eq!(plain["message"], "no Word here");
        assert!(
            plain["recovery"]
                .as_str()
                .unwrap()
                .contains("open the exported file")
        );
        let over = Rejection(
            json!({"code":"render_budget_exceeded","tiles":["A1:C9"],"recovery":"Tiles."}),
        );
        let over = over.into();
        let rows = unrendered(&over, "受注.xlsx", candidate, Some(("大", true)));
        assert_eq!(rows.get("tiles"), None);
        assert!(
            (rows["recovery"].as_str().unwrap())
                .contains("--sheet 大 --rows <rows> for fewer of them"),
            "{rows}"
        );
        let over = unrendered(&over, "受注.xlsx", candidate, Some(("大", false)));
        assert_eq!(
            over["recovery"],
            "Tiles. Run arp4 documents render 受注.xlsx --candidate \"C:/p/.arp/cache/export/受 注.xlsx\" --out <new .png> --sheet 大 --range <tile> for each; with --rows <changed rows> in place of --range it draws those rows alone, under their headings."
        );
    }

    #[test]
    fn rows_are_read_as_they_are_written() {
        assert_eq!(parse_rows("14, 27-28,3").unwrap(), [3, 14, 27, 28]);
        assert_eq!(rows_text(&[3, 14, 27, 28]), "3, 14, 27-28");
        for refused in ["", "0", "5-3", "a", "1-201", "1-150,300-399", "1048577"] {
            let error = parse_rows(refused).unwrap_err();
            assert_eq!(
                rejection(&error).unwrap()["code"],
                "invalid_rows",
                "{refused}"
            );
        }
    }
}
