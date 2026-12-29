//! Converting a text original (.txt, .md, .csv, .tsv) written in another
//! encoding than UTF-8 to the UTF-8 import reads. Converted by hand, such a
//! file is often garbled: read in the wrong encoding, or with bytes the
//! encoding lacks replaced. Here the bytes are decoded without replacement, in
//! the encoding the user names or the one encoding they read as Japanese text
//! in, so that a conversion either gives the characters the file holds or
//! changes nothing.
//!
//! UTF-16 without a byte order mark is told by its NUL bytes, which every
//! line break and ASCII character has. A short text without any reads in
//! other encodings too: it is never converted unless the user names one.

use crate::data::Rejection;
use anyhow::{Result, ensure};
use encoding_rs::{EUC_JP, Encoding, ISO_2022_JP, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE};
use serde_json::{Value, json};
use std::borrow::Cow;

/// The formats import reads in UTF-8 alone, as lowercase extensions.
pub const FORMATS: &[&str] = &["txt", "md", "csv", "tsv"];

/// Lines of the converted text shown so that a person can tell it reads right.
const SAMPLE_LINES: usize = 3;
/// Characters of a sample line shown.
const SAMPLE_CHARACTERS: usize = 60;

/// A text original decoded and written in UTF-8.
pub struct Converted {
    pub bytes: Vec<u8>,
    /// The encoding the original was read in.
    pub encoding: &'static Encoding,
    /// Whether the UTF-8 text starts with a byte order mark: CSV and TSV do,
    /// as Excel reads them in UTF-8 only with one.
    pub bom: bool,
    /// The first lines holding other characters than ASCII, cut short.
    pub sample: Vec<String>,
}

/// Whether `format`, a lowercase extension, is one of [`FORMATS`].
pub fn is_text(format: &str) -> bool {
    FORMATS.contains(&format)
}

/// The encoding named `label` (a WHATWG label such as shift_jis, euc-jp or
/// utf-16le), which a text original may be converted from.
pub fn encoding(label: &str) -> Result<&'static Encoding> {
    let label = label.trim();
    // cp932 is what Windows calls Shift_JIS, which encoding_rs decodes as
    // Windows does, but not one of its labels.
    let found = if label.eq_ignore_ascii_case("cp932") {
        Some(SHIFT_JIS)
    } else {
        Encoding::for_label_no_replacement(label.as_bytes())
    };
    match found {
        Some(encoding) if encoding != UTF_8 && encoding.name() != "x-user-defined" => Ok(encoding),
        Some(_) => {
            anyhow::bail!("--encoding names the encoding the original is written in, not UTF-8")
        }
        None => anyhow::bail!(
            "unknown encoding {label}; name it as shift_jis, euc-jp, iso-2022-jp, utf-16le, utf-16be or another WHATWG label"
        ),
    }
}

/// Whether the UTF-8 bytes `raw` are text written in ISO-2022-JP, whose
/// escape sequences UTF-8 would read as text.
pub fn is_iso_2022_jp(raw: &[u8]) -> bool {
    raw.windows(3)
        .any(|w| matches!(w, b"\x1b$@" | b"\x1b$B" | b"\x1b(I"))
        && strict(ISO_2022_JP, raw).is_some()
}

/// The text original `raw`, of the format `format`, written in UTF-8; `None`
/// when it is UTF-8 already. It is read in `named` when given, else in the
/// encoding its byte order mark names, else in the one encoding of Shift_JIS
/// and EUC-JP it reads as Japanese text in (ISO-2022-JP when its escape
/// sequences say so), unless it reads as Japanese in UTF-16 too. An original
/// that does not read in the encoding, or whose encoding is not found
/// unambiguously, is refused with the code `encoding_unknown` or
/// `encoding_ambiguous`.
pub fn convert(
    raw: &[u8],
    format: &str,
    named: Option<&'static Encoding>,
) -> Result<Option<Converted>> {
    let (encoding, body) = match named {
        Some(encoding)
            if utf8(raw) && utf16_read_as_ascii(raw).is_none_or(|(found, _)| found != encoding) =>
        {
            return Ok(None);
        }
        Some(encoding) => (encoding, without_bom(raw, encoding)),
        None => match detect(raw)? {
            Some(found) => found,
            None => return Ok(None),
        },
    };
    let text = strict(encoding, body).ok_or_else(|| {
        rejection(
            "encoding_unknown",
            format!(
                "the original holds bytes that {} does not define; name the encoding it is written in with --encoding",
                encoding.name()
            ),
        )
    })?;
    ensure!(
        !text.contains('\0'),
        "the original read in {} holds NUL characters; it is not a text file",
        encoding.name()
    );
    let bom = matches!(format, "csv" | "tsv");
    let mut bytes = Vec::with_capacity(text.len() + 3);
    if bom {
        bytes.extend_from_slice(b"\xEF\xBB\xBF");
    }
    bytes.extend_from_slice(text.as_bytes());
    Ok(Some(Converted {
        bytes,
        encoding,
        bom,
        sample: sample(&text),
    }))
}

/// Whether `raw` is UTF-8 that import reads as it is. UTF-16 without a byte
/// order mark may be UTF-8 too, with NUL in every other byte.
fn utf8(raw: &[u8]) -> bool {
    !raw.contains(&0) && std::str::from_utf8(raw).is_ok() && !is_iso_2022_jp(raw)
}

/// UTF-16 without a byte order mark, where the UTF-8 bytes `raw` are all
/// ASCII and may be it, with the start of the text they then are: hiragana
/// alone up to み (U+3041 to U+307E) is written in UTF-16 with ASCII bytes, and
/// so are some words of kanji, told by the control characters among the bytes.
/// A few characters read so by chance, as the digits 0A0B do, and are not told.
pub fn utf16_read_as_ascii(raw: &[u8]) -> Option<(&'static Encoding, String)> {
    const LEAST: usize = 4;
    if !raw.is_ascii() || !raw.len().is_multiple_of(2) || raw.len() < 2 * LEAST {
        return None;
    }
    let controls = raw
        .iter()
        .any(|byte| byte.is_ascii_control() && !byte.is_ascii_whitespace());
    [UTF_16LE, UTF_16BE].into_iter().find_map(|encoding| {
        let text = strict(encoding, raw)?;
        let read = text.chars().all(|c| matches!(c, '\u{3041}'..='\u{307E}'))
            || controls && text.chars().all(japanese);
        read.then(|| (encoding, sample(&text).join(" ")))
    })
}

/// Whether `c` is a character of Japanese text other than ASCII: one
/// Shift_JIS has too, or one of the few it lacks that Japanese is written
/// with. Other kanji are not taken: a word of kanji in Shift_JIS reads as
/// such in UTF-16.
fn japanese(c: char) -> bool {
    // Marks macOS and Java write otherwise than Windows, the kanji for daily
    // use of JIS X 0213, and the kanji beyond the first plane, as 𠮷 is.
    const BESIDE_SHIFT_JIS: &[char] = &['〜', '−', '‖', '—', '剝', '塡', '頰'];
    BESIDE_SHIFT_JIS.contains(&c) || matches!(c, '\u{20000}'..='\u{323AF}') || {
        let mut buffer = [0; 4];
        !c.is_ascii() && !implausible(c) && !SHIFT_JIS.encode(c.encode_utf8(&mut buffer)).2
    }
}

/// `raw` read as Japanese text in UTF-16 without a byte order mark, in each
/// byte order it reads so in. Bytes of another encoding hardly ever read so,
/// but where a text is of two or three characters.
fn japanese_utf16(raw: &[u8]) -> Vec<(&'static Encoding, Cow<'_, str>)> {
    if !raw.len().is_multiple_of(2) {
        return vec![];
    }
    [UTF_16LE, UTF_16BE]
        .into_iter()
        .filter_map(|encoding| strict(encoding, raw).map(|text| (encoding, text)))
        .filter(|(_, text)| text.chars().all(japanese))
        .collect()
}

/// `raw` without the byte order mark of `encoding`.
fn without_bom<'a>(raw: &'a [u8], encoding: &'static Encoding) -> &'a [u8] {
    match Encoding::for_bom(raw) {
        Some((found, length)) if found == encoding => &raw[length..],
        _ => raw,
    }
}

/// `raw` decoded in `encoding`, or `None` when it holds bytes the encoding
/// does not define.
fn strict<'a>(encoding: &'static Encoding, raw: &'a [u8]) -> Option<Cow<'a, str>> {
    encoding.decode_without_bom_handling_and_without_replacement(raw)
}

/// The encoding of the text `raw` and its bytes after the byte order mark;
/// `None` when it is UTF-8.
fn detect(raw: &[u8]) -> Result<Option<(&'static Encoding, &[u8])>> {
    if let Some((encoding, length)) = Encoding::for_bom(raw) {
        if encoding != UTF_8 {
            return Ok(Some((encoding, &raw[length..])));
        }
        if std::str::from_utf8(raw).is_err() {
            return Err(rejection(
                "encoding_unknown",
                "the original starts with a UTF-8 byte order mark but holds bytes UTF-8 does not define; it is damaged",
            ));
        }
        return Ok(None);
    }
    if raw.contains(&0) {
        return Err(rejection(
            "encoding_unknown",
            "the original holds NUL bytes and no byte order mark: it is binary, or UTF-16 without a byte order mark, which is converted only with --encoding utf-16le or utf-16be",
        ));
    }
    if std::str::from_utf8(raw).is_ok() {
        return Ok(is_iso_2022_jp(raw).then_some((ISO_2022_JP, raw)));
    }
    let readings: Vec<(&'static Encoding, Cow<'_, str>)> = [SHIFT_JIS, EUC_JP]
        .into_iter()
        .filter_map(|encoding| strict(encoding, raw).map(|text| (encoding, text)))
        .filter(|(_, text)| !text.chars().any(implausible))
        .collect();
    // Japanese text written in EUC-JP often reads in Shift_JIS too, as
    // half-width katakana and kanji, but never with kana: Shift_JIS writes
    // them with lead bytes EUC-JP does not use.
    let with_kana: Vec<_> = readings.iter().filter(|(_, text)| kana(text)).collect();
    // UTF-16 is never taken unnamed, but keeps another from being taken.
    let utf16 = japanese_utf16(raw);
    match (readings.as_slice(), with_kana.as_slice()) {
        ([(encoding, _)], _) | (_, [(encoding, _)]) if utf16.is_empty() => {
            Ok(Some((*encoding, raw)))
        }
        ([], _) if !utf16.is_empty() => Err(rejection(
            "encoding_unknown",
            format!(
                "the original is neither UTF-8 nor Japanese text in Shift_JIS, EUC-JP or ISO-2022-JP, but reads in UTF-16 without a byte order mark, which is converted only when named: show the user {}, and convert it with --encoding <encoding> if it reads right",
                utf16
                    .iter()
                    .map(|(encoding, text)| format!("{} ({})", sample(text).join(" "), label(encoding)))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
        )),
        ([], _) => Err(rejection(
            "encoding_unknown",
            "the original is neither UTF-8 nor Japanese text in Shift_JIS, EUC-JP or ISO-2022-JP; name the encoding it is written in with --encoding",
        )),
        _ => Err(Rejection(json!({
            "code": "encoding_ambiguous",
            "message": "the original reads in more than one encoding; show the user the candidates and name the one that reads right with --encoding",
            "candidates": readings
                .iter()
                .chain(&utf16)
                .map(|(encoding, text)| json!({"encoding": label(encoding), "sample": sample(text)}))
                .collect::<Vec<Value>>(),
        }))
        .into()),
    }
}

/// A character Japanese text does not hold, which a wrong encoding reads: a
/// C1 control or a private use character. The ASCII controls are held: old
/// files end with U+001A, and cells break their lines with U+000B.
fn implausible(c: char) -> bool {
    matches!(c, '\u{80}'..='\u{9F}' | '\u{E000}'..='\u{F8FF}')
}

/// Whether `text` holds hiragana or full-width katakana.
fn kana(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{3041}'..='\u{30FF}'))
}

/// The label `--encoding` takes for `encoding`.
pub fn label(encoding: &'static Encoding) -> String {
    encoding.name().to_lowercase()
}

/// The first lines of `text` that hold other characters than ASCII, cut short.
fn sample(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !line.is_ascii())
        .take(SAMPLE_LINES)
        .map(|line| {
            let line = line.trim();
            match line.char_indices().nth(SAMPLE_CHARACTERS) {
                Some((end, _)) => format!("{}…", &line[..end]),
                None => line.to_owned(),
            }
        })
        .collect()
}

fn rejection(code: &str, message: impl Into<String>) -> anyhow::Error {
    Rejection(json!({"code": code, "message": message.into()})).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "要件一覧\r\n1,ログイン画面を表示する\r\n2,ﾊﾝｶｸの帳票を出力する\r\n";

    fn encoded(encoding: &'static Encoding, text: &str) -> Vec<u8> {
        let (bytes, _, unmappable) = encoding.encode(text);
        assert!(!unmappable);
        bytes.into_owned()
    }

    fn code(error: &anyhow::Error) -> Value {
        crate::data::rejection(error).unwrap()["code"].clone()
    }

    #[test]
    fn japanese_encodings_are_found_and_written_in_utf8() {
        // ISO-2022-JP writes half-width katakana as full-width ones.
        let full_width = TEXT.replace("ﾊﾝｶｸ", "ハンカク");
        for (encoding, text) in [
            (SHIFT_JIS, TEXT),
            (EUC_JP, TEXT),
            (ISO_2022_JP, full_width.as_str()),
        ] {
            let converted = convert(&encoded(encoding, text), "txt", None)
                .unwrap()
                .unwrap();
            assert_eq!(converted.encoding, encoding);
            assert_eq!(converted.bytes, text.as_bytes(), "{}", encoding.name());
            assert!(!converted.bom);
            assert_eq!(converted.sample[0], "要件一覧");
        }
    }

    #[test]
    fn utf16_is_read_from_its_byte_order_mark_or_its_name() {
        for encoding in [UTF_16LE, UTF_16BE] {
            // encoding_rs encodes into UTF-16 as UTF-8, so the units are written here.
            let order = |u: u16| {
                if encoding == UTF_16LE {
                    u.to_le_bytes()
                } else {
                    u.to_be_bytes()
                }
            };
            let units: Vec<u8> = TEXT.encode_utf16().flat_map(order).collect();
            let raw = [order(0xFEFF).as_slice(), &units].concat();
            let converted = convert(&raw, "csv", None).unwrap().unwrap();
            assert_eq!(converted.encoding, encoding);
            assert_eq!(&converted.bytes[3..], TEXT.as_bytes());
            assert!(converted.bom);
            // Without its byte order mark it is found only when named.
            let error = convert(&units, "txt", None).err().unwrap();
            assert_eq!(code(&error), "encoding_unknown");
            let named = convert(&units, "txt", Some(encoding)).unwrap().unwrap();
            assert_eq!(named.bytes, TEXT.as_bytes());
        }
    }

    #[test]
    fn utf8_is_left_as_it_is() {
        assert!(convert(TEXT.as_bytes(), "txt", None).unwrap().is_none());
        let with_bom = [b"\xEF\xBB\xBF".as_slice(), TEXT.as_bytes()].concat();
        assert!(convert(&with_bom, "md", None).unwrap().is_none());
        assert!(
            convert(TEXT.as_bytes(), "txt", Some(SHIFT_JIS))
                .unwrap()
                .is_none()
        );
        let damaged = [b"\xEF\xBB\xBF".as_slice(), &encoded(SHIFT_JIS, TEXT)].concat();
        assert_eq!(
            code(&convert(&damaged, "md", None).err().unwrap()),
            "encoding_unknown"
        );
    }

    #[test]
    fn bytes_the_encoding_lacks_refuse_the_conversion() {
        let raw = encoded(SHIFT_JIS, TEXT);
        // Shift_JIS text holds bytes EUC-JP does not define.
        let error = convert(&raw, "txt", Some(EUC_JP)).err().unwrap();
        assert_eq!(code(&error), "encoding_unknown");
        // A byte no Japanese encoding defines.
        let error = convert(&[raw.as_slice(), b"\xFF"].concat(), "txt", None)
            .err()
            .unwrap();
        assert_eq!(code(&error), "encoding_unknown");
    }

    #[test]
    fn text_without_kana_that_reads_in_both_is_ambiguous() {
        // Kanji alone, which EUC-JP and Shift_JIS both read.
        let raw = encoded(EUC_JP, "仕様");
        assert!(strict(SHIFT_JIS, &raw).is_some());
        let error = convert(&raw, "txt", None).err().unwrap();
        let payload = crate::data::rejection(&error).unwrap();
        assert_eq!(payload["code"], "encoding_ambiguous");
        let candidates: Vec<&str> = payload["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["encoding"].as_str().unwrap())
            .collect();
        assert_eq!(candidates, ["shift_jis", "euc-jp"]);
        assert_eq!(payload["candidates"][1]["sample"][0], "仕様");
        let named = convert(&raw, "txt", Some(EUC_JP)).unwrap().unwrap();
        assert_eq!(named.bytes, "仕様".as_bytes());
    }

    #[test]
    fn euc_jp_that_reads_in_shift_jis_too_is_told_by_its_kana() {
        // Shift_JIS reads it as ﾄ｢ﾉｼ､ﾎｽﾐﾎﾏ.
        let text = "帳票の出力";
        let raw = encoded(EUC_JP, text);
        assert!(strict(SHIFT_JIS, &raw).is_some());
        let converted = convert(&raw, "txt", None).unwrap().unwrap();
        assert_eq!(converted.encoding, EUC_JP);
        assert_eq!(converted.bytes, text.as_bytes());
    }

    #[test]
    fn utf16_without_a_byte_order_mark_and_nul_is_not_taken_for_another_encoding() {
        type Order = fn(u16) -> [u8; 2];
        let written =
            |text: &str, order: Order| -> Vec<u8> { text.encode_utf16().flat_map(order).collect() };
        let orders: [(&'static Encoding, Order); 2] =
            [(UTF_16LE, u16::to_le_bytes), (UTF_16BE, u16::to_be_bytes)];
        // Words read whole or in part in Shift_JIS or EUC-JP, as 蘰,g條. A few
        // short ones are ASCII, as 住所 is OO@b, which nothing tells.
        for text in [
            "日本語",
            "在庫管理",
            "承認済",
            "確認",
            "設計書",
            "品名・数量",
            "受注データ",
            "要件",
            "仕様",
            "顧客名簿①",
            "請求金額",
            "検査済み",
            "議事録",
            "変更点",
            // Characters Shift_JIS does not have.
            "𠮷野家",
            "東京〜大阪",
            "剝離の補塡",
        ] {
            for (encoding, order) in orders {
                let raw = written(text, order);
                assert!(!raw.contains(&0), "{text}");
                let error = convert(&raw, "txt", None).err().unwrap();
                let payload = crate::data::rejection(&error).unwrap();
                match payload["code"].as_str().unwrap() {
                    "encoding_ambiguous" => {
                        let candidates = payload["candidates"].as_array().unwrap();
                        assert!(
                            candidates
                                .contains(&json!({"encoding":label(encoding),"sample":[text]})),
                            "{payload}"
                        );
                    }
                    code => {
                        assert_eq!(code, "encoding_unknown");
                        assert!(
                            payload["message"].as_str().unwrap().contains(text),
                            "{payload}"
                        );
                    }
                }
                let named = convert(&raw, "txt", Some(encoding)).unwrap().unwrap();
                assert_eq!(named.bytes, text.as_bytes());
            }
        }
        // Hiragana alone is ASCII in UTF-16, and so is 株式会社: read as UTF-8,
        // it is told to be both, and converted when named, once.
        for ((encoding, order), text) in orders
            .into_iter()
            .flat_map(|order| [(order, "あいうえお"), (order, "株式会社")])
        {
            let raw = written(text, order);
            assert!(convert(&raw, "txt", None).unwrap().is_none());
            assert_eq!(utf16_read_as_ascii(&raw), Some((encoding, text.to_owned())));
            let named = convert(&raw, "txt", Some(encoding)).unwrap().unwrap();
            assert_eq!(named.bytes, text.as_bytes());
            assert!(
                convert(&named.bytes, "txt", Some(encoding))
                    .unwrap()
                    .is_none()
            );
        }
        for ascii in ["0A0B", "a0b0c0", "id,name\n", "10203040"] {
            assert_eq!(utf16_read_as_ascii(ascii.as_bytes()), None, "{ascii}");
        }
        // Text of a line without a line break in Shift_JIS is found still.
        for text in [
            "帳票の出力",
            "仕様のとおりとする",
            "検索結果の一覧を表示する",
            "在庫",
            "受注一覧",
            "在庫管理台帳",
            // The controls old files and cells hold are text.
            "帳票を出力する\r\n\u{1A}",
            "品名,説明\r\n\"椅子\",\"木製\u{0B}黒い\"\r\n",
        ] {
            let converted = convert(&encoded(SHIFT_JIS, text), "txt", None);
            assert_eq!(converted.unwrap().unwrap().bytes, text.as_bytes());
        }
    }

    #[test]
    fn nul_bytes_without_a_byte_order_mark_are_refused() {
        let error = convert(b"a\0b\0", "txt", None).err().unwrap();
        assert_eq!(code(&error), "encoding_unknown");
    }

    #[test]
    fn encodings_are_named_by_their_labels() {
        assert_eq!(encoding("Shift_JIS").unwrap(), SHIFT_JIS);
        assert_eq!(encoding("sjis").unwrap(), SHIFT_JIS);
        assert_eq!(encoding("cp932").unwrap(), SHIFT_JIS);
        assert_eq!(encoding("windows-31j").unwrap(), SHIFT_JIS);
        assert_eq!(encoding("euc-jp").unwrap(), EUC_JP);
        assert_eq!(encoding("utf-16le").unwrap(), UTF_16LE);
        assert!(encoding("utf-8").is_err());
        assert!(encoding("klingon").is_err());
        assert_eq!(label(SHIFT_JIS), "shift_jis");
    }

    #[test]
    fn samples_show_the_first_lines_with_other_characters_than_ascii() {
        let long = "あ".repeat(SAMPLE_CHARACTERS + 5);
        let text = format!("id,name\n{long}\nい\nう\nえ\n");
        let shown = sample(&text);
        assert_eq!(shown.len(), SAMPLE_LINES);
        assert_eq!(shown[0], format!("{}…", "あ".repeat(SAMPLE_CHARACTERS)));
        assert_eq!(shown[1..], ["い", "う"]);
    }
}
