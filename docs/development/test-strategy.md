# 検証方針

実行コマンドは [開発手順](development.md)、実施結果は [検証記録](../records/verification.md)、実資料の意味レビューは [実資料による検証](../records/specification-experiments.md) を参照してください。

Rust の契約・インストール試験を cargo test で実行します。build/test_source_distribution.ps1 は配布ソース ZIP の内容・ハッシュを確認し、リポジトリ外で release ビルド、スキル導入、初期化を検証します。Excel の往復検証は以下の Rust テストで行います。

開発環境のない Windows／Linux と Agent・Excel 実機の受入試験は別途必要です。

## 試験の層

| 層 | 置き場所 | 何を確かめるか | 実行 |
|---|---|---|---|
| 単体テスト | `crates/arp4-cli/src/` の各モジュール内 | 抽出、構造推定、契約の検証、応答の上限などの個別の処理 | `cargo nextest run --workspace --locked`（CI） |
| 統合テスト | `crates/arp4-cli/tests/`（1つのバイナリにまとめる） | 実行ファイルを起動し、取り込みから書き戻しまでを実ファイルで通す。拒否される操作（未レビュー、原本の変更、版の不一致、範囲外のパス）を含む | 同上 |
| 実機 Office の試験 | 上記のうち、Office か Windows の OCR を必要とする `#[ignore]` の22件 | Excel の描画、OCR、行列の挿入削除の書き戻し、保護の解除、形式の変換 | `./build/test_native_office.ps1`（Windows と Office が必要。CI では実行しない） |
| Excel との照合 | `crates/arp4-cli/tests/support/excel_oracle.ps1` | CLI の編集結果を、同じ編集を Excel 自身に行わせた結果と比べる | 実機 Office の試験に含む |
| 生成物の整合 | `sync_docs -- --check`、`build/test_docs_hooks.ps1` | 契約・CLI 定義から生成する文書とスキルが、正本と一致している | CI、コミットとプッシュのフック |
| 方針の検査 | `build/check_compat_policy.ps1` | 互換のための旧経路が残っていない | CI |
| 配布物の検証 | `build/test_source_distribution.ps1` | ソース ZIP の内容とハッシュ、ZIP だけからのビルド・導入・初期化 | CI |
| スキルと Agent の評価 | `evals/weak-model/` | モデルが同梱スキルを使って正しい結果に到達する。[評価](evaluation.md) を参照 | 手動（モデルの利用料がかかる） |

テストは全部で約1,340件です。そのうち通常の実行で走らない `#[ignore]` は約65件で、実機 Office の試験のほかに、手動の性能計測と、保存済みの workflow を再検証するものがあります。モデルを呼ぶテストはありません。結果が実行ごとに変わる要素は、次のように扱っています。

- 時刻や乱数に依存する値（操作ログの時刻と ID など）は、値そのものではなく形式と関係を確かめます。
- 並列に走るテストは、それぞれ一時フォルダーに自分のプロジェクトを作ります。共有するのは読み取り専用の検体だけです。
- Office を使う試験は Excel の描画がクリップボードを経由するため、他のアプリケーションと競合すると失敗することがあります。既知の不安定さとして、失敗したテストだけを再実行して確かめます。
- 読み方が分かれやすい表の検体は、`crates/arp4-cli/tests/support/hard_cases.rs`（1シート1ケース）と `crates/arp4-cli/tests/support/` の検体に固定し、回帰を検出します。

## 実ファイルから原本反映までのシナリオ

`crates/arp4-cli/tests/document_lifecycle_scenarios.rs` は、要件・設計のExcelをテスト内で生成し、公開CLIで import → record/adopt → capture → workflow → registry登録まで実行します。抽出・関連付け・レビューの判断はサンプル専用の固定返信で与え、LLMやrunnerは呼び出しません。各CLIはPATHを空にして別プロセスで実行し、タスクは公開応答をページ送りして取得します。未知の原文・工程、期待と異なる工程数は失敗させます。

| シナリオ | 主な保証 |
|---|---|
| モデル変更から原本反映・再抽出 | 出典の文書・セル、採番後の要件参照、古いregistry変更の再適用拒否、未レビューapplyの拒否、明示的な文書編集の反映 |
| 依存変更と承認の復旧 | 要件変更で依存仕様の承認が失効し、無関係な項目は維持。依存先が未承認の承認操作は保存内容を変えず拒否し、設計変更・再承認後に原本へ反映 |
| 外部変更との競合と復旧 | 古い原本を前提とするapplyを拒否し、外部変更とregistryを保持。変更済み原本を再取込して変更案を作り直し、採用・反映まで完了 |

全シナリオで書き戻し後のExcelをZIP/XMLとして独立に読み、変更セルと無関係なセル・内部パーツ・要件原本を照合します。applyの再実行拒否、再抽出したYAML、再captureした原本revisionと出典位置も確認します。registryはdocuments applyでは変更されないことを検証したうえで、新しいcaptureを根拠として明示的に更新し、永続ID・要件参照の維持を確認します。

registry変更から文書編集を自動生成する試験ではありません。モデルと文書の対応する編集をテスト側で明示します。固定返信は意味判断の精度を保証せず、Excelアプリケーションでの表示確認も別途必要です。期待値はサンプルの固定語彙・セル位置として保持し、実行結果から正解を生成しません。

実行は `cargo test --locked -p arp4-cli --test integration document_lifecycle_scenarios::`。通常のworkspaceテストとCIにも含まれます。形式固有の数式・画像・構造編集は既存の `excel.rs` / `document_roundtrip.rs` などで補完します。

`crates/arp4-cli/tests/workflow.rs` はPATHを空にした実CLIで、抽出→局所修正→独立レビュー→再修正→必要なレビューだけ再実行→採番・設計書出力を検証します。中断復旧、明示的な再試行、同時実行ロック、未対応の状態形式の拒否、出力改変の保護も確認します。WindowsではUTF-8の共通JSONプロトコルを実装したローカルプログラムを起動し、呼び出し回数制限、未対応予算の拒否、タイムアウトと不正応答のログ保存を検証します。モデルの有料呼び出しは行いません。

## Office文書の複合編集と再取込

`value_edits.rs` の公開CLIシナリオでは、Word本文・表セル・ヘッダー、PowerPoint本文・表セル・別スライド、PDFの複数ページを一括変更して原本へ反映し、再抽出した値と原本revisionを照合します。Officeパーツのうち対象以外はバイト単位で保持されること、PDFは独立したテキスト抽出で期待する変更を確認します。Excelの既存数式と数式に見える文字列の区別、テーブル列名・集計ラベル・構造化参照の更新、先の未反映の列名編集を含む追加編集も検証します。

不正な型・XML禁止文字・PDFの未収録文字と改行・不正な数式・重複する列名で一括保存を拒否し、対象文書の全管理ファイルが不変であることを確認します。dry-run、古い版の拒否、確認前のapply拒否、確認済み候補と反映後原本のバイト一致も確認します。確認記録は合成テスト用で、画面の表示確認を代替するものではありません。

`sheet_edits.rs` の `compound_` で始まる3件は、複数の構造操作を連続して実行し、export → apply（再抽出の採用まで）を2周させる回帰試験です。変更は公開CLIの `documents rows` / `documents slides` で行い、管理YAMLは直接編集しません。生成したExcel・WordのOOXMLと同梱のPowerPointを使います。

| シナリオ | 操作と照合 |
|---|---|
| Excel課題表 | 異なる位置へ2行追加し、原本反映・再取込後にもう1行追加。結合範囲、集計数式、別シートからの参照、スタイル、追加値の重複なしを確認 |
| Word本文と表 | 本文段落と表行を追加し、再取込後に本文を再追加。文字列の全順序、節区切り、縦結合、表見出し、セル網掛けを確認 |
| PowerPoint資料 | スライド複製・元スライド削除と本文・表行の追加を組み合わせ、再取込後に本文を再追加。文字列順序、スライド数、テーマとマスターの保持を確認 |

各挿入はdry-runの無変更と同じ操作IDの再実行による重複防止を確認します。各applyでは未レビュー・未確認・再適用を拒否し、出力時点で原本が不変、反映後の原本が確認済み候補とバイト単位で一致することを確認します。期待値は固定し、原本のZIP/XMLを直接照合します。

実行: `cargo test --locked -p arp4-cli --test integration sheet_edits::compound_`。Excelの数式参照は位置移動を確認するもので、業務上の集計対象を推論するものではありません。範囲外の追加行が自動でSUMに含まれるとは限りません。

テストのapplyの確認（`--layout-reviewed`）は合成テスト用の記録です。Word・PowerPointの実機再組版や文字のはみ出し、任意のOffice文書に対する全操作の保証は含みません。Excel実機との比較とOCR・描画、Officeによる保護の解除、export候補の描画（Excel・Word・PowerPoint・PDF）の操作は `build/test_native_office.ps1` で別途実行します。保護の解除は保護のない文書でOfficeの開閉・保存までを確かめます。実際のIRM・秘密度ラベルの解除は権限管理のテナントが必要なため、`encrypted_originals.rs` のモックと `rights_management.rs` の単体テストで手順を確かめ、実環境では手作業で確認します。

## LLMを使わないワークフローシナリオ

`crates/arp4-cli/tests/workflow_scenarios.rs` は固定返信を返すテスト用Agentで、公開CLIの応答だけからタスクを取得・読解・提出します。進行判断に `state.json` や保存オブジェクトを使いません。入力fixture・更新返信の用意と正式成果物の確認だけファイルを使用します。各操作は別プロセスで実行し、PATHを空にします。

| シナリオ | 主な保証 | テスト |
|---|---|---|
| 正常完了とAgentの再開 | 抽出後は作業ルートだけを引き継ぎ、レビューから再開。抽出1回・レビュー2回で完了し、advance/exportでも提出・成果物が増減しない | `public_cli_completes_after_agent_restart_without_repeating_extraction` |
| 拒否返信の差分修正 | 診断・下書き版を公開応答から取得。部分修正後の古い版を拒否し、残りの修正から完了できる。受理3回・検証拒否2回 | `public_cli_repairs_rejected_draft_and_rejects_stale_revision` |
| 解決できない指摘と解決後の再開 | needs_decisionで正式出力を止め、advanceでも同じ修正を再発行しない。抽出返信を訂正すると再レビューを経て公開し、未解決表示を解消 | `public_cli_unresolved_repair_stops_without_publishing` |
| 複数文書と関連付けの復旧 | 仕様を要件より先に提出。全抽出がそろうまでlinkを発行せず、不正な関連を拒否した後も同じタスクを継続。採番後の要件参照まで確認 | `public_cli_multiple_documents_link_only_after_all_extractions_and_recover_bad_links` |
| レビュー修正中の入力変更 | Aだけの修正範囲、Bのレビュー再利用、変更前のレビュー返信の失効、Aだけの再抽出・関連付け・再レビューを確認。完了後の更新は拒否 | `public_cli_review_repair_then_source_update_reuses_only_unaffected_work` |

全シナリオで `next/inspect/read/validate-reply/submit/status/history` を使います。readは少ない断片数でページ送りを強制し、カーソルの前進と読み取り終了を確認します。validate-replyの前後で公開状態・提出履歴が変わらないことも確認します。工程を明示し、読み取り回数を制限することで、意図しない工程追加やループを失敗として検出します。

### 複数文書シナリオの手順と判定

入力は要件文書の `Service available` と設計文書の `Endpoint enabled`。関連付けの判断は固定返信で与え、意味推論の精度は測りません。

1. 初期タスクが抽出2件だけであることを確認し、設計側を先に提出する。要件側が残っている間にlinkやreviewを始めず、正式成果物も作らない。
2. 作業ルートだけを引き継いだAgentが残る要件側を提出する。linkのpendingが両文書の項目を過不足なく含むことを確認する。
3. 項目の欠落、存在しない要件、自分自身への参照をそれぞれ事前検証で拒否する。公開状態と履歴が不変で、同じlinkを取得できることを確認する。
4. 存在しない要件を実際にsubmitして拒否させる。その後、正しい返信を同じタスクに提出し、文書ごとのレビュー2件と全体レビュー1件へ進む。
5. 受理6回（抽出2・link1・review2・global-review1）、拒否提出1回、runner呼出し0回で完了する。正式modelの2項目と、採番された要件IDへの参照を照合する。

### レビュー修正・入力変更シナリオの手順と判定

入力は同じ文書のシートAに `A enabled`、シートBに `B enabled`。レビュー対象の集合は提出前に照合し、順番の違いは許容しても余分な対象や不足は許容しません。

1. 抽出1件の後、A・B・全体のレビューを行う。Aに表示名の修正指摘を返す。
2. repairのallowed_keysがAだけであることを確認する。Bへの変更は事前検証で拒否され、状態と履歴が変わらない。Aを修正すると、Aと全体だけが再レビュー対象になる。
3. Aのレビュー返信が受理可能であることを確認するが、まだ提出しない。この時点の受理数は5回で、正式出力は存在しない。
4. 原文Aを `A disabled` へ変更する。先ほどのレビュー返信は拒否され、Aのsourceだけを持つ抽出タスクへ戻る。作業ルートだけを引き継いで再開する。
5. 再抽出の後、linkのpendingがAだけであることを確認する。関連付けを提出しても正式出力はまだ存在しない。Aと全体を再レビューし、Bのレビューを再要求しない。
6. 合計受理9回・拒否提出0回・runner呼出し0回で完了する。正式modelの項目数、Aのdisabled、Bの名前・enabled・出典IDを照合する。
7. 完了後のworkflow更新はimmutableとして拒否され、状態と正式成果物が変わらない。advance/exportでもタスク・提出が増えず、成果物のバイト列を維持する。

事前検証の拒否は提出履歴に数えません。完了済み初回生成への更新拒否も、Agent返信の拒否提出とは区別します。生成完了後の正本更新はregistryの責務です。

既存の `workflow.rs` は内部整合性と細かい障害条件を補完します。

| 保証事項 | 代表的な既存テスト |
|---|---|
| 修正後に必要な範囲だけ再レビュー・出力改変の保護 | `extraction_repair_review_reuse_finalize_and_export_integrity` |
| 文書変更時の抽出範囲とレビュー再利用 | `changed_sheet_reextracts_only_its_scope_and_reuses_unaffected_review` |
| 保存済み返信からの復旧・重複提出防止 | `completed_reply_recovery_advances_without_provider_or_duplicate_submission` |
| 分割抽出の再利用と参照の統合 | `partitioned_extraction_keeps_completed_work_and_merges_namespaced_keys` |
| 長いUnicode文字列・入れ子のページ送り | `interactive_task_pages_preserve_nested_data_and_long_escaped_unicode` |
| 診断が改善しない修正の打切り | `unchanged_diagnostics_escalate_wording_only_repairs_to_review` |
| 失敗ログ・明示的再試行・同時実行ロック | `recovery_retains_failed_logs_rejects_implicit_retry_and_locks_other_processes` |

実行は `cargo test --locked -p arp4-cli --test integration workflow_scenarios::`。通常の `cargo test --workspace --locked` とCIにも含まれます。

固定返信で保証するのは制御・応答契約・保存・公開条件です。意味判断の正確さ、LLMが説明を理解して操作を選べるか、実測トークン数や費用は別途評価します。Agentの再開シナリオはコマンド間の中断を扱い、書込み途中のクラッシュ復旧は既存の障害注入テストで確認します。

## Agent向けハッシュ参照

内部のSHA-256とAgentに渡す参照を分離する。workflowの参照表は同じ実行で再割当てせず、実行固有の名前空間で他の実行と区別する。形式は[生成リファレンス](../reference/agent-references.md)を参照。短縮はプロトコルの識別子に限定し、原文・引用・値は文字列の見た目で変換しない。

transportの単体試験で、接頭辞が一致する異なるハッシュ、実行間の混同、タスク外の参照、完全ハッシュの直接提出、原文の保持を確認する。公開CLIシナリオでは抽出・関連付け・修正・レビュー・ドラフト再提出・更新を通し、自動実行も同じ入力変換を使う。保存済み返信の検証と復旧は完全ハッシュを使う。

## 保存済み実行データの再検証

実際のworkflowで保存された抽出返信・入力・再構成返信を、プロバイダーを呼ばずに再検証する。元のrootは読み取り専用で扱い、再構成の適用先は一時ディレクトリにする。`objects/` に抽出返信・入力・再構成返信が残るrootを指定する。対象データが必要なため、通常の `cargo test` では `#[ignore]` で実行しない。

```powershell
$env:ARP4_REPLAY_ROOT = 'C:/my-project/.arp/work/workflow/current'
cargo test -p arp4-cli --test integration semantic::replay_saved_extractions_without_provider -- --ignored --nocapture
cargo test -p arp4-cli --test integration workflow::replay_saved_restructure_in_isolated_workflow -- --ignored --nocapture
```
