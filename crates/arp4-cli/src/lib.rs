#![recursion_limit = "512"]

pub mod agent_format;
pub mod asset_files;
pub mod data;
pub mod document_body;
pub mod document_source;
pub mod document_structure;
pub mod documents;
pub mod excel;
pub mod extraction;
pub mod fonts;
mod migrate;
pub use migrate::{StoredDocuments, documents as upgrade_documents};
pub mod native_text;
pub mod ocr;
mod office_com;
pub mod office_conversion;
mod office_desktop;
pub mod office_pdf;
pub mod office_session;
mod office_worker;
pub mod path_limits;
pub mod pdf_render;
pub mod picture;
pub mod project;
pub mod registry;
pub mod rights_management;
pub mod semantic;
pub mod semantic_contract;
pub mod semantic_operations;
pub mod shell_examples;
pub mod skills;
pub mod source_impact;
pub mod specification_ids;
pub mod specifications;
pub mod suggested;
mod text_changes;
pub mod text_conversion;
pub mod transform;
mod view;
pub mod workflow;

pub fn schemas() -> serde_json::Value {
    let mut schemas: serde_json::Value =
        serde_json::from_str(include_str!("../../../contracts/document-schemas.json"))
            .expect("embedded document schemas must be valid JSON");
    let search: serde_json::Value = serde_json::from_str(include_str!(
        "../../../contracts/document-search-schemas.json"
    ))
    .expect("embedded search schemas must be valid JSON");
    schemas
        .as_object_mut()
        .unwrap()
        .extend(search.as_object().unwrap().clone());
    schemas
}

/// The contract `name` of [`schemas`], read alone: the other contracts are
/// passed over without being made, as all of them as JSON took several times
/// the memory of a small command.
pub fn schema(name: &str) -> Option<serde_json::Value> {
    use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
    struct Member<'a>(&'a str);
    impl<'de> Visitor<'de> for Member<'_> {
        type Value = Option<serde_json::Value>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a map of contracts")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut found = None;
            while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                if key == self.0 {
                    found = Some(map.next_value()?);
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(found)
        }
    }
    let member = |text: &str| {
        serde_json::Deserializer::from_str(text)
            .deserialize_map(Member(name))
            .expect("embedded schemas must be valid JSON")
    };
    // The search contracts take the place of document contracts of the same
    // name, as in `schemas`.
    member(include_str!(
        "../../../contracts/document-search-schemas.json"
    ))
    .or_else(|| member(include_str!("../../../contracts/document-schemas.json")))
}

pub fn capabilities() -> serde_json::Value {
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "implementation": "rust",
        "release_ready": false,
        "capabilities": {
            "skills_install": true,
            "upgrade": true,
            "documents_schema": true,
            "document_structure": true,
            "document_structure_batch_edits": true,
            "document_structure_formats": document_source::structure_formats(),
            "document_structure_requirement_policy": document_structure::requirement_policy(),
            "document_structure_external_ocr_records": true,
            "document_structure_image_regions": true,
            "document_structure_compact_drawings": true,
            "document_structure_visual_graphs": true,
            "document_structure_table_descriptions": true,
            "document_structure_table_parents": true,
            "document_structure_imported_image_paths": true,
            "document_structure_corrections_in_document": true,
            "document_structure_writeback": false,
            "document_structure_apply_carry": true,
            "excel_screenshot_rendering": true,
            "excel_screenshot_engine": "excel-com (Windows with desktop Microsoft Excel)",
            "documents_workflow": true,
            "documents_typed_value_edits": "Office/PDF/HTML cells and text of adopted documents and proposals, named by extraction address or element ID, including rows and slides pending operations insert; Excel scalar values, existing formulas, table labels, shape text and values for empty cells; exact base and old value; refusals name the edit; requests recorded in mappings",
            "documents_operation_removal": "documents operations list|remove takes back a pending row, column, slide, shape or image operation with its content changes; refused while later operations depend on it",
            "documents_candidate_rendering": "documents render draws an export candidate to PNG: Excel sheets and ranges by Excel, Word and PowerPoint pages through PDF saved by Office, PDF pages by Windows; HTML candidates are checked in a browser",
            "documents_view": "documents view writes .arp/view/<document>.html (untracked) for several documents, folders or --all at once, a document not adopted yet by its proposal: the content drawn as the original lays it out (Excel grids with column widths, row heights, merges, fills, borders, alignment, fonts and drawings; Word paper, paragraphs and tables; PowerPoint slides with shapes, pictures, connectors and tables in place; PDF lines, fills and strings where and as wide as the page shows them; text as rows), values and fonts the content changes marked with the original's; a structure view paints each table cell's role and gives a chosen cell's element, key, heading cells and nodes as the content YAML holds them, and each diagram's lines; nothing else is written. --format md writes .arp/view/<document>.md instead, the content in reading order from its content pages alone (so also where the original has changed or is gone): each page a section (the notes of a slide after it, the text of a Word document before its header, footer and notes), texts as paragraphs, formulas as code, tables as GitHub Flavored Markdown tables with the title before and the notes after (the value of a category, and of a name merged down records, written in every row it heads; the upper headings of a column before its own; a record under another marked), diagrams as lists of their shapes and lines, check boxes as task items, and pictures linked to their files with what is read of them; the values and fonts the content changes are listed after the pages",
            "documents_transform": "documents transform writes the content of a document or its proposal as a new file of another format, whatever format the original has: docx, xlsx, pptx or md (--to, else the extension of --out; an existing file is refused). The content pages are written in reading order, not the look of the original: Word gets a heading for each page, paragraphs and tables with a repeating heading row; Excel a worksheet for each page (hidden ones hidden) with numbers and booleans as such and column widths from the values; PowerPoint a title slide and the slides of each page, elements set one under another and carried to a following slide, tables continued under their headings, by heights estimated from the characters; the value of a category or of a name merged down records is merged down the rows it heads; pictures kept as PNG, JPEG or GIF are placed in Word and PowerPoint files; left_out counts what the format did not take (formula_as_text, diagram_as_text, drawing_left_out, object_left_out, picture_left_out). Nothing of the project is changed, and the new file becomes a document only by documents import",
            "documents_apply_formation": "apply records the re-extracted original as formed by apply and adopts it; only where the adoption fails is the proposal left ready to adopt, with the reason in adoption",
            "document_fonts": "effective latin and East Asian font names, size in points and RRGGBB color per cell, paragraph and shape text, resolved through styles and themes; mixed when runs differ, with the value each run shows on its characters; emphasis every run shows, and as partial the characters of what only some do; PDF strings read-only (font name without subset prefix, size on the page, device colors)",
            "documents_font_edits": "Excel cells (one font name for latin and East Asian text) and shape text, Word paragraphs and table cells (sizes in half points), PowerPoint paragraphs and table cells (RRGGBB colors) through documents values; exact base and old font properties",
            "documents_apply_export_confirmation": "human layout review bound to exact candidate and report hashes",
            "script": "documents script run runs a Python script on an Excel workbook in a sandbox without files, network or the host's modules: it reads the cells as every pending change leaves them (sheets, cells, table), writes values (write, update) and runs edit commands (run), all recorded together or, when the script fails or an edit is refused (script_failed), or writes another number of values than --expect-values names (values_differ), not at all; --export with --reviewer records the review and exports the document after the run, rendered for apply, an output export would refuse being refused before the script runs; script undo takes the last run back and script redo does it again while the document stands as that run left it, and script history lists the runs with the scripts they ran",
            "edit_steps": "documents edit --steps runs the edit commands of one document as the steps of a file, each a command with its options as members and values with its edits, a later step taking a value from the result of an earlier one ($1.table.range); the steps are recorded together, and a step refused (step_failed, with the step and its refusal) leaves the document as it was",
            "excel_table_commands": "documents tables add lays a table of headings and rows of values from a top left cell with thin lines and bold filled headings, or with the formats of the first two rows of another table (--like): into free cells, past those the sheet uses too, or, where the place holds values, merges, Excel tables or drawings, refused with what it holds and a free place unless --make-room inserts rows for it there; the rows, values and formats are recorded as operations and value edits, together or not at all; documents tables append adds records under the last record of a table, their values named by its headings, with the format of the last record and its formulas carried into the columns no value is given for, inside the Excel table they are in, and is refused under a row totaling the records; documents tables convert makes a range whose first row holds headings an Excel table with a table style and a filter, that of the sheet over those cells with its conditions (make_table), refused over merged cells or another table",
            "value_edits_at_shown_cells": "a value edit names an Excel cell where it is shown after the pending row, column and cell operations (at), which is read as its original address or the element of an inserted cell and recorded so",
            "font_range_edits": "documents values gives a range of the characters of a text value (an Excel cell or shape text, a Word or PowerPoint paragraph or table cell) a font name, size, colour and emphasis (bold, italic, underline, strike) of its own with font.range, naming the characters by their text; the layout holds the ranges in font.ranges until the export parts the runs of the original, and a text holding ranges is not changed until they are cleared with font.clear_ranges",
            "excel_rich_text_writeback": "unambiguous edits, each place changed within text of one format (one run); a change across formats is refused; phonetic readings (furigana) of the text an edit leaves are kept and moved with it, those of the text it changes are dropped",
            "excel_layout_warnings": "documents values estimates from the written workbook whether Excel text shows in its cell (sizes of cells and merges, wrapping, alignment, font size) or shape, and returns layout_warnings: clipped, row_grows, line_breaks_hidden, overflows_shape",
            "excel_formula_results": "documents export --calculate writes the formula results desktop Excel calculates into the candidate (Windows); without it the results edits make stale are left out and Excel calculates them on opening",
            "excel_value_writeback_preservation_check": true,
            "document_ids": "source path below the sources folder",
            "documents_folder_import": true,
            "documents_import_adopt": "import --adopt adopts new proposals as extracted, without record or review; documents stay adopted_as_extracted until edited",
            "documents_convert": "binary Office originals (.xls, .xlsb, .xlt, .doc, .dot, .ppt, .pot, .pps) are not read and are skipped by import; documents convert, run once the user approves, or import where binary_originals of .arp/config.yml is convert, has desktop Office on Windows save each as Open XML under the same name and deletes the binary file: .xlsm/.docm/.pptm when it holds macros (a VBA project or an Excel 4.0 macro sheet), else .xlsx/.docx/.pptx; templates stay templates; the document ID follows the new extension. A file Office saves encrypted by IRM or a sensitivity label is refused, or unprotected with the signed-in account's rights under documents convert --unprotect or protected_originals: unprotect. Text originals (.txt, .md, .csv, .tsv) not in UTF-8 are skipped by import too; documents convert, run once the user approves, writes each over in UTF-8 under the same name and ID (CSV and TSV with a byte order mark), read in --encoding, else the encoding of its byte order mark (UTF-16), else the one of Shift_JIS, EUC-JP and ISO-2022-JP it reads as Japanese text in; bytes are never replaced: an original holding bytes the encoding lacks is refused (encoding_unknown), one read in more than one encoding is refused with the first lines each reads (encoding_ambiguous), and each conversion returns its encoding and first lines (sample)",
            "documents_unprotect": "originals that open only with their protection removed are skipped by import and listed by documents protected; documents unprotect, run once the user approves, or import where protected_originals of .arp/config.yml is unprotect, saves encrypted Office originals over unencrypted: password encryption (Agile, Standard AES) with passwords from --password-stdin; IRM and sensitivity labels by desktop Office on Windows with the signed-in account's rights",
            "apply_approval": "where apply_approval of .arp/config.yml is person, documents apply is refused (approval_required) until the user approves the document as it is with documents approve, which asks for confirmation at a terminal and is refused elsewhere; an edit after the approval leaves the document unapproved, and the apply uses the approval up",
            "external_references": "edits that would write what reaches outside the document (an Excel formula of another workbook, a DDE link, WEBSERVICE, IMAGE, RTD, HYPERLINK, CALL, REGISTER.ID, a cell link to a URL) are refused before anything is saved unless external_references of .arp/config.yml is allow; a data validation or a conditional format takes none, as in Excel; what the original already holds is kept",
            "documents_batch_steps": ["record", "adopt", "review"],
            "documents_remove": true,
            "documents_search": true,
            "documents_search_batch": true,
            "documents_search_refresh": "documents search-refresh checks every byte and reindexes changed documents; search and search-formats run it first when the index is missing or made by another version, or the files it was made from (records, originals, region images, configuration) were added or removed or changed size or modification time",
            "documents_search_freshness": "checked by file names, sizes and modification times on every search; a change keeping both is found by search-refresh",
            "documents_search_engine": "SQLite FTS5 BM25; TiniestSegmenter Japanese segmentation; Unicode normalization; character bigrams; explicit synonyms",
            "documents_search_scope": "adopted extraction with structure context; proposals and unexported content edits are not indexed",
            "documents_search_formats": "--color (RRGGBB, color family, theme slot, auto), --font, --size, --bold, --italic, --underline, --strike, --highlight and --fill keep hits with a cell or shape text in that effective format of the adopted extraction, with or without a query; characters in the format match, every condition on the same characters; formatted gives each matching part of a cell or shape text with its characters, text and whole format; documents search-formats lists each indexed value with its hits",
            "specifications": true,
            "semantic_workflow": true,
            "agent_read_formats": ["toon", "json"],
            "agent_read_format_default": "toon",
            "semantic_workflow_handoff": true,
            "semantic_workflow_status_summary": true,
            "semantic_workflow_receipts": true,
            "semantic_workflow_confirmation_delivery": true,
            "semantic_workflow_record_usage": true,
            "semantic_workflow_concerns": true,
            "semantic_workflow_combined_repairs": true,
            "semantic_workflow_providers": ["claude-code", "command"],
            "specification_registry": true,
            "excel_import": true,
            "excel_drawing_extraction": true,
            "excel_embedded_image_extraction": true,
            "excel_chart_xml_extraction": true,
            "excel_opaque_part_inventory": true,
            "print_settings_extraction": true,
            "office_unchanged_part_verification": true,
            "excel_table_structure_inference": true,
            "excel_writeback": true,
            "excel_structural_writeback": true,
            "excel_element_body_version": documents::CONTENT_VERSION,
            "excel_body_model": "reading-order elements, each table the tree of its records keyed by its headings; identities, topology, formula kinds and physical bindings in layout.yml",
            "document_diagram_bodies": "Excel and PowerPoint drawings joined by lines as one diagram element: shapes with their kind, place and editable text; lines written A → B by their arrowheads, joining the recorded connections, else what an end touches or lies on within the structure policy distance (an Excel cell holding text too), marked as inferred",
            "excel_checkbox_bodies": "an Excel form-control check box no line joins as one checkbox element: its editable label with the state the original saved and the cell it is linked to",
            "excel_external_reimport": "unchanged grid with at most one changed cell keeps every row and column; other changes are matched by their values where the document holds no work (edits, a review, structure corrections, a recorded formation or registry citations), and are refused where it does unless --force is given",
            "excel_column_move_scope": "plain worksheets and ordinary contiguous A1 formulas; positional objects, defined names and mixed structural operations are refused",
            "excel_row_column_commands": ["rows insert", "rows delete", "rows move", "columns insert", "columns delete", "columns move"],
            "excel_cell_commands": "documents cells insert|delete inserts or deletes a range of cells as insert_cells and delete_cells operations, shifting the cells beside it down, right, up or left within its columns or rows as Excel does: cells, merges, tables, drawings, formulas, conditional formats and validations follow, and the content shows each value where its cell ends at once; a shift reaching only part of a table, array formula or merge is refused",
            "excel_image_writeback": true,
            "excel_image_commands": ["images add", "images replace"],
            "excel_drawing_commands": "documents drawings place moves and sizes a shape, picture, group or chart outside groups by the cells of its corners or by a width and height in points from its top left corner, or sets how later row and column operations move it (twoCell, oneCell, absolute); connectors joined to what moves are named; documents drawings add adds a text box, rectangle, rounded rectangle or ellipse with text in a given font over a cell range; documents drawings delete takes a picture, shape, connector or group of the original away with its text, refusing charts, form controls and shapes connectors join",
            "excel_sheet_commands": "documents sheets add|copy|delete|rename add an empty worksheet, delete or rename one of the original (after every other edit, formulas, chart series and names naming it reading #REF! or the new name), or copy one as Excel's Move or Copy does: cells, formats, merges, rules, links, notes, drawings, charts and print settings, formulas, chart series and names naming the sheet copied naming the copy, tables renamed as Excel renames them, formats and what cells carry recorded on the sheet recorded on the copy too; refused for sheets with pivot tables, threaded comments, controls or embedded objects, or with row, column or cell operations",
            "excel_copy_commands": "documents cells copy pastes a range to another place of its sheet as Excel does: values and formulas (relative references moved) as value edits, formats, merges, links, notes, validations and conditional formats as a copy_cells operation written on export",
            "excel_cell_object_commands": "documents links set|clear, notes set|clear, validations set|clear and conditional-formats add|clear set and clear links (with Excel's link look), notes, data validations and conditional formats on a range as operations written last on export, moved by later row, column and cell operations as Excel moves them; the extraction reads links, validations and conditional formats with the notes",
            "excel_format_commands": "documents format changes a range of cells as format_cells operations: a cell's whole format copied (--from), wrapping, shrinking and alignment, bold, italic, strike and underline, solid fills, borders on edges of the range (lines facing it moved to its cells, as Excel keeps them), number formats, row heights (points or auto), column widths, merges and their taking apart; values stay",
            "word_import": true,
            "word_embedded_image_extraction": true,
            "word_field_code_extraction": true,
            "word_writeback": true,
            "pptx_import": true,
            "pptx_writeback": true,
            "pptx_slide_commands": ["slides insert", "slides add", "slides delete", "slides move", "slides hide", "slides show"],
            "pptx_shape_commands": ["shapes update", "shapes add", "shapes delete", "shapes add-picture", "shapes replace-picture", "shapes add-connector"],
            "pdf_import": true,
            "pdf_figure_extraction": "figures a PDF page draws with lines and areas (Office shapes, charts, printed SVG) are saved on import as SVG assets (figure-NNN.svg) with their paths, text and links to the page's saved images, the viewBox giving where they lie on the page; which paths are one figure is inferred, and rulings, shading, cell strikes, frames and marks under 16 points are left out; the lines of a figure rule no table of the page, and its text is read row by row where it stands; a gradient is painted in the colour it starts from; the paths of a Form XObject are read where the page draws it; clipping, dashes, opacity and text not written along a level line are not drawn; a page stored turned (/Rotate) is read as it is shown; images and figures more than assets.max_aspect_ratio of .arp/config.yml (20 by default, null for no limit) times longer than they are short are left out and their pages named in the findings",
            "pdf_writeback": true,
            "html_import": "HTML (.html/.htm): the title and blocks (headings, paragraphs, list items, table cells) with white space collapsed as browsers show it; tables with rows, grid columns, colspan/rowspan merges and thead/th header rows; tables holding tables read as frames; the body is the <main> or role=main element when the page has one, and nav and the navigation, banner, contentinfo and search landmarks are left out; each block's position gives its kind, the h1-h6 headings it is under and its lines and bytes in the original (not for UTF-16 and ISO-2022-JP), which search titles and citations use; <img> is recorded in images (block cell, src, alt) and pictures held as data URLs, or named by a relative path and lying in the sources folder or a picture_folders folder (of .arp/config.yml inside the project, or of the untracked .arp/local.yml on this machine), are saved as assets with OCR on import; CSS, scripts, input fields, selects and text areas (the text of buttons and labels is), pictures on other sites, svg/math and hidden elements are not read, though tab panels (role=tabpanel) are and text CSS hides is",
            "html_writeback": "only the characters an edit changes are rewritten, in the original's encoding, and every other byte is kept; line breaks are written as <br>; characters the encoding lacks, white space HTML would not show and edits across the paragraphs of a table cell are refused; the output is read back to check",
            "html_row_operations": "documents rows insert/delete copy and delete paragraphs, list items and table rows; a list or table whose rows are all deleted is deleted; rows in cells spanning rows and text that is not a whole element are refused",
            "html_links": "each block's <a href> is extracted as links (cell, url, text) and the names links point to (id, name of a) as anchors; documents link-check resolves the links of adopted HTML documents to the imported document and cell they point to, and reports missing pages and anchors, files with no adopted document and root-relative paths",
            "html_encodings": "read from the byte order mark, else <meta charset> or http-equiv, else UTF-8; written back in UTF-8, Shift_JIS, EUC-JP and the other single-byte and ASCII-compatible encodings; UTF-16 and ISO-2022-JP are read only",
            "text_import": true,
            "markdown_import": true,
            "markdown_structure": true,
            "source_change_tracking": true,
            "csv_import": true,
            "tsv_import": true,
            "native_text_writeback": false,
            "native_text_encodings": ["UTF-8", "UTF-8-BOM"],
            "document_input_formats": document_source::input_formats(),
            "document_output": "export writes the same format as the source (Office/PDF/HTML only; native text uses direct editing and re-import); documents transform writes the content as a new docx, xlsx, pptx or md file",
            "text_run_writeback": true,
            "noncell_extraction": true,
            "ocr": true,
            "ocr_mending": "the words read of an image are mended: a metafile's own strings take their place, the labels of diagrams, screens and charts are read again each by itself several ways and the reading most agree on is taken (one the document writes elsewhere before others), and letters alike are told by the script of those beside them, else by the words they write: those built into arp4, those the document writes and those .arp/ocr-words.yml lists (documents ocr-words lists the words of the adopted documents to add)",
            "picture_structure": "what imported images show besides words: shapes and the lines joining them (from EMF, WMF and SVG records, else estimated from pixels), shapes in shapes, boxes to tick, marked words, chart values, screen controls and the kind of picture; on Windows, SVG everywhere",
            "pptx_drawing_extraction": "shapes, pictures (saved as assets), connectors, groups and graphic frames with places on the slide in points, fill, line and placeholder",
            "search_similar": "where the folder search-model beside the executable holds the Ruri v3 30m model, a search no passage holds the words of also returns the passages nearest it in meaning (similar), found by arp4 itself with no other library; the index then holds a vector for each passage",
            "ocr_engine": "Windows.Media.Ocr and, where the folder ocr beside the executable holds them, the PP-OCRv6 models, run by arp4 itself with no other library (imported Excel, Word and PowerPoint images on Windows); ocr_engine of .arp/config.yml chooses auto, windows or ppocr"
        },
        "limitations": ["Excel supports scalar/structural writeback, renaming table columns and totals labels from their cells (structured references follow), replacing existing formulas and giving formulas to cells the original leaves empty or operations insert (file notation with _xlfn. prefixes; spilling functions, LET/LAMBDA, # and @ are refused) and PNG insertion. Windows OCR runs automatically on imported Excel, Word and PowerPoint image assets; unsupported images retain an unavailable reason. Word (DOCX/DOCM/DOTX/DOTM) and PPTX lay paragraphs and table cells out as rows and edit the runs a change touches; Word field codes are extracted read-only and field results are read-only because Word recalculates them; plain text content controls bound to document data write the data and the controls sharing it. Import skips originals that open only with their protection removed and leaves them as they are: encrypted Office files, PDFs that need a password to open and cover pages wrapping an encrypted document (sensitivity labels, IRM); documents protected lists them. documents unprotect, run once the user approves, or import where protected_originals of .arp/config.yml is unprotect, removes the encryption of Office originals and saves them unencrypted (passwords from --password-stdin; IRM and sensitivity labels only by desktop Office on Windows with the right to remove them); encrypted PDFs are not decrypted, and PDFs restricted only against editing or printing are read but not written back; binary (.xls/.xlsb/.xlt/.doc/.dot/.ppt/.pot/.pps) files are rejected with resave guidance unless documents convert, run once the user approves, or import where binary_originals of .arp/config.yml is convert, has desktop Office on Windows save them as Open XML in their place (macro-enabled when they hold macros; the binary file is not kept); Strict Open XML files are rejected with resave guidance. Excel chart, dialog and macro sheets are not extracted and are preserved unchanged; print settings and chart XML are extracted read-only, while ActiveX binary parts are inventoried by hash; row/column edits move notes, threaded comments, form controls and embedded objects, leave the cell addresses in VBA code as they are and so need --vba-unchanged on workbooks with a VBA project, and are rejected for workbooks with macro or dialog sheets, ActiveX controls or, on the sheet edited, cells mapped to XML elements, where a data connection parameter or a published web page reads cells they move, and where Excel itself refuses them (table header/totals rows, cutting through pivot tables or array formulas); PDF lays the strings its pages draw out as rows, columns and tables from where they are drawn, the rulings and, in a tagged PDF, the structure tree, and edits the strings a change touches in their original font encodings; spaces and line breaks that come from where strings are placed cannot be edited. HTML (.html/.htm) lays the title, blocks and tables out as Word text, writes back only the characters an edit changes in the original's encoding and takes paragraph, list item and table row insertions and deletions; CSS is not interpreted, scripts, input fields, selects and text areas are not read, pictures are kept as assets with OCR (data URLs and files the page names by a relative path in the sources folder or a configured picture folder, as they are on import), and UTF-16 and ISO-2022-JP originals are read only. Exports retain the source format; documents transform writes the content, not the look, of a document as a new Word, Excel, PowerPoint or Markdown file: formulas are written as text, diagrams as lists of their shapes and lines, drawings without text and charts are left out, Excel files get no pictures, fonts, colours, sizes and positions of the original are not carried, Word headings and lists are written as plain paragraphs, and how a PowerPoint slide fills is estimated, so the new file needs a look before it is used. PDF page insertion/deletion (Word and PowerPoint paragraphs and table rows take row operations; PowerPoint slides are copied, with their notes but not their comments, added from a slide layout with empty placeholders, deleted, moved in the show order (custom shows keep their order) and hidden or shown with slide operations; deletion is refused while another slide links to a deleted slide or a custom show would be left empty), OCR for PDF images, PDF Form XObject text, annotations, slide masters are not supported, Excel shapes are edited in their text and fonts, and moved, sized and given a placement outside groups, and PowerPoint shapes holding the slide's text are not deleted (PowerPoint shapes, PNG pictures and connectors between rectangles, rounded rectangles and ellipses are changed, added and deleted with shape operations) (slide notes are extracted and written back as notes-N). Text edits require visual layout review; Word and PowerPoint edits may add, remove or replace line breaks and tabs within a paragraph but cannot split or join paragraphs, and PDF rejects line breaks/tabs; PDF does not reflow text and rejects unavailable font characters. Structural edits move references like Excel does: formulas on every sheet, defined names, conditional formats, validations, tables, pivot sources, chart series, sparklines, merges, column widths and drawing anchors; Excel performs recalculation. Content rows and columns an operation adds are keyed <operation ID>-<n>; values a grown merge would hide are rejected. Specifications use agent-authored models and Markdown rendering; semantic completeness requires review. Empty-Windows acceptance remains unverified."]
    })
}

#[cfg(test)]
mod tests {
    /// A contract read alone is the one all contracts read together give.
    #[test]
    fn a_contract_read_alone_is_the_one_read_with_the_others() {
        let schemas = super::schemas();
        for (name, schema) in schemas.as_object().unwrap() {
            assert_eq!(super::schema(name).as_ref(), Some(schema), "{name}");
        }
        assert!(super::schema("no such contract").is_none());
    }
}
