# 読み取り精度の事例スライド

表の構造推定（Excel・PDF）と画像解析の精度を利用者に示すための PowerPoint を、評価用の検体と判定結果から生成します。1件を1ページとし、「問題（原本）」「正解」「ARP4の読み取り」「判定」を並べます。難しい検体だけを規則で選び、誤って読んだ検体も載せます。

## 入力

| 入力 | 作り方 |
|---|---|
| Excel 難ケースの読み取り（`cases.json`） | `cargo run --locked --profile evaluation -p arp4-cli --example review_excel_hard_cases -- <新しいフォルダ>` |
| PDF・画像の検体、取り込み結果、判定 | [`build/structure_evaluation`](../structure_evaluation/README.md) の `run_arp.py` と `evaluate.py`（`runs/RUN` と `reports/RUN`） |
| 検体ごとのブックを書き出すプログラム | `cargo build --locked --profile evaluation -p arp4-cli --example export_excel_hard_cases` |

Python は python-pptx, Pillow, PyMuPDF, PyYAML を使います。Excel 難ケースの原本の見た目はデスクトップ版 Excel で印刷して得ます（`render_sheets.ps1`）。Excel が開けない検体と Excel がない環境では、抽出したセルから描いた図で代えます。

## 実行

```powershell
python build/accuracy_slides/make_slides.py --hard-cases <cases.json のフォルダ> --evaluation test_data/pdf-picture-evaluation --run <RUN> --out out/accuracy-slides/arp4-accuracy.pptx --revision <コミット> --date <日付>
```

各ページの図は `--work`（既定は出力先の `work/`）に残ります。Excel の印刷結果は再利用するので、難ケースを変えたときは `work/excel-sheets` を消してから実行します。

## 事例の選び方

同じ入力からは同じ事例が選ばれます。件数は `--excel-reads`、`--pdf`、`--scan` と、スクリプト内の画像の種類ごとの数（`quotas`）で変えられます。

- Excel 難ケース: 表・見出し・表題の検査を1つも持たない検体（書式・非表示・図形の抽出だけを検査するもの）は、表構造を示さないので対象外です。残りのうち `Limit`（既知の限界）と `Ambiguous`（解釈が分かれる）は全件。`Reads` は、IDの頭文字のグループから順番に、検査項目・要素・セルの多いものを選びます。
- PDF: 表を含み図を含まない検体が対象です。文書の種類ごとに、誤った検体と正しく読めた検体を交互に選びます。同じ中では、罫線のない表・縞模様・結合の多い表・劣化のあるものを先にします。画像だけのPDF（スキャン相当）は別枠です。
- 画像: 種類ごとに、誤った検体を枠の半数まで、残りを正しく読めた検体から選びます。同じ中では、劣化の強いもの・要素の多いものを先にします。

全検体の件数・誤りの件数と、載せた件数は、3ページ目の表に出します。事例は難しいものと誤ったものに偏るので、割合はこの表で示します。

## 判定

- PDF・画像の判定は3段階です。`evaluate.py` の `cases.jsonl` に `notes` があれば ✗ 誤り（表・図形・グラフの値などの構造の不一致）、`notes` はないがどれかの指標が満点でない（文字の誤読、描かれていないものの検出、本文の段落の扱いなど。PDFの `remarks` を含む）なら △、すべて一致なら ✓ です。`evaluate.py` の判定は構造だけを見るので、✓ と △ はこのスクリプトが指標から分けます。
- `evaluate.py` は、複数に分かれて読まれた表（ページや段をまたぐ表）の見出しを照合しません。そのような文書では、列見出しとされた行が正解の見出し行にない語を含むときに ✗ とします（値の行を見出しと読んだ誤り）。
- 読み取り側の赤い印は、このスクリプトが正解と比べ直して付けます。違う文字は判定欄に「読み取り ← 正解」で並べます。
- Excel 難ケースは `review_excel_hard_cases` の検査結果です。そこで成否を出さない検査（`Fact` など）は、`Reads` と `Ambiguous` では成立（`excel_hard_cases` のテストが全検査の成立を確認）、`Limit` で未判定が1つだけならそれを不成立とし、それ以外は「－」で示します。生成の前に `cargo test --locked -p arp4-cli --test integration excel_hard_cases` が通ることを確認します。
