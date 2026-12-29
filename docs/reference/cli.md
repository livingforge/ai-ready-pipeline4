# Agent向けCLI応答仕様

コマンド・引数・既定値の一覧はコードから生成する [CLIコマンド・引数一覧](commands.md) を参照してください。以下は応答の読み方と操作上の判断基準です。

`doctor.cli.response_version: 1` のCLIは、通常実行の標準出力に字下げなしのJSONを1行だけ返す。`spec workflow read` の読取資料だけは `.arp/config.yml` の `agent_read_format`（既定TOON）で返す。成功は終了コード0・`ok: true`、引数エラーや実行失敗は終了コード2・`ok: false`。エラーも標準出力に返し、標準エラーとの結合は不要。変更は済んだが操作ログ（`.arp/log/`）に書けなかったときは、`ok: true` の応答を標準出力に、`operation_log_not_written` のJSONを1行だけ標準エラーに返し、終了コードは3になる（変更をやり直さない）。拒否・失敗したコマンドを操作ログに書けなかったときは、終了コード2・`ok: false` のまま、標準エラーに同じJSONを返す（[記録を書けなかったとき](../guides/repository-layout.md#記録を書けなかったとき)）。`--help` と `--version` の明示要求はテキストを返す。

`ok` はコマンド自体の成否。文書の採用・書き戻し可否は `state`・`blockers`・`complete` を確認する。操作の提案や状態名は権限付与を意味しない。

## 引数の誤り

コマンドが受け付けない引数のうち、省いても結果が変わらないものだけは受け付けて実行し、応答の `ignored_options`（`option` と `reason` の配列）に示す。対象は、`doctor` の `--root`、`documents` 以外の `--include-hashes`、`--format json`（JSONを返すコマンドに限る。`spec workflow read` は除く）、ページ送りのない応答の `--limit`。`--offset` などそれ以外の誤りは `invalid_arguments` で拒否する。`--dry-run`・`--base`・`--expect`・`--proposal`・`--reason` のように、無視すると対象や安全確認、記録が変わる引数を黙って無視しないためである。

`invalid_arguments` の `error` には、`message` に加えて、解析が到達したサブコマンド（`command`）、そのコマンドが受け付けるオプション（`accepted`）、サブコマンドがあればその一覧（`subcommands`）を返す。受け付けない引数があればその名前を `argument` に返す。直し方が分かる誤り（`documents rows b.xlsx` のようにサブコマンドを省いた場合など）では、それを `hint` に返す。`-` で始まる値は、`--value1 -5` や `--text "- 箇条"` のようにそのまま指定できる。`-abc` や `--dry-run` のようにオプションの形をした値は、`--text=-abc` のように `=` で続けて書く。

範囲・大きさ・色・文字数など、オプションの値の誤りも `invalid_arguments` で、`message` にオプションと受け取る形・上限を示す（`--range` の `A:A`、`--row-height` の `500`、`--fill` の `red`、`--border` の `all:wavy`、変更する項目のない `documents format` など）。編集コマンドのセル範囲・セル・色は、`b5:f8`・`$B$5:$F$8`・`#ffc7ce` のように書いても同じ番地・色として受け取り、記録と応答では `B5:F8`・`FFC7CE` の形にそろえる。

プロジェクト内で実行した場合は、拒否した引数と無視した引数の回数を `.arp/cache/argument-errors.json` の `rejected`・`ignored` に「サブコマンド 引数」の形で数える。無視する対象を見直すときの材料であり、Agentの手順では読まない。プロジェクト外では何も書かない。

## 小さな応答と詳細取得

`spec workflow` は進行管理と外部実行の機械向けJSONを返す。`next` / `inspect --task <ID>` は概要、`read --task <ID>` は指示・原文・文脈・返信契約の一括閲覧。readは `--max-bytes`（4096〜48000、既定48000）以内の設定形式のUTF-8 bytesでページへ自動分割し、本文を省略しない。同じreadの `page.next_offset` を `--offset` に指定して続ける。個別確認だけ `--pointer <path>` で絞り込む。workflowでは `--full` を使用しない。`status: blocked`（予算切れ・実行失敗など）は `ok: false`・終了コード2。修正で解消できない指摘は停止せず、レビュー後に `status: needs_decision`（草稿を `draft/` に出力、正式exportは不可）で終わる。手順は [進行管理](../guides/semantic-workflow.md)、実行先との接続は [runner契約](../guides/semantic-runners.md) を参照。

| 操作 | 既定の結果 | 詳細の取得 |
| --- | --- | --- |
| doctor | 実装・応答仕様と、有無・一覧で表せる機能。文で説明する機能は名前だけを `described` に返す | `doctor <名前の一部>...` で名前にその語を含む機能を説明文ごと、`--full` で全件 |
| skills install / documents init | state・件数またはroot | 保存先を確認 |
| import（ファイル） | 変更時は文書ID・候補パスと、その原本に固有の抽出上の注意 `findings`（抽出していないシート・画像・ページなど。ある場合だけ。形式ごとに決まっている抽出範囲の説明は含めず、抽出結果と本文に残る）。開くのに保護の解除が要る原本（暗号化されたOffice文書・PDF）はエラー（`protected` と `unprotect` を参照）。バイナリ形式のOffice文書（`.xls` / `.doc` / `.ppt` など）とUTF-8以外のテキスト（`text_not_utf8`）もエラー（`convert` を参照）。`binary_originals: convert` で変換した場合は、変換後の文書IDで取り込み、`converted`（変換後の文書ID・元のIDの `from`・`format`・`macros`。変換後のファイルから保護を解除した場合は `unprotected` も）を返す。`.arp/config.yml` の `protected_originals: unprotect` で暗号化を解除した場合は `unprotected`（`protection` と、IRM・秘密度ラベルでは解除した `removed`）。同じSHA-256なら `state: unchanged` と `pending_proposal`（既存候補の有無）。`base`・`source_sha256`・`sheets` は、候補を示す応答では候補のもの。原本が手で移動した文書のものなら `original_moved`（`moved` と、記録を移す `next_actions`）、Excelの原本の変更で行・列の対応を決められず文書に編集・レビューなどがあれば `ambiguous_correspondence`（`--force` なら値で照合する）、編集・recordした候補を置き換えることになるなら `proposal_formed`（`work`）で拒否する。Excelを値で照合したときは `alignment`（`aligned`、または `not_aligned` と `reason`）。別の版と見られる文書があれば `version_candidates` と `detail`。`--adopt` で採用した場合は候補パスの代わりに `document` と `state: adopted_as_extracted`（レビューを引き継いだ場合は `state: reviewed`）、採用で変わった箇所を引用する正本の登録があれば `registry_entries` と `detail`、採用しなかった場合は `state: needs_record` と `not_adopted`（`edited` / `reviewed`。残っていた候補が編集・record済みなら `proposal_formed`）。以前のimportが残した候補も、誰も変更していなければ採用する。採用済み文書に編集やレビューが残っていれば、`--adopt` の有無によらず `detail` に理由、`next_actions` に差分の確認・record・adoptのコマンドを返す。行・列などの未反映の操作が残るExcelの文書は、原本が変わっているか `--force` を付けたとき、エラー `pending_operations`（`operations` と、取り消しから取り込みまでの `next_actions`）。採用に失敗した場合は `ok: false` で、エラーに段階と対象パスを含み、候補が残る（`documents adopt` か同じ `import --adopt` で採用できる） | 再抽出が必要なら `--force`。編集・recordした候補は `--force` でも保持する |
| import（フォルダ） | imported・pending_proposals・skipped・failed・missingの文書ID（1件以上ある一覧だけ。変更のなかったunchangedは `summary` の件数だけで、`--full` で一覧も返す。pending_proposalsは変更なしでも残っている候補。failedは理由付きで、使えない名前のファイル・フォルダも挙がる。1件でもあれば `ok: false` だが他の原本は取り込み済み）。開くのに保護の解除が要る原本は取り込まず、skippedに `protection`（`password` / `rights_management`）付きで挙げる。`protected_originals: unprotect` で暗号化を解除した原本は `unprotected`。バイナリ形式のOffice文書は取り込まずskippedに挙げ、`binary_originals: convert` で変換した原本は `converted`（変換後の文書IDで取り込む）。UTF-8以外のテキストも取り込まずskippedに挙げる（`convert` で変換する）。`--adopt` では採用した `adopted`（残っていた変更のない候補を含む）と、採用しなかった `not_adopted`（文書IDと `reason`。あれば `state` は `needs_record`、なければadoptのフォルダ指定と同じ）、採用した文書のうちレビューを引き継いだ `reviews_kept`、採用で変わった箇所を引用する正本の登録の `registry_entries`（登録のIDごとの文書ID）と `detail`（いずれもある場合だけ）。構造解釈のレビューのやり直しが要る文書は `structure_pending`（ある場合だけ）。採用に失敗した原本はfailedに入り、候補が残る。手で移動した原本は取り込まず `moved`（`from`・`to`。移すコマンドは `next_actions`）、別の版と見られる原本は `version_candidates` と `detail`（いずれもある場合だけ）。`.arp/config.yml` の `exclude` に該当する原本と、新しい版に置き換えた原本は飛ばしてどこにも挙げず、該当するのに取り込み済みの文書を `excluded` に返す（ある場合だけ）。取り込んだ原本に固有の抽出上の注意は `findings` に `document_id` 付きで返す（ある場合だけ）。`summary` は各一覧の件数（0件を含む）で、応答が大きく一覧が `omitted_fields` に省かれても残る | 各候補のcontentと対応表。再抽出が必要なら `--force`。`excluded` は `remove` で記録を削除する。一覧が省略された場合はsummaryとstatusで確認 |
| protected | importが取り込まない保護された原本の `items`（文書ID・`format`・`protection`・解除方法の `removal`: `password` / `office` / `manual`）。何も変更しない | `password` と `office` は利用者の承認を得て `unprotect`。`manual` はARPの外で保護を解除したコピーに置き換える |
| unprotect | 暗号化を解除して上書きした原本の `unprotected`（文書ID・`protection`・`removed`）、ARPでは解除できない `not_removable`（PDF）、解除できなかった `failed`（理由付き。1件でもあれば `ok: false`、原本はそのまま）、`approved_by`。ファイル指定で解除できなければエラー | 利用者が承認した原本だけに実行する。パスワードは `--password-stdin`。解除後に `import` |
| convert | 変換して置き換えた原本の `converted`（バイナリ形式のOffice文書は変換後の文書ID・元のIDの `from`・`format`・マクロの有無 `macros`・変換後のファイルからIRM・秘密度ラベルを解除した場合の `unprotected`（`protection` と `removed`）、UTF-8以外のテキストは文書ID・`format`・読んだ文字コード `encoding`・BOMを付けたか `bom`・ASCII以外を含む先頭3行 `sample`）、変換できなかった `failed`（理由付き。文字コードを決められなければ `code` と、`encoding_ambiguous` では候補 `candidates`（`encoding` と `sample`）。1件でもあれば `ok: false`、原本はそのまま）、`approved_by`。ファイル指定で変換できなければエラー（同じ `code`・`candidates` を返す） | 利用者が承認した原本だけに実行する。Office文書はWindowsとデスクトップ版Officeが必要。元のファイルは残らない。変換後のファイルがIRM・秘密度ラベルで暗号化されて `stage: check` で失敗したら、利用者が保護の解除も承認した場合に限り `--unprotect` を付ける。`encoding_ambiguous` は利用者が選んだ候補を `--encoding` で指定し直す。変換後の文書IDで `import` |
| remove | 削除した文書IDと、削除した原本 `deleted_originals`。`exclude` に該当して原本を残した文書は `kept_originals` | 残りの文書をstatusで確認 |
| discard | 破棄した候補の文書ID | 原本と採用済み文書は変えない。原本が変わっていれば、採用済み文書は `blocked`（`source_changed`）のまま |
| record / review | 対象ID・実行した状態 | 保存されたformation.json / review.json |
| adopt | 変更時は文書ID・本文パスと `state`（編集して記録した候補は `needs_review`、変更していない候補は `adopted_as_extracted`）。変更していない候補でも、採用済み文書に編集やレビューが残っていれば `adopted_document_kept` で拒否する（`not_adopted` と `next_actions`）。採用済み文書の `assets/` に操作が使っていないファイルがあれば、どの候補も同じコードで拒否し、ファイル名を示す（別の場所へ移せば、そのまま採用できる）。採用で変わった箇所を引用する正本の登録があれば `registry_entries` と `detail`（テキストの原本のみ）。原本のバイト列も読み取りもレビュー済みの内容と同じ候補（`import --force` などで抽出し直したもの）ならレビューを引き継ぎ、`state: reviewed`・`review: kept`。候補を作った後に採用済み文書が変わっていれば `authority_changed` で拒否し、候補を作り直すコマンド（原本へ書き戻していない操作があって作り直せなければ、候補を破棄して文書を続けるコマンド）を `next_actions` に返す。同じ内容なら `state: skipped`・`reason: no_changes` として候補だけを除去 | 本文と管理情報。`needs_review` なら確認後にreviewを記録する |
| record / adopt / review（フォルダIDまたは `--all`） | recorded・adopted・reviewedのいずれか、skipped（状態・blockers・error・reason付き）、failed（理由付き。1件でもあれば `ok: false` だが他の文書は処理済み）、summaryの件数。処理がなければstateは `unchanged`。adoptのstateは、レビューが要る文書が1件でもあれば `needs_review`（ほかの文書も採用したときは、レビューが要る文書IDを `needs_review` に返す）、全件がレビューを引き継げば `reviewed`、それ以外は `adopted_as_extracted`。レビューを引き継いだ `reviews_kept` と、正本の登録の `registry_entries`（登録のIDごとの文書ID）・`detail` はimport（フォルダ）と同じ | 一覧が省略された場合はsummaryとstatusで確認 |
| record / adopt / review `--dry-run` | planned（`--include-hashes` でcontent付き）・skipped・summary。`--out` 指定時は保存した計画のパス `plan` | 保存された計画（`batch-plan`）の全件 |
| check / status | 全体の状態別件数・対象のページ（既定で最大100行）。2件以上の一覧では、文書IDと状態だけの行を状態ごとのIDのリスト（採用済み文書は `documents.<状態>`、候補は `proposals.<状態>`）にまとめ、それ以上を持つ行と1件だけの応答の行を `items` に返す。`items` の項目は `document_id`・`state` と、該当するものだけ: 候補の `proposal: true`、採用済み文書と同じ内容の候補の `no_changes: true`、`blockers`、`pending`、`structure_ready: true`、`structure_conflicts`、`structure_outdated: true`、`error`（載っていないフラグは偽、件数は0。`--full` は全項目）。対象は文書ID・フォルダID（配下の文書と候補）・原本のパスで指定でき、未採用の文書のIDには候補の行を返す。まだ取り込んでいない原本を指すと `state: not_imported` と `original`、そのままでは取り込めなければ `reason`、次のコマンドの `next_actions`、該当がなければ `state: invalid` と、同じファイル名の文書IDまたは必要なimportを示す `error` | 対象IDで絞る、または次ページ |
| diff | 比較別の全変更件数・差分のページ。未適用の操作は `/mappings.yml/operations` の項目で示し、抽出と行・列の識別の記録（`document.yml`・`layout.yml`）の変更は項目に並べず、`records_changed` にファイルごとの件数だけを返す（`--full` と `--out` には載る） | 次ページ、または `--out <新規パス>` |
| export（outなし） | 全体件数・計画のページ・complete。本文が書き戻さない項目（excluded）はページに並べず、`excluded_by_reason` に理由ごとの件数を返す | 次ページ、必要な場合は `--full` |
| export（outあり） | 全体件数・`state: written`・出力とreportのパス、変更箇所を描画した画像 `render.images`（描画できなかった箇所は `render.failures`、件数の上限を超えて描画しなかった箇所とページは `render.unrendered`・`render.unrendered_pages`、描画の対象外の形式は `render.skipped`）と、次に実行する `next_actions`（apply。描画に失敗して画像が1枚もないときは返さない）。Excelで様式の崩れが見つかれば `form_differences`（挿入した行に後から書式を重ねて、書式を写した行と違う `inserted_row_unlike`、値を上下のセルへ書いて行をずらした `values_shifted_down`・`values_shifted_up`、表の最後の行の下に別の記録の書式で行を足して表の下端の線が途中に残った `bottom_line_above_inserted_rows`、原本で空のセルに入れた文字のフォントが、空の行を挟まずに上下に続く同じ列の値と違う `font_unlike_column`）と直し方の `detail` を返し、`next_actions` は返さない。`--reviewer` を付けると先にレビューを記録する。Excelで `--calculate` を付けると、デスクトップExcelが計算した数式の結果を候補に書き込み、`calculation`（`results`・`missing`・Excelの `version`。再計算が要らなければ `state: not_needed`）を返す | 画像を開いて確認し、apply |
| apply | 最新のexportを確認済みとして記録した原本反映結果。再抽出した候補はapplyによる成形として採用され `state: adopted`（採用できなければ `ready_to_adopt` と理由 `adoption`）。`written` は書いた変更の先頭（`changes`）と残りの件数（`more`）で、シート名・番地・数式は書いた後の原本のもの。`--reason`・`--layout-reviewed` が必須で、未確認・exportなしなら拒否。`--reviewer` を省くと、文書のレビューに記録した担当者を使う。`.arp/config.yml` の `apply_approval: person` では、利用者の `documents approve` がなければ `approval_required` で拒否する。exportのreportに `form_differences` があれば `form_differs`（`error.form_differences`）で拒否し、利用者が求めた違いだけ `--form-differences-accepted` で通す。Word・PowerPoint・HTMLで行の番号が反映前と変わると、`warnings` がページごとに最初の行の新旧の番号を示す（PowerPointで、枠の唯一の段落を削除した場合や、段落の文字を消した場合など）。出力が原本と同じなら原本を書き換えず候補も作らない `state: unchanged` | 採用後の文書は `adopted_as_extracted`（レビュー不要）。レビューを引き継いだ場合は `reviewed` |
| values | `state`（`written`・`planned`・`unchanged`。書き込み済みの要求を同じ内容で送り直し、それが最後の値編集の記録なら `unchanged` と `already_recorded: true` で、`written` は付かない）、edit数、空のセルへの入力数 `new_cells`、書き戻し処理の試し書きの `verification`、書いた値 `written`（先頭10件。残りの件数は `more`）、数式でないセルに `=` で始まる文字を入れたedit `formula_texts`、書式の違う文字にまたがって書き換え、前の文字の書式になった文字のあるedit `merged_formats`、日付などに変換した値 `converted`、Excelで文字が収まらない見込みの `layout_warnings`、`check`、`next_actions` | 拒否は `error.code` と `error.edit`・`error.target` |
| operations list / remove | 未適用の操作のページ / 取り消した `operation` と本文の変化（`removed_values`・`restored_values`・`reapplied_edits`・`reverted_formulas`・`removed_pages`・`restored_pages`）、`check` | 依存する操作は `error.dependents` |
| render | 描画した画像のパス・幅・高さ、Excelはシートと範囲（`--rows` では `rows`・`columns` と、行が属する表の見出し行 `heading_rows`。見出しを読み取れない行は `rows_without_heading`）、他はページと全ページ数 `pages`、候補の `output_sha256`（`--include-hashes`） | 画像を開いて確認し、applyの `--reason` に記録する |
| schema | プロパティ名・型・必須かどうか・固定値 `const`・選択肢 `enum` | `--pointer <JSON Pointer>`（先頭の `/` は省ける）、必要な場合は `--full`。該当のないpointerは `schema_pointer_not_found` と、たどれた位置 `found`・その `members` |
| spec check | ready/blocked・種類別 summary・coverage・問題のページ | `--offset` / `--limit`、`--full`、または `--out <診断.json>`。出典ごとの `coverage.matrix` は `--full` と `--out` にある |
| spec capture / sources / prompt / schema / render | 出力パス | render は `.report.json` も保存。手順は [設計書生成](specifications.md) |
| spec semantic packet / assemble / review-packet / review-apply / finalize / changes | タスク、モデル、分類、監査、採番、変更範囲 | [意味判断に絞った生成](semantic-generation.md)。assembleの成功とreadyは別。finalizeは初回専用 |
| spec registry preflight | 正本初回登録の読み取り専用ゲート検査 | `init` 前の拒否理由確認。全ゲートの成否と理由を返す。`--full` でモデルの問題と `coverage.matrix` も返す。`ready: false` は `ok: false`・終了コード2 |

ページに分けて返すのは、次のコマンドである: `spec check`（`--out` なし）、`spec workflow read`、`spec workflow status`、`spec workflow history`、`documents schema`（`--pointer` なし）、`documents status`、`documents check`、`documents search`、`documents search-formats`、`documents link-check`、`documents protected`、`documents versions`、`documents ocr-words`、`documents operations list`、`documents log`、`documents diff`（`--out` なし）、`documents compare`（`--out` なし）、`documents history`（`--out` なし）、`documents export`（`--out` なし）、`documents extraction-read`（`--out` なし）、`documents elements-read`（`--out` なし）。一覧は `items` に、ページの位置は `page` に返す。ただし、check/statusは状態ごとの `documents`・`proposals` にも、`extraction-read` は `sheets` の `cells`、`elements-read` は `pages` の `element_metadata`、`spec workflow status` は `tasks`、`spec workflow history` は `submissions` と `runs` に返す。既定は最大20件（check/statusは100件、`documents search --places` は100件、`extraction-read` と `elements-read` は1ページに収まるだけ）で、`--limit` で1〜100件に調整できる（100を超える値は100とみなす）。`summary` は全件を集計する。実際のページサイズはバイト制限によってさらに小さくなる。

check/statusは各文書・候補の検査結果を `.arp/cache/status/rows.json` に保存し、文書のすべての管理ファイル・原本・領域画像、候補の基になる採用済み文書、設定、プログラムのバイト列が同じ間は再利用する。ページ送りや繰り返しの確認では全ファイルのハッシュだけを計算し、変わった文書だけを検査し直す。サイズや更新日時だけでは判定しない。削除した文書の結果は次の確認で消える。保存できない場合も結果は返す。

`--out` を付けない `diff` と `export` も、ページ送りのために結果を `.arp/cache/diff/`・`.arp/cache/export-plan/` に保存し、元にしたファイル（候補・採用済み文書・registry、またはGitのコミットと文書、exportでは文書・原本・設定）とプログラムのバイト列が同じ間は再利用する。種類ごとに新しい8件まで残す。ページに出さない `semantic_changes` は、ページ送りの応答では計算しない（`--full` と `--out` では従来どおり含める）。

構造解釈の機械推定（表の推定）は抽出結果だけで決まるため、`.arp/cache/structure/` に抽出結果のハッシュ・文書ID・原本・プログラムごとに保存し、status・check・編集・検索索引の更新で再利用する（新しい16件まで）。statusの行の `structure_ready`・`structure_conflicts`・`structure_outdated` の元になる構造解釈の再生結果（準備完了か・衝突の件数・要素の要約）も、`.arp/cache/structure-status/` に修正記録・抽出結果・行列の識別ID・原本・プログラムごとに保存し、値や行列の編集の後のように、それらが同じ間は再利用する（新しい64件まで）。画像領域を持つ修正記録は画像を読むため毎回再生する。`--out` を付けない `spec check` は、モデルのファイルがプロジェクト（上位のフォルダに `.arp/config.yml` がある）の中にあれば、検証結果を `.arp/cache/spec-check/` に入力・モデルのファイルとプログラムのハッシュごとに保存し、ページ送りで再利用する（新しい8件まで）。プロジェクトの外では毎回検証する。

文書の検査に成功すると、その管理ファイルの組を `.arp/cache/inspection/` に全ファイルのハッシュ・設定・プログラムごとに記録する（新しい64件まで）。status・check・`structure-read`・検索索引の更新・diff・record・review・adoptは、同じファイルを読み直す間、本文の値・対応表・範囲の検証と本文ページの読み込みを省き、記録した未解決の対応表の件数・本文と抽出結果の違い・ページの一覧・構造の要約を使う。本文を読む view・`elements-read`・`extraction-read`（編集か未適用の操作がある場合）・編集・export・apply も、同じファイルなら本文ページを読むだけで、抽出結果の形式・対応表・範囲の検証を省き、記録した件数と違いを使う。文書の置き場所とID、原本のハッシュ、レビューは毎回確かめる。編集が書く新しい内容は、保存の前に毎回すべてを検証する。`.arp/cache/` の記録は失われても作り直すため、保存時にディスクへの書き込み完了を待たない。

```json
{"page":{"next_offset":null,"offset":0,"returned":0,"total":0},"ok":true,"summary":{},"items":[]}
```

応答のメンバーは、結果を示す `page`・`ok`・`state`・`error`・`next_actions` を先頭に、件数の多い `items`・`places`・`queries` を末尾に、その他を名前順に書きます。応答を途中で切って読んでも、結果と次のコマンド、編集要求の雛形や検索の表の情報が残ります。

応答が示すコマンド（`next_actions`・`page.next`・`undo` と、文中のコマンド）は、山かっこの部分を埋めれば、bashでもPowerShellでもそのまま実行できます。空白や記号を含む名前は引用符で囲み（`it's $x.xlsx` のように両方のシェルに共通の囲み方がない名前だけは、実行したシェルの書き方にします）、`--root` を付けて実行したコマンドへの応答には同じ `--root` を付けます。

`page.next_offset` が数値なら、続きを読むコマンドが `page.next` にある（同じ対象・条件に `--offset <値>` を付けたもの）。nullなら次のページはない。ページング中に対象が変化した場合は先頭から取得し直す。`--offset` が件数以上なら空ページとなる。ページングは出力のみを制限し、検証は全対象に実行する。表示外の不正な文書も失敗として全体のsummaryと終了コードに反映される。

通常の応答は改行を含め最大16 KiB（workflowのread/inspect/handoff/receipt/next/validate-replyと `spec structure` の各コマンドは対象外。readは `--max-bytes` で分割）、各一覧項目は約2 KiB（`documents extraction-read`・`elements-read` のセル・要素・表の記録は約6 KiB）。大きなフィールドは値を切り詰めずフィールドごと省略し、`omitted_fields` にその名前を列挙する。項目の `index` は全体での0始まりの位置。オブジェクト全体を表示できない場合は `omitted: true` と元のJSONバイト数を返す。これは元データの空値やnullではない。拒否の応答も同じ上限に収める。`error.message` と `error.traceback` は約2 KiBを超えると中ほどを省いて `truncated: true` を付け、それでも収まらなければ `current` などのメンバーを丸ごと省いて `error.omitted_fields` に名前を示す。省いた内容は、同じコマンドに `--full` を付けて読む（`error.detail` がそう案内する）。ページが最終でも、値が省略されていれば全内容を確認したことにはならない。`documents extraction-read`・`elements-read` は、セル・要素・表の記録を1件ずつ項目とし、最後のページまで読めば全件が1回ずつ載る。文書全体に関わる内容（画像の `assets` など）は最初のページだけに載せる。

完全な差分は `documents diff ... --out <新規JSONパス>` で保存でき、保存応答には `report` を返す。JSONファイルは `comparisons[].changes`（本文パス）と `comparisons[].semantic_changes`（原本位置での値変更）を持ち、値の省略やページングはしない。`--format markdown` は `--out` との併用だけに対応する。

`--full` はサイズ制限とページングを解除する明示的な選択で、`--limit/--offset` とは併用できない。読み取り操作で必要な場合に使い、巨大な結果はファイルへリダイレクトする。record/review/import/adopt/exportの書き込みを、応答の再取得のために繰り返してはならない。保存された証跡・本文・reportを読む。exportの書き込み応答はページを返さず、`--out` と `--offset` の併用を拒否する（`--limit` は無視して `ignored_options` に示す）。

`--include-hashes` は、文書の記録・確認・編集・export・apply・renderの応答に検証ハッシュを含める。編集とファイル1件のimportの応答は、付けなくても次の編集に使う `base` を返す。check/statusでは本文の `content` と原本の `source_sha256` を返し、どちらも `documents values` の要求の `base`・`source_sha256` に使う。`--full` とは独立しており、完全な検証情報が必要なら両方を指定する。diffのハッシュで表された変更は差分そのものとして維持される。保存形式と検証に用いる完全なSHA-256は変更しない。

## 行・列の構造変更

行・列の追加と削除は `documents rows insert|delete` と `documents columns insert|delete` で、列の移動は `documents columns move` で行います。Word・PowerPoint・HTMLの文書では `documents rows` が表の外の段落と表の行を追加・削除します（`--sheet` はWordでは `document` などのパーツ名、PowerPointでは `slide-N`・`notes-N` または追加したスライドの操作ID、行は本文YAMLの `rN`）。PowerPointの新しい段落は、書式元（`--style-from`、既定は上の行）の段落と同じ図形に入ります。対象は採用済み文書（文書ID）または候補（`<文書ID> --proposal`）です。1回の実行で、次の手順をまとめて処理します。

- `mappings.yml` の `operations` への操作の追記
- 追加分の値の本文への書き込み（追加した行・列の識別IDは `<操作ID>-<番号>`）
- 削除される原本セルの値の、本文からの除去

書き込む前に、変更後の状態を `check` と同じ検証にかけます。Excelのブックでは、記録済みの変更と合わせて試し書きし、exportが拒否する変更（ActiveX コントロールを含むブック、配列数式の一部だけの削除など）を記録の前に拒否します。VBA プロジェクトを持つブックは、VBA コード内のセル番地を書き換えないことを了承する `--vba-unchanged` がなければ `vba_not_updated` で拒否します（[Office・PDF文書](../guides/documents.md)）。拒否した場合は何も書き込みません。文書フォルダは検証済みのコピーと rename で入れ替えるため、途中で失敗しても `mappings.yml` と本文が食い違ったまま残ることはありません。

- 位置: `--after` / `--before` には、シートにいま表示されている行番号（`15`）・列名（`C`）、行・列のキー（原本の行は `r15`、先に挿入した行・列は `<操作ID>-<番号>`）、または `last`（値のある行・列と、記録済みの操作で挿入した行・列のうち最後のもの。値は `documents values` などで記録したものを含みます）を指定します。行番号・列名は、記録済みの行・列の操作の後のもので、`documents values` の `cell`、`documents format` の範囲、描画した画像、exportしたブックと同じです（`--from`・`--style-from` の番号も、次の指定できる範囲も同じ。ただし、どちらも原本の行・列だけを指定でき、先に挿入した行・列は `invalid_position` で拒否します）。先に行を挿入すると、それより下の行の番号は挿入した行数だけ増えます。キーは行・列そのものの名前で、後の操作で位置が変わっても同じ行・列を指します。シートが使う範囲（いま表示されている値、結合、罫線や塗りなど書式だけのセル、メモ、図形、高さ・幅を指定した行・列のうち最後のもの。記録済みの操作によるものも含みます。入力規則・条件付き書式の範囲は含みません）より後ろの番号や、記録済みの操作で削除された行・列は `invalid_position` で拒否します。値のない結合の内側（値のある最後の列より右に広がる備考欄など）や図形の横にも挿入できます。
- 値: `--values` には、1行（列）につき1オブジェクトのリストを YAML または JSON で渡します（ファイル、または `-` で標準入力）。行はいま表示されている列名か表の見出し、列はいま表示されている行番号（引用符はなくてもよい）か行のキー（原本の行は `r15`）がキーです。見出しは、挿入位置の上で書いた見出しをすべて持つ最も近い行のもので、数値の見出し（`2024` など）も指定できます。Word・PowerPoint・HTMLでは、行を入れる表の中の見出しだけを使います。列名としても読めるキー（`No`・`ID`・`A`）は、ほかのキーの見出しと同じ行に見出しとしてあるか、その列名の列が値のある最後の列より右にあるか、すべてのキーが別の列の見出しなら、見出しとして読みます。列名のままのキーと、別の列の見出しになるキーが混ざってどちらか決まらないとき、同じセルを指すキーが2つあるとき（`商品` と `A`、`8` と `r8` など）、シートが使う範囲より右の列名は、`invalid_values` で拒否します。範囲より右の値は、挿入の後に `documents values` で書きます。キーのないセルと値が `null` のセルは空のままで、`""` を書いたセルは空文字列を持つセルになります。`columns insert` の値は、範囲より下の行番号にも書けます。値を `{formula: "=ROW()-4"}` と書くと、そのセルに数式を入れます（`=` で始まる文字列そのままは文字列）。`--count` を省くと項目数が使われ、両方を指定して数が合わなければ `count_mismatch` になります。行の値は、同じ列の既存値の型に揃えます。基準は `--style-from` の行の値で、空ならその上で最も近い値です。原本の値か記録した値かによらず、いま表示されている値を使います（文字列の見出しは除きます）。文字列の列の数値は文字列に、日付・時刻の書式の列の `YYYY/MM/DD`・`YYYY-MM-DD`・`HH:MM` はシリアル値にします（近い行に値がなければ、新しいセルの表示形式で決めます）。揃えられない値は `value_type_mismatch` で拒否します。変換した値は応答の `converted` に返します。追加する列の値は、日付・時刻を左隣の列の表示形式に合わせてシリアル値にするほかは、渡したまま保存します。
- 書式: `--style-from` を省くと、挿入位置の上の行を使います（Excelと同じ）。上の行が複数行で1件の記録の一部で、`--values` の記録と同じ行数の記録がシートにあるときだけは、その記録の行を使い、理由を応答の `style_chosen` に返します。書き戻しでは、その行の空のセルを含む全セルの書式を追加行に写し、`dimension` を追加行まで広げます。追加行が書式元の行（範囲なら最後の行）の直後に続き、最後の追加行もその行を書式元にする場合、その行の下の線が上の2つの記録の間の線より太い列（表の外枠。2つの記録の間の線が同じ列だけ。上が線のない見出しで、下の記録も同じ線を引く列は除く）では、Excelと違い、太線を最後の追加行の下だけに残し、元の行と途中の追加行には記録の間の線を引きます（テーマ色・パレット色の線の列は変えません）。塗りで縞模様にした表（塗りと罫線のほかは同じ書式の行が4行以上、2種類の塗りを交互に持つ）に行を挿入・削除した場合も、Excelと違い、操作の後の表の各行に交互の塗りを当て直し、縞模様を保ちます（塗りが交互に変わる列だけ。挿入行より下の行の塗りも変わることがあります）。4行以上かどうかは、反映前の操作で削除した行も含めて数えるので、反映して3行以下になった表の縞模様は、その後の操作では保ちません。同じ表で `cells insert`・`cells delete` のずらしと行の挿入・削除を反映せずに続けて記録すると、表の縞模様の塗りと、ずらした列の表の下の太線が、1つずつ反映した場合と違うことがあります（値は同じです）。Excelでは `--style-from 9:10` のように範囲を指定すると、追加行は組ごとにその行を順に書式元にします（行数は組の倍数でなければ `invalid_count`）。操作には `style_from` と `style_rows` を記録します。書式元の行が、複数行で1件の記録（2つ以上の欄を同じ行範囲で縦に結合した様式）の一部の行だけなら、応答の `warnings` に記録全体の行（`--style-from 10:11` など）を示します。
- 結合: Excelでは、書式元の行の内側にある結合を、追加行の各組の同じ位置にも作ります（Excelの「コピーしたセルの挿入」と同じ。操作の `merges: true`）。`--no-merges` を付けると、Excelの行挿入と同じく結合は作りません。写した結合の左上以外への値は `merged_non_anchor` で拒否し、写す結合が既存の結合（挿入で広がった結合を含む）と重なる場合は検証で拒否します。後の操作は写した結合も他の結合と同じく移動します。
- 再実行と競合: `--id` を指定した同じコマンドの再実行は `state: unchanged` を返し、何も書き込みません（位置と列名は最初の実行のときのものとして読みます。`last` も同じです）。同じIDで設定や値が違う場合と、原本へ反映済みの操作のIDを指定した場合は `operation_id_conflict` です。`--base` には `check --include-hashes` の `content` を渡します。その後に文書が変わっていれば `base_changed` で拒否し、`error.current` に今の版（`base`）と原本のハッシュ（`source_sha256`）を返します。
- 応答: 成功時は `state`（`written`、`--dry-run` なら `planned`、再実行なら `unchanged`）、`operation`、`page`（本文ファイル）、`span`（反映後の最初と最後の行・列）、`keys`、`values`（書いた値の数）、`written`（追加した行・列ごとに書いた値と数式）、`converted`、`warnings`、`drawings`（Excelで操作が動かす原本の図形）、`vba`（`--vba-unchanged` を指定したとき）、`neighbors`（行の操作のみ。前後にある本文の行と、その左から4つの値。数式のセルは計算結果でなく `=` から始まる今の数式で、配列数式の結果が入るセルは除きます）、`left_empty`（`--values` を付けた行の挿入のみ。追加した行ごとに、表の見出しがあるのに値を書かなかった列と、その見出し。結合に隠れて値を持てないセルは除きます。見出しは、挿入位置の上で空の行までの範囲にある、書いた列のすべてに文字か年（1900〜2100の数値）があり、ほかの数値のない最初の行（1つのセルだけの行は表題として除き、年のある行のすぐ下に、それよりセルの多い文字だけの行があれば下の行。Word・PowerPoint・HTMLでは行を入れる表の中の行だけ）で、そのすぐ下の行が、書いた列に値がなく、見出しのない列に文字を持てば（2行の見出しの2行目）、その文字を ` / ` でつなぎます。書いた列の見出しが縦に結合されていれば、その結合の行までを見出しとしてつなぎます。見つからなければ返しません）、`check`（書き込み後の検証状態）、`next_actions` を返します。
- `rows insert --renumber <列>`（Excel）: 通し番号の列を指定すると、行を挿入した後に、追加した行へ上の記録の次の番号を入れ、下に続く記録の番号を追加した記録の数だけ増やす値の編集を記録します（この操作のIDを `operation` に持つ `value_edits`。操作を取り消すと番号も戻ります）。応答の `renumbered` に `column`・`inserted`・`following` を返します。前後の番号が数式なら `state: left_to_formulas`、列に番号がない、日付の列であるなどで書けなければ行は挿入したうえで `state: not_written` と `error`（`invalid_renumber` など）を返します。Excel以外の文書では、行も挿入せずに `unsupported_format` で拒否します。`--renumber` を付けずに `--values` で書いた番号が上の記録の続きでないか、下の記録の番号と重なるときは、`warnings` に示します。対象は、番号の見出し（`No`・`番号`・`項番`・`#` など）の下で続く番号か、最初の記録から3件以上1ずつ続く番号の列で、日付と数式の列は除きます。
- エラーコード: `invalid_document`、`base_changed`、`unsupported_format`、`sheet_not_found`（`error.sheets` にシート名の一覧）、`source_changed`、`invalid_operation_id`、`operation_id_conflict`、`invalid_position`、`count_mismatch`、`invalid_values`、`value_type_mismatch`、`merged_non_anchor`、`category_row_deleted`（本文の区分の値を持つ行を、区分の他の記録を残して削除する。Excelが区分の値をその行と一緒に消すため）、`structural_edit_unsupported`、`vba_not_updated`（VBAプロジェクトを持つブックで `--vba-unchanged` がない。`error.vba` にセルを指している可能性のあるコード行）、`invalid_arguments`（VBAプロジェクトのない文書への `--vba-unchanged` 等）、`invalid_reason`（空の `--reason`）、`ambiguous_document`（採用済み文書と候補の両方があり、`--proposal`・`--adopted` のどちらもない。編集コマンドに共通）、`invalid_count`（`--count` が0、または書式元の組の倍数でない）、`validation_failed`、`writeback_refused`（試し書きができない。テーブルに追加した列の見出しがほかの列と同じ、数式の参照がシートの端を越えるなど）。

## 行の移動

`documents rows move <文書ID> --sheet <シート> --from <行> [--count <行数>] (--after|--before) <行> --reason <理由>`（Excelのみ。候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run`・`--vba-unchanged` は行の挿入と同じ。同じ `--id` と同じ内容の再実行は、行番号を移動の前のものとして読み、`unchanged` と記録済みの `operations` を返す。内容が違えば `operation_id_conflict` で拒否する）は、Excelの「切り取ったセルの挿入」と同じく、`--from`（いま表示されている行番号）から `--count` 行（既定1）を移動先の前後へ移します。移動するのは原本の行で、移動先は行の挿入と同じく、いま表示されている行番号・行のキー・`last` で指定します。

- 記録: 次の操作を記録します。応答の `operations` はその一覧、`formulas` は書き直した数式の件数です。
  1. 移動先に同じ行数を挿入する（`<--id>-insert`。`insert_rows` で、書式元は移動する行、`merges: true` で書式・高さ・結合を写す）
  2. 移動する行の値と数式を挿入した行へ写す（`documents cells copy --values-only` と同じ値の編集で、操作は記録しない）。文字ごとの書式とふりがなも、原本にあるまま移る
  3. 移動する行のリンク・メモ・入力規則を挿入した行に設定し（`<--id>-set-link-1` など。`set_link` は `keep_format: true` でセルの書式を変えない。まだ原本にないリンクは、付けたときと同じくリンクの見た目も付け、記録済みの操作で外したリンクは `clear_links` で移動先でも外す。作成者のないメモの作成者は `ARP` になる。移動先のすぐ上の行までの入力規則・条件付き書式は、Excelと同じく移動した行に広げず、`<--id>-clear-validations-1`・`<--id>-clear-conditional-formats-1` で外す）、移動する行に収まる図形を移動先に置く（`<--id>-place-1` など。`place_drawing` でセルの中の位置 `from_offset`・`to_offset` も保つ）
  4. 移動する行を削除する（`<--id>-delete`）
  5. 移動する行を読む数式（ほかの行・シートのものと、移動する行の中のもの）を、Excelが書く式に書き直す（値の編集。`written_after: <--id>-delete` で、移動の後の位置で書く）。Excelと同じく、セルの参照は行と一緒に動き、範囲は、移動する行と移動先をともに内側に含むなら端を保ち、そうでなければ端の行と一緒に動き、端が入れ替わる場合は残る行だけの範囲になる（`SUM(A5:A10)` で10行目を13行目の前へ移すと `SUM(A5:A12)`、5行目を14行目の前へ移すと `SUM(A5:A9)`）。原本に元からある、文書の外へ届く数式とリンクも、`external_references` の設定によらず行と一緒に動く
  6. 移動する行に記録済みの書式（`format_cells`）を移動先に記録し直す（`<--id>-<元の操作ID>-<番号>`）。リンク・メモ・入力規則・図形の配置は、試し書きのブックにあるとおり 3. で移る
- 照合: 未適用の変更をすべて書いた試し書きのブックで、移動する行と移動先を調べます。次の場合は `structural_edit_unsupported` で拒否します（Excelでは行と一緒に動くが、上の操作では同じにならないため）。
  - 名前定義が移動する行を単独のセルで参照する、または範囲の端の行が移動する（範囲の内側だけで行が動く場合と、端が動かない場合は受け付ける）
  - 入力規則・条件付き書式・リンクの範囲が、移動する行と移動先の片方だけを含む（両方を内側に含む範囲と、移動する行だけにかかるリンク・メモ・セルを参照しない入力規則は受け付ける）。条件付き書式は移動する行だけにかかるものも拒否する
  - 結合が移動する行とその外の行にまたがる（示された行を一緒に移動するか、結合の解除を原本へ反映してから移動する）、移動先が結合の途中にある
  - 移動する行に、配列数式・スピル・What-Ifデータテーブルが値を入れるセルがある（Excelで移動する）
  - 移動する行の文字列に、文字ごとの書式とフォントの未適用の変更がある（先に原本へ反映してから移動する）
  - What-Ifシナリオの変化させるセルか結果のセル、ウォッチウィンドウのセル、保護したシートの編集を許可する範囲が、移動する行と移動先の片方だけにかかる
  - 図形が移動する行とその外の行にまたがる（移動する行と移動先を内側に含む図形と、セルに合わせて動かない図形を除く）、1つのセルに固定された図形（`oneCellAnchor`）が移動する行にある、スレッド形式のコメントがある
  - 移動する行に記録済みのコピー・書式のコピー（`--from`）・結合・画像や図形の追加・テーブルへの変換の操作がある（取り消して移動し、記録し直す）、移動する行の間に記録済みの操作で行が挿入・削除されている
- 移動先が移動する行の間かその直前・直後なら `invalid_position` です。拒否した場合は何も書き込みません。
- 取り消し: `documents operations remove` で後の操作から順に取り消します。`<--id>-delete` を取り消すと、5. で書き直した数式は元の式に戻ります。削除を取り消すと、行の値と、移動する前にその行へ入れた値の編集・新しい数式も戻ります。
- Excelとの違い: 入力規則の範囲の書き方だけが異なることがあります（Excelは `B2:B3 B4:B9` のように分けて書き、ARPは `B2:B9` と書く。対象のセルは同じ）。

## 列の移動

`documents columns move <文書ID> --sheet <シート> --from <列> [--count <列数>] (--after|--before) <列> --reason <理由>`（Excelのみ）は、列をセルの値・数式・幅・条件付き書式・入力規則ごと移し、移した列を読む全シートの数式（規則の数式を含む）を移動の後の番地に書き直します。セルと数式だけの単純なブックが対象で、次の場合は `structural_edit_unsupported` で拒否します。Excelで移動して再importしてください。移動元の列か移動先がシートの使っている列の外にあるときと、移動先が移動元の列の間か今の場所のときは `invalid_position` で拒否します。

- どのシートかに、結合・リンク・フィルター・図形など、セルと数式・列幅・条件付き書式・入力規則・印刷設定以外のものがある
- テーブル・メモ・グラフ・ピボット・名前定義・計算チェーン（数式のあるブックにExcelが書く）がある
- 共有数式・配列数式か、`INDIRECT`・`OFFSET` を使う数式がある
- 数式の読む範囲か、条件付き書式・入力規則の範囲が、移動で離れるかセルの順が変わる（`=SUM(B2:C2)` のあるブックで、B列だけをD列の後ろへ移すなど）
- 行・列・セルの挿入・削除の操作を記録済み（先に原本へ反映するか取り消す）
- 記録済みの書式・`cells copy` などの範囲が、移動で離れるかセルの順が変わる（拒否の文が示す操作を取り消し、移動してから記録し直す）

列の移動を記録した後は、それを原本へ反映するか取り消すまで、行・列・セルの挿入・削除と行の移動を拒否します。列の移動・値の編集・書式・`cells copy` は続けて記録できます。

`documents export` は、`mappings.yml` の `operations` に記録した行・列の操作と本文の値を組み合わせてExcelへ反映します。行・列の操作は `insert_rows`、`delete_rows`、`insert_columns`、`delete_columns`、`move_columns`（移動先 `to` も持つ）で、`documents rows|columns` が記録します。各操作は `id`、`sheet`、`reason`、`at`、`count` を持ち、行の追加では `style_from` に書式をコピーする元の行を記録します（非表示・折りたたみはコピーしません）。追加した列はExcelと同じく左の列の書式を引き継ぐため、列の操作は `style_from` を持ちません。

追加した行・列の識別IDは `<操作ID>-<番号>`（番号は1から `count` まで）で、`--after` / `--before` の位置や応答の `keys` に使います。本文は表を記録の木として持ち、追加した行は見出しをキーにした記録のノードとして入ります。行番号・列名・識別IDは本文のキーになりません。本文の記録・列の数や木の形を手で変えると検証で拒否するため、行・列の追加・削除は必ず `documents rows|columns` で行い、削除した行・列の値の除去も同じコマンドに任せます。追加した行と列が交わるセルにも、ほかのセルと同じく値と数式を書けます。

結合範囲の内側への挿入は、Excelと同じく結合を広げます。広がった結合の左上以外になるセルはExcelに表示されないため、そこへの書き込みは検証と書き戻しで拒否します。値は結合の左上に書くか、結合の外に行・列を追加してください。

構造変更のexport reportには、反映した `operations`、値の `changes`、数式の `formula_changes`（原本の位置 `cell` と出力での位置 `final_cell`。数式の `after` は編集で受け取ったままの式で、参照はその後の操作に合わせて出力で動く）、削除された原本セルの `deleted_cells` が保存されます。`vba_unchanged` の操作があれば、VBAのコード行の一覧 `vba` も保存されます。全シートの数式参照・名前定義・テーブル・条件付き書式・入力規則は移動し、移動した数式のキャッシュは無効化されます。既存のDrawing XMLにある画像・図形のセルアンカーも行・列操作に追従します。

PNG画像は、文書の `assets/` に置いたファイルを `documents images add <文書ID> --sheet <シート> --from <左上のセル> --to <右下のセル> --asset assets/image001.png --reason <理由>` で追加します（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run` は行の操作と同じ）。`mappings.yml` の `operations` に次の `add_image` 操作を記録し、試し書きと `check` と同じ検証に通った場合だけ書き込みます。画像は左上のセルと一緒に移動し、大きさを保ちます。画像追加後のExcelは `export --out` では `.arp/cache/export/` に生成されます。原本更新は `documents apply` を使います。画像の回転・トリミングと、グラフの参照の変更は未対応です（図形の追加・配置・削除と画像の差し替えは後述）。

```yaml
operations:
  - id: add-image-001
    kind: add_image
    sheet: Sheet1
    reason: "図を配置"
    asset: assets/image001.png
    anchor:
      from: {cell: B3}
      to: {cell: F15}
```

## 値の編集

採用済み文書に `--export [<出力>] --reviewer <担当>`（`--no-render`・`--calculate` も可）を付けると、編集の後にレビューを記録して `documents export --out` と同じ書き出し・描画を行い、応答の `export` にその結果を返します（`--dry-run` と `--proposal` を取るすべての編集コマンドに共通）。exportが拒否されても編集は記録済みで、応答の `export.error` と `next_actions` が続きを示します。

採用済み文書（文書ID）または候補（`<文書ID> --proposal`）の値・数式・図形の文字・フォントは `documents values <文書ID> --input <要求ファイル>` で変えます。要求は `documents schema value-edits` の契約に従うJSONまたはYAML（`-` で標準入力）で、`check --include-hashes` の `content` を `base`、`source_sha256` をそのまま入れます。各editは `sheet`（対象が1つのページに決まるときは省ける: ページが1つの文書、`before` が現在値と一致するページが1つの `cell`・`element`、文字を持つページが1つの `element`、`shape`。決まらなければ拒否する）と、`cell`（セルの番地。いま表示されている番地: 記録済みの行・列・セルの操作の後の番地で、`extraction-read` のセルの番地、`documents format` の範囲、描画した画像、exportしたブックと同じ）・`shape`（Excelの図形の抽出ID）・`element`（`elements-read` の出力の要素ID）のいずれかで対象を指定し、値は `before`（期待する現在値。値のないセルは `null` か `""`）と `after`、日付書式のセルは `before`・`after` とも `YYYY/MM/DD` や `YYYY-MM-DD` で書けます（シリアル値として照合・記録します）。フォントは `font: {before, after}` で書きます。

- 未適用の行・列・スライドの操作があっても編集できます。挿入した行の値は、いま表示されている番地（`cell`）か `element`（`cell_<操作ID>-1_C` など）で、複製・追加したスライドの値は `sheet` に操作IDを書いて同じように指定します。
- Excelでは原本で空のセルにも値を入れられます。表の空欄・挿入した行の未入力のセルは同じ規則の要素ID、原本の範囲の空のセルは番地で指定し、表の範囲の内側なら表の記録に、外なら本文の要素になります。抽出のセルが届く行・列より先のセル（表の横の空いた列など）は、行・列の識別IDを足して受け付けます。結合の左上以外のセルは拒否します。
- 新しい数式: editに `"formula": true` を付けると、原本で空のセル・挿入した行列のセルに `after` の数式（`=` から始まる原文。英語の関数名、カンマ区切り）を数式として入れます。`cell` で指したセルの新しい数式は、参照もいま表示されている番地で書きます（`cell: E4` に `=B4*C4` と書けば、出力のE4に `=B4*C4` が入る。CLIが最後の行・列・セルの操作を `written_after` に記録する）。既存の数式の編集は、`before` に書いた式と同じ位置で読みます。`cell` で指し、`before` に `extraction-read` が返す今の式を書けば、`after` もいま表示されている番地で書いたものとします。`before` に本文の式（原本の行・列の位置）を書いた編集と、`element` で指したセルの数式は、原本の行・列の位置で書いたものとし、未適用の行・列の操作では参照が一緒に動きます。`"written_after": "<操作ID>"` を付けた数式（新しい数式と、既存の数式の編集）は、その行・列・セルの操作（とそれより前の操作）の後のセルの位置で書いたものとし、exportではそれより後の操作だけが参照を動かします（`documents cells copy` と `rows move` が記録する）。その操作を取り消すと、その数式の編集も取り消して前の式に戻し（応答の `reverted_formulas`）、それより前の操作を取り消すことは `operation_has_dependents` で拒否します。値のあるセルへの数式は `not_editable` で拒否します（既存の数式は `formula` を付けずに編集する）。入れた数式は `after: null` で消せ、挿入の操作を取り消すとその行列の数式も除かれます。exportは数式を計算結果なしで書き、Excelが開くときに計算します（`--calculate` で結果も書ける）。
- 日付・時刻: Excelのセルの表示形式が日付か時刻なら、`after` の `YYYY/MM/DD`・`YYYY-MM-DD`・`HH:MM`・`HH:MM:SS` の文字は、日付・時刻のシリアル値にします（Excelに打ち込んだときと同じ）。空のセル、挿入した行・列のセル、記録済みの操作で書式を変えたセルも、操作の後の表示形式で判断します。24時間以上の時刻（`25:30`）は、経過時間の表示形式（`[h]:mm`）のセルだけで変換します。文字の入っているセルと、表示形式に合わない空のセル（標準のセル、日付だけのセルへの `09:30` など）では文字のままです。変換は応答の `converted`（editの添字 `edit`、`target`、`from`、`to`、`number_format`）に返し、記録する要求にはシリアル値を残します。日付でない数値のセルへの文字は `value_type_mismatch` です。
- 全editを未適用の操作とともに文書形式ごとの書き戻し処理で試し書きし、1件でも拒否されれば何も保存しません。成功した要求のactor・reason・editsは `mappings.yml` の `value_edits` に記録し、exportのreportにも載せます。同じ値を指定し直した要求は `unchanged` で、記録しません。応答が届かなかったなどで同じ要求をそのまま（`base` も変えずに）送り直したときは、それが最後の値編集の記録なら `unchanged` と `already_recorded: true` を返します（送られた要求全体のハッシュ `request` で見分ける）。
- 収まりの見込み: Excelでは、試し書きした出力（未適用の行・列操作を含む）のセルの幅・高さ（結合範囲はまとめて）、折り返し・縮小表示・横位置、フォントの大きさ、図形の大きさ（アンカーのセル範囲とグループの拡大率）と余白から、書いた文字が収まるかを見積もり、`layout_warnings` に返します。文字幅は全角1文字を1em、その他を0.55emとする概算なので、変更前の文字より多くの場所が必要で、しかも足りない場合だけを返します。各項目は `edit`（`edits` の添字）、`sheet`、`cell` または `shape`、結合範囲 `merged`、`issue`、`estimate`（`width_pt`・`height_pt`・`font_size`・`wrap`、行数の `needed_lines`・`available_lines`、折り返さない文字の `needed_width_pt`・`available_width_pt`）を持ちます。`issue` は次のとおりです。
  - `clipped`: 文字が切れて表示される。高さを固定した行と結合セルの折り返し、結合・配置ではみ出せないセル、右の空でないセルで止まるはみ出しが該当する。
  - `row_grows`: 折り返す文字でExcelが開いたときに行を高くする（切れないが、行の位置と印刷のページが変わる）。
  - `line_breaks_hidden`: 折り返しのないセルの改行は表示されない。
  - `overflows_shape`: 図形の文字が図形に収まらない。
  警告があっても編集は保存されます（`--dry-run` で事前に確認できる）。見込みは確認の手掛かりで、`documents render` で描画して実際に確かめます。
- エラーコード: `invalid_request`、`invalid_document`、`base_changed`、`source_changed`、`unsupported_format`、`sheet_not_found`（`error.sheets`）、`target_not_found`、`not_editable`、`duplicate_target`、`before_mismatch`（`error.current`）、`value_type_mismatch`、`font_unsupported`、`range_mismatch`・`partial_format`（[文字の一部の書式](#文字の一部の書式)）、`validation_failed`、`writeback_refused`。editを特定できる拒否は `error.edit`（`edits` の添字）と `error.target` を持ちます。`error.target` の `cell` は要求に書いた番地（いま表示されている番地）です。行・列の操作を記録したシートで `before_mismatch` か `target_not_found` になり、その番地にあった原本のセルが今は別の番地に表示されているときは、`error.moved.shown_at` にその番地（削除されていれば `null`）を返します。操作の前に読んだ番地を書いたときの手掛かりです。`writeback_refused` では、32件以内の要求なら単独でも拒否されるeditの添字を `error.edits` に返し、それが1件なら `error.edit`・`error.target` も付けます。

## 書式の変更

Excelのセル範囲の書式は `documents format <文書ID> --sheet <シート> --range <範囲> --reason <理由>` で変えます（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run` は行の操作と同じ）。次の指定を1つ以上組み合わせます（`--from` と併用すると、写した書式に重ねて変える）。

- `--from <セル>`: そのセルの書式（罫線・塗り・表示形式・フォント・配置・保護）を範囲の全セルに写す。値のないセルにも書式だけのセルを作る。範囲が、そのセル（結合の左上なら結合）より多くの列にかかると、応答の `warnings` で、列ごとの書式と結合を写す `documents cells copy --formats-only` と、表に記録を足す `documents rows insert --style-from` を示す（原本の結合で判断する）。
- `--wrap true|false`・`--shrink true|false`・`--horizontal <横位置>`・`--vertical <縦位置>`: 範囲の各セルの書式の配置だけを変える（`--from` と併用すると写した書式の配置を変える）。同じ内容の書式がブックにあればそれを使う。
- `--row-height <ポイント>|auto`: 範囲の行の高さ。`auto` は高さの指定を外し、Excelが開くときに文字に合わせる（結合セルは合わせない）。
- `--column-width <文字数>`: 範囲の列の幅（Excelの列幅と同じ単位）。
- `--bold true|false`・`--italic true|false`・`--strike true|false`・`--underline none|single|double`: 範囲の各セルのフォントの太字・斜体・取り消し線・下線だけを変える（フォント名・大きさ・色は `documents values` の `font` で変える）。
- `--fill <RRGGBB>|none`: 単色の塗りつぶし、または塗りつぶしなし。
- `--number-format <書式記号>`: 表示形式（`0.00`、`#,##0`、`yyyy/mm/dd`、文字列の `@` など）。値は変わらない。Excelの表示形式として読めない書き方（閉じていない `"` や `[`、5つ以上の区切り、`[赤]`・`G/標準` のような日本語版の画面での表記など）は、記録の前に `invalid_arguments` で拒否する（条件付き書式でも同じ。引用符の外の文字の意味までは調べない）。`mm-dd-yy` と `m/d/yy h:mm` は、Excelの組み込みの「短い日付」「短い日付と時刻」として書くので、開くパソコンの地域の設定の形で表示される（文字どおりの形にするなら `mm\-dd\-yy` と書く）。
- `--border <辺>:<線>[:<RRGGBB>]`: 罫線を引く（繰り返し指定でき、順に当てる）。辺は `all`（外枠と内側）、`outline`（外枠）、`inside`（内側の縦横）、`horizontal`・`vertical`（内側の横・縦）、`top`・`bottom`・`left`・`right`（範囲の上下左右の辺）。線は `none`・`thin`・`medium`・`thick`・`dashed`・`dotted`・`double`・`hair`・`mediumDashed`・`dashDot`・`mediumDashDot`・`dashDotDot`・`mediumDashDotDot`・`slantDashDot`（`none` は線を消す）。色を省くと自動の色。Excelと同じく、範囲の外周の辺の線は範囲のセルが持ち、向かい合う隣のセルの同じ辺の線は外す（`none` でも同じ。範囲を後で削除すると線も一緒に消える）。範囲が結合の一部だけにかかるときは、Excelで結合を選んだときと同じく結合全体に広げ、応答の `range_widened` に指定した範囲（`given`）と書式を当てた範囲（`formatted`）を返す（`--merge`・`--unmerge` と一緒に指定したときは広げない）。
- `--merge`: 範囲を結合する。左上以外のセルに値があれば `writeback_refused` で拒否する。既存の結合と重なる場合も拒否する。`--unmerge` は範囲の内側の結合を解除し、結合に隠れていたセルに `documents values` で値を入れられるようになる（原本がそのセルに値を持つときだけは、解除をexportして適用した後に編集する）。

範囲と `--from` のセルは、それより前に記録した行・列の操作の後の番地（exportの出力の番地、`layout_warnings` の `cell` と同じ）です。後に記録した行・列の操作では、範囲がセルと一緒に移動します。範囲の途中に別の行を書式元として挿入した行（`rows move`・`tables add --make-room` の行を含む）には、範囲の書式を当てません。後に記録したセルの挿入・削除（`documents cells`）が範囲の一部だけをずらす場合、セルの書式はずれたセルと一緒に動き（範囲が分かれる）、行の高さ・列幅は元の行・列に残り、結合は `writeback_refused` で拒否します。後に記録した挿入で、書式元の行・左の列・上（左）のセルがこの範囲にある行・列・セルは、Excelと同じく変えた書式を受け継ぎ、行・列ごと挿入した場合は `--row-height`・`--column-width` も受け継ぎます（結合を受け継ぐのは、書式元の行の結合も作る行の挿入（`merges: true`）だけです。範囲の結合・結合の解除は、後の挿入・削除で伸び縮みし、1セルだけになれば結合はなくなります）。値は変わらず、exportは書式を当てた後に全セルの値が変わっていないことを確かめます。操作は `mappings.yml` の `operations` に `format_cells` として記録し、試し書きと `check` と同じ検証に通った場合だけ書き込みます。exportの最後に出力へ当てるため、`documents values` の収まりの見込みにも反映されます。取り消しは `documents operations remove` です。

```yaml
operations:
  - {id: fmt-1, kind: format_cells, sheet: 画面項目定義, reason: 長い説明を収める, range: "AN9:AV9", row_height: 48, vertical: top}
```

## 手順書による一括編集

`documents edit <文書ID> --steps <ファイル> [--dry-run]` は、1つの文書への編集コマンドを手順書の順に実行し、すべて通ったときだけ記録します（候補は `<文書ID> --proposal`）。手順書の形は `documents schema edit-steps` です。

- **手順**: `command` に `documents` の後のコマンド名を書き、そのコマンドのオプションをメンバーとして並べます。オプション名のハイフンは下線で書き（`--style-from` は `style_from`）、フラグは `true`、繰り返すオプションはリストにします。使えるのは `documents` の `rows`・`columns`・`sheets`・`slides`・`shapes`・`images`・`cells`・`format`・`links`・`notes`・`validations`・`conditional-formats`・`drawings`・`tables`・`values` です。文書と書き込みの有無は手順書全体で決めるため、`document`・`proposal`・`adopted`・`dry_run`・`base` は手順に書けません。数値は、書いたとおりの文字でオプションに渡ります（`name: 2026.10` は `--name 2026.10` と同じ）。
- **前の手順の結果の参照**: 値を `$<手順の番号>.<応答のメンバー>` と書くと、その手順の応答の値（文字列・数値・真偽値）に置き換えます（メンバー名は英字で始まります。`$100` や `$1.50` はそのままの文字です）。たとえば表を置いた手順の `table.range` を、次のテーブル化の `range` に渡せます。
- **値の編集**: `command: values` の手順には `edits` と `reason`（必要なら `actor`）だけを書きます。シートは各editの `sheet` に書きます。editの中で参照に置き換えるのは、対象を示す `sheet`・`cell`・`shape`・`element` だけです。`before`・`after` は、`$1.a` のような文字も書いたとおりの値になります。`base` と `source_sha256` は、前の手順までを反映した文書から入るので、ハッシュを読んで写す手順が要りません。
- **全部か、何もなしか**: 実行前の文書フォルダを控えておき、どれかの手順が拒否されたら控えに戻して `step_failed` を返します。`error.step` が手順の番号、`error.command` がコマンド名、`error.error` がその手順が単独で返す拒否と同じ内容、`error.completed` が通った手順の数です。行・列の挿入と削除だけの手順書でなければ、最後の手順の後に、記録されている変更全部を原本の写しに書いて試します。手順ごとには書けても全部を合わせると書けないときは、書けなくなった手順を `writeback_refused` で拒否します。`--dry-run` は全手順を実行してから控えに戻します。
- **応答**: `steps` に各手順の応答（`step`・`command` と、そのコマンドの応答）を並べ、最後に文書の `check` と `next_actions` を付けます。全手順が `unchanged` なら、全体の `state` も `unchanged` です。一度に実行できるのは100手順までです。

## 表の追加

`documents tables add <文書ID> --sheet <シート> --at <左上のセル> --values <ファイル> --reason <理由>` は、見出し行とデータ行からなる表を、罫線つきでシートに置きます（候補は `<文書ID> --proposal`）。

```yaml
columns: [品名, 数量, 備考]
rows:
  - [りんご, 2, 国産]
  - [みかん, 10.5, null]
```

- **置き方**（応答の `room`）: 範囲が空いていれば、シートが使っている行・列の外でも、行を足さずにそのセルに入れます（`free_cells`）。範囲に値・結合・テーブル・図形があれば何も書かずに `range_occupied` で拒否し、重なるセル（先頭10件）・結合・テーブル・図形と、空いている位置 `free_at`（値・結合・テーブル・図形のどれよりも下）を返します。左上のセルと大きさで置かれた図形（`oneCellAnchor`）と、シート上の位置で置かれた図形（`absoluteAnchor`）は、標準の列幅・行の高さで何セル分かを見積もって重なりを判定します。`--make-room` を付けたときだけ、表の行数+1行を `--at` の行に挿入して置きます（`rows_inserted`）。挿入は行全体なので、横に並ぶ別の表や図形も下へずれます。`--at` の行より上から始まる結合・テーブル・図形と、セルと一緒に動かない図形は、行を挿入しても範囲に残るので、`--make-room` を付けても拒否し、`not_moved` に示します。Excelのテーブルのすぐ下の行への `--make-room` も、挿入した行がテーブルの行になるので同じく拒否します（1行空けて置きます）。
- **書式**: 既定は表全体に細い罫線、見出し行は太字・塗り（D9D9D9）・中央揃えです。`--like <範囲>` には既存の表の見出し行と最初のデータ行（2行）を指定し、その書式を見出しと各データ行に写します。列数が違うときは、新しい表が狭ければ左の列から使い、広ければ足りない列に右端の列の書式を使います。見出しを横に結合した表（方眼紙の様式）を指定すると、結合も写し、新しい表の見出し1つが結合1つ分の列を使います。下の行まで結合したセルを含む表は指定できません（`invalid_range`）。条件付き書式と入力規則も写し、リンクとメモは写しません（`clear_links`・`clear_notes` で外します）。挿入した行は隣の行の書式・高さ・入力規則・条件付き書式を引き継ぎません（規則は `clear_validations`・`clear_conditional_formats` で外します）。既定の書式では、空いているセルにもとからある文字色・表示形式などは残ります。
- **記録の形**: 行の挿入（`insert_rows`）、値（`value_edits`）、書式（`format_cells` または `copy_cells`）として記録します。どこかで拒否されたら何も残しません。`--id` は操作IDの先頭で（`<id>-rows`・`<id>-borders` など）、位置・見出し・値・`--like`・`--reason` が同じで、置いたセルがその値のままなら、同じ `--id` の再実行は `unchanged` を返します。どれかが違えば `operation_id_conflict` で拒否します。
- **制限**: 一度に置けるデータ行は500行まで。数式は置いた後に `documents values` で入れます。VBAを持つブックでは、`--make-room` で行を挿入する配置を `vba_not_updated` で拒否します。利用者がマクロを確認して了承したら `--vba-unchanged` を付けます。

## 表への記録の追加

`documents tables append <文書ID> --sheet <シート> --header <見出し行> --values <ファイル> --reason <理由>` は、表の最後の記録の下に記録を足します。値は見出しの文字で指します。

```yaml
- {品目: もも, 数量: 4, 単価: 200}
- {品目: なし, 数量: 5, 単価: 80}
```

- `--header` は見出し行の範囲（1行）で、すべての見出しが重複しない文字列か数値（`2024` など）であることが条件です。方眼紙のように結合した見出しは、結合の左上のセルの文字が見出しで、記録の値はその列（結合の左上）に入ります。結合の途中から始まる範囲も、その結合の見出しとして読みます。見出しが下の行まで結合されているときは、結合の最後の行を見出しの最後の行とします。記録は、見出しの下に、その列がすべて空の行の手前まで続くものとして数えます（縦に結合した記録は、結合の最後の行まで）。見出しがExcelのテーブルの見出し行なら、テーブルの最後のデータ行（集計行の手前）までを記録とします。
- 最後の記録の直後に行を挿入し（`insert_rows`）、値を見出しの列に入れます。書式は最後の記録から写り、その行に結合があれば新しい行にも作ります。最後の記録が、2つ以上の欄を同じ行範囲で縦に結合した複数行の記録なら、新しい記録も同じ行数で作り、値を先頭の行に入れます。最後の記録の書式や結合が、挿入した行に引き継がれないもの（書式元のない行の挿入、`copy_cells`、`format_cells` の結合・解除で付けたもの）なら、記録ごとに `copy_cells`（`<id>-like-<番号>`）で写します。表の下の内容は下へずれます。
- Excelのテーブルに足した記録は、テーブルの範囲とフィルターに入ります。`documents rows insert`・`rows move` でテーブルのすぐ下に挿入した行も、テーブルの列に値か数式を入れると、Excelで入力したときと同じくテーブルの行になります（集計行のあるテーブルの下は除く）。
- 最後の行が上の記録を合計する数式（`SUM`・`SUBTOTAL` など）の行なら、合計に入らない記録になるので `total_row` で拒否し、`error.row` にその行、`error.totals` に数式を返します。合計の行の上に `documents rows insert --before <その行>` で挿入し、合計の範囲を `documents values` で直します。小計の下に消費税・値引き・合計の行が続くときは、最初の合計の行（小計）を示します。合計の数式がなく、最初の文字列が「合計」「計」などの行の下に足したとき、合計の行のすぐ下にある注記（1つの欄だけに値のある行）の下に足したときと、ほかの数式が前の最後の記録までを読んでいて新しい記録が入らないときは、記録したうえで応答の `warnings` で知らせます。
- 見出しだけの表に足す最初の記録は、値をそのままの型で入れ、見出しの太字・塗り・配置は写さず、罫線と横の結合だけを見出しに合わせます。見出しのすぐ下に書式だけを整えた空の行があれば、その行の書式を写します。
- 同じ `--id` の再実行は、見出し・記録・`--reason` が同じで、足したセルがその値のままなら `unchanged` を返し、違えば `operation_id_conflict` で拒否します。VBAを持つブックでは `vba_not_updated` で拒否し、利用者がマクロを確認して了承したら `--vba-unchanged` を付けます。
- 記録に書かなかった見出しの列は空にします。どの記録にも書かなかった列で、最後の記録がその列に数式を持つときは、セル範囲のコピーと同じ扱いで相対参照をずらした数式を新しい行に入れ、応答の `formulas_carried` に見出しを返します。最後の記録のその列に配列数式・スピル・What-Ifデータテーブルがあるときは `not_editable` で拒否するので、その見出しに値か `null`（空のまま）を書きます。
- 表にない見出しは `unknown_heading` で拒否し、`error.headings` に表の見出しを返します。値の型は行の挿入と同じく列の既存値に揃え、揃えられなければ拒否します。
- 一度に足せる記録は500件までです。行の挿入と数式の写しは、まとめて記録するか、何も記録しないかのどちらかです。

## 番地と行番号の数え方

セルの番地・行番号・列名は、どのコマンドでも「シートにいま表示されているもの」で指定します。記録済みの行・列・セルの操作の後の番地で、`documents values` の `cell`、`rows`・`columns` の位置、`documents format`・`cells`・`tables`・図形の配置の番地、`extraction-read` のセルの番地、描画した画像、exportしたブックで同じです。

- `documents extraction-read`（`--out` なし）は、セルを今の番地・今の値・今の数式で返します。数式の参照は操作の後の番地で、編集した数式と新しい数式も返します。式を変えていない数式の `value` は原本に保存された結果です。編集した数式・新しい数式と、計算の元のセルが変わった数式（ほかの数式を通じて変わるものと、名前や `INDIRECT` のように計算の元が式から分からないものを含む）は、Excelが計算するまで結果がないので `value` は `null` です。変更を記録した文書では、変更が書き出せないとき（`check` が理由を示す）と、原本が取り込みの後に変わったときは、どの数式も `null` です。削除した行・列のセルと空にしたセルは返さず、値を入れた空のセルと挿入した行・列のセルを返します。複製・追加したスライドとシートも返し（`--sheet` に操作IDかシート名）、削除したものは返しません。表示形式も操作の後のもので、書き出すブックと同じです。セルの `font`・`style` は原本のもので、記録した書式は適用するまで載りません。各シートの `merges`・`tables`・`links`・`comments`・`validations`・`conditional_formats`・`drawings` も書き出すブックと同じで、位置と規則の数式は操作の後のもの、記録した操作が付けた・外したものも反映します（追加した図形・画像は、適用して再importするまで載りません）。テーブルの列名での参照（`品目表[単価]`）は、見出しを変えても適用するまで原本の列名のままで、テーブルの途中に入れた見出しのない列に書き出しが付ける `Column1` などの見出しも載りません。`--out` で書くファイルは原本の抽出そのもので、原本の番地のままです。
- CLIは、値の編集を原本の番地（`cell`）か、挿入した行・列のセルの要素（`element`）に読み替えてから検証し、`mappings.yml` の `value_edits` には読み替えた後の形で記録します。後から行・列の操作を足しても、記録した編集の対象は変わりません。`cells copy`・`rows move`・`tables append` が記録する値の編集も同じ形です。
- 行・列のキー（原本の行 `r15`、挿入した行 `<操作ID>-<番号>`）と要素ID（`cell_r15_C`、`cell_<操作ID>-1_C`）は行・列・セルそのものの名前で、操作の前後で変わりません。
- `documents search` は原本の抽出を読むので、ヒットの行・番地・値は編集の前のものです。編集した文書では、文書の `state.detail` がそのことを示します。

## テーブルへの変換

`documents tables convert <文書ID> --sheet <シート> --range <範囲> --reason <理由>` は、セル範囲をExcelのテーブルにします。`mappings.yml` の `operations` に `make_table` を記録し、exportの最後に出力へ当てます。

- 範囲の1行目を見出し行として、列名を見出しのセルから取ります。見出しは数式でない1行の文字列で、大文字小文字を区別せずに重複しないことが条件です。データ行が1行以上要ります。
- テーブルの定義（`xl/tables/table<n>.xml`）を新しく作り、シートに関連づけます。IDはブック内の最大値の次、名前は `--name`（ブック内のテーブル・名前の定義と重複不可）か、空いている最初の `Table<n>` です。フィルターを付け、スタイルは `--style`（省略時 `TableStyleMedium2`、`none` でスタイルなし）です。
- セルの値・数式・書式は変えません。書き込みの後、値が変わっていないことと、テーブルがその範囲で読み戻せることを確かめます。
- 結合セルを含む範囲、同じシートの別のテーブルと重なる範囲は拒否します。
- シートのフィルター（オートフィルター）が同じ見出し行で範囲に収まるときは、絞り込みの条件ごとテーブルのフィルターに移します。範囲からはみ出すフィルターがあれば拒否します。
- 範囲は、それより前に記録した行・列の操作の後の番地です。後に範囲の内側へ挿入した行・列と、すぐ下に挿入して値を入れた行は、テーブルに含めます。見出し行やすべてのデータ行の削除、見出しを付けない列の挿入のように、テーブルが成り立たなくなる操作は、記録の前に `structural_edit_unsupported` で拒否します（列には `--values` で見出しを付けて挿入します）。

```yaml
operations:
  - {id: make-table-1, kind: make_table, sheet: 概要, reason: 一覧をテーブルにする, range: "A11:C14", name: Items, style: TableStyleLight9}
```

## 文字の一部の書式

`documents values` のeditに `font.range` を書くと、文字列の値の一部だけにフォント名・サイズ・色・太字・斜体・下線・取り消し線を指定できます。対象はExcelのセルと図形の文字、Word・PowerPointの段落・表のセルです。

```json
{"sheet": "概要", "cell": "B3", "font": {"range": {"text": "重要"}, "after": {"color": "FF0000", "bold": true}}}
```

- 範囲は文字列そのもの（`range.text`）で指します。本文に1か所だけあれば位置は不要で、複数あれば `range_mismatch` を返し、`error.found_at` に各出現の開始位置を示します。`range.start`（0始まりの文字数、Unicodeのスカラー値）を足すと、その位置の文字列が `range.text` と一致することを照合します。位置の数え間違いを、記録の前に検出するための指定です。
- `before` は書きません。全体のフォント編集（`before` と `after`）とは別の形で、`bold`・`italic`・`underline`・`strike` は範囲の編集でだけ指定できます。
- 1つの値の複数の範囲は、範囲ごとのeditを1つの要求に並べます。範囲は、同じ要求の前のeditで変えた後の文字で数えます。範囲のedit以外で同じ対象を2回書くと `duplicate_target` です。
- 記録した範囲は、その要素のフォントの `ranges`（`start`・`end` と指定した項目）に保存され、`documents elements-read` で確認できます。原本の値を表す `latin`・`size`・`color`・`runs` は変わりません。
- exportは、全体のフォント編集を書いた後に、範囲の境目でrunを分けて書式を書き込みます。Excelのセルは、そのセルだけのリッチテキスト（`inlineStr`）になり、同じ共有文字列を使うほかのセルは変わりません。範囲に入るrunが書式を持たないときは、セルのフォントを引き継いだうえで指定を重ねます。書き込みの後、値と文字が変わっていないことを読み戻して確かめます。
- 範囲のある値の文字列は変更できません（`partial_format`）。同じeditに `font: {"clear_ranges": true}` を書いて範囲をすべて外し、指定し直す範囲は同じ要求の後のeditに書きます。
- フィールド・画像・改ページを含むrunの途中で終わる範囲、旧バージョン向けの複製を持つ文字は、runを安全に分けられないため `writeback_refused` で拒否します。

## テキストボックス・図形の追加

Excelのシートには、`documents drawings add <文書ID> --sheet <シート> --from <左上のセル> --to <右下のセル> --text <文字> --reason <理由>` でテキストボックスや図形を追加します（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run` は行の操作と同じ）。

- `--geometry textBox|rect|roundRect|ellipse`: 既定は `textBox`。テキストボックスは既定で塗り・枠線なし、図形は既定で塗りなし・黒の枠線（0.75ポイント）です。`--fill <RRGGBB>|none`・`--line <RRGGBB>|none` で変えます。
- 文字は `--text` で渡し、改行ごとに段落になります。書式は `--font-name`・`--font-size`・`--font-color`・`--bold`・`--italic`・`--underline`・`--strike`、位置は `--horizontal`・`--vertical` です。図形スタイルを持たない図形の文字がテーマの明るい色にならないよう、色を省くと黒で書きます。
- 角のセルは、それより前に記録した行・列の操作の後の番地です。画像の追加と同じく左上のセルと一緒に動き、大きさを保ちます（`editAs="oneCell"`）。同じシートに追加した画像より上に、記録順に描きます。
- 応答の `overlaps` に、追加する範囲と重なる原本の図形・画像のIDを返します（グループの中の図形と、削除済みの図形は除く。重なりがなければ空の配列）。重なりは拒否せず、判断は呼び出し側に委ねます。
- 追加した図形は、exportを適用して再importするまで本文に現れません。適用後は原本の図形として抽出され、文字は `documents values` で編集できます。

```yaml
operations:
  - id: add-drawing-1
    kind: add_drawing
    sheet: 概要
    reason: 注記を追加
    geometry: textBox
    anchor: {from: {cell: J2}, to: {cell: M5}}
    text: "注意\n確認済み"
    font: {size: 14, color: FF0000, bold: true}
```

## 画像の差し替えと図形の削除

Excelの原本にある画像は、`documents images replace <文書ID> --sheet <シート> --drawing <抽出のdrawingsのID> --asset assets/<ファイル>.png --reason <理由>` で表示する画像を差し替えます。原本の画像・図形・コネクタ・グループは `documents drawings delete <文書ID> --sheet <シート> --drawing <抽出のdrawingsのID> --reason <理由>` で削除します（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run` は行の操作と同じ）。差し替えの対象は抽出の `drawings` で `kind: picture` のものだけで、ほかは `invalid_operation` で拒否します。

- 削除は、図形の文字を本文から除き、応答の `deleted_text` に図形のIDと原本の文字を返します。グループは中の図形ごと削除します。グループの中の図形だけを削除することもできます。
- コネクタがつながっている図形の削除は `invalid_operation` で拒否し、`error.joined_connectors` にコネクタのIDを返します。行き先のない接続を残さないためで、先にコネクタを削除します。
- グラフ（グラフのパーツと系列の参照を持つ）とフォームコントロール（リンク先セルを持つ）、それらを含むグループの削除は拒否します。Excelで削除して再importします。
- 削除の取り消し（`documents operations remove`）で、図形は文字ごと本文に戻り、削除前の文字の編集が当て直されます。

- 差し替えは画像の枠（位置・大きさ）、トリミング、回転を保ち、枠の中の画像だけを入れ替えます。応答の `replaced` は差し替え前の画像、`image` は新しい画像で、どちらも `asset` と `size`（ピクセルの幅と高さ。PNG以外は `null`）を持ちます。縦横比が1%を超えて変わるときは `stretched: true` を返すので、`documents drawings place` で枠を合わせます。SVGを併せ持つ画像はSVGを外し、リンクされた画像は拒否します。
- 本文では、差し替えた画像の要素は新しい画像の `asset` だけを書き、差し替え前の画像のOCR・構造解釈の読み取りは書きません。差し替え先が原本にある別の画像（`assets/image-002.png` など）なら、その画像の読み取りを書きます。削除した画像の要素は本文から消えます。
- 画像を抽出のIDで指すため、行・列の操作の前後どちらで記録しても同じ結果になります。行・列の削除と一緒に削除される画像には書き込まず、記録時点で削除済みの画像は `target_not_found` で拒否します。
- exportは、どの図形からも使われなくなった画像のリレーションシップと、ブックのどこからも参照されなくなった画像ファイルを出力から除きます。
- 複製したシートの画像も、複製先のID（`xl/drawings/drawing-<操作ID>.xml#<番号>`）で同じように扱えます。複製元に記録した差し替え・削除は複製先にも記録されます。

```yaml
operations:
  - {id: replace-image-1, kind: replace_image, sheet: システム構成図, reason: 構成図を更新, drawing: "xl/drawings/drawing4.xml#113", asset: assets/system-v2.png}
  - {id: delete-drawing-1, kind: delete_drawing, sheet: システム構成図, reason: 旧ロゴを削除, drawing: "xl/drawings/drawing4.xml#114"}
```

## 図形の配置

Excelの図形・画像・グループ・グラフ（グループの外にあるもの）は `documents drawings place <文書ID> --sheet <シート> --drawing <抽出のdrawingsのID> --reason <理由>` で動かします（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run` は行の操作と同じ）。フォームコントロールは拒否するので、Excelで動かして再importします。

- `--from <セル> --to <セル>`: 左上の角と右下の角のセルで位置と大きさを決める（`images add` と同じく、各セルの左上の角に置く）。セルは、それより前に記録した行・列の操作の後の番地です。
- `--width <ポイント> --height <ポイント>`: 左上の角（`--from` のセル、省略時は今の位置）から、この幅と高さにする。セルの境目に合わない大きさを指定でき、列幅・行の高さが後から変わっても大きさは変わらない。exportはアンカーを左上のセルと大きさで持つ形（`oneCellAnchor`）に書き換え、図形・グループ自身の大きさも合わせる。以後は `oneCell` と同じく左上のセルと一緒に動く。`--to`・`--placement` とは併用できず、シートに固定された図形（`absoluteAnchor`）は拒否する（`--from` と `--to` で2つのセルに合わせてからなら指定できる）。
- 左上のセルと大きさで持つ図形（`oneCellAnchor`。`--width`・`--height` で大きさを決めた後の図形など）とシートに固定された図形（`absoluteAnchor`）に `--from`・`--to` を指定すると、2つのセルに固定する形（`twoCellAnchor`）に書き換える。`--placement` も指定しなければ、これまでの動き方（`oneCell` か `absolute`）を保つ。角を決めずに `--placement` だけで別の動き方に変えることは `writeback_refused` で拒否する。
- `--placement twoCell|oneCell|absolute`: その後に記録した行・列の操作で、セルに合わせて移動とサイズ変更をするか（`twoCell`）、移動だけか（`oneCell`）、動かないか（`absolute`）。Excelの図形の書式設定の「プロパティ」と同じです。行を挿入する前に画像・グループを `oneCell` にすると、挿入した行で伸びません。

exportは、その図形のアンカーを原本から記録順に追い、前の操作では元の配置設定で、後の操作では新しい配置設定で動かします（Excelで途中で配置設定を変えた場合と同じ）。グループの中の図形はグループと一緒に動くため拒否し、`error.message` にグループのIDを示します。記録した行・列の削除で一緒に削除される図形（セルに合わせて移動とサイズ変更をし、削除する範囲に収まるもの）は `target_not_found` で拒否します。配置の後に記録した行・列の削除は、Excelと同じく配置した位置と配置設定で図形を一緒に削除するかを決めます（配置で削除する範囲の外へ出した図形は残り、範囲の中へ入れた図形は削除され、本文から文字も消える）。`--placement twoCell` はExcelと同じく `editAs` を書かずに保存します。動かした図形（グループならその中の図形）に接続した線は自分の位置に残るため、応答の `joined_connectors` に示します。必要なら同じコマンドで線も動かしてください。操作は `mappings.yml` の `operations` に `place_drawing` として記録します。

```yaml
operations:
  - {id: place-1, kind: place_drawing, sheet: システム構成図, reason: 写真を伸ばさない, drawing: "xl/drawings/drawing4.xml#113", placement: oneCell}
```

## セル範囲のコピー

`documents cells copy <文書ID> --sheet <シート> --range <範囲> --to <写し先の左上のセル> --reason <理由>` は、Excelの「コピーと貼り付け」と同じく、範囲を同じシートの別の場所へ写します（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run` は行の操作と同じ）。範囲と写し先は、それより前に記録した行・列の操作の後の番地です。

- 値と数式: 値の編集（`value_edits`、`actor` は `documents cells copy`）として記録し、本文の写し先にすぐ表示します。数式は相対参照を写した距離だけずらし（`$` の付いた参照はそのまま）、写し先の空のセルには新しい数式として入れます。記録済みの行・列・セルの操作があれば、写した数式は最後の操作の後のセルの位置で書き（`written_after`）、後の操作だけが参照を動かします。このとき原本の数式のあるセルへの貼り付けは `not_editable` で拒否します。値のあるセルへ数式を、数式のあるセルへ値を写す場合と、結合の左上以外のセルへ写す場合は `not_editable` で拒否します。原本で数値のセルへ文字列を、文字列のセルへ数値を写すなど、値の型が変わる場合は `value_type_mismatch` で拒否します。型の違うセルを範囲から外すか、`--formats-only` で書式だけを写します。原本で空のセルや挿入したセルにARPで入れた値・数式なら、先に `documents values` で空にすれば写せます。原本が値・数式を持つセルはExcelで編集します。
- 書式・結合・リンク・メモ・入力規則・条件付き書式: `copy_cells` 操作として記録し、exportの最後に当てます。文字ごとの書式とふりがなも、写し先が同じ文字列になるセルへ写します。写し先のものは、記録済みの操作で付けたものも含めて置き換え、写し先の一部だけにかかる結合は `writeback_refused` で拒否します。相対参照のある入力規則・条件付き書式は写し先から書いた別の規則にし、参照の変わらない入力規則は規則の範囲を広げます（Excelと同じ）。後の操作で写し先の途中に行・列・セルが挿入・削除されると、写したものはそれぞれのセルと一緒に動きます。写し先の途中かすぐ後ろに挿入した行・列・セルは、Excelと同じく、書式元のセルに写した書式・入力規則・条件付き書式を受け継ぎます（写した結合を受け継ぐのは、書式元の行の結合も作る行の挿入だけです）。文字ごとの書式は、コピー元のものをexportのときに写します。コピーの後にコピー元の文字の一部の書式を変えると、文字列が同じ写し先にも付きます。コピー元の範囲の内側に行・列・セルを挿入・削除する後の操作は、`writeback_refused` で拒否します（コピーをその後に記録し直す）。
- 範囲と写し先は重なってもかまいません。写すのは、コピーの前にあったものです。
- 配列数式・スピル・What-Ifデータテーブルが値を入れるセルは、値と数式を写せないため `not_editable` で拒否します（`--formats-only` では写せます）。書式の異なる部分にまたがって文字列が変わる写し先は、`documents values` と同じく `writeback_refused` で拒否します。
- 範囲が結合を途中で切るときは、結合全体まで広げて写し、応答の `range_widened` に示します。`--to` には写し先の範囲も書けますが、大きさが違えば `invalid_range` で拒否します。
- `--values-only` は値と数式だけ、`--formats-only` は書式・結合・条件付き書式だけを写します（Excelの「形式を選択して貼り付け」の書式と同じ）。写し先のリンク・メモ・入力規則は残ります。応答の `values` は記録した値の編集の件数、`operation` は記録した `copy_cells` 操作です。

```yaml
operations:
  - {id: copy-1, kind: copy_cells, sheet: 一覧, reason: 記録の形を写す, range: "A6:L7", to: A21}
```

## リンク・メモ・入力規則・条件付き書式

Excelのセルが値と書式のほかに持つものは、次のコマンドで付けたり外したりします（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run` は行の操作と同じ）。範囲（`--range`、メモは `--cell` とも書ける）は、それより前に記録した行・列の操作の後の番地です。操作は `mappings.yml` の `operations` に記録し、試し書きと `check` と同じ検証に通った場合だけ書き込み、exportの最後に出力へ当てて読み直して確かめます。後に記録した行・列・セルの操作では範囲がセルと一緒に動き、入力規則と条件付き書式はExcelと同じく範囲の中や直後に挿入した行・列にも広がり、その数式の参照もセルと一緒に動きます。範囲の一部から規則を外しても、残るセルの条件は変わりません。本文の値は変わりません。結合に隠れたセル（左上のセル以外）だけを指定すると `merged_non_anchor` で拒否し、結合の範囲を `error.merge` に示します。

- リンク: `documents links set <文書ID> --sheet <シート> --range <範囲> (--location <シート!セルまたは名前> | --url <URL>) [--tooltip <文字>] --reason <理由>`（`set_link`）。ブックにないシートや名前、セルや範囲として読めない場所は拒否する。シートは `sheets rename` の前の名前でも受け付け、変えた後の名前で書く。空白などで引用符が要るシートの名前は、付けずに指定しても付けて書く。`--url` は、原本の同じシートに同じURLのリンクがある場合を除き、`.arp/config.yml` の [`external_references`](../guides/repository-layout.md) が `allow` のときだけ使え、既定では `validation_failed` で拒否する。`#` で始まるブックの中の場所は、`--url` でなく `--location` で指定する。範囲にかかるリンクは置き換え、範囲の外のセルのリンクは残す（結合したセルのリンクは、左上のセルが範囲にあれば結合の全体から外す。`links clear` も同じ）。セルはExcelと同じく下線とリンクの色になる。`documents links clear`（`clear_links`）は範囲にかかるリンクを外し、リンクの見た目（下線とリンクの色）だけを外す（Excelの「リンクの削除」と違い、罫線などの書式は残す）。セルに表示する文字は `documents values` で変える。
- メモ: `documents notes set <文書ID> --sheet <シート> --cell <セル> --text <文字> [--author <作成者>]`（`set_note`）は、セルにメモを付けるかメモの文字を置き換える（メモの部品がなければ作る）。`documents notes clear --range <範囲>`（`clear_notes`）は範囲のメモを削除する。スレッドコメントのあるセルは `writeback_refused` で拒否するので、Excelで編集する。
- 入力規則: `documents validations set <文書ID> --sheet <シート> --range <範囲> ...`（`set_validation`）。範囲を既存の入力規則から外したうえで、`--list <a,b,c>`（ドロップダウンの項目。前後の引用符を含めて255文字まで。`"` は2文字と数える）、`--source <=$J$1:$J$5>`（項目を並べたセル）、`--type whole|decimal|date|time|text-length --operator <比較> --value1 <値> [--value2 <値>]`、`--formula <=数式>` のどれかを付ける。`--operator` を省くと `between`。値は、数、日付（`2026/01/02`）、時刻（`09:30`）をそのまま書き、セルや数式は `=` を付けて書く（`=$D$7`）。日付と時刻は `DATE(2026,1,2)`・`TIME(9,30,0)` と記録する。`--type` と合わない値、`between`・`not-between` 以外での `--value2` は `invalid_rule` で拒否する。`--allow-blank false`、`--error-style stop|warning|information`、`--prompt-title`・`--prompt`・`--error-title`・`--error` も指定できる。`documents validations clear --range <範囲>`（`clear_validations`）は範囲を入力規則から外し、範囲の外のセルの規則は残す。
- 条件付き書式: `documents conditional-formats add <文書ID> --sheet <シート> --range <範囲> (--formula <=数式> | --cell-is <比較> --value1 <値> [--value2 <値>]) [--fill <RRGGBB>] [--font-color <RRGGBB>] [--bold] [--italic] [--strike] [--number-format <書式記号>] [--stop] --reason <理由>`（`add_conditional_format`）。Excelと同じく、新しい規則はほかの規則より先に評価する。数式は範囲の左上のセルを基準に書く（`=$C5>100`）。`--cell-is` の値は入力規則と同じように書き、文字もそのまま書ける（`通常`。引用符を付けて記録する）。セルの番地や関数にも読める文字は拒否し、数式と文字の書き分けを示す。書式を1つも指定しないと `invalid_rule` で拒否する。`documents conditional-formats clear --range <範囲>`（`clear_conditional_formats`）は範囲を条件付き書式から外す。
- 入力規則と条件付き書式の数式は、Excelが読める式かを記録の前に確かめ、読めない式、ブックにないシートや名前、Excelが規則では受け付けない書き方（配列定数、複数の範囲をカンマや空白でつないだ参照、テーブルの列名での参照、別のブックや `WEBSERVICE` などブックの外に届くもの、255文字を超える式）を `invalid_rule` か `writeback_refused` で拒否する。

比較の `--operator`・`--cell-is` は `between`・`not-between`・`equal`・`not-equal`・`greater`・`less`・`greater-or-equal`・`less-or-equal` です。既存のリンク・入力規則・条件付き書式は抽出結果のシートの `links`・`validations`・`conditional_formats`、メモは `comments` に記録し、`documents extraction-read` で読めます（この版より前に取り込んだ文書は `documents import --force` で取り込み直すと記録されます）。

```yaml
operations:
  - {id: link-1, kind: set_link, sheet: 一覧, reason: 仕様書へのリンク, range: B5, url: "https://example.com/spec"}
  - {id: validation-1, kind: set_validation, sheet: 一覧, reason: 区分を選ぶ, range: "E5:E20", rule: {type: list, formula1: "\"通常,特急\""}}
```

## セルの挿入・削除

Excelのセル範囲は `documents cells insert <文書ID> --sheet <シート> --range <範囲> --shift down|right --reason <理由>` で挿入し、`documents cells delete <文書ID> --sheet <シート> --range <範囲> --shift up|left --reason <理由>` で削除します（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run`・`--vba-unchanged` は行の操作と同じ）。Excelの「セルの挿入」「削除」と同じく、下・上へずらすときは範囲の列の中で、右・左へずらすときは範囲の行の中でだけセルが動きます。動くセルは書式を保ち、列や行の書式だけが付いていた空のセルに入れた値も同じです。

- 書き戻し: 範囲の列（行）の中のセル、そこに収まる結合・テーブル・図形、その中のセルを指す参照は、行（列）全体の挿入・削除と同じに動きます。範囲の列（行）の外のセルと参照は動きません。範囲をまたぐ参照は書いたままにし、削除で端のセルがすべて消える場合は縮めます（`SUM(B5:D5)` から `C5:D5` を削除すると `B5:B5`）。条件付き書式と入力規則は、残る部分、動く部分、挿入したセルに分け、動いた部分の相対参照が別のセルを指すことになる場合は、その部分を新しい位置から書いた別の規則にします（Excelと同じ）。挿入したセルは上（下へずらす場合）または左（右へずらす場合）のセルの書式になります。右へずらす場合と列の挿入では、Excelと同じく左右のセルが同じ辺に同じ線を引く罫線だけを残します。
- 拒否: 範囲の列（行）が一部だけにかかるずらし方は、テーブル・配列数式・What-Ifデータテーブルでは `structural_edit_unsupported`、結合では `writeback_refused` で拒否します（Excelは結合を黙って解除しますが、ARPは解除しません）。範囲を広げるか、結合なら先に `documents format --unmerge` で解除してください。
- 本文: 値はずれた先の行・列にすぐ表示されます。挿入したセルは空で、いま表示されている番地を `documents values` の `cell` に（または、その位置の要素ID `cell_r5_C` などを `element` に）指定して値を入れます。挿入したセルに数式は入れられません（`not_editable`。exportの後にExcelで入れる）。削除したセルの値は本文から除き、応答の `deleted`（`block`・`row`・`column`・`value`）に返します。応答の `moved_values` は位置の変わった値の件数です。ずれたセルが原本の行・列の範囲より先に出る場合は、その行・列の識別IDを足します。表のセルからずれた値は、ずれた先がどの表にも入っていなければ元の表に残ります（Excelで開いた後に読み直したときも表の続きになるのと同じ）。表の途中でセルをずらすと表の記録の行がそろわなくなるため、記録の追加・削除には `documents rows` を使ってください。

範囲は、それより前に記録した行・列の操作の後の番地です。操作は `mappings.yml` の `operations` に `insert_cells`・`delete_cells` として記録し、試し書きと `check` と同じ検証に通った場合だけ、本文と一緒に書き込みます。

```yaml
operations:
  - {id: gap, kind: insert_cells, sheet: 価格, reason: 品目の間を空ける, range: "B3:C3", shift: down}
```

## 操作の種類

`mappings.yml` の `operations` に記録する操作です。どの操作も `id`・`kind`・`reason` を持ちます。「位置で指定」は、それより前の操作の後の番地で対象を指すもので、同じシートの先の操作を取り消すときに妨げになります。「複製に写す」は、シートの複製で写し先にも記録するものです。

<!-- generated:operation-kinds:start -->

| 種類 | 内容 | 必須 | 任意 | 位置で指定 | 複製に写す |
| --- | --- | --- | --- | --- | --- |
| `add_image` | 文書フォルダのassetsのPNG画像を、Excelのシートの2つのセルの間に置く（documents images add） | `sheet`・`asset`・`anchor` | `name` | ○ | ○ |
| `add_drawing` | Excelのシートにテキストボックス・図形を追加する（documents drawings add） | `sheet`・`geometry`・`anchor` | `fill`・`font`・`horizontal`・`line`・`name`・`text`・`vertical` | ○ | ○ |
| `insert_cells`<br>`delete_cells` | Excelのセル範囲を挿入・削除し、他のセルをずらす（documents cells insert&#124;delete） | `sheet`・`range`・`shift` | `vba_unchanged` | ○ |  |
| `format_cells` | Excelのセル範囲の書式（書式のコピー、配置、フォントの太字・斜体・下線・取り消し線、塗りつぶし、罫線、表示形式、行の高さ・列幅、結合）を変える（documents format） | `sheet`・`range` | `bold`・`borders`・`column_width`・`fill`・`from`・`horizontal`・`italic`・`merge`・`number_format`・`row_height`・`shrink`・`strike`・`underline`・`vertical`・`wrap` | ○ | ○ |
| `copy_cells` | Excelのセル範囲の書式と結合を、同じシートの別の場所へ写す（documents cells copy。値と数式は同時に記録するvalue_editsが写す） | `sheet`・`range`・`to` | `formats_only` | ○ | ○ |
| `set_link` | セル範囲にリンクを付ける（documents links set） | `sheet`・`range` | `display`・`keep_format`・`location`・`tooltip`・`url` | ○ | ○ |
| `clear_links` | セル範囲にかかるリンクを外す（documents links clear） | `sheet`・`range` |  | ○ | ○ |
| `set_note` | 範囲の左上のセルにメモを付ける、またはメモの文字を変える（documents notes set） | `sheet`・`range`・`text` | `author` | ○ | ○ |
| `clear_notes` | セル範囲のメモを削除する（documents notes clear） | `sheet`・`range` |  | ○ | ○ |
| `make_table` | セル範囲をExcelのテーブルにする（documents tables convert） | `sheet`・`range` | `name`・`style` | ○ |  |
| `set_validation` | セル範囲に入力規則を付ける（documents validations set） | `sheet`・`range`・`rule` |  | ○ | ○ |
| `clear_validations` | セル範囲の入力規則を外す（documents validations clear） | `sheet`・`range` |  | ○ | ○ |
| `add_conditional_format` | セル範囲に条件付き書式を、ほかの規則より先に評価する規則として足す（documents conditional-formats add） | `sheet`・`range`・`rule` |  | ○ | ○ |
| `clear_conditional_formats` | セル範囲の条件付き書式を外す（documents conditional-formats clear） | `sheet`・`range` |  | ○ | ○ |
| `place_drawing` | Excelの図形・画像・グループ・グラフ（グループの外のもの）の位置・大きさ・配置設定を変える（documents drawings place） | `sheet`・`drawing` | `from`・`from_offset`・`placement`・`size`・`to`・`to_offset` | ○ | ○ |
| `replace_image` | Excelの原本の画像が表示する画像を差し替える（documents images replace） | `sheet`・`drawing`・`asset` |  |  | ○ |
| `delete_drawing` | Excelの原本の画像・図形・コネクタ・グループを削除する（documents drawings delete） | `sheet`・`drawing` |  |  | ○ |
| `insert_rows`<br>`delete_rows`<br>`insert_columns`<br>`delete_columns` | Excelの行・列、またはWord・PowerPoint・HTMLの段落と表の行を挿入・削除する（documents rows insert&#124;delete、documents columns insert&#124;delete） | `sheet`・`at`・`count` | `character_fonts`・`merges`・`style_above`・`style_from`・`style_rows`・`vba_unchanged` | ○ |  |
| `insert_slide` | スライドを複製して、別のスライドの前後へ置く（documents slides insert） | `from` | `after`・`before` |  |  |
| `add_slide` | スライドレイアウトから新しいスライドを作り、別のスライドの前後へ置く | `layout` | `after`・`before` |  |  |
| `delete_slide` | 原本のスライドを、そのノートと本文のページとともに削除する（documents slides delete） | `slide` |  |  |  |
| `move_slide` | スライドとそのノートを、別のスライドの前後へ移動する | `slide` | `after`・`before` |  |  |
| `set_slide_visibility` | スライドショーでスライドを非表示にする（hidden: true）、または表示に戻す（hidden: false） | `slide`・`hidden` |  |  |  |
| `update_shape` | スライドの図形・画像・コネクター・グループ・表の枠の位置・大きさ・回転・塗り・線・名前を変える | `slide`・`shape`・`properties` |  |  |  |
| `add_shape` | 四角形・角丸四角形・楕円・テキストボックス・線を追加する | `slide`・`name`・`shape_type`・`properties` | `text` |  |  |
| `delete_shape` | スライドの本文の文字を持たない図形・画像・コネクター・グループを削除する | `slide`・`shape` |  |  |  |
| `add_picture` | 文書フォルダのassetsのPNG画像を追加する | `slide`・`name`・`asset`・`properties` | `description` |  |  |
| `replace_picture` | 画像の位置・大きさを保ったまま別のPNG画像にする | `slide`・`shape`・`asset` |  |  |  |
| `add_connector` | 2つの図形の接続点を結ぶコネクターを追加する | `slide`・`name`・`connector_type`・`begin`・`end` | `properties` |  |  |
| `move_columns` | Excelの列を別の列の前後へ移動する（documents columns move） | `sheet`・`at`・`count`・`to` | `vba_unchanged` | ○ |  |
| `add_sheet` | Excelの空のワークシートを追加する（documents sheets add） | `name` | `after`・`before` |  |  |
| `copy_sheet` | Excelのワークシートを複製する（documents sheets copy） | `name`・`from` | `after`・`before` |  |  |
| `delete_sheet` | Excelの原本のワークシートを削除する（documents sheets delete） | `sheet` |  |  |  |
| `rename_sheet` | Excelの原本のワークシートの名前を変える（documents sheets rename） | `sheet`・`name` |  |  |  |

<!-- generated:operation-kinds:end -->

## 操作の取り消し

`documents operations list <文書ID>`（候補は `--proposal`）は未適用の操作を記録順に返します。`documents operations remove <文書ID> --id <操作ID> [--base <content>] [--dry-run]` は操作を本文への影響とともに取り消し、`check` と同じ検証に通った場合だけ書き込みます。記録した時点の抽出結果から戻すので、原本がその後に外部で変わっていても取り消せます。その場合の `next_actions` は、残る操作の取り消しか、原本の取り込みです。

- 挿入（`insert_rows`・`insert_columns`・`insert_slide`・`add_slide`）を取り消すと、追加した行・列の値とページを本文から除き、それを対象にした `value_edits` の記録も除きます。`rows insert --renumber` の取り消しでは、下の記録の番号も前の値に戻し、件数を `reverted_numbers` に返します。その後に変えた番号は戻さず、`warnings` に番地を示します。
- セルの挿入（`insert_cells`）を取り消すと、挿入したセルの値と、それを書いた `value_edits` の記録を除き（`removed_values`）、ずらした値を元の位置に戻します。
- 行・列・セルの削除（`delete_rows`・`delete_columns`・`delete_cells`）を取り消すと、削除したセルを、削除する直前の内容で戻します。原本の値（`restored_values`）に加えて、ARPで変えた値・数式・フォント、空のセルや挿入した行・列のセルに入れた値・数式も戻り、その件数を `reapplied_edits` に返します。原本と違う内容は、操作と一緒に `mappings.yml` の `deleted_values` に保存してあります。表の所属は構造解釈から戻します。
- スライドの削除（`delete_slide`）を取り消すと、原本の抽出の値で戻し、`value_edits` の記録（値・フォントの編集）を記録順に当て直します（`reapplied_edits`）。記録の変更前が戻した値と一致しない編集は当て直しません。一緒に取り除かれた行・図形の操作も戻りません。
- 図形の削除（`delete_drawing`）と画像の差し替え（`replace_image`）を取り消すと、図形の文字と画像の要素を本文に戻し、編集を当て直します。
- `cells copy` の操作（`copy_cells`）を取り消すと、書式・結合などと一緒に、写した値と数式も写し先の前の内容に戻し、件数を `reverted_values` に返します。コピーの後に変えたセルは戻さず、`warnings` に番地を示します。`--values-only` のコピーは操作を記録しないので、`documents values` で戻します。
- `documents tables add` が空のセルに書いた値は、罫線の操作（`<--id>-borders`。`--like` では、その最初の操作）を取り消すと、書く前の内容に戻し、件数を `reverted_values` に返します。その後に変えたセルは戻さず、`warnings` に番地を示します。挿入した行に書いた値は、行の挿入の取り消しで一緒に除かれます。
- シートの削除（`delete_sheet`）を取り消すと、本文のページを戻します。原本のセルと図形に入れた値・数式・フォントも戻り、その件数を `reapplied_edits` に返します。そのシートの操作と、その操作で挿入したセルの値は戻りません。
- その他の操作は操作だけを取り除きます。
- 取り消す操作の後の位置で書いた数式の編集（`written_after` がその操作を指すもの）は一緒に取り消し、数式を前の式に戻します（`reverted_formulas`）。後の操作の後の位置で書いた数式が残っていれば（後の操作で削除したセルの数式も含む）`operation_has_dependents` で拒否します。
- 同じシートで後に記録した、位置で指定する操作（[操作の種類](#操作の種類)の表の「位置で指定」）、または取り消す操作が追加したシート・スライド・図形を指す操作（コネクターが結ぶ図形を含む）があれば `operation_has_dependents`（`error.dependents`）で拒否します。スライドと図形の操作では、取り消すと後の操作を書き戻せなくなる場合（位置を指定した後に回転したプレースホルダーの位置の指定など）も同じ形で拒否します。後の操作から取り消してください。存在しない操作IDは `operation_not_found`（`error.operations`）です。

## export候補の描画

`documents render <文書ID> --candidate <exportの出力> --out <新規PNG>` は、export が書いた候補（隣に `.report.json` があり、そのハッシュと一致するもの）のページをPNGに描画します。Excelは `--sheet`（必須）と `--range`（省略時は使用範囲。`--rows` なら指定した行だけを、行が属する表の見出しと一緒に、200行まで）をExcelで（report が `requires_excel_recalculation` の候補は全再計算してから。応答の `recalculated`）、WordとPowerPointはOfficeが保存したPDFの `--page`（スライドは非表示のものも含めた候補での順序）を、PDFはその `--page` をWindowsで描画します。WindowsとデスクトップOffice（Excel、Word・PowerPointの文書ではそのアプリ）が必要です。export は `--out` で書いた候補の変更箇所を同じ方法で描画します（Excelは変更したシートの変更セルの周囲。離れたセルは行ごとに分け、10か所まで。操作を記録したシートと図形の文字を変えたシートは使用範囲。他の文書は先頭から10ページまで。`--no-render` で描画しない）。`render` はそれ以外の範囲やページを描画するときに使います。描画は確認の材料であり、画像を開いて実際に確認した範囲だけを `apply` の `--reason` に記録します。

## シートの追加・複製・削除・名前の変更

Excelのワークシートは `documents sheets add|copy` で追加・複製し、`documents sheets delete|rename` で原本のシートを削除・名前変更します（候補は `<文書ID> --proposal`、`--id`・`--base`・`--dry-run` は行の操作と同じ）。`mappings.yml` の `operations` への追記、本文のページ `content/<シート名>.yml` とlayoutのシートの作成を1回の実行で行い、`check` と同じ検証と試し書きに通った場合だけ書き込みます。

- 追加: `documents sheets add <文書ID> --name <シート名> [--after|--before <シート>] --reason <理由>` は、Excelの「シートの挿入」と同じく空のワークシートを追加します（行の既定の高さは先頭のシートと同じ）。位置を省くと最後に置きます。
- 複製: `documents sheets copy <文書ID> --sheet <原本のシート> --name <シート名> [--after|--before <シート>] --reason <理由>` は、Excelの「移動またはコピー」（コピーを作成する）と同じく、セル・書式・行の高さと列幅・結合・入力規則・条件付き書式・リンク・メモ・図形と画像・印刷設定を写します。複製元のシートを指す数式・入力規則・条件付き書式はコピーを指し、ブックの名前のうち複製元を指すものと複製元のシートの名前（印刷範囲を含む）はコピーのシートの名前として作ります。テーブルはExcelと同じ規則の新しい名前（元の名前とブックのテーブル数+2の番号。セル番地と読める場合は `_` を挟む。例: `Lens3`、`Tab1_3`）になり、コピーの数式の構造化参照もその名前を指します。グラフはコピーの部品（スタイル・色を含む）になり、系列はコピーのシートを指します（Excelと同じ）。複製元を範囲の端に持つ3-D参照（`1月:3月!B2` など）は変えません。本文のページは複製元のページの現在の値（編集済みの値と新しい数式を含む）を写します。複製元に記録した操作のうち[操作の種類](#操作の種類)の表の「複製に写す」にあるものは、コピーにも操作ID `<--id>-<元の操作ID>` で記録し直し、応答の `copied_operations` に返します（取り消すときはそれらを先に取り除く）。
- 削除: `documents sheets delete <文書ID> --sheet <原本のシート> --reason <理由>`（`delete_sheet`）は、Excelのシートの削除と同じく、そのシートを指すほかのシートの数式・入力規則・条件付き書式・グラフの系列・図形とリンクした画像が表示するセル・コントロールのリンク先・データ接続のパラメーターが読むセル・名前と、そのシートのテーブル・シートの名前への参照を `#REF!` にし（3-D参照の端のシートなら、端を隣のシートに移します）、そのシートの名前（印刷範囲を含む）を除き、そのシートだけが使う部品（図形・メモ・テーブル・印刷設定など）も除きます。リンクの参照先はExcelと同じく変えません。本文のページと、そのシートに記録した操作（未適用の名前の変更を含む。応答の `dropped_operations`）・値の編集・位置対応も除きます。最後の表示中のシート、ピボットテーブルが読むシートは拒否します。
- 名前の変更: `documents sheets rename <文書ID> --sheet <原本のシート> --name <新しい名前> --reason <理由>`（`rename_sheet`）は、Excelと同じく、そのシートを指す数式（3-D参照の端と `シート!名前` を含む）・入力規則・条件付き書式・グラフの系列・図形とリンクした画像が表示するセル・コントロールのリンク先・データ接続のパラメーターが読むセル・名前を新しい名前にします（リンクの参照先は変えない）。大文字小文字だけの変更もできます。ピボットテーブルが読むシートは、削除と同じく拒否します。書き戻して取り込み直すまで、読み出しは原本の名前で返し、後の編集の `--sheet` と `sheet` も原本の名前で指します（新しい名前で指すと `sheet_not_found` で、使う名前を返します）。
- 順序: exportは追加・複製を最初に、削除・名前の変更をほかのすべての編集の後に行います。そのため、ほかのコマンド（値・行・書式・複製元・位置）は、名前を変えるシートを原本の名前で指します。削除・名前の変更で空く名前は、exportするまでほかのシートに付けられません。
- 名前と位置: シート名は31文字までで空白だけではなく、`: \ / ? * [ ]` を含まず、`'` で始まらず終わらず、Excelが使う `History` ではなく、ほかのシートと重なってはいけません（大文字小文字を区別しない）。`--after`・`--before` には原本のシートか先に追加したシートの名前を指定します。
- 追加したシートの編集: 値は `documents values` で `sheet` に新しいシート名、`cell` にそのシートの番地（複製では複製元と同じ番地）を指定して変え、行・列・セルの操作、書式、リンク・メモ・入力規則・条件付き書式、画像はほかのシートと同じく `--sheet <新しいシート名>` で記録します。`documents elements-read`・`documents extraction-read`（`--out` なし）・`check` は追加したシートを含めて読みます。`--out` で書く抽出は原本のものなので、追加したシートを含みません。
- 拒否: ピボットテーブル・スレッド形式のコメント・コントロール・埋め込みオブジェクト・SmartArtを持つシートの複製は `invalid_sheet` で拒否します。未適用の操作で追加したシートの複製・削除・名前の変更と、名前を変えたシートの2度目の変更も `invalid_sheet` で、先に取り消す操作を `next_actions` に返します。シートの部品とページは操作IDで名付けるため、数字だけのIDと、適用済みの追加・複製に使ったIDは `invalid_operation_id` です（`--id` を省けば空いたIDを付けます）。「複製に写す」にない操作（行・列・セルの挿入・削除・移動、テーブルへの変換）を記録したシートは複製元にできません（`invalid_sheet`。先に複製するか、その操作を取り除く）。削除するシートの行・列・セルの操作の後の番地で書いた数式がほかのシートに残っていれば `operation_has_dependents` です（先に `documents values` で消す。未適用の削除で除いた数式なら、`error.dependents` の削除を取り消してから消す）。削除するシート自身の数式はシートと一緒に除きます。名前の誤り・重なりも `invalid_sheet`、同じ名前の本文ファイルがあれば `page_exists`、本文ファイルのパスがそのcloneのGitの扱える長さを超えれば `path_too_long` です。
- 取り消し: `documents operations remove` でシートの追加・複製を取り除くと、本文のページとlayoutのシート、そのシートへの `value_edits` も除きます。削除を取り除くと、シートは戻り、原本のセルと図形に入れた値も戻ります（そのシートに記録した操作と、その操作で挿入したセルの値は戻らない）。名前の変更は操作だけを取り除きます。そのシートに記録した操作が残っているとき、または取り消すとなくなる名前を数式・規則・リンクの編集が使っているときは `operation_has_dependents` で拒否します。規則・リンクの操作（`error.dependents`）は後のものから取り消し、数式は `documents values` で変えます。
- 反映後: `apply` は、名前や位置の変わったシートの構造解釈と確認の記録を引き継ぎます。追加・複製したシートはパーサーの仮説になるので、必要なら確認します。
- 応答: 成功時は `state`、`operation`、`sheets`（操作後のワークシートの順序。グラフシートは含まない）、`check`、`next_actions` を返します。追加・複製では `page`（ページID `sheet-<操作ID>`）・`added_pages`・`copied_operations`、削除では `removed_pages`・`dropped_operations`・`dropped_edits`（除いた値の編集の件数）も返します。export reportの `added_sheets`・`deleted_sheets`・`renamed_sheets` に追加・削除・名前を変えたシートを記録します。
- Excelとの違い: Excelはコピーを選択したシートにしますが、ARPは選択中のシートを変えません。`docProps/app.xml` のシート一覧は更新しません（Excelが保存時に作り直す）。

```yaml
operations:
  - {id: cp, kind: copy_sheet, from: 一覧, name: 一覧 (2), after: 一覧, reason: 版ごとの表を作る}
  - {id: memo, kind: add_sheet, name: メモ, reason: 補足を書く}
  - {id: rn, kind: rename_sheet, sheet: 一覧, name: 一覧（旧）, reason: 版を分ける}
  - {id: dl, kind: delete_sheet, sheet: 作業用, reason: 不要}
```

## スライドの追加・削除

PowerPoint文書のスライドは `documents slides insert|delete` で複製・削除します。レイアウトからの追加（`slides add`）、移動（`slides move`）、表示・非表示（`slides hide|show`）、図形の変更（`documents shapes`）の引数は [CLIコマンド・引数一覧](commands.md) と[PowerPointのスライドと図形の操作](../../surface/skills/arp4-edit/references/slide-edits.md)を参照してください。行の操作と同じく、採用済み文書（文書ID）または候補（`<文書ID> --proposal`）を対象に、`mappings.yml` の `operations` への追記と本文のページの追加・削除を1回の実行で行い、`check` と同じ検証と export の事前確認に通った場合だけ書き込みます。

- 追加: `documents slides insert <文書ID> --from <スライド> --after|--before <スライド> --reason <理由>` は、`--from` のスライドを PowerPoint の「スライドの複製」と同じく複製して、指定した位置に置きます。追加したスライドの名前は操作ID（`--id`、省略時は `add-slide-<番号>`）です。本文には `content/<操作ID>.yml` を作り、複製元のページの現在の値（編集済みの値を含む）を写します。複製元にノートがあれば、ノートも複製して `content/notes-<操作ID>.yml` を作ります。追加したスライドの文字は、`documents values` で `sheet` に操作ID、`element` に `documents elements-read` のそのページの要素IDを指定して変えます。行・図形の操作を記録したスライドは複製元にできません（`invalid_slide`）。先に複製してから行・図形を変更するか、`documents operations remove` でその操作を取り除いてください。
- 削除: `documents slides delete <文書ID> --slide slide-<番号> --reason <理由>` は、原本のスライドを、そのノートと本文のページとともに削除します。そのスライドとノートに記録した行の操作と図形の操作も取り除き、応答の `dropped_operations` に操作IDを返します。追加したスライドは削除せず、それを追加した操作を `documents operations remove` で取り除いてください。
- スライドの指定: 原本のスライドは `slide-<番号>`（原本での番号）、追加したスライドは操作IDで指定します。番号は操作後も変わりません。操作は記録順に適用し、先の操作で削除したスライドや後の操作で追加するスライドは指定できません。最後の1枚は削除できません。
- 複製する部品: レイアウト・マスター・画像・動画・ハイパーリンク先は元のスライドと共有し、グラフ（埋め込みブックを含む）・SmartArt・埋め込みオブジェクト・ノートなどそのスライドだけの部品は新しい名前で複製します。コメントは元のスライドへのレビューのため複製しません。セクションは隣のスライドと同じセクションに入ります。
- 削除する部品: スライドとそのスライドからしか参照されない部品（ノート・グラフ・コメント等）を取り除き、セクション・目的別スライドショー・アウトライン表示の一覧からも外します。
- 拒否: 他のスライドのハイパーリンクや動作設定から参照されているスライドの削除と、目的別スライドショーが空になる削除は `structural_edit_unsupported` で拒否します。リンクを PowerPoint で外してから削除してください。操作IDがスライド名・ノート名と重なる場合、数字だけの場合、存在しないスライドを指定した場合は `invalid_slide` です。
- 再実行と競合: `--id` を指定した同じコマンドの再実行は `state: unchanged` を返します。同じIDで設定が違う場合は `operation_id_conflict` です。`--base` と `--dry-run` は行の操作と同じです。
- 応答: 成功時は `state`、`operation`、`added_pages`・`removed_pages`（追加・削除した本文ファイル）、`slides`（操作後のスライドの順序）、`check`、`next_actions` を返します。
- エラーコード: `invalid_document`、`base_changed`、`unsupported_format`（PowerPoint以外の文書）、`source_changed`、`invalid_reason`、`invalid_operation_id`、`operation_id_conflict`、`invalid_slide`、`invalid_layout`（`slides add` の `--layout` がレイアウトにない、または同名が複数）、`ambiguous_document`、`page_exists`、`path_too_long`（追加するスライドの本文ファイルのパスがそのcloneのGitの扱える長さを超える）、`structural_edit_unsupported`、`validation_failed`。

記録される操作は次の形です。`insert_slide` は `after` と `before` のどちらか一方を持ちます。

```yaml
operations:
  - {id: cover, kind: insert_slide, from: slide-1, before: slide-1, reason: 表紙を追加}
  - {id: del-slide-1, kind: delete_slide, slide: slide-3, reason: 不要なスライド}
```

export は出力を読み直し、スライドとノートの順序と文字列が操作と編集どおりであることを確かめてから書き込みます。export report の `slide_order` に出力のスライドの順序を記録します。

## 作業状態

| check/statusのstate | 意味 |
| --- | --- |
| not_imported | 原本はあるが取り込んでいない。`next_actions` を実行する。`reason` があれば、そのままでは取り込めない理由で、`next_actions` はその対処のコマンド（コマンドで済まなければ返さない） |
| needs_record | 候補が未記録、または記録後に変更された。成形したらrecordする。変更していない候補はrecordせずにadoptできる |
| ready_to_adopt | 候補の現在内容の記録があり、現在の検査で採用を妨げる条件がない。adoptで現在版にする |
| needs_review | 採用直後、またはレビュー後に変更された。確認した担当者がreviewする |
| adopted_as_extracted | 抽出したまま採用し（`import --adopt`、変更していない候補のadopt、`supersede` が記録した候補のadopt、applyで書き戻した原本の再抽出）、その後の編集がない。レビュー対象外（一括reviewはskipする）。編集するとneeds_review |
| reviewed | 現在内容のレビュー記録がある。レビュー記録の形式の版が違うレビューは失効し、needs_reviewになる |
| blocked | blockersにsource_missing / source_changed / unresolved_mappings / authority_changedがある |
| invalid | 証跡や文書構造の検証に失敗。errorを確認する |

`check --require-reviewed` は未レビューでも失敗する（adopted_as_extractedも未レビューとして扱う）。status/checkの通常実行では、needs_recordなどの作業途中の状態やblocked自体はコマンド失敗ではない。invalidは失敗する。候補は1文書に1つで、採用するとなくなる。候補を取り込んだ後に採用済み文書を編集すると、候補のbaseと現在データが異なるためauthority_changedになる（候補のadoptが、作り直すコマンドを `next_actions` に返す）。現在の正本だけを見るなら、文書IDに `--adopted` を付ける。

## エラーとスクリプトでの利用

workflowの返信が検証で拒否された場合、`error.draft` は未受理の下書きの版を示します。同じsubmit/validate-replyに `{"draft":"<revision>","set":{"/items/1/name":"修正値"}}` を渡すと、保持した返信に差分を結合して全体を再検証します。`remove` で既存フィールドや配列要素を削除できます。全体が通るまで受理せず、修正後も不正なら最新の下書きを保存します。`draft_conflict` は古い版・異なる版、`draft_missing` は下書きなし、`invalid_draft_patch` は差分構造・操作の不正で、これらは下書きを変更しません。詳しくは [返信の検証と提出](../guides/semantic-workflow.md#返信の検証と提出) を参照してください。

エラーは `error.code/message` を持つ。コードの一覧は [エラーと診断のコード](error-codes.md) にある。どのコマンドでも返り得るのは `invalid_arguments`（CLI引数の構文・値）、`operation_failed`（実行・前提条件）、`validation_failed`（check/statusの全体検証、または編集した結果がcheckに通らない）、`office_conversion_failed`（旧形式のOffice文書の変換の失敗。`stage` に段階 `start` / `open` / `save` / `check` / `unprotect`）、`internal_error`（ARPの不具合。原本やコマンドを直しても解消しない。`message` が原因と、どこまで実行されたかを確かめるコマンドを示す）、`partial_search`（search・search-formatsが不正な文書を除外した。`failed` を確認）、`search_response_too_large`（複数クエリの応答が上限を超える）。messageは診断用で、文字列一致で分岐しない。`operation_failed` など文章だけのエラーのメッセージは、UTF-8境界で最大1024バイトに制限し、`truncated: true` を返す。コードごとの項目を持つ拒否は、通常の応答と同じ16 KiBの上限に収める（上の「拒否の応答」）。

返信の検証失敗（workflowのvalidate-reply/submit/update）は `reply_validation_failed` で、`error.diagnostics` に診断の配列を構造化したまま返す。診断の `path` が返信内の位置、`message` が違反した規則で、返信の値そのものは短いスカラーだけ `value` に添える。応答の上限に収まらない場合は末尾の診断を丸ごと省き、省いた件数を `error.diagnostics_omitted` に返す。診断を途中で切ることはない。submitの拒否は完全な診断をタスクに保存し、`read --pointer previous_error/diagnostics` でページ単位に読める。validate-replyは保存しないため、返された分を修正して再検証する。

- check/statusの一覧は、文書IDと状態だけの行を `documents.<状態>`・`proposals.<状態>` に、それ以上の情報を持つ行と、1件だけの応答の行を `items` に返す。
- 通常diffは平坦な `items` を返し、比較の種類は `summary` のキーで示す。種類が複数ある場合だけ各項目に `comparison` を付ける。`--full` と保存ファイルは元の階層を維持し、`semantic_changes` もそちらにだけある。
- 通常export計画の各配列は `items[].category/value` にまとめ、件数を `summary` に返す。`--full` と保存reportは元の配列を維持する。書き込み応答（`--out` あり）とapplyの `report` は件数の `summary`・`complete` などの書き戻し情報を返し、詳細と変更した部品名（`changed_parts`）は `.report.json` と `--full` にある。
- schemaの全体は `--full` の `schema` にある。通常は `--pointer properties/<名前>` で必要な制約だけを取得する（先頭の `/` は付けても省いてもよい。Git Bashは `/` で始まる引数をファイルパスに書き換えるので省く）。
- `--format json` は既定なので省略できる。
- import/adopt/applyの `proposal`・`document` はプロジェクトルートからの相対パス。exportの `output`・`report` は、フォルダを含む `--out` なら指定のまま、`--out` だけ・ファイル名だけなら決めた `.arp/cache/export/` のパスを返す。
- `doctor` の `limitations`（文章）は `--full` のときだけ返す。`capabilities` は、名前を指定しなければ真偽値と一覧の機能だけを返し、文で説明する機能は `described` に名前を並べる。名前の一部を指定すると該当する機能を説明文ごと返す。
- `--include-hashes` だけでは全件・全値の取得にはならない。保存情報は応答の省略に影響されない。

`spec assign-ids --input <入力> --model <候補> --plan <対応表> [--previous <前回モデル>] --out <採番済みモデル>` で永続IDを採番する。出力モデルと `.ids.json` 台帳を一緒に保存し、次回は --previous を指定する。対応表と分割・統合・廃止の形式は [設計書生成](specifications.md#永続idの採番) を参照。
