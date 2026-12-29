# 原本への反映

採用済み文書の変更を export し、描画した画像で表示を確認して原本へ apply する。まだ取り込んでいない原本を変更するときは、先に `documents import <原本> --adopt` で採用してから編集する（`documents status <文書ID>` は取り込み前の原本を `not_imported` と返し、`next_actions` に取り込むコマンドを示す）。反映は次の手順で行う。

1. `documents export <文書ID> --reviewer <担当> --out`（`--out` にファイルを付けなければ `.arp/cache/export/<原本の名前>` に書く。付けるなら `.arp/cache/export/` の中の新しい名前で原本と同じ拡張子）: レビューを記録し、変更を書いた新しいファイルとその `.report.json` を作り、変更箇所をPNGに描画する。応答の `render.images[].image` が描画した画像のパスで、Excelは、変更が40行以内に収まるシートはその周囲の範囲（`range`）を、離れた行にわたるシートはその行が属する表の見出し行（`heading_rows`。読み取れない行は `rows_without_heading`）と変更のある行（`rows`）だけを40行ずつ並べて描き、全体で10枚まで（行・列・書式・図形などの操作を記録したシートは使用範囲）。Word・PowerPoint・PDFは先頭から10ページまでで（変更の場所によらない）、残りのページは `render.unrendered_pages` に示される。Excelで11枚目からの箇所は `render.unrendered.places` に範囲か行だけが入る。
2. `render.images` の画像をすべて、画像の閲覧機能で実際に開き、変更箇所と周囲の折り返し・はみ出し・結合・印刷配置を確認する。画像ごとに別の変更が描かれているので、1枚を見ても残りを確認したことにはならない。`render.unrendered` か `render.unrendered_pages` があるときは、その箇所も `documents render` で描画して開くか、画像で確かめていない変更を `--reason` に書く。
3. `documents apply <文書ID> --reason "<画像で確認した範囲と結果>" --layout-reviewed`（確認者はexportで記録した担当。別の担当が確認したときだけ `--reviewer <担当>` を付ける）: 1のファイルを確認済みとして記録し、原本へ書き、原本を再抽出して採用する（応答 `state: adopted`）。出力ファイルのパスやハッシュを渡す必要はない。applyは、文書の今の内容から作られた最新のexportを使う。

Excelのexportは、書き出したファイルが原本の様式を保っているかも確かめ、崩れている箇所を応答とreportの `form_differences` に並べる（なければこのキーは出ない）。あるうちは apply が `form_differs` で拒否するので、直してから export し直す。

- `inserted_row_unlike`: 挿入した行 `row` が、書式を写した行 `like_row`（`cells copy` で写した行なら、その元の行）と違う（どちらも今の行番号）。`differs.format` は書式（フォント・表示形式・配置）が違う列、`differs.lines` は左右の罫線が違う列、`differs.merges` は結合の違い。挿入の後にその行へ `documents format` を重ねたのが原因なので、`documents operations list` で探して `documents operations remove` で取り消すか、`documents cells copy --formats-only --range <like_row の行> --to <row の先頭のセル>` で手本の形を写し直す。塗りと上下の罫線は比べない（表の縞と下端は行ごとに違う）。書式元の行では空の列に書いた文字（表の横の改版マークなど）は、同じ列の近い2つの値と同じ書式なら、違いに数えない。
- `values_shifted_down`・`values_shifted_up`: `cells` のセルが、すぐ上（下）のセルにあった値に書き換わっている。行を足す・消す代わりに値をずらして書いた跡で、書式・結合・行の高さと表の外のセルが崩れる。`documents values` で値を元に戻し、`documents rows insert`・`documents rows delete` でやり直す。
- `bottom_line_above_inserted_rows`: 表の最後の記録 `line_under_row` の下に、別の記録の行を書式元にして `rows` の行を足したので、表の下端の太線が足した行の上（`columns` の列）に残っている。`documents operations remove` で挿入を取り消し、`--style-from <line_under_row>`（または `--style-from` なし）で挿入し直すと、太線が新しい最後の行の下へ移る。
- `font_unlike_column`: 原本で空だったセル `cell` に書いた文字が、書式のないセルのフォント `font` のままで、空の行を挟まずに続く同じ列の値（表の横の改版マークなど。近いほうが `like_cell`）のフォント `like_font` と違う。`documents format <文書ID> --sheet <シート> --range <cell> --from <like_cell> --reason <理由>` で手本の書式を写す（結合ごと写すなら `documents cells copy --range <like_cell> --to <cell> --formats-only`）。書式を持つセル（入力欄など）は比べない。
- 利用者がその違いを求めたとき（追加した行だけ太字にする、など）だけ、`documents apply` に `--form-differences-accepted` を付け、`--reason` にそのことを書く。

値を変えて反映する最短の流れは次のとおり。`status`・`check`・`review` を別に打つ必要はない。

1. 最初に `documents import <原本> --adopt` を打つ。取り込み済みかどうかを先に確かめる必要はない（取り込み済みなら `state: unchanged` が返るだけで、どちらの応答にも `base`・`source_sha256` がある）。続けて `documents search <語>` で番地と今の値を知る（ヒットで足りなければ `documents extraction-read <文書ID> --cell <番地>`）。応答の `value_edit` は `base`・`source_sha256` を埋めた `documents values` の要求の雛形で、`actor`・`reason`・`edits` を書き換えてファイルに保存すれば入力になる（取り込んだまま誰も変更していない候補を `--proposal` で読むと、`next_actions` が先に `documents adopt <文書ID>` を示す。採用してから採用済み文書を編集すればrecordは要らない）。
2. `documents values <文書ID> --input <編集JSON>`（形は [値・数式・フォントの編集](value-edits.md) の完成例）。行・列の追加は `documents rows insert` など。反映まで依頼されていれば、最後の編集コマンドに `--export --reviewer <担当>` を付ける（出力先は `.arp/cache/export/<原本の名前>`）（`values`・行列・書式・図形などの編集コマンド、`documents edit --steps`、`script run` のどれでも付けられる）: 編集の後にレビューの記録・書き出し・描画まで行い、応答の `export.render.images` が画像になるので、3のexportは打たない。`--dry-run` は挟まなくてよい: 全件を検証してから保存し、1件でも不正なら何も保存せずに拒否する（長い文で収まりを先に見たいときだけ使う）。
3. 2で `--export` を付けなかったときは、上の `documents export ... --reviewer` で書き出して描画する。画像を開いて確かめ、`documents apply`。applyが `ok: true` で `state: adopted` を返せば、原本は確認した出力のとおりに書き換わり、再抽出も採用済みなので、その後に `status`・`extraction-read`・`git status` で確かめ直す必要はない。

利用者が原本への反映を依頼した場合は、確認から apply まで自分で進め、人の確認を待って止めない。`--reviewer` には自分（作業している担当の名前）を書き、確認は自分で行う。止めるのは、出力も描画画像も開けない、依頼と違う変更やはみ出し・結合の崩れが見つかった、拒否を直せない、のいずれかの場合だけで、そのときは原本を変えずに理由と確認箇所を報告する。依頼が変更だけで反映を求めていなければ、採用データの変更までで止め、反映できる状態であることを報告する。

- 採用後は `documents values <文書ID> --input <編集JSON>` で値の変更を保存する（行・列の追加削除は [専用コマンド](layout-edits.md) で行う。値の変更と構造操作は順序を問わず、未適用の操作があっても値を変更できる）。反映前に `documents check <文書ID>` と `documents export <文書ID>`（`--out` なしの計画）で、書く内容と書けない内容を確かめられる。`documents diff <文書ID>` はGitのHEADとの比較で、プロジェクトがGit管理でない・文書が未コミットのときは `no_git_baseline` で拒否される。
- 数式を持つExcelは、WindowsのデスクトップExcelがあれば export に `--calculate` を付け、Excelが計算した数式の結果を候補に書き込む（付けないと編集で古くなる計算結果は空になり、Excelで開くまで表示されない）。
- 描画にはWindowsとデスクトップOffice（Excel、Word・PowerPointの文書ではそのアプリ）が必要で、PDFはWindowsが描画する。描画できなかった箇所は応答の `render.failures` に理由と直し方（`error.recovery`）とともに入り、exportは成立する。`error.recovery` に従って描画し直し、それでも描画できなければ出力したファイルを実際に開いて確認し、開けなければapplyせず、出力先と描画できなかった理由を利用者に伝えて止める（1枚も描画できなければ応答に `next_actions` はなく、`detail` が同じことを示す）。Windowsのセッションがロックされている間はExcelの範囲を描画できず、`recovery` がそう示す。HTMLは描画しないので、出力したHTMLをブラウザで開いて確認する。描画しなかったページや範囲は `documents render <文書ID> --candidate <出力パス> --out <新規PNG> [--sheet <シート> (--range <範囲> | --rows <行>) | --page <番号>]` で描画できる（`--rows 14,27-28` は見出し行とその行だけを描く）。描画画像は確認の材料であり、描画の成功を確認済みとみなさない。画像を開かずに `--layout-reviewed` を付けない。
- `documents export --out <ファイル>` は新しいファイルだけを書く。同じ出力先に出力とそのreport（`<出力>.report.json`）が残っていると `output_exists` で拒否されるので、別のファイル名にする（ファイルを省けば空いた名前を選ぶ）。出力・report・画像はapplyが終わるまで保持し、その後に利用者が成果物を求めた場合だけ残す。
- applyは、確認した出力そのものを適用し、export後に本文・原本・出力・reportが変わると拒否する（もう一度exportする）。exportの後で値を直したら、もう一度exportして画像を確認してからapplyする。出力が原本と同じバイト列（変更のない反映）なら原本を書き換えず `state: unchanged` を返す。
- applyが再抽出を採用できなかった場合は、応答が `state: ready_to_adopt` と `adoption`（理由）を返す。原本は書き換え済みなので、理由を解消して `documents adopt <文書ID>` で採用する。
- applyの応答の `written.changes` に、原本に書いた値・数式の変更（シート・セル・変更前・変更後。最大10件で、残りの件数は `written.more`）が入る。書いた内容の確認のために原本を読み直す必要はない。
- applyが採用した文書は、書き戻した原本を抽出したままの `adopted_as_extracted`（レビュー不要）になる。続けて別の変更を反映するときは、その変更のexportに `--reviewer` を付ければよい。
