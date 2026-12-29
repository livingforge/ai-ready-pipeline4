# ARP: 要件・仕様の抽出workflowと台帳

利用者が要件・仕様の抽出、workflowの再開、台帳の更新・承認を求めたときだけ使う。資料の取り込みや、読んで答えるだけなら `arp4`、資料を直すなら `arp4-edit`。

## 参照資料

手順はこの本文になく、資料にある。再開のときも、`status` などの最初のコマンドと同じターンで、作業に合う資料を必ず読む。資料の中のリンク先は、その作業に入ったときに読む。

| 作業 | 資料 |
| --- | --- |
| capture、workflowなしの意味抽出・採番・check・render | [個別CLI操作](references/spec-cli.md) |
| workflowの新規開始・自動runner・usage記録 | [workflowのCLI操作](references/workflow-cli.md)、[進行管理](references/orchestration.md) |
| 既存workflowの再開（`spec workflow --root <root> --run-id <run-id> status --summary` から）・抽出・レビュー・修正 | [進行管理](references/orchestration.md) |
| カスタムAgentなしでworkflowのタスクを読んで返信する担当 | [タスクの読取と返信](references/task-replies.md) |
| 採番済みの要件・仕様の更新・承認 | [正本の継続保守](references/registry.md) |

{{include:executable}}

## workflow

要件・仕様のworkflowでは、このスキルを使う親が準備・割当・受理の確認・段階の進行・成果物の報告を行い、資料の読み取りと判断はカスタムAgent（作成・修正 `arp4-worker`、独立監査 `arp4-reviewer`）に任せる。親はタスクの資料を読まない。手順は [進行管理](references/orchestration.md)。原本操作や台帳保守だけならworkflowの担当は起動しない。採用・承認・反映は利用者が与えた権限の中で行う。

{{include:data}}
