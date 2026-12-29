## 基本の流れ

コマンドは `arp4 documents <サブコマンド>`（`documents` を省かない）。応答は1行JSON（最大16 KiB）。切らずに全部読む。文書IDは原本フォルダからのパス（`設計/注文.xlsx`）。応答の `document_id` や `places` のキーをフォルダから全部写し、位置引数で1回書く（ファイル名だけでは見つからない）。`--proposal`・`--adopted` は拒否の `next_actions` が示したときだけ付ける。

1. **取り込む**: 最初に `documents import <原本> --adopt`（取り込み済みでも打つ。`state: unchanged` が返るだけ）。探す語が分かっていれば同じ呼び出しで2の検索を、依頼が編集するシートを挙げていればその `extraction-read` を続ける。
   - 例: {{run: arp4 documents import docs/order.xlsx --adopt && arp4 documents search SO-01417}}
   - 応答に編集で使う `base`・`source_sha256`、シート名 `sheets` がある。
   - 未初期化のフォルダでは、`docs/` の下の原本のimportが先に初期化する（応答の `initialized`。`.arp/` に設定を作るだけで、原本は変えない）。原本が `docs/` の外にあって `no .arp/config.yml found` で拒否されたら、利用者に尋ねずに `documents init --sources <原本のフォルダ>` を打ってから取り込み直す。
2. **探す・読む**: 次のどれか1つ。`page.next_offset` があれば続きも読む。
   - `documents search <語> [<語>…] --places`: **どこに書いてあるかを広く調べるとき**（影響する箇所の洗い出し、もれなく集める、何件も当たりそうな語）。1件1行の短い応答で、`places` の文書ID → シートの下に `番地 行の名前: 見つかった文字の前後` を並べる。文書IDの後に ` | ` で並ぶ名前は、同じ行を持つ同じフォルダのファイル。検索語を2つ以上渡すと、`queries` に語ごとに並ぶ。続けて、必要なセルだけを `extraction-read <文書ID> --sheet <シート> --cell <番地>[,<番地>…]` で読む。
   - `documents search <語> [<語>…]`（`--document <文書ID>` で1文書）: 値を知りたいとき。行の全部の値が返る。表の行のヒットは `tables` の `sheet`・`columns` と項目の `row` で番地が決まる（列 `D`・`row` 1418 → `D1418`）。`values` は数値セルを数値、文字セルを文字で返し、数式は `formulas` にある。見出しだけの短い行は下の行の文字を `below` に持つ。応答中の `d1` などはその応答だけの名前で、他のコマンドには `document_id` を渡す。
   - `documents extraction-read <文書ID> [--sheet <名前>] [--cell <番地>]`: セルを `[番地, 値]` で返す。`documents elements-read <文書ID> [--sheet <名前>]`: 編集で指す要素IDと今の `value`（PowerPointのスライドは `--sheet slide-1`）。どちらも応答の `value_edit` が `base`・`source_sha256` を埋めた編集要求の雛形。
   - `documents view <文書ID> --format md`: 文書全体を応答の `view` のファイルに書くので、それを読む（書く先は選べない）。行番号・番地がないので、質問に答えるときや文書全体を読むときに使い、編集の下調べには使わない。
   - 一覧と状態: `documents status`。
