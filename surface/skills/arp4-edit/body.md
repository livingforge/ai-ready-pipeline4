# ARP: 原本文書の編集と原本への反映

## 参照資料

この本文だけで足りる作業（参照資料を読まない）: セルや表の値・数式を変える、Excelの表に行を足す、原本へ反映する。これらで拒否されたら、応答の `error`・`next_actions` で直す（`--help` も読まない）。

下の表の作業だけ、その資料を最初のコマンドと同じターンで読む（資料の読み取りをコマンドと並べて1回の応答で送る）。資料の中のリンク先は、その作業に入ったときに読む。

| 作業 | 資料 |
| --- | --- |
| フォント・書式付き文字、Word・PowerPointの段落の文字の編集 | [値・数式・フォントの編集](references/value-edits.md) |
| Excelで条件に合う多数の行・セルの一括変更、別シートを条件にした選択、シート全体の集計・突き合わせ、複数文書への同じ変更、スクリプトの取り消し | [スクリプトによるExcelの編集](references/script-edits.md) |
| Word・PowerPoint・HTMLの段落や表の行の追加・削除、Excelの行・列の削除・移動と列の追加、記録した操作の取り消し、複数の編集をまとめる手順書 | [行・列と操作の取り消し](references/layout-edits.md) |
| Excelの書式・シート・セル範囲・新しい表・テーブル化・図形・画像・リンク・入力規則 | [Excelの書式・シート・セル](references/excel-edits.md) |
| PowerPointのスライド・図形の追加・削除・配置 | [PowerPointのスライドと図形](references/slide-edits.md) |
| 反映が `approval_required` 以外で拒否された、描画できなかった、`ready_to_adopt` が返った | [原本への反映](references/writeback.md) |
| 版の記録（どの版から作られたか）の訂正、現行版の指定（資料の内容は変えない） | [版の比較・変更履歴・現行版](../arp4/references/versions.md) |
| 文書のレビューの記録（`documents review <文書ID> --reviewer <実際の確認者>`） | [取り込みと採用](../arp4/references/import.md) |

TXT・Markdown・CSV・TSVは、原本のファイルを直接編集し、`documents import <原本> --adopt` で取り込み直す（下の3〜6は使わない）。

{{include:executable}}

{{include:reading}}

**編集の下調べ**: ヒットで番地と今の値が分かったら読み直さずに3へ（応答の `documents` で、ヒットの文書に `content_differs_from_extraction` があれば、番地と値は未反映の編集より前のもので、その番地はいま別の行のことがある。ヒットの番地を `--cell` で読まずに、`extraction-read <文書ID> --sheet <シート>` でシートを読み、行の名前で番地を探し直す）。編集するときは、検索で足りなければ編集するシートを `extraction-read` で1回の呼び出しにまとめて読む（`--sheet` を繰り返す: `--sheet 処理設計 --sheet 改訂履歴`）。

**編集は文書ごとに1回の呼び出しで書く**: 3〜4の編集と6の書き出しは、入力ファイルを書くところから最後の編集まで1回の呼び出しに続ける。1つ書いて応答を見てから次を書かない（応答は書いた内容を示すだけで、次の編集に要る値はない。拒否されたコマンドは何も書かず、後ろのコマンドは走らない。前のコマンドが書いたものは残るので、拒否されたコマンドから後ろを直して打ち直す）。順序は、先に3の `values`（読んだ `base`、読んだときの番地）、次に4の行の挿入・削除を下の行から（上の行の番号は変わらない）、最後のコマンドに6の `--export --reviewer <自分の名前>`。挿入の後に `values` を書くと `base` が変わっていて拒否されるので、挿入した行の値は `--values` に入れる。ファイルは毎回新しい名前にする。
   - 例: {{run: write v1.json '<編集JSON>' ; write r1.yml '- {項目: 単価, チェック内容: 0以上}' ; write r2.yml '- {版数: "1.3", 改訂内容: 単価チェックを追加}' ; arp4 documents values <文書ID> --input v1.json && arp4 documents rows insert <文書ID> --sheet 処理設計 --after 36 --renumber A --values r1.yml --reason "<理由>" && arp4 documents rows insert <文書ID> --sheet 改訂履歴 --after 4 --values r2.yml --reason "<理由>" --export --reviewer <自分の名前>}}。

3. **値を変える**: `documents values <文書ID> --input <編集JSON>`。
   - 編集JSON: `{"actor":"<自分の名前>","reason":"<理由>","base":"…","source_sha256":"…","edits":[{"sheet":"<シート>","cell":"D1418","before":<今の値>,"after":<新しい値>}]}`。数値セルの `after` は数値（`50`。`"50"` ではない）。日付のセルは `"2026/12/12"` と書けば日付になる（応答の `converted`）。`before` は検索の `values` か読んだ値。Wordの表のセルも同じ形で、`sheet` と番地はヒットのもの、値は文字。PowerPointなど要素で指すときは `elements-read` の `value_edit` を使う。
   - 応答の `written` が書いた内容。確かめるために読み直さない。
4. **Excelで行と行の間に行を足す**（表の記録、罫線を文字で描いた表の行、箇条の行など）: `documents rows insert <文書ID> --sheet <シート> --after <行番号> --values <YAMLファイル> --reason "<理由>"`。
   - 下の行の値を `values` で1行ずつずらして空けない: 書式・結合・行の高さが付いてこず、ずらした先の最後の行は書式のないセルになる。
   - 値は1行1オブジェクトで、キーは表の見出しの文字: `- {商品: 追加の商品, 数量: 4, 単価: 250, 承認: TRUE, 金額: {formula: "=B4*C4"}, 備考: 追加した行}`。見出しが表と合わないときは列の文字（A・B…）をキーにする。空のセルはキーを書かない。
   - 数式は挿入後の番地で書く（3行目の後に入れた行は4行目）。書式と、その行の中の結合（方眼紙の欄）は上の行から写る。表の最後に記録を足すだけなら `--after` にその最後の行（表の下端の太線は新しい最後の行の下へ移る）。そのときの `--style-from` は付けないか、その最後の行（別の記録の行を書式元にすると、太線が新しい行の上に残る）。
   - 通し番号（No・項番）のある表では `--renumber <番号の列の文字>` を付ける（`--renumber A`）。新しい行に前の記録の次の番号が入り、後ろの記録の番号も繰り下がる（応答の `renumbered`）。番号は `--values` に書かず、後ろの番号を `values` で1つずつ直さない。書いた番号が上の記録の続きでないか下の記録と重なれば、応答の `warnings` が示すので、その列が通し番号なら取り消して `--renumber` で入れ直す。
   - 応答の `written`・`converted` が書いた値。確かめるための `--dry-run` は要らない。
   - `--style-from` を付けないとき、すぐ上の行が複数行の記録（2行で1件の版など）を切るなら、CLIが値の形に合う記録の行を書式元に選ぶ（応答の `style_chosen`）。取り消して入れ直さない。
   - 行番号とセルの番地は、編集と `extraction-read` のどのコマンドでも「今のシートに見えているもの」（`documents search` のヒットだけは、未反映の編集より前の番地と値）。行を挿入すると、その下の行は挿入した行数だけ番号が増える（20行目の後に1行入れると、新しい行が21行目、元の21行目は22行目）。挿入の後の `values` の `cell` や次の `rows insert` は、増えた後の番号で書く。応答の `span` が新しい行の番号、`neighbors` がその上下の行。
   - 図形のあるシートで行・列・セルを挿入・削除・移動すると、応答の `drawings` が動く図形を示す: `deleted`（一緒に消える図形と、覆っていたセル `cells`）、`resized`（覆うセルが増減する）、`moved`（動く）。後の2つは `cells` の `before`・`after`。依頼が消すと言っていない図形が `deleted` にあれば、`warnings` のとおり先に `drawings place … --placement oneCell` にしてから削除し直す。
   - 応答の `left_empty` は、追加した行で値のない列と、その表の見出し。依頼がその見出しの値を言っていれば `values` で書き足す。依頼のかぎかっこの中は、「空」「なし」などの語を含んでもその列に書く文字（「説明は「指定なし」」なら説明の列に `指定なし`）。
5. **多数の行・セルを条件で変える**（Excel）: [スクリプト](references/script-edits.md) を書いて `script run` で1回で行う。検索や `extraction-read` の結果を自分で集計して編集を並べない（読み取りはページで区切られ、最初のページを全件と取り違える）。
6. **原本へ反映する**（依頼されたときだけ）: 最後の編集コマンド（`values`・`rows insert`・`edit --steps`・`script run` など）に `--export --reviewer <自分の名前>` を付ける（`.arp/cache/export/<原本の名前>` に書き出して描画する）。
   - 応答の `export.render.images` の画像をすべて開いて確かめる（1枚ごとに別の箇所）。`render.unrendered`・`render.unrendered_pages` があれば、その箇所が未確認であることを `--reason` に書く。
   - 応答の `export.form_differences` があれば、様式が崩れている箇所（挿入した行が手本の行と違う、値を書いて行をずらした、表の下端の線が足した行の上に残った、空のセルに書いた文字が同じ列の改版マークなどと違うフォント）。applyは拒否されるので、応答の `detail` のとおりに直してから、もう一度書き出す。
   - 書き出し直すときは `documents export <文書ID> --reviewer <自分の名前> --out`（`--out` の後にファイル名を書かない。空いた名前に書く）。
   - `documents apply <文書ID> --reason "<画像で確認した範囲と結果>" --layout-reviewed`。`state: adopted` が結果で、`status` などで確かめ直さない。
   - 反映を頼まれていなければ、編集までで止めて「反映できる状態」と報告する。

{{include:data}}
