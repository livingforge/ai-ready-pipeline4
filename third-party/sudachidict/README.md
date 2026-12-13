# Words

The words `arp4` mends the text of a picture by: a letter the engines take for one that looks like it (力 for カ, 末 for 未, a small ュ for the large one) is told by the words it writes (`crates/arp4-cli/src/ocr/words.rs`). The words are compiled into the program (`crates/arp4-cli/src/ocr/words.lex`); nothing of this folder is loaded when it runs. `build/ocr_words/make_words.py` makes the file from the source below and tells which words are taken.

| What | From | License |
|---|---|---|
| Words that mend a text (117,369) and words that keep it as read (98,740): the spellings alone of the entries written in two to four kanji or in katakana, and the kanji and katakana of entries written in both or with hiragana after them | The small lexicon of SudachiDict (`small_lex.csv` of `small_lex.zip`, http://sudachi.s3-website-ap-northeast-1.amazonaws.com/sudachidict-raw/), Works Applications Co., Ltd.; it holds a part of UniDic, The UniDic Consortium | Apache-2.0: `LICENSE-2.0.txt`. The part of UniDic: BSD 3-Clause, in `LEGAL` |

Of each entry the spelling is taken, with its part of speech and its normalized form read to choose it; no reading, cost or other field of the lexicon is in the file. The lists are made from the lexicon by this selection; they are not a copy of it, and this file is the notice of that change.

`LEGAL` is the notice file of SudachiDict, unmodified. Its sections on `core_lex.csv` and `notcore_lex.csv` (NEologd) concern files that are not used here.

Ship `LICENSE-2.0.txt` and `LEGAL` with the program.

SHA-256 of the source the file was made from:

```
e14eb78decd7b059218735738a626c618388da3f1faedb62e5509a1ca1657041  small_lex.zip
```
