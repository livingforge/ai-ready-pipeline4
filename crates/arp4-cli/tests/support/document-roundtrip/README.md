# 文書 → YAML → 同形式の新しい文書の検証

`fixtures/` に架空の受注データを含むExcel・PDF・Word・PPTXを用意しています。
Excelは日本語、数値、真偽値、数式、結合セル、書式、別シートを含みます。
他の3形式も、それぞれの形式のライブラリで作成した実文書です。

## 実行結果（2026-09-21）

| 入力 | 結果 |
| --- | --- |
| Excel (.xlsx) | import → 候補YAML編集 → record → adopt → 正本YAML編集 → review → export が成功。5セルの変更を出力Excelで確認 |
| PDF (.pdf) | 同じCLIワークフローが成功。タイトル・本文の変更をPDFで確認 |
| Word (.docx) | 同じCLIワークフローが成功。タイトル・表の日本語文字列の変更をWordで確認 |
| PowerPoint (.pptx) | 同じCLIワークフローが成功。タイトル・表の日本語文字列の変更をPPTXで確認 |

出力は原本と同形式です。PDFからExcel等の形式間変換は対象外です。
WordとPPTXは段落と表のセル、PDFはページのテキスト描画文字列を単位として編集します。
WordとPPTXの `rows/rN/A` は段落・表の行と表の列、PDFではページの行・表の行と列です。Wordの本文は `content/document.yml`、
PPTXは `content/slide-N.yml`、PDFは `content/page-N.yml` にあります。
構造操作はExcelの行・列・画像と、WordとPowerPointの段落・表の行（`documents rows`）、PowerPointのスライドの複製・削除（`documents slides`）に対応します。PDFのOCR・Form XObject・注釈・フォーム、PPTXのマスター等は未抽出です（ノートは `notes-N` として抽出します）。
PDFでは元フォントで符号化できない変更を拒否します。置換文字列の改行・タブは、WordとPPTXは段落内で対応し、PDFは未対応です。空文字列での削除には対応します。
各形式の抽出範囲は候補YAMLの注意事項にも保存します。

実装後の全95テスト、fmt、clippy、埋め込みスキルの同期確認が成功しました。
出力をopenpyxl・PyMuPDF・python-docx・python-pptxでも検証しています。
この環境のPDF/Word/PPTXの出力は `target/document-formats-final/`、
以下は旧配置での検証記録です。現在の出力先は `.arp/cache/export/` です。日本語PDFの出力は `target/unicode-roundtrip/japanese/.arp/out/japanese.pdf` に保存しました。

## 再実行

リポジトリのルートで実行します。通常のRustテストは同梱の文書を使うためPython不要です。

```powershell
cargo test --locked -p arp4-cli --test integration document_roundtrip::
cargo test --locked -p arp4-cli --test integration text_formats::
```

原本・途中YAML・証跡・出力Excelを残す場合は、まだ存在しない出力先を指定します。
この環境の初回結果は `target/document-roundtrip-run/` に保存しています。

```powershell
$env:ARP4_ROUNDTRIP_OUTPUT = Join-Path $PWD ('target/roundtrip-' + [guid]::NewGuid().ToString('N'))
cargo test --locked -p arp4-cli --test integration document_roundtrip::
python crates/arp4-cli/tests/support/document-roundtrip/verify.py $env:ARP4_ROUNDTRIP_OUTPUT
Remove-Item Env:ARP4_ROUNDTRIP_OUTPUT
```

`verify.py` は `openpyxl` が必要です。Rust実装とは独立にExcelを読み、値・型・数式・書式・結合・印刷範囲・固定枠・別シート・再計算指定を検証します。

PDF・Word・PPTXの結果を残す場合は、別の環境変数を使います。

```powershell
$env:ARP4_TEXT_ROUNDTRIP_OUTPUT = Join-Path $PWD ('target/text-roundtrip-' + [guid]::NewGuid().ToString('N'))
cargo test --locked -p arp4-cli --test integration document_roundtrip::
python crates/arp4-cli/tests/support/document-roundtrip/verify_text.py $env:ARP4_TEXT_ROUNDTRIP_OUTPUT
Remove-Item Env:ARP4_TEXT_ROUNDTRIP_OUTPUT
```

`verify_text.py` は `PyMuPDF`・`python-docx`・`python-pptx` で出力を独立に読みます。
各形式の結果は `<出力先>/<拡張子>/.arp/cache/export/order-updated.<拡張子>` と隣接するレポートに保存します。

- 原本: `<出力先>/order.xlsx`
- 編集後のYAML: `<出力先>/.arp/documents/order/content/受注.yml`
- 出力Excel: `<出力先>/.arp/cache/export/order-updated.xlsx`
- 全変更のレポート: `<出力先>/.arp/cache/export/order-updated.xlsx.report.json`

RustテストはZIP内XMLを直接検査し、原本がバイト単位で不変であること、未レビュー時の拒否、出力済みファイルの上書き拒否も確認します。
`=SUM(1,2)` に編集した備考は数式化せず文字列として保持します。
`record` の証跡には自動テストによる編集と記録し、LLMが成形したとは扱いません。

全体の回帰テストは `cargo test --workspace --locked` で実行します。
Officeアプリでの外観確認・数式の計算結果は自動検証に含みません。
PDFは元の座標を保持し自動改行しないため、長い置換文字列のはみ出し・重なりを確認してください。
Wordの再組版、PPTXのテキスト枠のはみ出しも目視確認が必要です。

PDFの実装には [lopdfのDocument API](https://docs.rs/lopdf/0.45.0/lopdf/struct.Document.html) を使用しています。
日本語PDFは `order-ja.pdf` の専用テストでも検証します。Unicode CMapの符号化は [AdobeのUniJIS-UCS2-H定義](https://github.com/adobe-type-tools/cmap-resources/blob/master/Adobe-Japan1-7/CMap/UniJIS-UCS2-H) に従います。CID番号をUnicodeと誤認しないよう、Identity-H/VにはToUnicodeマップを要求します。

## テストデータの再生成

必要な場合だけ実行します。通常のテスト実行での再生成は不要です。

```powershell
python -m pip install openpyxl python-docx python-pptx reportlab
python crates/arp4-cli/tests/support/document-roundtrip/generate.py
```

生成ライブラリのバージョン・生成日時によって文書のバイト列は変わり得ます。
