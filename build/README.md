# 開発・配布用の補助スクリプト

ARP4の通常利用と設計書生成はRust CLIで実行します。進行管理・修正・保存・モデル実行を含め、テストは `cargo test --workspace --locked` で実行します。[利用手順](../docs/guides/semantic-workflow.md)を参照してください。

Windowsでデスクトップ版 Excel と日本語 OCR が利用できる場合、`./build/test_native_office.ps1` で通常テストが除外する実機テスト6件を実行します。Excel描画2件、OCR2件（Excel・Wordの取り込み）、Excel書き戻し1件、Officeによる保護の解除1件を順に実行し、どれかが失敗すればスクリプトも失敗します。GitHub の通常CIはOfficeのある実機を保証しないため、この確認は開発機で行います。

ソース ZIP は `cargo run --locked --example package_source` で作成します。対象ファイルの正本は `source-files.txt`、判断基準は開発用リポジトリの `docs/development/source-distribution.md` を参照してください。`test_source_distribution.ps1` は ZIP からのビルドと導入を検証します。`publish_source.ps1` はその検証に成功した ZIP で配布用チェックアウトを更新します。PowerShell は開発・検証用で、通常利用のビルドには不要です。次のPythonスクリプトはRust CLIに同等の一括処理・計測機能がないため、開発用として残しています。実行する場合だけPythonが必要です。

| ファイル | 用途 |
|---|---|
| `install_hooks.ps1` | コミット・プッシュ時の文書自動生成を現在のチェックアウトに設定 |
| `docs_hook.ps1` | ステージ済み／送信対象のソースから文書を生成し、配布一覧の漏れを検査 |
| `test_docs_hooks.ps1` | 部分ステージの保持、生成失敗、配布一覧の漏れ、プッシュ前更新を検証 |
| `publish_source.ps1` | 書式・clippy の検査と ZIP 単体のビルド・導入に成功した場合だけ配布用チェックアウトを更新してコミット |
| `test_native_office.ps1` | 実機の Excel 描画2件、Windows OCR2件、Excel書き戻し1件、Officeによる保護の解除1件を必須実行 |
| `check_compat_policy.ps1` | 互換方針（旧名エイリアス・旧形式の読み込みなど）の違反を検査 |
| `measure_glyph_widths.ps1` | Excelがセルの文字を測るGDIの字幅をフォント・サイズごとに測り、`crates/arp4-cli/src/excel/glyph_widths.txt` を生成（Windowsのみ。フォントの追加時に再実行） |
| `test_source_distribution.ps1` | ソース ZIP 単体からのビルドと導入を検証 |
| `prepare_spec_validation.py` | Excel検証資料のコピー、一括取り込み、入力・タスク生成、検証時のソースとログの保存 |
| `init_kotonoha_validation.ps1` | 最新のRust版CLIをビルドし、`examples/kotonoha/資料`（ソース配布物には同梱しない検体）のクリーンな取り込みからworkflow初期化までを一括実行 |
| `measure_semantic_packets.py` | 原文保持の確認、抽出・レビュー入力のUTF-8バイト数の比較 |
| `measure_spec_review.py` | レビュー前後の項目・監査・指摘の差分集計 |
| `measure_agent_context.py` | Claude Codeの親・子ログを同一時刻で区切り、メッセージ重複を除いた累積入力・出力と最大入力を計測 |
| `check_spec_mutations.py` | レビュー済みモデルへの既知の誤り注入と検出結果の記録 |
| `test_measure_agent_context.py` | `measure_agent_context.py` の集計の単体テスト |
| `measure_document_search.py` | 原本を変更しない固定コーパスでの検索計測（ripgrepとの比較を含む） |
| `compare_document_search.py` | `measure_document_search.py` の固定コーパスで2つのバイナリの検索を比較 |
| `profile_document_search.py` | 同じ固定コーパスで検索の処理区間ごとの時間を計測 |
| `measure_batch_search.py` | 既存の文書プロジェクトで逐次検索と一括検索を比較 |
| `measure_search_sql_count.py` | 候補集合と総件数の共有前後で検索を比較し、結果の一致を確認 |
| `benchmark_search_groups.py` | 保存済み索引で、順位付けSQLのグループ化方式を比較 |
| `benchmark_search_revision.py` | 明示的な更新後の保存済み索引で検索の負荷を比較 |
| `compare_search_revision.py` | 2つの検索バイナリを保存済み索引の写しで交互に実行して比較 |
| `benchmark_structure_inference.py` | 大きな生成表で2つのバイナリの取り込みとstatusを比較 |
| `score_excel_mixed_native.py` | 実機エクスポートを注釈付きの正解と照合して採点（openpyxlが必要） |
| `verify_kotonoha_corpus.py` | 修正済みExcelコーパスのパッケージ構造と意図した指摘を読み取り専用で確認（openpyxlが必要） |

これらはモデルを呼び出しません。計測値や誤り検出率を、意味品質・再現率・実際の課金削減率と同一視しないでください。

計測・検証用のスクリプトには、同梱していない検体（`test_data/` に生成・配置するコーパスなど）を前提にするものがあります。検体は量が大きいため配布物に含めていません。生成スクリプトがあるものはそれで作り、ないものは手元の資料に置き換えて使います。

モデルを呼び出す評価はここではなく `evals/` に置きます。`evals/weak-model/` は弱いモデル（既定 `claude-haiku-5-5`）に Claude Code の headless 実行で同梱スキルを使わせ、結果を決定的に採点します。課金が発生します。[使い方](../evals/weak-model/README.md)を参照してください。

固定JSONのページ数と復元一致は `cargo run --locked --example measure_read_pages -- <JSON>` で比較できます。測定記録は開発用リポジトリの `docs/development/agent-cost-improvement-20260923.md` にあります。
