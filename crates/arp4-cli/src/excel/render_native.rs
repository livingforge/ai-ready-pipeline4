//! Excel's late-bound COM automation lives in a disposable STA process.
#![cfg(windows)]

use crate::office_com::{
    Apartment, Arg, Handle, call, get, invoke, isolated_application, item, method, prop, put,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::{fs, path::Path, time::Duration};
use windows::{
    Win32::{
        Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0},
        System::{
            Com::{DISPATCH_PROPERTYGET, IDispatch},
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
            },
            Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
        },
    },
    core::{HRESULT, w},
};

#[derive(Deserialize)]
struct Request {
    source: String,
    /// The places drawn, in order, each to its own image, in one Excel.
    places: Vec<Place>,
    /// Where a render that failed before drawing any place describes what
    /// failed, for the parent to report.
    failure: String,
    /// How long to wait for another render to finish with the clipboard.
    lock_wait_seconds: u64,
    /// Whether the formulas are calculated before the range is drawn, as
    /// Excel does opening a workbook whose results ARP left out; otherwise
    /// the results saved in the workbook are drawn.
    #[serde(default)]
    recalculate: bool,
}

/// A range of a sheet drawn to an image, and where what was drawn, or what
/// failed, is written. With `rows`, only those rows and the table's heading
/// above them are drawn, the rows between them hidden; `range` then names
/// the columns drawn at least.
#[derive(Deserialize)]
struct Place {
    sheet: String,
    range: Option<String>,
    rows: Option<Vec<u32>>,
    /// Grow the range to what a reader sees of it (`SheetPlace::widen`).
    widen: bool,
    output: String,
    result: String,
    failure: String,
}

/// The rows of a sheet a place of rows draws, its others hidden for it, and
/// the rows that were shown before, which are shown again after it.
struct Shown {
    cells: IDispatch,
    range: String,
    rows: Vec<u32>,
    heading: Vec<u32>,
    band: IDispatch,
    visible: Vec<IDispatch>,
}

/// The columns from A a place of rows draws when the sheet's cells go
/// further right, unless its range asks for more.
const ROW_COLUMNS: i32 = 30;

/// The most rows of a heading drawn above the rows of a place.
const HEADING_ROWS: u32 = 3;

struct RenderMutex(Handle);
impl RenderMutex {
    /// Takes the clipboard from other renders of this session, waiting up to
    /// `seconds` for one to finish. A render whose worker was killed leaves the
    /// mutex abandoned, which is taken as free.
    fn lock(seconds: u64) -> Result<Self> {
        let handle = Handle(unsafe { CreateMutexW(None, false, w!("Local\\ARP4ExcelRender"))? });
        let millis = u32::try_from(seconds.saturating_mul(1000)).unwrap_or(u32::MAX - 1);
        let state = unsafe { WaitForSingleObject(handle.0, millis) };
        ensure!(
            state == WAIT_OBJECT_0 || state == WAIT_ABANDONED,
            "Another Excel render used the clipboard for {seconds} seconds; retry after it finishes."
        );
        Ok(Self(handle))
    }
}
impl Drop for RenderMutex {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0.0);
        }
    }
}

/// The step of a render that failed, kept in the error so that the parent can
/// say what failed and how to recover: source, clipboard_lock, launch, open,
/// sheet, range, rows, calibrate, budget, prepare, copy_picture, paste, export or image.
#[derive(Debug, Clone, Copy)]
struct Stage(&'static str);
impl std::fmt::Display for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Excel render step {}", self.0)
    }
}

/// How many times a clipboard call was tried before it failed.
#[derive(Debug, Clone, Copy)]
struct Attempts(u32);
impl std::fmt::Display for Attempts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "tried {} times", self.0)
    }
}

/// A range larger than one image may be, with the cell ranges that each fit:
/// rendered one by one, they show all of it at full size.
#[derive(Debug)]
struct OverBudget {
    range: String,
    width: f64,
    height: f64,
    plan: Tiles,
}

/// How a range over the budget splits into images.
#[derive(Debug, PartialEq)]
enum Tiles {
    /// The cell ranges, row by row, that each render within the budget.
    Fit(Vec<String>),
    /// About this many images: more than [`MAX_TILES`], so none are listed.
    TooMany(usize),
    /// A single row or column is larger than one image may be.
    TooLarge,
}

/// The most tiles a range over the budget is split into; a larger range is
/// narrowed first, to the cells a drawing actually covers.
const MAX_TILES: usize = 100;
impl std::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Range {} exceeds the render budget ({:.0}x{:.0} px; at most {MAX_SIDE} px a side and {MAX_PIXELS} pixels); ",
            self.range, self.width, self.height
        )?;
        match &self.plan {
            Tiles::Fit(tiles) => write!(f, "render it as {} tiles", tiles.len()),
            Tiles::TooMany(count) => write!(
                f,
                "it would take about {count} images; give a narrower range"
            ),
            Tiles::TooLarge => write!(f, "a single row or column is larger than the budget"),
        }
    }
}
impl std::error::Error for OverBudget {}

/// The most pixels a rendered image may have on a side and in all.
const MAX_SIDE: f64 = 8192.0;
const MAX_PIXELS: f64 = 32_000_000.0;
/// A tile is planned this much under the budget, for Excel's rounding.
const TILE_MARGIN: f64 = 0.95;
/// The side, in points, of the empty chart exported to measure pixels per point.
const PROBE_POINTS: f64 = 144.0;

/// Whether a range of `width` x `height` points renders within the budget at
/// `ratio` pixels per point.
fn within_budget(width: f64, height: f64, ratio: f64) -> bool {
    let (w, h) = (width * ratio, height * ratio);
    w <= MAX_SIDE && h <= MAX_SIDE && w * h <= MAX_PIXELS
}

/// The pixels Excel's PNG export gives a point on this machine: 4/3 at 100 %
/// display scaling and more above it. An empty chart is exported and measured,
/// so that the budget and the tiles hold for the image Excel actually writes.
fn pixels_per_point(scratch: &IDispatch, probe: &Path) -> Result<f64> {
    let scratch_sheet = item(&prop(scratch, "Worksheets")?, Arg::Int(1))?;
    let chart_object = method(
        &method(&scratch_sheet, "ChartObjects", vec![])?,
        "Add",
        vec![
            Arg::Int(0),
            Arg::Int(0),
            Arg::Float(PROBE_POINTS),
            Arg::Float(PROBE_POINTS),
        ],
    )?;
    let exported = call(
        &prop(&chart_object, "Chart")?,
        "Export",
        vec![
            Arg::Text(&probe.to_string_lossy()),
            Arg::Text("PNG"),
            Arg::Bool(false),
        ],
    )?
    .boolean()?;
    let _ = call(&chart_object, "Delete", vec![]);
    ensure!(exported, "Excel did not export the measuring chart.");
    let bytes = fs::read(probe)?;
    let _ = fs::remove_file(probe);
    ensure!(
        bytes.len() >= 24 && &bytes[12..16] == b"IHDR",
        "Invalid measuring image"
    );
    let ratio = f64::from(u32::from_be_bytes(bytes[16..20].try_into()?)) / PROBE_POINTS;
    ensure!(
        (0.5..=8.0).contains(&ratio),
        "Unexpected export scale {ratio:.2} px/pt"
    );
    Ok(ratio)
}

/// Splits `first..=last` into consecutive groups whose extent is at most
/// `limit`, each as large as fits: `extent(from, to)` measures a group, and
/// growing a group never shrinks it, so the end of each is found by halving.
/// None when a single row or column is larger than `limit`.
fn spans(
    first: i32,
    last: i32,
    limit: f64,
    extent: &mut impl FnMut(i32, i32) -> Result<f64>,
) -> Result<Option<Vec<(i32, i32)>>> {
    let mut groups = Vec::new();
    let mut start = first;
    while start <= last {
        if extent(start, start)? > limit {
            return Ok(None);
        }
        let (mut low, mut high) = (start, last);
        while low < high {
            let middle = low + (high - low + 1) / 2;
            if extent(start, middle)? <= limit {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        groups.push((start, low));
        start = low + 1;
    }
    Ok(Some(groups))
}

/// How the range splits into images that each render within the budget.
/// `width(c1, c2)` and `height(r1, r2)` are the points a span of columns or
/// rows takes. A range that would need more than [`MAX_TILES`] images is only
/// counted, from its whole height, before its rows are planned.
fn plan_tiles(
    (column, row, last_column, last_row): (i32, i32, i32, i32),
    ratio: f64,
    mut width: impl FnMut(i32, i32) -> Result<f64>,
    mut height: impl FnMut(i32, i32) -> Result<f64>,
) -> Result<Tiles> {
    let side = MAX_SIDE / ratio * TILE_MARGIN;
    let total = width(column, last_column)?;
    if (total / side).ceil() as usize > MAX_TILES {
        return Ok(Tiles::TooMany((total / side).ceil() as usize));
    }
    let Some(columns) = spans(column, last_column, side, &mut width)? else {
        return Ok(Tiles::TooLarge);
    };
    let mut widest: f64 = 1.0;
    for &(from, to) in &columns {
        widest = widest.max(width(from, to)?);
    }
    // The widest tile leaves the least height under the pixel budget.
    let area = MAX_PIXELS / (ratio * ratio);
    let tall = side.min(area / widest * TILE_MARGIN);
    let estimate = columns.len() * (height(row, last_row)? / tall).ceil() as usize;
    if estimate > MAX_TILES {
        return Ok(Tiles::TooMany(estimate));
    }
    let Some(rows) = spans(row, last_row, tall, &mut height)? else {
        return Ok(Tiles::TooLarge);
    };
    let mut tiles = Vec::new();
    for &(top, bottom) in &rows {
        for &(left, right) in &columns {
            let (first, last) = (address(left, top), address(right, bottom));
            tiles.push(if first == last {
                first
            } else {
                format!("{first}:{last}")
            });
        }
    }
    Ok(Tiles::Fit(tiles))
}

/// What a failed render reports to the parent: the step, the COM error code,
/// the clipboard tries and, for a range over the budget, the tiles.
fn describe(error: &anyhow::Error, place: &Place) -> serde_json::Value {
    let mut failure = json!({
        "stage": error.downcast_ref::<Stage>().map(|stage| stage.0),
        "message": format!("{error:#}"),
        "sheet": place.sheet,
        "requested_range": place.range,
    });
    if let Some(com) = error.downcast_ref::<windows::core::Error>() {
        failure["hresult"] = json!(format!("0x{:08X}", com.code().0 as u32));
    }
    // Excel fails to copy a picture of a range as it does while the clipboard
    // is held when the desktop is not shown: the screen tells the two apart.
    if excel_call_failed(error) && !desktop_shown() {
        failure["desktop_shown"] = json!(false);
    }
    if let Some(attempts) = error.downcast_ref::<Attempts>() {
        failure["attempts"] = json!(attempts.0);
    }
    if let Some(over) = error.downcast_ref::<OverBudget>() {
        failure["range"] = json!(over.range);
        failure["width"] = json!(over.width.round());
        failure["height"] = json!(over.height.round());
        let (tiles, needed) = match &over.plan {
            Tiles::Fit(tiles) => (tiles.clone(), tiles.len()),
            Tiles::TooMany(count) => (Vec::new(), *count),
            Tiles::TooLarge => (Vec::new(), 0),
        };
        failure["tiles"] = json!(tiles);
        failure["tiles_needed"] = json!(needed);
    }
    failure
}

/// The error Excel gives for a failed call, which is also what a clipboard
/// call gives while another program has the clipboard open.
const EXCEL_CALL_FAILED: HRESULT = HRESULT(0x800A_03EC_u32 as i32);

/// How many times a clipboard call is tried, waiting longer after each try.
const CLIPBOARD_ATTEMPTS: u32 = 5;

/// Runs a clipboard call of Excel, trying it again while it fails as it does
/// when another program has the clipboard open: clipboard viewers, history and
/// sync read it right after it changes. A call failing that way for another
/// reason fails after the last try.
fn on_clipboard<T>(mut call: impl FnMut() -> Result<T>) -> Result<T> {
    let mut attempt = 1;
    loop {
        match call() {
            Err(error) if attempt < CLIPBOARD_ATTEMPTS && excel_call_failed(&error) => {
                std::thread::sleep(Duration::from_millis(100 * u64::from(attempt)));
                attempt += 1;
            }
            Err(error) => return Err(error.context(Attempts(attempt))),
            outcome => return outcome,
        }
    }
}

/// Empties the clipboard, trying again while another program has it open;
/// what cannot be emptied is left.
fn clear_clipboard() {
    for attempt in 1..=CLIPBOARD_ATTEMPTS {
        if unsafe { OpenClipboard(None) }.is_ok() {
            unsafe {
                let _ = EmptyClipboard();
                let _ = CloseClipboard();
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(20 * u64::from(attempt)));
    }
}

/// Whether the desktop the screen shows is the one this process draws on: not
/// while the session is locked, the sign-in or Ctrl+Alt+Del screen is shown or
/// the session is disconnected, when Excel cannot copy a picture of a range.
fn desktop_shown() -> bool {
    use windows::Win32::{
        Foundation::HANDLE,
        System::{
            StationsAndDesktops::{
                CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetThreadDesktop,
                GetUserObjectInformationW, HDESK, OpenInputDesktop, UOI_NAME,
            },
            Threading::GetCurrentThreadId,
        },
    };
    fn name(desktop: HDESK) -> Option<String> {
        let mut name = [0u16; 256];
        unsafe {
            GetUserObjectInformationW(
                HANDLE(desktop.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                std::mem::size_of_val(&name) as u32,
                None,
            )
        }
        .ok()?;
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        Some(String::from_utf16_lossy(&name[..end]))
    }
    // The secure desktop of a locked session is not opened by its user.
    let Ok(input) =
        (unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) })
    else {
        return false;
    };
    let shown = name(input);
    unsafe {
        let _ = CloseDesktop(input);
    }
    // The desktop of a thread is not closed by who asks for it.
    let own = unsafe { GetThreadDesktop(GetCurrentThreadId()) }
        .ok()
        .and_then(name);
    shown.is_some() && shown == own
}

fn excel_call_failed(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|error| error.code() == EXCEL_CALL_FAILED)
}

fn address(mut column: i32, row: i32) -> String {
    let mut letters = String::new();
    while column > 0 {
        letters.insert(0, (b'A' + ((column - 1) % 26) as u8) as char);
        column = (column - 1) / 26;
    }
    format!("{letters}{row}")
}

fn png_dimensions(path: &Path) -> Result<(u32, u32)> {
    let bytes = fs::read(path)?;
    ensure!(
        bytes.len() >= 24
            && bytes[..8] == [137, 80, 78, 71, 13, 10, 26, 10]
            && &bytes[12..16] == b"IHDR",
        "Invalid rendered image"
    );
    let width = u32::from_be_bytes(bytes[16..20].try_into()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into()?);
    ensure!(
        width > 1
            && height > 1
            && width <= 8192
            && height <= 8192
            && u64::from(width) * u64::from(height) <= 32_000_000,
        "Invalid or oversized rendered image"
    );
    Ok((width, height))
}

pub fn worker(request_path: &Path) -> Result<()> {
    let request: Request = serde_json::from_slice(&fs::read(request_path)?)?;
    let first = request.places.first().context("no place to render")?;
    let outcome = render_request(&request);
    if let Err(error) = &outcome {
        fs::write(
            &request.failure,
            serde_json::to_vec(&describe(error, first))?,
        )?;
    }
    outcome
}

/// Draws every place of `request` in one Excel. A place that fails is
/// described in its own failure file and the next is drawn; once a place
/// fails because the desktop is not shown, the places after it fail the same
/// without being tried. What fails before any place is drawn fails them all.
fn render_request(request: &Request) -> Result<()> {
    super::render::validate_source(Path::new(&request.source)).context(Stage("source"))?;
    let _mutex = RenderMutex::lock(request.lock_wait_seconds).context(Stage("clipboard_lock"))?;
    let _apartment = Apartment::new().context(Stage("launch"))?;
    let (excel, job) =
        isolated_application("Excel.Application", "excel.exe").context(Stage("launch"))?;
    let outcome = render_with_excel(&excel, request);
    // Drop the job after a best-effort graceful close; a stuck COM call is handled by
    // the parent killing this worker, which closes the job handle and its Excel.
    let _ = call(&excel, "Quit", vec![]);
    drop(job);
    outcome
}

fn render_with_excel(excel: &IDispatch, request: &Request) -> Result<()> {
    let (scratch, source) = open_quietly(excel, &request.source).context(Stage("open"))?;
    let outcome = (|| -> Result<()> {
        if request.recalculate {
            call(excel, "CalculateFull", vec![]).context(Stage("open"))?;
        }
        let mut ratio = None;
        let mut hidden: Option<serde_json::Value> = None;
        for place in &request.places {
            if let Some(failure) = &hidden {
                fs::write(&place.failure, serde_json::to_vec(failure)?)?;
                continue;
            }
            if let Err(error) = render_range(excel, &scratch, &source, place, &mut ratio) {
                let failure = describe(&error, place);
                if failure["desktop_shown"] == false {
                    hidden = Some(failure.clone());
                }
                fs::write(&place.failure, serde_json::to_vec(&failure)?)?;
            }
        }
        Ok(())
    })();
    let _ = call(&source, "Close", vec![Arg::Bool(false)]);
    let _ = call(&scratch, "Close", vec![Arg::Bool(false)]);
    outcome
}

/// Opens the workbook at `path` read-only in `excel` with alerts, events,
/// macros, link updates and calculation off, beside a new scratch workbook
/// that holds the calculation setting: (scratch, workbook).
fn open_quietly(excel: &IDispatch, path: &str) -> Result<(IDispatch, IDispatch)> {
    put(excel, "Visible", Arg::Bool(false))?;
    put(excel, "DisplayAlerts", Arg::Bool(false))?;
    put(excel, "EnableEvents", Arg::Bool(false))?;
    put(excel, "AskToUpdateLinks", Arg::Bool(false))?;
    put(excel, "CopyObjectsWithCells", Arg::Bool(true))?;
    put(excel, "AutomationSecurity", Arg::Int(3))?;
    let workbooks = prop(excel, "Workbooks")?;
    let scratch = method(&workbooks, "Add", vec![])?;
    put(excel, "Calculation", Arg::Int(-4135))?;
    let source = method(
        &workbooks,
        "Open",
        vec![
            Arg::Text(path),
            Arg::Int(0),
            Arg::Bool(true),
            Arg::Missing,
            Arg::Text(""),
            Arg::Text(""),
            Arg::Bool(true),
            Arg::Missing,
            Arg::Missing,
            Arg::Bool(false),
            Arg::Bool(false),
            Arg::Missing,
            Arg::Bool(false),
        ],
    )?;
    Ok((scratch, source))
}

#[derive(Deserialize)]
struct CalculationRequest {
    source: String,
    output: String,
    result: String,
}

/// Calculates every formula of a workbook as Excel does opening it, and
/// saves the calculated copy for its results to be read.
pub fn calculation_worker(request_path: &Path) -> Result<()> {
    let request: CalculationRequest = serde_json::from_slice(&fs::read(request_path)?)?;
    super::render::validate_source(Path::new(&request.source))?;
    let _apartment = Apartment::new()?;
    let (excel, job) = isolated_application("Excel.Application", "excel.exe")?;
    let outcome = calculate_with_excel(&excel, &request);
    let _ = call(&excel, "Quit", vec![]);
    drop(job);
    outcome
}

fn calculate_with_excel(excel: &IDispatch, request: &CalculationRequest) -> Result<()> {
    let (scratch, source) = open_quietly(excel, &request.source)?;
    let saved = call(excel, "CalculateFull", vec![])
        .and_then(|_| call(&source, "SaveCopyAs", vec![Arg::Text(&request.output)]));
    let _ = call(&source, "Close", vec![Arg::Bool(false)]);
    let _ = call(&scratch, "Close", vec![Arg::Bool(false)]);
    saved?;
    let version = get(excel, "Version")?.string()?;
    fs::write(
        &request.result,
        serde_json::to_vec(&json!({"engine":"excel-com","version":version}))?,
    )?;
    Ok(())
}

fn render_range(
    excel: &IDispatch,
    scratch: &IDispatch,
    source: &IDispatch,
    place: &Place,
    measured: &mut Option<f64>,
) -> Result<()> {
    let sheet = (|| -> Result<IDispatch> {
        let sheet = item(&prop(source, "Worksheets")?, Arg::Text(&place.sheet))?;
        ensure!(
            get(&sheet, "Visible")?.int()? == -1,
            "The requested sheet is hidden. Render a visible sheet; hidden state is not changed."
        );
        call(&sheet, "Activate", vec![])?;
        Ok(sheet)
    })()
    .context(Stage("sheet"))?;
    if let Some(rows) = &place.rows {
        let shown = show_rows(excel, &sheet, place, rows).context(Stage("rows"))?;
        let outcome = draw(
            excel,
            scratch,
            &sheet,
            &shown.cells,
            place,
            measured,
            Some(&shown),
        );
        // The places after this one draw the sheet as it was.
        let _ = put(&shown.band, "Hidden", Arg::Bool(true));
        for band in &shown.visible {
            let _ = put(band, "Hidden", Arg::Bool(false));
        }
        return outcome;
    }
    let cells = match &place.range {
        Some(range) if !range.is_empty() => invoke(
            &sheet,
            "Range",
            DISPATCH_PROPERTYGET,
            vec![Arg::Text(range)],
        )
        .and_then(|cells| cells.dispatch())
        .context(Stage("range"))?,
        _ => prop(&sheet, "UsedRange").context(Stage("range"))?,
    };
    let cells = if place.widen {
        let whole = !matches!(&place.range, Some(range) if !range.is_empty());
        widened(&sheet, scratch, &cells, whole).context(Stage("range"))?
    } else {
        cells
    };
    draw(excel, scratch, &sheet, &cells, place, measured, None)
}

/// The columns right of a cell a range grows by at most to show the text the
/// cell spills over them.
const SPILL_COLUMNS: i32 = 60;

/// The most rows of a range whose cells are measured for the text they spill.
const SPILLED_ROWS: i32 = 500;

/// The most rows and columns of a range that is grown: one larger is past
/// what a render draws legibly, and its edges are too long to read.
const WIDENED_ROWS: i32 = 5000;
const WIDENED_COLUMNS: i32 = 500;

/// `cells` grown to what a reader sees of them on `sheet`: no merged area cut
/// at its edges, the text its cells spill to the right whole, and every shape
/// or picture that touches it whole; with `whole`, every shape and picture of
/// the sheet, which its used range leaves out. The range a value change is
/// drawn in otherwise cuts a merged cell or a line of text in two, and the
/// used range of a sheet leaves out a picture below its last cell.
fn widened(
    sheet: &IDispatch,
    scratch: &IDispatch,
    cells: &IDispatch,
    whole: bool,
) -> Result<IDispatch> {
    let (mut left, mut top, mut right, mut bottom) = bounds(cells)?;
    if bottom - top >= WIDENED_ROWS || right - left >= WIDENED_COLUMNS {
        return Ok(cells.clone());
    }
    let shapes = shape_bounds(sheet);
    // A merged area or a shape taken in can reach another, so the range
    // grows until it takes in nothing more.
    for _ in 0..4 {
        let before = (left, top, right, bottom);
        for &(first_column, first_row, last_column, last_row) in &shapes {
            let touches = first_column <= right
                && last_column >= left
                && first_row <= bottom
                && last_row >= top;
            if whole || touches {
                left = left.min(first_column);
                top = top.min(first_row);
                right = right.max(last_column);
                bottom = bottom.max(last_row);
            }
        }
        for (first_column, first_row, last_column, last_row) in
            merged_at_edges(sheet, (left, top, right, bottom))?
        {
            left = left.min(first_column);
            top = top.min(first_row);
            right = right.max(last_column);
            bottom = bottom.max(last_row);
        }
        if bottom - top < SPILLED_ROWS {
            right = right.max(spilled_right(sheet, scratch, (left, top, right, bottom))?);
        }
        if (left, top, right, bottom) == before {
            break;
        }
    }
    range_of(
        sheet,
        &format!("{}:{}", address(left, top), address(right, bottom)),
    )
}

/// The first and last column and row of each shape and picture shown on
/// `sheet`; notes, which Excel keeps among the shapes, are left out.
fn shape_bounds(sheet: &IDispatch) -> Vec<(i32, i32, i32, i32)> {
    let shape = |shapes: &IDispatch, index: i32| -> Result<Option<(i32, i32, i32, i32)>> {
        // Shapes takes Item as a method, not as the property Item of most
        // collections.
        let shape = method(shapes, "Item", vec![Arg::Int(index)])?;
        // 4 is msoComment; a shape hidden is not drawn.
        if get(&shape, "Type")?.int()? == 4 || get(&shape, "Visible")?.int()? == 0 {
            return Ok(None);
        }
        let first = prop(&shape, "TopLeftCell")?;
        let last = prop(&shape, "BottomRightCell")?;
        Ok(Some((
            get(&first, "Column")?.int()?,
            get(&first, "Row")?.int()?,
            get(&last, "Column")?.int()?,
            get(&last, "Row")?.int()?,
        )))
    };
    let Ok(shapes) = prop(sheet, "Shapes") else {
        return vec![];
    };
    let count = get(&shapes, "Count")
        .and_then(|count| count.int())
        .unwrap_or(0);
    (1..=count)
        .filter_map(|index| shape(&shapes, index).ok().flatten())
        .collect()
}

/// The merged areas that the edges of the range `(left, top, right, bottom)`
/// of `sheet` cut, as first and last column and row.
fn merged_at_edges(
    sheet: &IDispatch,
    (left, top, right, bottom): (i32, i32, i32, i32),
) -> Result<Vec<(i32, i32, i32, i32)>> {
    let mut areas = vec![];
    let edges = [
        (left, top, right, top),
        (left, bottom, right, bottom),
        (left, top, left, bottom),
        (right, top, right, bottom),
    ];
    for (first_column, first_row, last_column, last_row) in edges {
        let edge = range_of(
            sheet,
            &format!(
                "{}:{}",
                address(first_column, first_row),
                address(last_column, last_row)
            ),
        )?;
        // False when no cell of the edge is merged; true, or null when some
        // are, otherwise.
        if get(&edge, "MergeCells")?.boolean().ok() == Some(false) {
            continue;
        }
        for row in first_row..=last_row {
            for column in first_column..=last_column {
                let cell = cell_at(sheet, row, column)?;
                if get(&cell, "MergeCells")?.boolean()? {
                    let area = bounds(&prop(&cell, "MergeArea")?)?;
                    if area.0 < left || area.1 < top || area.2 > right || area.3 > bottom {
                        areas.push(area);
                    }
                }
            }
        }
    }
    Ok(areas)
}

fn cell_at(sheet: &IDispatch, row: i32, column: i32) -> Result<IDispatch> {
    invoke(
        sheet,
        "Cells",
        DISPATCH_PROPERTYGET,
        vec![Arg::Int(row), Arg::Int(column)],
    )?
    .dispatch()
}

/// Whether `cell` holds a value or a formula.
fn filled(cell: &IDispatch) -> Result<bool> {
    Ok(!get(cell, "Formula")?
        .string()
        .unwrap_or_default()
        .is_empty())
}

/// The last column the text of the range `(left, top, right, bottom)` of
/// `sheet` reaches: the last text of each row, left aligned and neither
/// wrapped, shrunk nor merged, spills over the empty cells right of it as
/// far as it is wide, which Excel measures fitting a column of `scratch` to
/// a copy of the cell.
fn spilled_right(
    sheet: &IDispatch,
    scratch: &IDispatch,
    (left, top, right, bottom): (i32, i32, i32, i32),
) -> Result<i32> {
    let probe = cell_at(&item(&prop(scratch, "Worksheets")?, Arg::Int(1))?, 1, 1)?;
    let mut reach = right;
    for row in top..=bottom {
        let mut cell = cell_at(sheet, row, right)?;
        if !filled(&cell)? {
            // xlToLeft: the nearest filled cell left of it, or column A.
            cell = invoke(&cell, "End", DISPATCH_PROPERTYGET, vec![Arg::Int(-4159)])?.dispatch()?;
            if get(&cell, "Column")?.int()? < left || !filled(&cell)? {
                continue;
            }
        }
        let text = get(&cell, "Value2")?.string().is_ok();
        // 1 is xlGeneral and -4131 xlLeft: the alignments whose text runs on
        // to the right.
        let alignment = get(&cell, "HorizontalAlignment")?.int().unwrap_or(1);
        if !text
            || !matches!(alignment, 1 | -4131)
            || get(&cell, "MergeCells")?.boolean().unwrap_or(true)
            || get(&cell, "WrapText")?.boolean().unwrap_or(true)
            || get(&cell, "ShrinkToFit")?.boolean().unwrap_or(true)
        {
            continue;
        }
        call(&cell, "Copy", vec![Arg::Object(&probe)])?;
        call(&prop(&probe, "EntireColumn")?, "AutoFit", vec![])?;
        let width = get(&probe, "Width")?.float()?;
        call(&probe, "Clear", vec![])?;
        let ends = get(&cell, "Left")?.float()? + width;
        let mut column = get(&cell, "Column")?.int()?;
        let last = (column + SPILL_COLUMNS).min(16384);
        let mut edge = get(&cell, "Left")?.float()? + get(&cell, "Width")?.float()?;
        while edge < ends && column < last {
            column += 1;
            let beside = cell_at(sheet, row, column)?;
            if filled(&beside)? {
                break;
            }
            reach = reach.max(column);
            edge += get(&beside, "Width")?.float()?;
        }
    }
    Ok(reach)
}

/// The first and last column and row of `cells`.
fn bounds(cells: &IDispatch) -> Result<(i32, i32, i32, i32)> {
    let column = get(cells, "Column")?.int()?;
    let row = get(cells, "Row")?.int()?;
    let last_column = column + get(&prop(cells, "Columns")?, "Count")?.int()? - 1;
    let last_row = row + get(&prop(cells, "Rows")?, "Count")?.int()? - 1;
    Ok((column, row, last_column, last_row))
}

fn range_of(sheet: &IDispatch, address: &str) -> Result<IDispatch> {
    invoke(
        sheet,
        "Range",
        DISPATCH_PROPERTYGET,
        vec![Arg::Text(address)],
    )?
    .dispatch()
}

/// Hides the rows of `sheet` between the `changed` rows of `place`, keeping
/// them and the heading of their table above them shown: the cells to draw,
/// from column A to the right of the sheet's cells or of the place's range.
fn show_rows(
    excel: &IDispatch,
    sheet: &IDispatch,
    place: &Place,
    changed: &[u32],
) -> Result<Shown> {
    let mut changed = changed.to_vec();
    changed.sort_unstable();
    changed.dedup();
    let first = *changed.first().context("no row to draw")?;
    ensure!(
        *changed.last().unwrap() <= 1_048_576 && first >= 1,
        "a row to draw is outside the sheet"
    );
    ensure!(
        !get(sheet, "ProtectContents")?.boolean()?,
        "The sheet is protected, so the rows between the changed rows cannot be hidden to draw them alone; render ranges of the sheet with --range."
    );
    let heading: Vec<u32> = heading_rows(excel, sheet, first)
        .into_iter()
        .filter(|row| *row < first)
        .collect();
    let mut rows: Vec<u32> = heading.iter().chain(&changed).copied().collect();
    rows.sort_unstable();
    rows.dedup();
    let (top, bottom) = (rows[0], *rows.last().unwrap());
    let (_, _, used_right, _) = bounds(&prop(sheet, "UsedRange")?)?;
    let asked = match &place.range {
        Some(range) if !range.is_empty() => bounds(&range_of(sheet, range)?)?.2,
        _ => 1,
    };
    let right = asked.max(used_right.min(ROW_COLUMNS));
    let band = prop(&range_of(sheet, &format!("{top}:{bottom}"))?, "EntireRow")?;
    // The rows shown now, as bands, to show again after drawing.
    let visible = if top == bottom {
        if get(&band, "Hidden")?.boolean()? {
            vec![]
        } else {
            vec![band.clone()]
        }
    } else {
        match method(
            &range_of(sheet, &format!("A{top}:A{bottom}"))?,
            "SpecialCells",
            vec![Arg::Int(12)],
        ) {
            Ok(cells) => {
                let areas = prop(&cells, "Areas")?;
                let count = get(&areas, "Count")?.int()?;
                (1..=count)
                    .map(|index| prop(&item(&areas, Arg::Int(index))?, "EntireRow"))
                    .collect::<Result<_>>()?
            }
            // No row of them is shown.
            Err(_) => vec![],
        }
    };
    put(&band, "Hidden", Arg::Bool(true))?;
    for runs in row_runs(&rows) {
        put(
            &prop(&range_of(sheet, &runs)?, "EntireRow")?,
            "Hidden",
            Arg::Bool(false),
        )?;
    }
    let range = format!(
        "{}:{}",
        address(1, top as i32),
        address(right, bottom as i32)
    );
    Ok(Shown {
        cells: range_of(sheet, &range)?,
        range,
        rows,
        heading,
        band,
        visible,
    })
}

/// The rows of the heading of the table holding `row`: the header of the
/// Excel table holding it, the row of the sheet's filter, the rows its panes
/// freeze, or the first row of its cells, whichever the sheet has first.
fn heading_rows(excel: &IDispatch, sheet: &IDispatch, row: u32) -> Vec<u32> {
    let table = || -> Result<Option<u32>> {
        let tables = prop(sheet, "ListObjects")?;
        for index in 1..=get(&tables, "Count")?.int()? {
            let table = item(&tables, Arg::Int(index))?;
            let (_, top, _, bottom) = bounds(&prop(&table, "Range")?)?;
            if (top as u32..=bottom as u32).contains(&row)
                && get(&table, "ShowHeaders")?.boolean()?
            {
                return Ok(Some(
                    get(&prop(&table, "HeaderRowRange")?, "Row")?.int()? as u32
                ));
            }
        }
        Ok(None)
    };
    let filter = || -> Result<Option<u32>> {
        if !get(sheet, "AutoFilterMode")?.boolean()? {
            return Ok(None);
        }
        Ok(Some(
            get(&prop(&prop(sheet, "AutoFilter")?, "Range")?, "Row")?.int()? as u32,
        ))
    };
    let frozen = || -> Result<Vec<u32>> {
        let window = prop(excel, "ActiveWindow")?;
        let split = get(&window, "SplitRow")?.int()?;
        if !get(&window, "FreezePanes")?.boolean()? || split <= 0 {
            return Ok(vec![]);
        }
        let top = get(&item(&prop(&window, "Panes")?, Arg::Int(1))?, "ScrollRow")?.int()?;
        let last = (top + split - 1) as u32;
        Ok((top as u32..=last)
            .skip((split as u32).saturating_sub(HEADING_ROWS) as usize)
            .collect())
    };
    if let Ok(Some(row)) = table() {
        return vec![row];
    }
    if let Ok(Some(row)) = filter() {
        return vec![row];
    }
    if let Ok(rows) = frozen()
        && !rows.is_empty()
    {
        return rows;
    }
    prop(sheet, "UsedRange")
        .and_then(|used| get(&used, "Row")?.int())
        .map(|row| vec![row as u32])
        .unwrap_or_default()
}

/// The addresses of whole rows, such as "14:14,27:28", that cover `rows` in
/// runs of consecutive rows, each address short enough for Excel's Range.
fn row_runs(rows: &[u32]) -> Vec<String> {
    let mut runs: Vec<(u32, u32)> = vec![];
    for &row in rows {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == row => *last = row,
            _ => runs.push((row, row)),
        }
    }
    let mut addresses: Vec<String> = vec![];
    for (first, last) in runs {
        let run = format!("{first}:{last}");
        match addresses.last_mut() {
            Some(address) if address.len() + 1 + run.len() <= 250 => {
                address.push(',');
                address.push_str(&run);
            }
            _ => addresses.push(run),
        }
    }
    addresses
}

/// Draws `cells` of `sheet`, within the budget, to the image of `place`.
fn draw(
    excel: &IDispatch,
    scratch: &IDispatch,
    sheet: &IDispatch,
    cells: &IDispatch,
    place: &Place,
    measured: &mut Option<f64>,
    shown: Option<&Shown>,
) -> Result<()> {
    let (column, row, last_column, last_row) = bounds(cells)?;
    let first = address(column, row);
    let last = address(last_column, last_row);
    let range = if first == last {
        first
    } else {
        format!("{first}:{last}")
    };
    let width = get(cells, "Width")?.float()?;
    let height = get(cells, "Height")?.float()?;
    if width <= 0.0 || height <= 0.0 {
        return Err(anyhow::anyhow!("The requested range has no visible area."))
            .context(Stage("range"));
    }
    // The pixels a point takes are measured once, for every place.
    let ratio = match *measured {
        Some(ratio) => ratio,
        None => {
            let probe = Path::new(&place.output).with_extension("probe.png");
            let ratio = pixels_per_point(scratch, &probe).context(Stage("calibrate"))?;
            *measured = Some(ratio);
            ratio
        }
    };
    if !within_budget(width, height, ratio) {
        // Measure spans of whole columns and rows on the sheet to plan the tiles.
        let span = |from: String, to: String, what: &str| -> Result<f64> {
            get(&range_of(sheet, &format!("{from}:{to}"))?, what)?.float()
        };
        let tiles = plan_tiles(
            (column, row, last_column, last_row),
            ratio,
            |from, to| span(address(from, row), address(to, row), "Width"),
            |from, to| span(address(column, from), address(column, to), "Height"),
        )
        .context(Stage("budget"))?;
        let over = OverBudget {
            range,
            width: width * ratio,
            height: height * ratio,
            plan: tiles,
        };
        return Err(anyhow::Error::new(over).context(Stage("budget")));
    }
    render_picture(
        excel,
        scratch,
        sheet,
        cells,
        place,
        &range,
        (width, height),
        ratio,
        shown,
    )
}

/// Copies `cells` as a picture into a chart of the scratch workbook and exports
/// it as PNG, recording what was drawn.
#[allow(clippy::too_many_arguments)]
fn render_picture(
    excel: &IDispatch,
    scratch: &IDispatch,
    sheet: &IDispatch,
    cells: &IDispatch,
    place: &Place,
    range: &str,
    (width, height): (f64, f64),
    ratio: f64,
    shown: Option<&Shown>,
) -> Result<()> {
    let prepared = (|| -> Result<(IDispatch, IDispatch)> {
        let scratch_sheet = item(&prop(scratch, "Worksheets")?, Arg::Int(1))?;
        let chart_objects = method(&scratch_sheet, "ChartObjects", vec![])?;
        let chart_object = method(
            &chart_objects,
            "Add",
            vec![
                Arg::Int(0),
                Arg::Int(0),
                Arg::Float(width),
                Arg::Float(height),
            ],
        )?;
        let chart = prop(&chart_object, "Chart")?;
        let line = prop(&prop(&prop(&chart, "ChartArea")?, "Format")?, "Line")?;
        put(&line, "Visible", Arg::Int(0))?;
        call(sheet, "Activate", vec![])?;
        Ok((chart_object, chart))
    })()
    .context(Stage("prepare"))?;
    let (chart_object, chart) = prepared;
    on_clipboard(|| call(cells, "CopyPicture", vec![Arg::Int(1), Arg::Int(-4147)]))
        .context(Stage("copy_picture"))?;
    // What the clipboard holds is counted each time it changes: a count that
    // moves before the picture is pasted tells of another program's copy,
    // which would be pasted and drawn in place of the range.
    let copied = unsafe { GetClipboardSequenceNumber() };
    let pasted = call(scratch, "Activate", vec![])
        .and_then(|_| call(&chart_object, "Activate", vec![]))
        .and_then(|_| on_clipboard(|| call(&chart, "Paste", vec![])));
    let kept = unsafe { GetClipboardSequenceNumber() } == copied;
    // The picture of the range is not left for what is pasted next, nor for
    // what reads the clipboard later; another program's copy is left alone.
    if kept {
        clear_clipboard();
    }
    pasted.context(Stage("paste"))?;
    if !kept {
        return Err(anyhow::anyhow!(
            "another program changed the clipboard while the range was copied"
        ))
        .context(Stage("paste"));
    }
    let exported = call(
        &chart,
        "Export",
        vec![Arg::Text(&place.output), Arg::Text("PNG"), Arg::Bool(false)],
    )
    .and_then(|done| done.boolean())
    .context(Stage("export"))?;
    // The next place is pasted into a chart of its own.
    let _ = call(&chart_object, "Delete", vec![]);
    if !exported {
        return Err(anyhow::anyhow!("Excel PNG export failed.")).context(Stage("export"));
    }
    let (width, height) = png_dimensions(Path::new(&place.output)).context(Stage("image"))?;
    let version = get(excel, "Version")?.string()?;
    let mut result = json!({
        "engine":"excel-com", "version":version, "sheet":place.sheet,
        "range":range, "width":width, "height":height, "clipboard_changed":true,
        "pixels_per_point":(ratio * 1000.0).round() / 1000.0,
    });
    if let Some(shown) = shown {
        result["range"] = json!(shown.range);
        result["rows"] = json!(shown.rows);
        result["heading_rows"] = json!(shown.heading);
    }
    fs::write(&place.result, serde_json::to_vec(&result)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    /// An error as a failed COM call returns it.
    fn failed(code: HRESULT) -> anyhow::Error {
        Err::<(), _>(windows::core::Error::from(code))
            .context("Office COM call \"CopyPicture\" failed")
            .unwrap_err()
    }

    #[test]
    fn a_render_waits_for_another_to_finish_with_the_clipboard() {
        let (held, holding) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _lock = RenderMutex::lock(0).unwrap();
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(500));
        });
        holding.recv().unwrap();
        let busy = std::thread::spawn(|| RenderMutex::lock(0).map(|_| ()))
            .join()
            .unwrap()
            .unwrap_err();
        assert!(busy.to_string().contains("Another Excel render"), "{busy}");
        let waited = std::thread::spawn(|| {
            let started = std::time::Instant::now();
            RenderMutex::lock(10).map(|_| started.elapsed())
        })
        .join()
        .unwrap()
        .unwrap();
        assert!(waited >= Duration::from_millis(200), "{waited:?}");
        holder.join().unwrap();
    }

    #[test]
    fn a_range_over_the_budget_is_planned_as_tiles_that_each_fit() {
        // 40 columns of 300 points and 500 rows of 20 points: 16000 x 13333 px at 100 %.
        let width = |from: i32, to: i32| Ok(f64::from(to - from + 1) * 300.0);
        let height = |from: i32, to: i32| Ok(f64::from(to - from + 1) * 20.0);
        let parse = |cell: &str| -> (i32, i32) {
            let split = cell.find(|c: char| c.is_ascii_digit()).unwrap();
            let column = cell[..split]
                .bytes()
                .fold(0, |n, b| n * 26 + i32::from(b - b'A' + 1));
            (column, cell[split..].parse().unwrap())
        };
        // At 100 % display scaling and at 150 %, where Excel exports 2 px a point.
        for ratio in [4.0 / 3.0, 2.0] {
            assert!(!within_budget(
                width(1, 40).unwrap(),
                height(1, 500).unwrap(),
                ratio
            ));
            let Tiles::Fit(tiles) = plan_tiles((1, 1, 40, 500), ratio, width, height).unwrap()
            else {
                panic!("the range fits in tiles")
            };
            let mut cells = 0;
            for tile in &tiles {
                let (first, last) = tile.split_once(':').unwrap();
                let ((c1, r1), (c2, r2)) = (parse(first), parse(last));
                assert!(
                    within_budget(width(c1, c2).unwrap(), height(r1, r2).unwrap(), ratio),
                    "{tile} at {ratio}"
                );
                cells += (c2 - c1 + 1) * (r2 - r1 + 1);
            }
            assert_eq!(cells, 40 * 500, "the tiles cover the range once");
            if ratio < 1.5 {
                // Columns of at most 5836 points: 19 columns (5700); rows of at most
                // 18M / 5700 x 0.95 = 3000 points: 150.
                assert_eq!(tiles[0], "A1:S150");
                assert_eq!(tiles[1], "T1:AL150");
                assert_eq!(tiles[2], "AM1:AN150");
                assert_eq!(tiles.last().unwrap(), "AM451:AN500");
            } else {
                // Columns of at most 3891 points: 12 columns (3600).
                assert_eq!(
                    tiles[0]
                        .split_once(':')
                        .unwrap()
                        .1
                        .trim_end_matches(char::is_numeric),
                    "L"
                );
            }
        }
        let ratio = 4.0 / 3.0;
        // A single column wider than an image cannot be tiled.
        let wide = |from: i32, to: i32| Ok(f64::from(to - from + 1) * 7000.0);
        assert_eq!(
            plan_tiles((1, 1, 3, 10), ratio, wide, height).unwrap(),
            Tiles::TooLarge
        );
        // A whole sheet is counted from its size, never planned row by row.
        let mut probes = 0;
        let counted = plan_tiles((1, 1, 16384, 1_048_576), ratio, width, |from, to| {
            probes += 1;
            height(from, to)
        })
        .unwrap();
        assert!(
            matches!(counted, Tiles::TooMany(n) if n > MAX_TILES),
            "{counted:?}"
        );
        assert!(probes <= 1, "{probes}");
    }

    #[test]
    fn a_failure_reports_its_step_com_code_and_tries() {
        let request = Place {
            sheet: "S".into(),
            range: Some("A1:B2".into()),
            rows: None,
            widen: false,
            output: String::new(),
            result: String::new(),
            failure: String::new(),
        };
        let error = on_clipboard(|| -> Result<()> { Err(failed(EXCEL_CALL_FAILED)) })
            .context(Stage("copy_picture"))
            .unwrap_err();
        let failure = describe(&error, &request);
        assert_eq!(failure["stage"], "copy_picture");
        assert_eq!(failure["hresult"], "0x800A03EC");
        assert_eq!(failure["attempts"], CLIPBOARD_ATTEMPTS);
        assert_eq!(failure["sheet"], "S");
        let over = OverBudget {
            range: "A1:Z40".into(),
            width: 9000.4,
            height: 100.0,
            plan: Tiles::Fit(vec!["A1:M40".into(), "N1:Z40".into()]),
        };
        let failure = describe(&anyhow::Error::new(over).context(Stage("budget")), &request);
        assert_eq!(
            (failure["stage"].clone(), failure["width"].clone()),
            (json!("budget"), json!(9000.0))
        );
        assert_eq!(failure["tiles"], json!(["A1:M40", "N1:Z40"]));
        assert_eq!(failure["tiles_needed"], 2);
        let over = OverBudget {
            range: "A1:XFD1048576".into(),
            width: 1e6,
            height: 1e7,
            plan: Tiles::TooMany(5000),
        };
        let failure = describe(&anyhow::Error::new(over).context(Stage("budget")), &request);
        assert_eq!(failure["tiles"], json!([]));
        assert_eq!(failure["tiles_needed"], 5000);
    }

    #[test]
    fn rows_are_shown_by_runs_in_addresses_excel_takes() {
        assert_eq!(row_runs(&[1, 2, 3, 5, 7, 8]), ["1:3,5:5,7:8"]);
        // Runs of many rows far apart are split into addresses of at most 250
        // characters, together covering every row once.
        let rows: Vec<u32> = (0..200).map(|n| 100_000 + n * 3).collect();
        let addresses = row_runs(&rows);
        assert!(addresses.len() > 1, "{addresses:?}");
        assert!(addresses.iter().all(|address| address.len() <= 250));
        let runs: Vec<&str> = addresses.iter().flat_map(|a| a.split(',')).collect();
        assert_eq!(runs.len(), 200);
        assert_eq!(runs[0], "100000:100000");
    }

    #[test]
    fn clipboard_calls_are_tried_again_while_excel_fails_them() {
        let mut tries = 0;
        let result = on_clipboard(|| {
            tries += 1;
            if tries < 3 {
                Err(failed(EXCEL_CALL_FAILED))
            } else {
                Ok(tries)
            }
        });
        assert_eq!(result.unwrap(), 3);

        let mut tries = 0;
        let result = on_clipboard(|| -> Result<()> {
            tries += 1;
            Err(failed(EXCEL_CALL_FAILED))
        });
        assert!(result.is_err());
        assert_eq!(tries, CLIPBOARD_ATTEMPTS);

        // Other failures are not the clipboard's: they fail at once.
        let mut tries = 0;
        let result = on_clipboard(|| -> Result<()> {
            tries += 1;
            Err(failed(HRESULT(0x8002_0009_u32 as i32)))
        });
        assert!(result.is_err());
        assert_eq!(tries, 1);
    }
}
