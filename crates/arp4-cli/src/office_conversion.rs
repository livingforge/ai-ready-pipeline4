//! Converting a binary Office original (.xls, .doc, .ppt and their kin) to the
//! Open XML format ARP reads. ARP does not parse the binary formats, so desktop
//! Office opens a copy in a disposable worker and saves it as Open XML: the
//! macro-enabled format when the file holds macros, which the other would drop.

use crate::data::Rejection;
use crate::document_source::encryption::{Protection, protection};
use crate::rights_management::Application;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{fs, path::Path};

/// Seconds Office may take. A prompt it cannot show ends here.
const TIMEOUT: u64 = 180;

/// A binary Office original saved as Open XML.
pub struct Converted {
    pub bytes: Vec<u8>,
    /// The extension of the Open XML format, lowercase.
    pub format: String,
    /// Whether the original holds macros, so the format is macro-enabled.
    pub macros: bool,
}

/// The application that opens the binary Office format `format`, a lowercase
/// extension; `None` for any other format.
pub(crate) fn application(format: &str) -> Option<Application> {
    match format {
        "xls" | "xlsb" | "xlt" => Some(Application::Excel),
        "doc" | "dot" => Some(Application::Word),
        "ppt" | "pot" | "pps" => Some(Application::PowerPoint),
        _ => None,
    }
}

/// The Open XML format the binary format `format` is saved as, with or
/// without `macros`, and the number its application names that format by. A
/// template stays a template; a slide show (.pps) becomes a presentation.
fn target(format: &str, macros: bool) -> Option<(&'static str, i32)> {
    Some(match (format, macros) {
        // xlOpenXMLWorkbook, xlOpenXMLWorkbookMacroEnabled
        ("xls" | "xlsb", false) => ("xlsx", 51),
        ("xls" | "xlsb", true) => ("xlsm", 52),
        // xlOpenXMLTemplate, xlOpenXMLTemplateMacroEnabled
        ("xlt", false) => ("xltx", 54),
        ("xlt", true) => ("xltm", 53),
        // wdFormatXMLDocument, wdFormatXMLDocumentMacroEnabled
        ("doc", false) => ("docx", 12),
        ("doc", true) => ("docm", 13),
        // wdFormatXMLTemplate, wdFormatXMLTemplateMacroEnabled
        ("dot", false) => ("dotx", 14),
        ("dot", true) => ("dotm", 15),
        // ppSaveAsOpenXMLPresentation, ppSaveAsOpenXMLPresentationMacroEnabled
        ("ppt" | "pps", false) => ("pptx", 24),
        ("ppt" | "pps", true) => ("pptm", 25),
        // ppSaveAsOpenXMLTemplate, ppSaveAsOpenXMLTemplateMacroEnabled
        ("pot", false) => ("potx", 26),
        ("pot", true) => ("potm", 27),
        _ => return None,
    })
}

#[derive(Serialize, Deserialize)]
struct Request {
    application: Application,
    /// The binary format of `source`.
    format: String,
    source: String,
    /// The path Office saves to, without the extension the worker chooses.
    output: String,
    result: String,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    format: String,
    macros: bool,
}

/// What the worker was doing when a conversion failed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    /// Starting the Office application.
    Start,
    Open,
    Save,
    /// Reading what Office saved.
    Check,
    /// Removing the rights management protection of what Office saved.
    Unprotect,
}

/// What the worker leaves for the process that started it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Saved(Saved),
    /// Its standard error says why.
    Failed(Stage),
}

/// The refusal of a conversion that failed at `stage`.
fn failed(stage: Stage, message: &str) -> anyhow::Error {
    Rejection(json!({"code":"office_conversion_failed","stage":stage,"message":message})).into()
}

/// The refusal of a conversion whose Open XML file, of the extension `format`,
/// Office saved encrypted by IRM or a sensitivity label, which nobody let ARP
/// remove.
pub(crate) fn protected(format: &str) -> anyhow::Error {
    failed(
        Stage::Check,
        &format!(
            "Office opened the file and saved it as .{format}, but the copy is encrypted by IRM or a sensitivity label, which the original carries or Office puts on files it saves; with the user's approval of removing the protection too, convert it with documents convert --unprotect (import removes it where protected_originals of .arp/config.yml is unprotect)"
        ),
    )
}

/// The refusal of a conversion whose Open XML file, of the extension `format`,
/// kept its rights management protection because of `error`.
pub(crate) fn still_protected(format: &str, error: &anyhow::Error) -> anyhow::Error {
    failed(
        Stage::Unprotect,
        &format!(
            "Office saved the file as .{format} encrypted by IRM or a sensitivity label, and the protection could not be removed: {error:#}"
        ),
    )
}

/// Checks that `bytes`, which the application `name` saved as .`format`, are
/// an Open XML package, or one encrypted by rights management, whose
/// protection the caller removes or refuses. Office reports no failure when
/// a program that encrypts files as they are saved made something else of it.
fn check(bytes: &[u8], name: &str, format: &str) -> Result<()> {
    if bytes.starts_with(b"PK\x03\x04") {
        return Ok(());
    }
    let opened = format!("{name} opened the file and saved it as .{format}, but");
    let message = match protection(bytes) {
        Some(Protection::RightsManagement) => return Ok(()),
        Some(Protection::Password) => format!(
            "{opened} the copy is encrypted with a password; save the file in {name} as .{format} without the password and import that"
        ),
        None if bytes.is_empty() => format!("{opened} the saved file is empty"),
        None => {
            let start: Vec<String> = bytes.iter().take(8).map(|b| format!("{b:02X}")).collect();
            format!(
                "{opened} the saved file is no Open XML file: it starts with {} in place of 50 4B 03 04. A program that encrypts files as they are saved may have changed it; save the file in {name} as .{format} where it does not, and import that",
                start.join(" ")
            )
        }
    };
    Err(failed(Stage::Check, &message))
}

/// The Open XML package desktop Office saves of the binary Office file
/// `original`, converted in a worker that uses `stage` for its files.
/// `original` is not changed. The package may be encrypted by rights
/// management, as Office saves what the original or a label policy protects.
pub fn convert(original: &Path, stage: &Path) -> Result<Converted> {
    let format = original
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let application =
        application(&format).with_context(|| format!(".{format} is not a binary Office format"))?;
    let name = application.name();
    ensure!(
        cfg!(windows),
        "converting a binary Office file requires Windows and desktop {name}; elsewhere save it in Office as an Open XML file"
    );
    let source = stage.join(format!("original.{format}"));
    fs::copy(original, &source)?;
    let output = stage.join("converted");
    let result = stage.join("result.json");
    let request = stage.join("request.json");
    let text = |path: &Path| path.to_str().map(String::from).context("non-Unicode path");
    fs::write(
        &request,
        serde_json::to_vec(&Request {
            application,
            format,
            source: text(&source)?,
            output: text(&output)?,
            result: text(&result)?,
        })?,
    )?;
    let log = stage.join("stderr.txt");
    let status = crate::office_worker::run("--internal-office-convert", &request, &log, TIMEOUT)?
        .with_context(|| {
            format!(
                "{name} did not finish converting the file within {TIMEOUT} seconds; it may be waiting for a password or a prompt. Open the file in {name} once, then convert again"
            )
        })?;
    let outcome = fs::read(&result)
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()?;
    let saved = match outcome {
        Some(Outcome::Saved(saved)) if status.success() => saved,
        outcome => {
            let stage = match outcome {
                Some(Outcome::Failed(stage)) => stage,
                _ => Stage::Start,
            };
            let doing = match stage {
                Stage::Start => "start to convert",
                Stage::Open => "open",
                Stage::Save | Stage::Check | Stage::Unprotect => "save",
            };
            let why = fs::read(&log)?;
            return Err(failed(
                stage,
                &format!(
                    "{name} could not {doing} the file: {}",
                    String::from_utf8_lossy(&why).trim()
                ),
            ));
        }
    };
    let bytes = match fs::read(output.with_extension(&saved.format)) {
        Ok(bytes) => bytes,
        Err(error) => {
            return Err(failed(
                Stage::Check,
                &format!(
                    "{name} reported the file saved as .{}, but the saved file cannot be read: {error}",
                    saved.format
                ),
            ));
        }
    };
    check(&bytes, name, &saved.format)?;
    Ok(Converted {
        bytes,
        format: saved.format,
        macros: saved.macros,
    })
}

#[cfg(windows)]
pub use office::worker;

#[cfg(windows)]
mod office {
    use super::*;
    use crate::office_com::{Apartment, Arg, call, get, isolated_application, prop};
    use crate::rights_management::office::{close, open};
    use windows::Win32::System::Com::IDispatch;

    pub fn worker(request_path: &Path) -> Result<()> {
        let request: Request = serde_json::from_slice(&fs::read(request_path)?)?;
        let _apartment = Apartment::new()?;
        let (prog_id, executable) = match request.application {
            Application::Excel => ("Excel.Application", "excel.exe"),
            Application::Word => ("Word.Application", "winword.exe"),
            Application::PowerPoint => ("PowerPoint.Application", "powerpnt.exe"),
        };
        let (application, job) = isolated_application(prog_id, executable)?;
        let outcome = match open(&application, request.application, &request.source, true) {
            Ok(document) => {
                let outcome = save(&document, &request);
                close(&document, request.application);
                outcome.map_err(|error| (Stage::Save, error))
            }
            Err(error) => Err((Stage::Open, error)),
        };
        // A stuck COM call is ended by the parent killing this worker, which
        // closes the job handle and its Office process.
        let _ = call(&application, "Quit", vec![]);
        drop(job);
        let (outcome, error) = match outcome {
            Ok(saved) => (Outcome::Saved(saved), None),
            Err((stage, error)) => (Outcome::Failed(stage), Some(error)),
        };
        fs::write(&request.result, serde_json::to_vec(&outcome)?)?;
        error.map_or(Ok(()), Err)
    }

    /// Saves the open `document` as the Open XML format its macros call for.
    fn save(document: &IDispatch, request: &Request) -> Result<Saved> {
        let macros = macros(document, request.application)
            .context("Office did not tell whether the file holds macros")?;
        let (format, number) =
            target(&request.format, macros).context("not a binary Office format")?;
        let output = format!("{}.{format}", request.output);
        let method = match request.application {
            Application::Word => "SaveAs2",
            _ => "SaveAs",
        };
        call(document, method, vec![Arg::Text(&output), Arg::Int(number)])?;
        Ok(Saved {
            format: format.to_owned(),
            macros,
        })
    }

    /// Whether `document` holds what only a macro-enabled format keeps: a VBA
    /// project, or in a workbook an Excel 4.0 macro sheet.
    fn macros(document: &IDispatch, application: Application) -> Result<bool> {
        let project = get(document, "HasVBProject")?;
        // PowerPoint may answer with msoTrue (-1) in place of a Boolean.
        if project
            .boolean()
            .or_else(|_| project.int().map(|n| n != 0))?
        {
            return Ok(true);
        }
        if application != Application::Excel {
            return Ok(false);
        }
        for sheets in ["Excel4MacroSheets", "Excel4IntlMacroSheets"] {
            if get(&prop(document, sheets)?, "Count")?.int()? > 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_file_that_is_no_package_is_told_by_what_it_is() {
        use std::io::Write;
        assert!(check(b"PK\x03\x04rest", "Excel", "xlsx").is_ok());
        let encrypted = |streams: &[&str]| {
            let mut file = cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())).unwrap();
            for name in streams {
                let mut stream = file.create_stream(name).unwrap();
                stream.write_all(b"sealed").unwrap();
            }
            file.into_inner().into_inner()
        };
        // The caller removes rights management protection or refuses it.
        assert!(check(&encrypted(&["/EncryptedPackage"]), "Word", "docx").is_ok());
        for (bytes, told) in [
            (
                encrypted(&["/EncryptedPackage", "/EncryptionInfo"]),
                "with a password",
            ),
            (vec![], "is empty"),
            (b"\x01\x02DLP".to_vec(), "starts with 01 02 44 4C 50"),
        ] {
            let error = check(&bytes, "Word", "docx").unwrap_err();
            let payload = crate::data::rejection(&error).unwrap();
            assert_eq!(payload["code"], "office_conversion_failed");
            assert_eq!(payload["stage"], "check");
            let message = payload["message"].as_str().unwrap();
            assert!(message.contains(told), "{message}");
        }
    }

    #[test]
    fn macros_choose_the_macro_enabled_format() {
        assert_eq!(target("xls", false), Some(("xlsx", 51)));
        assert_eq!(target("xls", true), Some(("xlsm", 52)));
        assert_eq!(target("xlsb", true), Some(("xlsm", 52)));
        assert_eq!(target("doc", false), Some(("docx", 12)));
        assert_eq!(target("doc", true), Some(("docm", 13)));
        assert_eq!(target("ppt", true), Some(("pptm", 25)));
        assert_eq!(target("pps", false), Some(("pptx", 24)));
    }

    #[test]
    fn templates_stay_templates() {
        assert_eq!(target("xlt", false), Some(("xltx", 54)));
        assert_eq!(target("xlt", true), Some(("xltm", 53)));
        assert_eq!(target("dot", true), Some(("dotm", 15)));
        assert_eq!(target("pot", false), Some(("potx", 26)));
    }

    #[test]
    fn every_binary_format_has_an_application_and_a_format_arp_reads() {
        for format in ["xls", "xlsb", "xlt", "doc", "dot", "ppt", "pot", "pps"] {
            assert!(
                crate::document_source::binary_office_replacement(format).is_some(),
                "{format}"
            );
            let application = application(format).unwrap();
            for macros in [false, true] {
                let (saved, _) = target(format, macros).unwrap();
                assert_eq!(Application::of(saved).unwrap(), application, "{format}");
            }
        }
        assert!(application("xlsx").is_none());
        assert!(target("xlsx", false).is_none());
    }
}
