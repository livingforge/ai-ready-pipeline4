# 表・図・画像の文書表現案

状態: 文書モデル内の構造修正記録と派生する整理YAML、WindowsのExcelによる指定範囲のPNG描画、画像領域と版の対応、セルの多段見出し参照、読取状態、内容ハッシュ付きレビュー、captureへの接続、画像の読取（`visuals`）と関係（`graph`）、Word・PPTX・PDF・HTMLの構造解釈、画像の図形・接続線・グラフの値の推定（抽出JSONの `picture`）は実装済みです。[利用ガイド](../guides/document-structure.md)と[実装契約](../reference/document-structure-contract.md)を参照してください。以下は、図・画像・複数形式へ拡張するための設計案です。以下のサンプル自体はCLIの入力契約ではありません。

複雑な表と図を、原本の表示と照合できる構造として保持し、その構造を根拠に要件・仕様を抽出する。YAMLは記述形式であり、以下でデータの意味を定める。原本への描画・書き戻しまでを保証する形式ではない。

## 位置付け

原本 → 機械抽出と原本のレンダリング → LLMによる構造の読取 → 独立レビュー → 要件・仕様の意味抽出、の順に処理する。

保持する情報は三つに分ける。

- 根拠: 文書ID、原本ハッシュ、原本位置、レンダリング画像とそのハッシュ。
- 文書構造: 原文、表のセルと結合、見出し対応、図の要素・接続・配置、読取状態。
- 意味解釈: 要件・条件・数量・関係。既存の意味モデルに接続し、根拠として文書構造の要素を参照する。

構造の読取もLLMの判断を含む。見出し対応や接続先を、機械的に確定した事実として扱わない。根拠と判断者、読取方法、レビュー状態を保存する。

現在の `contracts/specification-schema.json` の `value.kind: table` は原文の出典参照を持つ意味モデルである。この設計の表は、その前段に置く文書モデルであり用途が異なる。現在の文字列引用に画像説明を混ぜ、原文からの完全一致引用として扱うことはしない。

## 共通規約

- IDは文書表現内で一意のローカルID。永続的な要件IDではない。別の原本版との同一性はIDの一致だけで判断しない。
- 原本ハッシュはSHA-256。画像も実際のバイト列のハッシュを保持する。下の例の `SOURCE_SHA256` 等は説明用の置き場所であり、有効なハッシュではない。
- 保存パスはリポジトリ相対。原本は既存の文書管理規約に従う。参照中の画像は削除可能な一時キャッシュだけに置かない。具体的な保存先は実装時に決定する。
- `regions` は原本位置と表示画像内の領域を結ぶ。ページ・スライド番号は1始まり。Excelはシートとセル範囲、Word/PDFはページを指定する。
- `bbox` は `[x, y, width, height]`。画像左上を原点として幅・高さを1に正規化し、画像全体を基準とする。切り抜き画像を使う場合も、元画像との座標変換を保持する。
- 複数ページにまたがる表・図には複数のregionを対応させる。結合範囲の行列番号と画像座標は別に保持する。
- `evidence` はregionのID参照。要素ごとに根拠を指定する。文字列とその引用位置を取得できる場合は既存の文字出典にも対応付ける。
- `reading.method` は `parser` / `vision` / `human`、`reading.review` は `pending` / `accepted` / `rejected`。実行者・モデル・対象ハッシュを別途判断記録に結び付ける。モデル名が不明な場合は作らない。
- YAMLはJSON互換のマッピング・配列・スカラーで表す。独自タグやアンカーに参照の意味を持たせず、IDで参照する。重複キーは拒否する。原文は文字列として保持し、日付・数値へ暗黙変換しない。

## 表

表は論理グリッドとセルのリストで保持する。行・列は1始まり。`span` は行数・列数で、省略時は `[1, 1]`。結合セルは左上の起点だけを登録する。

`headers` は、そのセルを説明する見出しセルのIDを明示する。行列位置と結合だけでは、多段見出し・途中に再出現する見出し・非矩形の見出し範囲を十分に表せないためである。

```yaml
id: table_performance
kind: table
shape: {rows: 3, columns: 3}
source:
  document: requirements
  sha256: SOURCE_SHA256
regions:
  - id: table_region
    sheet: 性能
    range: A1:C3
    image: assets/performance.png
    image_sha256: IMAGE_SHA256
    bbox: [0.0, 0.0, 1.0, 1.0]
reading: {method: vision, review: pending}
cells:
  - id: h_process
    at: [1, 1]
    span: [2, 1]
    role: column_header
    text: "処理"
    text_state: read
    evidence: [table_region]
  - id: h_performance
    at: [1, 2]
    span: [1, 2]
    role: column_header
    text: "性能"
    text_state: read
    evidence: [table_region]
  - id: h_normal
    at: [2, 2]
    role: column_header
    text: "通常時"
    text_state: read
    headers: [h_performance]
    evidence: [table_region]
  - id: h_peak
    at: [2, 3]
    role: column_header
    text: "繁忙時"
    text_state: read
    headers: [h_performance]
    evidence: [table_region]
  - id: r_search
    at: [3, 1]
    role: row_header
    text: "検索"
    text_state: read
    evidence: [table_region]
  - id: v_normal
    at: [3, 2]
    role: data
    text: "200ms"
    text_state: read
    headers: [r_search, h_performance, h_normal]
    evidence: [table_region]
  - id: v_peak
    at: [3, 3]
    role: data
    text: "500ms"
    text_state: read
    headers: [r_search, h_performance, h_peak]
    evidence: [table_region]
open_issues: []
```

読取状態は次のように区別する。

| 状態 | text | 意味 |
|---|---|---|
| `read` | 空でない文字列 | 原文として読めた文字列 |
| `empty` | `""` | 表示上空欄であることを確認済み |
| `unreadable` | `null` | 対象は確認したが文字を読めない |
| `not_examined` | `null` | まだ確認していない |

結合に覆われた位置には独立セルを作らない。結合に覆われていない位置はすべてセルで表し、未確認を空欄に変換しない。結合セルの背後に機械抽出された値がある場合は、表示上の文字列へ混ぜず、原本抽出情報として保持して差異を記録する。

セル内の表・画像は `content_refs` で別要素へ参照する。セルの本文は `text` に残す。脚注・凡例も独立要素として保持し、`note_refs` で適用対象へ結ぶ。これらの参照は循環を禁止する。

複数ページの表では物理的な各断片と論理表の対応を記録する。繰り返された見出しを削除する前に、各出現箇所の根拠を保持する。同一表と確定できない場合は別の表として残し、統合候補を未解決事項にする。

## 図

図形・テキスト・接続線・視覚的なグループを個別に保持する。配置やグループ化だけを根拠に、業務上の所属・処理順・因果関係を断定しない。

```yaml
id: diagram_application
kind: diagram
source:
  document: workflow
  sha256: SOURCE_SHA256
regions:
  - id: slide_region
    slide: 3
    image: assets/slide-3.png
    image_sha256: IMAGE_SHA256
    bbox: [0.0, 0.0, 1.0, 1.0]
reading: {method: vision, review: pending}
groups:
  - id: visual_group
    text: "申請システム"
    text_state: read
    evidence: [slide_region]
nodes:
  - id: request
    text: "申請"
    text_state: read
    shape: rectangle
    parent: visual_group
    bbox: [0.1, 0.3, 0.2, 0.15]
    evidence: [slide_region]
  - id: approval
    text: "承認？"
    text_state: read
    shape: diamond
    parent: visual_group
    bbox: [0.4, 0.3, 0.2, 0.15]
    evidence: [slide_region]
  - id: register
    text: "登録"
    text_state: read
    shape: rectangle
    parent: visual_group
    bbox: [0.7, 0.3, 0.2, 0.15]
    evidence: [slide_region]
edges:
  - id: e1
    source: request
    target: approval
    direction: forward
    text: ""
    text_state: empty
    evidence: [slide_region]
  - id: e2
    source: approval
    target: register
    direction: forward
    text: "はい"
    text_state: read
    evidence: [slide_region]
open_issues:
  - target: approval
    kind: missing_branch
    message: "この図には「いいえ」の遷移先が示されていない"
```

`direction` は `forward` / `reverse` / `both` / `none` / `unknown`。接続の有無と矢印方向の不明を分ける。接続先が読めない場合は端点を `null` とし、候補と理由を未解決事項に残す。近接する図形へ自動的につなげない。本文の `diagram`（[利用ガイド](../guides/documents.md)）は読み手のために近接から推定した端を注記付きで示すが、解釈の端点はその推定を原本の画像で確かめてから記録する。

線の交差は接続とみなさない。分岐点が確認できる場合はjunctionノードを置く。必要に応じて接続ポート・折れ点・線種・矢印端を保持する。色や線種が意味を持つ場合は凡例との対応を根拠にする。図形種別が不明でも要素を捨てず `shape: unknown` とする。

## 画像・その他の視覚要素

写真・画面キャプチャは `kind: image` として、共通のsource・regions・readingに加えて、文字領域の `texts`、説明の `description`、未解決事項を持つ。説明はLLMによる解釈であり、画像内の原文文字列とは区別する。対象領域を持つ文字要素には表と同じtext_stateを使う。

グラフは軸・系列・凡例・単位の構造が必要なため、初期段階では画像として保持する。目盛りからの推定値を原文の正確な数値に変換しない。グラフ専用スキーマは後続の設計対象とする（その後、画素からの推定値を抽出JSONの `picture.chart` に持つようになった）。

## 検証とレビュー

機械検証と意味のレビューを分ける。

| 機械検証 | 原本とのレビュー |
|---|---|
| フィールド型、列挙値、未知キー、重複ID | セル・図形・文字・脚注の見落とし |
| セル範囲外、結合の重複、グリッドの欠落 | 結合範囲と見出し対応の正しさ |
| headersの参照先が見出し、参照循環なし | 多段見出し、単位、例外の適用範囲 |
| ノード・グループ・端点・根拠の参照整合 | 矢印方向、交差と接続、包含の読み取り |
| 座標範囲、正の幅・高さ、画像のハッシュ | レンダリングの欠落・切れ・文字化け |
| textとtext_stateの整合 | 読取文字列と説明・推測の混同 |

JSON Schemaでは型や列挙値などを検証し、ID解決・セルの重なり・参照循環・ハッシュ照合はコードで検証する。スキーマを通っただけではレビュー済みにしない。

未確認・判読不能・曖昧な見出し対応・接続不明を残した要素は、網羅性確認済みと扱わない。対象範囲の未解決事項は正式な生成の判定へ引き継ぐ。図の存在自体を検出できなかった場合もあるため、抽出済み要素だけでなくページ・シート全体との照合を必要とする。

原本、レンダリング、対象構造のいずれかが変わったら、以前のレビューをそのまま採用しない。独立レビューでは実際に確認した対象と判断者を記録する。

## 実装に進む順序と完了条件

1. この案を基に型定義・JSON Schema・有効例と無効例を作成する。まず表、次に図・画像の順で扱う。
2. 原本の表示と対応するregionを生成し、構造読取タスクへ渡す。原本ハッシュとレンダリング条件を固定する。
3. LLM返信を構造検証し、独立レビューと未解決事項を保存する。
4. 視覚的根拠の参照をcapture・意味抽出・レビュー・registryへ通す。文字列引用と領域根拠の契約をここで具体化する。
5. 書き戻し対応は別途判断する。読取結果を保存できることを、Officeで同じ表示を再現できる保証にしない。

確認用入力には、縦横結合、多段見出し、空欄と判読不能、入れ子表、複数ページ、分岐・交差線・包含、画像だけのページを含める。構造の保持だけでなく、誤読・未抽出が未解決として残り、原本版変更でレビューが失効することを確認する。

この設計文書は実装ルールの追加や複製を行わない。保存形式の移行は開発用リポジトリの `AGENTS.md` の方針に従う。

## 参考資料

調査日: 2026-09-23。以下は設計の参考であり、この案が各仕様と互換であることを意味しない。

- [DoclingDocument](https://docling-project.github.io/docling/concepts/docling_document/): 文書階層、表・画像、出典、領域とYAML表現例。
- [Docling serialization](https://docling-project.github.io/docling/concepts/serialization/): 行列結合の保持と出力形式ごとの差。
- [W3C multi-level headers](https://www.w3.org/WAI/tutorials/tables/multi-level/): セルIDを用いた複数見出しとの対応。
- [Cytoscape.js elements](https://js.cytoscape.org/#notation/elements-json): ノード・エッジ・親要素・配置。
- [OpenDocument 1.3 schema](https://docs.oasis-open.org/office/OpenDocument/v1.3/cs01/part3-schema/OpenDocument-v1.3-cs01-part3-schema.html): 結合セル、図形、コネクター、グループ。
- [YAML 1.2.2](https://yaml.org/spec/1.2.2/): データ表現とスカラー型。
