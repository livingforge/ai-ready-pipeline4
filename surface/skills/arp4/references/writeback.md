# 原本への反映

採用済み文書の変更を export し、描画した画像で表示を確認して原本へ apply する。まだ取り込んでいない原本を変更するときは、先に `documents import <原本> --adopt` で採用してから編集する（`documents status <文書ID>` は取り込み前の原本を `not_imported` と返し、`next_actions` に取り込むコマンドを示す）。反映は次の2コマンドで行う。

1. `documents export <文書ID> --reviewer <担当> --out .arp/cache/export/<新規名>.<原本と同じ拡張子>`: レビューを記録し、変更を書いた新しいファイルとその `.report.json` を作り、変更箇所をPNGに描画する。応答の `render.images[].image` が描画した画像のパスで、Excelは変更したシートの変更セルの周囲（行・列・図形を変えたシートは使用範囲）、Word・PowerPoint・PDFは先頭から10ページまで。
2. 画像を画像の閲覧機能で実際に開き、変更箇所と周囲の折り返し・はみ出し・結合・印刷配置を確認する。
3. `documents apply <文書ID> --reviewer <担当> --reason "<画像で確認した範囲と結果>" --layout-reviewed`: 1のファイルを確認済みとして記録し、原本へ書き、原本を再抽出して採用する（応答 `state: adopted`）。出力ファイルのパスやハッシュを渡す必要はない。applyは、文書の今の内容から作られた最新のexportを使う。

値を変えて反映する最短の流れは次のとおり。`status`・`check`・`review` を別に打つ必要はない。

1. 最初に `documents import <原本> --adopt` を打つ。取り込み済みかどうかを先に確かめる必要はない（取り込み済みなら `state: unchanged` が返るだけで、どちらの応答にも `base`・`source_sha256` がある）。続けて `documents extraction-read <文書ID>`（`--out` なしで応答に番地・値が出る。`--cell <番地>` でそのセルだけ）を読み、変える番地・旧値を知る。応答の `value_edit` は `base`・`source_sha256` を埋めた `documents values` の要求の雛形で、`actor`・`reason`・`edits` を書き換えてファイルに保存すれば入力になる（取り込んだまま誰も変更していない候補を `--proposal` で読むと、`next_actions` が先に `documents adopt <文書ID>` を示す。採用してから採用済み文書を編集すればrecordは要らない）。
2. `documents values <文書ID> --input <編集JSON>`（形は [値・数式・フォントの編集](value-edits.md) の完成例）。行・列の追加は `documents rows insert` など。`--dry-run` は挟まなくてよい: 全件を検証してから保存し、1件でも不正なら何も保存せずに拒否する（長い文で収まりを先に見たいときだけ使う）。
3. 上の `documents export ... --reviewer` で書き出して描画し、画像を開いて確かめ、`documents apply`。applyが `ok: true` で `state: adopted` を返せば、原本は確認した出力のとおりに書き換わり、再抽出も採用済みなので、その後に `status`・`extraction-read`・`git status` で確かめ直す必要はない。

利用者が原本への反映を依頼した場合は、確認から apply まで自分で進め、人の確認を待って止めない。`--reviewer` には自分（作業している担当の名前）を書き、確認は自分で行う。止めるのは、出力も描画画像も開けない、依頼と違う変更やはみ出し・結合の崩れが見つかった、拒否を直せない、のいずれかの場合だけで、そのときは原本を変えずに理由と確認箇所を報告する。依頼が変更だけで反映を求めていなければ、採用データの変更までで止め、反映できる状態であることを報告する。

- 採用後は `documents values <文書ID> --input <編集JSON>` で値の変更を保存する（行・列の追加削除は [専用コマンド](layout-edits.md) で行う。値の変更と構造操作は順序を問わず、未適用の操作があっても値を変更できる）。反映前に `documents check <文書ID>` と `documents export <文書ID>`（`--out` なしの計画）で、書く内容と書けない内容を確かめられる。`documents diff <文書ID>` はGitのHEADとの比較で、プロジェクトがGit管理でない・文書が未コミットのときは `no_git_baseline` で拒否される。
- 数式を持つExcelは、WindowsのデスクトップExcelがあれば export に `--calculate` を付け、Excelが計算した数式の結果を候補に書き込む（付けないと編集で古くなる計算結果は空になり、Excelで開くまで表示されない）。
- 描画にはWindowsとデスクトップOffice（Excel、Word・PowerPointの文書ではそのアプリ）が必要で、PDFはWindowsが描画する。描画できなかった箇所は応答の `render.failures` に理由と直し方（`error.recovery`）とともに入り、exportは成立する。そのときは出力したファイルを実際に開いて確認し、開けなければapplyせず、出力先と描画できなかった理由を利用者に伝えて止める（1枚も描画できなければ応答に `next_actions` はなく、`detail` が同じことを示す）。Windowsのセッションがロックされている間はExcelの範囲を描画できず、`recovery` がそう示す。HTMLは描画しないので、出力したHTMLをブラウザで開いて確認する。描画しなかったページや範囲は `documents render <文書ID> --candidate <出力パス> --out <新規PNG> [--sheet <シート> --range <範囲> | --page <番号>]` で描画できる。描画画像は確認の材料であり、描画の成功を確認済みとみなさない。画像を開かずに `--layout-reviewed` を付けない。
- `documents export --out` は新しいファイルだけを書く。同じ出力先に出力とそのreport（`<出力>.report.json`）が残っていると `output_exists` で拒否されるので、別のファイル名にする。出力・report・画像はapplyが終わるまで保持し、その後に利用者が成果物を求めた場合だけ残す。
- applyは、確認した出力そのものを適用し、export後に本文・原本・出力・reportが変わると拒否する（もう一度exportする）。exportの後で値を直したら、もう一度exportして画像を確認してからapplyする。出力が原本と同じバイト列（変更のない反映）なら原本を書き換えず `state: unchanged` を返す。
- applyが再抽出を採用できなかった場合は、応答が `state: ready_to_adopt` と `adoption`（理由）を返す。原本は書き換え済みなので、理由を解消して `documents adopt <文書ID>` で採用する。
- applyの応答の `written.changes` に、原本に書いた値・数式の変更（シート・セル・変更前・変更後。最大10件で、残りの件数は `written.more`）が入る。書いた内容の確認のために原本を読み直す必要はない。
- applyが採用した文書は、書き戻した原本を抽出したままの `adopted_as_extracted`（レビュー不要）になる。続けて別の変更を反映するときは、その変更のexportに `--reviewer` を付ければよい。
