//! Native Excel rendering, isolated from the scalar/structural writeback engine.
use crate::data::{Rejection, encoded, hash, read};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path};

/// Renders `place` of the workbook `source` to PNG with desktop Excel. With
/// `recalculate`, the formulas are calculated first, as Excel does opening a
/// workbook whose saved results are stale; otherwise the results the workbook
/// holds are drawn.
pub fn render(
    source: &Path,
    place: &SheetPlace<'_>,
    timeout: u64,
    recalculate: bool,
) -> Result<Rendered> {
    render_places(source, std::slice::from_ref(place), timeout, recalculate)?
        .pop()
        .context("no render")?
}

/// A place of a sheet to render: a range of it, its used range when none;
/// or with `rows`, only those rows and the `heading` rows above them, the
/// rows between them hidden, from column A to the right of the sheet's cells
/// (at most 30 columns) or of the range when it goes further.
#[derive(Clone, Copy)]
pub struct SheetPlace<'a> {
    pub sheet: &'a str,
    pub range: Option<&'a str>,
    pub rows: Option<&'a [u32]>,
    /// The rows of the headings of the tables `rows` are in.
    pub heading: &'a [u32],
    /// Grow the range to what a reader sees of it: the merged cells its
    /// edges cut, the text its cells spill to the right and the shapes over
    /// it whole; the shapes and pictures outside the used range too when
    /// the place has no range. For the places an export picks around its
    /// changes; a range asked for is drawn as it is.
    pub widen: bool,
}

/// A rendered PNG image and what the renderer says of it: the range drawn,
/// its size in pixels and the version of Excel.
pub type Rendered = (Vec<u8>, Value);

/// The seconds a render of several places has for each place after the
/// first, beyond the timeout of one.
const SECONDS_A_PLACE: u64 = 30;

/// Renders each place of the workbook `source` to PNG, in one desktop Excel
/// that opens the workbook once; with `recalculate` as [`render`]. Each place
/// has its image or why it was not drawn, in the order given; what keeps
/// every place from being drawn, such as a workbook Excel may not open, fails
/// the whole.
pub fn render_places(
    source: &Path,
    places: &[SheetPlace<'_>],
    timeout: u64,
    recalculate: bool,
) -> Result<Vec<Result<Rendered>>> {
    ensure!(
        cfg!(windows),
        "Excel rendering requires Windows and desktop Microsoft Excel"
    );
    ensure!(
        (1..=600).contains(&timeout),
        "render timeout must be 1..600 seconds"
    );
    ensure!(!places.is_empty(), "no place to render");
    let original = validate_source(source).map_err(|error| {
        let refused = json!({"stage":"source","message":format!("{error:#}")});
        Rejection(failed(Some(refused), "", places[0].sheet, places[0].range))
    })?;
    let stage = tempfile::tempdir()?;
    // Excel opens a copy in the short temporary folder, as it does not open
    // a workbook whose path is too long.
    let copy = stage.path().join("source").with_extension(
        source
            .extension()
            .context("workbook without an extension")?,
    );
    fs::write(&copy, &original)?;
    let request_path = stage.path().join("request.json");
    let failure_path = stage.path().join("failure.json");
    let file = |index: usize, name: &str| stage.path().join(format!("{index}.{name}"));
    let requested: Vec<Value> = places
        .iter()
        .enumerate()
        .map(|(index, place)| {
            json!({"sheet":place.sheet,"range":place.range,"rows":place.rows,"heading":place.heading,"widen":place.widen,"output":file(index, "png"),
                "result":file(index, "result.json"),"failure":file(index, "failure.json")})
        })
        .collect();
    // Waiting for another render takes at most half the time, leaving the
    // rest to this one.
    fs::write(
        &request_path,
        encoded(
            &json!({"source":copy,"places":requested,"failure":failure_path,"lock_wait_seconds":timeout / 2,"recalculate":recalculate}),
        ),
    )?;
    let log = stage.path().join("stderr.txt");
    let whole = timeout + SECONDS_A_PLACE * (places.len() as u64 - 1);
    let status = crate::office_worker::run("--internal-excel-render", &request_path, &log, whole)?;
    ensure!(
        crate::data::hash_file(source, false)? == hash(&original),
        "original changed during rendering; output discarded"
    );
    // What failed before any place was drawn fails every place.
    let failed_whole = match &status {
        Some(status) if !status.success() => {
            let failure = fs::read(&failure_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let log = String::from_utf8_lossy(&fs::read(&log)?).trim().to_string();
            Some((failure, log))
        }
        _ => None,
    };
    Ok(places
        .iter()
        .enumerate()
        .map(|(index, &SheetPlace { sheet, range, .. })| {
            if let Some((failure, log)) = &failed_whole {
                return Err(Rejection(failed(failure.clone(), log, sheet, range)).into());
            }
            if let Ok(bytes) = fs::read(file(index, "failure.json"))
                && let Ok(failure) = serde_json::from_slice::<Value>(&bytes)
            {
                return Err(Rejection(failed(Some(failure), "", sheet, range)).into());
            }
            if status.is_none() && !file(index, "result.json").exists() {
                return Err(Rejection(json!({
                    "code":"office_render_timeout",
                    "message":format!("Excel render did not finish in {whole} seconds; no image or region was adopted"),
                    "sheet":sheet,"requested_range":range,"timeout_seconds":whole,
                    "recovery":"A COM call stopped or a dialog waited. Retry with a longer --timeout or a smaller --range; if it stops again, open the workbook once in desktop Excel to clear any prompt (Protected View, recovery, activation).",
                }))
                .into());
            }
            drawn(&file(index, "result.json"), &file(index, "png"), sheet)
        })
        .collect())
}

/// The image the worker drew of a place of `sheet`, and what it says of it.
fn drawn(result: &Path, output: &Path, sheet: &str) -> Result<Rendered> {
    let result = read(result, None)?;
    ensure!(
        result["engine"] == "excel-com" && result["sheet"] == sheet,
        "unexpected renderer result"
    );
    let bytes = fs::read(output)?;
    super::validate_image_asset("assets/render.png", &bytes)?;
    ensure!(
        bytes.len() >= 33 && &bytes[12..16] == b"IHDR",
        "invalid rendered PNG"
    );
    let width = u32::from_be_bytes(bytes[16..20].try_into()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into()?);
    ensure!(
        result["width"] == width && result["height"] == height && width > 1 && height > 1,
        "render dimensions mismatch"
    );
    Ok((bytes, result))
}

/// The rejection for a render the worker reported as failed: the step, the COM
/// error code, the clipboard tries, the tiles for a range over the budget, and
/// how to recover. Without the worker's report, its standard error is the message.
fn failed(failure: Option<Value>, log: &str, sheet: &str, range: Option<&str>) -> Value {
    let Some(mut failure) = failure else {
        return json!({"code":"office_render_failed","message":format!("Excel render failed: {log}"),"sheet":sheet,
            "requested_range":range,"stage":Value::Null,"recovery":recovery(None, None, true)});
    };
    let stage = failure["stage"].as_str().map(str::to_owned);
    let budget = stage.as_deref() == Some("budget");
    // Each code is written after its member, where the list of codes in the
    // reference reads it.
    if budget {
        failure["code"] = json!("render_budget_exceeded");
    } else {
        failure["code"] = json!("office_render_failed");
    }
    let shown = failure["desktop_shown"] != false;
    failure["recovery"] = json!(recovery(
        stage.as_deref(),
        failure["hresult"].as_str(),
        shown
    ));
    failure
}

/// How to recover from a failed step of a render, in which the desktop the
/// screen shows was the render's own when `shown`.
fn recovery(stage: Option<&str>, hresult: Option<&str>, shown: bool) -> &'static str {
    match (stage, hresult) {
        (Some("copy_picture" | "paste"), Some("0x800A03EC")) if !shown => {
            "The Windows session is locked, or its screen is not shown (the sign-in screen, a disconnected remote session), and Excel copies a picture of a range only while it is: unlock the session or reconnect, then export or render again. Without images, do not apply: tell the user why there are none."
        }
        (Some("budget"), _) => {
            "Render each range of `tiles` by itself with --range, each to an image of its own; together they show the whole range at full size. When `tiles` is empty, `tiles_needed` is how many images the range would take (0: one row or column alone is too large): give a narrower range, such as the cells the drawing covers."
        }
        (Some("copy_picture" | "paste"), Some("0x800A03EC")) => {
            "Another program kept the clipboard open through every try: close clipboard history, sync or monitoring tools, then retry."
        }
        (Some("paste"), None) => {
            "Another program copied to the clipboard before the range was pasted; copy nothing while a render runs, then retry."
        }
        (Some("clipboard_lock"), _) => {
            "Another ARP render holds the clipboard; retry after it finishes."
        }
        (Some("launch"), _) => {
            "Desktop Excel did not start: check that it is installed and licensed, that no Excel dialog (activation, safe mode, recovery) is waiting, and that the session is an interactive desktop."
        }
        (Some("open"), _) => {
            "Excel did not open the workbook: a blocked or protected file (Protected View, File Block settings, a password) or a damaged file. Open it once in desktop Excel to see why."
        }
        (Some("sheet"), _) => {
            "The sheet is missing or hidden; render a visible sheet by its exact name."
        }
        (Some("rows"), _) => {
            "The rows could not be drawn alone: a protected sheet keeps its rows from being hidden. Render ranges of the sheet with --range."
        }
        (Some("range"), _) => {
            "The range is not a valid range with visible cells on this sheet; give an A1 range such as A1:H30."
        }
        (Some("export" | "image" | "calibrate"), _) => {
            "Excel did not write a valid PNG; retry, or render a smaller range."
        }
        (Some("source"), _) => {
            "ARP does not open this workbook in Excel, for what `message` says, so it makes no image of it: open the file yourself, or have the user open it, and look at the places there."
        }
        _ => "Retry once; if it fails again, render a smaller range and report the `message`.",
    }
}

/// The bytes of the workbook at `source`, which Excel may open: one with
/// Excel 4.0 macro sheets or data connections is refused, as these can run
/// or refresh on opening whatever is set for VBA and events. Excel finds
/// such parts by the content types and relationships of the package, not by
/// their names, so those are what is read; the usual names are refused too.
pub(super) fn validate_source(source: &Path) -> Result<Vec<u8>> {
    const REFUSED: &str =
        "opening workbooks with Excel 4.0 macros or data connections in Excel is unsupported";
    let original = crate::data::read_original(source)?;
    let mut archive = crate::document_source::office_archive(&original)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.to_ascii_lowercase();
        ensure!(
            !name.starts_with("xl/macrosheets/") && name != "xl/connections.xml",
            REFUSED
        );
        let marks: &[&str] = if name == "[content_types].xml" {
            &[
                "ms-excel.macrosheet",
                "ms-excel.intlmacrosheet",
                "spreadsheetml.connections+xml",
            ]
        } else if name.ends_with(".rels") {
            &[
                "relationships/xlmacrosheet",
                "relationships/xlintlmacrosheet",
                "relationships/connections",
            ]
        } else {
            continue;
        };
        ensure!(
            entry.size() <= 16 * 1024 * 1024,
            "Office part exceeds size budget"
        );
        let text = crate::document_source::read_entry(&mut entry)?;
        let text = String::from_utf8_lossy(&text).to_ascii_lowercase();
        ensure!(!marks.iter().any(|mark| text.contains(mark)), REFUSED);
    }
    Ok(original)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_render_says_its_step_code_and_how_to_recover() {
        let reported = json!({"stage":"copy_picture","hresult":"0x800A03EC","attempts":5,"message":"m","sheet":"S","requested_range":"A1:B2"});
        let rejection = failed(Some(reported), "", "S", Some("A1:B2"));
        assert_eq!(rejection["code"], "office_render_failed");
        assert_eq!(rejection["attempts"], 5);
        assert!(
            rejection["recovery"]
                .as_str()
                .unwrap()
                .contains("clipboard")
        );

        // The same failure while the desktop is not shown is the locked session.
        let locked = json!({"stage":"copy_picture","hresult":"0x800A03EC","attempts":5,"desktop_shown":false,"message":"m","sheet":"S"});
        let recovery = failed(Some(locked), "", "S", None)["recovery"].clone();
        let recovery = recovery.as_str().unwrap();
        assert!(recovery.contains("locked") && !recovery.contains("clipboard"));

        let over = json!({"stage":"budget","tiles":["A1:M40","N1:Z40"],"range":"A1:Z40"});
        let rejection = failed(Some(over), "", "S", None);
        assert_eq!(rejection["code"], "render_budget_exceeded");
        assert_eq!(rejection["tiles"], json!(["A1:M40", "N1:Z40"]));
        assert!(rejection["recovery"].as_str().unwrap().contains("tiles"));

        // A worker that died before reporting leaves its standard error as the message.
        let rejection = failed(None, "Excel render failed: no request", "S", None);
        assert_eq!(rejection["code"], "office_render_failed");
        assert!(
            rejection["message"]
                .as_str()
                .unwrap()
                .contains("no request")
        );
        assert_eq!(rejection["stage"], Value::Null);
    }

    /// A workbook ARP does not open in Excel is refused before Excel is
    /// asked, and the refusal says so and what to do.
    #[cfg(windows)]
    #[test]
    fn a_workbook_not_opened_in_excel_is_refused_with_the_way_out() {
        let temp = tempfile::tempdir().unwrap();
        let book = temp.path().join("b.xlsx");
        let mut zip = zip::ZipWriter::new(fs::File::create(&book).unwrap());
        zip.start_file(
            "xl/connections.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.finish().unwrap();
        let place = SheetPlace {
            sheet: "S",
            range: None,
            rows: None,
            heading: &[],
            widen: false,
        };
        let error = render(&book, &place, 1, false).unwrap_err();
        let payload = crate::data::rejection(&error).unwrap();
        assert_eq!(payload["code"], "office_render_failed");
        assert_eq!(payload["stage"], "source");
        let recovery = payload["recovery"].as_str().unwrap();
        assert!(recovery.contains("open the file yourself"), "{recovery}");
    }

    #[test]
    fn macro_sheets_and_connections_are_refused_whatever_their_parts_are_named() {
        use std::io::Write;
        let package = |types: &str, relationships: &str| {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (name, content) in [
                (
                    "[Content_Types].xml",
                    format!(
                        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/>{types}</Types>"#
                    ),
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    format!(
                        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relationships}</Relationships>"#
                    ),
                ),
                ("xl/workbook.xml", "<workbook/>".to_owned()),
                ("xl/m/s1.xml", "<xm:macrosheet/>".to_owned()),
                ("xl/c.xml", "<connections/>".to_owned()),
            ] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(content.as_bytes()).unwrap();
            }
            let temp = tempfile::NamedTempFile::new().unwrap();
            fs::write(temp.path(), zip.finish().unwrap().into_inner()).unwrap();
            temp
        };
        let sheet = r#"<Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#;
        assert!(validate_source(package("", sheet).path()).is_ok());
        for (types, relationships) in [
            (
                r#"<Override PartName="/xl/m/s1.xml" ContentType="application/vnd.ms-excel.macrosheet+xml"/>"#,
                sheet,
            ),
            (
                r#"<Override PartName="/xl/m/s1.xml" ContentType="application/vnd.ms-excel.intlmacrosheet+xml"/>"#,
                sheet,
            ),
            (
                r#"<Override PartName="/xl/c.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml"/>"#,
                sheet,
            ),
            (
                "",
                r#"<Relationship Id="r2" Type="http://schemas.microsoft.com/office/2006/relationships/xlMacrosheet" Target="m/s1.xml"/>"#,
            ),
            (
                "",
                r#"<Relationship Id="r2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/connections" Target="c.xml"/>"#,
            ),
        ] {
            let error = validate_source(package(types, relationships).path()).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("Excel 4.0 macros or data connections"),
                "{types}{relationships}: {error}"
            );
        }
    }
}
