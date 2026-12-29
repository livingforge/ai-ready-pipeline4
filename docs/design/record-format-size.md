# 文書記録の保存形式の縮小（設計メモ）

状態：第1段（`layout.yml` 版5、`documents elements-read`）と第2段（`extraction.json` のフォント・書式の表化、`documents extraction-read`）は実装済み。第3段は、layout の重複のうち `groups` を保存しない形で実装した（`layout.yml` 版6）。その後、`layout.yml` 版11で表・記録行・空白要素のID、表の列の並び、結合幅、抽出結果と同じフォントを保存しない形にし、`mappings.tables` を廃止した（[文書操作](../guides/documents.md)）。2026-10-13 には、第3段のうち `extraction.json` を1セル1行で保存する形（`5e486352`）と、表セルの役割・見出しを保存せず `documents elements-read` が構造解釈を再生して求める形（`layout.yml` 版12、`266462fb`）を実装した。現在の `layout.yml` は版14で、現行の形式は[文書操作](../guides/documents.md)の説明を正とする。2026-10-26 には、`extraction.json`（版3）から値と数式で決まるセルの型、Excel以外のセルの位置で決まるIDと空の表示形式、0の図形オフセットを除き、印刷設定を同じ並びの部品ごとにまとめた（記録は開発用リポジトリの `docs/records/measurement-summary.md`）。続けて版4で、シートの既定フォント・書式と結合範囲の1行を加え、`documents extraction-read` の出力を1セル1行・フォントと書式の中身はシートの既定と異なるときだけの形にした（記録は開発用リポジトリの `docs/records/measurement-summary.md`）。2026-12-21 には、抽出結果を文書のフォルダから `.arp/extractions/<ハッシュ>.json` に移して内容が同じ原本の文書で共有し、EMF・WMF を圧縮して置く形にした（記録は開発用リポジトリの `docs/records/development/document-storage-20261221.md`。以下の `extraction.json` は、その保存された抽出結果を指す）。残りは設計案で未実装。以下の分析と数値は 2026-10-11 時点のコード（`8dd16753`）と計測に基づく。 2026-12-22 には、本文（`content/*.yml`）の表の記録のキーを列の名前にし、短い記録を1行で書く形（本文の版11）にした（[文書操作](../guides/documents.md)、開発用リポジトリの開発の記録 `content-column-keys-20261222.md`）。続けて、抽出結果のセルを1セル1行から表の1行を1行にまとめる形（抽出結果の版8）にした（同じく `extraction-rows-20261222.md`）。

## 背景

`.arp/documents/<ID>/` の `extraction.json` と `layout.yml` は、原本や本文に比べて大きい。どちらも Git で管理する共有データなので（[導入先リポジトリのフォルダ管理](../guides/repository-layout.md)）、取り込み直すたびにこの大きさがコミットされる。読み込み時の解析時間とメモリもこの大きさで決まる（開発用リポジトリの `docs/records/measurement-summary.md` にある、大きな表の構造推論の計算量の「残る課題」）。

手元の検体238件（原本の合計10.8 MB、約24.5万セル）を現行コードで取り込んだ結果：

| 記録 | 合計 | 1セルあたり |
|---|---:|---:|
| 本文（`content/*.yml`） | 6.8 MB | 約28 B |
| `extraction.json` | 137.7 MB | 約560 B |
| `layout.yml` | 130.5 MB | 約530 B |

16,000行×10列の表（770 KB）では、`extraction.json` が約95 MB、`layout.yml` が約76 MB になる。status のピークメモリ約1.7 GB の大半は、この2つを解析した値と、そこから復元した本文の構造である。

## 何が大きいか

`extraction.json` のセル（キーごとの概算。正規化した JSON の字下げを含む）：

| キー | 割合 | 備考 |
|---|---:|---|
| `font` | 33% | 1文書あたりの種類は平均3程度（238件で計750種） |
| `style` | 19% | 同じく平均4程度（計946種） |
| `value` | 9% | |
| `number_format` | 8% | 大半が `General` または空文字 |
| `address`・`id`・`type`・`formula` | 各6% | `formula` は数式以外では null |
| `cached` | 6% | **読み手がない**。数式なら `value` と同じで、それ以外は null |

`layout.yml`：

| 項目 | 割合 | 内容 |
|---|---:|---|
| `element_metadata` | 59% | そのうち47%がセルごとの `font`、16%が `headers`、各6〜8%が `column`・`id`・`role` |
| `groups` | 22% | セルごとの `table`・`role`・`headers`。`role` と `headers` は `element_metadata` と重複する |
| `bindings` | 15% | セルIDごとの block・row・column |
| その他 | 4% | `rows`・`columns`・順序リスト・`merges`・`visuals` など |

## 各項目の位置付け

コードの読み書きを調べた結果（行番号は `8dd16753` のもの）。

**再計算できるキャッシュ**

- `layout.yml` の `bindings`：セルIDは `token` が区切り文字を符号化しているので、行・列の識別子に分解できる。数式セルは `formulas` の逆引き、図形は `shape_*` で決まる。読み手は `elements::decode` と `visual_elements::validate_references` だけ。
- `row_order`・`column_order`：`identity::load` が `rows`・`columns` と一致するかを検査するためだけに読む。
- `merges`・`visuals`：読み込みのたびに再計算している。`blanks` はコードからは読まれない。
- `notes`・`block_titles`：抽出結果の R001 と `mappings.tables`（版11で廃止）から決まる。
- `extraction.json` の `cached`：読み手がない。`id` も形式と位置から決まる（Excel は `c-<シート番号>-<番地>`）。

**正本（ほかに記録がない）**

- `layout.yml` の `history`、および構造操作の適用後に番地と一致しなくなった行・列の識別子（Excel）。
- `element_metadata` のフォント：`documents values` でフォントを編集してから適用するまでの間は、これが正本になる（export は抽出結果との差を書き戻す）。
- 未適用の行・列の挿入で値を入れたセル：本文と `element_metadata` にしかない。
- `groups`：最後の取り込みか structure-save の時点の構造解釈の写しである。再計算には推論のやり直しが要り、ARP の版で結果が変わりうるので、正本として扱う。

**Agent と利用者が直接読むもの**

- `extraction.json` のセルの `font`（[文書操作](../guides/documents.md)、スキル `arp4` の `references/reading.md`、`arp4-edit` の `references/value-edits.md`）。
- `spec structure read` の `original_cells`（抽出結果のシートをそのまま渡す）。
- `layout.yml` の `element_metadata` の `role`・`headers`・結合の幅・`font`、および `visuals`（版12以降、`role`・`headers` は保存せず、`documents elements-read` の出力で返す）。

形を変える場合は、ガイドとスキルを同時に直すか、CLI の読み出しで同じ情報を返す。

## 提案

段階ごとに独立してコミットできる順に並べる。サイズは検体238件での試算（Python で同じ規則のとおり書き出した値）。

### 第1段：layout.yml のフォントの表化と、再計算できる項目の削除

実装済み。Agent は `layout.yml` を直接読まず、`documents elements-read` がフォントを解決した要素メタデータと visuals を `document-elements` 契約の形で書き出す。

- `element_metadata` のセルの `font` を、シートごとの `fonts` 表の番号に置き換える。値を表に持つので、フォント編集後も layout だけで完結し、抽出結果を参照しなくてよい。
- `bindings`・`row_order`・`column_order` を保存しない。`decode` は ID から求める。順序の検査は不要になる。
- 試算：layout 130.5 MB → 77.3 MB（−41%）。
- 影響：`documents/elements.rs`（encode・decode）、`documents/identity.rs`、`visual_elements.rs`、`documents/diff.rs`、`contracts/document-schemas.json` の `document-layout`、テストの固定データ、ガイドとスキルのフォントの説明。

### 第2段：extraction.json のフォント・スタイルの表化と `cached` の削除

実装済み。メモリ上でも保存形式のまま持ち、フォント・書式を読む箇所と、セルをハッシュ・比較する箇所だけが表を引く（`crate::extraction`）。セルのハッシュは各セルにフォント・書式・`cached` を戻した形で求めるので、照合の結果は変わらない。Agent は `documents extraction-read` で従来の形を読む。経緯は開発用リポジトリの `docs/records/measurement-summary.md`（検査のメモリ削減の記録）を参照。

- シートごとに `fonts`・`styles` 表を持ち、セルは番号で参照する。`cached` は保存しない。
- 試算：抽出結果 137.7 MB → 64.8 MB（−53%）。第1段と合わせて記録全体で −47%。
- 必須の前提：セルの同一性の判定を、番号ではなく表を引いた後の内容で行う。
  - 対象は、補正記録の `cell_hash`（`document_structure/corrections.rs`、`rebase.rs` の照合）、`carry::content`、`identity::reimport` の比較、`excel/fonts.rs` の読み戻しの比較である。
  - 番号のまま比べると、表の並びが変わっただけで別のセルとみなされ、フォントを変えても同じセルとみなされる。
  - セルを読む約55か所は、表を引く関数を経由させる。セルを複製してシートやスライドレイアウトを作る箇所（`slides.rs`）は、表も一緒に移す。
- JSON ポインタ（`/sheets/i/cells/j/value`・`formula`）は変わらないので、検索の出典・capture の出典 ID・台帳の根拠はそのまま使える。

### 第3段（要判断）

- `role`・`headers` の重複を解消する。実装では逆に `groups` を保存せず、エンコードのときに要素メタデータから求める（`groups` は表の要素ID・役割・見出しの写しである）。layout は 77.3 MB → 49.1 MB（−36%）になった。要素メタデータの形は変わらないので、`elements-read` と差分表示はそのまま読める。
- `extraction.json` の正規化 JSON を「1セル1行」にする。抽出結果はさらに −41%（64.8 MB → 38.3 MB）。すべてのハッシュの基準が変わる。行単位の Git 差分は今より読みやすくなる。（`5e486352` で実装済み。2026-12-22 に版8で表の1行を1行にまとめる形へ改めた）
- `groups` を構造解釈の再生から求める。推論の結果を版で固定する仕組み（推論の版番号か結果のハッシュ）がないと、ARP の更新で本文の枠がずれるため、勧めない。（表セルの役割・見出しについては版12で再生から求める形を採った。本文の枠を決める表の区分と木の形は保存したまま、構造解釈の要約 `structure_sha256` と比べた食い違いを `structure_outdated` で示す。[文書の構造解釈](../guides/document-structure.md)を参照）

全段を適用すると、記録は 268 MB → 97 MB（−64%）になる。

## 移行

互換方針（開発用リポジトリの `AGENTS.md`）に従い、旧形式を読む経路は設けない。各段の変更後は次のようになる。

- 既存の文書は `documents import --force` で取り込み直す。記録のバイトが変わるため、取り込み直した文書の指紋が変わり、採用済みの文書はレビューのやり直しになる。export の確認記録も無効になる。
- 第2段は抽出結果のハッシュも変える。補正記録の `baseline_extraction_hash` とセルの `sha256` が合わなくなるので、構造解釈のレビューは保留に戻る。読み取りの記録も、照合できなかったものは落ちる。仕様台帳の根拠は、取り込み直した抽出結果に対して古いものとして報告される。
- 移行の手順はガイドに書く。CLI の契約が変わるので `sync_docs` で生成物を更新する。

## 判断が必要な点

1. 各段の適用で既存文書のレビューがやり直しになることを受け入れるか。第2段では構造解釈のレビューと読み取りの記録も戻る。
2. Agent が `extraction.json` と `layout.yml` のフォントを直接読む手順を、表の番号を引く手順に改めるか。それとも CLI で解決済みのフォントを返す読み出しを用意するか。
3. 第3段のうち、どれを採るか。
