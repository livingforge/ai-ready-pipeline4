//! Mending the text of a picture by the words it writes. The engines take a
//! letter for another that looks like it (力 for カ, 末 for 未, a small ュ
//! for the large one), and which of the two is written the letters beside
//! it do not always tell: 圧カセンサー is 圧力センサー, and 自動カメラ is
//! as read. The words do. A text is told word from word where its script
//! changes, kanji from katakana from the rest, and each stretch of kanji or
//! katakana is written in the fewest words and stray letters it can be;
//! where taking one letter for one it is mistaken for writes the text in
//! clearly fewer, that letter is what the picture shows.
//!
//! The words are those of a lexicon ([`lexicon`], made by
//! `build/ocr_words/make_words.py`; `third-party/sudachidict` tells where
//! they come from), those the document itself writes and those the project
//! lists ([`Own`]). A text is changed only into common words and words of
//! the document or the project, and is left as read where it is written in
//! any word known, a proper noun too: a name is not mended into a word that
//! looks like it.
//!
//! The letters taken for one another are listed ([`ALIKE`]): the kanji and
//! katakana drawn alike, the small letters of katakana and the large, and
//! the kanji the engines were seen to take for others in pictures whose
//! text is known (`build/ocr_words/confusions.py` lists them from an
//! evaluation). Kanji that merely look alike are not listed: most pairs of
//! them write two words each, and a lexicon cannot tell which was meant.

use std::{collections::BTreeSet, io::Read, sync::OnceLock};

/// The letters taken for one another, pair after pair.
const ALIKE: &[&str] = &[
    // Kanji and katakana drawn alike.
    "力カ", "口ロ", "工エ", "二ニ", "夕タ", "卜ト", "一ー", "八ハ", "才オ", "千チ", "又ヌ",
    // The small letters of katakana and the large.
    "ァア", "ィイ", "ゥウ", "ェエ", "ォオ", "ッツ", "ャヤ", "ュユ", "ョヨ",
    // Kanji the engines were seen to take for others.
    "末未", "捗抄", "捗拷", "捗渉", "捗拶",
];

/// How much a stretch written in one word less must be worth before a
/// letter is taken for another: a word in place of two stray kanji, or of
/// katakana that write none.
const GAIN: u32 = 2;
/// The longest word, in letters.
const LONGEST: usize = 12;

static PACKED: &[u8] = include_bytes!("words.lex");

/// The words of the lexicon: those a text is mended into, and the others a
/// text written in them is kept by. Each in the order of their bytes.
struct Lexicon {
    mend: Vec<&'static str>,
    keep: Vec<&'static str>,
}

fn lexicon() -> &'static Lexicon {
    static LEXICON: OnceLock<Lexicon> = OnceLock::new();
    LEXICON.get_or_init(|| {
        let mut text = String::new();
        flate2::read::ZlibDecoder::new(PACKED)
            .read_to_string(&mut text)
            .expect("the words are packed with the program");
        let text: &'static str = text.leak();
        let (mend, keep) = text.split_once("\n\n").expect("two lists of words");
        Lexicon {
            mend: mend.lines().collect(),
            keep: keep.lines().collect(),
        }
    })
}

fn kanji(c: char) -> bool {
    matches!(c, '一'..='鿿' | '々')
}

fn katakana(c: char) -> bool {
    matches!(c, 'ァ'..='ヺ' | 'ー')
}

/// The letters `c` is taken for.
fn alike(c: char) -> impl Iterator<Item = char> {
    ALIKE.iter().filter_map(move |pair| {
        let mut letters = pair.chars();
        let (a, b) = (letters.next()?, letters.next()?);
        match c {
            c if c == a => Some(b),
            c if c == b => Some(a),
            _ => None,
        }
    })
}

/// The stretches of kanji and of katakana in `letters`, each of one script.
fn stretches(letters: &[char]) -> Vec<&[char]> {
    let (mut found, mut at) = (vec![], 0);
    while at < letters.len() {
        let Some(kind) = [kanji, katakana].into_iter().find(|kind| kind(letters[at])) else {
            at += 1;
            continue;
        };
        let from = at;
        while at < letters.len() && kind(letters[at]) {
            at += 1;
        }
        found.push(&letters[from..at]);
    }
    found
}

/// The words a document writes: its stretches of kanji and of katakana, two
/// letters or more. A picture labels what the text about it names, in the
/// words of the document that no lexicon holds. And the words the project
/// lists besides (`.arp/ocr-words.yml`).
#[derive(Default)]
pub(super) struct Own(BTreeSet<String>);

impl Own {
    /// The words `known` writes and the words `listed`.
    pub(super) fn of(known: &str, listed: &[String]) -> Self {
        let letters: Vec<char> = known.chars().collect();
        let written = stretches(&letters).into_iter();
        let mut words: BTreeSet<String> = written
            .filter(|stretch| (2..=LONGEST).contains(&stretch.len()))
            .map(|stretch| stretch.iter().collect())
            .collect();
        words.extend(listed.iter().cloned());
        Self(words)
    }
}

/// The words `text` writes that the lexicon does not: its stretches of kanji
/// and of katakana, two letters to [`LONGEST`], that are not written whole
/// in words of the lexicon. Each as often as it is written.
pub(super) fn unwritten(text: &str) -> Vec<String> {
    let lexicon = lexicon();
    let known = |word: &str| {
        lexicon.mend.binary_search(&word).is_ok() || lexicon.keep.binary_search(&word).is_ok()
    };
    let letters: Vec<char> = text.chars().collect();
    let written = stretches(&letters).into_iter();
    written
        .filter(|stretch| (2..=LONGEST).contains(&stretch.len()))
        .filter(|stretch| {
            // Whether words write the stretch up to each letter.
            let mut whole = vec![false; stretch.len() + 1];
            whole[0] = true;
            for end in 2..=stretch.len() {
                whole[end] = (0..end - 1).any(|start| {
                    whole[start] && known(&stretch[start..end].iter().collect::<String>())
                });
            }
            !whole[stretch.len()]
        })
        .map(|stretch| stretch.iter().collect())
        .collect()
}

/// In how few words and stray letters `letters` are written: a word counts
/// one, a kanji that is of no word two, and katakana that write no word
/// three however many they are. Letters of other scripts count nothing.
/// `mending` counts the words a text is mended into alone.
fn cost(letters: &[char], own: &Own, mending: bool) -> u32 {
    let lexicon = lexicon();
    let known = |word: &str| {
        own.0.contains(word)
            || lexicon.mend.binary_search(&word).is_ok()
            || (!mending && lexicon.keep.binary_search(&word).is_ok())
    };
    let mut total = 0;
    for stretch in stretches(letters) {
        let stray = kanji(stretch[0]);
        // The fewest up to each letter of the stretch.
        let mut fewest = vec![u32::MAX; stretch.len() + 1];
        fewest[0] = 0;
        for end in 1..=stretch.len() {
            for start in end.saturating_sub(LONGEST)..end {
                let so_far = fewest[start];
                let word: String = stretch[start..end].iter().collect();
                let counts = if end - start >= 2 && known(&word) {
                    1
                } else if stray {
                    if end - start > 1 {
                        continue;
                    }
                    2
                } else {
                    3
                };
                fewest[end] = fewest[end].min(so_far + counts);
            }
            // Katakana longer than any word write no word together either.
            if !stray && end > LONGEST {
                let least = fewest[..end - LONGEST].iter().copied().min();
                fewest[end] = fewest[end].min(least.unwrap_or(0) + 3);
            }
        }
        total += fewest[stretch.len()];
    }
    total
}

/// `letters` with those taken for others told by the words they write: one
/// letter after another, each where it writes the text in clearly fewer
/// words than as read and no other letter does as well. As many letters as
/// were given.
pub(super) fn spell(letters: &mut [char], own: &Own) {
    for _ in 0..3 {
        if !letters.iter().any(|c| alike(*c).next().is_some()) {
            return;
        }
        let read = cost(letters, own, false);
        if read < GAIN {
            return;
        }
        // The fewest words a letter taken for another writes, where, and
        // whether another does as well.
        let mut best: Option<(u32, usize, char, bool)> = None;
        for at in 0..letters.len() {
            let given = letters[at];
            for other in alike(given) {
                letters[at] = other;
                let written = cost(letters, own, true);
                if written + GAIN <= read {
                    best = match best {
                        Some((fewest, ..)) if written > fewest => best,
                        Some((fewest, place, letter, _)) if written == fewest => {
                            Some((fewest, place, letter, true))
                        }
                        _ => Some((written, at, other, false)),
                    };
                }
            }
            letters[at] = given;
        }
        match best {
            Some((_, at, other, false)) => letters[at] = other,
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Own, cost, lexicon, spell, unwritten};

    fn spelt(text: &str, own: &Own) -> String {
        let mut letters: Vec<char> = text.chars().collect();
        spell(&mut letters, own);
        letters.into_iter().collect()
    }

    #[test]
    fn the_lexicon_holds_its_two_lists_in_order() {
        let lexicon = lexicon();
        assert!(lexicon.mend.len() > 100_000 && lexicon.keep.len() > 50_000);
        assert!(lexicon.mend.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(lexicon.keep.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(lexicon.mend.binary_search(&"圧力").is_ok());
        assert!(lexicon.mend.binary_search(&"センサー").is_ok());
        // A name written with the large letter on purpose is kept, and no
        // text is mended into it.
        assert!(lexicon.keep.binary_search(&"キヤノン").is_ok());
        assert!(lexicon.mend.binary_search(&"キヤノン").is_err());
        // A common word written with the large letter is in neither.
        assert!(lexicon.mend.binary_search(&"マニユアル").is_err());
        assert!(lexicon.keep.binary_search(&"マニユアル").is_err());
    }

    #[test]
    fn a_letter_taken_for_another_is_told_by_the_words_it_writes() {
        let own = Own::default();
        for (read, written) in [
            ("圧カセンサー", "圧力センサー"),
            ("進抄率", "進捗率"),
            ("進拷率", "進捗率"),
            ("3月未とする", "3月末とする"),
            ("作業チエックリスト", "作業チェックリスト"),
            ("利用者マニユアルを参照する", "利用者マニュアルを参照する"),
            ("当日分のデー夕を対象とする", "当日分のデータを対象とする"),
            ("ー覧に表示される", "一覧に表示される"),
            ("プ口グラム", "プログラム"),
        ] {
            assert_eq!(spelt(read, &own), written, "{read}");
        }
    }

    #[test]
    fn a_text_written_in_words_is_left_as_read() {
        let own = Own::default();
        for text in [
            "自動カメラ",
            "家電カタログ",
            "高カロリー",
            "入力チェック",
            "9月未定",
            "未着手",
            "キヤノン",
            "交渉",
            "抄録",
            "検索の応答は三秒以内とする",
            "基準を下回ると発注候補として一覧に表示される",
            "SO-1250",
        ] {
            assert_eq!(spelt(text, &own), text);
        }
    }

    #[test]
    fn the_words_of_the_document_keep_a_text_and_mend_one() {
        // A name no lexicon holds, written with the large letter.
        let own = Own::of("富士フオトの製品一覧\nフオトプリンタ", &[]);
        assert_eq!(spelt("フオトプリンタ", &own), "フオトプリンタ");
        assert_eq!(spelt("フォトプリンタ", &Own::default()), "フォトプリンタ");
        // And a word of the document a letter of the picture was taken out of.
        let own = Own::of("ロゴガードの設定", &[]);
        assert_eq!(spelt("口ゴガード", &own), "ロゴガード");
        assert!(cost(&"ロゴガード".chars().collect::<Vec<_>>(), &own, true) == 1);
    }

    #[test]
    fn the_words_the_project_lists_keep_a_text_and_mend_one() {
        // A document that writes neither word itself.
        let own = Own::of("製品一覧", &["フオトプリンタ".into(), "ロヴェルナ".into()]);
        assert_eq!(spelt("フオトプリンタ", &own), "フオトプリンタ");
        assert_eq!(spelt("口ヴェルナ", &own), "ロヴェルナ");
        assert_eq!(spelt("口ヴェルナ", &Own::default()), "口ヴェルナ");
    }

    #[test]
    fn the_words_the_lexicon_does_not_write_are_told_from_a_text() {
        assert_eq!(
            unwritten("ロヴェルナの設定は圧力センサーの一覧と受注登録に、ロヴェルナで行う。A"),
            ["ロヴェルナ", "ロヴェルナ"]
        );
    }
}
