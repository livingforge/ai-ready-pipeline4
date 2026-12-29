//! The values of the program that the handwritten documents restate within a
//! sentence: each value with where it comes from and every place that states
//! it. A place is the file and the words before and after the value.
//!
//! To restate a value in one more place, add the place under the value. To
//! restate a new value, give it a name in the program if it has none.
use super::{
    Tree,
    facts::{Documents, codes, extensions},
    separated,
    source::Source,
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::Value;
use std::{fs, path::Path};

const CLI: &str = "docs/reference/cli.md";
const SPECIFICATIONS: &str = "docs/reference/specifications.md";
const DOCUMENTS: &str = "docs/guides/documents.md";
const LAYOUT: &str = "docs/guides/repository-layout.md";
const SEARCH: &str = "docs/guides/document-search.md";
const SEARCH_MANUAL: &str = "docs/guides/document-search-manual.md";
const STRUCTURE: &str = "docs/guides/document-structure.md";
const WORKFLOW: &str = "docs/guides/semantic-workflow.md";
const RUNNERS: &str = "docs/guides/semantic-runners.md";
const BRIEF: &str = "docs/guides/AGENT_BRIEF.md";
const AGENTS: &str = "docs/guides/custom-agents.md";
const SECURITY: &str = "SECURITY.md";
const ROLES: &str = "docs/design/agent-roles.md";
const REQUIREMENTS: &str = "docs/development/requirements-and-design.md";
const TESTS: &str = "docs/development/test-strategy.md";
const SHARED_READING: &str = "surface/shared/reading.md";
const SHARED_DATA: &str = "surface/shared/data.md";
const S_EXCEL: &str = "surface/skills/arp4-edit/references/excel-edits.md";
const S_FORMATS: &str = "surface/skills/arp4/references/formats.md";
const S_IMPORT: &str = "surface/skills/arp4/references/import.md";
const S_REGISTRY: &str = "surface/skills/arp4-spec/references/registry.md";
const S_LAYOUT: &str = "surface/skills/arp4-edit/references/layout-edits.md";
const S_READING: &str = "surface/skills/arp4/references/reading.md";
const S_RESPONSES: &str = "surface/skills/arp4/references/responses.md";
const S_SCRIPT: &str = "surface/skills/arp4-edit/references/script-edits.md";
const S_SLIDES: &str = "surface/skills/arp4-edit/references/slide-edits.md";
const S_STRUCTURE: &str = "surface/skills/arp4/references/structure.md";
const S_TASKS: &str = "surface/skills/arp4-spec/references/task-replies.md";
const S_VALUES: &str = "surface/skills/arp4-edit/references/value-edits.md";
const S_WORKFLOW: &str = "surface/skills/arp4-spec/references/workflow-cli.md";
const S_WRITEBACK: &str = "surface/skills/arp4-edit/references/writeback.md";
const P_SPECIFICATIONS: &str = "surface/prompts/specifications.md";

/// Where the values come from.
struct Program<'a> {
    source: &'a Source,
    tree: &'a Tree,
    cli: &'a clap::Command,
    root: &'a Path,
}

impl Program<'_> {
    fn number(&self, file: &str, name: &str) -> Result<u64> {
        self.source.number(file, name)
    }

    fn plain(&self, file: &str, name: &str) -> Result<String> {
        Ok(self.number(file, name)?.to_string())
    }

    /// The number with a comma at every thousand.
    fn grouped(&self, file: &str, name: &str) -> Result<String> {
        Ok(grouped(self.number(file, name)?))
    }

    fn kib(&self, file: &str, name: &str) -> Result<String> {
        whole(self.number(file, name)?, 1024, name)
    }

    fn mib(&self, file: &str, name: &str) -> Result<String> {
        whole(self.number(file, name)?, 1024 * 1024, name)
    }

    /// The first number written in the constant: a decimal, or the seconds of
    /// a duration.
    fn first(&self, file: &str, name: &str) -> Result<String> {
        Ok(self.source.numbers(file, name)?.swap_remove(0))
    }

    fn texts(&self, file: &str, name: &str) -> Result<Vec<String>> {
        self.source.texts(file, name)
    }

    /// The commands the variants between `from` and `to` of `file` are.
    fn commands(&self, group: &str, file: &str, from: &str, to: &str) -> Result<Vec<String>> {
        let found = self
            .source
            .found(file, from, to, r"\bWorkflowCommand::([A-Za-z]+)")?;
        let names: Vec<_> = found.iter().map(|name| separated(name, '-')).collect();
        for name in &names {
            ensure!(
                self.tree.contains_key(&format!("{group} {name}")),
                "{file} names {group} {name}, which is no command"
            );
        }
        Ok(names)
    }

    fn command(&self, path: &str) -> Result<&clap::Command> {
        path.split_whitespace().try_fold(self.cli, |command, name| {
            command
                .find_subcommand(name)
                .with_context(|| format!("no command {path}"))
        })
    }

    fn option(&self, path: &str, option: &str) -> Result<&clap::Arg> {
        self.command(path)?
            .get_arguments()
            .find(|argument| argument.get_long() == Some(option))
            .with_context(|| format!("{path} takes no --{option}"))
    }

    /// What `path` takes for `--option` left out.
    fn default(&self, path: &str, option: &str) -> Result<String> {
        let values = self.option(path, option)?.get_default_values();
        ensure!(values.len() == 1, "{path} --{option} has no default");
        Ok(values[0].to_string_lossy().into_owned())
    }

    /// The values `path` takes for `--option`.
    fn choices(&self, path: &str, option: &str) -> Result<Vec<String>> {
        let values: Vec<_> = self
            .option(path, option)?
            .get_possible_values()
            .iter()
            .filter(|value| !value.is_hide_set())
            .map(|value| value.get_name().to_owned())
            .collect();
        ensure!(!values.is_empty(), "{path} --{option} takes any value");
        Ok(values)
    }

    /// The commands directly below `path`, in the order of its help.
    fn below(&self, path: &str) -> Result<Vec<String>> {
        Ok(self
            .command(path)?
            .get_subcommands()
            .filter(|command| !command.is_hide_set() && command.get_name() != "help")
            .map(|command| command.get_name().to_owned())
            .collect())
    }

    /// What `pattern` finds in a file beside the program, which a source
    /// distribution may leave out.
    fn beside(&self, file: &str, pattern: &str) -> Result<Vec<String>> {
        let path = self.root.join(file);
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(path)?;
        let found: Vec<_> = Regex::new(pattern)?
            .captures_iter(&text)
            .map(|found| found[1].to_owned())
            .collect();
        ensure!(!found.is_empty(), "{file} holds no {pattern}");
        Ok(found)
    }
}

/// The value of `contract` at `pointer`.
fn stated(contract: &Value, pointer: &str) -> Result<Value> {
    contract
        .pointer(pointer)
        .cloned()
        .with_context(|| format!("no {pointer} in the contract"))
}

fn names(contract: &Value, pointer: &str) -> Result<Vec<String>> {
    Ok(serde_json::from_value(stated(contract, pointer)?)?)
}

fn whole(number: u64, unit: u64, name: &str) -> Result<String> {
    ensure!(
        number.is_multiple_of(unit),
        "{name} is no whole number of {unit}"
    );
    Ok(grouped(number / unit))
}

fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A share as whole parts of `of`: 0.15 of 100 is 15.
fn share(decimal: &str, of: f64) -> Result<String> {
    let parts = decimal.parse::<f64>()? * of;
    ensure!(
        (parts - parts.round()).abs() < 1e-9,
        "{decimal} is no whole share of {of}"
    );
    Ok(format!("{}", parts.round()))
}

/// Brings every value in step.
pub fn update(
    documents: &mut Documents,
    tree: &Tree,
    cli: &clap::Command,
    source: &Source,
) -> Result<()> {
    let program = Program {
        source,
        tree,
        cli,
        root: documents.root,
    };
    responses(documents, &program)?;
    originals(documents, &program)?;
    edits(documents, &program)?;
    writeback(documents, &program)?;
    records(documents, &program)?;
    search(documents, &program)?;
    pictures(documents, &program)?;
    structure(documents, &program)?;
    workflow(documents, &program)?;
    specifications(documents, &program)?;
    development(documents, &program)
}

/// The responses, their pages and what the caches keep.
fn responses(documents: &mut Documents, program: &Program) -> Result<()> {
    let main = "main.rs";
    let response = "response.rs";
    documents.put(
        &program.kib(response, "MAX_RESPONSE_BYTES")?,
        &[
            (CLI, "通常の応答は改行を含め最大", " KiB"),
            (SHARED_READING, "は1行JSON（最大", " KiB"),
            (S_RESPONSES, "- 通常応答は最大", " KiB"),
            (S_RESPONSES, "CLIの応答は最大", " KiB"),
            (SEARCH, "1回だけ返します。通常表示の", " KiB上限"),
            (SEARCH, "一括応答全体を通常表示の", " KiBに"),
            (SECURITY, "応答は全体で ", " KiB"),
            (REQUIREMENTS, "応答全体は ", "KiB"),
        ],
    )?;
    documents.put(
        &program.kib(response, "ITEM_BYTES")?,
        &[
            (CLI, "各一覧項目は約", " KiB"),
            (SEARCH, "1件が", " KiBを超える"),
            (SECURITY, " KiB、1項目 ", " KiB"),
            (REQUIREMENTS, "KiB、1項目は ", "KiB"),
        ],
    )?;
    documents.put(
        &program.kib(response, "READING_ITEM_BYTES")?,
        &[
            (CLI, "のセル・要素・表の記録は約", " KiB"),
            (SECURITY, "`elements-read` は1項目 ", " KiB"),
            (REQUIREMENTS, "KiB（セル・要素の読み取りは ", "KiB"),
        ],
    )?;
    documents.put(
        &program.kib(response, "PAGE_BYTES")?,
        &[
            (SECURITY, " KiB、1ページ ", " KiB"),
            (REQUIREMENTS, "KiB）、1ページは ", "KiB"),
        ],
    )?;
    documents.put(
        &program.kib(response, "TABLE_BYTES")?,
        &[(SEARCH, "省きます。表の項目は", " KiBを超える")],
    )?;
    documents.put(
        &program.plain(response, "MESSAGE_BYTES")?,
        &[(CLI, "UTF-8境界で最大", "バイト")],
    )?;
    documents.put(
        &program.grouped(response, "MESSAGE_BYTES")?,
        &[
            (SECURITY, "文だけのエラーは ", " バイトまでで切り"),
            (REQUIREMENTS, "エラーの文だけは ", " バイトで切るか"),
        ],
    )?;
    documents.put(
        &program.kib(response, "REFUSAL_TEXT_BYTES")?,
        &[
            (SECURITY, "`error.traceback` は ", " KiB を超えると"),
            (REQUIREMENTS, "拒否では ", " KiB を超える中ほど"),
            (CLI, "`error.traceback` は約", " KiBを超えると"),
        ],
    )?;
    documents.put(
        &program.plain(response, "DEFAULT_ITEMS")?,
        &[
            (CLI, "既定は最大", "件（"),
            (S_RESPONSES, "`summary` が全体、`items` が最大", "件。"),
            (SEARCH_MANUAL, "既定では1回に", "件（`--places`"),
        ],
    )?;
    let places = "documents/search/places.rs";
    let excerpt = program.plain(places, "EXCERPT_CHARS")?;
    documents.put(
        &excerpt,
        &[(SEARCH, "その前後の文字（", "字まで。切ったところは")],
    )?;
    let name = program.plain(places, "ROW_NAME_CHARS")?;
    documents.put(
        &name,
        &[
            (SEARCH, "項目名のような短い文字（", "字まで）だけ"),
            (SEARCH, "最も長い文（", "字を超えるもの）"),
        ],
    )?;
    let most = program.plain(response, "MOST_ITEMS")?;
    documents.put(
        &most,
        &[
            (CLI, "`--limit` で1〜", "件に"),
            (CLI, "`documents search --places` は", "件、"),
            (SEARCH_MANUAL, "（`--places` では", "件）を返します"),
            (CLI, "調整できる（", "を超える値は"),
            (CLI, "を超える値は", "とみなす"),
            (S_READING, "`--limit` で件数を絞れる。", "を超える指定は"),
            (SEARCH, "1ページは最大", "件です（`--limit` で減らせます）"),
            (S_READING, "を超える指定は", "として読む"),
        ],
    )?;
    documents.put(
        &format!("1..{most}"),
        &[(S_RESPONSES, "。`--limit ", "` で件数を指定できる")],
    )?;
    documents.put(
        &program.plain(response, "STATUS_ITEMS")?,
        &[
            (CLI, "（check/statusは", "件、"),
            (CLI, "対象のページ（既定で最大", "行）"),
            (
                S_RESPONSES,
                "（`--include-hashes` の行は常に `items`）。1ページは最大",
                "行で、",
            ),
        ],
    )?;
    documents.put(
        &codes(program.texts(response, "FIRST")?, "・"),
        &[(CLI, "応答のメンバーは、結果を示す ", " を先頭に")],
    )?;
    documents.put(
        &codes(program.texts(response, "LAST")?, "・"),
        &[(CLI, "を先頭に、件数の多い ", " を末尾に")],
    )?;
    documents.put(
        &program.plain(main, "LOG_NOT_WRITTEN")?,
        &[
            (
                CLI,
                "`operation_log_not_written` のJSONを1行だけ標準エラーに返し、終了コードは",
                "になる",
            ),
            (
                REQUIREMENTS,
                "処理は終わったが操作ログを書けなかった場合は",
                "です",
            ),
        ],
    )?;
    documents.put(
        &program.plain(main, "RESPONSE_VERSION")?,
        &[(CLI, "`doctor.cli.response_version: ", "`")],
    )?;
    let own = program.commands(
        "spec workflow",
        "spec_command.rs",
        "let status_view = !matches!(",
        ");",
    )?;
    documents.put(
        &own.join("/"),
        &[(CLI, "最大16 KiB（workflowの", "と `spec structure`")],
    )?;

    // What the caches of a project keep.
    let inspection = "documents/inspection.rs";
    documents.put(
        &program.plain("documents/result_cache.rs", "KEPT")?,
        &[(CLI, "種類ごとに新しい", "件まで残す")],
    )?;
    documents.put(
        &program.plain("document_structure.rs", "INFERRED_KEPT")?,
        &[(CLI, "検索索引の更新で再利用する（新しい", "件まで）")],
    )?;
    documents.put(
        &program.plain(inspection, "SUMMARIES_KEPT")?,
        &[(CLI, "それらが同じ間は再利用する（新しい", "件まで）")],
    )?;
    documents.put(
        &program.plain("specifications/mod.rs", "ASSESSED_KEPT")?,
        &[(CLI, "ページ送りで再利用する（新しい", "件まで）")],
    )?;
    documents.put(
        &program.plain(inspection, "KNOWN_KEPT")?,
        &[(CLI, "プログラムごとに記録する（新しい", "件まで）")],
    )
}

/// The formats import reads, and how large an original may be.
fn originals(documents: &mut Documents, program: &Program) -> Result<()> {
    use arp4_cli::document_source as formats;
    let source = "document_source.rs";
    documents.put(
        &extensions(&formats::input_formats()),
        &[(DOCUMENTS, "- 対応する取り込みは ", " です。")],
    )?;
    documents.put(
        &extensions(formats::EXCEL_FORMATS),
        &[
            (S_FORMATS, "- 対象は ", " のセル値・数式原文"),
            (DOCUMENTS, "| Excel (", ") | セル値"),
        ],
    )?;
    documents.put(
        &extensions(formats::WORD_FORMATS),
        &[(DOCUMENTS, "| Word (", ") | 段落")],
    )?;
    documents.put(
        &extensions(formats::POWERPOINT_FORMATS),
        &[(DOCUMENTS, "| PowerPoint (", ") | スライド本文")],
    )?;
    documents.put(
        &extensions(formats::HTML_FORMATS),
        &[(DOCUMENTS, "| HTML (", ") | ")],
    )?;
    let written = |formats: &[&str]| {
        formats
            .iter()
            .map(|format| format!(".{format}"))
            .collect::<Vec<_>>()
            .join("/")
    };
    documents.put(
        &written(formats::WORD_FORMATS),
        &[(STRUCTURE, "Word（", "）、PPTX")],
    )?;
    documents.put(
        &written(formats::EXCEL_FORMATS),
        &[(STRUCTURE, "Excel（", "）は、Excelテーブル定義")],
    )?;
    documents.put(
        &written(formats::HTML_FORMATS),
        &[(STRUCTURE, "HTML（", "）は表または")],
    )?;

    let limits = arp4_cli::schema("project-config").context("project-config contract")?;
    let default = |pointer: &str| -> Result<String> {
        Ok(stated(&limits, pointer)?.to_string().replace(".0", ""))
    };
    let text = default("/properties/max_text_original_mib/default")?;
    let most = default("/properties/max_text_original_mib/maximum")?;
    documents.put(
        &text,
        &[
            (S_FORMATS, "（BOM可、既定で最大", " MiB"),
            (DOCUMENTS, "取り込めるのは既定で", " MiBまで"),
            (DOCUMENTS, "HTMLと同じく既定で", " MiBまで"),
            (LAYOUT, "`.htm`）は、既定で", " MiBまで"),
            (LAYOUT, "# 原本1件のMiB。既定は ", "。最大"),
            (SECURITY, "テキストと HTML は既定で ", " MiB まで"),
        ],
    )?;
    documents.put(
        &most,
        &[
            (LAYOUT, "`max_text_original_mib`（MiB単位の整数、1〜", "）"),
            (LAYOUT, "# 原本1件のMiB。既定は 128。最大 ", "\n"),
        ],
    )?;
    let slender = default("/properties/assets/properties/max_aspect_ratio/default")?;
    documents.put(
        &slender,
        &[
            (DOCUMENTS, "長辺が短辺の", "倍を超える"),
            (LAYOUT, "長辺が短辺の", "倍を超える"),
            (LAYOUT, "# 長辺と短辺の比。既定は ", "。null"),
            (S_FORMATS, "長辺が短辺の", "倍を超える"),
        ],
    )?;
    documents.put(
        &default("/properties/assets/properties/max_picture_mib/default")?,
        &[
            (LAYOUT, "Word文書の画像は、既定で", " MiBまで"),
            (SECURITY, "HTML と Word の画像は、既定で ", " MiB"),
        ],
    )?;
    documents.put(
        &program.mib(source, "MAX_BYTES")?,
        &[
            (SECURITY, "展開後の合計は ", " MiB まで"),
            (SECURITY, "Word・PowerPoint・PDF は ", " MiB まで"),
            (SECURITY, "原本全体の上限（", " MiB）"),
        ],
    )?;
    documents.put(
        &program.mib(source, "MAX_PART_BYTES")?,
        &[
            (SECURITY, "Excel の1部品は ", " MiB まで"),
            (SECURITY, "Excel の1部品の上限（", " MiB）"),
            (SECURITY, "PowerPoint の画像が ", " MiB を超えれば"),
        ],
    )?;
    documents.put(
        &program.grouped(source, "MAX_PARTS")?,
        &[(SECURITY, "| Office 文書（ZIP） | 部品は ", " 個まで")],
    )?;
    documents.put(
        &program.mib(source, "MAX_PAGE")?,
        &[(SECURITY, "ページの内容のストリームは展開後 ", " MiB まで")],
    )?;
    documents.put(
        &program.grouped(source, "MAX_PAGES")?,
        &[(
            SECURITY,
            "画像のデータは展開後 512 MiB まで、",
            " ページまで",
        )],
    )?;
    documents.put(
        &whole(
            program.number("document_source/pdf_images.rs", "MAX_PIXELS")?,
            100_000_000,
            "MAX_PIXELS",
        )?,
        &[(SECURITY, " ページまで、画像は", "億画素まで")],
    )?;
    documents.put(
        &program.plain(source, "NOTED")?,
        &[(DOCUMENTS, "（先頭の", "件と残りの件数")],
    )?;

    // Text originals.
    let native = "native_text.rs";
    let lines = program.grouped(native, "MOST_LINES")?;
    documents.put(
        &lines,
        &[
            (DOCUMENTS, "TXT・Markdownは最大", "行、"),
            (S_FORMATS, "TXT/Markdownは最大", "行、"),
        ],
    )?;
    let fields = format!(
        "{}列・{}",
        program.grouped(native, "MOST_COLUMNS")?,
        program.grouped(native, "MOST_FIELDS")?
    );
    documents.put(
        &fields,
        &[
            (DOCUMENTS, "CSV・TSVは最大", "フィールドです"),
            (S_FORMATS, "行、CSV/TSVは", "フィールド"),
        ],
    )?;
    documents.put(
        &program.plain("text_conversion.rs", "SAMPLE_LINES")?,
        &[
            (CLI, "ASCII以外を含む先頭", "行"),
            (DOCUMENTS, "ASCII以外を含む先頭", "行（`sample`）"),
        ],
    )?;
    let skipped: Vec<_> = program
        .texts("document_source/html.rs", "CHROME")?
        .iter()
        .map(|role| format!("`\"{role}\"`"))
        .collect();
    documents.put(
        &skipped.join("・").replacen('`', "`role=", 1),
        &[(DOCUMENTS, "どの場合も `<nav>` と ", " の要素は除きます")],
    )?;

    // Slides and what a PDF draws.
    let fonts = "document_source/slide_fonts.rs";
    let body = program.source.numbers(fonts, "BODY_POINTS")?;
    documents.put(
        &format!("{}〜{}", body[0], body[body.len() - 1]),
        &[(DOCUMENTS, "本文は段落レベルごとに", "ポイント、ノート")],
    )?;
    for (name, before, after) in [
        (
            "TITLE_POINTS",
            "PowerPointの既定（タイトル",
            "ポイント、本文は",
        ),
        ("NOTES_POINTS", "ポイント、ノート", "ポイント、その他"),
        ("OTHER_POINTS", "ポイント、その他", "ポイント）を使います"),
    ] {
        documents.put(&program.first(fonts, name)?, &[(DOCUMENTS, before, after)])?;
    }
    let images = "document_source/pdf_images.rs";
    let figures = "document_source/pdf_figures.rs";
    for (file, name, before, after) in [
        (images, "MIN_INLINE_SIDE", "短い辺が", "画素未満か"),
        (images, "MIN_INLINE_PIXELS", "画素未満か", "画素未満のもの"),
        (
            figures,
            "MIN_SHAPES",
            "水平・垂直の線と塗りが",
            "個以上あり",
        ),
        (
            figures,
            "GAP",
            "枠でもないまとまりを図とし、",
            "ポイント以内に描かれた",
        ),
        (
            figures,
            "BOXES",
            "角の先へ続かない箱が",
            "個以上あるまとまり",
        ),
        (figures, "MIN_SIDE", "短辺が", "ポイント未満"),
    ] {
        documents.put(&program.first(file, name)?, &[(DOCUMENTS, before, after)])?;
    }

    // Office, which converts binary formats and removes protection.
    let stages = program.source.variants("office_conversion.rs", "Stage")?;
    documents.put(&codes(&stages, " / "), &[(CLI, "`stage` に段階 ", "）")])?;
    documents.put(
        &codes(&stages, "・"),
        &[(S_FORMATS, "失敗した段階（", "）を示す")],
    )?;
    let session = "office_session.rs";
    let wait = program.number(session, "TIMEOUT")?;
    let more: u64 = program.first(session, "START")?.parse()?;
    documents.put(
        &wait.to_string(),
        &[
            (SECURITY, "原本1件につき ", " 秒"),
            (SECURITY, "題名のない画面は見分けられず、", " 秒"),
        ],
    )?;
    documents.put(
        &(wait + more).to_string(),
        &[(SECURITY, "Office の起動に ", " 秒")],
    )?;
    documents.put(
        &program.first(session, "STANDING")?,
        &[
            (SECURITY, "題名のある同じ画面が ", " 秒"),
            (REQUIREMENTS, "画面が ", " 秒出たまま"),
        ],
    )?;
    documents.put(
        &program.plain("excel/calculation.rs", "TIMEOUT_SECONDS")?,
        &[(SECURITY, "、計算は ", " 秒")],
    )?;

    // The functions an edit is refused for: they reach outside the document.
    documents.put(
        &codes(
            program.texts("excel/formula_syntax.rs", "OUTSIDE_FUNCTIONS")?,
            "・",
        ),
        &[
            (LAYOUT, "DDEのリンク、関数 ", "、セルからURL"),
            (SECURITY, "DDE のリンク、関数 ", "、セルから URL"),
            (SHARED_DATA, "共有フォルダ、DDE、関数 ", "）はCLIが拒否する"),
        ],
    )
}

/// The limits, defaults and choices of the edit commands.
fn edits(documents: &mut Documents, program: &Program) -> Result<()> {
    documents.put(
        &program.plain("main.rs", "MOST_STEPS")?,
        &[(CLI, "一度に実行できるのは", "手順まで")],
    )?;
    documents.put(
        &codes(program.texts("edit_steps.rs", "OF_THE_PLAN")?, "・"),
        &[
            (
                S_LAYOUT,
                "繰り返すオプションはリスト）。",
                " は手順には書かない",
            ),
            (
                CLI,
                "文書と書き込みの有無は手順書全体で決めるため、",
                " は手順に書けません",
            ),
        ],
    )?;
    documents.put(
        &program.plain("documents/sheet_edit.rs", "ROW_VALUES")?,
        &[(CLI, "その左から", "つの値")],
    )?;
    documents.put(
        &program.plain("documents/visual_elements.rs", "CELLS_LISTED")?,
        &[(S_LAYOUT, "`cells` の `before`・`after`。各", "件までで")],
    )?;
    documents.put(
        &program.plain("excel/formatting.rs", "STRIPED_ROWS")?,
        &[(CLI, "塗りと罫線のほかは同じ書式の行が", "行以上")],
    )?;

    // Tables.
    let table = "documents/table_add.rs";
    documents.put(
        &program.plain(table, "MOST_ROWS")?,
        &[
            (CLI, "一度に置けるデータ行は", "行まで"),
            (CLI, "一度に足せる記録は", "件まで"),
            (S_EXCEL, "一度に置けるデータ行は", "行まで"),
        ],
    )?;
    documents.put(
        &program.plain(table, "LISTED_CELLS")?,
        &[(CLI, "重なるセル（先頭", "件")],
    )?;
    documents.put(
        &program.texts(table, "HEADING_FILL")?[0],
        &[(CLI, "見出し行は太字・塗り（", "）")],
    )?;
    documents.put(
        &program.texts("excel/made_tables.rs", "TABLE_STYLE")?[0],
        &[
            (CLI, "（省略時 `", "`"),
            (S_EXCEL, "（省略時は `", "`）を指定できる"),
        ],
    )?;
    documents.put(
        &program.plain("excel/table_labels.rs", "MAX_COLUMN_NAME")?,
        &[(DOCUMENTS, "列名は空でない", "文字以内")],
    )?;

    // Values, formats and formulas.
    let values = "documents/value_edit.rs";
    documents.put(
        &program.plain(values, "ISOLATED_EDITS")?,
        &[
            (CLI, "`writeback_refused` では、", "件以内"),
            (S_VALUES, "（原本の書き戻し処理が拒否。", "件以内"),
        ],
    )?;
    documents.put(
        &program.plain(values, "WRITTEN_LISTED")?,
        &[(S_VALUES, "書いたとおりなので載らない。最大", "件で")],
    )?;
    documents.put(
        &program.first("excel/fit.rs", "NARROW")?,
        &[(CLI, "全角1文字を1em、その他を", "em")],
    )?;
    documents.put(
        &codes(program.texts("documents/option_values.rs", "STYLES")?, "・"),
        &[(CLI, "線は ", "（`none` は線を消す）")],
    )?;
    documents.put(
        &codes(arp4_cli::fonts::MARKS, "・"),
        &[(S_VALUES, "`color` に加えて ", "（`true` で付け")],
    )?;

    // Sheets.
    let sheet = "excel/sheet_add.rs";
    documents.put(
        &program.plain(sheet, "MOST_NAME")?,
        &[(CLI, "シート名は", "文字まで")],
    )?;
    let refused = program.texts(sheet, "NOT_IN_NAMES")?[0].replace("\\\\", "\\");
    let refused: Vec<_> = refused.chars().map(String::from).collect();
    documents.put(
        &refused.join(" "),
        &[(CLI, "空白だけではなく、`", "` を含まず")],
    )?;
    documents.put(
        &program.texts(sheet, "KEPT_NAME")?[0],
        &[(CLI, "Excelが使う `", "` ではなく")],
    )?;

    // Shapes and pictures.
    let geometry = ("documents drawings add", "geometry");
    documents.put(
        &program.choices(geometry.0, geometry.1)?.join("|"),
        &[
            (CLI, "`--geometry ", "`"),
            (S_EXCEL, "`--geometry ", "`（既定は"),
        ],
    )?;
    documents.put(
        &program.default(geometry.0, geometry.1)?,
        &[
            (CLI, "`: 既定は `", "`"),
            (S_EXCEL, "`（既定は `", "`）、文字の書式"),
        ],
    )?;
    let line = program.number("excel/drawings.rs", "LINE_EMU")? as f64 / 12700.0;
    documents.put(&line.to_string(), &[(CLI, "黒の枠線（", "ポイント")])?;
    documents.put(
        &program.plain("documents/picture_edit.rs", "STRETCHED")?,
        &[(CLI, "縦横比が", "%を超えて")],
    )?;
    for (command, option, file, before, after) in [
        (
            "documents drawings add",
            "horizontal",
            S_EXCEL,
            "文字の位置は `--horizontal ",
            "`・`--vertical",
        ),
        (
            "documents drawings add",
            "vertical",
            S_EXCEL,
            "`・`--vertical ",
            "`、塗りと",
        ),
        (
            "documents drawings place",
            "placement",
            S_EXCEL,
            "動き方は `--placement ",
            "` で変える",
        ),
        (
            "documents cells insert",
            "shift",
            S_EXCEL,
            "`documents cells insert <文書ID> --sheet <シート> --range <範囲> --shift ",
            " --reason",
        ),
        (
            "documents cells delete",
            "shift",
            S_EXCEL,
            "`documents cells delete <文書ID> --sheet <シート> --range <範囲> --shift ",
            " --reason",
        ),
        (
            "documents validations set",
            "type",
            S_EXCEL,
            "`・`--type ",
            " --operator",
        ),
        (
            "documents validations set",
            "type",
            CLI,
            "`--type ",
            " --operator",
        ),
        (
            "documents validations set",
            "error-style",
            CLI,
            "`--error-style ",
            "`",
        ),
    ] {
        documents.put(
            &program.choices(command, option)?.join("|"),
            &[(file, before, after)],
        )?;
    }
    let operators = program.choices("documents validations set", "operator")?;
    ensure!(
        operators == program.choices("documents conditional-formats add", "cell-is")?,
        "the comparisons of a validation and of a condition differ, so one list cannot tell them"
    );
    documents.put(
        &codes(operators, "・"),
        &[(CLI, "比較の `--operator`・`--cell-is` は ", " です")],
    )?;
    documents.put(
        &program.plain("documents/object_edit.rs", "MOST_RULE")?,
        &[
            (CLI, "前後の引用符を含めて", "文字まで"),
            (CLI, "ブックの外に届くもの、", "文字を超える式"),
        ],
    )?;
    documents.put(
        &program.below("documents shapes")?.join("|"),
        &[
            (
                DOCUMENTS,
                "PPTXの図形は `documents shapes ",
                "` で変更します",
            ),
            (
                S_SLIDES,
                "PowerPointの図形は `documents shapes ",
                " <文書ID>",
            ),
        ],
    )?;
    documents.put(
        &program.first("documents/diagrams.rs", "DIGIT_PIXELS")?,
        &[(DOCUMENTS, "既定フォントの数字幅を", "ピクセルとして")],
    )?;
    documents.put(
        &program.plain("excel/vba.rs", "LISTED")?,
        &[(DOCUMENTS, "コード。先頭", "件で、全件数は")],
    )?;

    // Scripts.
    documents.put(
        &program.plain("script.rs", "MOST_SECONDS")?,
        &[(SECURITY, "実行時間の上限（", "秒）")],
    )
}

/// What export and render draw, and what apply tells.
fn writeback(documents: &mut Documents, program: &Program) -> Result<()> {
    let render = "documents/render.rs";
    let places = program.number(render, "RENDERED_PLACES")?;
    documents.put(
        &places.to_string(),
        &[
            (CLI, "離れたセルは行ごとに分け、", "か所まで"),
            (S_WRITEBACK, "描き、全体で", "枚まで"),
        ],
    )?;
    documents.put(
        &(places + 1).to_string(),
        &[(S_WRITEBACK, "に示される。Excelで", "枚目からの箇所は")],
    )?;
    documents.put(
        &program.plain(render, "RENDERED_PAGES")?,
        &[
            (CLI, "他の文書は先頭から", "ページまで"),
            (S_WRITEBACK, "PDFは先頭から", "ページまで"),
        ],
    )?;
    documents.put(
        &program.plain(render, "MOST_ROWS")?,
        &[(CLI, "表の見出しと一緒に、", "行まで")],
    )?;
    documents.put(
        &program.plain(render, "PLACE_ROWS")?,
        &[
            (S_WRITEBACK, "Excelは、変更が", "行以内"),
            (S_WRITEBACK, "（`rows`）だけを", "行ずつ"),
        ],
    )?;
    documents.put(
        &program.plain("main.rs", "WRITTEN_LISTED")?,
        &[
            (S_WRITEBACK, "変更前・変更後。最大", "件で"),
            (S_SCRIPT, "`error.written` が書いたセルの最初の", "件）"),
            (S_SCRIPT, "`written.edits` が書いたセル（最大", "件で"),
        ],
    )?;
    documents.put(
        &program.choices("documents transform", "to")?.join("|"),
        &[(DOCUMENTS, "形式は `--to ", "` で指定し")],
    )
}

/// The records ARP keeps in a project.
fn records(documents: &mut Documents, program: &Program) -> Result<()> {
    documents.put(
        &codes(program.texts("main.rs", "INTERNAL_RECORDS")?, "・"),
        &[(CLI, "抽出と行・列の識別の記録（", "）の変更は")],
    )?;
    let version = |contract: &str, pointer: &str| -> Result<String> {
        let schema = arp4_cli::schema(contract).with_context(|| contract.to_owned())?;
        let value = stated(
            &schema,
            &format!("{pointer}/properties/schema_version/const"),
        )?;
        Ok(value.as_str().map_or(value.to_string(), str::to_owned))
    };
    documents.put(
        &version("content", "")?,
        &[(LAYOUT, "本文（`content`）は", "、")],
    )?;
    documents.put(
        &version("document-layout", "")?,
        &[
            (LAYOUT, "（`document-layout`）は", "、"),
            (DOCUMENTS, "`layout.yml` は版", "で、"),
        ],
    )?;
    documents.put(
        &version("extraction", "")?,
        &[
            (LAYOUT, "抽出結果（`extraction`）は", "、"),
            (DOCUMENTS, "抽出結果のセル（版", "）は"),
        ],
    )?;
    let defaults = program.source.found(
        "extraction.rs",
        "fn drawing_defaults(",
        "\n}",
        r#"\("([a-z_]+)","#,
    )?;
    documents.put(
        &codes(defaults, "・"),
        &[(DOCUMENTS, "空の一覧の ", "）を保存しません")],
    )?;
    documents.put(
        env!("CARGO_PKG_VERSION"),
        &[
            (LAYOUT, "製品は `", "` です"),
            ("README.md", "この配布物は `", "` のソースコード"),
        ],
    )?;
    // The paths below `.arp` init keeps out of Git.
    let project = "project.rs";
    let mut ignored = Vec::new();
    for path in program.source.found(
        project,
        "\".arp/.gitignore\")?,\n        &[",
        ")?;",
        r#"("/[a-z./]+"|LOG_FOLDER|LOCK_FILES)"#,
    )? {
        let path = match path.strip_prefix('"') {
            Some(written) => written.trim_end_matches('"').to_owned(),
            None => program.texts(project, &path)?.swap_remove(0),
        };
        ignored.push(path.trim_start_matches('/').to_owned());
    }
    documents.put(
        &codes(ignored, "・"),
        &[(
            S_IMPORT,
            "原本・変換結果・要件や判断をGitへコミットする。`.arp/` の ",
            " はGit対象外",
        )],
    )?;
    let body = "document_body.rs";
    documents.put(
        &program.plain(body, "FLOW_WIDTH")?,
        &[(DOCUMENTS, "（おおむね", "文字まで）")],
    )?;
    documents.put(
        &program.plain(body, "FILL_MIN")?,
        &[(
            DOCUMENTS,
            "同じ列で数式を下へ複写した記録が",
            "つ以上続くとき",
        )],
    )?;

    // The length of a path, and the operation log.
    documents.put(
        &program.plain("path_limits.rs", "GIT_FILE")?,
        &[(LAYOUT, "絶対パスがファイル", "文字・フォルダ")],
    )?;
    documents.put(
        &program.plain("path_limits.rs", "GIT_FOLDER")?,
        &[(LAYOUT, "文字・フォルダ", "文字（UTF-16")],
    )?;
    let log = "operation_log.rs";
    documents.put(
        &program.plain(log, "MAX_ARGUMENT_CHARS")?,
        &[(LAYOUT, "そのコマンドライン。", "文字を超える")],
    )?;
    documents.put(
        &codes(program.texts(log, "ACTOR_OPTIONS")?, "・"),
        &[(LAYOUT, "| 実行者。", " の値、なければ")],
    )?;
    documents.put(
        &codes(program.texts(log, "CONTENT_OPTIONS")?, "・"),
        &[(LAYOUT, "引数を運ぶオプション（", "）の値は、文字数")],
    )?;
    documents.put(
        &program.first(log, "SESSION_IDLE")?,
        &[(LAYOUT, "前のコマンドの終了から", "分以内に")],
    )?;
    documents.put(
        &program.plain(log, "APPEND_TRIES")?,
        &[(LAYOUT, "記録の追記は", "回まで")],
    )
}

/// The index of the search and what a search answers.
fn search(documents: &mut Documents, program: &Program) -> Result<()> {
    let index = "documents/search/mod.rs";
    let wait = program.number(index, "REFRESH_WAIT")?;
    documents.put(
        &whole(wait, 60, "REFRESH_WAIT")?,
        &[(SEARCH, "前の更新の終了を待ち（最大", "分）")],
    )?;
    documents.put(
        &program.plain("documents/search/prepare.rs", "BLOCK")?,
        &[(SEARCH, "文書の中で続く", "箇所ずつ")],
    )?;
    documents.put(
        &program.plain("documents/search/bodies.rs", "BLOCK")?,
        &[(SEARCH, "見出しや表見出しが違っても1つだけ持ち、", "個ずつ")],
    )?;
    documents.put(
        &program.kib(index, "PAGE_SIZE")?,
        &[(SEARCH, "ページサイズは", "KiBです")],
    )?;
    documents.put(
        &program.plain(index, "MOST_READERS")?,
        &[(SEARCH, "箇所の作成を最大", "スレッドで並列")],
    )?;
    let stamp = "documents/search/stamp.rs";
    documents.put(
        &program.plain(stamp, "MOST_READERS")?,
        &[(SEARCH, "文書数に応じて最大", "スレッドで")],
    )?;
    documents.put(
        &program.kib(stamp, "READ_BUFFER_SIZE")?,
        &[(SEARCH, "各スレッドは", "KiBの読み取り")],
    )?;

    let analyzer = "documents/search/analyzer.rs";
    let letters = |name: &str| -> Result<String> {
        let letters = &program.texts(analyzer, name)?[0];
        Ok(codes(letters.chars(), "・"))
    };
    documents.put(
        &letters("PARTICLES")?,
        &[(SEARCH, "助詞（", "）は送り仮名")],
    )?;
    documents.put(&letters("COUNTED")?, &[(SEARCH, "のあとで、", " の前に")])?;
    documents.put(
        &letters("JOINERS")?,
        &[(SEARCH, "半角英数字の間の ", " と、英字")],
    )?;
    documents.put(
        &program.plain(analyzer, "MOST_QUERY")?,
        &[(SEARCH_MANUAL, "1つの検索語は1〜", "文字で、")],
    )?;
    documents.put(
        &program.plain(analyzer, "MOST_TERMS")?,
        &[(SEARCH_MANUAL, "空白で区切る語は", "個までです")],
    )?;
    documents.put(
        &program.first(index, "NAME_WEIGHT")?,
        &[(SEARCH, "（重み", "）の和")],
    )?;
    documents.put(
        &program.plain(index, "NEAR_ITEMS")?,
        &[(SEARCH, "いずれかの部分を含む箇所の上位", "件")],
    )?;
    documents.put(
        &program.plain(index, "SIMILAR_ITEMS")?,
        &[
            (SEARCH, "検索語と意味が近い箇所の上位", "件"),
            (SEARCH, "検索語にも必ず", "件（範囲内"),
        ],
    )?;
    let corpus = "documents/search/corpus.rs";
    documents.put(
        &program.plain(corpus, "SIZE")?,
        &[(SEARCH, "1行が長く（約", "字超）")],
    )?;
    documents.put(
        &program.grouped(corpus, "SIZE")?,
        &[(REQUIREMENTS, "まとめて1件にします。", "字")],
    )?;
    documents.put(
        &program.plain(corpus, "BELOW")?,
        &[(S_READING, "を `below` に持つ（", "字まで")],
    )?;
    documents.put(
        &codes(
            program.texts("documents/search/format.rs", "FAMILIES")?,
            "・",
        ),
        &[
            (SEARCH, "色の系統（", "）、テーマ"),
            (SEARCH_MANUAL, "色の系統には ", " を使えます"),
        ],
    )?;
    documents.put(
        &program.plain("documents/search/ranking.rs", "KEPT")?,
        &[(SEARCH, "保存は最新", "件まで")],
    )?;
    let queries = program
        .command("documents search")?
        .get_arguments()
        .find(|argument| argument.is_positional())
        .and_then(|argument| argument.get_num_args())
        .context("documents search takes no queries")?
        .max_values()
        .to_string();
    documents.put(
        &queries,
        &[
            (SEARCH, "順に検索します。最大", "件です"),
            (SEARCH_MANUAL, "分けて並べると、最大", "件の検索"),
        ],
    )?;
    documents.put(
        &format!("1〜{queries}"),
        &[(REQUIREMENTS, "- **一括検索:** ", " 件")],
    )?;
    documents.put(
        &codes(program.texts("documents/versions.rs", "ARCHIVES")?, "・"),
        &[(LAYOUT, "`20240401`）および ", " のフォルダです")],
    )
}

/// How the pictures of an original are read.
fn pictures(documents: &mut Documents, program: &Program) -> Result<()> {
    let ocr = "ocr.rs";
    let model = "ocr/model.rs";
    let signs = "ocr/signs.rs";
    documents.put(
        &format!(
            "{}〜{}",
            program.first(ocr, "MIN_SLANT")?,
            program.first(ocr, "MAX_SLANT")?
        ),
        &[(STRUCTURE, "集まる角度（", "度）")],
    )?;
    let sizes = program.source.numbers(signs, "SIZE")?;
    documents.put(
        &format!("{}〜{}", sizes[1], sizes[0]),
        &[(STRUCTURE, "対象は、文字の高さの", "倍")],
    )?;
    let apart = program.source.numbers(signs, "APART")?;
    let foreign = program.source.numbers(model, "FOREIGN")?;
    let words = arp4_cli::schema("ocr-words").context("ocr-words contract")?;
    let word = stated(&words, "/properties/words/items/pattern")?.to_string();
    let bounds = Regex::new(r"\{(\d+),(\d+)\}")?
        .captures(&word)
        .context("the pattern of a word of ocr-words tells no length")?;
    let picture = program.source.numbers("picture/marks.rs", "SIZE")?;
    for (value, before, after) in [
        (
            program.plain(ocr, "MAX_CELLS")?,
            "読み直し（1枚",
            "か所まで",
        ),
        (
            program.plain(model, "TURN_LETTERS")?,
            "2倍以上（",
            "字以上）",
        ),
        (program.first(ocr, "SMALL")?, "（高さ", "画素未満"),
        (
            program.plain("ocr/mend.rs", "MAX_PARTS")?,
            "対象は1枚",
            "か所まで",
        ),
        (apart[0].clone(), "左右に文字の高さの", "倍、上下に"),
        (apart[1].clone(), "倍、上下に", "倍の範囲"),
        (program.first(model, "ALONE")?, "確からしさが", "未満なら"),
        (program.first(model, "SURE")?, "（複数の字の行は", "未満）"),
        (foreign[0].clone(), "日本語にない漢字が", "字以上で"),
        (share(&foreign[1], 100.0)?, "字以上で漢字の", "%以上"),
        (
            format!("{}〜{}", &bounds[1], &bounds[2]),
            "カタカナだけの",
            "字",
        ),
        (
            program.plain(ocr, "AT_ONCE")?,
            "取り込みでは画像を最大",
            "枚ずつ同時",
        ),
        (
            program.grouped("ocr/kept.rs", "PICTURES")?,
            "新しく使った順に",
            "画像分",
        ),
        (
            share(&picture[0], 10.0)?,
            "チェック欄は、文字の高さの",
            "割以上",
        ),
    ] {
        documents.put(&value, &[(STRUCTURE, before, after)])?;
    }
    Ok(())
}

/// The interpretation of a document's structure.
fn structure(documents: &mut Documents, program: &Program) -> Result<()> {
    let policy: Value = serde_json::from_str(&fs::read_to_string(
        documents.root.join("contracts/structure-policy.json"),
    )?)?;
    documents.put(
        &extensions(&names(&policy, "/always_required_extensions")?),
        &[(S_STRUCTURE, "Word・PPTX・PDF（", "）は構造解釈")],
    )?;
    documents.put(
        &stated(&policy, "/diagram_min_shapes")?.to_string(),
        &[
            (S_STRUCTURE, "同一シートに", "個以上の図形"),
            (STRUCTURE, "推定された表、画像、", "個以上の図形"),
            (STRUCTURE, "shape・connector・graphicが", "個以上あれば"),
            (REQUIREMENTS, "推定した表、画像、", "個以上の図形"),
        ],
    )?;
    let inference = "document_structure/inference.rs";
    documents.put(
        &codes(program.texts(inference, "TOTALS")?, "・"),
        &[(STRUCTURE, "列の上の行を集計する数式（", " で、自分の列")],
    )?;
    documents.put(
        &program.plain(inference, "MOST_BLANK_ROWS")?,
        &[(STRUCTURE, "範囲の間が", "行以内の空行だけで")],
    )?;
    documents.put(
        &program.grouped("document_structure/context.rs", "WHOLE_READ_BYTES")?,
        &[(STRUCTURE, "シートの合計で", " bytes")],
    )?;
    let render = "excel/render_native.rs";
    let pixels: f64 = program.first(render, "MAX_PIXELS")?.parse()?;
    for (value, before, after) in [
        (
            program.first(render, "MAX_SIDE")?,
            "画像を自動縮小して読めなくすることはせず、",
            "px/辺",
        ),
        (
            whole(pixels as u64, 10_000, "MAX_PIXELS")?.replace(',', ""),
            "px/辺または",
            "万画素",
        ),
        (
            program.plain(render, "MAX_TILES")?,
            "証跡に残ります。",
            "枚を超える",
        ),
        (
            program.default("spec structure render", "timeout")?,
            "標準タイムアウトは",
            "秒",
        ),
        (
            // `budget` has a code of its own and only export gives `rows`.
            program
                .source
                .matches(render, r#"\bStage\("([a-z_]+)"\)"#)?
                .into_iter()
                .filter(|stage| !["budget", "rows"].contains(&stage.as_str()))
                .collect::<Vec<_>>()
                .join("、"),
            "`stage`（",
            "）、COM",
        ),
    ] {
        documents.put(&value, &[(STRUCTURE, before, after)])?;
    }
    Ok(())
}

/// The workflow that extracts and reviews a specification.
fn workflow(documents: &mut Documents, program: &Program) -> Result<()> {
    let paging = "workflow/paging.rs";
    let read = program.plain(paging, "READ_PAGE_BYTES")?;
    let least = program.plain(paging, "LEAST_PAGE_BYTES")?;
    documents.put(
        &format!("{least}〜{read}、既定{read}"),
        &[(CLI, "`--max-bytes`（", "）")],
    )?;
    documents.put(
        &format!("{least}〜{read}（既定{read}"),
        &[
            (S_TASKS, "`--max-bytes` は", "）の設定形式"),
            (BRIEF, "`--max-bytes` は", "）の設定形式"),
        ],
    )?;
    documents.put(
        &read,
        &[(
            WORKFLOW,
            "設定した表示形式（既定TOON）で最大",
            " UTF-8 bytes",
        )],
    )?;
    documents.put(
        &program.grouped(paging, "READ_PAGE_BYTES")?,
        &[
            (REQUIREMENTS, "workflow の read は1ページ ", " バイト"),
            (
                SECURITY,
                "`spec workflow read` の1ページは既定で ",
                " バイト",
            ),
        ],
    )?;
    documents.put(
        &program.default("spec workflow read", "limit")?,
        &[(WORKFLOW, "`--limit 1..10000`（既定", "）は必要な場合だけ")],
    )?;
    let sections = program.texts("workflow/interaction.rs", "SECTIONS")?;
    documents.put(
        &sections.join("・"),
        &[(S_TASKS, "の全ページを読む。", "はまとめて含まれる")],
    )?;
    documents.put(
        &sections.join("、"),
        &[(WORKFLOW, "が返す節は順に、", "です")],
    )?;
    documents.put(
        &program.first("workflow/store.rs", "LOCK_WAIT")?,
        &[
            (WORKFLOW, "競合時はCLIが最大", "秒待機します"),
            (S_TASKS, "ロック競合はCLIが最大", "秒待機する"),
            (BRIEF, "競合時はCLIが最大", "秒待機"),
            (SECURITY, "workflow のロックは最大 ", " 秒待ちます"),
        ],
    )?;
    let quality = "workflow/quality.rs";
    documents.put(
        &program.plain(quality, "MOST_UNCHANGED_ROUNDS")?,
        &[
            (WORKFLOW, "| 同じ診断が", "回の修正後も"),
            (WORKFLOW, "同じ診断が修正後も", "回変わらない場合"),
        ],
    )?;
    documents.put(
        &program.plain(quality, "LISTED_TASKS")?,
        &[
            (WORKFLOW, "`tasks` にtask_ref（先頭", "件）"),
            (S_TASKS, "task_refを列挙する（先頭", "件、総数"),
        ],
    )?;
    let context = program.plain("workflow/extraction.rs", "CONTEXT_SOURCES")?;
    documents.put(
        &context,
        &[
            (WORKFLOW, "自動分割では同じシートの先頭", "sourceと直前"),
            (WORKFLOW, "sourceと直前", "sourceを文脈候補"),
        ],
    )?;
    documents.put(
        &program
            .commands(
                "spec workflow",
                "workflow/command.rs",
                "\"unsupported workflow state; version 1 and engine arp4-rust required\"",
                ") || state[\"binary_hash\"]",
            )?
            .join("・"),
        &[(WORKFLOW, "`binary_hash` の検査で、", "以外の操作")],
    )?;
    let deferred = program.source.found(
        "workflow/restructure.rs",
        "\"kind\":{\"enum\":[",
        "]",
        r#""([a-z_]+)""#,
    )?;
    documents.put(
        &deferred.join(" / "),
        &[
            (WORKFLOW, "kindは", "です。basesは"),
            (S_TASKS, "（kindは", "）"),
        ],
    )?;
    let config = arp4_cli::schema("project-config").context("project-config contract")?;
    documents.put(
        &codes(names(&config, "/properties/agent_read_format/enum")?, " / "),
        &[(S_TASKS, "`、選択肢は ", "）。Agentは")],
    )?;
    let format = stated(&config, "/properties/agent_read_format/default")?;
    documents.put(
        format.as_str().context("agent_read_format")?,
        &[(
            S_TASKS,
            "`agent_read_format` に従います（省略時 `",
            "`、選択肢は",
        )],
    )?;

    // What the command line takes for options left out.
    let init = "spec workflow init";
    let run = "spec workflow run";
    let granularity = program.default(init, "review-granularity")?;
    documents.put(
        &granularity,
        &[
            (WORKFLOW, "既定のレビュー単位は", "です。"),
            (WORKFLOW, "`--review-granularity`（既定", "）に従い"),
        ],
    )?;
    let bytes = program.default(init, "extract-max-bytes")?;
    documents.put(&bytes, &[(WORKFLOW, "`init --extract-max-bytes ", "`（")])?;
    documents.put(
        &whole(bytes.parse()?, 1024, "extract-max-bytes")?,
        &[
            (
                WORKFLOW,
                "`init --extract-max-bytes 98304`（",
                " KiB）が既定",
            ),
            (S_WORKFLOW, "タスクのUTF-8サイズが既定", " KiBを超える"),
        ],
    )?;
    documents.put(
        &program.default(init, "extract-max-sources")?,
        &[(WORKFLOW, "`--extract-max-sources` は既定", "（無効）")],
    )?;
    documents.put(
        &program.default("spec workflow", "run-id")?,
        &[
            (RUNNERS, "同じ `--run-id`（既定", "）を指定します"),
            (WORKFLOW, "（`--run-id` の既定値は `", "`）、完成済み出力"),
        ],
    )?;
    for option in [
        "extract-max-tokens",
        "repair-max-tokens",
        "review-max-tokens",
        "extract-effort",
        "repair-effort",
        "review-effort",
        "max-retries",
    ] {
        documents.put(
            &program.default(run, option)?,
            &[(RUNNERS, &format!("| `--{option}` | "), " |")],
        )?;
    }
    documents.put(
        &program.default(init, "max-rounds")?,
        &[(ROLES, "（開始時の `--max-rounds`） | ", " | ")],
    )?;
    documents.put(
        &program.default(run, "max-calls")?,
        &[
            (ROLES, "（`--max-calls`） | ", " | "),
            (WORKFLOW, "`--max-calls` の既定値は", "、修正回数の上限"),
        ],
    )?;
    documents.put(
        &program.default(run, "max-retries")?,
        &[(ROLES, "（`--max-retries`） | ", "（再試行しない）")],
    )?;
    documents.put(
        &program.default(run, "timeout")?,
        &[(ROLES, "（`--timeout`） | ", "秒 |")],
    )?;

    // Providers.
    let runner = "workflow/runner.rs";
    documents.put(
        &program.first(runner, "CALL_BUDGET_USD")?,
        &[(ROLES, "（`--max-budget-usd`、Claude Code のみ） | ", " USD")],
    )?;
    documents.put(
        &program.grouped(runner, "MOST_REQUEST_BYTES")?,
        &[(REQUIREMENTS, "要求の大きさ ", " バイト")],
    )?;
    documents.put(
        &codes(program.texts(runner, "NETWORK_ENVIRONMENT")?, "・"),
        &[(
            SECURITY,
            "接続に使うプロキシと証明書の設定（",
            "）を渡します",
        )],
    )?;
    documents.put(
        &codes(program.texts(runner, "CLAUDE_ENVIRONMENT")?, "・"),
        &[
            (RUNNERS, "Claude Code 自身の設定（", " で始まるもの"),
            (SECURITY, "Claude Code 自身の設定（名前が ", " で始まるもの"),
        ],
    )?;
    let limits = "workflow/mod.rs";
    documents.put(
        &program.mib(limits, "MAX_REFERENCE_BYTES")?,
        &[(REQUIREMENTS, "参照資料 ", "MiB")],
    )?;
    documents.put(
        &program.kib(limits, "MAX_ADAPTIVE_DOCUMENT_REVIEW_BYTES")?,
        &[(REQUIREMENTS, "adaptive レビューの ", "KiB")],
    )?;
    documents.put(
        &program.plain(limits, "MAX_ADAPTIVE_DOCUMENT_REVIEW_SOURCES")?,
        &[(REQUIREMENTS, "KiB と ", " 出典")],
    )?;
    let stages = program.source.variants("workflow/model.rs", "Stage")?;
    let stages: Vec<_> = stages.iter().map(|name| name.replace('_', "-")).collect();
    documents.put(
        &codes(stages, " / "),
        &[(RUNNERS, "`stage` は ", "。`link` は抽出完了後")],
    )
}

/// The model of a specification.
fn specifications(documents: &mut Documents, program: &Program) -> Result<()> {
    let quantities = "specification_quantities.rs";
    documents.put(
        &codes(program.texts(quantities, "UNITS")?, "・"),
        &[(SPECIFICATIONS, "所定の単位（", "）、`/` の後の")],
    )?;
    documents.put(
        &codes(program.texts(quantities, "RATE_UNITS")?, "・"),
        &[(SPECIFICATIONS, "`/` の後の単位（", "）、比較句")],
    )?;
    let prefixes = program.source.found(
        "specification_ids.rs",
        "fn prefix(",
        "\n}",
        r#"=> "([A-Z]+)""#,
    )?;
    let places = [
        ("`spec assign-ids` は要件を `", "-000001`、仕様"),
        ("-000001`、仕様を `", "-000001`、実績"),
        ("-000001`、実績を `", "-000001`、試算"),
        ("-000001`、試算を `", "-000001`、参考"),
        ("-000001`、参考を `", "-000001` から"),
    ];
    ensure!(
        prefixes.len() == places.len(),
        "specification_ids.rs gives other prefixes than the documents tell: {prefixes:?}"
    );
    for (prefix, (before, after)) in prefixes.iter().zip(places) {
        documents.put(prefix, &[(SPECIFICATIONS, before, after)])?;
    }
    let of_records = program.source.found(
        "registry/mutation.rs",
        "let prefix = match e.category {",
        "};",
        r#"=> "([A-Z]+)""#,
    )?;
    documents.put(
        &of_records.join(" / "),
        &[("docs/guides/registry.md", "新規は ", " の系列")],
    )?;
    documents.put(
        arp4_cli::registry::CHANGE_FORM,
        &[(S_REGISTRY, "を指定できる。形は `", "`（")],
    )?;
    documents.put(
        &arp4_cli::registry::TOLD_KEYS.to_string(),
        &[(
            "docs/guides/registry.md",
            "分類キーの過不足は先頭の",
            "件と総数",
        )],
    )?;
    let model = arp4_cli::specifications::schema();
    let value = "/$defs/value/oneOf/0/properties";
    documents.put(
        &names(&model, &format!("{value}/comparison/enum"))?.join("/"),
        &[(P_SPECIFICATIONS, "比較は ", "。")],
    )?;
    documents.put(
        &names(&model, "/$defs/item/properties/kind/enum")?.join(" / "),
        &[(P_SPECIFICATIONS, "kind は ", "。")],
    )?;
    documents.put(
        &names(&model, "/$defs/item/properties/section/enum")?.join(" / "),
        &[(P_SPECIFICATIONS, "section は ", " から選ぶ")],
    )?;
    documents.put(
        &names(&model, &format!("{value}/semantics/enum"))?.join(" / "),
        &[(P_SPECIFICATIONS, "と semantics（", "）を付ける")],
    )?;
    let interpretations = stated(&model, &format!("{value}/interpretation/oneOf"))?;
    let kinds: Vec<_> = interpretations
        .as_array()
        .context("interpretations")?
        .iter()
        .filter_map(|one| one.pointer("/properties/kind/const")?.as_str())
        .collect();
    ensure!(!kinds.is_empty(), "the model names no interpretation");
    documents.put(
        &kinds.join(" / "),
        &[(P_SPECIFICATIONS, "interpretation（", "）と semantics")],
    )
}

/// The custom agents and skills, the tests and the evaluations.
fn development(documents: &mut Documents, program: &Program) -> Result<()> {
    let installed = |start: &str| -> Result<String> {
        let asset = arp4_cli::skills::bundled()
            .into_iter()
            .find(|asset| asset.path.starts_with(start) && asset.path.contains("arp4-worker"))
            .with_context(|| format!("no custom agent below {start}"))?;
        let text = String::from_utf8_lossy(asset.body).into_owned();
        text.lines()
            .find_map(|line| line.strip_prefix("tools: "))
            .map(str::to_owned)
            .with_context(|| format!("{} is given no tools", asset.path))
    };
    documents.put(
        &installed(".claude/agents/")?,
        &[(AGENTS, "| Claude Code | `tools: ", "` |")],
    )?;
    documents.put(
        &installed(".github/agents/")?,
        &[(AGENTS, "| GitHub Copilot | `tools: ", "` |")],
    )?;
    let agent = ("skills install", "agent");
    let chosen = program.default(agent.0, agent.1)?;
    let choices: Vec<_> = program
        .choices(agent.0, agent.1)?
        .into_iter()
        .map(|name| {
            let given = if name == chosen { "（既定）" } else { "" };
            format!("`{name}`{given}")
        })
        .collect();
    documents.put(
        &choices.join("、"),
        &[(
            "docs/guides/rust-preview.md",
            "`--agent` は ",
            " を選べます",
        )],
    )?;

    // The tests that need Office, and how many tests there are.
    let native = program.beside(
        "build/test_native_office.ps1",
        r"(?m)^\s+@\('[a-z_]+', '(native_[a-z0-9_]+)'\)",
    )?;
    documents.put(
        &native.len().to_string(),
        &[
            (
                "AGENTS.md",
                "`./build/test_native_office.ps1` も実行します。",
                "件は",
            ),
            (TESTS, "必要とする `#[ignore]` の", "件"),
            ("build/README.md", "通常テストが除外する実機テスト", "件"),
        ],
    )?;
    if let Some((tests, ignored)) = program.source.tests() {
        // Rounded, so that a test more does not change the document.
        documents.put(
            &grouped(tests.div_ceil(100) * 100),
            &[(TESTS, "テストは全部で約", "件")],
        )?;
        documents.put(
            &grouped((ignored + 5) / 10 * 10),
            &[(TESTS, "通常の実行で走らない `#[ignore]` は約", "件")],
        )?;
    }
    let compound = program.beside(
        "crates/arp4-cli/tests/sheet_edits.rs",
        r"\bfn (compound_\w+)",
    )?;
    documents.put(
        &compound.len().to_string(),
        &[(TESTS, "`compound_` で始まる", "件")],
    )?;
    let toolchain = program.beside("rust-toolchain.toml", r#"channel = "([^"]+)""#)?;
    documents.put(
        &toolchain[0],
        &[(REQUIREMENTS, "できること。Rust ", " 固定")],
    )?;
    documents.put(
        &program.below("")?.len().to_string(),
        &[(REQUIREMENTS, "トップレベルのコマンドは", "つです")],
    )?;

    // The evaluations.
    let weak = "evals/weak-model/run.py";
    documents.put(
        &program.beside(weak, r#"DEFAULT_MODEL = "([^"]+)""#)?[0],
        &[
            ("build/README.md", "弱いモデル（既定 `", "`）"),
            ("docs/development/evaluation.md", "中で弱いもの（`", "`）"),
            ("evals/weak-model/README.md", "既定では `", "` に"),
        ],
    )?;
    documents.put(
        &program.beside(weak, r#"setdefault\("timeout_seconds", (\d+)\)"#)?[0],
        &[(
            "evals/weak-model/README.md",
            "timeout_seconds = 1200          # 既定 ",
            "\n",
        )],
    )?;
    let questions = "evals/search-quality/README.md";
    let judged = program.beside("evals/search-quality/corpus.json", r#""source": "([^"]+)""#)?;
    let below = |folder: &str| {
        judged
            .iter()
            .filter(|path| path.starts_with(folder))
            .count()
            .to_string()
    };
    for (folder, before) in [
        ("", "検索する原本"),
        ("examples/sales-corpus/", "原本は販売管理の見本"),
        ("examples/kotonoha", "Kotonoha の見本"),
        ("examples/from-documents/", "Office 形式の見本"),
        ("evals/weak-model/cases/", "弱いモデルの評価の原本"),
    ] {
        documents.put(&below(folder), &[(questions, before, "件")])?;
    }
    if let Some(key) = program
        .beside("evals/search-quality/run.py", r"(?m)^KEY = (\d+)")?
        .first()
    {
        documents.put(key, &[(questions, "正規化した結果の本文の先頭", "文字")])?;
    }

    // What the notices of third parties tell of the data taken from them.
    documents.put(
        &program.plain("documents/search/embedding.rs", "WIDTH")?,
        &[(
            "third-party/ruri-v3-30m/README.md",
            "Gives a text a vector of ",
            " values",
        )],
    )?;
    for (name, before) in [
        ("OLD", "Old forms ("),
        ("VARIANTS", "Variants ("),
        ("FOREIGN", "Foreign forms ("),
    ] {
        let letters = program.texts("ocr/forms.rs", name)?.concat();
        documents.put(
            &(letters.chars().count() / 2).to_string(),
            &[("third-party/unihan/README.md", before, " pairs")],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_the_documents_write_them() {
        assert_eq!(grouped(500), "500");
        assert_eq!(grouped(16_384), "16,384");
        assert_eq!(grouped(1_048_576), "1,048,576");
        assert_eq!(share("0.15", 100.0).unwrap(), "15");
        assert_eq!(share("0.7", 10.0).unwrap(), "7");
        assert!(share("0.15", 10.0).is_err());
        assert_eq!(whole(16_384, 1024, "x").unwrap(), "16");
        assert!(whole(1_500, 1024, "x").is_err());
    }
}
