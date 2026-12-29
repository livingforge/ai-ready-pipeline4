# 版の比較・変更履歴・現行版

版ごとに別のファイルで残した資料の、違いと変更履歴の調べ方、どの版から作られたかの記録、現行版の指定。比べるだけなら import も supersede も要らない（原本を直接読む）。

## 違いを調べる

- 2つの原本で何が変わったかは `documents compare <旧> <新>` で調べる（文書IDまたはパス。名前が似ていなくても、取り込んでいなくても、supersede済みの旧版でも比べられ、何も記録しない）。比べるためにsupersede・importをしない。応答の `summary` が種類ごとの件数、`items` が変更（`row_changed` の `changes` が変わったセル、`heading` がその列の見出し、`group` がその行の属するまとまり（上の行にだけ書かれたIDなど）、`row_moved`・`column_moved` は移動、`column_renumbered` は番号の振り直し）で、続きは `page.next`。利用者に渡す一覧は `--format markdown --out <新規パス>` で全件を保存する。0件のときは `detail` を読む（書式・グラフ・入力規則などは比べない）。
- 同じ版から別々に編集された2つの原本（案件ごとに分かれた設計書など）は、もとの版を利用者に確かめ、`documents compare <A> <B> --base <もとの版>` で比べる。`--base` なしで比べると、Aだけの追加がBの削除に見える。`side` が `conflict`（両方が同じ箇所を違う内容にした、または片方が消した行・列・シートをもう片方が編集した。`a`・`b` に各側の変更）、`both`（両方が同じ変更）、`a`・`b`（片方だけ）。衝突のどちらを採るかは利用者が決める。

## 変更履歴と、どの版から作られたかの記録

- 記録は `documents versions` の `made_from`。記録のある文書は、importと検索の応答の `version_history` にも出る。記録があれば、順序は利用者に聞かず、名前からも推測せずに、`documents history <最新版>` で読む。
- 3つ以上の版の変更履歴は `documents history` で調べる。どの版からどの版が作られたかを利用者に確かめ（名前や日付から決めない。変更が多いほど行の対応は不確かになるので、途中の版を飛ばさない）、`documents versions --order <最も古い版> ... <最新版>` で記録してから `documents history <最新版>` を実行する（履歴は指定した版とそのもとの版。ほかの版は `other_versions`）。枝分かれは枝ごとに `--order <分かれた元の版> <枝の版> ...`、枝を合わせた版は `documents versions --made <版> --from <枝の最新版> ...`。版を加えるときは、もとの版と新しい版だけを `--order` に並べる。誤った記録は `--forget <版>` で消す。記録しないなら `documents history <最も古い版> ... <最新版>`。応答の `versions` が版の番号・もとの版（`made_from`）・件数・保存日時（変更日とは限らない）、`items` が変更で、`version` がそれを変えた版。合わせた版は、`versions` の `merged.branches` の `taken` が枝からそのまま入った件数、`items` の `merge` なしが合わせたときに加わった変更、`merge: lost` が枝（`branch`）の変更で入っていないもの、`replaced` が別の内容になったもの（`instead`）。`lost`・`replaced` が取り込み漏れか意図したものかは利用者に確かめる。「この行はいつ変わったか」には `--by row` を使う（1行が1件で、`changes` にその行の全変更が版の順、`row` は指定した版での位置、`removed` は削除した版）。利用者に渡す変更履歴は `--format markdown --out <新規パス>`。
- 経緯を記録するために `documents supersede` を使わない（旧版を検索から外す別の操作）。

## 現行版の指定

検索から旧版を外す・現行版を決めるよう頼まれたとき、またはimportの応答に `version_candidates` が出たときの手順。旧版を検索から外す依頼には、`supersede` の応答の `next_actions` にある現行版の採用までが含まれる。採用しないと、検索には旧版の内容が現行版の名前で出続けるので、差分を確認したら `adopt` まで続け、採用してよいかを尋ね直さない（尋ねるのは、下の拒否のときと、現行版が決まっていないとき）。

- importの応答の `version_candidates`（と `documents versions [フォルダ]`）は、パスの違いが版の表記（`v1.1`・`第2版`・`最新`・`旧`・日付、`旧版`・`old` フォルダなど）だけの原本の組で、同じ文書の版違いの候補。全部が文書として取り込まれているので、放置すると検索・読み取りに旧版が混ざる。
- 名前や日付が新しいほうを現行と決めつけず、利用者が現行版を示していなければ、組と各 `markers`・`similarity`（本文の共通割合）を示して尋ねる。
- 現行版が決まったら旧版ごとに `documents supersede <旧版> --by <現行版>` を実行する（原本は残り、以後のimportは旧版を飛ばす。取り消しは `documents supersede <旧版> --restore`）。原本を動かす・`documents remove` する・`.arp/versions.yml` を直接編集するのではない。
- 旧版の文書が作業（記録した構造解釈・レビュー・担当による成形・registryの引用。応答の `carried`）を持つと、その文書が現行版の文書になり、現行版の原本はその候補として取り込まれる。採用データ（検索に出る内容）は `documents adopt <現行版>` まで旧版の内容のまま。`next_actions` の `documents diff <現行版> --proposal` で版の間の変更を確認してから `documents adopt <現行版>` で採用する（この候補はsupersedeが記録済みで、recordは要らない）。
- 応答の `alignment` が `not_aligned` のとき（シートの名前・並びが違うなど）は行・列を対応付けられていないので、`structure` の `reasons` と `documents status` の `structure_conflicts` を確認する。
- registryが旧版を引用していて `--actor`・`--reason` を求められたら、`--actor` に自分の名前（作業しているAgent）、`--reason` に利用者が現行版を示したことを書いて再実行する（利用者に名前を尋ねない）。adoptの応答の `registry_entries` は、版の変更で引用箇所が変わったregistryの記録なので、利用者に伝え、captureし直して `spec registry apply`（[正本の継続保守](../../arp4-spec/references/registry.md)）で確認する。
- `edits_not_written`（旧版の原本に書き戻していない編集がある）・`both versions hold work`・`has a proposal`・`another format` で拒否されたら何も変わっていない。`edits_not_written` は `next_actions` で編集を確かめ、旧版の原本へ書き戻すか捨てるかを利用者に尋ねる。ほかは利用者に、旧版の作業を捨てる（`--discard`）か2つの文書のまま残すかを尋ねる。`has a proposal` は旧版の原本に採用していない変更があるので、その候補を採用するか捨てるか（`documents discard`）も尋ね、答えまで何もしない。
- 作業も編集も持たない旧版の文書は削除される（`removed`。`registry_entries` があれば、[取り込みと採用](import.md) の `documents remove` と同じく差し替える）。
- 別々の文書だった組（`basis: date` は議事録・月報の連番にも付く）は `documents versions --separate <文書ID>...` で候補から外す。supersede済みの原本をimportすると `is superseded by` で拒否されるので、現行版のほうを使う。
