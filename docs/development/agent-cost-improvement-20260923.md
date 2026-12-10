# Agent往復削減の実装と測定（2026-09-23）

## 実装

- 分類（module・関係・重複キー）の診断と、引用展開・条件の検証を分離した。分類が不正でも独立して確認できる問題は同じ応答で返す。共有語彙の名称競合も、項目の診断と同時に返す。JSON構造不正・古いpacket・引用展開不能など、前提を満たさない検査は引き続き停止する。全検査が常に一回で完了するという意味ではない。
- workflowの抽出返信で、itemsが参照する登録済みmoduleの正式名をCLIが補完する。`modules` は新規定義だけ（なければ空object）でよい。明示された名前は上書きせず、競合を検出する。未知のIDは推測しない。保存・検証する返信には定義を展開し、正本の形式は維持する。
- submit成功応答にreceiptを含める。advanceでタスクが退役しても、提出時に確保した完全なtask IDで同じ提出の結果を返す。結果を受信できなかった際は既存のreceiptコマンドで確認できる。
- 配布Agentへ、診断一式の一括修正とrevision付きdraft差分を指示する。validate-replyは状態を保存しないため、draftが存在しない場合との違いを明記した。事前検証と提出は検証成功時だけ続行する一回のツール呼出しにまとめられる。新しい一括コマンドは追加していない。
- ページサイズは未検証ホストでは12000を維持する。同じホストで全文表示を実測した場合のみ、その上限をタスク開始時に選ぶ。全原文の確認と独立レビューは維持する。

## 再現可能なページ測定

固定JSONを既存のpaging実装で読み、JSONの全末端値を再構成して一致を確認する。文字列断片はUTF-8のbyte offset、配列断片はarray offsetを確認する。出力には原文を含めず、入力SHA256・ページ数・転送byte数・復元一致だけを記録する。

```powershell
cargo run --locked --example measure_read_pages -- <固定JSONのパス>
cargo test --locked -p arp4-cli --lib workflow::paging -- --nocapture
```

対象は 検証用プロジェクトの `.arp/work/workflow/current/objects/` に保存されたreview packet 8件。各JSONをsnapshotキーの下に置いて同一条件でページ化した。workflowの状態更新、モデル呼出し、実行中バイナリの差し替えは行っていない。

|文書|packet SHA256|12KB|24KB|36KB|48KB|
|---|---|---:|---:|---:|---:|
|doc-001|2313fdd1a920b5cdd865e128e9ed303aad67cefbfb0a59b0c5af5edf314ab157|10|5|4|2|
|doc-002|a45afcdf17f4f5009a663c3adf2bad0c48e46330011e65723c47b7fb40b29647|11|5|4|3|
|doc-003|09e833665005553b2bfb341b5471ad75863c73f32db247e2134be427c1f8615d|12|6|4|3|
|doc-004|e4f64a23b9dc68512e6c2a1ffed3eb12182b966e84c078ed281379368214f8d7|10|5|3|3|
|doc-005|f987c22da51408ce99dcb65ca98fd122fa8f4928c9d7645fbe98fed728bcdafc|12|5|4|3|
|doc-006|7b9c994d87f553b46202a9b664edd79b4fa6b2d5f67659f6570e61863b543cb3|5|2|2|1|
|doc-007|9c4c56353edc6d465f80f9ffa66d69bce0ef9ffa8a0610ebb1813ed34df75d2f|7|3|3|2|
|doc-008|ddb0917aeb2151e603621a47a79f6dbd6b307dff986f524bc1ec1a79091a9eb4|19|9|6|5|
|合計||86|40|30|22|

全32条件で復元一致。24KBでページ数53.5%減、48KBで74.4%減。これはpacketのみのCLIページ数で、instructions・schema・draft等を含むworkflow read全体や、会話で観測した99回のreadと同じ母集団ではない。ホストの省略・退避、モデル応答数、token数、キャッシュ、料金は測定していない。

## 検証と次の評価

semantic統合テスト28件、workflow統合テスト63件、paging単体テスト2件が成功。外部保存workflowを必要とする既存の2件は通常設定どおりignored。分類と条件の同時診断、語彙競合と関係不正の同時診断、登録済み名称の補完、各工程のsubmit receipt一致を確認した。

contracts 5件・installation 15件も成功。`sync_docs --check`、`cargo fmt --all -- --check`、`git diff --check`、互換方針チェックも成功。配布Agent・操作リファレンスは正本から再生成した。

実Agentの比較では、初回検証通過率・診断修正波数・read回数・usage・原文確認漏れ・独立レビュー指摘数を同じ資料で測る。ホスト上で24KBが完全表示できることを確認してから適用する。既存の停止中workflowをそのまま新バイナリへ差し替える評価はしない。
