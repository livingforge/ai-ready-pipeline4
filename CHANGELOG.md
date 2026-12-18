# 変更履歴

ARP4 の版ごとの変更と、版の扱い方をまとめます。利用者に影響する変更（コマンド、応答、保存形式、スキルとカスタム Agent の内容）を記載します。内部の整理や性能改善は、利用者から見える違いがある場合だけ載せます。

## 版と段階

版は `Cargo.toml` の `workspace.package.version` が正本で、`arp4 --version` と `SOURCE.txt`、操作ログの各記録（`version`）に出ます。

| 段階 | 版 | 意味 |
|---|---|---|
| 試験（現在） | `1.0.0-alpha.N` | 限られた利用者が試す段階。保存形式とコマンドは予告なく変わります。`arp4 doctor` は `release_ready: false` を返します |
| 公開候補 | `1.0.0-rc.N` | 正式公開の受入条件（`docs/development/rust-release-plan.md`、開発用リポジトリ）をすべて記録した段階。保存形式を固定します |
| 正式公開 | `1.0.0` 以降 | セマンティック バージョニングに従います。保存形式とコマンドの非互換な変更はメジャー版だけで行います |

## 互換性と移行

- **試験段階の間は後方互換を持ちません。** 前の版の保存形式を読む分岐や、旧名のコマンド・引数は残しません。この方針は開発用リポジトリの `build/check_compat_policy.ps1` で検査します。
- 例外は `arp4 upgrade` だけです。プロジェクトに前の版が残したスキルとカスタム Agent を、新しい版のものへそろえます。利用者が編集したファイルも区別なく置き換えます。退避はしないので、元の内容は Git から戻します。
- 保存形式が変わった版では、原本から取り込み直します（`arp4 documents import <原本> --force`）。採用・レビューの記録が失効する場合は、その版の項に書きます。
- 機能を廃止するときは、この履歴の「削除」に、代わりの手順とあわせて記載します。試験段階では廃止の予告期間を設けません。正式公開後は、廃止を1つ前のマイナー版で予告します。
- この方針は `1.0.0` の公開時に見直します。

## 保守

作成と保守は R.S. が行います。テスト、CI、実装ルール（`AGENTS.md`）は開発用リポジトリにあり、ソース ZIP には含めません。公開する版は、整形・静的検査・生成文書の整合と、ソース ZIP だけからのビルドと導入を確かめてから出します。不具合と脆弱性の報告先は [SECURITY.md](SECURITY.md) を参照してください。

機能と文書の棚卸しは版を上げるときに行います。`arp4 doctor` の機能一覧（[capabilities.md](docs/reference/capabilities.md)）、コマンド一覧、契約のリファレンスは実装から生成するので、実装にないものは載りません。

## 1.0.0-alpha.1（未公開）

最初の試験版です。2026-08-08 から開発しています。以下は、この版に含まれる主な内容です。

### 文書の取り込みと読み取り

- **CLIの応答とヘルプから、重複する内容と原本の内部の名前を減らしました。** Agentが読む量を減らすための変更で、応答の形が次のとおり変わります。
  - `documents extraction-read`（`--out` なし）は、セルを `{"address": …, "value": …}` ではなく `["A2", "EQ-0001"]` の形で返します。数式・表示形式・そのセルだけのフォントと書式があれば、3つ目にまとめます（`["E4", 1200, {"formula": "B4*C4"}]`）。1ページに入るセルが増えます。印刷設定（`print_settings`）、シートの部品名（`part`）、空の `merges` は返しません。`--full` はこれまでの形ですべて返します。
  - `extraction-read`・`elements-read` の応答は、`base`・`source_sha256` を `value_edit`（値の編集要求の雛形）の中だけに持ちます。編集コマンドの応答は `base` だけを返します（`source_sha256` は編集で変わらないため、要求に書いた値をそのまま使います）。
  - `documents values` の応答は、`written.edits` に `before` を載せず（要求に書いた値です）、常に同じ値だった `layout_status` を返しません。
  - 編集・export・applyの応答は、原本の部品名（`changed_parts`）を返しません（`--full` とexportのreportにあります）。編集と同じコマンドでexportしたとき、exportと同じ内容の `verification` の項目と `export.document_id` を省きます。
  - exportの `summary` は、0件の区分を載せません（載っていない区分は0件です）。
  - 検索の `summary` は、`indexed_at_unix` を `--full` のときだけ、`refreshed_documents` を1件以上のときだけ返します。
  - exportが原本の体裁を保てなかったとき（`form_differences`）の `detail` は、起きた種類の直し方だけを示します。編集の応答の `detail` を短くしました。
  - ヘルプのコマンド一覧（`arp4 documents --help` など）は、各コマンドを1文で示します。詳しい説明は各コマンドの `--help` にあります。`documents --help` は約16,000字から約6,000字になりました。
- **編集コマンド（`documents values`・`rows insert` など）の `--help` が、そのコマンドの説明ではなく `--export` の説明を表示していたのを直しました。**
- **未初期化のフォルダで `docs/` の下の原本を取り込むと、`documents import` が先にプロジェクトを初期化するようにしました。** `documents init` と同じ既定の設定を作り、応答の `initialized` に示します。原本が `docs/` の外にある場合は、これまでどおり `documents init --sources <フォルダ>` が必要です。
- **候補の採用（`documents adopt` と `import --adopt`）を速くしました。** 候補のファイルをコピーせずに、採用済み文書の場所へ移します。ウイルス対策ソフトなどが候補のファイルを開いていて移せないときは採用が失敗し、候補と採用済み文書は元のまま残ります。「採用したが候補の削除だけ失敗した」という状態はなくなりました。
- **registryが引用する文書の候補を `documents adopt` したとき、版の変更で引用箇所が変わった記録を応答の `registry_entries` に返すようにしました。** テキスト形式（Markdown・TXT・CSV・TSV）の原本で、`documents diff --proposal` の `source_impact` が確認を求める変更（引用した段落の変更・削除、同じ見出しの下の追加など）に関わる記録と、それに依存する記録です。根拠と承認はそのまま残るので、応答の `detail` のとおり利用者に伝え、captureし直して `spec registry apply` で確認します。これまでは採用しても何も示さず、旧版を引用した承認済みの記録が変わった本文の上に残ることに気づけませんでした。
- **`documents supersede` が、旧版に採用していない候補があって拒否するとき、候補を採用するか捨てるか、旧版の作業を `--discard` で捨てるかは利用者が決めることだと示すようにしました。** これまでの「採用するか捨ててから」という案内で、Agentが利用者に尋ねずに旧版の原本の変更を捨てることがありました。
- **`documents diff` が表の変更を行ごとに返すようにしました。** 行を追加・削除した表も、表全体の前後ではなく、追加した行（`added`）・削除した行（`removed`）・変わった列（`changed`。どの行かが分かるよう、2列以上の行ならその行全体を `row` に添えます）を返します。版の間でシート名が変わっても、シートの追加と削除ではなく、同じシートの中身の変更とシート名の変更（`title`）として返します。ページで読む応答は内容の変更だけを挙げ、抽出と行・列の識別の記録（`document.yml`・`layout.yml`）の変更は `records_changed` に件数だけを返します（明細は `--full` と `--out`）。
- **apply・supersedeが作った候補を `documents adopt` したときの応答の `state` を、`documents status` と同じ `adopted_as_extracted` にしました。** これまでは `needs_review` を返していました。
- **同じ文書の版違い（`基本設計書v1.0.xlsx` と `基本設計書v1.1.xlsx` など）を、取り込みで候補として挙げ、旧版を文書から外せるようにしました。** `documents import` の応答の `version_candidates` と `documents versions` が、パスの違いが版の表記（`v1.1`・`第2版`・`最新`・`旧`・`(1)`・日付、`旧版`・`old` などのフォルダ）だけの原本を組にして返します。どれが現行かは決めません。`documents supersede <旧版> --by <現行版>` で旧版を記録すると、以後の取り込みは旧版を飛ばします（原本は残ります。`--restore` で取り消し）。旧版の採用済み文書が、取り込み直しでは戻らない作業（記録した構造解釈、レビュー、担当による成形、registryの引用）を持つ場合は、その文書を現行版の文書にします。記録とregistryの引用が現行版の文書IDへ移り、現行版の原本はその候補として取り込まれるので、`documents diff <現行版> --proposal` で版の間の変更を確認できます。この候補はsupersedeが作ったものとして記録されるので、`documents record` なしに `documents adopt <現行版>` で採用できます（採用までは旧版の内容のままです）。旧版の文書IDを読み取り（`view`・`extraction-read` など）に渡すと、取り込みではなく現行版を読むよう案内します。Excelの版違いは、行・列を値で照合して対応付け、行・列の識別IDと構造解釈を引き継ぎます（原本そのものを外部で編集した場合の「1セルの変更まで」の制限は変わりません）。作業を持たない旧版の文書は削除し、`--discard` を付けると作業ごと削除します。別の文書だった組は `documents versions --separate <文書ID>...` で候補から外します。記録は `.arp/versions.yml`（`documents schema versions`）で、Gitで管理します。
- **`spec structure render` の `--image` を省略できるようにしました。** 省略すると `evidence/<文書ID>/<領域ID>.png` に描き、応答の `image_path` がそのパスです。構造解釈の担当 Agent はパスを決めずに描きます（プロジェクトの外の一時フォルダを指定して拒否されることがありました）。
- **`spec structure` のコマンドが文書IDを受け付けるようにしました。** `spec structure read <文書ID>`（`check`・`edit`・`render`・`region`・`review` も同じ）は、その文書の抽出結果と、`documents structure-read` が `.arp/work/structure/<文書ID>.yml` に書いた作業ビューを対象にします。ビューがなければ `structure_view_missing` で `documents structure-read` を案内します。`--extraction`・`--structure` は、別の場所のビューや単独の抽出結果を指すときに使います。`documents structure-save` も `--input` を省くとこのビューを保存します。構造解釈の担当 Agent は文書IDで作業し、原本のファイルを展開して読まないことを定義に明記しました。

- **番号（`cNvPr id`）が重複した図形を含む PowerPoint・Excel の原本を取り込めるようにしました。** これまでは `duplicate visual ID` で失敗していました。PowerPoint は埋め込みオブジェクトの画像にどれも番号0を付けるので、Excel の表などを2つ以上埋め込んだスライドでも起きていました。同じスライド・シートの2つ目以降の図形には空いている番号を割り当てて読みます（原本は変えません）。その図形も ID で編集でき、書き戻した部品には割り当てた番号が残ります。
- **`AUX`・`CON`・`NUL`・`PRN` 列まで使うシートのある Excel の原本を取り込めるようにしました。** これまでは列の名前を Windows の予約名と取り違え、`reserved ID: AUX` で失敗していました。
- **画像や PDF の罫線のない表で、複数の列にまたがる見出しの下の列が隣の列と1つにまとまるとき、取り込みが異常終了していたのを直しました**（`slice index starts at 2 but ends at 1`）。
- **1つの原本の取り込みで ARP の内部エラーが起きても、フォルダの残りの原本の取り込みと採用を続けるようにしました。** その原本は `failed` に `code: internal_error` と原因つきで載ります。ファイルを指定した取り込みも、同じコードのエラーを JSON で返します。
- **旧形式の Office 文書を変換できなかったとき、どの段階で失敗したかを返すようにしました。** コードは `office_conversion_failed`、`stage` は `start`（Office の起動）・`open`（原本を開く）・`save`（保存）・`check`（保存されたファイルの確認）です。`Excel saved no Open XML file` とだけ返していた失敗は、保存されたファイルが IRM・秘密度ラベル・パスワードで暗号化されているのか、空なのか、ほかの形式なのかと、次にすることを示します。
- **旧形式の Office 文書を変換したファイルが IRM・秘密度ラベルで暗号化されるとき、保護を解除して変換を完了できるようにしました。** これまでは、解除する権限があっても変換を拒否していました。`documents convert` に `--unprotect` を付けるか、設定で `protected_originals: unprotect` を選ぶと（取り込み時の変換を含む）、Office がサインイン中のアカウントの権限で解除し、解除した保護を `converted` の `unprotected` に返します。どちらもなければ、これまでどおり拒否します。解除に失敗したときの `stage` は `unprotect` です。
- **文字の大半が輪郭（アウトライン）で描かれたPDFのページを、ページ番号やヘッダーだけがフォントの文字で入っていても、ページの画像からOCRで読むようにしました。** これまではフォントの文字が1つでもあると、輪郭の文字を図（`figure-001.svg` など）として保存し、本文を読み取れませんでした。取り込み済みの文書は `documents import <PDF> --force` で読み直せます。
- Excel・Word・PowerPoint・PDF・HTML・テキスト（TXT・Markdown・CSV・TSV）を取り込み、原本の位置つきで保存します。
- 取り込んだ文書を横断して検索します（日本語の分かち書き、BM25、原本上の位置）。
- **`documents view` の Excel の表示で、描かれない・形の違うものを直しました。** 1周する円弧を使ったユーザー設定の図形が描かれず、4段の矢印のアイコンセットの3段目（右上向き）が横向きの矢印になっていました。
- 表と本文の区分、図形の関係、画像の文字（Windows の OCR と同梱モデル）を構造として読み取ります。
- パスワード・IRM・秘密度ラベルで保護された Office 文書を、利用者の承認を記録したうえで保護を外して取り込みます。

### 編集と書き戻し

- **見出し行の削除や、見出し付きの列の挿入を `documents operations remove` で取り消すと、表の見出しも戻るようにしました。** これまでは値だけが戻り、本文の表の記録のキーが見出し（`品目` など）ではなく列名（`A` など）のまま残っていました。
- **レビューの後に編集を取り消した文書を `documents move` すると、文書が検証に失敗して編集もレビューもできなくなる（`review/formation identity mismatch`）のを直しました。**
- **原本が外部で変わった（または見つからない）文書でも、未反映の操作を `documents operations remove` で取り消せるようにしました。** これまでは `import` が「操作を反映してから」、取り消しが「import してから」と互いを案内し、原本を元に戻すほかに進めませんでした。`import` の拒否は `pending_operations` になり、取り消しから取り込みまでのコマンドを `next_actions` に返します。
- **採用済み文書に編集やレビューが残っているとき、`import` と `documents adopt` がその理由と次の手順を返すようにしました。** これまでは `import` が拒否される `adopt` を案内し、`adopt` は候補が変更されたという違う理由を返していました。`adopt` の拒否は `adopted_document_kept` になり、差分の確認から採用までのコマンドを返します。
- **編集した文書を `documents move` した後に編集を取り消すと、移動しない場合と同じ状態（`adopted_as_extracted`・`reviewed`）に戻るようにしました。** これまでは編集が残っていなくても `needs_review` になっていました。
- **`documents drawings place --width --height` を、既に1つのセルに固定した（大きさを保つ）図形に使ったとき、図形自身の大きさが変わらず、アンカーの大きさとずれていたのを直しました。** 図形自身の大きさも指定した値になります。
- **`documents format --row-height` が、範囲の中でファイルにまだない行（セルを一度も書いていない行）の直後に既にある行が続くと `overlapping row height edits` で失敗していたのを直しました。** 範囲のすべての行に高さを付けます。
- **`documents table convert` が、見出しに `&` や `<` を含む列の名前を `Q&amp;A` のように書いていたのを直しました。** 表の列名は見出しのセルと同じ `Q&A` になります。
- **`documents table convert --name` が `R1C1`・`RC`・`R`・`C` のようなR1C1形式の参照を表の名前として受け付けていたのを、拒否するようにしました。** Excelはこれらを名前として認めません。
- **`documents rows insert` は、Excelで書式元の行の中の結合を追加行にも作るのが既定になりました。** 方眼紙の設計書の表や改訂履歴に足した行が、上の行と同じ欄になります。`--merges` は削除しました。Excelの行挿入と同じく結合を作らないときは `--no-merges` を付けます。応答の `merges_not_copied` も削除しました。書式元の行が、2行以上で1件の記録（複数の欄を同じ行範囲で縦に結合した改訂履歴など）の一部だけなら、応答の `warnings` で記録全体の行を `--style-from` に指定するよう示します。
- **表の最後の記録の直後に足した行へ、表の下端の太線が移るようにしました。** 追加行がその記録の書式を写すとき、記録の下の線が記録の間の線より太い列では、書き戻しで太線を新しい最後の行の下へ移し、元の最後の行には記録の間の線を引きます（上の2つの記録の間の線がそろっている列だけ）。
- **`documents format --from <セル>` の範囲がそのセル（結合）より多くの列にかかるとき、応答の `warnings` で `cells copy --formats-only` と `rows insert --style-from` を示すようにしました。** 1セルの書式を行全体に写すと、改訂内容などの列まで版数の列の中央揃えになっていました。
- **`documents rows insert --values` の応答に `left_empty` を加えました。** 追加した行ごとに、表の見出しがあるのに値を書かなかった列を見出しとともに返し（`{"BD": "備考"}`、2段の見出しは `桁数 / 整数部`）、列の文字で書いた値に見出しの欄の書き漏れがないかを確かめられます。
- **Excelのセルの番地・行番号・列名を、どのコマンドでも「シートにいま表示されているもの」（記録済みの行・列・セルの操作の後のもの）にそろえました。** `documents values` の `cell`、`rows`・`columns` の `--after`・`--before`・`--from`・`--style-from`、`rows move` の行番号が対象で、`documents format`・`cells`・描画した画像・exportしたブックと同じ数え方になります（これまでは原本の番地・行番号）。`values` の `at` は削除しました（`cell` がその意味です）。行を挿入した後の値の編集で番地が1行ずれる失敗（`before_mismatch`、空のセルでは別の行への書き込み）がなくなります。原本の行を位置に関係なく指すには行のキー `r15` を使います。`before_mismatch`・`target_not_found` の `error.moved` は、操作の前に読んだ番地を書いたときに、そのセルが今ある番地 `shown_at` を返します（`address_shows` は削除）。
- **Excelのexportが、書き出したファイルの様式の崩れを `form_differences` に並べ、残っている間は `documents apply` を `form_differs` で拒否するようにしました。** 挿入した行が書式を写した行と書式・左右の罫線・結合で違う箇所（`inserted_row_unlike`）と、行を足す・消す代わりに値を上下のセルへ書いてずらした箇所（`values_shifted_down`・`values_shifted_up`）を、描画した画像を見る前に文字で示します。利用者が求めた違いは `documents apply --form-differences-accepted` で通します。
- **`documents rows insert --renumber <列>` を追加しました。** 通し番号（No・項番）の列を指定すると、追加した行に前の記録の次の番号を入れ、後ろに続く記録の番号を繰り下げます（応答の `renumbered`）。記録の区切りの見出し行はまたぎ、次の表の番号は変えません。番号が数式の列は書かずに知らせます。
- **`documents operations remove <文書ID> <操作ID>` のように、操作IDを文書IDの後に書けるようにしました**（`--id <操作ID>` も使えます）。exportを案内する `next_actions` とエラーは、出力先を書かない `--out`（`.arp/cache/export/` の空いた名前に書く）を示すようにしました。同じ名前を指定して `output_exists` になる再実行を減らすためです。
- **`documents rows insert --values` で、表の見出しと列の文字を混ぜて書けるようにしました**（`- {B: △1.4, 項目名: 消費税額}`）。見出しのない列（表の横の改版マークなど）は列の文字で指定します。見出しの行にない列の文字は、シートが使っている列の範囲でだけ受け付けます。
- **`documents values` の `before` に `""` を書いても、空のセルとして照合するようにしました**（これまでは `null` だけ）。日付書式のセルの `before` も、`after` と同じく `YYYY/MM/DD`・`YYYY-MM-DD` をシリアル値として照合します。
- **`documents rows insert` の書式元の行が複数行の記録を切るときの警告が、`--values` の行から新しい記録の形を読み、合う `--style-from` を1つ示すようにしました。** 記録の下へ結合した列（改訂履歴の版数・改訂日など）に書かない行は上の行の記録の続きとみなし、1件が何行かを数えて、同じ行数で組んだ記録（1行なら、同じ欄を1行に結合した記録。見出し行は書式が違うので選ばない）を示します。続く行が結合の列に同じ値を繰り返していれば、1件を行ごとに書き直していると示し、最初の行にだけ書くよう案内します。これまでは切った記録の行数で入れ直す案内だけでした。
- **スキルの取り込みの手順に、`.arp/config.yml` がないと拒否されたら利用者に尋ねずに `documents init` を打ってから取り込み直すことを加えました。**
- **`documents values` が原本で空だったセルのフォント編集を拒否するとき、理由と代わりのコマンドを示すようにしました。** `font_unsupported` の文が、そのセルが原本で空であることと、手本のセルの書式を写す `documents format --range <セル> --from <手本>`・結合ごと写す `documents cells copy --formats-only` を示します。
- **`documents search` の図形のヒットに、`drawings`・`images` のコマンドが受け付ける図形のID（`sources` の `drawing`、`xl/drawings/drawing1.xml#18` の形）を加えました。** これらのコマンドが図形を見つけられないときは、`elements-read` の `visual_…`・`shape-…` や抽出の位置 `/sheets/0/drawings/16` から指している図形を推して `error.drawing`（ID・名前・文字）に返し、推せなければシートの図形を `error.drawings` に並べます。
- **Excelの行・列・セルの挿入・削除（`documents rows|columns insert|delete`、`documents cells insert|delete`）、行の移動（`documents rows move`）、行を挿入する `documents tables add --make-room`・`documents tables append` の応答に、その操作で動く原本の図形を示す `drawings` を加えました。** `deleted` は一緒に消える図形と覆っていたセル、`resized` は覆うセルが増減する図形、`moved` は動く図形で、どちらも `cells` の `before`・`after` を示します（各10件まで。残りの件数は `more_deleted` などに入ります）。`--dry-run` でも返します。消える図形があれば、先に `documents drawings place --placement oneCell` にして残す方法を `warnings` が示します。これまで、図形への作用は書き出した画像でしか分かりませんでした。
- **`documents rows insert` の書式元の行の数と `--values` の行数が合わないときの `invalid_count` が、`--values` から新しい記録の形を読み、合う `--style-from` を示すようにしました。** 2行1組の記録を書式元に1件1行の値を入れたときは、1行で組んだ記録（改訂履歴の1行の版など）を示し、空の行を足して数を合わせないよう案内します。書式元の行が複数行の記録を切るときの警告は、続く行が結合の列の一部（版数・改訂日など）だけを1行目と同じ値で書き直していても、1件を行ごとに書き直しているとみなすようにしました。
- **`documents rows insert` の `--values` に、何も書かない行（`{}`）を値のある書式元の行に当てて複数行の記録の行数を合わせたとき、応答の `warnings` で知らせるようにしました。** 変更1件の版を2行1組の版と同じ形にして2行目を空にした場合などです。書く行だけの記録の形を読み、合う `--style-from`（改訂履歴の1行の版など）を示します。行数が合うため `invalid_count` にはならず、これまでは何も示していませんでした。
- **`documents rows insert` で `--style-from` を付けず、すぐ上の行が複数行の記録（2行で1件の版など）を切るとき、`--values` の形に合う記録の行を書式元に選んで書くようにしました。** 選んだ理由は応答の `style_chosen` に出ます。これまでは上の行を書式元にして書き、警告に従って取り消して入れ直す必要がありました。値が記録を行ごとに書き直しているときや、合う形の記録がシートにないときは、これまでどおり警告します。
- **`documents rows insert` の警告が操作の取り消しを勧めるとき、そのまま打てる `documents operations remove <文書ID> <操作ID>` を示すようにしました。**
- **スキルに、1つの文書の編集を1回の呼び出しに続けて書く順序（読んだ `base` の `values` を先に、行の挿入・削除を下の行から、最後のコマンドに `--export`）を加えました。** 最初の呼び出しで、依頼が挙げたシートの `extraction-read` まで続けること、編集の下調べには番地のない `view --format md` を使わないことも加えました。
- **`documents cells copy --to` に、写すセルと同じ大きさの範囲（`--to B12:C12`）も受け付けるようにしました。** Excelで同じ大きさの範囲を選んで貼り付けるのと同じく、その左上のセルへ写します。大きさが違うときは、左上のセルを示して拒否します。
- **`documents edit --steps` の手順が、相対パスで指したファイルがないために拒否されたとき、相対パスを読むフォルダ（arp4を実行したフォルダで、手順書のフォルダではない）を `paths` で示すようにしました。**
- **`documents extraction-read`・`elements-read` を `--out` なしで読むとき、セルを `items` ではなく `sheets` の各シートの `cells` に、要素を `pages` の各ページの `element_metadata` に入れて返すようにしました。** 各セルにシート名を繰り返さず、`--full` のないときはセルのIDと書式の false のフラグも省きます。`--limit` のないときは100件で区切らず、応答に収まるだけ載せます。続きのページは、前のページから続くシートを名前とセルだけで示し、結合・図形を繰り返しません。`--cell` で読むときは、そのセルのあるシートだけを示します。図形は、置かれたセルの範囲（`at`、`E9:M11`）と、コネクタがつなぐ図形のID（`connects`）で示し、アンカー・座標・フォントは `--full` に残します（フローチャートの図形が、そのシートのセルより大きくなっていました）。これまでは1つのシートのセル（195件）に2ページかかり、シートを指定せずに読むと、結合の一覧などで応答の上限を超えてセルの一覧がまるごと省かれていました。
- **`documents cells copy --range` が結合範囲の一部にかかるとき、拒否せずに結合範囲全体を写すようにしました。** Excelで結合セルを選ぶと結合全体が選ばれるのと同じです。広げた範囲は応答の `range_widened` に出ます。これまでは、結合した改版マークの左上のセル（`--range B12`）を写そうとして拒否され、範囲を指定し直していました。
- **スキルに、1つの文書の編集（入力ファイルを書く・`values`・行の挿入・書き出し）を1回の呼び出しに続ける節を例とともに設け、編集の応答の `detail` も次の編集を同じ呼び出しに続けるよう示すようにしました。** 評価では、編集を1つずつ別の呼び出しで書いて応答を待つことが、手順の多い原因でした。
- **`documents rows insert --renumber` の応答の `renumbered.following` に、振り直す前の番号 `was` を加えました。** 振り直した範囲の最後のセルを、空の行に書き足された番号と取り違えて消した評価がありました。
- **`--renumber` を付けない `documents rows insert` で、表の通し番号の列に書いた番号を上下の記録と照らすようにしました。** 上の記録の番号の続きでないとき（3 まである表に 3 を書いたなど）や、下の記録が同じ番号のまま残るときに `warnings` で示し、取り消して `--renumber <列>` で入れ直すよう案内します。インデックスの列の順番のように記録ごとに 1 から振り直す番号は対象にしません。`--dry-run` でも示します。
- **Excelのexportの `form_differences` に `font_unlike_column` を加えました。** 原本で空だったセルに書いた文字が書式のないセルのフォントのままで、同じ列のすぐ上下の2つの値（表の横の改版マークなど）がそろって別のフォントのとき、その箇所と手本のセルを示します（applyは `form_differs` で拒否します）。`documents format --range <セル> --from <手本>` で手本の書式を写せば解消します。書式を持つセル（書式の入力欄など）は比べません。
- **Excelのexportの `form_differences` に `bottom_line_above_inserted_rows` を加えました。** 表の最後の記録の下に、別の記録の行を書式元にして行を足し、表の下端の太線が足した行の上に残った箇所を示します（applyは `form_differs` で拒否します）。最後の記録を書式元にして挿入し直せば、太線は新しい最後の行の下へ移ります。
- `documents view` に `--out`・`--output` を付けたときの引数エラーに、view が書き出すファイルの場所を示す `hint` を付けました。
- **`documents extraction-read`（`--out` なし）は、Excelのセルを今の番地と今の値で返すようにしました。** 削除・空にしたセルは返さず、値を入れた空のセルと挿入した行・列のセルを返します。編集した文書の `documents search` のヒットは原本のままで、文書の `state.detail` がそれを示します。
- **`documents values` は、日付のセルに `YYYY/MM/DD`・`YYYY-MM-DD` の文字を受け付けるようにしました。** 日付のシリアル値にして書き、応答の `converted` に変換を返します。
- **`documents tables append` は、方眼紙のように結合した見出しの表に記録を足せるようにしました。** 見出しは結合の左上の文字で、値はその列に入り、2行に結合した見出しの下から記録を数えます。新しい記録は最後の記録の結合を写します。
- **塗りで縞模様にした表に行を挿入・削除しても、縞模様が交互のまま残るようにしました。** 書き戻しで、操作の後の表の各行に交互の塗りを当て直します（挿入・削除した位置より下の行の塗りも変わります）。
- **Excelのexportの描画範囲を、変更箇所に関係する図形・結合・はみ出す文字まで広げました。** 範囲の端で切れる結合セル、範囲にかかる図形・画像、範囲の右へはみ出す文字を含めます。シート全体を描く場合は、使用範囲の外にある図形・画像も含めます。
- **`documents rows insert --values` の行を、表の見出しの文字で書けるようにしました**（`- {商品: 追加, 数量: 4}`）。挿入位置の上で、すべての見出しを持つ最も近い行で列を決めます。見つからない・同じ見出しが2列にあるときは `invalid_values` で、列の文字（A・B…）で書くよう示します。キーがすべて列の文字なら従来どおりです。
- **`--export` と `documents export --out` はファイルを省略できます。** 省略すると `.arp/cache/export/<原本の名前>`（使われていれば `-2`・`-3`… を付けた名前）に書きます。フォルダを含まないファイル名だけを書いたときも、作業ディレクトリではなく `.arp/cache/export/` に書き、拡張子がなければ原本の拡張子を付けます。
- **文書IDを拡張子なしで書けるようにしました。** `order` は、その名前に拡張子を付けた文書が1つだけなら（`order.xlsx`）その文書を指します。同じ名前の文書が複数あるときは従来どおり見つからない扱いです。
- **文書を編集するコマンドに `--export <出力> --reviewer <担当>` を付けられるようにしました。** `documents values`、行・列・セル範囲・シート・スライド・図形・画像・書式・表・リンク・メモ・入力規則・条件付き書式の各コマンド、`documents edit --steps`、`documents operations remove` が対象です（`--dry-run` と `--proposal` を取るコマンドすべて。`documents script run` にあったオプションを共通にしました。`--no-render`・`--calculate` も同じ）。編集の後にレビューの記録・書き出し・描画まで行い、変更から原本への反映までが import・読み取り・編集・apply の4コマンドで済みます。`edit --steps` の各ステップと、スクリプトが `run()` で実行するコマンドには付けられません。
- **`documents apply` の `--reviewer` を省略できるようにしました。** 省略すると、exportが記録した確認者（`export --reviewer`、編集コマンドの `--export --reviewer`）の確認として書き戻します。応答の `reviewer` がその名前です。`--reason` と `--layout-reviewed` は引き続き必要です。操作ログの `actor` は、`--reviewer` を省略した apply では `ARP4_ACTOR` がなければ空になります。

- 値・数式・書式、行・列・セル範囲の挿入と削除、シート・スライド・図形・画像・表の操作を、原本と同じ形式へ書き戻します。
- 書き戻しの前に、レビューの記録と、描画した画像でのレイアウト確認（確認者と理由）を必須にしています。
- 編集は読み取った版との照合と事前検証を通します。原本が外部で変わっていれば拒否します。
- Excel を Python のスクリプトで編集します（`documents script run`）。スクリプトは表を読み、条件で行を選び、値の書き込みと編集コマンドを1回のコマンドで行います。途中で失敗すれば何も記録しません。実行は `documents script undo`・`redo` で取り消し・やり直しができます（実行の後に文書が変わっていれば拒否します）。スクリプトはサンドボックス（Monty）で動き、ファイル・ネットワーク・ホストのモジュールには触れません。
- `documents script run --expect-values <件数>` は、スクリプトが書いた値の数が件数と違えば何も記録せずに拒否します（`values_differ`。書いた数と最初の10件を返します）。
- Excel の export の描画は、変更セル全体を1つの範囲で囲まなくなりました。変更が40行以内に収まるシートはその周囲を、離れた行にわたるシートは表の見出し行と変更のある行だけを40行ずつ並べて描きます（間の行は画像では隠します）。1回の Excel の起動で最大10枚描き、11枚目からは `render.unrendered` に範囲か行と `documents render` の使い方を返します。2,000行の台帳に散らばった117行の変更は、描画の上限（`render_budget_exceeded`）に当たらず、数値と条件の列が読める3枚になります。export の応答の `detail` は、描いた画像をすべて開いてから apply するよう示し、描かなかった箇所があれば描画するか `--reason` に書くよう示します。
- Word・PowerPoint・PDF の export が描くページの画像を、紙面の2倍から1.5倍の大きさにしました（レター判で1632×2112から1224×1584ピクセル）。画像を読むAgentの入力が1ページあたり約4割減ります。`documents render --page` で1ページを指定して描く画像は2倍のままです。
- `documents render --rows 14,27-28` で、Excel の指定した行と表の見出し行だけを描けます。行を隠せない保護されたシートでは描かずに理由を返します。
- `documents script run --export <出力> --reviewer <担当>` は、実行の後にレビューを記録して export と描画まで行い、次の `documents apply` を示します。使えない出力先はスクリプトを実行する前に拒否します。スキルは、確認のためだけの `--dry-run` を挟まず、実行して応答で確かめ、違えば `script undo` で戻す手順にしました。
- **`documents script run` で、定義していない名前を使ったスクリプトの失敗に、`NameError` とその名前・行が出るようにしました。** これまでは、スクリプトが何かを待っているという、原因と違う内容を返していました。スクリプトの中で `except NameError` で受けることもできます。
- 編集の返信は、次の編集に使う `base` と `source_sha256` を返します。続きのある返信は `page` を先頭に置き、次のページを取るコマンドを `page.next` で示します。1ファイルの `import` の返信はシート名（`sheets`）を含みます。

### 要件・仕様の抽出

- **抽出タスクの指示文を、packet にある資料の種類に合わせて絞るようにしました。** 構造解釈・図形・OCR、Word・PowerPoint・PDF の行番号、表の部分の割り当て、複数セルの条件、テキストの位置情報、全体レビュー後の統合の段落は、その資料を含むタスクにだけ載ります。テキスト1件の抽出では指示文が約3分の2以下になります。
- **`condition` の根拠が条件の文字と一致しないときの診断に、根拠が引用している文字を示すようにしました。** 根拠をソースID（`"s4"`）だけで書くとソース全体を引用するので、条件の文字を `{"source":"s4","quote":"…"}` で引用するよう示します。抽出の指示文にも同じ形を載せました。
- **`spec workflow` のコマンドが、存在しない run（`--run-id` を省くと `current`）を指したとき、OS のファイルなしのエラーではなく、プロジェクトにある run の ID を示して `--run-id` を求めるようにしました。**
- **抽出の指示文に、組み込みの単位と率の単位の一覧を載せました。** 一覧にある単位（`秒` など）は `opaque_unit` ではなく正規の値として書けます。一覧は数量の解析が使う定義から作ります。
- **スキルとカスタム Agent の本文を、Agent が読むための短い形に書き直しました。** 値の変更・行の追加・原本への反映は本文だけで行え、参照資料は表の作業のときだけ読みます。
- 原文を根拠にした要件・仕様の抽出、関連付け、独立レビュー、修正を workflow として進行管理します。
- 作成担当と独立レビュー担当を分けたカスタム Agent を同梱します。
- スキルの説明（`description`）を、設計書などの資料の確認・読み取りを中心に書き直しました。「設計書を確認して」のようにファイルの指定がない依頼や、実装の参考に資料を見るときも使うことと、読むだけでも原本を Python などで直接開かないことを示します。要件・仕様の抽出は、利用者が求めたときだけ扱うとしました。
- **`arp4` スキルが Claude Code・GitHub Copilot・Codex に読み込まれなかった不具合を直しました。** スキルの説明（`description`）の `原本文書: Excel` の「`: `」で前付け（YAML）が読めなくなっていました。説明は引用符で囲んで書き出すようにしました。導入済みのプロジェクトは `arp4 upgrade --apply` で直ります。
- スキルは `arp4` の1つです。構造解釈の進め方（以前の `arp4-structure` スキル）は `arp4` の参照資料に入りました。`arp4 upgrade --apply` が `arp4-structure` のフォルダを削除します。
- `skills install` は既定でスキルだけを導入します。カスタム Agent は `--custom-agents structure`（構造解釈の担当）・`--custom-agents spec`（workflow の担当）で加えます。導入済みのプロジェクトの担当は `arp4 upgrade` がそのまま版をそろえ、ファイルを削除した組は外れたままになります。
- スキルの本文の行の追加の手順が、罫線を文字で描いた表や箇条の行にも使うものであることを示し、下の行の値を `values` でずらして空けないよう加えました（ずらした先の最後の行が書式のないセルになります）。
- スキルの本文に、`search` の表の行のヒットからセルの番地を決めて `values` の編集で `sheet`・`cell` を指す方法と、頼まれた変更を自分で確かめて反映するときの `--reviewer` は自分の名前であることを加えました。`not_reviewed` の拒否の文面も、利用者に名前を尋ねて止まらないことを示します。構造解釈の参照資料とレビュー担当の定義は、`documents structure-read` に `--sheet` がないことと `spec structure read` の引数を示します。
- `spec workflow` の `--root` と `--run-id` は、サブコマンドの後ろに書いても受け付けます（`spec workflow read --task <ID> --root <root> --run-id <run>`）。`handoff` の応答は `agent`・`actor`・`prompt` になりました。`prompt` は担当がタスクを実行するのに要るもの（actor・作業ディレクトリ・コマンドの前半・最初のコマンド）を持ち、親はそれだけを担当に渡します。`status --summary` は割り当てられる各タスクに同じ `handoff` を付けるので、親は `status --summary` だけで割当と受理の確認を繰り返せます（`handoff`・`receipt` を毎回打つ必要はありません）。
- `spec workflow` の状態を変えるコマンドと `validate-reply` は、実行ファイルの SHA-256 を毎回計算しなくなりました。run の `status-cache/binary.json` に、実行ファイルの版・パス・サイズ・更新時刻とともに保存し、どれかが変わったときだけ計算し直します。1回あたり約0.2秒（16並列のテストでは約1秒）かかっていました。
- `documents structure-read` の応答に `delegate` が加わりました。構造解釈を原本と照合する担当の名前、担当へ渡す抽出結果のパス、担当が導入されているホスト（`installed`）を示し、どのホストにも導入されていなければ `missing` で導入の了承を求めるよう伝えます。
- `documents structure-read` は `--out` を省略できます。省略すると作業ビューを `.arp/work/structure/<文書ID>.yml` に書き、応答の `structure` でそのパスを返します。`structure-save` が保存後に削除する場所です。
- `skills install` と `arp4 upgrade` は、編集されたスキル・カスタム Agent を `.arp/backup/` に退避しなくなりました。編集されていたかどうかも調べず、ほかのファイルと同じく置き換え・削除します（応答の `backed_up`・`backup` はありません）。プロジェクトを Git で管理している前提です。

### 記録と確認

- **応答のメンバーの並びを変えました。** `page`・`ok`・`state`・`error`・`next_actions` を先頭に、件数の多い `items`・`queries` を末尾に書きます。評価では Agent がシェル呼び出しの4割で応答を `head` で切っており、`items` の後ろにあった `next_actions`・`value_edit`・検索の `tables`・`sheets` が失われていました。JSON としての内容は変わりません。
- **`base_changed` の拒否が今の版を返すようにしました。** `error.current` の `base`・`source_sha256` で同じ編集を送り直せます。`next_actions` で `check --include-hashes` を案内するのはやめました。
- `documents search` のヒットが、読み直さずに使える情報を持つようになりました。表の行のヒットは、数式のセルの式を番地ごとに `formulas` に持ち（載っていないセルは値）、`values` は数値をそのまま表示しているセルを数値で返します（以前は文字。日付・%・桁区切りなど見た目が変わるセルは文字のまま）。1行に1つだけの短い文字（見出しなど）のヒットは、すぐ下の行の文字を `below` に持ちます（200字まで）。索引は次の検索で作り直されます。
- `documents extraction-read` の標準出力の応答から、文書によらない情報を外しました: `parser`・`schema_version`・`source`（`source_sha256` は応答にあります）・形式ごとの抽出範囲の注記（`findings` の `R001`）と、空の `findings`・`assets`・`print_settings`。`--cell` で読むときは、印刷設定（`print_settings`）とシートの `part` も外します。どれも `--full` と `--out` には残ります。
- 入力のJSON・YAMLファイルの先頭にBOMがあっても読みます（Windows PowerShell の `Set-Content -Encoding utf8` が付けます。以前は `expected value at line 1 column 1` で失敗しました）。
- `spec structure edit` は、`revision` が今の解釈のものでないとき `revision_changed` で拒否し、今の `revision` を `error.current` に返します。`render`・`region` の応答も、登録後の `revision` を返します。
- `spec structure render`・`region` の `--id` を省けるようになりました。省くと `<要素ID>-region-<番号>` が付き、応答の `region` に出ます。`--image` は、プロジェクトの中を指す絶対パスも受け取ります（外を指すと `invalid_request`）。拒否の応答が直し方を示します: `--element` が要素でもvisualでもないときは `target_not_found` と使えるIDの一覧（`accepted`）、`--id` が既にある領域のときは `region_exists` とその領域の画像、未解決の残る解釈に `review --decision accepted` を打ったときは `unresolved_remain` と残っているもの（`unresolved`）。
- 引数の誤りへのヒントを足しました: `documents search` と `documents structure-read` に `--sheet`・`--page`・`--slide` を付けた場合、`documents import` に原本を複数並べた場合。`documents read` のヒントと `elements-read` の説明が、存在しない `--page` を案内していたのを `--sheet` に直しました。`skills`・`documents`・`spec check`・`spec render` に説明を付けました。
- `opaque quantity needs unit_basis` の拒否が、`unit_basis` を足す場合と `interpretation` を `canonical` にする場合の両方を示すようにしました。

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
- **更新のロック（`.arp/rust-documents.lock`・`skills.lock`・`registry.lock`）が残っても、更新が止まらないようにしました。** ロックを、ファイルがあることではなく OS のファイルロックで取るようにしました。これまでは、コマンドが強制終了されたり、ロックファイルが Git にコミットされたりすると、ファイルを手で消すまで更新系のコマンドがすべて拒否されていました。ロックファイルは消さずに残し、`.arp/.gitignore` の `/*.lock` で Git から外します（以前に作ったプロジェクトでは、次の更新でこの行を追記します）。コミット済みのロックファイルは `git rm --cached .arp/*.lock` で管理から外してください。ほかの更新が実行中のときの拒否のメッセージも、ロックファイルを消さずに終わるのを待つよう伝えるものに変えました。

### 配布

- ソース ZIP は、ビルドと利用に必要なファイル、利用・設計の文書、評価の実行スクリプトとケースの定義にしました。テストと検体、文書の見本（`examples/`）、開発・計測・配布用のスクリプト（`build/`）、CI の定義、Git のフック、実装ルール（`AGENTS.md`）、ARP 自体の開発文書と検証の記録（`docs/development/`、`docs/records/`）、評価のケースがモデルに渡す原本は同梱しません。配布物の確認手順は `docs/guides/audit-testing.md` にあります。
- 細工された文書（外部実体を宣言する XML、部品数が過大な ZIP）を拒否することを確かめるテストを追加しました。
- スキルとカスタム Agent を実行ファイルに同梱し、`arp4 skills install` で導入、`arp4 upgrade` で更新します。
- **スキルとカスタム Agent が示すコマンドを、PowerShell と bash の両方の形で示し、PowerShell では実行ファイルを `& '.\arp4.exe'` ではなく `.\arp4.exe` で呼ぶようにしました。** VS Code（GitHub Copilot）はコマンドの最初の語で許可の規則を作るため、`&` で始まるコマンドでは「Always Allow」を選んでも、保存された規則がどのコマンドにも一致せず、毎回承認を求められていました。`spec workflow handoff` の `prefix:` も、作業ディレクトリの下の実行ファイルは `./arp4.exe` のように、それ以外は `/` 区切りのパスで、引用符を付けずに示します。空白などを含むパスだけを引用符で囲み、PowerShell では前に `&` を付けると添えます。
- **`skills install --shell powershell|bash|both` で、スキルとカスタム Agent が示すコマンドの形を選べるようにしました。** 標準は両方です。エージェントが一方のシェルしか使わない場合（Windows の GitHub Copilot は PowerShell）は、その形だけになり、例が短くなります。選んだシェルは `.arp/skills.json` の `shell` に記録し、`--shell` なしの `skills install` と `arp4 upgrade` も同じ形でそろえます。

### 既知の制限

- 開発ツールのない環境での導入、ネットワーク遮断下での動作、Linux 実機での受入は記録がありません。
- OCR、Excel・Office・PDF の描画、IRM の解除は Windows だけで動きます。
- 性能の目標値は定めていません。計測記録だけがあります。
- 詳細は要件・仕様・設計の整理（`docs/development/requirements-and-design.md`、開発用リポジトリ）の「確認された食い違いと課題」にまとめています。
