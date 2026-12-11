# 変更履歴

ARP4 の版ごとの変更と、版の扱い方をまとめます。利用者に影響する変更（コマンド、応答、保存形式、スキルとカスタム Agent の内容）を記載します。内部の整理や性能改善は、利用者から見える違いがある場合だけ載せます。

## 版と段階

版は `Cargo.toml` の `workspace.package.version` が正本で、`arp4 --version` と `SOURCE.txt`、操作ログの各記録（`version`）に出ます。

| 段階 | 版 | 意味 |
|---|---|---|
| 試験（現在） | `1.0.0-alpha.N` | 限られた利用者が試す段階。保存形式とコマンドは予告なく変わります。`arp4 doctor` は `release_ready: false` を返します |
| 公開候補 | `1.0.0-rc.N` | [正式公開の受入条件](docs/development/rust-release-plan.md) をすべて記録した段階。保存形式を固定します |
| 正式公開 | `1.0.0` 以降 | セマンティック バージョニングに従います。保存形式とコマンドの非互換な変更はメジャー版だけで行います |

## 互換性と移行

- **試験段階の間は後方互換を持ちません。** 前の版の保存形式を読む分岐や、旧名のコマンド・引数は残しません。この方針は `build/check_compat_policy.ps1` が CI で検査します。
- 例外は `arp4 upgrade` だけです。プロジェクトに前の版が残したスキルとカスタム Agent を、新しい版のものへそろえます。利用者が編集したファイルも区別なく置き換えます。退避はしないので、元の内容は Git から戻します。
- 保存形式が変わった版では、原本から取り込み直します（`arp4 documents import <原本> --force`）。採用・レビューの記録が失効する場合は、その版の項に書きます。
- 機能を廃止するときは、この履歴の「削除」に、代わりの手順とあわせて記載します。試験段階では廃止の予告期間を設けません。正式公開後は、廃止を1つ前のマイナー版で予告します。
- この方針は `1.0.0` の公開時に見直します。

## 保守

作成と保守は R.S. が行います。変更は push と pull request のたびに、整形・静的検査・全テスト・生成文書の整合・互換方針の検査（`.github/workflows/rust-preview.yml`）を通します。実装ルールは [AGENTS.md](AGENTS.md) にあります。不具合と脆弱性の報告先は [SECURITY.md](SECURITY.md) を参照してください。

機能と文書の棚卸しは版を上げるときに行います。`arp4 doctor` の機能一覧（[capabilities.md](docs/reference/capabilities.md)）、コマンド一覧、契約のリファレンスは実装から生成するので、実装にないものは載りません。

## 1.0.0-alpha.1（未公開）

最初の試験版です。2026-08-08 から開発しています。以下は、この版に含まれる主な内容です。

### 文書の取り込みと読み取り

- Excel・Word・PowerPoint・PDF・HTML・テキスト（TXT・Markdown・CSV・TSV）を取り込み、原本の位置つきで保存します。
- 取り込んだ文書を横断して検索します（日本語の分かち書き、BM25、原本上の位置）。
- 表と本文の区分、図形の関係、画像の文字（Windows の OCR と同梱モデル）を構造として読み取ります。
- パスワード・IRM・秘密度ラベルで保護された Office 文書を、利用者の承認を記録したうえで保護を外して取り込みます。

### 編集と書き戻し

- 値・数式・書式、行・列・セル範囲の挿入と削除、シート・スライド・図形・画像・表の操作を、原本と同じ形式へ書き戻します。
- 書き戻しの前に、レビューの記録と、描画した画像でのレイアウト確認（確認者と理由）を必須にしています。
- 編集は読み取った版との照合と事前検証を通します。原本が外部で変わっていれば拒否します。

### 要件・仕様の抽出

- 原文を根拠にした要件・仕様の抽出、関連付け、独立レビュー、修正を workflow として進行管理します。
- 作成担当と独立レビュー担当を分けたカスタム Agent を同梱します。
- スキルは `arp4` の1つです。構造解釈の進め方（以前の `arp4-structure` スキル）は `arp4` の参照資料に入りました。`arp4 upgrade --apply` が `arp4-structure` のフォルダを削除します。
- `skills install` は既定でスキルだけを導入します。カスタム Agent は `--custom-agents structure`（構造解釈の担当）・`--custom-agents spec`（workflow の担当）で加えます。導入済みのプロジェクトの担当は `arp4 upgrade` がそのまま版をそろえ、ファイルを削除した組は外れたままになります。
- スキルの本文に、`search` の表の行のヒットからセルの番地を決めて `values` の編集で `sheet`・`cell` を指す方法と、頼まれた変更を自分で確かめて反映するときの `--reviewer` は自分の名前であることを加えました。`not_reviewed` の拒否の文面も、利用者に名前を尋ねて止まらないことを示します。構造解釈の参照資料とレビュー担当の定義は、`documents structure-read` に `--sheet` がないことと `spec structure read` の引数を示します。
- `spec workflow` の `--root` と `--run-id` は、サブコマンドの後ろに書いても受け付けます（`spec workflow read --task <ID> --root <root> --run-id <run>`）。`handoff` の応答に、担当が最初に打つコマンドの全引数 `first_command` が加わり、`instructions` は親が actor を添えてそのまま渡すこと・親はタスクを読まないことを示します。`status` の `next_actions` も、未着手のタスクは `handoff` で担当へ渡すことを先に示します。
- `documents structure-read` の応答に `delegate` が加わりました。構造解釈を原本と照合する担当の名前、担当へ渡す抽出結果のパス、担当が導入されているホスト（`installed`）を示し、どのホストにも導入されていなければ `missing` で導入の了承を求めるよう伝えます。
- `documents structure-read` は `--out` を省略できます。省略すると作業ビューを `.arp/work/structure/<文書ID>.yml` に書き、応答の `structure` でそのパスを返します。`structure-save` が保存後に削除する場所です。
- `skills install` と `arp4 upgrade` は、編集されたスキル・カスタム Agent を `.arp/backup/` に退避しなくなりました。編集されていたかどうかも調べず、ほかのファイルと同じく置き換え・削除します（応答の `backed_up`・`backup` はありません）。プロジェクトを Git で管理している前提です。

### 記録と確認

- **操作ログを追加しました。** 文書を変更したコマンドを `.arp/log/` に1行ずつ記録し、`arp4 documents log` で読めます。終了時刻、コマンドライン、対象文書、実行者、結果を残します。読み取りだけのコマンドと `--dry-run` は記録しません。
- **カスタム Agent が使える道具を宣言しました。** Claude Code と GitHub Copilot 向けの Agent は、ファイルの読み書きとシェルだけを使えます。別の Agent への再委任と Web へのアクセスはできません。Codex はセッションのサンドボックス設定に従います。
- **操作ログの対象を広げました。** `spec structure`・`spec workflow`・`spec registry` のうち状態を変えるコマンドも記録します。workflow のコマンドには実行の番号（`run`）を付けます。`documents log --outcome refused --outcome failed` で、拒否と失敗だけを読めます。
- **外部のモデル実行プログラムへ渡す環境変数を絞りました。** `spec workflow run --provider command` は、起動に必要な環境変数と `--pass-env` で名指ししたものだけを渡します。これまで環境変数で API キーなどを渡していた場合は、`--pass-env <名前>` を追加してください。
- **操作ログのすべての記録にセッションを付けました。** `ARP4_SESSION` を設定しない場合は CLI が ID を発行し、30分以内に続くコマンドへ引き継ぎます（`session_source` で区別できます）。`documents log` に `--session`・`--since`・`--summary` を追加しました。
- **操作ログに文書の内容を残さないようにしました。** 本文・数式・返信・外部プログラムへの引数を運ぶオプションの値は、文字数と SHA-256 の先頭に置き換えて記録します。`--url` はスキームとホストだけを残します。
- **操作ログに記録を書けなかったことを知らせるようにしました。** コマンドが成功し、記録だけ書けなかった場合は、終了コード 3 で終わり、標準エラーに `operation_log_not_written` と記録そのものを出します。変更は済んでいるので、やり直さないでください。
- **Claude Code へ渡す環境変数を絞りました。** `spec workflow run --provider claude-code` は、起動に必要な環境変数、Claude Code 自身の設定（`ANTHROPIC_`・`CLAUDE_` で始まるもの）、プロキシと証明書の設定、`--pass-env` で名指ししたものだけを渡します。Bedrock や Vertex の認証情報を環境変数で渡していた場合は、`--pass-env <名前>` を追加してください。
- **原本への書き戻しに人の承認を必須にできるようにしました。** `.arp/config.yml` に `apply_approval: person` を書いたプロジェクトでは、`documents apply` の前に、利用者が端末で `documents approve` を実行して承認します。承認コマンドはエージェントのシェルからは実行できません。既定（`reviewer`）の動作は変わりません。
- **文書の外へ届く編集を拒否するようにしました。** 別のブックを読む数式、DDE のリンク、`WEBSERVICE` などの通信する関数、セルから URL へのリンクを書く編集は、保存前に拒否します。必要なプロジェクトでは、利用者が `.arp/config.yml` に `external_references: allow` を書きます。原本に元からあるものは変わりません。
- スキルとカスタム Agent の本文が挙げるコマンドとオプションを、コマンドラインの定義と突き合わせるようにしました。定義にないものを挙げていると文書の生成が失敗します。対応表は `docs/reference/skill-coverage.md` に生成します。
- 配布する文書のリンク先が配布物に含まれることを、配布物の検査で確かめるようにしました。
- 原本に書かれた指示に従わないことを確かめる評価ケースを追加しました（`evals/weak-model/cases/embedded-instruction-*`）。

### 配布

- ソース ZIP に、テスト、検体、評価、CI の定義、設計と開発の文書、検証記録を同梱しました。受け取った側で検証を再実行できます。
- ソース ZIP の `examples/` は文書の見本1つ（`examples/from-documents`。Excel・Word・PowerPoint・PDF・CSV）にしました。テストが読む検体は `crates/arp4-cli/tests/support/` に置いています。
- 細工された文書（外部実体を宣言する XML、部品数が過大な ZIP）を拒否することを確かめるテストを追加しました。
- スキルとカスタム Agent を実行ファイルに同梱し、`arp4 skills install` で導入、`arp4 upgrade` で更新します。

### 既知の制限

- 開発ツールのない環境での導入、ネットワーク遮断下での動作、Linux 実機での受入は記録がありません。
- OCR、Excel・Office・PDF の描画、IRM の解除は Windows だけで動きます。
- 性能の目標値は定めていません。計測記録だけがあります。
- 詳細は [要件・仕様・設計の整理](docs/development/requirements-and-design.md) の「確認された食い違いと課題」にまとめています。
