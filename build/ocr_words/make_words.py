"""Makes crates/arp4-cli/src/ocr/words.lex: the words a picture's text is
mended by (crates/arp4-cli/src/ocr/words.rs).

    python build/ocr_words/make_words.py small_lex.zip

small_lex.zip the small lexicon of SudachiDict (the vocabulary of UniDic):
              http://sudachi.s3-website-ap-northeast-1.amazonaws.com/sudachidict-raw/

See third-party/sudachidict/README.md for what is taken and its licenses.

The file holds two lists of words, a word a line and an empty line between
them, compressed (zlib): the words that mend a text, and the other words
that keep a text as it is read. A word is kanji alone, two to four of them,
or katakana alone, two letters or more: the text of a picture is told word
from word where its script changes.

Words that mend: the kanji and katakana words of the lexicon that are no
proper nouns; of two katakana letters, the nouns only. A text is changed
only into these.

Words that keep: the proper nouns besides, the kanji a word written with
hiragana after them begins with (下回 of 下回る), and the kanji and
katakana of a word written in both (フイルム of 富士フイルム). A text
written in these is left as read.

Left out of both: a katakana word the lexicon normalizes to another that
differs from it only in a small letter written large (チエック for
チェック, マニユアル for マニュアル). What reads a picture takes the small
letters for the large ones; a name written so on purpose (キヤノン) is a
proper noun normalized to itself and is kept.
"""

import csv
import io
import re
import sys
import zipfile
import zlib
from pathlib import Path

OUT = Path(__file__).resolve().parents[2] / "crates/arp4-cli/src/ocr/words.lex"
KANJI = re.compile(r"[一-鿿々]{2,4}")
KATAKANA = re.compile(r"[ァ-ヺー]{2,}")
STEM = re.compile(r"([一-鿿々]{2,4})[ぁ-ゖ]+")
LARGE = dict(zip("ァィゥェォッャュョヮ", "アイウエオツヤユヨワ"))


def enlarged(word, usual):
    """Whether `word` is `usual` with some of its small letters written large."""
    return (
        word != usual
        and len(word) == len(usual)
        and all(a == b or LARGE.get(b) == a for a, b in zip(word, usual))
    )


def main(lexicon):
    mend, keep, variants, mixed = set(), set(), set(), set()
    with zipfile.ZipFile(lexicon) as archive:
        rows = csv.reader(io.TextIOWrapper(archive.open("small_lex.csv"), encoding="utf-8"))
        for row in rows:
            word, part, kind, usual = row[0], row[5], row[6], row[12]
            proper = kind == "固有名詞"
            kanji, katakana = KANJI.fullmatch(word), KATAKANA.fullmatch(word)
            if kanji or katakana:
                if katakana and not proper and enlarged(word, usual):
                    variants.add(word)
                elif proper or (katakana and len(word) == 2 and part != "名詞"):
                    keep.add(word)
                else:
                    mend.add(word)
                continue
            stem = STEM.fullmatch(word)
            if stem:
                keep.add(stem.group(1))
            elif re.fullmatch(r"[一-鿿々ァ-ヺー]+", word):
                mixed.update(found for found in KANJI.findall(word) if KANJI.fullmatch(found))
                mixed.update(found for found in KATAKANA.findall(word) if len(found) >= 3)
    mend -= variants
    keep = (keep - variants | mixed) - mend
    text = "\n".join(sorted(mend)) + "\n\n" + "\n".join(sorted(keep)) + "\n"
    packed = zlib.compress(text.encode("utf-8"), 9)
    OUT.write_bytes(packed)
    print(f"{len(mend)} words that mend, {len(keep)} that keep; {len(text.encode('utf-8'))} bytes, {len(packed)} packed")


if __name__ == "__main__":
    main(sys.argv[1])
