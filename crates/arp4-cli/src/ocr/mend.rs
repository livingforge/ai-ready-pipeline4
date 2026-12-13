//! Mending what the engine read of a picture. The engine reads a label
//! better alone than among the lines and boxes of the whole picture, but
//! no one way of showing it the label is best for all: each part of a busy
//! picture is read again several ways, and the reading most of them agree
//! on is taken, one that the document writes elsewhere before others. And
//! letters the engine takes for others like them are told by the script
//! of the letters beside them.
use super::Lines;
use serde_json::Value;

/// The most parts of a picture read again.
const MAX_PARTS: usize = 40;
/// The widest and highest part read again, in heights of the text: more is
/// no label.
const LARGEST: [f64; 2] = [40.0, 9.0];
/// The margin around a part shown to the engine, in pixels.
const MARGIN: usize = 24;

fn katakana(c: char) -> bool {
    matches!(c, 'ァ'..='ヺ' | 'ー')
}

fn hiragana(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ')
}

fn kanji(c: char) -> bool {
    matches!(c, '一'..='鿿' | '々')
}

/// Whether the letters and digits written together about the 0 at `i` are
/// capitals but for it, two at the least: the word of a code (ORD-6020,
/// DOC-8612), which the models read with a 0. With another digit beside
/// them they are a number of the code, and the 0 stays.
fn capitals(given: &[char], i: usize) -> bool {
    let from = (0..i)
        .rev()
        .take_while(|n| given[*n].is_ascii_alphanumeric())
        .last()
        .unwrap_or(i);
    let to = (i + 1..given.len())
        .take_while(|n| given[*n].is_ascii_alphanumeric())
        .last()
        .unwrap_or(i);
    to - from >= 2 && (from..=to).all(|n| n == i || given[n].is_ascii_uppercase())
}

/// A text with the letters the engine takes for others like them told by
/// the letters beside them: 工 among katakana is エ, a dash after katakana
/// is the long mark and a long mark between the letters and digits of a code
/// a hyphen, カ after kanji is 力, a small kana that starts a word
/// is the large one, O among digits is 0 and 0 among capitals O, へ in
/// katakana before kanji is the hiragana, and the old form of a kanji is the
/// form written today ([`super::forms`]). Letter for letter: as many letters
/// as were given.
pub(super) fn told(text: &str) -> String {
    let given: Vec<char> = text.chars().collect();
    let mut out = given.clone();
    for i in 0..given.len() {
        let before = i.checked_sub(1).map(|i| given[i]);
        let after = given.get(i + 1).copied();
        let is = |c: Option<char>, of: fn(char) -> bool| c.is_some_and(of);
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        let alnum = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
        // Katakana on one side, and no other script on the other.
        let among = |of: fn(char) -> bool| {
            (is(before, of) && (after.is_none() || is(after, of)))
                || (is(after, of) && (before.is_none() || is(before, of)))
        };
        out[i] = match given[i] {
            '工' if is(after, katakana) || (is(before, katakana) && !is(after, kanji)) => 'エ',
            '-' | '―' | '—' | '－' | '−' if is(before, katakana) && !digit(after) => 'ー',
            '一' if is(before, katakana) && is(after, katakana) => 'ー',
            // Between the letters and digits of a code is a hyphen.
            'ー' | '一' if alnum(before) && alnum(after) => '-',
            '力' if among(katakana) => 'カ',
            'カ' if is(before, kanji) && !is(after, katakana) => '力',
            '口' if is(before, katakana) || is(after, katakana) => 'ロ',
            'ロ' if is(before, kanji) && !is(after, katakana) => '口',
            '二' if among(katakana) => 'ニ',
            '夕' if is(before, katakana) || is(after, katakana) => 'タ',
            '卜' if is(before, katakana) || is(after, katakana) => 'ト',
            'へ' if among(katakana) => 'ヘ',
            'べ' if among(katakana) => 'ベ',
            'ぺ' if among(katakana) => 'ペ',
            'り' if among(katakana) => 'リ',
            'ヘ' if among(hiragana) => 'へ',
            // After a word in katakana and before kanji it marks where to
            // (ファイルへ出力): no word in katakana ends with it.
            'ヘ' if is(before, katakana) && is(after, kanji) => 'へ',
            'ベ' if among(hiragana) => 'べ',
            'ペ' if among(hiragana) => 'ぺ',
            'リ' if among(hiragana) => 'り',
            // A small kana starts no word.
            small @ ('ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ')
                if !is(before, katakana) && is(after, katakana) =>
            {
                char::from_u32(small as u32 + 1).unwrap_or(small)
            }
            'O' | 'o' if digit(before) && (digit(after) || after.is_none()) => '0',
            'O' if digit(after) && before.is_none() => '0',
            'l' | 'I' if digit(before) && digit(after) => '1',
            '0' if capitals(&given, i) => 'O',
            other => other,
        };
    }
    // An old form of a kanji is read as the form written today.
    out.into_iter().map(super::forms::usual).collect()
}

/// Where the capitals that start a code end, in `given`, with the letter O
/// or the digit 0 (`last`) before the hyphen and the digits of the code:
/// the index of that last letter of SO-1250 or S0-1250, for each such code.
fn code_starts(given: &[char], last: char) -> Vec<usize> {
    (1..given.len())
        .filter(|i| {
            let from = (0..*i)
                .rev()
                .take_while(|n| given[*n].is_ascii_uppercase())
                .last()
                .unwrap_or(*i);
            given[*i] == last
                && from < *i
                && (from == 0 || !given[from - 1].is_ascii_alphanumeric())
                && given.get(i + 1) == Some(&'-')
                && given.get(i + 2).is_some_and(char::is_ascii_digit)
        })
        .collect()
}

/// Tells the letters of each run of words that stand together on a line:
/// the engine gives Japanese a letter a word. The codes of one picture start
/// alike: a 0 that ends the capitals before a code's hyphen is the letter O
/// where another code there starts with the same capitals and the letter
/// (S0-6201 beside SO-1403). A letter the letters beside it do not tell is
/// told by the words it writes ([`super::words`]), those of `own` among
/// them, the words of the document.
pub(super) fn tell(lines: &mut Lines, own: &super::words::Own) {
    let mut runs: Vec<(usize, usize, usize, Vec<char>)> = vec![];
    for (n, line) in lines.iter_mut().enumerate() {
        line.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
        let mut from = 0;
        while from < line.len() {
            let mut to = from + 1;
            while to < line.len()
                && line[to].1[0] - (line[to - 1].1[0] + line[to - 1].1[2])
                    <= 0.5 * line[to].1[3].max(line[to - 1].1[3])
            {
                to += 1;
            }
            let run: String = line[from..to]
                .iter()
                .map(|(text, _)| text.as_str())
                .collect();
            let mut letters: Vec<char> = told(&run).chars().collect();
            super::words::spell(&mut letters, own);
            runs.push((n, from, to, letters));
            from = to;
        }
    }
    let start = |letters: &[char], i: usize| -> String {
        let from = (0..i)
            .rev()
            .take_while(|n| letters[*n].is_ascii_uppercase())
            .last()
            .unwrap_or(i);
        letters[from..i].iter().collect()
    };
    let lettered: std::collections::BTreeSet<String> = runs
        .iter()
        .flat_map(|(_, _, _, letters)| {
            code_starts(letters, 'O')
                .into_iter()
                .map(|i| start(letters, i))
        })
        .collect();
    for (n, from, to, mut letters) in runs {
        for i in code_starts(&letters, '0') {
            if lettered.contains(&start(&letters, i)) {
                letters[i] = 'O';
            }
        }
        let mut letters = letters.into_iter();
        for (text, _) in &mut lines[n][from..to] {
            *text = letters.by_ref().take(text.chars().count()).collect();
        }
    }
}

/// The text of a reading, a row a line: its words from the top down and
/// from left to right, with nothing between them.
pub(super) fn text_of(lines: &Lines) -> String {
    let mut words: Vec<&(String, [f64; 4])> = lines.iter().flatten().collect();
    words.sort_by(|a, b| (a.1[1] + a.1[3] / 2.0).total_cmp(&(b.1[1] + b.1[3] / 2.0)));
    let mut rows: Vec<Vec<&(String, [f64; 4])>> = vec![];
    for word in words {
        let middle = |word: &(String, [f64; 4])| word.1[1] + word.1[3] / 2.0;
        match rows.last_mut() {
            Some(row)
                if (middle(word) - middle(row[0])).abs() <= 0.5 * word.1[3].max(row[0].1[3]) =>
            {
                row.push(word);
            }
            _ => rows.push(vec![word]),
        }
    }
    rows.into_iter()
        .map(|mut row| {
            row.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
            row.iter()
                .map(|(text, _)| text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Which of the readings of one part is taken: the one most agree on. A
/// reading the document writes elsewhere (`known` holds its text) counts
/// as three: what a picture labels is named in the text about it. Among
/// equals, the first. Where no two agree and the document writes none,
/// the last is kept, the words first read of the whole picture: each way
/// misreads some letter, and one reading alone is no better than another.
/// Where nothing was read at first, the first of the others that read
/// something.
pub(super) fn chosen(readings: &[String], known: &str) -> usize {
    let written = |reading: &str| {
        let mut lines = reading.lines().filter(|line| {
            line.chars().count() >= 2
                && !line
                    .chars()
                    .all(|c| c.is_ascii_digit() || c.is_ascii_punctuation())
        });
        let first = lines.next();
        first.is_some_and(|first| known.contains(first)) && lines.all(|line| known.contains(line))
    };
    let votes: Vec<usize> = readings
        .iter()
        .map(|reading| {
            if reading.is_empty() {
                return 0;
            }
            readings.iter().filter(|other| *other == reading).count()
                + if written(reading) { 2 } else { 0 }
        })
        .collect();
    let most = votes.iter().copied().max().unwrap_or(0);
    let last = readings.len().saturating_sub(1);
    if most < 2 && readings.last().is_some_and(|first| !first.is_empty()) {
        return last;
    }
    votes
        .iter()
        .position(|votes| *votes == most)
        .unwrap_or(last)
}

/// How a part of a picture is shown to the engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shown {
    /// As it is.
    Plain,
    /// Twice its size.
    Twice,
    /// Its strokes black on white, twice its size: without the colour it
    /// is written on.
    Inked,
}

/// A part of a picture as it is shown to the engine: its width and height,
/// its opaque BGRA pixels, and how many of its pixels one of the picture
/// is. The part lies `MARGIN` in from its edges.
pub(super) fn part(
    width: usize,
    height: usize,
    pixels: &[u8],
    [x0, y0, x1, y1]: [usize; 4],
    shown: Shown,
) -> (usize, usize, Vec<u8>, usize) {
    let (x1, y1) = (x1.min(width), y1.min(height));
    let (w, h) = (x1.saturating_sub(x0).max(1), y1.saturating_sub(y0).max(1));
    let at = |x: usize, y: usize| {
        let i = ((y0 + y).min(height - 1) * width + (x0 + x).min(width - 1)) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2]]
    };
    // The colour most of the part has.
    let mut shades = vec![0usize; 4096];
    let key = |p: [u8; 3]| {
        (usize::from(p[2] >> 4) << 8) | (usize::from(p[1] >> 4) << 4) | usize::from(p[0] >> 4)
    };
    for y in 0..h {
        for x in 0..w {
            shades[key(at(x, y))] += 1;
        }
    }
    let most = (0..4096).max_by_key(|shade| shades[*shade]).unwrap_or(0);
    let mut ground = [255u8; 3];
    'found: for y in 0..h {
        for x in 0..w {
            if key(at(x, y)) == most {
                ground = at(x, y);
                break 'found;
            }
        }
    }
    let luma =
        |p: [u8; 3]| (114 * i32::from(p[0]) + 587 * i32::from(p[1]) + 299 * i32::from(p[2])) / 1000;
    let furthest = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| (luma(at(x, y)) - luma(ground)).abs())
        .max()
        .unwrap_or(0);
    let colour = |x: usize, y: usize| match shown {
        Shown::Inked => {
            if furthest >= 40 && 2 * (luma(at(x, y)) - luma(ground)).abs() >= furthest {
                [0; 3]
            } else {
                [255; 3]
            }
        }
        _ => at(x, y),
    };
    let around = if shown == Shown::Inked {
        [255; 3]
    } else {
        ground
    };
    let by = if shown == Shown::Plain { 1 } else { 2 };
    let (wide, high) = (by * w + 2 * MARGIN, by * h + 2 * MARGIN);
    let mut out = vec![255u8; wide * high * 4];
    for pixel in out.as_chunks_mut::<4>().0 {
        pixel[..3].copy_from_slice(&around);
    }
    for y in 0..by * h {
        for x in 0..by * w {
            let value = if by == 1 {
                colour(x, y)
            } else {
                // Each pixel between the four it lies among.
                let place = |n: usize, most: usize| {
                    let from = (n as f64 - 0.5) / 2.0;
                    let low = from.floor().max(0.0) as usize;
                    let share = if from < 0.0 { 0.0 } else { from - from.floor() };
                    (low.min(most), (low + 1).min(most), share)
                };
                let (xa, xb, fx) = place(x, w - 1);
                let (ya, yb, fy) = place(y, h - 1);
                [0, 1, 2].map(|c| {
                    let top = f64::from(colour(xa, ya)[c]) * (1.0 - fx)
                        + f64::from(colour(xb, ya)[c]) * fx;
                    let foot = f64::from(colour(xa, yb)[c]) * (1.0 - fx)
                        + f64::from(colour(xb, yb)[c]) * fx;
                    (top * (1.0 - fy) + foot * fy).round() as u8
                })
            };
            let i = ((y + MARGIN) * wide + x + MARGIN) * 4;
            out[i..i + 3].copy_from_slice(&value);
        }
    }
    (wide, high, out, by)
}

/// The words of a part's reading where they stand in the picture: the
/// part starts at `corner` of the picture and was shown `by` times its
/// size, its text found turned `angle`.
pub(super) fn placed(
    lines: Lines,
    angle: f64,
    size: [usize; 2],
    corner: [usize; 2],
    by: usize,
) -> Lines {
    let shown = [size[0] as f64, size[1] as f64];
    lines
        .into_iter()
        .map(|line| {
            line.into_iter()
                .map(|(text, rect)| {
                    let rect = super::turned(&rect, angle, shown);
                    let by = by as f64;
                    (
                        text,
                        [
                            corner[0] as f64 + (rect[0] - MARGIN as f64) / by,
                            corner[1] as f64 + (rect[1] - MARGIN as f64) / by,
                            rect[2] / by,
                            rect[3] / by,
                        ],
                    )
                })
                .collect()
        })
        .filter(|line: &Vec<(String, [f64; 4])>| !line.is_empty())
        .collect()
}

/// The parts of a busy picture to read again, each a box in its pixels
/// (`[x0, y0, x1, y1]`): the shapes that hold no other shape, the controls
/// of a screen, and the runs of words that stand together outside them.
/// `words` are the words read, where they stand in the picture; `em` is
/// the height of the text. None for a picture that is no diagram, screen
/// or chart: its words are not among lines and boxes.
pub(super) fn parts(
    picture: &Value,
    words: &[[f64; 4]],
    em: f64,
    size: [usize; 2],
) -> Vec<[usize; 4]> {
    if !matches!(
        picture["kind"].as_str(),
        Some("diagram" | "screen" | "chart")
    ) {
        return vec![];
    }
    let limit = [LARGEST[0] * em, LARGEST[1] * em];
    let boxed = |value: &Value| -> Option<[f64; 4]> {
        let b: [f64; 4] = serde_json::from_value(value["box"].clone()).ok()?;
        Some([b[0], b[1], b[0] + b[2], b[1] + b[3]])
    };
    let empty = vec![];
    let shapes = picture["shapes"].as_array().unwrap_or(&empty);
    let holds: Vec<&Value> = shapes
        .iter()
        .filter_map(|shape| shape.get("inside"))
        .collect();
    let mut found: Vec<[f64; 4]> = shapes
        .iter()
        .filter(|shape| !holds.contains(&&shape["id"]))
        .chain(picture["controls"].as_array().unwrap_or(&empty))
        .filter_map(boxed)
        // Without the outline, and no larger than a label.
        .map(|b| [b[0] + 3.0, b[1] + 3.0, b[2] - 3.0, b[3] - 3.0])
        .filter(|b| b[2] - b[0] >= em && b[3] - b[1] >= 0.8 * em)
        .filter(|b| b[2] - b[0] <= limit[0] && b[3] - b[1] <= limit[1])
        .collect();
    // The words outside them, those of a row that stand together.
    let within = |b: &[f64; 4], word: &[f64; 4]| {
        let (x, y) = (word[0] + word[2] / 2.0, word[1] + word[3] / 2.0);
        x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]
    };
    let mut loose: Vec<&[f64; 4]> = words
        .iter()
        .filter(|word| !found.iter().any(|b| within(b, word)))
        .collect();
    loose.sort_by(|a, b| {
        ((a[1] + a[3] / 2.0) / em)
            .floor()
            .total_cmp(&((b[1] + b[3] / 2.0) / em).floor())
            .then(a[0].total_cmp(&b[0]))
    });
    let mut runs: Vec<[f64; 4]> = vec![];
    for word in loose {
        let b = [word[0], word[1], word[0] + word[2], word[1] + word[3]];
        match runs.last_mut() {
            Some(run)
                if b[0] - run[2] <= em
                    && b[0] >= run[0]
                    && (b[1] + b[3] - run[1] - run[3]).abs() <= em =>
            {
                *run = [run[0], run[1].min(b[1]), run[2].max(b[2]), run[3].max(b[3])];
            }
            _ => runs.push(b),
        }
    }
    let pad = 0.35 * em;
    found.extend(
        runs.into_iter()
            .map(|b| [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad])
            .filter(|b| b[2] - b[0] <= limit[0] && b[3] - b[1] <= limit[1]),
    );
    found.truncate(MAX_PARTS);
    found
        .into_iter()
        .map(|b| {
            [
                b[0].max(0.0) as usize,
                b[1].max(0.0) as usize,
                (b[2].ceil().max(0.0) as usize).min(size[0]),
                (b[3].ceil().max(0.0) as usize).min(size[1]),
            ]
        })
        .filter(|b| b[2] > b[0] + 4 && b[3] > b[1] + 4)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Shown, chosen, part, parts, placed, tell, text_of, told};
    use serde_json::json;

    #[test]
    fn a_nought_among_capitals_is_the_letter() {
        for (given, meant) in [
            ("0RD-6020", "ORD-6020"),
            ("D0C-8612", "DOC-8612"),
            ("PR0", "PRO"),
            // A number, a code of letters and digits, one capital alone.
            ("2024", "2024"),
            ("A10B", "A10B"),
            ("X0", "X0"),
            ("0A12", "0A12"),
            ("C-10482", "C-10482"),
            ("v0x", "v0x"),
        ] {
            assert_eq!(told(given), meant, "{given}");
        }
    }

    #[test]
    fn letters_taken_for_others_are_told_by_the_letters_beside_them() {
        for (read, written) in [
            ("工ラー表示", "エラー表示"),
            ("得意先コ-ド", "得意先コード"),
            ("サ一バ", "サーバ"),
            ("入カ確認", "入力確認"),
            ("入力チェック", "入力チェック"),
            ("プ口グラム", "プログラム"),
            ("出入ロ", "出入口"),
            ("データ一覧", "データ一覧"),
            ("ェラー", "エラー"),
            ("フェーズ", "フェーズ"),
            ("へッダ", "ヘッダ"),
            ("2O26", "2026"),
            ("A-1", "A-1"),
            ("SOー6156", "SO-6156"),
            ("C一3790", "C-3790"),
            ("コーA", "コーA"),
            ("工事", "工事"),
            ("渡辺惠", "渡辺恵"),
            ("一覽", "一覧"),
            ("龍馬", "龍馬"),
            ("カタログ", "カタログ"),
            ("ファイルヘ出力する", "ファイルへ出力する"),
            ("ユーザーヘルプ", "ユーザーヘルプ"),
        ] {
            assert_eq!(told(read), written, "{read}");
        }
    }

    #[test]
    fn the_letters_of_words_that_stand_together_are_told_together() {
        // A letter a word, as the engine gives Japanese, and a word apart.
        let word = |text: &str, x: f64| (text.to_owned(), [x, 10.0, 20.0, 20.0]);
        let mut lines = vec![vec![
            word("ラ", 22.0),
            word("工", 0.0),
            word("ー", 44.0),
            word("工", 200.0),
        ]];
        tell(&mut lines, &Default::default());
        let texts: Vec<&str> = lines[0].iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(texts, ["エ", "ラ", "ー", "工"]);
        assert_eq!(text_of(&lines), "エラー工");
    }

    #[test]
    fn a_nought_before_the_hyphen_of_a_code_is_the_letter_another_code_starts_with() {
        let word = |text: &str| (text.to_owned(), [0.0, 10.0, 80.0, 20.0]);
        let mut lines = vec![
            vec![word("S0-1250")],
            vec![word("SO-1403")],
            vec![word("P0-2001")],
            vec![word("S0")],
        ];
        tell(&mut lines, &Default::default());
        let texts: Vec<&str> = lines.iter().map(|line| line[0].0.as_str()).collect();
        // No code starts with PO there, and S0 alone is no code.
        assert_eq!(texts, ["SO-1250", "SO-1403", "P0-2001", "S0"]);
    }

    #[test]
    fn the_reading_most_agree_on_is_taken_and_one_the_document_writes_before_others() {
        let readings = |texts: [&str; 4]| texts.map(str::to_owned);
        assert_eq!(
            chosen(
                &readings([
                    "得意先コート",
                    "得意先コード",
                    "得意先コード",
                    "得意先コ-ト"
                ]),
                ""
            ),
            1
        );
        // All unlike: the words first read (the last); one written
        // elsewhere in the document: that one.
        assert_eq!(
            chosen(
                &readings(["出荷怠厘", "出荷自庫", "出荷倉庫", "出荷信庫"]),
                ""
            ),
            3
        );
        assert_eq!(
            chosen(
                &readings(["出荷怠厘", "出荷自庫", "出荷倉庫", "出荷信庫"]),
                "出荷倉庫コード"
            ),
            2
        );
        // Nothing read is no reading; a number is not looked for.
        assert_eq!(chosen(&readings(["", "", "登録", ""]), ""), 2);
        assert_eq!(chosen(&readings(["12", "17", "17", "12"]), "12"), 0);
        // Nothing read at first: the first that read something.
        assert_eq!(chosen(&readings(["", "登緑", "登録", ""]), ""), 1);
    }

    #[test]
    fn a_part_is_shown_as_it_is_twice_its_size_or_as_its_strokes() {
        // Dark letters on a green ground, in a picture of white.
        let (width, height) = (60, 40);
        let mut pixels = vec![255u8; width * height * 4];
        for y in 10..30 {
            for x in 10..50 {
                let colour = if (18..22).contains(&y) && (20..40).contains(&x) {
                    [40, 40, 40]
                } else {
                    [218, 239, 226]
                };
                pixels[(y * width + x) * 4..][..3].copy_from_slice(&colour);
            }
        }
        let region = [10, 10, 50, 30];
        let (wide, high, plain, by) = part(width, height, &pixels, region, Shown::Plain);
        assert_eq!((wide, high, by), (40 + 48, 20 + 48, 1));
        // The margin is of the part's ground.
        assert_eq!(plain[..3], [218, 239, 226]);
        let (wide, high, inked, by) = part(width, height, &pixels, region, Shown::Inked);
        assert_eq!((wide, high, by), (80 + 48, 40 + 48, 2));
        let at = |x: usize, y: usize| inked[(y * wide + x) * 4];
        assert_eq!(at(0, 0), 255);
        assert_eq!(at(24 + 2, 24 + 2), 255);
        assert_eq!(at(24 + 40, 24 + 20), 0);
        // A word read in the part, where it stands in the picture.
        let lines = vec![vec![(
            "x".to_owned(),
            [24.0 + 20.0, 24.0 + 16.0, 40.0, 8.0],
        )]];
        let lines = placed(lines, 0.0, [wide, high], [10, 10], 2);
        assert_eq!(lines[0][0].1, [20.0, 18.0, 20.0, 4.0]);
    }

    #[test]
    fn the_parts_read_again_are_shapes_controls_and_runs_of_words() {
        let picture = json!({"kind":"diagram","shapes":[
            {"id":"s1","box":[0,0,400,300]},
            {"id":"s2","box":[20,20,100,40],"inside":"s1"}]});
        // A word in the shape, two that stand together outside, one apart.
        let words = [
            [40.0, 30.0, 60.0, 20.0],
            [200.0, 100.0, 20.0, 20.0],
            [222.0, 100.0, 20.0, 20.0],
            [330.0, 100.0, 20.0, 20.0],
        ];
        assert_eq!(
            parts(&picture, &words, 20.0, [400, 300]),
            [[23, 23, 117, 57], [193, 93, 249, 127], [323, 93, 357, 127]]
        );
        assert!(parts(&json!({"kind":"text"}), &words, 20.0, [400, 300]).is_empty());
    }
}
