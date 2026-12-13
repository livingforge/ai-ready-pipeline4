# Forms of kanji

The tables `arp4` reads the old forms and variants of kanji by: the text of a picture is read into the kanji written today (`crates/arp4-cli/src/ocr/forms.rs`). The tables are compiled into the program; nothing of this folder is loaded when it runs. `build/ocr_forms/make_tables.py` makes them from the sources below and tells how each pair is chosen.

| Table | What it holds | From | License |
|---|---|---|---|
| Old forms (358 pairs) | The old form of a kanji in common use and the kanji itself | 常用漢字表 (the table of kanji in common use), notice of the Cabinet No. 2 of 2010, as the Agency for Cultural Affairs publishes it | A notice of the state, which copyright does not cover (Copyright Act of Japan, Article 13) |
| Variants (81 pairs) | A variant of a kanji and the kanji written today | The Unicode Han Database (`Unihan_Variants.txt`: `kSemanticVariant`, `kZVariant`; `Unihan_IRGSources.txt`: `kRSUnicode`), Unicode 18.0.0 | Unicode License V3: `LICENSE.txt` |
| Foreign forms (2427 pairs) | A kanji no Japanese character set holds and the one Japanese kanji it stands for | The Unicode Han Database (`Unihan_Variants.txt`: `kTraditionalVariant`, `kSimplifiedVariant`, `kSemanticVariant`, `kZVariant`, `kSpoofingVariant`), Unicode 18.0.0 | Unicode License V3: `LICENSE.txt` |

The variants of the Unicode Han Database were chosen with the small lexicon of SudachiDict (Works Applications Co., Ltd., Apache-2.0; it holds the vocabulary of UniDic, The UniDic Consortium, BSD 3-Clause): a variant is taken where no word of the lexicon holds it, or where the few that do are spelt with the usual kanji in their normalized form. No word, reading or other entry of the lexicon is in the tables or in the program.

Ship `LICENSE.txt` with the program.
