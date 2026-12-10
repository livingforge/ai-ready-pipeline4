# 開発・配布手順

実装を変更する前に [実装ルール](../../AGENTS.md) と [Rust実装の構成](rust-architecture.md) を確認してください。利用者向けの導入は [導入ガイド](../guides/rust-preview.md)、試験の対象と限界は [検証方針](test-strategy.md) を参照してください。以下のコマンドはリポジトリルートで実行します。

## ビルドと配布

Rustのツールチェーンは `rust-toolchain.toml`、依存は `Cargo.lock` で固定しています。
Windows は MSVC Build Tools と Windows SDK（導入に管理者権限が必要。手順は `docs/guides/install.md`）、Linux はリンカー／C コンパイラを準備します。開発用 Git フックは Windows では `./build/install_hooks.ps1`、Linux では `pwsh -File ./build/install_hooks.ps1` で設定します。通常利用のソースビルドにフックは不要です。

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --locked --example package_source
cargo run --locked --example sync_docs -- --check
cargo run --locked --example package_source
```

CI は `cargo test --workspace --locked` の代わりに、全テストバイナリを横断して並列に実行する `cargo nextest run --workspace --locked` と、nextest が扱わない doctest 用の `cargo test --workspace --locked --doc` を実行します。手元でも [cargo-nextest](https://nexte.st/) を導入すれば同じコマンドで短時間に確認できます。

統合テストは、`crates/arp4-cli/tests/integration.rs` がフォルダ内の各ファイルをモジュールとして読み込む1つのテストバイナリです。ファイルを追加したら `mod` を追記します（追記漏れはテストが検出します）。一部だけ実行するときは `cargo test --locked -p arp4-cli --test integration workflow::` のようにモジュール名で絞り込みます。

互換方針は `build/check_compat_policy.ps1` で確認します。配布 ZIP の確認は `build/test_source_distribution.ps1 -Zip <ZIP>`（Linux は `pwsh -File`）で行います。配布対象の正本と判断基準は [ソース配布の構成](source-distribution.md) を参照してください。正式配布はコミット済みのクリーンなソースから作成し、配布用チェックアウトは `build/publish_source.ps1` で ZIP 単体のビルド確認後に更新します。スクリプトは公開や push を行いません。

## 契約とAgent向け原稿

機械向け契約は `contracts/`、Agent向けスキル原稿は `surface/skills/`、意味判断用プロンプトは `surface/prompts/` にあります。文書形式は `document-schemas.json`、仕様モデルは `specification-schema.json`、Excel表示形式は `excel-number-formats.json` を参照します。

`cargo run --locked --example sync_docs` はスキル配布先に加え、CLI・モデル・文書保存形式・返信契約・Excel表示形式・対応機能のリファレンスと、プロンプト内の契約欄を更新します。`--check` は書き換えずに不一致を報告し、`--list` は生成対象を列挙します。`crates/arp4-cli/build.rs` は同じスキル原稿から本体へ埋め込むスキルを生成します。

`docs/guides/AGENT_BRIEF.md` は本体に埋め込み、新しいworkflowへ保存する作業指示です。単独で作業できる情報を保ち、操作詳細は [進行管理ワークフロー](../guides/semantic-workflow.md) にまとめます。文書変更時はCLI応答と指示の整合を確認してください。

## ドキュメントの更新

正本と編集範囲は [実装ルール](../../AGENTS.md#仕様と文書の正本) に従います。生成処理は `crates/arp4-cli/examples/sync_docs.rs` にあります。

コミットフックは Git のインデックスを一時ディレクトリへ取り出して生成し、生成物だけをインデックスへ追加します。未ステージのソースを取り込まず、部分ステージした文書の残りの編集も保持します。その場合、作業ツリーに生成前の内容が残ることがあります。コミット後に `sync_docs` を実行すれば、残した手書き部分を保って生成欄を更新できます。

プッシュフックは送信するブランチ・タグの先端コミットごとに再生成します。不一致ならプッシュを停止し、対象が HEAD の場合は未編集の作業ファイルも更新します。変更をコミットして再度プッシュしてください。別の参照なら対象を checkout して再生成します。フックはコミットの作成・amend・再プッシュを自動実行しません。削除だけのプッシュは検査対象外です。

Git フックの設定は clone では引き継がれないため、チェックアウトごとの初回設定が必要です。フックは PowerShell と Rust ツールチェーンを使い、ビルドキャッシュを `target/docs-hooks/` に保持します。フックが無効な環境でも CI と配布前の `--check` が不一致を検出します。

Cargo は依存関係や設定が変わる前の成果物を削除しないため、`target/` は使い続けるほど大きくなります。数十GBに達したら `cargo clean` で消してください。次回のビルドは最初からになります。計測・検証で `--target-dir` に別のフォルダを指定した場合は、記録を残したあとにそのフォルダを削除します。

[文書一覧](../index.md) は読者と目的別の入口で、フォルダごとの役割も示しています。対応形式・制限は [文書操作](../guides/documents.md)、導入手順は [導入ガイド](../guides/rust-preview.md)、CLI応答は [CLI応答仕様](../reference/cli.md) を更新します。検証記録は実施時点の結果として `docs/records/` に残し、設計案は `docs/design/` に置いて実装済みの範囲を明記します。

リンク先とコマンド例を確認します。ソース ZIP は原稿を元の相対配置で同梱します。開発文書・検証記録・サンプルへの参照はリポジトリ向けです。
