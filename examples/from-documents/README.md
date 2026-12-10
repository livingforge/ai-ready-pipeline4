# 文書の見本

架空の受注管理システムの資料です。ARP への取り込みと検索を試すための原本で、形式ごとに1つ以上あります。

| ファイル | 形式 |
|---|---|
| `資料/基本設計書.xlsx` | Excel（「表紙」「受注テーブル」の2シート） |
| `資料/運用設計.xlsx` | Excel（「運用方針」シート） |
| `資料/受注登録機能仕様書.docx` | Word |
| `資料/方式提案.pptx` | PowerPoint |
| `資料/検収仕様書.pdf` | PDF |
| `資料/得意先マスタ移行.csv` | CSV（Shift_JIS。引用符の中に改行とカンマを含む） |

試すときは、利用先プロジェクトの sources フォルダ（既定 `docs/`）へ `資料/` の中身をコピーし、`arp4 documents import docs --root <project>` を実行します。操作は [文書管理の手順](../../docs/guides/documents.md) を参照してください。

リポジトリのテスト（`crates/arp4-cli/tests/text_formats.rs`）と、スキルの評価の1ケース（`evals/weak-model/cases/cross-document-search`）もこの資料を読みます。
