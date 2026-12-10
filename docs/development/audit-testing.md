# 配布ソースの確認と再検証

配布 ZIP の隣接 `.sha256` を信頼できる配布元から取得して ZIP の SHA-256 と照合します。展開後の `SHA256SUMS` は全同梱ファイル（自身を除く）のハッシュです。`SOURCE.txt` はバージョン、コミット、作業ツリーの dirty 状態を記録します。

ビルド入力に加えて、テスト、検体、評価、CI の定義、開発用のスクリプトを同梱します。[配布範囲](source-distribution.md) と同梱の `build/source-files.txt` を参照してください。依存クレートと Rust ツールチェーンは別途ダウンロードします。

配布担当者は `build/test_source_distribution.ps1 -Zip <ZIP>` を実行します。Linux は `pwsh -File` で起動します。ZIP 内部の一覧・全ハッシュを確認し、リポジトリ外の空白・日本語を含む一時パスでソースから release ビルド、スキル導入、文書初期化を検証します。検証先は終了時に表示し、調査用に保持します。

実装を再検証する場合は、展開したソースで `cargo test --workspace --locked` と `cargo run --locked --example sync_docs -- --check` を実行します。dirty な配布物はコミットから完全には復元できず、正式配布には使用しません。ビット単位の実行ファイル再現性、ネットワーク遮断、実 Agent・Excel の受入結果はこの検証に含みません。
