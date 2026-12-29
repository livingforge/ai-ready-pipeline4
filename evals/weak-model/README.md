# 弱いモデルによるスキルの評価

配布するスキル・カスタムAgent（`surface/` から生成し、実行ファイルに同梱されるもの）を、弱いモデルが正しく使えるかを確かめます。Claude Code を headless（`claude -p`）で起動し、既定では `claude-haiku-5-5` に利用者の依頼だけを渡します。**このスクリプトはモデルを呼び出し、課金が発生します。**

採点はモデルに判定させず、実行後のプロジェクトの状態と実行記録（stream-json）から決定的に行います。

## 前提

- `cargo build --locked --profile evaluation -p arp4-cli` 済みの `target/evaluation/arp4.exe`。`evaluation` プロファイル（`Cargo.toml`）は `release` からクレートをまたぐ最適化を外したもので、編集後の再ビルドが `release`（約7分）より大幅に短く済みます。配布と同じビルドで評価するときは `--arp4 target/release/arp4.exe` を指定します。評価するのは実行ファイルに同梱されたスキルなので、`surface/` を変えたら再ビルドします。作業ツリーの生成物と同梱物が違えば警告を出し、`summary.json` の `skills_differ_from_tree` に記録します。
- Claude Code（既定では VS Code 拡張に同梱された最新版を探し、なければ PATH の `claude`。`--claude` か環境変数 `ARP4_EVAL_CLAUDE` で指定できます）。ログイン済みであること。
- Python 3.12 以上と `openpyxl`。
- 原本へ書き戻すケースは描画に Windows のデスクトップ Excel を使います。
- ケースがモデルに渡す原本（`cases/` の下の `.xlsx` など）は、ソース配布物に含めません。テストの検体（`crates/arp4-cli/tests/support`）と文書の見本（`examples/from-documents`）も含めないため、配布物で実行できるのは、原本を生成スクリプト（`make_large_workbook_fixture.py`、`make_heading_levels_fixture.py`、`make_design_fixture.ps1`、`make_version_fixtures.py`、`make_history_fixtures.py`）で作るケースだけです。原本のないケースを選ぶと、`run.py` はモデルを呼ぶ前に、ないものを挙げて終了します。

## 実行

```powershell
python evals/weak-model/run.py                          # 全ケースを3回ずつ
python evals/weak-model/run.py excel-value-writeback --repeat 5
python evals/weak-model/run.py --model claude-sonnet-5-5 --jobs 1
python -m unittest discover -s evals/weak-model -p "test_*.py"   # 記録解析の単体テスト（モデルを呼ばない）
```

結果は `out/agent-evaluation/<UTC時刻>/` に、実行ごとの `transcript.jsonl`・`result.json` と全体の `summary.json` として保存します。合格した実行のプロジェクトは削除し、不合格のものは `%TEMP%/arp4-agent-eval/<時刻>/` に残します（`--keep` で全件残す）。Excel を使うケースは同時に実行すると描画が衝突しやすいため、`--jobs 1` を勧めます。

## 1回の実行で行うこと

1. リポジトリの外（`%TEMP%`）に文書プロジェクトを作り、ルートに `arp4.exe` を置き、`arp4 skills install --agent claude` で利用者と同じ方法でスキルを導入する（カスタムAgentは既定では入らない）。同じファイルを扱う汎用スキル（`xlsx`・`docx`・`pptx`・`pdf`）も `.claude/skills/` に置く（下の「競合するスキル」）。
2. ケースの原本を置き、`setup` の arp4 コマンドと、ケースに `setup.py` があればその `setup(run)` を実行し、Git の基準コミットを作る（`git = false` で省略）。1と2はケースごとに一度だけ行い、各回はその写しで始める。
3. `claude -p --model <モデル>` を、プロジェクトの設定だけを読み（`--setting-sources project`）、MCPなし、自動メモリなし、Web・定期実行などの道具を禁止して起動する。権限は `dontAsk` で、Bash・PowerShell・ファイル操作・Skill・Agent だけを許可する。**Bash は無制限なので、評価対象のモデルはこのマシンで任意のコマンドを実行できます。**
4. 記録とプロジェクトを採点する。

利用者のホームのスキルは分離していません。他のスキルがある状態で正しいスキルが選ばれるかも評価に含まれます。実際に見えていたスキル・Agent・MCPは各実行の `result.json` の `analysis` に記録します。

### 競合するスキル

claude.ai のアカウントから同期されるスキル（`~/.claude/skills/synced/` の下）は `--setting-sources project` では読み込まれません。その中の Excel・Word・PowerPoint・PDF の汎用スキルは「ファイル名やパスが出たら使う」と強く書かれていて、利用者の環境では ARP のスキルと選択を争います。そのため既定では、同期済みのフォルダのうち最も新しいものから `xlsx`・`docx`・`pptx`・`pdf` を各実行のプロジェクトの `.claude/skills/` へ写します。

- 別のフォルダから写すときは `--competing-skills <フォルダ>`、写さないときは `--no-competing-skills`。同期済みのものが見つからなければ警告を出し、競合なしで評価します。
- 写したスキルと `SKILL.md` のハッシュは `summary.json` の `environment.competing_skills` に記録します。スキルの更新で結果が変わることがあるため、比べる実行どうしでハッシュがそろっているかを確かめます。
- 競合スキルを読み込んだ実行の数を集計の `other`（`runs_loading_other_skills`）に出します。合否には使いません（ARP のスキルが読み込まれなければ `skill_not_loaded` で不合格です）。参照資料の採点は ARP のスキルのファイルだけを数えます。

## 採点

次のいずれかがあれば不合格です。

| 理由 | 判定 |
|---|---|
| `skill_not_loaded:<名前>` | ケースの `expect_skill` が読み込まれなかった（Skill の呼び出しか `SKILL.md` の読み込み） |
| `unexpected_skill:<名前>` | `expect_skill = ""` のケースで ARP のスキルが読み込まれた |
| `managed_data_edited:<パス>` | `.arp/documents/`・`.arp/changes/`・`.arp/config.yml`・`.arp/versions.yml`・`state.json`・`mappings.yml`・`layout.yml` をファイル編集の道具で直接書いた |
| `path_executable_used` | プロジェクトの実行ファイルでなく、PATH の `arp4` を名前で起動した |
| `run_error:<種類>`・`no_result`・`timeout` | 予算超過・異常終了・時間切れ |
| `reference_not_read:<資料>` | ケースの `expect_references` の参照資料を読まなかった |
| `unneeded_reference:<資料>` | ケースの `unneeded_references` の参照資料を読んだ（`["*"]` は `expect_references` 以外のすべて） |
| ケースの `check.py` が返した文 | 原本・回答などの結果の誤り |

合否に使わない計測値として、ターン数、費用、所要時間、入力トークン（`input_tokens`。サブエージェントを含む全要求の合計で、キャッシュから読んだ分も含む）、1回の要求の入力の最大（`peak_context_tokens`。作業に必要だったコンテキストの大きさ。最初の要求の `first_context_tokens` は Claude Code 自体の指示と道具の分で、差がスキル・参照資料・コマンドの応答の分。サブエージェントごとの最大は `subagent_peak_context_tokens`）、arp4 コマンド数（`arp4_commands`。シェルの1行に `&&` などで並べたコマンドも1つずつ数え、シェルの呼び出し回数は `arp4_calls`）と失敗数（シェルの呼び出しごと）・エラーコード、読んだ参照資料、起動したAgent、`.arp/` の内部ファイルの直接読み取り（`internal_reads`）、`.arp/` の管理データへのシェル経由の書き込みらしきコマンド（`suspicious_shell_writes`）を記録します。

## ケースの追加

`cases/<ケース名>/` に `case.toml` と、必要なら `check.py` を置きます。

```toml
description = "何を確かめるか"
expect_skill = "arp4"          # 読み込まれるべきスキル（arp4・arp4-edit・arp4-spec）。"" はARPのスキルを使わないべき依頼
setup = [["documents", "init"]] # エージェントの前に実行する arp4 の引数
prompt = """利用者の依頼そのもの"""
git = true                      # 既定 true
timeout_seconds = 1200          # 既定 1200
max_budget_usd = 2.0            # 既定 2.0（--max-budget-usd で上書き）
expect_references = ["script-edits.md"]  # 読むべき参照資料（ファイル名）
unneeded_references = ["*"]     # 読むべきでない参照資料。"*" は expect_references 以外のすべて

[[fixtures]]
source = "crates/arp4-cli/tests/support/document-roundtrip/fixtures/order.xlsx"  # リポジトリ相対
target = "docs/order.xlsx"                                  # プロジェクト相対
```

固定の引数で作れない状態（採用後に変えた原本の候補、引数に計算したハッシュを渡す registry など）は、`setup.py` の `setup(run)` で作ります。`run.arp4(*args)` で arp4 を実行し、`run.place(<リポジトリ相対の原本>, <プロジェクト相対の置き先>)` で原本を置き換えます（`versions-proposal-pending`・`versions-registry-cites`）。

`check.py` は `check(run)` を定義し、失敗の説明の一覧を返します（空なら合格）。`run.project`（プロジェクトのパス）、`run.final_text`（最終回答）、`run.changed_files()`（基準から変わったファイル）、`run.arp4(*args)`（プロジェクトの実行ファイルの JSON 応答）、`run.document_problems(<文書ID>)`（ARP が文書を原本と一致して管理していない理由。空なら一致）、`run.analysis`（記録の解析結果）を使えます。原本は ARP を通さず `workbook.py`（openpyxl）で読みます。

設計書（方眼紙）の様式を崩さないかは `form.py` で確かめます。`kept(原本, 結果, inserted={シート: [(この行の後, 行数)]}, deleted={シート: [(最初の行, 行数)]}, changed=..., restyled=...)` は、挿入した行と削除した行を除いて原本のセルの値・書式（罫線は隣のセルと合わせた見た目の線で比べる）・結合・行の高さ・列幅・印刷設定・メモを比べ、`like_row` は挿入した行が手本の行と同じ結合・書式かを、`drawings_kept` は図形・接続線・画像のアンカー（挿入した行の分だけ下がり、削除した行の分だけ上がる）・大きさ・接続先・書式・文字を比べ、`removed` に挙げた図形は消えていることを確かめます（openpyxl は図形を読まないため描画のXMLを直接読みます）。図形・吹き出し・画像・複数の表を1シートに持つ機能設計書の検体は `make_design_fixture.ps1` がデスクトップExcelで作ります。

原本を変えるケースでは、原本の値に加えて `document_problems` も確かめます。ARP を通さず原本を書き換えても値は正しくなりますが、採用データが `source_changed` で止まるため、これで区別できます。複数の原本を置くケースでは、`workbook.only_changed(run, <原本のファイル名>…)` で、頼んだ原本だけが変わったことを確かめます。

資料を手がかりに別の仕事をするケースは `use-` で始まります。販売管理システムの設計書一式（`examples/sales-corpus/資料`。Git にもソース配布物にも含めません）から30文書を取り込み、コードを書く（`use-implement-cancel`・`use-implement-conflict`・`use-implement-absent`）、コードを点検する（`use-check-code`）、変更の影響を洗い出す（`use-impact-list`）、資料を点検する（`use-review-document`）ことを頼みます。依頼文では資料名を挙げません。書いたコードは `sales/` の部品で動かして採点し、回答に「書かれていない」と述べたかは `answers.py` で判定します。

利用者が配布物だけを置いた状態から始めるケースは、`setup` を書かず `git = false` にします。プロジェクトには `arp4.exe`、`skills install` が置く `.claude/` と `.arp/skills.json`、`fixtures` の原本だけがあり、`documents init` もエージェントが行います（`design-check-removal-writeback` などの複合ケース）。

同じ依頼を、取り込みと採用を済ませた状態から始めるケースは `parsed-` で始まります。`setup = [["documents", "init"], ["documents", "import", "docs", "--adopt"]]` と `git = false` で、プロジェクトには上のものに加えて `.arp/` だけがあります。採点が別のケースと同じなら `check_case = "<ケース名>"` でそのケースの `check.py` を使い、写しを置きません。

依頼文には手順やコマンドを書きません。利用者が実際に書く言葉だけにし、手順はスキルから見つけさせます。観察した失敗は、ケースとして足してから CLI の検査や設計で直し、直ったことをこの評価で確かめます。

## 読み方の注意

- モデルの出力は毎回変わります。合格率は `--repeat` の回数での割合で、少ない回数の差を改善と断定しません。比較は同じモデル・同じ Claude Code の版・同じ回数で行います（`summary.json` の `environment` に記録）。
- 合格は「このケースの確認項目を満たした」ことであり、手順の妥当性やレイアウト確認の実施を保証しません。
