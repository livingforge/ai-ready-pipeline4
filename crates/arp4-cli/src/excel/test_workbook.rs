//! Workbooks built in memory for the tests of the Excel modules: a
//! workbook part naming its sheets, their worksheet parts, and the other
//! parts a test gives, without a file of `test_data`.

use super::{NS, PKG_REL, REL, Workbook};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

const CONTENT_TYPES: &str = "[Content_Types].xml";

/// The parts of a workbook a test writes. Sheets are numbered from 1 in the
/// order given (`xl/worksheets/sheet1.xml`, relationship `r1`); the styles
/// and shared strings, when given, are related after them.
pub(super) struct Package {
    sheets: Vec<(String, String)>,
    workbook: String,
    styles: Option<String>,
    shared_strings: Option<String>,
    parts: Vec<(String, String)>,
}

impl Package {
    /// A workbook of one sheet `S` whose worksheet part is `worksheet`.
    pub(super) fn sheet(worksheet: impl Into<String>) -> Self {
        Self {
            sheets: vec![("S".to_owned(), worksheet.into())],
            workbook: String::new(),
            styles: None,
            shared_strings: None,
            parts: Vec::new(),
        }
    }

    /// A workbook of one sheet `S` whose worksheet holds `content` (the
    /// members of `<worksheet>`, in the main namespace with `r` bound).
    pub(super) fn content(content: &str) -> Self {
        Self::sheet(format!(
            r#"<worksheet xmlns="{NS}" xmlns:r="{REL}">{content}</worksheet>"#
        ))
    }

    /// One more sheet, after those given.
    pub(super) fn and_sheet(mut self, name: &str, worksheet: impl Into<String>) -> Self {
        self.sheets.push((name.to_owned(), worksheet.into()));
        self
    }

    /// Members of the workbook part after `<sheets>`, as `<definedNames>` or
    /// `<calcPr>`.
    pub(super) fn workbook_content(mut self, content: &str) -> Self {
        self.workbook.push_str(content);
        self
    }

    /// The styles part, `xl/styles.xml`.
    pub(super) fn styles(mut self, styles: impl Into<String>) -> Self {
        self.styles = Some(styles.into());
        self
    }

    /// The shared strings part, `xl/sharedStrings.xml`, of the items given
    /// (the members of each `<si>`).
    pub(super) fn shared_strings(mut self, items: &[&str]) -> Self {
        let items: String = items
            .iter()
            .map(|item| format!("<si>{item}</si>"))
            .collect();
        self.shared_strings = Some(format!(r#"<sst xmlns="{NS}">{items}</sst>"#));
        self
    }

    /// Another part, or one in place of a part the package writes itself
    /// (`[Content_Types].xml`, a worksheet's).
    pub(super) fn part(mut self, name: &str, text: impl Into<String>) -> Self {
        self.parts.push((name.to_owned(), text.into()));
        self
    }

    /// The package's bytes, as a file of the workbook holds them.
    pub(super) fn bytes(&self) -> Vec<u8> {
        let mut files: Vec<(String, String)> = Vec::new();
        let sheets: String = self
            .sheets
            .iter()
            .enumerate()
            .map(|(index, (name, _))| {
                let number = index + 1;
                format!(r#"<sheet name="{name}" sheetId="{number}" r:id="r{number}"/>"#)
            })
            .collect();
        files.push((
            "xl/workbook.xml".to_owned(),
            format!(
                r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets>{sheets}</sheets>{}</workbook>"#,
                self.workbook
            ),
        ));
        let mut relationships: Vec<(String, &str)> = (1..=self.sheets.len())
            .map(|number| (format!("worksheets/sheet{number}.xml"), "worksheet"))
            .collect();
        if self.styles.is_some() {
            relationships.push(("styles.xml".to_owned(), "styles"));
        }
        if self.shared_strings.is_some() {
            relationships.push(("sharedStrings.xml".to_owned(), "sharedStrings"));
        }
        let relationships: String = relationships
            .iter()
            .enumerate()
            .map(|(index, (target, kind))| {
                format!(
                    r#"<Relationship Id="r{}" Type="{REL}/{kind}" Target="{target}"/>"#,
                    index + 1
                )
            })
            .collect();
        files.push((
            "xl/_rels/workbook.xml.rels".to_owned(),
            format!(r#"<Relationships xmlns="{PKG_REL}">{relationships}</Relationships>"#),
        ));
        for (index, (_, worksheet)) in self.sheets.iter().enumerate() {
            files.push((
                format!("xl/worksheets/sheet{}.xml", index + 1),
                worksheet.clone(),
            ));
        }
        if let Some(styles) = &self.styles {
            files.push(("xl/styles.xml".to_owned(), styles.clone()));
        }
        if let Some(shared) = &self.shared_strings {
            files.push(("xl/sharedStrings.xml".to_owned(), shared.clone()));
        }
        files.push((
            CONTENT_TYPES.to_owned(),
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#.to_owned(),
        ));
        for (name, text) in &self.parts {
            match files.iter_mut().find(|(file, _)| file == name) {
                Some(file) => file.1.clone_from(text),
                None => files.push((name.clone(), text.clone())),
            }
        }
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// The workbook the package opens as.
    pub(super) fn workbook(&self) -> Workbook {
        Workbook::from_bytes(self.bytes()).unwrap()
    }
}

mod tests {
    use super::*;

    #[test]
    fn a_package_opens_with_its_sheets_in_order() {
        let book = Package::content("<sheetData/>")
            .and_sheet(
                "二",
                format!(r#"<worksheet xmlns="{NS}"><sheetData/></worksheet>"#),
            )
            .styles(format!(r#"<styleSheet xmlns="{NS}"/>"#))
            .shared_strings(&["<t>a</t>"])
            .workbook();
        let names: Vec<&str> = book
            .sheets
            .iter()
            .map(|sheet| sheet["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["S", "二"]);
        assert!(book.parts.contains_key("xl/styles.xml"));
        assert!(book.parts.contains_key("xl/sharedStrings.xml"));
    }

    /// A part given under the name of one the package writes replaces it.
    #[test]
    fn a_part_given_replaces_the_one_written() {
        let bytes = Package::content("<sheetData/>")
            .part(CONTENT_TYPES, "<Types/>")
            .bytes();
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut zip.by_name(CONTENT_TYPES).unwrap(), &mut text).unwrap();
        assert_eq!(text, "<Types/>");
        assert_eq!(zip.len(), 4);
    }
}
