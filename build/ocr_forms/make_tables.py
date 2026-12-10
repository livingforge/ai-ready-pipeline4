"""Makes the tables of crates/arp4-cli/src/ocr/forms.rs: the kanji a
picture's text is read as in place of an old form or a variant.

    python build/ocr_forms/make_tables.py JOYO.pdf Unihan.zip small_lex.zip

JOYO.pdf      the table of kanji in common use (常用漢字表, notice of the
              Cabinet of 2010) as the Agency for Cultural Affairs publishes it:
              https://www.bunka.go.jp/kokugo_nihongo/sisaku/joho/joho/kijun/naikaku/pdf/joyokanjihyo_20101130.pdf
Unihan.zip    the Unicode Han Database:
              https://www.unicode.org/Public/UCD/latest/ucd/Unihan.zip
small_lex.zip the small lexicon of SudachiDict (the vocabulary of UniDic):
              http://sudachi.s3-website-ap-northeast-1.amazonaws.com/sudachidict-raw/

It rewrites the lines between the marks `// table: old`, `// table:
variants` and `// table: foreign` and their `// end` in forms.rs. The lexicon is read to choose
among the pairs of Unihan; no word of it is written to the tables. See
third-party/unihan/README.md for what the tables hold and their licenses.

Old forms: each kanji of the table with its old form in brackets beside it
(弁 has three, on lines of their own). An old form JIS X 0208 holds in its
first level is written today as it is (曾, 瀧, 燈, 龍) and is left out.

Variants: a kanji outside the first level that Unihan gives as the same
character as one kanji of the first level (kSemanticVariant, kZVariant; not
the look-alikes of kSpoofingVariant, nor the Chinese forms), that is no old
form of the table, and that Japanese does not write as a letter of its
own: either no word of the lexicon holds it and it is no radical, or at most
three words do, one of them spelt with the usual kanji in its normalized
form and none keeping the variant but a proper noun.

Foreign forms: a kanji of the basic blocks that no Japanese character set
holds (JIS X 0208 with the additions of Windows) and that is in neither
table above, with the one Japanese kanji Unihan leads to from it: by its
traditional or simplified form, a kanji given as the same character, or one
that looks like it (kTraditionalVariant, kSimplifiedVariant,
kSemanticVariant, kZVariant, kSpoofingVariant), read as the tables above
read it. The nearest kanji are taken, at most three steps away; a kanji that
leads to several Japanese kanji (发: 発, 髪) or to none is left out.
"""

import collections
import csv
import io
import re
import sys
import zipfile
from pathlib import Path

import fitz

KANJI = r"[㐀-鿿豈-﫿\U00020000-\U0002ffff]"
FORMS = Path(__file__).resolve().parents[2] / "crates/arp4-cli/src/ocr/forms.rs"


def level(letter):
    """The level of JIS X 0208 a kanji stands in: 1, 2 (with the additions
    of Windows), or none."""
    try:
        written = letter.encode("cp932")
    except UnicodeEncodeError:
        return None
    if len(written) != 2:
        return None
    return 1 if 0x889F <= (written[0] << 8 | written[1]) <= 0x9872 else 2


def old_forms(path):
    with fitz.open(path) as pdf:
        # The table itself: from 亜 to 湾. The pages before it explain it.
        pages = [page.get_text() for page in pdf]
    first = next(n for n, text in enumerate(pages) if re.search("亜\\s*[（(]亞", text))
    text = "".join(pages[first:])
    pairs = list(dict.fromkeys(re.findall(f"({KANJI})\\s*[（(]({KANJI})[）)]", text)))
    pairs += [("弁", old) for old in "辨瓣辯"]
    return [(old, new) for new, old in pairs if level(old) != 1]


def variants(unihan, lexicon, olds):
    same = collections.defaultdict(set)
    radicals = set()
    with zipfile.ZipFile(unihan) as archive:
        for line in io.TextIOWrapper(archive.open("Unihan_Variants.txt"), encoding="utf-8"):
            if line.startswith("#") or not line.strip():
                continue
            code, field, value = line.rstrip("\n").split("\t")
            if field in ("kSemanticVariant", "kZVariant"):
                same[chr(int(code[2:], 16))] |= {chr(int(m, 16)) for m in re.findall(r"U\+([0-9A-F]+)", value)}
        for line in io.TextIOWrapper(archive.open("Unihan_IRGSources.txt"), encoding="utf-8"):
            if "\tkRSUnicode\t" in line:
                code, _, value = line.rstrip("\n").split("\t")
                if value.split()[0].endswith(".0"):
                    radicals.add(chr(int(code[2:], 16)))
    words = collections.defaultdict(set)
    with zipfile.ZipFile(lexicon) as archive:
        for row in csv.reader(io.TextIOWrapper(archive.open("small_lex.csv"), encoding="utf-8")):
            for letter in set(row[0]):
                if re.fullmatch(KANJI, letter):
                    # The word, its normalized form, whether it is a proper noun.
                    words[letter].add((row[0], row[12], row[6] == "固有名詞"))
    found = []
    for letter in sorted(same):
        usual = {v for v in same[letter] if level(v) == 1}
        if level(letter) != 2 or letter in olds or len(usual) != 1:
            continue
        usual = usual.pop()
        held = words.get(letter, set())
        if not held and letter in radicals:
            continue
        if len({word for word, _, _ in held}) > 3:
            continue
        spelt = [1 for _, normal, _ in held if usual in normal and letter not in normal]
        kept = [1 for _, normal, proper in held if not (usual in normal and letter not in normal) and not (proper and letter in normal)]
        if not held or (spelt and not kept):
            found.append((letter, usual))
    return found


def foreign(unihan, known):
    near = collections.defaultdict(set)
    fields = ("kTraditionalVariant", "kSimplifiedVariant", "kSemanticVariant", "kZVariant", "kSpoofingVariant")
    with zipfile.ZipFile(unihan) as archive:
        for line in io.TextIOWrapper(archive.open("Unihan_Variants.txt"), encoding="utf-8"):
            if line.startswith("#") or not line.strip():
                continue
            code, field, value = line.rstrip("\n").split("\t")
            if field in fields:
                near[chr(int(code[2:], 16))] |= {chr(int(m, 16)) for m in re.findall(r"U\+([0-9A-F]+)", value)}
    found = []
    for code in [*range(0x3400, 0x4DC0), *range(0x4E00, 0xA000)]:
        letter = chr(code)
        if level(letter) or letter in known:
            continue
        seen, front = {letter}, {letter}
        for _ in range(3):
            front = {v for x in front for v in near.get(x, ())} - seen
            seen |= front
            japanese = {known.get(v, v) for v in front} - {letter}
            japanese = {v for v in japanese if level(v)}
            if japanese:
                if len(japanese) == 1:
                    found.append((letter, japanese.pop()))
                break
    return found


def lines(pairs):
    flat = [old + new for old, new in pairs]
    return ['    "' + "".join(flat[i : i + 20]) + '",\n' for i in range(0, len(flat), 20)]


def main():
    joyo, unihan, lexicon = sys.argv[1:4]
    old = old_forms(joyo)
    other = variants(unihan, lexicon, {o for o, _ in old})
    far = foreign(unihan, dict(old + other))
    source = FORMS.read_text(encoding="utf-8")
    for name, pairs in (("old", old), ("variants", other), ("foreign", far)):
        start = source.index(f"    // table: {name}\n") + len(f"    // table: {name}\n")
        end = source.index("    // end\n", start)
        source = source[:start] + "".join(lines(pairs)) + source[end:]
    FORMS.write_text(source, encoding="utf-8", newline="\n")
    print(len(old), "old forms,", len(other), "variants,", len(far), "foreign forms")


if __name__ == "__main__":
    main()
