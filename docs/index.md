# ドキュメント一覧

初めて使う場合は [導入ガイド](guides/rust-preview.md) から始めてください。現行の操作・仕様、設計案を以下に分けています。

```text
docs/
  index.md       文書一覧（このページ）
  guides/        利用手順・運用・Agent作業指示
  reference/     CLI応答・モデル契約・出力項目の仕様
  development/   実装構成・開発・試験方針・配布・リリース計画（配布物には含めない）
  records/       実施時点の検証結果・検体の保守記録（配布物には含めない）
  design/        設計案（実装済みの範囲は各文書の冒頭に記載）
```

文書を追加するときは目的に合うフォルダへ置き、この一覧へリンクを追加します。機械向け契約は `contracts/`、配布スキル・プロンプトの原稿は `surface/`、実装ルールはルートの `AGENTS.md`（配布物には含めない）に置きます。

## 利用手順

| 文書 | 内容 |
|---|---|
| [導入と基本操作](guides/rust-preview.md) | Windows／Linux のソースビルド、スキル導入、Excelの往復操作 |
| [文書操作と対応範囲](guides/documents.md) | 形式別の制限、テキスト原本、再取込の影響確認 |
| [設計書を検索する](guides/document-search-manual.md) | 利用者が端末から検索する手順、結果の読み方、困ったとき |
| [採用済み文書の検索](guides/document-search.md) | 検索範囲、順位、ページ送り、一括検索 |
| [Office・PDFの構造解釈](guides/document-structure.md) | 表・図形・画像の読取、レビュー、captureへの接続 |
| [リポジトリ内の管理方針](guides/repository-layout.md) | 導入先の原本・共有データ・作業データの配置 |
| [進行管理ワークフロー](guides/semantic-workflow.md) | 設計書生成の開始、続行、修正、復旧 |
| [AI実行先との接続](guides/semantic-runners.md) | Claude Codeと外部プログラムの接続 |
| [正本管理](guides/registry.md) | 登録、変更、承認、廃止 |
| [カスタムAgentによる委任](guides/custom-agents.md) | ホスト別の配置と担当範囲 |
| [Agent作業指示](guides/AGENT_BRIEF.md) | workflowへ保存する自己完結した作業手順 |

## 仕様と個別コマンド

| 文書 | 内容 |
|---|---|
| [CLI応答仕様](reference/cli.md) | JSON応答、ページ送り、状態、エラー |
| [意味判断に絞った生成](reference/semantic-generation.md) | workflow内部の各段階を個別コマンドで実行 |
| [仕様モデル](reference/specifications.md) | 展開後のモデル、検証、採番 |
| [出力項目の方針](reference/semantic-output-policy.md) | 分類理由、関連付け、数量、原表保持 |

次のリファレンスは、正本から生成します。直接編集しません。

<!-- generated:reference-pages:start -->

| 文書 | 正本 |
| --- | --- |
| [Agent参照の契約](reference/agent-references.md) | `contracts/agent-reference-schema.json` |
| [実装の対応機能](reference/capabilities.md) | `crates/arp4-cli/src/lib.rs` の `capabilities()` |
| [CLI コマンド・引数一覧](reference/commands.md) | `crates/arp4-cli/src/cli.rs` と各コマンドの clap 定義 |
| [文書保存形式の契約](reference/document-contracts.md) | `contracts/document-schemas.json`・`contracts/document-search-schemas.json` |
| [原本を変更しない文書構造の契約](reference/document-structure-contract.md) | `contracts/document-structure-schema.json` |
| [エラーと診断のコード](reference/error-codes.md) | `crates/arp4-cli/src` のソースコード |
| [Excel 組み込み表示形式](reference/excel-number-formats.md) | `contracts/excel-number-formats.json` |
| [仕様モデル契約](reference/model-contract.md) | `contracts/specification-schema.json` |
| [意味抽出・レビュー返信契約](reference/semantic-contract.md) | `crates/arp4-cli/src/semantic_contract.rs` とモデルスキーマ |
| [スキルの案内とコマンドの対応](reference/skill-coverage.md) | `surface/skills`・`surface/agents`・`surface/shared` の本文と clap 定義 |
| [workflowの使用量と指摘の契約](reference/workflow-reports.md) | `contracts/workflow-reports.json` |

<!-- generated:reference-pages:end -->

機械向けの正本は [文書スキーマ](../contracts/document-schemas.json)、[仕様スキーマ](../contracts/specification-schema.json)、[Excel表示形式](../contracts/excel-number-formats.json) です。

## 仕組みと配布物の確認

- [役割と権限](design/agent-roles.md): CLI・スキル・カスタムAgentの分担、CLIが強制すること、人が判断する箇所。
- [変更履歴](../CHANGELOG.md): 版ごとの変更、段階、互換性の扱い。
- [セキュリティ](../SECURITY.md): 想定する脅威と防御、対象外、報告先。
- [配布ソースの確認と再検証](guides/audit-testing.md): 配布ソース、ハッシュ、再ビルド。

実装ルール（`AGENTS.md`）、テスト、CI は開発用リポジトリにあり、ソース配布物には含めません。

## 開発用の文書

ARP 自体を開発するための文書は `development/` に置き、ソース配布物には含めません。開発用リポジトリで参照してください。

- `development/requirements-and-design.md`（要件・仕様・設計の整理）: コードから整理した要件・仕様・設計と、確認された食い違い。
- `development/source-distribution.md`（ソース配布の構成）: 同梱範囲と除外範囲、梱包と検証。
- `development/rust-architecture.md`（Rust実装の構成）: モジュールの役割とデータの流れ。
- `development/development.md`（開発・配布手順）: ビルド、契約と原稿の更新、配布。
- `development/test-strategy.md`（検証方針）: 試験の層、自動試験と実機試験の役割。
- `development/evaluation.md`（スキルとカスタムAgentの評価）: モデルに同梱スキルを使わせる評価のケースと限界。
- `development/rust-release-plan.md`（リリース計画）: 正式公開の受入条件と今後の対象。
- `development/agent-cost-improvement-20260923.md`（Agent往復削減の測定）: 実装時点の測定と評価範囲。

## 検証記録

以下の結果は実施時点の記録です。現在のテスト件数・受入完了を示すものではありません。`records/` の記録は開発用リポジトリにあり、ソース配布物には含めません。

- `records/verification.md`（検証記録）: 日付別の実行結果と検証範囲。
- `records/specification-experiments.md`（実資料による検証）: 再現手順と記録。
- [コンテキスト配送の検証](guides/context-delivery-validation.md): Agentへの資料配送量と比較手順。
- `records/measurement-summary.md`（計測と改善の要約）: 速度・メモリ・保存形式・検索・構造推定の計測と、採用した変更の要約。個別の記録は `records/development/` にあります。
- `records/skill-evaluation-20261210.md`（スキルの評価結果）: 弱いモデルに同梱スキルを使わせた10ケースの結果。

## 設計案

設計案のサンプルはCLIの入力契約ではありません。実装済みの範囲は各文書の冒頭と利用ガイドを確認してください。

- [表・図・画像の文書表現案](design/visual-document-model.md): 実装済みの構造解釈と、残る拡張案。
- [文書記録の保存形式の縮小](design/record-format-size.md): extraction.json と layout.yml の内訳と、段階的に小さくする案。
- [表の区分を本文の木のノードにする](design/table-categories.md): 縦に結合した区分を、範囲の記録を子に持つノードとして本文に置く案。
