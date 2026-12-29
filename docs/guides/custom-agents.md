# カスタムAgentによる委任

`arp4 skills install --root <project> --agent codex` で、親が使うスキル（`arp4`・`arp4-edit`・`arp4-spec`）と用途別の参照資料を配置します。Claude Codeは `--agent claude`、GitHub Copilotは `--agent github`、全形式は `--agent all` です。構造解釈の進め方は `arp4` の参照資料に含みます。

委任先のカスタムAgentは既定では配置しません。資料を読む・探す・直す・原本へ反映する、という使い方では担当へ委任しないため、ホストのAgentの一覧にARPの担当を並べないためです。使う作業に合わせて `--custom-agents` で加えます。

| 指定 | 加わる担当 | 使う作業 |
| --- | --- | --- |
| `--custom-agents structure` | `arp4-structure-worker`、`arp4-structure-reviewer` | 構造解釈（表と本文の区分、図形の関係、画像OCR）の整理と独立レビュー |
| `--custom-agents spec` | `arp4-worker`、`arp4-reviewer` | 要件・仕様のworkflow（抽出・関連付け・修正と独立レビュー） |

両方は `--custom-agents structure,spec` です。一度加えた担当は、以後の `skills install` と `arp4 upgrade` が指定なしで新しい版にそろえます。担当のファイルを削除すれば、その組は外れたままになります。担当がないまま作業を始めた親は、スキルの案内に従い、利用者の了承を得て同じコマンドで加えます。

設定を再読込したホストで「arp4-specスキルを使って既存workflowを続行」と依頼します。arp4を新しい版に置き換えたら `arp4 upgrade --root <project> --apply` で、導入済みのホストのスキル・Agentを新しい版にそろえます（[導入手順](install.md)）。モデル・権限・ホストの同時実行設定は変更しません。

| ホスト | 親の入口 | 委任先（`--custom-agents` で加えたもの） |
| --- | --- | --- |
| Codex | `.agents/skills/` の `arp4`・`arp4-edit`・`arp4-spec`（それぞれ `SKILL.md`） | `.codex/agents/arp4-worker.toml`、`arp4-reviewer.toml`、`arp4-structure-worker.toml`、`arp4-structure-reviewer.toml` |
| Claude Code | `.claude/skills/` の `arp4`・`arp4-edit`・`arp4-spec`（それぞれ `SKILL.md`） | `.claude/agents/arp4-worker.md`、`arp4-reviewer.md`、`arp4-structure-worker.md`、`arp4-structure-reviewer.md` |
| GitHub Copilot | `.github/skills/` の `arp4`・`arp4-edit`・`arp4-spec`（それぞれ `SKILL.md`） | `.github/agents/arp4-worker.agent.md`、`arp4-reviewer.agent.md`、`arp4-structure-worker.agent.md`、`arp4-structure-reviewer.agent.md` |

親をさらにサブAgentにする階層は増やしません。親のスキルから、作成・修正担当と独立レビュー担当を直接呼びます。CLIの `handoff` は `agent` に委任先名を返します。親はホストのカスタムAgent呼出し機能でその名前を選択し、handoffと担当固有のactorを渡します。Agent定義を手作業で毎回プロンプトに貼り付ける必要はありません。

## スキルと担当定義の配置方針

スキルは利用者の目的から操作手順を選ぶ入口、カスタムAgentは委任する仕事の責任境界として分けます。通常の文書操作は親が行い、workflowの意味判断に作成・修正担当と独立レビュー担当を使います。ARP本体のコード開発はこの利用者向けスキルの対象外です。

| 配布原稿 | 維持する内容 |
| --- | --- |
| `surface/skills/arp4/body.md` | 資料を探す・読む・比べる・取り込む・構造を直す作業と、資料をもとに作る・点検する・答える作業の入口 |
| `surface/skills/arp4-edit/body.md` | 資料を直して原本へ反映する作業の入口 |
| `surface/skills/arp4-spec/body.md` | 要件・仕様のworkflowの入口、親と担当の責務 |
| `surface/shared/` | 複数のスキルに同じ文で入る部分（実行ファイルの選び方、読み方、管理データの扱い）。原稿の `{{include:名前}}` の行に、生成時に組み込む |
| `surface/skills/arp4-spec/references/orchestration.md` | workflow実行時の割当・再利用・独立性・完了判断、必要時の計測 |
| `surface/skills/*/references/` のその他 | 原本・設計書・台帳の操作手順とCLI応答の読み方。用途別に分け、親は依頼に該当する資料だけを読む |
| `surface/skills/arp4/references/structure-interpretation.md` | 構造解釈の進行。照合の基準は構造解釈の作成担当の定義に置き、担当を起動できない環境では親がその定義を読む |
| `surface/agents/*/body.md` | 各担当の判断基準と担当範囲 |
| `surface/agents/common.md` | handoffからの読取・検証・提出・結果報告（`arp4-worker`・`arp4-reviewer` に組み込む） |

workflowの担当は親のスキル全文を引き継がず、handoffを受けてreadから原文と返信契約を取得します。共通手順は生成時に各ホストのAgent定義へ組み込むため、担当が別のスキルを発見・読み込みできることには依存しません。契約の一覧はCLIから供給し、Agent原稿では判断基準を維持します。

この分け方は、[OpenAIのスキル設計](https://learn.chatgpt.com/docs/build-skills)にある必要時の詳細読み込みと、[カスタムAgentの設計](https://learn.chatgpt.com/docs/agent-configuration/subagents)にある限定した役割・責務に沿ったものです。小さな手順ごとにスキルや担当を増やす必要はありません。

## 担当が使える道具

委任先の担当は、タスクの資料を読み、返信ファイルを書き、CLI を実行できれば仕事を終えられます。それ以外の道具は渡しません。

| ホスト | 宣言 | 使えるもの | 使えないもの |
| --- | --- | --- | --- |
| Claude Code | `tools: Read, Write, Edit, Glob, Grep, Bash, PowerShell` | ファイルの読み書きと検索、シェル | 別の Agent への再委任、Web の取得と検索、MCP の道具 |
| GitHub Copilot | `tools: ["read", "edit", "search", "execute"]` | 同上 | 再委任、Web |
| Codex | なし | セッションのサンドボックスと承認の設定に従う | Agent 定義では制限できない |

宣言は `crates/arp4-cli/build.rs` が4担当すべてに同じ内容で付け、統合テスト（`delegated_agents_are_granted_files_and_a_shell_and_nothing_else`）が確かめます。

シェルを使える以上、担当は原理的にはプロジェクト内のどのファイルも書き換えられます。道具の宣言は、再委任と外部への通信を塞ぐためのものです。管理データを壊す操作を防ぐのは CLI 側の検証で、全体は [役割と権限](../design/agent-roles.md) にまとめています。Codex では、担当の権限は親のセッションの設定で決まります。

## タスクと担当数

文書・シート・範囲のレビュータスク、および関連する指摘をまとめた修正タスクはCLIの計画を維持します。親は既定で最大3担当を同時に動かし、ユーザー指定とホストの利用可能枠に合わせて調整します。これはスキルによる配分方針であり、CLIがホストのAgentを起動・予約する実装ではありません。自動runnerのプロセス再利用を追加するものでもありません。

再開可能なホストでは空いた同じ役割の担当へ次のhandoffを渡します。再開できないホストでは、小さい同段階タスクのhandoffを少数ずつ渡し、担当は1件を読取・検証・提出してから次を読みます。各タスクの返信・監査記録は分離したままです。大きいタスクや文脈混同の兆候があれば担当を更新します。実際の割当手順・上限調整・失敗時の停止条件は配布されたarp4スキルを参照します。

作成・修正に参加した担当を、このrunの独立レビューへ転用しません。レビュー担当は指摘を提出し、モデルの修正は作成・修正担当へ戻します。本文と詳細理由は担当側に置き、親は短い報告とreceiptで確認します。handoffは予約操作ではないため、親が重複割当を防ぎます。

## 配布と確認

正本は `surface/skills/` と `surface/agents/`。build.rsがホスト別のファイルを生成してCLIに埋め込み、`skills install` と `arp4 upgrade` が導入先へ配置します。コマンドは配置するときに、`skills install --shell` で選んだシェル（標準はPowerShellとbashの両方）の形にします。導入先のファイルを直接編集せず、原稿を直します。導入先で編集されたスキル・Agent・参照ファイルも、`skills install` と `arp4 upgrade` が新しい版に置き換えます。編集されていたかどうかは調べず、退避もしません（プロジェクトをGitで管理している前提です）。

ホスト側でカスタムAgentと委任ツールが利用可能であることを確認してください。新規配置の反映方法と再開操作はホストに依存します。委任できない場合は独立セッションへ引き継ぎ、レビューを実施済みと扱いません。

対応形式の根拠: [Codex custom agents](https://learn.chatgpt.com/docs/agent-configuration/subagents)、[Claude Code subagents](https://code.claude.com/docs/en/sub-agents)、[GitHub custom agents](https://docs.github.com/en/copilot/reference/custom-agents-configuration)、[VS Code subagents](https://code.visualstudio.com/docs/agents/run/subagents)。

効率の比較では同じ入力・モデル・監査範囲を使い、経過時間、Agent起動数、ホストの総トークン/費用、拒否と修正・再レビューの往復を記録します。CLIへ提出されたusageとホスト全体の消費は区別し、未計測をゼロ扱いしません。
