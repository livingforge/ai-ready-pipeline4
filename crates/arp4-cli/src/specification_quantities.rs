//! Conservative, source-bound checks for explicitly supported Japanese quantities.
//! This is a lexical consistency check, not an entailment or completeness proof.
use super::{AtomicValue, Comparison, Item, Source};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ops::Range, sync::LazyLock};

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuantitySemantics {
    #[default]
    Scalar,
    Mean,
    Period,
}
impl QuantitySemantics {
    pub fn is_scalar(&self) -> bool {
        *self == Self::Scalar
    }
}

/// Small, reviewed lexical normalizations for expressions without an Arabic
/// number. This is deliberately an enum, rather than a caller-supplied rule
/// string, so the validator never trusts an unregistered interpretation.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuantityNormalization {
    Once,
    Quarterly,
}

/// How a quantity was interpreted. The interpretation is part of the value,
/// rather than an accidental property of the validator's vocabulary.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuantityInterpretation {
    #[default]
    Canonical,
    OpaqueUnit,
    ReviewedLexical {
        rule: QuantityNormalization,
    },
}

/// The units the quantity grammar reads, longest first where one begins
/// another: a quantity written with one takes interpretation canonical.
pub const UNITS: &[&str] = &[
    "ミリ秒",
    "トークン",
    "チャンク",
    "か所",
    "箇所",
    "段階",
    "次元",
    "ms",
    "時間",
    "世代",
    "明細",
    "部門",
    "ヶ月",
    "か月",
    "秒",
    "分",
    "日",
    "年",
    "月",
    "週",
    "名",
    "人",
    "件",
    "回",
    "台",
    "枚",
    "問",
    "倍",
    "円",
    "文字",
    "桁",
    "%",
    "％",
    "GB",
    "MB",
    "KB",
];

/// The units after `/` in a rate, as 件/秒.
pub const RATE_UNITS: &[&str] = &[
    "トークン",
    "チャンク",
    "秒",
    "分",
    "時",
    "日",
    "月",
    "年",
    "件",
    "回",
    "人",
];

static QUANTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?P<device>[A-Za-z][A-Za-z0-9_-]*\s*[x×]\s*)?(?P<prefix>平均|約|上限|最大|最低|最小)?\s*(?P<number>[0-9]+(?:,[0-9]{{3}})*(?:\.[0-9]+)?)\s*(?P<scale>千|万|億)?\s*(?P<unit>(?:{})(?:/(?:{}))?)?\s*(?P<suffix>以上|以下|以内|未満|を超えた|を超える|を上限|超|程度|ごと|毎|（平均）|\(平均\))?|(?P<period>日次|週次|月次|年次)",
        UNITS.join("|"),
        RATE_UNITS.join("|")
    ))
    .unwrap()
});

static OPAQUE_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<prefix>平均|約|上限|最大|最低|最小)?\s*(?P<number>[0-9]+(?:,[0-9]{3})*(?:\.[0-9]+)?)\s*(?P<scale>千|万|億)?$",
    )
    .unwrap()
});

static NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9]+(?:,[0-9]{3})*(?:\.[0-9]+)?").unwrap());

// A number followed by a separate word may carry an unregistered unit ("3 ノード").
static OPAQUE_TEXT_QUANTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9]+(?:,[0-9]{3})*(?:\.[0-9]+)?\s+[^\s、。,.;:()（）\[\]{}]+").unwrap()
});

// Calendar labels are text, not durations. Only complete, bounded dates are excluded.
static DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?:[0-9]{4}[/\-](?:1[0-2]|0?[1-9])(?:[/\-](?:3[01]|[12][0-9]|0?[1-9]))?|[0-9]{4}年度|[0-9]{4}年(?:1[0-2]|0?[1-9])月(?:(?:3[01]|[12][0-9]|0?[1-9])日)?)"
).unwrap()
});

static JAPANESE_VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"第\s*[0-9]+(?:\.[0-9]+)*\s*版").unwrap());

// A yearless M/D is also a ratio ("3/4 の賛成"); only a following temporal particle decides.
static MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<date>(?:0?[1-9]|1[0-2])/(?:0?[1-9]|[12][0-9]|3[01]))\s*(?:に|まで|から|時点|頃|ごろ|付|以降|以前)",
    )
    .unwrap()
});

/// Why a number inside a text value is not a quantity. Only fixed lexical
/// rules decide this, recomputed on every check, so an extraction cannot
/// label its own quantities as exempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuantityExemption {
    CalendarDate,
    Identifier,
    Version,
}
impl QuantityExemption {
    pub fn label(&self) -> &'static str {
        match self {
            Self::CalendarDate => "日付",
            Self::Identifier => "識別子",
            Self::Version => "版番号",
        }
    }
}

/// The labels the fixed rules read in a text, each found once, in order and
/// apart, and looked up for each number: a text may hold thousands of both.
struct Labels<'t> {
    text: &'t str,
    dates: Vec<Range<usize>>,
    month_days: Vec<Range<usize>>,
    versions: Vec<Range<usize>>,
}
impl<'t> Labels<'t> {
    fn of(text: &'t str) -> Self {
        let before = |at: usize| text[..at].chars().next_back();
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        Self {
            text,
            dates: DATE
                .find_iter(text)
                .map(|m| m.range())
                .filter(|m| !digit(before(m.start)) && !digit(text[m.end..].chars().next()))
                .collect(),
            month_days: MONTH_DAY
                .captures_iter(text)
                .filter_map(|c| c.name("date"))
                .map(|m| m.range())
                .filter(|m| !before(m.start).is_some_and(|c| c.is_ascii_digit() || c == '/'))
                .collect(),
            versions: JAPANESE_VERSION
                .find_iter(text)
                .map(|m| m.range())
                .collect(),
        }
    }
    /// The one of `labels` that holds all of `place`.
    fn holding(&self, labels: &[Range<usize>], place: &Range<usize>) -> Option<String> {
        let at = labels.partition_point(|label| label.end <= place.start);
        labels
            .get(at)
            .filter(|label| label.start <= place.start && place.end <= label.end)
            .map(|label| self.text[label.clone()].to_owned())
    }
    /// The date the digits `number` belong to, `phrase` being the whole
    /// quantity phrase read with them.
    fn date(&self, phrase: &Range<usize>, number: &Range<usize>) -> Option<String> {
        self.holding(&self.dates, phrase)
            .or_else(|| self.holding(&self.month_days, number))
            .or_else(|| spaced_date(self.text, number))
    }
}

/// "2026 年度" is still a calendar label once the spacing after the year is ignored.
fn spaced_date(text: &str, number: &Range<usize>) -> Option<String> {
    let after = &text[number.end..];
    let rest = after.trim_start();
    if rest.len() == after.len() || rest.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    // More than the longest date takes after its year, and not all the text.
    let end = rest.char_indices().nth(16).map_or(rest.len(), |(at, _)| at);
    let joined = format!("{}{}", &text[number.clone()], &rest[..end]);
    DATE.find(&joined)
        .filter(|d| {
            d.start() == 0
                && !joined[d.end()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
        })
        .map(|d| d.as_str().to_owned())
}

/// The run of ASCII letters, digits, `-`, `_` and `.` up to the number a scan
/// of a text has come to.
#[derive(Default)]
struct Glued {
    scanned: usize,
    head: usize,
    letters: bool,
}
impl Glued {
    fn advance(&mut self, text: &str, to: usize) {
        for (at, c) in text[self.scanned..to].char_indices() {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                self.letters |= c.is_ascii_alphabetic();
            } else {
                self.head = self.scanned + at + c.len_utf8();
                self.letters = false;
            }
        }
        self.scanned = to;
    }
    /// A number glued to an ASCII name ("SHA-256", "voyage-4", "v1.2.3"),
    /// with the whole name. A number with a known unit after it is a quantity
    /// all the same ("Top-5件", "Top-5 件").
    fn identifier(
        &mut self,
        text: &str,
        number: &Range<usize>,
    ) -> Option<(QuantityExemption, Range<usize>)> {
        self.advance(text, number.start);
        let prefix = &text[self.head..number.start];
        // "x4" is a multiplier, not a name; "x64" and "x86" name CPU architectures.
        let architecture = matches!(&text[number.clone()], "64" | "86");
        if !self.letters || (prefix.eq_ignore_ascii_case("x") && !architecture) {
            return None;
        }
        let mut end = number.end;
        let mut rest = text[end..].chars().peekable();
        while let Some(c) = rest.next() {
            let within = c.is_ascii_alphanumeric()
                || "-_".contains(c)
                || c == '.' && rest.peek().is_some_and(char::is_ascii_alphanumeric);
            if !within {
                break;
            }
            end += 1;
        }
        let version = ["v", "ver", "ver."]
            .iter()
            .any(|name| prefix.eq_ignore_ascii_case(name));
        let kind = if version {
            QuantityExemption::Version
        } else {
            QuantityExemption::Identifier
        };
        Some((kind, self.head..end))
    }
}

#[derive(Default)]
pub(super) struct TextScan {
    pub quantity: bool,
    pub exemptions: Vec<(QuantityExemption, String)>,
}

/// Classify every number in a text value: a recognized quantity, a rule-based
/// exemption that is reported instead of silently skipped, or neither.
pub(super) fn scan_text(text: &str) -> TextScan {
    let mut scan = TextScan::default();
    let labels = Labels::of(text);
    // Where the numbers read with a known unit start, in order.
    let mut judged = vec![];
    for c in QUANTITY.captures_iter(text) {
        if c.name("unit").is_none() && c.name("period").is_none() {
            continue;
        }
        // Period words (日次) carry no digits to exempt.
        let Some(number) = c.name("number").map(|n| n.range()) else {
            scan.quantity = true;
            continue;
        };
        judged.push(number.start);
        let m = c.get(0).unwrap();
        let phrase = m.as_str().trim();
        let start = m.start() + m.as_str().find(phrase).unwrap();
        match labels.date(&(start..start + phrase.len()), &number) {
            Some(date) => scan
                .exemptions
                .push((QuantityExemption::CalendarDate, date)),
            None => scan.quantity = true,
        }
    }
    if text.contains("一度だけ")
        || text.contains("一回だけ")
        || text.contains("四半期ごと")
        || text.contains("四半期毎")
    {
        scan.quantity = true;
    }
    let mut glued = Glued::default();
    let mut named = 0;
    for n in NUMBER.find_iter(text) {
        let number = n.range();
        // A number judged with its unit, or within the name just read.
        if number.start < named || judged.binary_search(&number.start).is_ok() {
            continue;
        }
        let found = if let Some(date) = labels.date(&number, &number) {
            Some((QuantityExemption::CalendarDate, date))
        } else if let Some(version) = labels.holding(&labels.versions, &number) {
            Some((QuantityExemption::Version, version))
        } else if let Some((kind, name)) = glued.identifier(text, &number) {
            named = name.end;
            Some((kind, text[name].to_owned()))
        } else {
            None
        };
        match found {
            Some(found) => scan.exemptions.push(found),
            // Only a separate word after it may be a unit no rule knows.
            None => scan.quantity |= OPAQUE_TEXT_QUANTITY.is_match(&text[number.start..]),
        }
    }
    scan.exemptions.sort();
    scan.exemptions.dedup();
    scan
}

// Decimal normalization avoids rounding distinct large integers through f64.
fn decimal(raw: &str, scale: usize) -> String {
    let raw = raw.replace(',', "");
    let (whole, fraction) = raw.split_once('.').unwrap_or((&raw, ""));
    let mut digits = format!("{whole}{fraction}");
    let exponent = scale as isize - fraction.len() as isize;
    if exponent >= 0 {
        digits.push_str(&"0".repeat(exponent as usize));
    } else {
        let places = (-exponent) as usize;
        if digits.len() <= places {
            digits = format!("{}{}", "0".repeat(places + 1 - digits.len()), digits);
        }
        digits.insert(digits.len() - places, '.');
    }
    let digits = digits.trim_start_matches('0');
    let mut result = if digits.starts_with('.') {
        format!("0{digits}")
    } else {
        digits.to_owned()
    };
    if result.contains('.') {
        result = result
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned();
    }
    if result.is_empty() {
        "0".into()
    } else {
        result
    }
}

fn comparison_from_modifiers(prefix: &str, suffix: &str) -> Option<Comparison> {
    let prefix_comparison = match prefix {
        "約" => Some(Comparison::Approx),
        "上限" | "最大" => Some(Comparison::Lte),
        "最低" | "最小" => Some(Comparison::Gte),
        _ => None,
    };
    let suffix_comparison = match suffix {
        "以上" => Some(Comparison::Gte),
        "以下" | "以内" | "を上限" => Some(Comparison::Lte),
        "未満" => Some(Comparison::Lt),
        "超" | "を超えた" | "を超える" => Some(Comparison::Gt),
        "程度" => Some(Comparison::Approx),
        "" | "（平均）" | "(平均)" | "ごと" | "毎" => None,
        _ => return None,
    };
    if prefix_comparison.is_some()
        && suffix_comparison.is_some()
        && prefix_comparison != suffix_comparison
    {
        return None;
    }
    suffix_comparison.or(prefix_comparison)
}

fn normalized_quantity_issue(
    normalization: &QuantityNormalization,
    quote: &str,
    amount: &serde_json::Number,
    unit: &str,
    comparison: &Comparison,
    semantics: &QuantitySemantics,
) -> Option<&'static str> {
    let (quotes, expected_amount, expected_unit, expected_comparison, expected_semantics) =
        match normalization {
            QuantityNormalization::Once => (
                ["一度だけ", "一回だけ"].as_slice(),
                "1",
                "回",
                Comparison::Eq,
                QuantitySemantics::Scalar,
            ),
            QuantityNormalization::Quarterly => (
                ["四半期ごと", "四半期毎", "四半期ごとに"].as_slice(),
                "1",
                "四半期",
                Comparison::Eq,
                QuantitySemantics::Period,
            ),
        };
    if !quotes.contains(&quote) {
        return Some("unsupported_quantity_expression");
    }
    if decimal(&amount.to_string(), 0) != expected_amount
        || unit != expected_unit
        || comparison != &expected_comparison
        || semantics != &expected_semantics
    {
        Some("quantity_source_mismatch")
    } else {
        None
    }
}

/// Validate an explicitly source-bound quantity whose unit is not in the
/// built-in vocabulary. The numeric grammar remains strict, but the unit is
/// supplied by the model and must be cited exactly with unit_basis.
fn opaque_quantity_issue(
    basis: &super::Span,
    amount: &serde_json::Number,
    unit: &str,
    comparison: &Comparison,
    semantics_basis: Option<&super::Span>,
    semantics: &QuantitySemantics,
) -> &'static str {
    let quote = &basis.quote;
    let positions: Vec<_> = quote.match_indices(unit).map(|(start, _)| start).collect();
    let (number_text, suffix) = match positions.as_slice() {
        [unit_start] => {
            let unit_end = unit_start + unit.len();
            // Digits immediately before a unit belong to the amount (40問).
            // OPAQUE_NUMBER below validates the entire prefix, so accepting this
            // boundary cannot truncate a number or an unknown unit prefix.
            if (quote[..*unit_start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_digit())
                && unit.starts_with(|c: char| c.is_ascii_digit() || ".,".contains(c)))
                || quote[unit_end..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
            {
                return "unsupported_quantity_unit";
            }
            (&quote[..*unit_start], quote[unit_end..].trim())
        }
        [] => (quote.as_str(), ""),
        _ => return "ambiguous_quantity_basis",
    };
    if suffix.starts_with('/')
        || suffix
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
    {
        return "unsupported_quantity_unit";
    }
    let Some(captures) = OPAQUE_NUMBER.captures(number_text.trim()) else {
        return "unsupported_quantity_expression";
    };
    let prefix = captures.name("prefix").map_or("", |m| m.as_str());
    let suffix_comparison = comparison_from_modifiers(prefix, suffix);
    if !suffix.is_empty()
        && !matches!(suffix, "（平均）" | "(平均)" | "ごと" | "毎")
        && suffix_comparison.is_none()
    {
        return "unsupported_quantity_expression";
    }
    let expected_semantics =
        if prefix == "平均" || matches!(suffix, "（平均）" | "(平均)") || semantics_basis.is_some()
        {
            QuantitySemantics::Mean
        } else if matches!(suffix, "ごと" | "毎") {
            QuantitySemantics::Period
        } else {
            QuantitySemantics::Scalar
        };
    if expected_semantics == QuantitySemantics::Mean && matches!(suffix, "ごと" | "毎") {
        return "unsupported_quantity_expression";
    }
    let scale = match captures.name("scale").map(|m| m.as_str()) {
        Some("千") => 3,
        Some("万") => 4,
        Some("億") => 8,
        _ => 0,
    };
    let expected_amount = decimal(captures.name("number").unwrap().as_str(), scale);
    let expected_comparison = suffix_comparison.unwrap_or(Comparison::Eq);
    if decimal(&amount.to_string(), 0) != expected_amount
        || comparison != &expected_comparison
        || semantics != &expected_semantics
    {
        "quantity_source_mismatch"
    } else {
        // Prevent a unit supplied from another cell from silently replacing an
        // unknown residue in the quantity basis.
        "quantity_ok"
    }
}

pub(super) fn quantity_issue(
    item: &Item,
    sources: &BTreeMap<&str, &Source>,
) -> Option<&'static str> {
    let AtomicValue::Quantity {
        amount,
        unit,
        comparison,
        interpretation,
        basis,
        unit_basis,
        semantics_basis,
        semantics,
    } = &item.value
    else {
        if matches!(item.value, AtomicValue::QuantityExpression { .. }) {
            return Some("quantity_interpretation_required");
        }
        // Do not inspect unrelated evidence/conditions: a textual method can have numeric context.
        if let AtomicValue::Text { text } = &item.value
            && scan_text(text).quantity
        {
            return Some("quantity_in_text");
        }
        return None;
    };
    let Some(basis) = basis else {
        return Some("missing_quantity_basis");
    };
    // Moving an invented mean from semantics to the property must not bypass the check.
    if item.property.contains("平均") && *semantics != QuantitySemantics::Mean {
        return Some("quantity_semantics_in_property");
    }
    if *semantics != QuantitySemantics::Mean
        && item
            .name
            .as_deref()
            .is_some_and(|name| name.ends_with("平均") || name.ends_with("平均値"))
    {
        return Some("quantity_semantics_in_name");
    }
    let source = sources.get(basis.source.as_str())?;
    // Ranges are not repaired by selecting one endpoint.
    if basis.quote.chars().any(|c| "〜～~".contains(c)) {
        return Some("unsupported_quantity_expression");
    }
    // A separate mean label must be explicitly cited, not inferred from arbitrary evidence.
    // Restrict it to the same row or an earlier column heading in the same workbook/sheet.
    // This checks location and literal wording, not the semantic association of the cells.
    if let Some(label) = semantics_basis {
        let Some(label_source) = sources.get(label.source.as_str()) else {
            return Some("invalid_quantity_semantics_basis");
        };
        let related = match (&source.context, &label_source.context) {
            (Some(value_cell), Some(label_cell)) => {
                source.document == label_source.document
                    && value_cell.sheet == label_cell.sheet
                    && label.source != basis.source
                    && (value_cell.row == label_cell.row
                        || (value_cell.column == label_cell.column
                            && label_cell.row < value_cell.row))
            }
            _ => false,
        };
        if label.quote != "平均" || *semantics != QuantitySemantics::Mean || !related {
            return Some("invalid_quantity_semantics_basis");
        }
    }
    if let QuantityInterpretation::ReviewedLexical { rule } = interpretation {
        return normalized_quantity_issue(rule, &basis.quote, amount, unit, comparison, semantics);
    }
    if *interpretation == QuantityInterpretation::OpaqueUnit {
        let result = opaque_quantity_issue(
            basis,
            amount,
            unit,
            comparison,
            semantics_basis.as_deref(),
            semantics,
        );
        return (result != "quantity_ok").then_some(result);
    }
    for captures in QUANTITY.captures_iter(&source.text) {
        let full = captures.get(0).unwrap();
        let literal = full.as_str().trim();
        let offset = full.as_str().find(literal).unwrap();
        let start_byte = full.start() + offset;
        let end_byte = start_byte + literal.len();
        let start = source.text[..start_byte].chars().count();
        let end = source.text[..end_byte].chars().count();
        if start != basis.start || end != basis.end {
            continue;
        }
        // A second modifier must not be silently dropped (e.g. 平均約4明細).
        let before = source.text[..start_byte].trim_end();
        let after = source.text[end_byte..].trim_start();
        // Do not accept a known-unit prefix of an unknown unit or compound unit.
        if after.starts_with('/')
            || source.text[end_byte..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
        {
            return Some("unsupported_quantity_unit");
        }
        if ["平均", "約", "上限", "最大", "最低", "最小"]
            .iter()
            .any(|p| before.ends_with(p))
            || [
                "以上",
                "以下",
                "以内",
                "未満",
                "を超えた",
                "を超える",
                "を上限",
                "超",
                "程度",
                "ごと",
                "毎",
            ]
            .iter()
            .any(|s| after.starts_with(s))
        {
            return Some("unsupported_quantity_expression");
        }
        // Never accept a substring of an unsupported signed/decimal/range expression.
        let mut preceding = before.chars().rev();
        let previous = preceding.next();
        if previous.is_some_and(|c| c.is_ascii_digit() || "+-−〜～~".contains(c))
            || previous.is_some_and(|c| ".,".contains(c))
                && preceding.next().is_some_and(|c| c.is_ascii_digit())
        {
            return Some("unsupported_quantity_expression");
        }
        if source.text[end_byte..].chars().next().is_some_and(|c| {
            c.is_ascii_digit()
                || "〜～~".contains(c)
                || captures.name("unit").is_none() && ".,".contains(c)
        }) {
            return Some("unsupported_quantity_expression");
        }
        let (expected_amount, expected_unit, expected_comparison, expected_semantics) =
            if let Some(period) = captures.name("period") {
                (
                    "1".to_owned(),
                    match period.as_str() {
                        "日次" => "日",
                        "週次" => "週",
                        "月次" => "月",
                        _ => "年",
                    }
                    .to_owned(),
                    Comparison::Eq,
                    QuantitySemantics::Period,
                )
            } else {
                let prefix = captures.name("prefix").map_or("", |m| m.as_str());
                let suffix = captures.name("suffix").map_or("", |m| m.as_str());
                let prefix_comparison = comparison_from_modifiers(prefix, "");
                let suffix_comparison = comparison_from_modifiers("", suffix);
                if prefix_comparison.is_some()
                    && suffix_comparison.is_some()
                    && prefix_comparison != suffix_comparison
                {
                    return Some("unsupported_quantity_expression");
                }
                let meaning = if prefix == "平均"
                    || matches!(suffix, "（平均）" | "(平均)")
                    || semantics_basis.is_some()
                {
                    QuantitySemantics::Mean
                } else if matches!(suffix, "ごと" | "毎") {
                    QuantitySemantics::Period
                } else {
                    QuantitySemantics::Scalar
                };
                if meaning == QuantitySemantics::Mean && matches!(suffix, "ごと" | "毎") {
                    return Some("unsupported_quantity_expression");
                }
                let mut scale = match captures.name("scale").map(|m| m.as_str()) {
                    Some("千") => 3,
                    Some("万") => 4,
                    Some("億") => 8,
                    _ => 0,
                };
                let mut expected_unit = if let Some(found) = captures.name("unit") {
                    found.as_str().to_owned()
                } else if let Some(evidence) = unit_basis {
                    evidence.quote.clone()
                } else {
                    return Some("missing_quantity_unit_basis");
                };
                if let Some(scale_word) = captures.name("scale") {
                    let scaled_unit = format!("{}{expected_unit}", scale_word.as_str());
                    if *unit == scaled_unit {
                        expected_unit = scaled_unit;
                        scale = 0;
                    }
                }
                (
                    decimal(captures.name("number").unwrap().as_str(), scale),
                    expected_unit,
                    suffix_comparison
                        .or(prefix_comparison)
                        .unwrap_or(Comparison::Eq),
                    meaning,
                )
            };
        return if decimal(&amount.to_string(), 0) != expected_amount
            || *unit != expected_unit
            || comparison != &expected_comparison
            || semantics != &expected_semantics
        {
            Some("quantity_source_mismatch")
        } else {
            None
        };
    }
    let candidates: Vec<_> = QUANTITY
        .captures_iter(&source.text)
        .filter(|c| {
            let m = c.get(0).unwrap();
            let trimmed = m.as_str().trim();
            let start = source.text[..m.start()].chars().count()
                + m.as_str()
                    .find(trimmed)
                    .map_or(0, |n| m.as_str()[..n].chars().count());
            let end = start + trimmed.chars().count();
            start < basis.end
                && end > basis.start
                && (c.name("unit").is_some()
                    || c.name("period").is_some()
                    || c.name("device").is_some())
        })
        .collect();
    let bare_candidates = if candidates.is_empty() {
        let labels = Labels::of(&source.text);
        QUANTITY
            .captures_iter(&source.text)
            .filter(|c| {
                let Some(number) = c.name("number") else {
                    return false;
                };
                let m = c.get(0).unwrap();
                let before = source.text[..number.start()].chars().next_back();
                let after = source.text[m.end()..].chars().next();
                let start = source.text[..number.start()].chars().count();
                let end = source.text[..number.end()].chars().count();
                start >= basis.start
                    && end <= basis.end
                    && !before.is_some_and(|c| c.is_ascii_alphanumeric() || "@./:-".contains(c))
                    && (end == basis.end || after.is_none_or(|c| "）)、。,;: ]}".contains(c)))
                    && labels.holding(&labels.dates, &number.range()).is_none()
            })
            .count()
    } else {
        0
    };
    if candidates.len() + bare_candidates > 1 {
        Some("ambiguous_quantity_basis")
    } else if candidates.len() + bare_candidates == 1 {
        Some("quantity_basis_mismatch")
    } else {
        Some("unsupported_quantity_expression")
    }
}

/// Numbers in a text value that fixed rules classified as non-quantities.
pub(super) fn quantity_exemptions(item: &Item) -> Vec<serde_json::Value> {
    let AtomicValue::Text { text } = &item.value else {
        return vec![];
    };
    scan_text(text)
        .exemptions
        .into_iter()
        .map(|(reason, quote)| serde_json::json!({"item":item.id,"quote":quote,"reason":reason}))
        .collect()
}

pub(super) fn quantity_diagnostic(
    item: &Item,
    sources: &BTreeMap<&str, &Source>,
) -> Option<serde_json::Value> {
    use serde_json::json;
    let code = quantity_issue(item, sources)?;
    let mut result = json!({"code":code,"item":item.id});
    result["message"] = json!(match code {
        "quantity_interpretation_required" =>
            "The source-bound quantity is preserved, but its amount/unit interpretation requires explicit review. Do not convert it to text or invent a normalization.",
        "quantity_basis_mismatch" =>
            "basis must select the complete quantity phrase, including comparison/mean/period modifiers. Keep surrounding meaning in evidence, condition and statement; do not change its meaning to match the parser.",
        "ambiguous_quantity_basis" =>
            "basis contains multiple quantity phrases. Select the intended one explicitly; retain before/after values and other independent claims. The CLI will not choose a number from the submitted amount.",
        "quantity_source_mismatch" =>
            "The selected quantity disagrees with amount, unit, comparison or semantics. Retention/duration is scalar; recurring intervals are period. Do not infer a comparison absent from the source.",
        "unsupported_quantity_unit" =>
            "The unit or compound unit is not fully supported; do not shorten it to a recognized prefix.",
        "unsupported_quantity_expression" =>
            "No complete supported quantity expression matched. This is a validator limitation, not permission to change the source meaning.",
        _ => "Check the quantity fields and their exact source evidence.",
    });
    if let AtomicValue::Quantity {
        basis: Some(basis), ..
    } = &item.value
    {
        result["basis"] = json!(basis);
        result["actual"] = json!(item.value);
        if let Some(source) = sources.get(basis.source.as_str()) {
            let candidates: Vec<_> = QUANTITY.captures_iter(&source.text).filter_map(|c| {
                let m = c.get(0)?;
                let quote = m.as_str().trim();
                let start_byte = m.start() + m.as_str().find(quote)?;
                let start = source.text[..start_byte].chars().count();
                let end = start + quote.chars().count();
                if start >= basis.end || end <= basis.start { return None; }
                Some(json!({"source":basis.source,"start":start,"end":end,"quote":quote,
                    "number":c.name("number").map(|v|v.as_str()),"unit":c.name("unit").map(|v|v.as_str()),
                    "prefix":c.name("prefix").map(|v|v.as_str()),"suffix":c.name("suffix").map(|v|v.as_str()),
                    "note":"lexical candidate only; not an approved interpretation"}))
            }).collect();
            result["candidates"] = json!(candidates);
        }
    } else if let AtomicValue::QuantityExpression { basis } = &item.value {
        result["basis"] = json!(basis);
        result["actual"] = json!(item.value);
    }
    Some(result)
}

/// Only fixed time units; never convert calendar months/years or ambiguous storage units.
pub(super) fn canonical_unit(number: &str, unit: &str) -> (String, String) {
    let factor: u128 = match unit {
        "ミリ秒" | "ms" => 1,
        "秒" => 1000,
        "分" => 60000,
        "時間" => 3600000,
        _ => return (number.into(), unit.into()),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let Some(product) = format!("{whole}{fraction}")
        .parse::<u128>()
        .ok()
        .and_then(|n| n.checked_mul(factor))
    else {
        return (number.into(), unit.into());
    };
    let mut digits = product.to_string();
    if !fraction.is_empty() {
        if digits.len() <= fraction.len() {
            digits = format!(
                "{}{}",
                "0".repeat(fraction.len() + 1 - digits.len()),
                digits
            );
        }
        digits.insert(digits.len() - fraction.len(), '.');
    }
    (decimal(&digits, 0), "ミリ秒".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn source(id: &str, text: &str, context: Option<Value>) -> Source {
        let mut source = json!({"id":id,"document":"doc","location":format!("/{id}"),"text":text});
        if let Some(context) = context {
            source["context"] = context;
        }
        serde_json::from_value(source).unwrap()
    }

    fn cell(sheet: &str, row: u32, column: u32) -> Value {
        json!({"sheet":sheet,"cell":"A1","row":row,"column":column,"number_format":"General"})
    }

    /// A span of `source` quoting the first occurrence of `quote` in `text`,
    /// with offsets in characters as the model records them.
    fn span(source: &str, text: &str, quote: &str) -> Value {
        let byte = text
            .find(quote)
            .unwrap_or_else(|| panic!("{quote} in {text}"));
        let start = text[..byte].chars().count();
        json!({"source":source,"start":start,"end":start + quote.chars().count(),"quote":quote})
    }

    fn item(property: &str, name: &str, value: Value) -> Item {
        serde_json::from_value(json!({"id":"doc/item","name":name,"kind":"specification",
            "subject":"ログイン","property":property,"condition":{"basis":"unspecified"},
            "value":value,"statement":"文","requirements":[],"evidence":[]}))
        .unwrap()
    }

    fn quantity(text: &str, quote: &str, amount: Value, unit: &str, comparison: &str) -> Value {
        json!({"kind":"quantity","amount":amount,"unit":unit,"comparison":comparison,
            "interpretation":{"kind":"canonical"},"basis":span("s1", text, quote)})
    }

    /// The issue of `value` cited from a single source `s1` holding `text`.
    fn issue(text: &str, value: Value) -> Option<&'static str> {
        let source = source("s1", text, None);
        quantity_issue(
            &item("失敗上限", "上限", value),
            &BTreeMap::from([("s1", &source)]),
        )
    }

    #[test]
    fn decimals_are_normalized_exactly_without_rounding_through_floats() {
        for (raw, scale, expected) in [
            ("1,234", 0, "1234"),
            ("1.5", 4, "15000"),
            ("1.23456", 3, "1234.56"),
            ("0.001", 3, "1"),
            ("0.05", 0, "0.05"),
            ("1.50", 0, "1.5"),
            ("15000.0", 0, "15000"),
            ("007", 0, "7"),
            ("0", 0, "0"),
            ("0.0", 0, "0"),
            ("0", 8, "0"),
            // Past the 53 bits of an f64 mantissa: every digit is kept.
            ("9,007,199,254,740,993", 0, "9007199254740993"),
            (
                "123456789012345678901234567890",
                8,
                "12345678901234567890123456789000000000",
            ),
        ] {
            let normalized = decimal(raw, scale);
            assert_eq!(normalized, expected, "{raw} × 10^{scale}");
            // A normalized decimal is its own normal form.
            assert_eq!(decimal(&normalized, 0), normalized, "{raw}");
        }
    }

    #[test]
    fn fixed_time_units_become_milliseconds_and_every_other_unit_is_kept() {
        for (number, unit, expected) in [
            ("1.5", "秒", ("1500", "ミリ秒")),
            ("0.0005", "秒", ("0.5", "ミリ秒")),
            ("2", "分", ("120000", "ミリ秒")),
            ("1", "時間", ("3600000", "ミリ秒")),
            ("250", "ms", ("250", "ミリ秒")),
            ("250.0", "ミリ秒", ("250", "ミリ秒")),
            // Calendar spans and storage units have no fixed length.
            ("3", "月", ("3", "月")),
            ("1", "年", ("1", "年")),
            ("1", "日", ("1", "日")),
            ("2", "GB", ("2", "GB")),
            // What cannot be multiplied exactly is left as written.
            ("1e3", "秒", ("1e3", "秒")),
        ] {
            let (number_out, unit_out) = canonical_unit(number, unit);
            assert_eq!(
                (number_out.as_str(), unit_out.as_str()),
                expected,
                "{number} {unit}"
            );
        }
        // Milliseconds that overflow are left as written, not wrapped.
        let huge = format!("1{}", "0".repeat(35));
        assert_eq!(canonical_unit(&huge, "時間"), (huge.clone(), "時間".into()));
        // One minute is one minute however it is written.
        let minute = canonical_unit("1", "分");
        assert_eq!(canonical_unit("60", "秒"), minute);
        assert_eq!(canonical_unit("60000", "ms"), minute);
    }

    #[test]
    fn modifiers_give_one_comparison_and_conflicting_modifiers_give_none() {
        use Comparison::*;
        for (prefix, suffix, expected) in [
            ("", "", None),
            ("平均", "", None),
            ("約", "", Some(Approx)),
            ("上限", "", Some(Lte)),
            ("最大", "", Some(Lte)),
            ("最低", "", Some(Gte)),
            ("最小", "", Some(Gte)),
            ("", "以上", Some(Gte)),
            ("", "以下", Some(Lte)),
            ("", "以内", Some(Lte)),
            ("", "を上限", Some(Lte)),
            ("", "未満", Some(Lt)),
            ("", "超", Some(Gt)),
            ("", "を超える", Some(Gt)),
            ("", "を超えた", Some(Gt)),
            ("", "程度", Some(Approx)),
            ("", "ごと", None),
            ("", "毎", None),
            ("", "（平均）", None),
            ("", "(平均)", None),
            // Agreeing modifiers say it once; a neutral suffix keeps the prefix.
            ("最大", "以下", Some(Lte)),
            ("約", "程度", Some(Approx)),
            ("最大", "ごと", Some(Lte)),
            // Conflicting or unknown modifiers are never resolved by picking one.
            ("最大", "以上", None),
            ("約", "未満", None),
            ("最大", "前後", None),
        ] {
            assert_eq!(
                comparison_from_modifiers(prefix, suffix),
                expected,
                "{prefix}…{suffix}"
            );
        }
    }

    #[test]
    fn text_quantities_are_found_and_numbers_that_are_not_quantities_are_exempted() {
        use QuantityExemption::*;
        let date = |quote: &str| vec![(CalendarDate, quote.to_owned())];
        for (text, quantity, exemptions) in [
            ("", false, vec![]),
            ("仕様の概要", false, vec![]),
            ("応答は3秒以内", true, vec![]),
            ("日次でバックアップ", true, vec![]),
            ("一度だけ通知する", true, vec![]),
            ("四半期ごとに見直す", true, vec![]),
            // A number before a separate unregistered word may carry a unit.
            ("3 ノードで構成", true, vec![]),
            // A yearless M/D is a ratio unless a temporal particle follows.
            ("3/4 の賛成", true, vec![]),
            ("3/4 に締め切り", false, date("3/4")),
            ("2026年4月1日に開始", false, date("2026年4月1日")),
            ("2026/04/01 開始", false, date("2026/04/01")),
            ("2026 年度の計画", false, date("2026年度")),
            // A date glued to further digits is not a bounded date.
            ("12026年4月", true, vec![]),
            (
                "SHA-256 で署名",
                false,
                vec![(Identifier, "SHA-256".to_owned())],
            ),
            ("x64 環境", false, vec![(Identifier, "x64".to_owned())]),
            ("v1.2 で修正", false, vec![(Version, "v1.2".to_owned())]),
            (
                "第 2 版 を参照",
                false,
                vec![(Version, "第 2 版".to_owned())],
            ),
            // "x4" multiplies; it does not name anything.
            ("x4 構成", true, vec![]),
            // A known unit keeps a number glued to a name a quantity.
            ("Top-5件を返す", true, vec![]),
        ] {
            let scan = scan_text(text);
            assert_eq!(scan.quantity, quantity, "{text}");
            assert_eq!(scan.exemptions, exemptions, "{text}");
        }
    }

    #[test]
    fn every_number_of_a_text_is_classified_and_each_exemption_reported_once() {
        let scan = scan_text("2026年4月1日 と 2026年4月1日 に SHA-256 を 3 回");
        assert!(scan.quantity);
        assert_eq!(
            scan.exemptions,
            vec![
                (QuantityExemption::CalendarDate, "2026年4月1日".to_owned()),
                (QuantityExemption::Identifier, "SHA-256".to_owned()),
            ]
        );
    }

    /// A number the rules name is reported whatever follows it: a space and
    /// a word, a particle, a mark or the end of the text.
    #[test]
    fn an_exemption_is_reported_whatever_follows_the_number() {
        use QuantityExemption::*;
        for (text, expected) in [
            ("SHA-256", vec![(Identifier, "SHA-256")]),
            ("SHA-256で署名", vec![(Identifier, "SHA-256")]),
            ("方式は SHA-256。", vec![(Identifier, "SHA-256")]),
            ("ver.1.2", vec![(Version, "ver.1.2")]),
            // A name is one, whatever numbers it holds.
            ("v1.2.3", vec![(Version, "v1.2.3")]),
            ("v1.2。", vec![(Version, "v1.2")]),
            (
                "v1.2、v1.3 に対応",
                vec![(Version, "v1.2"), (Version, "v1.3")],
            ),
            ("4/1まで", vec![(CalendarDate, "4/1")]),
            ("2026/04/01", vec![(CalendarDate, "2026/04/01")]),
            ("第 1.2 版", vec![(Version, "第 1.2 版")]),
            // No rule names these.
            ("10:00、3ノード、3/4", vec![]),
        ] {
            let scan = scan_text(text);
            assert!(!scan.quantity, "{text}");
            let found: Vec<_> = scan
                .exemptions
                .iter()
                .map(|(kind, quote)| (*kind, quote.as_str()))
                .collect();
            assert_eq!(found, expected, "{text}");
        }
        // One read with its unit is a quantity, and not a name as well.
        for text in ["Top-5件", "Top-5 件を表示"] {
            let scan = scan_text(text);
            assert!(scan.quantity && scan.exemptions.is_empty(), "{text}");
        }
    }

    #[test]
    fn calendar_dates_must_be_complete_and_bounded() {
        let bounded = |text: &str, place: Range<usize>| {
            let labels = Labels::of(text);
            labels.holding(&labels.dates, &place)
        };
        let month_day = |text: &str, place: Range<usize>| {
            let labels = Labels::of(text);
            labels.holding(&labels.month_days, &place)
        };
        assert_eq!(bounded("2026/04/01", 0..10), Some("2026/04/01".into()));
        assert_eq!(bounded("2026-12", 0..7), Some("2026-12".into()));
        // Month 13 ends the date at month 1, so it no longer covers the number.
        assert_eq!(bounded("2026/13/01", 0..10), None);
        assert_eq!(bounded("2026/04/011", 0..11), None);
        assert_eq!(bounded("12026/04/01", 1..11), None);
        assert_eq!(month_day("12/31まで", 0..5), Some("12/31".into()));
        assert_eq!(month_day("12/31 から", 3..5), Some("12/31".into()));
        assert_eq!(month_day("12/31", 0..5), None);
        assert_eq!(month_day("1/2/3に", 4..5), None);
        assert_eq!(month_day("13/1に", 3..4), None);
        assert_eq!(spaced_date("2026 年度", &(0..4)), Some("2026年度".into()));
        assert_eq!(
            spaced_date("2026  年4月", &(0..4)),
            Some("2026年4月".into())
        );
        // Without spacing the bounded date decides; digits after the
        // spacing make another number, not a date.
        assert_eq!(spaced_date("2026年度", &(0..4)), None);
        assert_eq!(spaced_date("2026 1月", &(0..4)), None);
        assert_eq!(spaced_date("2026 年度1", &(0..4)), None);
    }

    #[test]
    fn identifiers_need_a_letter_glued_before_the_number() {
        use QuantityExemption::*;
        for (text, number, expected) in [
            ("voyage-4 モデル", (7, 8), Some((Identifier, "voyage-4"))),
            // The name runs on past the number.
            ("gpt-4o-mini で", (4, 5), Some((Identifier, "gpt-4o-mini"))),
            ("ver.2 で", (4, 5), Some((Version, "ver.2"))),
            ("V3 で", (1, 2), Some((Version, "V3"))),
            ("x86 向け", (1, 3), Some((Identifier, "x86"))),
            ("x4 構成", (1, 2), None),
            ("-5 日", (1, 2), None),
            ("あ5 件", (3, 4), None),
            ("5 件", (0, 1), None),
        ] {
            assert_eq!(
                Glued::default()
                    .identifier(text, &(number.0..number.1))
                    .map(|(kind, name)| (kind, &text[name])),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn a_canonical_quantity_must_agree_with_its_complete_cited_phrase() {
        let text = "応答は3秒以内とする";
        for (amount, unit, comparison, expected) in [
            (json!(3), "秒", "lte", None),
            (json!(3.0), "秒", "lte", None),
            (json!(3), "秒", "eq", Some("quantity_source_mismatch")),
            (json!(4), "秒", "lte", Some("quantity_source_mismatch")),
            // Validation compares the cited unit; it does not convert it.
            (
                json!(3000),
                "ミリ秒",
                "lte",
                Some("quantity_source_mismatch"),
            ),
        ] {
            assert_eq!(
                issue(
                    text,
                    quantity(text, "3秒以内", amount.clone(), unit, comparison)
                ),
                expected,
                "{amount} {unit} {comparison}"
            );
        }
        // A basis that leaves the modifier out is pointed at the whole phrase.
        assert_eq!(
            issue(text, quantity(text, "3秒", json!(3), "秒", "lte")),
            Some("quantity_basis_mismatch")
        );
        let two = "初回3秒、以降5秒";
        assert_eq!(
            issue(two, quantity(two, two, json!(3), "秒", "eq")),
            Some("ambiguous_quantity_basis")
        );
        assert_eq!(
            issue("未定", quantity("未定", "未定", json!(0), "秒", "eq")),
            Some("unsupported_quantity_expression")
        );
        let mut missing = quantity(text, "3秒以内", json!(3), "秒", "lte");
        missing.as_object_mut().unwrap().remove("basis");
        assert_eq!(issue(text, missing), Some("missing_quantity_basis"));
    }

    #[test]
    fn scales_periods_and_means_are_read_from_the_phrase() {
        let mean = |semantics: &str| {
            let mut value = quantity("平均4明細", "平均4明細", json!(4), "明細", "eq");
            value["semantics"] = json!(semantics);
            issue("平均4明細", value)
        };
        assert_eq!(mean("mean"), None);
        assert_eq!(mean("scalar"), Some("quantity_source_mismatch"));
        // A scale word multiplies the amount, or joins the unit.
        let scaled = |amount: Value, unit: &str| {
            issue(
                "1.5万件",
                quantity("1.5万件", "1.5万件", amount, unit, "eq"),
            )
        };
        assert_eq!(scaled(json!(15000), "件"), None);
        assert_eq!(scaled(json!(1.5), "万件"), None);
        assert_eq!(scaled(json!(1.5), "件"), Some("quantity_source_mismatch"));
        let period = |semantics: &str| {
            let mut value = quantity("月次で集計", "月次", json!(1), "月", "eq");
            value["semantics"] = json!(semantics);
            issue("月次で集計", value)
        };
        assert_eq!(period("period"), None);
        assert_eq!(period("scalar"), Some("quantity_source_mismatch"));
        // A bare number takes its unit only from a cited unit basis.
        let mut bare = quantity("上限 3", "上限 3", json!(3), "回", "lte");
        assert_eq!(
            issue("上限 3", bare.clone()),
            Some("missing_quantity_unit_basis")
        );
        bare["unit_basis"] = json!({"source":"s2","start":0,"end":1,"quote":"回"});
        assert_eq!(issue("上限 3", bare), None);
    }

    #[test]
    fn partial_signed_ranged_and_compound_quantities_are_refused() {
        for (text, quote, unit, expected) in [
            ("3〜5秒", "3〜5秒", "秒", "unsupported_quantity_expression"),
            (
                "平均約4明細",
                "約4明細",
                "明細",
                "unsupported_quantity_expression",
            ),
            ("-5日", "5日", "日", "unsupported_quantity_expression"),
            ("100件/ノード", "100件", "件", "unsupported_quantity_unit"),
            ("5msec", "5ms", "ms", "unsupported_quantity_unit"),
        ] {
            assert_eq!(
                issue(text, quantity(text, quote, json!(5), unit, "eq")),
                Some(expected),
                "{quote} in {text}"
            );
        }
    }

    #[test]
    fn a_mean_must_be_stated_by_the_semantics_not_by_the_property_or_name() {
        let text = "4明細";
        let value = || quantity(text, text, json!(4), "明細", "eq");
        let source = source("s1", text, None);
        let sources = BTreeMap::from([("s1", &source)]);
        assert_eq!(
            quantity_issue(&item("平均明細数", "明細数", value()), &sources),
            Some("quantity_semantics_in_property")
        );
        assert_eq!(
            quantity_issue(&item("明細数", "明細数の平均値", value()), &sources),
            Some("quantity_semantics_in_name")
        );
        assert_eq!(
            quantity_issue(&item("明細数", "明細数", value()), &sources),
            None
        );
    }

    #[test]
    fn a_mean_label_counts_only_from_the_same_row_or_a_heading_above() {
        let value_cell = source("s2", "4明細", Some(cell("表", 3, 2)));
        let check = |label: Source, label_id: &str, quote: &str, semantics: &str| {
            let mut value = json!({"kind":"quantity","amount":4,"unit":"明細","comparison":"eq",
                "interpretation":{"kind":"canonical"},"semantics":semantics,
                "basis":span("s2", "4明細", "4明細"),
                "semantics_basis":{"source":label_id,"start":0,"end":quote.chars().count(),"quote":quote}});
            if semantics == "scalar" {
                value.as_object_mut().unwrap().remove("semantics");
            }
            let sources = BTreeMap::from([("s1", &label), ("s2", &value_cell)]);
            quantity_issue(&item("明細数", "明細数", value), &sources)
        };
        let label = |sheet: &str, row: u32, column: u32| {
            source("s1", "平均", Some(cell(sheet, row, column)))
        };
        let invalid = Some("invalid_quantity_semantics_basis");
        assert_eq!(check(label("表", 3, 1), "s1", "平均", "mean"), None);
        assert_eq!(check(label("表", 1, 2), "s1", "平均", "mean"), None);
        for (case, result) in [
            (
                "another sheet",
                check(label("別表", 3, 1), "s1", "平均", "mean"),
            ),
            ("below", check(label("表", 4, 2), "s1", "平均", "mean")),
            (
                "another column",
                check(label("表", 1, 3), "s1", "平均", "mean"),
            ),
            (
                "other wording",
                check(label("表", 3, 1), "s1", "平均値", "mean"),
            ),
            ("not cited", check(label("表", 3, 1), "s9", "平均", "mean")),
            (
                "the value cell",
                check(label("表", 3, 1), "s2", "平均", "mean"),
            ),
            ("scalar", check(label("表", 3, 1), "s1", "平均", "scalar")),
            (
                "no context",
                check(source("s1", "平均", None), "s1", "平均", "mean"),
            ),
        ] {
            assert_eq!(result, invalid, "{case}");
        }
    }

    #[test]
    fn an_opaque_unit_is_cited_once_with_a_strict_number_before_it() {
        let opaque = |quote: &str, amount: Value, unit: &str, comparison: &str| {
            issue(
                quote,
                json!({"kind":"quantity","amount":amount,"unit":unit,"comparison":comparison,
                    "interpretation":{"kind":"opaque_unit"},"basis":span("s1", quote, quote)}),
            )
        };
        for (quote, amount, unit, comparison, expected) in [
            ("3ノード", json!(3), "ノード", "eq", None),
            ("最大3ノード", json!(3), "ノード", "lte", None),
            ("3 ノード程度", json!(3), "ノード", "approx", None),
            ("1.2万 ノード", json!(12000), "ノード", "eq", None),
            ("40問", json!(40), "問", "eq", None),
            (
                "最大3ノード",
                json!(3),
                "ノード",
                "eq",
                Some("quantity_source_mismatch"),
            ),
            (
                "3ノード、2ノード",
                json!(3),
                "ノード",
                "eq",
                Some("ambiguous_quantity_basis"),
            ),
            (
                "3ノードA",
                json!(3),
                "ノード",
                "eq",
                Some("unsupported_quantity_unit"),
            ),
            (
                "3ノード/秒",
                json!(3),
                "ノード",
                "eq",
                Some("unsupported_quantity_unit"),
            ),
            // The unit cannot take digits from the amount.
            (
                "31ノード",
                json!(3),
                "1ノード",
                "eq",
                Some("unsupported_quantity_unit"),
            ),
            (
                "約3ノード以上",
                json!(3),
                "ノード",
                "approx",
                Some("unsupported_quantity_expression"),
            ),
            (
                "三ノード",
                json!(3),
                "ノード",
                "eq",
                Some("unsupported_quantity_expression"),
            ),
        ] {
            assert_eq!(
                opaque(quote, amount, unit, comparison),
                expected,
                "{quote} as {unit}"
            );
        }
    }

    #[test]
    fn reviewed_lexical_rules_accept_only_their_registered_wording() {
        let reviewed = |rule: &str, quote: &str, amount: u32, unit: &str, semantics: &str| {
            let mut value = json!({"kind":"quantity","amount":amount,"unit":unit,"comparison":"eq",
                "interpretation":{"kind":"reviewed_lexical","rule":rule},
                "basis":span("s1", quote, quote)});
            if semantics != "scalar" {
                value["semantics"] = json!(semantics);
            }
            issue(quote, value)
        };
        assert_eq!(reviewed("once", "一度だけ", 1, "回", "scalar"), None);
        assert_eq!(reviewed("once", "一回だけ", 1, "回", "scalar"), None);
        assert_eq!(
            reviewed("once", "二度だけ", 2, "回", "scalar"),
            Some("unsupported_quantity_expression")
        );
        assert_eq!(
            reviewed("once", "一度だけ", 2, "回", "scalar"),
            Some("quantity_source_mismatch")
        );
        assert_eq!(
            reviewed("quarterly", "四半期ごとに", 1, "四半期", "period"),
            None
        );
        assert_eq!(
            reviewed("quarterly", "四半期毎", 1, "四半期", "scalar"),
            Some("quantity_source_mismatch")
        );
        assert_eq!(
            reviewed("quarterly", "一度だけ", 1, "回", "scalar"),
            Some("unsupported_quantity_expression")
        );
    }

    #[test]
    fn text_and_pending_values_are_checked_for_hidden_quantities() {
        let text = |text: &str| json!({"kind":"text","text":text});
        assert_eq!(
            issue("3件まで処理", text("3件まで処理")),
            Some("quantity_in_text")
        );
        assert_eq!(
            issue("2026年4月1日に開始", text("2026年4月1日に開始")),
            None
        );
        assert_eq!(
            issue(
                "3件",
                json!({"kind":"quantity_expression","basis":span("s1", "3件", "3件")})
            ),
            Some("quantity_interpretation_required")
        );
        let exempted = item("方式", "方式", text("SHA-256 で署名"));
        assert_eq!(
            quantity_exemptions(&exempted),
            vec![json!({"item":"doc/item","quote":"SHA-256","reason":"identifier"})]
        );
        let counted = item("方式", "方式", text("3件まで処理"));
        assert!(quantity_exemptions(&counted).is_empty());
    }

    #[test]
    fn a_diagnostic_lists_the_lexical_candidates_inside_the_basis() {
        let text = "応答は3秒以内とする";
        let source = source("s1", text, None);
        let sources = BTreeMap::from([("s1", &source)]);
        let wrong = item(
            "応答時間",
            "応答時間",
            quantity(text, "3秒", json!(3), "秒", "lte"),
        );
        let diagnostic = quantity_diagnostic(&wrong, &sources).unwrap();
        assert_eq!(diagnostic["code"], "quantity_basis_mismatch");
        assert_eq!(diagnostic["item"], "doc/item");
        assert!(diagnostic["message"].as_str().unwrap().contains("basis"));
        assert_eq!(diagnostic["basis"]["quote"], "3秒");
        let candidates = diagnostic["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 1, "{candidates:?}");
        assert_eq!(candidates[0]["quote"], "3秒以内");
        assert_eq!(
            (&candidates[0]["start"], &candidates[0]["end"]),
            (&json!(3), &json!(7))
        );
        assert_eq!(candidates[0]["suffix"], "以内");
        let right = item(
            "応答時間",
            "応答時間",
            quantity(text, "3秒以内", json!(3), "秒", "lte"),
        );
        assert_eq!(quantity_diagnostic(&right, &sources), None);
    }
}
