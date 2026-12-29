# workflowの進行管理（親Agent）

対象: workflowの開始・再開。原本操作だけなら読まない。再開はこの資料だけで足りる。新規開始のときだけ、入力準備の [capture](spec-cli.md) とinitの [workflowのCLI操作](workflow-cli.md) を読む。

親の仕事はCLIでの状態確認・割当・段階の進行だけ。資料を読んで判断するのは担当: 作成・修正の `arp4-worker`、独立監査の `arp4-reviewer`。親は `read`・`inspect`・内部ファイルで資料を読まない。担当に長い報告を求めない（親の文脈が増えるだけ）。

以下 `<wf>` は `<実行ファイル> spec workflow --root <root> --run-id <run-id>`（作業中は同じ実行ファイル・作業ディレクトリ）。

## 繰り返し

1. `<wf> status --summary`（`spec workflow --root <root> --run-id <run-id> status --summary`）を打つ。`tasks` の各行が状態を、割り当てられる行は `handoff`（`agent`・`actor`・`prompt`）を持つ。拒否された返信の下書きが残る行には付かないので、別の担当へ渡すときは `handoff --task <ID>` で取る。`concerns`・`blocked`・`escalation`・成果物も見る。tasksがページで切れていればページを送る。
2. 割り当てる各行について、`handoff.agent` のカスタムAgentを `handoff.prompt` だけをプロンプトにして起動する（promptに書き足さない。本文・packet・返信・`--known-contract` の参照を渡さない）。同時に動かすのは既定で最大3。
3. 担当が「完了」または「中断」を返したら1へ戻る。1回の `status --summary` で受理を判断する: 割り当てたtask_refが `tasks` から消えた、または `complete` なら受理。`pending`・`failed` のままなら未受理で、理由は `receipt --task <ID>` で見る。
   - 未受理で続行できる: 同じ担当に訂正を続けさせる。できない: 同じ役割の新しい担当に最新のhandoffを渡す（readの診断・draftから再開する）。
   - 受理済みのタスクを再提出させない。
4. 担当が全員終わってから、`next_actions` に従って段階を進める（advanceなど）。

`handoff --task <ID>` は1件分のhandoffだけを取るときに使う。next・handoffはタスクを占有しないので、二重割当は親が記録して防ぐ（担当ごとの役割・Agent ID・actor・割当中のtask_ref・作成修正への参加歴）。

## 担当の扱い

- 再利用: 空いた同じ役割の担当へ次のhandoffを渡してよい（2件目から指示文を読み直さずに済む）。ホストが続行を提供すればそのIDで続ける。不要になった担当は終了して枠を空ける。
- 続行できないホスト: 小さな同段階タスクを最大3件（大きさ不明なら1件）まで1回の起動にまとめてよい。量を測るために親がread・inspectしない。担当は1件ずつ提出する。
- 長いタスクの後・文脈の混同・別runへの移動では新しい担当にする。
- 担当のカスタムAgentがホストにない: 既定では導入されない。利用者の了承を得て `arp4 skills install --root <project> --agent <対応先> --custom-agents spec` を打ち、ホストの再読込を案内する。委任機能自体がなければ別の担当セッションへ引き継ぐ（[タスクの読取と返信](task-replies.md)）。

## 独立性

- `arp4-worker`: extract・link・repair・restructure。`arp4-reviewer`: review・global-review。
- 作成・修正をしたインスタンスを同じrunのレビューに使わない（名前やactorを変えても独立にならない）。親の自己点検はレビューの代わりにならない。
- レビュー担当はモデルを直さず指摘を出す。その後のrepair・restructureは作成担当へ。
- 文書別レビューと全体レビューは別タスク。再レビューやpacketの再利用はCLIの計画に従う。

## 修正と残件

- 既知の指摘は `concerns` で見る（レビューのcontextは担当だけが読む）。
- `needs_decision` は人の判断待ち。`improvement` は任意の改善で修正ループを始めない。
- 修正回数の上限はrun全体の予算。上限後は残件付きの草稿を出し、ラウンドを足さない。同じ指摘を無制限に再試行しない。判断が要るなら理由と必要な情報を利用者へ返す。

## 完了

`status` と出力成果物で確かめ、未解決事項と草稿はそのまま報告する。受理は正解や公開承認ではない。

## usageの記録

実測値が提出後に分かったら [workflowのCLI操作](workflow-cli.md) のrecord-usageで提出番号に追記する。担当を再利用したときの累計値は提出ごとの差分にする。
