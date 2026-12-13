# PDF・画像の構造推定の評価

PDFと画像に対する構造推定（ページの行・列・表、表の見出し、画像のOCRと図形・グラフ・画面部品など）を、内容の分かっている検体で測るためのスクリプトです。検体は描く内容を先に決めてから生成するので、正解データは生成時の記録そのものです。

検体と結果は `test_data/pdf-picture-evaluation/` に置きます（`test_data/` はGitで追跡しません）。検体はIDだけから決まる乱数で作るので、同じスクリプトで同じ検体を作り直せます。

## 実行

```powershell
# 検体と正解データ（Pillow, numpy, openpyxl, reportlab, PyMuPDF、PySide6-Essentials、Edge・Chrome、デスクトップ版 Word・Excel が必要）
python build/structure_evaluation/gen_pictures.py test_data/pdf-picture-evaluation/corpus
python build/structure_evaluation/gen_rendered_tables.py test_data/pdf-picture-evaluation/corpus --pydeps <PySide6を入れたフォルダ>
python build/structure_evaluation/gen_pdf.py test_data/pdf-picture-evaluation/corpus

# 取り込み（PP-OCRv6 モデルは arp4.exe と同じ場所の ocr フォルダから読みます）
cargo build --locked --profile evaluation -p arp4-cli
python build/structure_evaluation/run_arp.py test_data/pdf-picture-evaluation/corpus test_data/pdf-picture-evaluation/runs/auto --engine auto

# 照合
python build/structure_evaluation/evaluate.py test_data/pdf-picture-evaluation/corpus test_data/pdf-picture-evaluation/runs/auto --out test_data/pdf-picture-evaluation/reports/auto
```

```powershell
# 検体・正解・回答を並べて見るページ
python build/structure_evaluation/make_viewer.py test_data/pdf-picture-evaluation
```

`make_viewer.py` は `viewer/index.html` を作ります。ブラウザで開くと、検体ごとに原本（画像、PDFのページ）、正解、ARPの読み取りを3列に並べ、相手側にない文字と一致しない項目を赤で示します。画像には正解と回答の位置を重ねて表示できます。OCR設定・種類・一致の有無で絞り込めます。

```powershell
# 2つの結果を指標ごとに比べる（--cases で判定が変わった検体も出す）
python build/structure_evaluation/compare.py test_data/pdf-picture-evaluation/reports/auto/report.json test_data/pdf-picture-evaluation/reports/fixed-auto/report.json --cases
```

`run_arp.py` は検体を6組（プロセッサが少なければその数）に分け、組ごとに別のプロジェクトへ並行して取り込み、結果を1つにまとめます（`--jobs N` で組の数を指定。16プロセッサの開発機で、グラフの画像110件が1組の204秒に対し16組で49秒）。`run.json` の時間は並行して取り込んだときの経過時間なので、処理時間を測るときは `--jobs 1` を付けます。

Windowsでは、取り込みの `arp4` をすべて1つのジョブオブジェクトの中で動かします。確保できるメモリは合計で `--memory GB`（既定12）までで、超える要求をした `arp4` はその場で失敗し、ページファイルは膨らみません。スクリプトが終わると残った `arp4` も終了します。1組の取り込みが `--timeout 秒`（既定3600）を超えたら打ち切り、失敗として記録します。確保したメモリの最大値（合計と1プロセス）は `run.json` の `memory` に残ります。スキャンしたPDFを読む1プロセスで約0.5 GBです。組の数を増やすときは、この値と空きメモリから決めます。別の実行やビルドと同時には走らせません。

実行結果フォルダの `docs/` は検体へのハードリンクです（`arp4` は取り込み元を書き換えません）。同じボリュームにない場合は複製します。

`run_arp.py` の `--only pdf|pictures` と `--match <文字列>...`（名前にいずれかの文字列を含む検体だけ）で、一部だけを取り込み直せます。`--from <前回の結果>` を付けると、取り込み直さなかった検体の読み取り結果を前回の結果から引き継ぐので、全体の指標を数十秒で出し直せます（`run.json` の `carried` に引き継いだ件数を記録します）。変更の調整中はこの方法で関係する検体だけを取り直し、全件の取り直しは調整が固まってから行います。

`evaluation` プロファイル（`Cargo.toml`）は `release` からクレートをまたぐ最適化を外し、増分ビルドを有効にしたものです。ソースを1つ変えた後の再ビルドは約30秒で、`release` の8分以上に比べて短く済みます。`run_arp.py` は `target/evaluation/arp4.exe` があればそれを、なければ `target/release/arp4.exe` を使い、PP-OCRv6のモデルが実行ファイルの隣になければ `third-party/ppocr` から写します。処理時間を測るときは `--arp4 target/release/arp4.exe` で配布と同じビルドを指定します。`make_viewer.py` の `--runs` には `runs/` と `reports/` の下の名前を並べ、ビューアで切り替えて修正の前後を見比べられます。

`run_arp.py` は空のプロジェクトを作り、`documents import` でPDFと画像入りブックを取り込み、PDFは `documents structure-read --proposal` で構造ビューも取得します。`--engine` は `.arp/config.yml` の `ocr_engine` です。`evaluate.py` は `report.md`（集計）、`report.json`（全指標・全グループ）、`cases.jsonl`（検体ごとの指標と不一致の内容）を書きます。

## 検体

### PDF（780件）

文書は表題・見出し・段落・箇条書き・表（表題と注記つき）・図からなり、5通りの方法でPDFにします。

| 作成元 | 件数 | 内容 |
|---|---:|---|
| `rl` | 354 | reportlabで直接描画。罫線の種類すべて、2段組、横に並ぶ表、ページに描いた図、柱（ヘッダー・ページ番号）、文章（prose）、塗りで区切る表（shaded） |
| `edge` | 208 | HTMLをEdgeで印刷。半数はタグ付き、半数はタグなし。2段組、横に並ぶ表を含む。文章（prose）の35件、2段の文章（columns）の15件、塗りで区切る表（shaded）の32件はすべてタグなし。縦書き（vertical）16件 |
| `word` | 67 | 同じHTMLをWordで開いて書き出し（タグ付き） |
| `excel` | 57 | ワークシートをExcelで書き出し |
| `scan` | 94 | `rl` の1ページを150〜300dpiの画像にしたPDF（ノイズ・ぼかし・傾き・JPEG劣化・低コントラスト）。文字を持たず、OCRだけで読まれる。10件は文字を輪郭にしたPDF（outlined）で、画像ではなく線画だけを持つ。24件はマーカーの帯と赤・青のペンの丸やチェックを書き込んだもの（marked） |

文書の種類: 本文のみ（text）、表1つ（下記の表の種類ごと）、複数の表（multi）、2段組（twocol）、複数ページにまたがる表（longtable、見出し行を各ページに再掲）、横に並ぶ表（sidebyside）、横置きの幅広の表（landscape）、図（figure）、文章（prose）、2段の文章（columns）。

文章（prose）は、行の並びから段落を推定する処理を測る検体です。段落の区切り方（`paragraphs`: 段落の間を空ける gap、1行目を字下げして間を空けない indent、字下げも間もなく最終行の短さだけで分かる tight）と行の揃え方（`align`: 左揃え left、両端揃え both）を変え、連結してはいけない行（住所・日付・署名のような短い行の並び、`role` は line）と、折り返して2行目以降が字下げされる箇条書きを含みます。2段の文章（columns）は同じ組み方の文章を2段に流したもので、段落が段の下端で分かれて次の段へ続きます（`rl` は段を短くして次のページにも続くため、ページをまたぐ段落も含みます）。

表の種類: 見出し1行の一覧（simple）、2段の見出し（grouped、横結合と縦結合）、区分を縦結合した表（rowgroup）、合計行つき（totals、合計ラベルを横結合）、項目名と値の帳票（form、見出し行なし）、空欄の多い表（sparse）、縦横の集計表（matrix）、折り返す長文の列を持つ表（longtext）。

塗りで区切る表（shaded）は、黒い線ではなくセルの塗りで区切りを示す表です: 全セルを塗り白線で区切る（whitelines）、セルごとに塗った箱を隙間で区切る（tiles、隙間は1.5〜6ポイント）、1列おきの塗り（bands）、空欄の結合セルを持つ格子（blankgrid）。表の種類はこの検体のものに加えて、ホールドアウト検体の種類（sections・multilevel・rowgroup2・numeric・checklist・appform・crosstab・ledger）からも選びます（この検体の種類だけでは、罫線がなくても文字の並びから読めてしまい、差が出ないため）。縦書き（vertical）は、行を上から下へ、右から左へ組んだ文書です。

罫線: 格子（grid）、格子＋見出しの網掛け（grid_fill）、横線だけ（hlines）、上下と見出し下だけの線（booktabs）、罫線なし（none）、罫線なしの縞模様（zebra）、破線の格子（dashed）。フォントはMSゴシック・MS明朝・メイリオ・游ゴシック・BIZ UDゴシック、9〜12ポイントです。

### 画像（820件）

画像は1枚ずつブックに貼り付けて取り込みます。

| 種類 | 件数 | 内容 |
|---|---:|---|
| table | 130 | 表（上と同じ表の種類。罫線は grid, grid_fill, hlines, none, zebra） |
| shadedtable | 60 | 濃い線以外で区切りを示す表（種類は table として採点）: 薄い格子（lightgrid）、隙間で区切った塗りの箱（tiles）、セルごとの濃淡（heat）、選択行の塗り（selected）、濃い地に白字の見出し（darkhead） |
| webtable | 60 | ヘッドレス Chrome が描いたHTMLの表（`gen_rendered_tables.py`、種類は table として採点）: 行ごとの下線（lines）、縞（striped）、薄い格子（grid）、間隔を空けて塗ったセル（spaced）、濃い地の見出し（darkhead）、角丸の枠と影（card）、選択行（selected）、値で塗り分けて白線で区切る（heat）、線も塗りもない（bare）。表示倍率1〜2倍、JPEG 約20% |
| qttable | 40 | Qt の表ウィジェット（QTableWidget）を描いた表: スタイル Fusion・windowsvista・windows11・Windows、格子の有無、1行おきの塗り、選択行、ウィジェットの見出し欄。題名と注記はなし |
| text | 50 | 見出しと段落 |
| emphasis | 50 | 文字色・マーカー・取り消し線・下線のある文 |
| marks | 50 | チェック欄（✓・×・塗り）とラジオボタン |
| diagram | 150 | フローチャート（flow）、横の処理の流れ（pipeline）、組織図（tree）、枠で囲んだ構成図（system）、中心と周辺（hub）。図形は rect, roundRect, ellipse, diamond, parallelogram, hexagon, can |
| chart | 110 | 縦棒（bar）、横棒（hbar）、積み上げ（stacked）、折れ線（line）、棒と折れ線（combo） |
| screen | 60 | 入力欄・選択欄・チェック欄・ボタンのある画面 |
| photo, blank | 20 | 写真のような画像、何もない画像 |
| page | 40 | 本文と表を組んだページ。組み方は、本文・表・本文を縦に並べる（stack）、2段の本文の下のページ中央に表を置く（twocol）、1段の本文の右に表を置く（beside）。半数は表だけを時計回り・反時計回りに1.5〜5度傾けて貼る（tilt=slanted、罫線は格子）。傾いていない表の罫線は grid, grid_fill, hlines。段落の後に半行の空きを入れ、和文は行頭禁則（句読点で行を始めない）、英文は単語の間で折り返す。劣化は傾き（skew）を除く |

約45%の画像に劣化を加えます: JPEG（品質35〜70）、ノイズ、ぼかし、縮小（small、文字高さ約12〜16画素）、拡大（large）、傾き（skew、1〜2.5度）、低コントラスト（gray）。

## 正解データ

`corpus/pdf/truth/ID.json`:

- `texts`: 読む順の本文。`role` は title, heading, para, list, line（1行ずつ別の文章である短い行）, caption（表の表題）, note（表の注記）
- `tables`: `grid`（セルの文字。結合に隠れるセルは空）、`merges`（[行, 列, 行数, 列数]）、`header_rows`（列見出しの行数）、`key_cols`（記録を名付ける左の列数。連番の列とその右の名前・コードの列、区分と項目の列など。帳票は null）、`kind`、`title`、`note`
- `figures`: 図の `shapes`（種類・文字・塗り・囲む枠）と `connectors`（両端・矢じり・線のそばの文字）
- `features`: 罫線、フォント、段数、タグの有無、dpi、劣化

`corpus/pictures/truth/ID.json`:

- `kind`: 判定として認める `picture.kind`（罫線が格子でない表は table と text の両方を認める）
- `texts`: 描いた文字列と位置
- 種類ごとに `tables`、`shapes` と `connectors`、`chart`、`marks`、`controls`、`emphasis`。位置は保存した画像の画素。傾けた画像は `boxes: false` で、位置の代わりに文字で対応付ける
- `regions`（page）: 読む人が分ける塊を読む順に並べたもの。`kind`（text・table）、`box`（傾きを戻した矩形 [x, y, 幅, 高さ]）、`angle`（時計回りを正とする度）、`texts`（塊に含まれる `texts` の番号）。見出しの塊は `heading: true` で、下の段落と同じ塊になってもよい

## 指標

値はすべて「正しかった数 / 対象の数」です。文字はNFKC正規化し空白を除いて比べます。

### PDF（文字を持つPDF）

| 指標 | 数えるもの |
|---|---|
| text_found | 正解の本文が、セルを読む順に連結した文字列に現れる。柱（ヘッダー・ページ番号）のある文書でページをまたぐ段落は、間に入る柱の文字を除いた並びでも探す |
| same_codes | 抽出した文字に、見た目が同じで文字コードが違う字（漢字の代わりの部首 U+2E80〜U+2FDF、NFKCで正解の字になる互換文字（合字「ﬁ」など）、「－」に対する「−」のような同じ形の記号）がない文書。ある文書は不一致とする |
| text_order_all | 現れた本文の位置が正解の順に並ぶ文書 |
| para_one_cell | 段落が1つのセルの値になっている（行ごとに分かれていない） |
| list_one_cell | 箇条書きの項目が1つのセルの値になっている |
| texts_apart | 見つかった本文（`texts` の各項目）のうち、ほかの項目と同じセルに連結されていないもの。1つのセルが2つ以上の項目を含めば、その項目すべてを連結されたものと数え、文書は不一致とする |
| para_unbroken | 1つのセルになった段落のうち、途中に改行がないもの |
| cell_unbroken | 12字以上の表のセルのうち、セルの値に改行がないもの（セルの幅で折り返した文章が1つの文章になっている。正解のセルは改行を持たない） |
| para_spaces | 1つのセルになった段落のうち、空白まで正解と同じもの（NFKC後、連続する空白は1つとして比べる。行のつなぎ目に余分な空白が入る、単語の間の空白が落ちる、を検出する） |
| table_r / table_p | 表の検出の再現率・適合率。セルの文字の重なりが5割以上の表を対応付ける。ページをまたぐ表は、前ページ最後の表と次ページ最初の表を列数が同じなら連結して比べる（再掲された見出しは除く）。2段組では同じページの次の表も連結して比べる |
| size | 対応付いた表の行数・列数が一致 |
| structure | 行数・列数、文字のあるセルの位置、結合がすべて一致 |
| exact | structure に加えて全セルの文字が一致 |
| cells | 行数・列数が一致した表で、同じ位置の文字が一致したセル |
| merge_r / merge_p | 結合セルの再現率・適合率 |
| column_headers | 構造ビューで `column_header` とされたセルの集合が正解の見出し行のセルと一致した表 |
| row_headers | `row_header` とされたセルの集合が、正解の `key_cols` の列のセルと一致した表（帳票を除く） |
| header_links | 値のセルごとに、`headers` が指す列見出しの集合が正解（その列の上の見出し。多段はすべて）と一致 |
| caption_linked / note_linked | 表題・注記が、その表の `descriptions` の本文に含まれる |

検体ごとの判定は、不一致が1つでもあれば ✗、不一致はないが段落・箇条書きの項目が行ごとのセルに分かれているか、段落の途中に改行が残るか、空白が正解と違えば △、どちらもなければ ✓ です（`cases.jsonl` の `notes` が不一致、`remarks` が △ の理由）。

名前の列に同じ名前が2回以上ある表は、その列が記録を区別しないので row_headers の対象から外します（検体の名前の候補が少なく、長い表では重複するため）。row_headers の正解は検体を作るときの定義（どの列が記録を名付けるか）で、原本に明示されたものではありません。構造推定の規則と定義が異なる配置では不一致になります。

### 画像のPDF・表の画像

OCRの読みを含むので、文字は近さで比べます。

| 指標 | 数えるもの |
|---|---|
| text_found / text_chars | 正解の本文が、8割以上の一致でOCRの文字列に現れる / 一致した文字の割合 |
| table_r / table_p | 表全体の文字列の一致が5割以上の表を対応付ける |
| size, structure, merge_r, merge_p | 上と同じ（structure は文字の内容を問わない） |
| cells / cell_chars | 同じ位置のセルで文字が完全に一致 / 一致した文字の割合 |

### 画像

| 指標 | 数えるもの |
|---|---|
| kind | `picture.kind` が正解の種類 |
| ocr_strings | 描いた文字列がそのまま `ocr.text` に現れる |
| ocr_chars_r / ocr_chars_p | 描いた文字のうち読めた割合 / 読んだ文字のうち描いた文字である割合 |
| shape_r / shape_p | 図形の再現率・適合率（位置の重なり IoU 0.5 以上で対応付け） |
| shape_geometry, shape_text, shape_fill, shape_inside | 対応付いた図形の種類、文字、塗りの色、囲む枠が一致 |
| connector_r / connector_p | 両端の図形と矢じりの向きが一致した接続線。connector_ends_r は向きを問わず両端だけ |
| connector_text | 接続線のそばの文字が一致 |
| graph_exact / graph_exact_text | 図形と接続線に過不足がなく、種類と向きがすべて一致した画像 / 文字もすべて一致 |
| chart_found, chart_type | グラフとして値を読めた / 種類（棒・折れ線・複合、横、積み上げ）が一致 |
| chart_category_count / chart_category_text | 項目の数 / 項目名が一致 |
| chart_series_count / chart_series_name | 系列の数 / 凡例の名前が一致 |
| chart_values | 値が軸の幅の2%以内（系列は色で対応付け。読めなかった系列の値は誤りに数える） |
| chart_exact | 種類、項目数、系列に過不足がなく、値がすべて2%以内 |
| mark_r / mark_p, mark_kind, mark_checked, mark_text | チェック欄の検出、四角・丸の別、中に何か描かれているか、右の文字 |
| control_r / control_p, control_kind, control_label, control_text | 画面部品の検出、種類、名前、中の文字 |
| emphasis_r / emphasis_p, emphasis_style, emphasis_text | 強調された文字の検出、強調の種類と色、文字 |
| spurious_* | 描いていない図形・グラフ・チェック欄・部品・強調の検出数 |

`regions` のある画像（page）は、`ocr.layout.regions` の塊も照合します。点が塊に入るかは、塊の矩形を `angle` だけ回した範囲に4画素の余裕を見て判定し、正解の文字はその矩形の中心で代表します。

| 指標 | 数えるもの |
|---|---|
| region_table_r / region_table_p | 表の塊の再現率・適合率（傾きを戻した矩形の IoU 0.5 以上で対応付け） |
| region_angle | 正解の表の塊のうち、対応付いた塊の傾きとの差が0.5度以内のもの |
| region_cells | 表のセルの文字のうち、表の塊に入るもの |
| region_text_whole | 本文の塊（見出しを除く）のうち、すべての行が同じ1つの本文の塊に入るもの |
| region_text_apart | 別々の本文の塊（2段組の左右、表をはさむ上下）の組のうち、同じ本文の塊に入る行を持たないもの |
| region_order | 正解の塊の最初の文字を含む塊が、正解の順に並ぶ画像（見出しが下の段落と同じ塊になってもよい） |
| regions_exact | 上の指標がすべて一致した画像 |

## ホールドアウト検体（別の種類の検体）

上の検体は構造推定の調整に使ってきたものです。調整した内容がほかの文書にも通用するかを見るために、生成器・語彙・文書の種類・表の構造・描画方式をすべて変えた検体を別に用意します。**この検体に合わせて推定規則や検体を調整しません**（調整に使った時点でホールドアウトでなくなります。結果から分かった弱点は、上の検体に同じ種類を追加して直し、こちらは確認にだけ使います）。直すのは正解データと照合の誤りだけです。

```powershell
# Typst は Python パッケージ（pip install typst）。ほかに PyMuPDF, python-pptx, OpenCV, matplotlib, pandoc、Edge、デスクトップ版 Word・Excel・PowerPoint
python build/structure_evaluation/gen_holdout_pdf.py test_data/pdf-picture-holdout/corpus
python build/structure_evaluation/gen_holdout_pictures.py test_data/pdf-picture-holdout/corpus
python build/structure_evaluation/run_arp.py test_data/pdf-picture-holdout/corpus test_data/pdf-picture-holdout/runs/first
python build/structure_evaluation/evaluate.py test_data/pdf-picture-holdout/corpus test_data/pdf-picture-holdout/runs/first --out test_data/pdf-picture-holdout/reports/first
python build/structure_evaluation/make_viewer.py test_data/pdf-picture-holdout --runs first
```

正解データの形式と指標は上と同じで、`evaluate.py` をそのまま使います。

### PDF（430件、`gen_holdout_pdf.py`・`holdout_words.py`）

| 作成元 | 件数 | 内容 |
|---|---:|---|
| `typst` | 200 | Typstで組版。半数はタグ付き、半数は `pdf_tags` なし |
| `fitz` | 118 | PyMuPDFで文字の並びを1つずつ配置。罫線は線・細い塗りつぶし矩形・セルごとの枠（`draw`）、文字の出力順は読む順・列ごと・無作為（`order`）、両端揃えは1字ずつ字間を空けて配置。`rawcmap` の6件はMuPDFが書くToUnicode（BMP外の文字を不正な形で書く）のまま |
| `docx` | 52 | HTMLをpandocでWord文書にし（Wordの箇条書き・表スタイル）、Wordで書き出し |
| `pptx` | 20 | スライドをPowerPointで書き出し |
| `scan` | 40 | ページを撮影した画像（台形歪み keystone、照明むら shade、FAXの2値 fax、100dpi lowdpi、横倒し side、印影と綴じ穴 seal、黄ばみと裏写り tint） |

文書の種類: 通知文（右寄せ・中央の行、記…以上）、請求書・見積書、点線つきの目次、3段組、脚注、入れ子の箇条書き、用語定義とQ&A、英文（両端揃え・ハイフネーション）、番号のない見出し、透かし、小さい字の2段組、`/Rotate` つきで横倒しに保存されたページ、A3。柱はページ番号の書式を変えています（`n / N`、`Page n of N` など）。

表の種類: 3段の列見出し（multilevel）、表の幅いっぱいの区分行（sections）、2階層の行グループと小計・総計（rowgroup2）、複数行のセル（multiline）、▲や括弧の負数と2行の見出しを持つ財務表（numeric）、1字のセルが並ぶ勤務表（wide）、空欄の列を持つ点検表（checklist）、結合の不規則な申請書（appform）、角が空欄のクロス集計（crosstab）、空行と小計・消費税・合計を持つ明細（ledger）。罫線: 灰色の細線、太い外枠、濃色の見出しに白文字、見出し下の太線、点線、行の線だけ、列の線だけ、見出し下の色線1本、色の縞、なし。フォントは游明朝・BIZ UD明朝・UDデジタル教科書体・HG丸ゴシック・HG明朝E・游ゴシックLight・HGゴシックM。

### 画像（318枚、`gen_holdout_pictures.py`・`holdout_words_pictures.py`）

| 作成元（`maker`） | 内容 |
|---|---|
| `web` | HTMLをEdgeで描画したスクリーンショット（位置はDOMから取得）: 表、実際の入力部品の画面、文章・コード・通知・チャット、強調、チェック欄 |
| `mpl` | matplotlibのグラフ（値・色・軸の範囲は描画結果から取得）と、値を読まない対象の図（円・散布図・面・レーダー、category は graphic） |
| `excel` | Excelのグラフを `Chart.Export` で書き出したもの（色と軸の範囲はExcelから取得） |
| `ppt` | PowerPointの図形とコネクタをPowerPointで書き出した図（循環・放射・格子・階層・スイムレーン） |
| `real` | `C:/Windows/Web` の写真・レンダリング画像と、QR風・ロゴ・印影など |

### 照合の追加（正解データの任意の項目）

- `furniture`: 柱の文字のパターン（空白を除いた文字に対する正規表現）。ページをまたぐ段落を探すときに除きます。
- `also_written`: 正解の本文にない、ページに描いた文字（柱・透かし）。same_codes の判定で書いた字に含めます。
- `texts[].unordered`: 左右に並ぶ行や脚注など、読む順を定めない本文。text_order の対象から外します。
- `tables[].unjudged`: その表では正解を定めない指標（区分行のある表の header_links など）。`merges` は結合セルを判定しません（pandoc経由のWordの表は、セル間に罫線がなくタグにも結合の情報がないため、ページから結合を復元できません）。
- 箇条書きの項目は、前に記号や番号（5字まで）が付いたセルでも1つのセルと数えます。短い行（「記」「以上」）は、直前の本文より後ろに現れる位置を採ります。

## 不変性の確認（保存のしかただけを変えた変種）

`invariance.py` は、PDFの見た目を変えずに保存のしかただけを変えた変種を作り、読み取りが変わらないことを確かめます。正解データを使わないので、手元のどのPDFにも使えます。特定の作り方や寸法に合わせ込んだ規則があると、ここで読み取りが変わります。

```powershell
# 変種を検体として作る（正解データは元の文書のものを写すので evaluate.py も使える）
python build/structure_evaluation/invariance.py make test_data/pdf-picture-holdout/corpus test_data/pdf-picture-holdout/variants/scale70 --variant scale70
python build/structure_evaluation/run_arp.py test_data/pdf-picture-holdout/variants/scale70 test_data/pdf-picture-holdout/variants/scale70/run --only pdf
# 元にした文書の取り込みと比べる（同じ文字・同じ順・同じ表の件数）
python build/structure_evaluation/invariance.py compare test_data/pdf-picture-holdout/variants/form/run test_data/pdf-picture-holdout/variants/scale70/run --cases
```

| 変種 | 内容 | 比べる相手 |
|---|---|---|
| `untag` | 構造ツリーを外す（タグ付きPDFをタグなしで読む） | 元の文書 |
| `form` | 各ページを同じ大きさのForm XObjectで描く | `untag` |
| `scale70`・`scale140` | ページ全体を0.7倍・1.4倍にする | `form` |
| `turn90`・`turn270` | ページを横倒しに保存し `/Rotate` で戻す | `form` |
| `shift` | ページの枠を座標の原点から離す | `form` |

Form XObjectにはタグの印が残らないため、`form` 以降の変種は `untag` を基準にして、1回の比較で変わるものを1つにします。`untag` は読み取りが変わってよい変種です（タグがあれば表の結合などが分かる）。`evaluate.py` で両方を採点し、タグがある方が悪くなる指標があれば、タグの読み方の誤りです。`/Rotate` つきの文書はPyMuPDFが正しく包めないので、`untag` 以外の変種を作りません。スキャンの文書は対象外です。


## 第2のホールドアウト検体（さらに別の種類の検体）

上のホールドアウト検体は、作成後に結果を検体ごとに見て一般的な不具合を直したため、未見の検体ではなくなりました。構造推定が調整に使った検体に特化していないかをもう一度確かめるために、上の2組のどちらにもない生成器・文書の種類・表の構造・PDFの保存形式・画像の描画方式の検体を `test_data/pdf-picture-holdout2/` に用意します。扱いは上のホールドアウト検体と同じで、**この検体に合わせて推定規則を調整しません**。直すのは正解データと照合の誤りだけです。

```powershell
# PySide6-Essentials, fpdf2, python-docx（pip install。--target で別の場所へ入れたときは PYTHONPATH で指定）、
# Node の pdfmake・mermaid・chart.js・echarts・roughjs（npm install。node_modules の場所を NODE_PATH で指定）、
# ほかに PyMuPDF, numpy, OpenCV, xlsxwriter, Pillow、Chrome、デスクトップ版 Word・Excel
python build/structure_evaluation/gen_holdout2_pdf.py test_data/pdf-picture-holdout2/corpus
python build/structure_evaluation/gen_holdout2_pictures.py test_data/pdf-picture-holdout2/corpus
python build/structure_evaluation/run_arp.py test_data/pdf-picture-holdout2/corpus test_data/pdf-picture-holdout2/runs/first
python build/structure_evaluation/evaluate.py test_data/pdf-picture-holdout2/corpus test_data/pdf-picture-holdout2/runs/first --out test_data/pdf-picture-holdout2/reports/first
python build/structure_evaluation/make_viewer.py test_data/pdf-picture-holdout2 --runs first
```

正解データの形式と指標は上と同じで、`evaluate.py` をそのまま使います。

### PDF（468件、`gen_holdout2_pdf.py`・`holdout2_words.py`・`holdout2_pdfmake.js`）

| 作成元 | 件数 | 内容 |
|---|---:|---|
| `pdfmake` | 95 | pdfmake（PDFKit）で組版。タグなし |
| `qt` | 85 | Qtのリッチテキスト文書をQtのPDF出力で印刷。タグなし |
| `docx` | 84 | python-docxで直接書いたWord文書（Wordの見出し・箇条書き・罫線・タブ位置）をWordで書き出し。半数はタグなし。6件は縦書き |
| `fpdf` | 48 | fpdf2で直接描画。二重線、セルごとに途切れる下線、横倒しの列見出し |
| `chrome` | 48 | ブラウザでしか組めないページをChromeで印刷（半数はタグ付き）: 縦書き、ルビ、2段組のお知らせ、2段組の論文、複数の文字体系、`table` 要素を使わず枠の箱を並べた表 |
| `xlsx` | 20 | 細い列を並べたシートに結合セルで組んだ帳票（Excel方眼紙）をExcelで書き出し |
| `repack` | 44 | ページの保存のしかたが違う文書: 画像の上に見えない文字を重ねたスキャン（ocrlayer）、フォーム欄の値（acroform）、注釈（annot）、暗号化（encrypted）、同じ字を少しずらして重ね描きした太字（fakebold） |
| `scan` | 44 | 見開き2ページ（spread）、白黒コピー（photocopy）、机の上で撮影（phone）、マーカーと赤ペンの書き込み（marker）、折り目（crease）、上下逆（upside）、文字をアウトライン化して文字情報のないPDF（outlined、画像ではなく線画） |

文書の種類: 1・1.1・1.1.1 と番号の付く仕様書（spec）、議事録（minutes）、条文形式の契約書（contract）、手順・枠囲みの注意書き・等幅のコードを持つ手順書（manual）、複数の表（multi）。

表の種類（`holdout2_words.py`）: 記録を横に並べた表（transposed、見出し行なし）、見出しの下に単位の行を持つ表（units）、セルの注記号と表の下の注（footnoted）、記号の比較表（compare）、1か月のカレンダー（calendar）、字下げで階層を表す収支表（stub）、塗りつぶしだけで期間を表す工程表（gantt）、長い一覧を横に折り返して見出しを再掲した表（wrapped）、行ごとに列の区切りが違う記入済みの帳票（irregular）、未記入の帳票（blankform）、部屋と時間にまたがる結合を持つ時間割（timetable）、横倒しの列見出し（turned）、議事録の宿題一覧（actions）、押印欄（stamps）。

罫線: 黒の格子（grid）、外枠と見出し下が二重線（double）、線がなく塗ったセルの間に白い隙間（gaps）、外枠と見出しの塗りだけ（outer）、行の間が点線（rowdots）、1列おきの塗り（colbands）、見出し行の塗りだけ（headfill）、セルごとに途切れる下線（underlines）。フォントはMS Pゴシック・MS P明朝・Meiryo UI・Yu Gothic UI・BIZ UDPゴシック・BIZ UDP明朝・HGP教科書体・HG正楷書体・UDデジタル教科書体NP（プロポーショナル書体）です。

正解データの扱い:

- 線も塗りの境もなくタグもない表（outer・rowdots・colbands・headfill・underlines のタグなし）は、結合セルがページに現れないので `unjudged` に `merges` を入れます。
- transposed・irregular・blankform・stamps は、どのセルが見出しかを定めません（column_headers・row_headers・header_links を判定しません）。
- 未記入の帳票の空欄は、枠が1つなら結合セルとして記録します（空欄の結合を読まない場合は structure が不一致になります）。
- フォーム欄の値（acroform）は、欄の名前と値をそれぞれ読む順を定めない行として記録します。欄の並びを表と読むかどうかは定めていないので、acroform の table_p は参考値です。
- 「～」は U+FF5E で書いています。フォントが U+301C と同じ字形を使うと、PDFは U+301C として保持します（same_codes が不一致になり、そのセルの文字も一致しません）。

### 画像（304枚、`gen_holdout2_pictures.py`・`holdout2_browser.py`・`holdout2_qt.py`・`holdout2_words_pictures.py`）

Node には上のほかに puppeteer-core と chartjs-plugin-datalabels が要ります。場所は `--node-modules`・`--pydeps`・`--chrome`（または環境変数 `HOLDOUT2_NODE_MODULES`・`HOLDOUT2_PYDEPS`・`HOLDOUT2_CHROME`）で指定します。Office は使いません。

| 作成元（`maker`） | 種類 | 枚数 | 内容 |
|---|---|---:|---|
| `qt` | screen, table, marks, text | 72 | Qtの実際の部品を描画したもの（明・暗・Windows の各スタイル）: 入力画面とダイアログ、行番号・選択行・並べ替え印のある表、チェックボックスとラジオボタン、文書 |
| `chrome` | table, text, emphasis, marks | 94 | 隙間で区切った表・二重線・角丸・横倒しの見出し・濃淡の表・カレンダー・時間割・スコアボード、レシート・名刺・ポスター・縦書き・スライド・端末・複数の文字体系・筆文字のメモ、波線や手描きの強調、手描きのチェック |
| `mermaid` | diagram | 26 | mermaid のフローチャート（曲線の接続線、線の上の文字、サブグラフ）と状態遷移図（自己ループ） |
| `rough` | diagram | 14 | rough.js の手描き風のフローとマインドマップ |
| `nx` | diagram | 12 | networkx の配置を曲線の矢印で描いた図（階層、輪、網） |
| `chartjs`・`echarts` | chart | 48 | 暗い配色、角丸の棒、なめらかな折れ線、値ラベル、100%積み上げ、4〜6系列 |
| `echarts`・`art` | graphic, photo, blank | 38 | 値を読まない図（ドーナツ・ゲージ・ツリーマップ・ヒートマップ・ローソク足・2軸）、写真、地図風の図、模様、無地 |

劣化は113枚（対象の42%）: 低解像度の強いJPEG（lowjpeg）、画面を撮影したモアレ（moire）、拡大表示の色にじみ（fringe）、影（shadow）、ウィンドウ枠（titlebar）、WebP（webp）、太い色枠（border）、机の上で撮影（photo）、照り返し（glare）。位置はすべて変形後の画素に写しています。
