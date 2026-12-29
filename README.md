# ARP4

ARP4 は、文書の内容を確認・更新するためのコマンドラインツールです。Excel・Word・PowerPoint・PDF・HTML を取り込み、変更箇所の確認、レビュー、元と同じ形式への書き戻しができます。また、原文を根拠に要件や仕様を作成・更新できます。UTF-8 の TXT・Markdown・CSV・TSV も取り込めますが、これらの本文編集と書き戻しには対応していません。

この配布物は `1.0.0-alpha.1` のソースコードです。Windows または Linux でビルドして使います。文書形式ごとに扱える内容と操作は異なります。詳しくは [文書操作](docs/guides/documents.md) を参照してください。Excel の指定範囲を画像にして確認する機能には、Windows とデスクトップ版 Excel が必要です。

## はじめる

ソース ZIP を展開するか、指定された Git のタグまたはコミットを取得します。Rust と OS に必要なビルドツールを用意し、ソースコードの最上位フォルダーで次を実行します。

```text
cargo install --path crates/arp4-cli --locked
arp4 doctor
arp4 skills install --root <project>
arp4 documents init --root <project>
```

`<project>` は、文書を管理するプロジェクトのパスに置き換えます。`skills install` は、標準では Codex・Claude Code・GitHub Copilot 向けのスキルをまとめて導入します。いずれか一つだけ導入する場合は、`--agent codex`、`--agent claude`、`--agent github` のいずれかを付けます。導入するスキルは、資料を探す・読む・比べる・取り込む `arp4`、資料を直して原本へ反映する `arp4-edit`、要件・仕様のworkflowを進める `arp4-spec` の3つで、エージェントが依頼に合うものを読み込みます。担当へ委任する作業（構造解釈の整理、要件・仕様の抽出）を行うプロジェクトだけ、`--custom-agents structure`・`--custom-agents spec` でカスタム Agent を加えます。スキルが示すコマンドは標準では PowerShell と bash の両方の形で、エージェントが一方のシェルしか使わない場合は `--shell powershell` か `--shell bash` でその形だけにできます。

新しい版に更新したときは、実行ファイルを置き換えてから `arp4 upgrade --root <project>` で変わる内容を確認し、`arp4 upgrade --root <project> --apply` で反映します。スキルとカスタム Agent は実行ファイルに含まれているので、`.claude/` や `.github/` などのフォルダーをコピーして更新しないでください。コピーでは、新しい版でなくなったファイルが残ります。

AI エージェントに導入を任せる場合は、[セットアップ手順](docs/guides/install.md) を渡してください。必要なツールや PATH の設定、更新方法もそこに記載しています。導入後の使い方は [基本操作ガイド](docs/guides/rust-preview.md) を参照してください。

ソース ZIP には、ビルドと利用に必要なファイルと、利用・設計の文書、スキルの評価が入っています。テストと検体、開発用のスクリプト、CI、開発と検証の記録は開発用リポジトリにあり、ソース ZIP には含めません。同梱ファイルとその SHA-256 値は `SHA256SUMS`、梱包時のコミットと未コミットの変更の有無は `SOURCE.txt` で確認できます。

## やりたいことから探す

| 目的 | 文書 |
|---|---|
| 元の文書と ARP の管理データをどこに置くか決める | [導入先リポジトリのフォルダ管理](docs/guides/repository-layout.md) |
| 文書を取り込み、変更を確認する | [文書操作](docs/guides/documents.md) |
| Excel の表や図を原本と照合して整理する | [構造解釈](docs/guides/document-structure.md) |
| 要件・仕様を作成・レビューし、中断した作業を再開する | [進行管理ワークフロー](docs/guides/semantic-workflow.md) |
| AI 実行先を設定する | [AI 実行先との接続](docs/guides/semantic-runners.md) |
| カスタム Agent に作業を任せる | [カスタム Agent による委任](docs/guides/custom-agents.md) |
| 要件・仕様を更新し続ける | [正本管理](docs/guides/registry.md) |
| CLI のコマンドと応答を確認する | [コマンド一覧](docs/reference/commands.md)・[CLI 応答仕様](docs/reference/cli.md) |
| 対応機能を確認する | [機能一覧](docs/reference/capabilities.md) |
| 誰がいつ文書を変更したかを確かめる | [操作ログ](docs/guides/repository-layout.md#操作ログ) |

## 仕組みと確かさを確認する

| 目的 | 文書 |
|---|---|
| 版ごとの変更と、互換性の扱いを知る | [変更履歴](CHANGELOG.md) |
| 想定している脅威と防御、できないことを知る | [セキュリティ](SECURITY.md) |
| 要件・仕様・設計の全体と、既知の課題を読む | 要件・仕様・設計の整理（`docs/development/requirements-and-design.md`、開発用リポジトリ） |
| CLI・スキル・カスタム Agent の役割分担と、人が判断する箇所を知る | [役割と権限](docs/design/agent-roles.md) |
| 何をどう試験しているかを知る | 検証方針（`docs/development/test-strategy.md`）・スキルと Agent の評価（`docs/development/evaluation.md`）（開発用リポジトリ） |
| 配布物を検証し、ソースからビルドする | [配布ソースの確認と再検証](docs/guides/audit-testing.md) |
| すべての文書の一覧 | [ドキュメント一覧](docs/index.md) |
