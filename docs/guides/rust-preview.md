# ソースからの導入と基本操作

Windows／Linux でソースをビルドして使う試験版です。Rust と OS のビルドツールを準備し、ソース ZIP の展開先または固定版のチェックアウトで実行します。前提環境・Agent 経由の導入・更新の手順は [導入手順](install.md) を参照してください。

```text
cargo install --path crates/arp4-cli --locked
arp4 --version
arp4 doctor
arp4 skills install --root <project> --agent github
arp4 documents init --root <project>
```

`<project>` を対象プロジェクトのパスに置き換えます。通常操作のために Python や PowerShell 7 は不要です。履歴管理と `documents diff <文書ID>` には Git を使います。Excel の画面描画は Windows とデスクトップ Excel が必要です。

カスタム Agent はソース内の `surface/skills/` の各スキルの `body.md` を直接読み込めます。モデルの自動実行には [AI実行先との接続](semantic-runners.md) を別途設定します。

`skills install` は対象フォルダーがなければ親フォルダーも含めて作成します。対象パスがファイルの場合や、必要な書き込み権限がない場合はエラーになります。
`--agent` は `all`（既定）、`claude`、`github`、`codex`、`none` を選べます。
`none` はホストを加えません。スキルのないプロジェクトには何も書き込みません。導入済みのホストがあれば、ほかの指定と同じくそのファイルを実行ファイルの版（と `--shell` の形）にそろえます。
スキル導入は文書管理を初期化しないため、Excelの取り込み前に `documents init` も実行してください。

## Excelの取り込みから書き戻し

取り込みをAIに委任する場合、利用者は原本またはフォルダと作業範囲を伝えます。AIはimport、候補の成形と検査、record、adoptを進め、実際に内容を確認した文書だけreviewを記録します。結果は取り込み件数、採用件数、未レビュー件数、確認が必要な文書の箇所と理由をまとめて報告します。原本でしか確認できない情報、曖昧な対応、失敗やblockersがあれば、該当文書について利用者の判断を求めます。採用はレビュー完了を意味しません。

成形もレビューも行わず、原本を取り込んで採用データ（`.arp/documents/<文書ID>/`）を作るだけなら、`arp4 documents import docs --adopt --root C:/my-project` で取り込みと採用を1回で行えます。record・adoptは不要で、文書は `adopted_as_extracted` 状態（抽出したまま採用済み、レビュー対象外）になります。採用済み文書に編集やレビュー記録がある場合は置き換えず、候補を残して `not_adopted` に理由を返すので、通常の手順で確認・record・adoptします。ただし、原本のバイト列も読み取りもレビューした内容と同じ候補（版の違う ARP で取り込み直しただけのものなど）は採用し、レビューを引き継いで `reviewed` のままにします。

以下では、原本を `C:/my-project/docs/基本設計.xlsx` に置き、任意の作業フォルダーで実行します。この節の JSON 取り出し例は PowerShell 用です。文書IDは `docs/` からの相対パス `基本設計.xlsx` です。Linux の Agent は JSON 応答の document_id を読み、同じ CLI 引数で操作します。

PowerShellは、CLIが返すUTF-8のJSONを既定ではシステムの文字コードで読み、日本語の文書IDが文字化けします。最初の行でUTF-8として読ませます。

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
arp4 documents init --root C:/my-project
arp4 skills install --root C:/my-project --agent github
$candidate = arp4 documents import docs/基本設計.xlsx --root C:/my-project | ConvertFrom-Json
arp4 documents check $candidate.document_id --proposal --root C:/my-project
arp4 documents diff $candidate.document_id --root C:/my-project
```

`$candidate.proposal` の `content/<シート名>.yml` をAgentまたは人が原本と照合して成形します。
本文の値は `elements` にあり、原本との対応は別の `layout.yml` に保存します。値は `documents values $candidate.document_id --proposal --input <要求ファイル>` で変え、本文YAML・`layout.yml`・`mappings.yml` は直接編集しません（要求の形は [CLI応答仕様](../reference/cli.md) の「値の編集」）。
行・列を追加または削除する場合は、`documents rows` / `documents columns` を使います。`mappings.yml` の構造操作、本文と `layout.yml` の位置対応を、1回の実行でまとめて書き込みます（仕様は [CLI応答仕様](../reference/cli.md) の「行・列の構造変更」）。

```powershell
# 課題一覧の最終行の後に1行追加する（先に --dry-run で位置と値の変換を確認する）
Set-Content -Encoding utf8 row.yml '- {B: "8", C: 2025/11/21, E: 仕様, F: 課題内容, J: 未着手}'
arp4 documents rows insert $candidate.document_id --proposal --sheet 課題一覧 --after last --id add-issue8 --reason 課題No.8を追加 --values row.yml --dry-run --root C:/my-project
arp4 documents rows insert $candidate.document_id --proposal --sheet 課題一覧 --after last --id add-issue8 --reason 課題No.8を追加 --values row.yml --root C:/my-project
```
PowerPointのスライドは `documents slides insert --from slide-1 --after slide-2 --id <操作ID>` で複製し、`documents slides delete --slide slide-3` で削除します。複製したスライドの本文は `content/<操作ID>.yml` に作られ、その文字も `documents values` で変えます（仕様は [CLI応答仕様](../reference/cli.md) の「スライドの追加・削除」）。記録した操作は `documents operations list` で確認し、`documents operations remove --id <操作ID>` で取り消せます。

機械生成した候補をLLMの成形済みとみなさず、実際に成形した後に作業のモデル・担当・プロンプトを記録してください。

```powershell
# 実際に成形した作業の情報を指定する
arp4 documents record $candidate.document_id --model <モデル名> --actor <担当> --prompt C:/my-project/prompt.txt --root C:/my-project
arp4 documents adopt $candidate.document_id --root C:/my-project
arp4 documents review $candidate.document_id --reviewer <確認担当> --root C:/my-project
```

`adopt` は候補を現在版へ移しますが、レビュー記録は作りません。原本のバイト列も読み取りもレビュー済みの内容と同じ候補（`import --force` で抽出し直したものなど）なら、レビューを引き継ぎます（応答の `review: kept`、状態は `reviewed`）。保存し直しただけの原本もバイト列が変わるので、差分を確認して記録・採用し、レビューし直します。変更していない候補をそのまま採用すると `adopted_as_extracted` です。編集して記録した候補は採用直後は `needs_review` で、内容を確認した担当者が `review` すると `reviewed` になります。`record`・`adopt`・`review` は文書IDの代わりにフォルダIDを渡すと配下の文書を、`--all` を付けると全文書をまとめて処理します。対象はその操作を待っている状態（recordは `needs_record`、adoptは `ready_to_adopt`、reviewは `needs_review`）の文書だけで、他の状態の文書は `skipped` に状態・blockersを付けて返します。1件が失敗しても他の文書は処理し、`failed` があれば終了コード2です。処理済みの文書は対象の状態から外れるので、同じコマンドの再実行で残りだけを処理します。

確認した内容だけを処理するには、先に `--dry-run --out <計画.json>` で対象と各文書のcontentハッシュを保存し、確認後に `--expect <計画.json>` を付けて実行します。計画にない文書は `not_planned`、計画後に内容が変わった文書は `changed_since_plan` として処理せず `skipped` に返します。

```powershell
# 資料フォルダ配下の候補のうち、recordを待つものを確認してから記録する
arp4 documents record 資料 --model <モデル名> --actor <担当> --prompt C:/my-project/prompt.txt --dry-run --out record-plan.json --root C:/my-project
arp4 documents record 資料 --model <モデル名> --actor <担当> --prompt C:/my-project/prompt.txt --expect record-plan.json --root C:/my-project
# 記録済みの全候補を採用する
arp4 documents adopt --all --dry-run --out adopt-plan.json --root C:/my-project
arp4 documents adopt --all --expect adopt-plan.json --root C:/my-project
```

同じ `--prompt` を全件に記録するため、全件で実際に同じ成形・確認を行った場合だけまとめて記録してください。

採用後の本文・管理情報は `.arp/documents/基本設計.xlsx/` に集約します。原本は `docs/基本設計.xlsx` を相対パスで参照し、コピーを保存しません。原本と `.arp/` の共有データをGitへコミットしてから `documents diff <文書ID>` でHEADと比較します。
本文の値を `documents values 基本設計.xlsx --input <要求ファイル>` で編集した後は、以下の順に確認します。

```powershell
arp4 documents check 基本設計.xlsx --root C:/my-project
arp4 documents diff 基本設計.xlsx --root C:/my-project
arp4 documents review 基本設計.xlsx --reviewer <レビュー担当> --root C:/my-project
arp4 documents export 基本設計.xlsx --root C:/my-project
arp4 documents export 基本設計.xlsx --out C:/my-project/.arp/cache/export/基本設計-更新.xlsx --root C:/my-project
```

exportの `--out` 省略時は反映計画だけを出力します。出力時は新しいExcelと `.report.json` を作成します。`--reviewer <担当>` を付けるとレビューを記録してから出力します。出力時は変更したシートの変更箇所（Word・PowerPoint・PDFはページ）をPNGに描画し、応答の `render.images` に画像のパスを返します（WindowsとデスクトップOfficeが必要。描画できなかった箇所は `render.failures`）。原本へ反映する場合は、その画像か出力を開いてレイアウトを確認し、`documents apply 基本設計.xlsx --reviewer <担当> --reason <確認した範囲・結果> --layout-reviewed --root C:/my-project` を使います。applyは確認を記録し、最新の出力を原本へ反映し、再抽出した候補をapplyによる成形として採用します。未確認ならapplyは拒否します。出力が原本と同じなら原本を書き換えず候補も作らず、`unchanged` を返します。
未レビュー・原本更新・未確定の対応・型違い・数式セルへの値上書き・書き戻し対象外の値（結合セルの左上以外の値、数式の計算結果）の編集・署名付きブック・既存出力の上書きを拒否します。
通常セル更新では元のZIP部品を保持し、数式がある場合はキャッシュを無効化して次回Excel起動時の再計算を指定します。
ARP自身は数式を計算しません。`=...` で始まる通常セルの文字列は文字列のまま出力します。

`documents status` で候補と正本の検証状態を確認できます。`--root` 省略時は親の `.arp/config.yml` を探索します。
importの相対パスはプロジェクト基準、prompt・outの相対パスは実行ディレクトリ基準です。

CLIは既定でAgent向けJSONを返します。成否・ページ送り・詳細取得は [CLI応答仕様](../reference/cli.md) を参照してください。

## 対応範囲

形式別の取り込み・編集・書き戻しの可否と制限は [文書操作](documents.md) を参照してください。

## スキルの更新とロック

スキルと参照ファイルをホスト別の場所へ導入します。Codexも選択できます。カスタムAgentは `--custom-agents structure`・`--custom-agents spec` を付けたときだけ導入し、導入済みの組は以後も版をそろえます。配置と委任の手順は [カスタムAgentによる委任](custom-agents.md) を参照してください。
`skills install` は指定したホストを加え、プロジェクトにすでにあるホストのファイルも含めて実行ファイルの版にそろえます。`arp4 upgrade` は、プロジェクトにあるホストだけを同じようにそろえます。`--apply` を付けるまでは変わる内容を返すだけで、何も書き換えません。どちらも対象は各ホストのスキル・Agentフォルダにある `arp4` で始まるものだけで、ホストの設定ファイルなどには触れません。

- 導入した版（同梱する全ファイルから求めた1つのハッシュ）を `.arp/skills.json` に記録します。ファイルごとの記録は持ちません。
- 新しい版にないファイルは削除し（空になったフォルダも削除）、応答の `removed` に示します。
- プロジェクトで編集されたファイルも、ほかのファイルと同じく置き換えるか削除します。編集されていたかどうかは調べず、退避もしません。プロジェクトをGitで管理している前提で、残したい編集は実行の前にコミットし、元の内容はGitから戻します。CRLFとLFの差だけのファイルは書き換えません。
- 以前の導入記録 `.arp/installed-skills.json` は削除します。
- スキルのファイルは実行ファイルの版と同じで、記録だけが違うとき（記録がない、以前の導入記録が残っているなど）は、記録だけを書き直し、応答に `record: true` を示します。このときは `skills_outdated` を付けません。

文書プロジェクトでの各コマンドは、プロジェクトのスキルが実行ファイルの版と違えば応答に `skills_outdated` を付けます。プロジェクトを作る `documents init` と最初の `documents import` も同じです。文書の問題ではなく、取り込み直してもスキルは変わりません。`arp4 upgrade` は実行ファイルの版にそろえるので、実行ファイルのほうが古ければスキルも古い版に戻ります。

同時に複数のスキル導入処理を実行できないよう、`.arp/skills.lock` をOSのファイルロックでロックします。文書の更新処理は `.arp/rust-documents.lock` を使います。
ロックは実行中のプロセスが持ち、プロセスが強制終了してもOSが解くので、ファイルが残っていても次の実行は止まりません。ロックファイルは削除しないでください（実行中に削除すると排他が効かなくなります）。Gitからは `.arp/.gitignore` で外します（[導入先リポジトリのフォルダ管理](repository-layout.md)）。
更新中の外部編集は避けてください。
通常の書き込み失敗では変更済みファイルを復元しますが、電源断に対する複数ファイルの一括更新は保証しません。

`doctor` は現在の実装範囲を表示します。Excel・OCRの環境検出はまだ行いません。
JSONの `release_ready: false` と未実装機能を確認できます。

## 次に読む文書

- [設計書生成の進行管理](semantic-workflow.md): 抽出・修正・独立レビュー・再開。
- [正本管理](registry.md): 要件・仕様の継続保守。
- [配布ソースの確認と再検証](audit-testing.md): ハッシュの照合、ZIPからのビルド。
- [文書一覧](../index.md): 仕様、設計案。
