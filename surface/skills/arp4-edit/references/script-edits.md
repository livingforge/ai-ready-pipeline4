# スクリプトによるExcelの編集

条件で選んだ複数のセル・行をまとめて変えるとき、別のシートの値を条件にして行を選ぶとき、同じ変更を複数の文書に行うときは、Pythonのスクリプトを書いて `documents script run` で実行する。読む・選ぶ・書くが1回のコマンドで済み、シートを読んで番地と今の値を書き写す必要がない。`table()`・`cells()` はシートの全行を返すので、ページ送りによる読み落としがない。1つのセルを変えるだけなら [値・数式・フォントの編集](value-edits.md) の `documents values` でよい。

- 対象はExcelだけ。実行は `documents script run <文書ID> --file <スクリプト.py> --reason "<変更の理由>" [--arg <名前>=<値>] [--expect-values <件数>] [--export <出力> --reviewer <担当>]`。原本を初めて扱うときは、先に `documents import <原本> --adopt` を打つ。スクリプトの前に `extraction-read`・`elements-read`・`search` でシートを読まない（スクリプトが自分で読む）。
- スクリプトは普通のPythonで、次の関数だけを使う。ファイル・ネットワークと、追加で入れたモジュールは使えない。
  - `table(sheet, header=None)`: 見出しの行の下の記録のリスト。記録は見出しの文字をキーにした辞書（`r["数量"]`）で、今の値（未適用の編集を反映した値）と `_row`（今の行番号）を持つ（`_sheet`・`_cells` は `update` が使う）。`header` を省くと値のある最初の行が見出しになり、見出しは空のセルの手前まで。見出しが別の行にあるときは行番号（`header=3`）、途中に空や結合したセルがあるときは範囲（`header="B3:F3"`）を渡す。記録は空の行の手前まで。結合したセルは左上だけが値を持ち、ほかは `None`。
    - 日付のセルは通し番号（`45750`）で読む。`date(r["日付"])` が `"2025/04/03"` の形の文字にするので、`date(r["日付"]) >= "2025/04/01"` のように比べる（数値でない値はそのまま返す）。書くときもこの形で書く。
    - 数式のセルは計算結果で読む。未適用の編集で計算の元が変わった数式と、行・列の挿入や削除で動いた数式は、反映した後もExcelが計算するまで結果が分からないので、記録にその見出しが入らない（`r["金額"]` は `KeyError`）。計算の元の列で選ぶ。
  - `update(record, {"<見出し>": <値>})`: その記録のセルに値を書く。数式を書くときは `formula=True` を付け、`"=B4*C4"` のように書く。
  - `cells(sheet)`: 値か数式のあるセルのリスト（`address`・`row`・`column`・`value`・`formula`・`number_format`）。結果が分からない数式の `value` は `None`。表でない場所を読むときに使う。
  - `write(sheet, cell, value, formula=False)`: 1つのセル（`"C12"`）に値を書く。番地は、いま見えている番地（`cells()` の `address`）。
  - `sheets()`: シート名のリスト。
  - `run("<コマンド>", <オプション>=<値>, …)`: 行・列・書式などの編集コマンドを実行して応答を返す（`run("rows insert", sheet="受注", after=3, count=1)`、`run("format", sheet="受注", range="A2:F2", bold=True)`）。オプションは各コマンドの `--help` のとおりで、`--style-from` は `style_from`、`--from` は `from_`（`from` はPythonの予約語）、フラグは `True`。`reason` は省くと `--reason` の値になる。
  - `args["<名前>"]`: `--arg <名前>=<値>` で渡した文字列。`print(…)` の出力は応答の `output` に返る。
- 今の値（`before`）や `base` は書かない。スクリプトが読んだ値をそのまま使う。
- 完成例（備考が「分納」の受注の数量を2倍にする）:

  ```python
  for r in table("受注明細"):
      if r["備考"] == "分納":
          update(r, {"数量": r["数量"] * 2})
  ```

  ```run
  arp4 documents script run ledger.xlsx --file double.py --reason "分納の受注の数量を2倍にする"
  ```

  スクリプトのファイルは `.arp/` の外（プロジェクトのルートなど）に置く。
- 完成例（別のシートの値で選ぶ: 「顧客」シートで地域が関東の顧客の受注の単価を1.1倍にする）:

  ```python
  chosen = {c["顧客コード"] for c in table("顧客") if c["地域"] == "関東"}
  for r in table("受注明細"):
      if r["顧客コード"] in chosen:
          update(r, {"単価": r["単価"] * 1.1})
  ```

- 完成例（状態が「取消」の行を削除する。行番号がずれないように下から）:

  ```python
  for r in reversed(table("受注明細")):
      if r["状態"] == "取消":
          run("rows delete", sheet="受注明細", from_=r["_row"])
  ```

- 同じ変更を複数の文書に行うときは、同じスクリプトを文書ごとに実行する（`documents script run <文書ID> --file …` を文書の数だけ）。
- 確かめるための `--dry-run` は挟まない。書くスクリプトをそのまま実行し、応答の `values` と `written.edits` で確かめる。違っていたら `documents script undo <文書ID>` で戻し、直して実行し直す。シート名や見出しが分からないときは、`print()` だけのスクリプトを実行する（何も書かないスクリプトは何も記録しない）。`extraction-read` や `--out` の書き出しを自分で集計しない。
- 変わるセルの数が分かるとき（依頼が「10件」「この3行」と示している、表の行数から決まる）は、`--expect-values <件数>` を付ける。件数は書くセルの数で、1つの記録の2列を変えれば2と数える。違う数を書いた実行は何も記録されず `values_differ` が返る（`error.values` が書いた数、`error.written` が書いたセルの最初の10件）。条件を直して同じコマンドを打つ。スクリプトの中で `assert len(chosen) == 10` と確かめてもよい（失敗すると `script_failed`）。
- スクリプトが書いた内容は全部まとめて記録される。途中でエラーになるか、編集が1件でも拒否されると、何も記録されず `script_failed` が返る（`error.line` がスクリプトの行、`error.traceback` がPythonのエラー、`error.error` が拒否そのもの）。`write()`・`update()` の値は、後で `cells()`・`table()`・`run()` を呼ぶときかスクリプトの終わりにまとめて書かれるので、その拒否では `error.line` がないか、書いた行より後の行を指す。`error.error.target` のセルに書いている行を探す。その行を直して同じコマンドをもう一度実行する。
- 応答の `values` が書いた値の数、`written.edits` が書いたセル（最大10件で、残りの件数は `written.more`）、`commands` が `run()` の応答。書いた内容を確かめるために読み直さない。件数が依頼と合うかは `values` で確かめる。`state: unchanged` は、条件に合うセルがなかったか、値がすでにそのとおりだったことを示す。`not_calculated` があれば、そのセルの計算結果を条件や計算に使っていないか確かめ、使っていれば計算の元の列で選び直す。
- 取り消しとやり直し: `documents script undo <文書ID>` は、直前のスクリプトの実行を取り消して文書を実行前に戻す。`documents script redo <文書ID>` は取り消した実行をやり直す。どちらも、その実行の後に文書が変わっていると `document_changed` で拒否される（後に記録した操作は `documents operations remove` で先に取り消す。後に値を変えたときは、値を編集し直す）。`documents script history <文書ID>` が実行の一覧（`state: done`・`undone`）と、実行したスクリプトの保存先 `script` を返す。前と同じ変更を別の文書に行うときは、その `script` を `--file` に渡す。原本へ反映（`documents apply`）した後は取り消せない。
- 原本への反映は [原本への反映](writeback.md) のとおり `documents export` と `documents apply` で行う。スクリプトは原本のファイルを変えない。利用者が原本への反映も求めているときは、`script run` に `--export --reviewer <自分の名前>` を付ける（出力先は `.arp/cache/export/<原本の名前>`）。実行、レビューの記録、exportと描画が1回で済む（`--calculate`・`--no-render` は `documents export` と同じ）。続けて応答の `export.render.images[].image` をすべて開いて確かめ（1枚ごとに別の変更が描かれている）、`next_actions` の `documents apply` を打つ。使えない出力先（同名の出力がある、`.arp/cache/export/` の外など）は、スクリプトを実行する前に拒否される。実行の後でexportが拒否されたときは、応答の `export.state` が `refused` になる。スクリプトの編集は記録済みなので、`export.error` を直して `next_actions` のexportを打つ。
