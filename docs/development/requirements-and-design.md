# ARP4 の要件・仕様・設計の整理

ARP4 の要件・仕様・設計を、現行のコードと文書から一つにまとめた整理です。2026-10-18 時点の `main`（`3a90df83`）のコードを読んで作成しました。

この文書は全体像をつかみ、議論の出発点にするためのものです。正本ではありません。

- コマンドの引数、保存形式、返信契約の完全な一覧は、正本から生成したリファレンスを参照してください（[6. 正本と文書の対応](#6-正本と文書の対応)）。
- 要件の番号（`R-…`）はこの文書で議論するための整理番号です。ARP の台帳 ID ではありません。
- [5. 確認された食い違いと課題](#5-確認された食い違いと課題) は、コードを読んで見つけた差分です。✔ の付いた項目は、該当箇所を読んで確認しました。付いていない項目は調査中に読んだ範囲からの推定で、修正の前に再確認が必要です。

## 1. 目的と利用者

ARP4 は、業務文書（Excel・Word・PowerPoint・PDF・テキスト）を原本として扱う Rust 製の CLI です。主な用途は次の2つです。

- **文書の管理と更新:** 原本を取り込み、変更の確認、レビュー、元と同じ形式への書き戻しを行います。
- **要件・仕様の管理:** 原文を根拠に要件・仕様を作成し、独立したレビューを経て、正本として保守します。

利用者は次の3者です。

| 利用者 | 主な操作 |
|---|---|
| 人（文書の管理者・レビュー担当） | 原本の配置、取り込み、表示の確認（`apply --layout-reviewed`）、承認 |
| AI Agent（Codex・Claude Code・GitHub Copilot） | 配布スキルに従って CLI を呼び、成形・構造解釈・意味抽出・レビューを分担する |
| 外部の AI 実行先（workflow の runner） | 意味抽出・修正・レビューのタスクに JSON で返信する |

「意味の判断は Agent、機械的な検証・結合・保存は CLI」という分担が全体を通した前提です。Agent は管理データを直接編集しません。変更要求を CLI に渡し、CLI が契約・参照関係・版を検証してから保存します（[AGENTS.md](../../AGENTS.md)）。

## 2. 要件

### 2.1 機能要件

#### 文書の取り込みと管理（R-DOC）

| 番号 | 要件 |
|---|---|
| R-DOC-01 | xlsx/xlsm 等の Open XML 形式の Excel・Word・PowerPoint、PDF、UTF-8 の TXT・Markdown・CSV・TSV を取り込めること。バイナリ形式（xls・doc・ppt 等）と Strict Open XML は、保存し直す先を示して拒否すること |
| R-DOC-02 | 原本は利用者のフォルダ（`sources`、既定は `docs`）に置いたまま扱い、コピーを持たないこと。文書 ID は `sources` からの相対パスとすること |
| R-DOC-03 | 取り込んだ内容を、原本と照合できる記録として保存すること。記録は抽出結果・本文・配置・修正記録・成形とレビューの記録から成る |
| R-DOC-04 | 取り込みでは採用済みの記録を直接変えず、候補（`.arp/changes/`）を作ること。成形の記録（record）を経て採用（adopt）し、その後にレビューすること |
| R-DOC-05 | 原本の再取り込みで、行・列・要素の同一性をできる限り保つこと。対応を推測できない変更は拒否すること |
| R-DOC-06 | 開くのに保護の解除が要る原本（パスワード・IRM・秘密度ラベル付きの Office 文書、パスワードが必要な PDF など）を既定では取り込まず一覧できること。利用者が承認した Office 文書は、パスワード付きと IRM・秘密度ラベル付き（Windows のみ）の保護を解除して取り込めること。設定により import で解除できること |
| R-DOC-07 | 採用済みと候補、または Git HEAD と作業ツリーの差分を、意味の単位（値の変更・列の移動など）で示せること |
| R-DOC-08 | テキスト原本の変更が、要件・仕様の根拠に与える影響を示せること |
| R-DOC-09 | 原本の移動・リネーム・削除を、記録・候補・レビューとregistryの引用に一度に反映できること。内容が変わらない移動ではレビューと承認を保つこと |

#### 編集と書き戻し（R-EDT）

| 番号 | 要件 |
|---|---|
| R-EDT-01 | 値とフォントを型付きで編集できること（Excel のセル、図形の文字、Word・PowerPoint の段落と表のセル、PDF の文字列） |
| R-EDT-02 | Excel の行・列の挿入と削除、列の移動、PNG 画像の追加ができること。Word・PowerPoint の段落と表の行、PowerPoint のスライドと図形を操作できること |
| R-EDT-03 | 編集は操作として記録し、取り消せること。後の操作が依存している操作は取り消せないこと |
| R-EDT-04 | 元と同じ形式で書き戻せること。変更していない部分はバイト単位で保つこと |
| R-EDT-05 | 安全に書き戻せることを証明できない変更は拒否すること（署名付きの文書、配列数式、移せない部品を含むブックなど）。ただし VBA プロジェクトを持つブックの行・列操作は、VBA のコードを書き換えないことを利用者が了承した場合に限り行い、その了承を操作に記録すること |
| R-EDT-06 | 書き戻しには、レビュー済みであること、原本が現行であること、レビュー担当が表示を確認したこと（apply の `--layout-reviewed` と確認記録）の3つを条件とすること |
| R-EDT-07 | Windows では、Excel の範囲や Office・PDF のページを画像に描画して確認できること |

#### 構造解釈（R-STR）

| 番号 | 要件 |
|---|---|
| R-STR-01 | 表と本文の区分、見出し、表の階層、図形どうしの関係、画像の OCR を「構造の仮説」として推定すること。推定には原本を変更しない |
| R-STR-02 | 推定は作成担当が修正し、作成に関わっていない担当がレビューすること。内容が変わったらレビューを失効させること |
| R-STR-03 | 原本の再取り込みや書き戻しの後も、修正とレビューを可能な範囲で引き継ぐこと |
| R-STR-04 | 構造解釈が必要な文書では、レビュー済みの構造がなければ意味抽出（capture）を拒否すること |

#### 要件・仕様の抽出（R-SEM）

| 番号 | 要件 |
|---|---|
| R-SEM-01 | 原文を、出典の位置付きで入力（Input）にすること |
| R-SEM-02 | 要件・仕様などの項目を、原文の文字範囲の引用を根拠として構成すること。根拠のない補完や自動の優先順位付けはしないこと |
| R-SEM-03 | 原文の未処理・重複・矛盾・仮定の条件・数量の不整合を機械的に検出し、修正方法を示すこと |
| R-SEM-04 | 抽出・関連付け・修正・独立レビューを、再開できる workflow として進行管理すること。AI 実行先には依存しないこと |
| R-SEM-05 | 有料の呼び出しで費用が暴走しないこと（自動再試行は既定でしない、予算の上限を設ける） |
| R-SEM-06 | 原本の変更では、影響した範囲だけを部分的に再抽出すること |
| R-SEM-07 | 項目に永続 ID（`REQ-000001` 等）を振り、版の間で継承・置換・廃止を追えること |

#### 正本管理と検索（R-REG・R-SRC）

| 番号 | 要件 |
|---|---|
| R-REG-01 | 要件・仕様を正本台帳として登録し、提案→承認→廃止の状態で管理すること |
| R-REG-02 | 承認には、受入条件があること、リンク先も承認済みであること、矛盾がないことを求めること。依存先が変わったら、依存元の承認を自動で取り消すこと |
| R-REG-03 | 正本は現在版だけを持ち、過去版は Git で管理すること |
| R-SRC-01 | 採用済みの文書を日本語で全文検索し、表の行は見出しの文脈付きで返すこと |
| R-SRC-02 | 検索は読み取り専用とし、索引の更新は明示的な操作に分けること |

#### 導入（R-INS）

| 番号 | 要件 |
|---|---|
| R-INS-01 | 3種の Agent ホストへ、スキルとカスタム Agent を導入・更新できること。利用者が編集したファイルは上書きしないこと |
| R-INS-02 | 環境と対応機能を `doctor` で機械可読に示すこと |

### 2.2 非機能要件

| 区分 | 要件 | 根拠・現状 |
|---|---|---|
| 動作環境 | Windows x64・Linux x64 でソースからビルドできること。Rust 1.98.1 固定、依存は `--locked`。Windows では MSVC Build Tools、Linux ではリンカーと C コンパイラが必要（SQLite と mimalloc のビルドに使う） | [rust-toolchain.toml](../../rust-toolchain.toml)・[CI](../../.github/workflows/rust-preview.yml) |
| Windows 限定機能 | OCR、Excel・Office・PDF の描画、IRM の解除。Windows 以外ではエラーで止めるか、OCR は「利用不可」と理由を記録して続行する | `ocr.rs`・`office_pdf.rs`・`pdf_render.rs`・`rights_management.rs` |
| 完全性 | 保存は一時ファイルへの書き込みと rename による原子的な置き換えで行う。管理データの更新は版（fingerprint）と照合する。証跡は一度だけ書ける | `data.rs`・[3.3](#33-データ配置と保存) |
| 安全性 | パスの `..`・リンク・ジャンクションは拒否する。Office は使い捨てのワーカープロセスで動かし、マクロとイベントを無効にする。起動中の Office には接続しない | `data.rs`・`office_com.rs` |
| 応答量 | 応答全体は 16KiB、1項目は 2KiB、1ページは 12KiB まで。値は途中で切らない | `response.rs` |
| Agent のコンテキスト量 | workflow の read は1ページ 48,000 バイトまで（既定）。表示は TOON 形式、返信は JSON | `workflow/paging.rs`・`agent_format.rs` |
| 性能 | 数値の目標（SLO）は定めていない。計測記録のみがある（1,000 文書の検索中央値は約 1.3 秒、16,000 行の表の status はピーク約 1GB） | [records/](../records/) |
| 配布 | ソース ZIP の同梱一覧、SHA-256、コミットを記録する。日本語と空白を含むパスでもビルド・導入できること | [source-distribution.md](source-distribution.md) |
| 互換性 | 1.0.0-alpha の間は後方互換を持たない。旧形式は読まず、再取り込みで移行する | [AGENTS.md](../../AGENTS.md)・`build/check_compat_policy.ps1` |

### 2.3 正式公開の受入条件

受入条件は11項目で、[リリース計画](rust-release-plan.md) に定めています。`capabilities()` は `release_ready: false` を返し、"Empty-Windows acceptance remains unverified" を制限として示しています。

| 状況 | 受入条件 |
|---|---|
| 自動化済み | 日本語パスでのビルド・導入（`test_source_distribution.ps1`）、拒否の確認と形式ごとの往復（統合テスト） |
| 記録がない | 開発ツールのない環境での導入、ネットワーク遮断下での動作、Linux 実機と Agent での受入、新しいセッションでのスキル利用、公開時に示す OS・CPU・SHA-256・変更履歴 |

## 3. 仕様（要約）

### 3.1 コマンド体系

トップレベルのコマンドは4つです。引数は [commands.md](../reference/commands.md)（clap 定義から生成）を参照してください。

| コマンド | 下位コマンド | 用途 |
|---|---|---|
| `documents` | init・import・move・remove・discard | 文書プロジェクトの準備と取り込み、原本の移動・削除 |
| | record・adopt・review・status・check・diff | 成形の記録、採用、レビュー、状態の確認 |
| | values・rows・columns・slides・shapes・images・operations | 編集と操作の取り消し |
| | export・render・apply | 書き戻し候補の作成と描画、表示の確認、原本への反映と再抽出の採用 |
| | structure-read・structure-save・elements-read・extraction-read | 構造解釈と記録の閲覧 |
| | search・search-refresh | 検索と索引の更新 |
| `spec` | capture・check・render・assign-ids・sources・prompt・schema | 仕様モデルの入力作成、検証、表示、採番 |
| | `structure` | 構造解釈（init・read・edit・check・region・review・render） |
| | `semantic` | 意味抽出の各段階を個別に実行する |
| | `workflow` | 再開できる生成の進行管理（init〜compact） |
| | `registry` | 正本台帳（init・preflight・apply・check・render） |
| `skills install` | | スキルの導入。カスタム Agent は `--custom-agents` で指定した組だけ |
| `doctor` | | 対応機能と CLI の制限値を返す |

### 3.2 CLI 応答

詳細は [cli.md](../reference/cli.md) を参照してください。

- **出力:** 標準出力に1行の JSON を返し、必ず `ok` を付けます。終了コードは成功で0、失敗で2です。引数の誤りは `invalid_arguments`、それ以外の失敗は `operation_failed` か、拒否理由の `code` と `diagnostics` を返します。
- **大きさの上限:** 上限を超えると、大きいフィールドから丸ごと外し、外した名前を `omitted_fields` に残します。値を途中で切らないのは、欠けたデータを本物の空と見分けられるようにするためです。
- **ページ送り:** 一覧は `page{total,offset,returned,next_offset}` で返します。`--offset` を受け付けるコマンドは限られています。ページ送りのない応答の `--limit` は無視します。
- **引数の誤り:** 省いても結果が変わらない引数（`doctor` の `--root` など）は無視して `ignored_options` に示し、Agent の再試行を省きます。それ以外は拒否し、受け付けるオプションと正しい位置を返して、一度で直せるようにします。対象・安全確認・記録に関わる引数を黙って無視すると、Agent が指定が効いたと誤解するため無視しません。
- **上限を適用しない応答:** 構造解釈と workflow の read 系は、完全な文脈を返す取り決めのため上限を適用しません。

### 3.3 データ配置と保存

詳細は [repository-layout.md](../guides/repository-layout.md) を参照してください。

| 区分 | 場所 | Git |
|---|---|---|
| 原本 | `sources` 配下 | 管理する（`* -text` で改行の変換を止める） |
| 文書の記録 | `.arp/documents/<ID>/`：document.yml、extraction.json、layout.yml、content/、mappings.yml、formation.json、review.json、assets/ | 管理する |
| 候補 | `.arp/changes/<ID>/` | 管理する |
| 正本台帳 | `.arp/registry/`：registry.json、records/、evidence/、archive/ | 管理する |
| 操作ログ | `.arp/log/operations-<年>-<月>.jsonl`：文書を変更したコマンドの終了時刻・コマンドライン・対象文書・実行者・セッション・結果（`operation_log.rs`、`operation-record` 契約） | 管理する（追記のみ。`merge=union`） |
| 作業データ・キャッシュ | `.arp/work/`（workflow・構造解釈）、`.arp/cache/`（export・検索索引・台帳の表示・表示確認の記録） | 管理しない |

**版の照合:** 文書の版（fingerprint）は、記録ファイルごとの SHA-256 から計算します。review・formation・proposal・prompt は計算に含めません。更新系のコマンドは `--base` でこの版を受け取り、合わなければ `base_changed` で拒否します。

**文書フォルダの置き換え:** Stage 上に完成形を作ってから、現行の版を確かめ、rename で入れ替えます。戻すのに失敗したときは、Stage を復旧データとして残します。

**排他:** 更新系のコマンドは、`.arp/rust-documents.lock` などのロックで排他します。

**YAML の読み込み:** 独自の厳格なパーサで読みます。アンカー・エイリアス・タグ、重複キー、複数文書、曖昧な空値は拒否します。

### 3.4 文書の取り込み

| 形式 | 抽出するもの | 主な制限 |
|---|---|---|
| Excel | セル値、数式の原文、結合、非表示の行・列、図形と画像（OCR）、テーブル、メモ、計算範囲、罫線のある空欄 | グラフシート・マクロシートは抽出しない。グラフ XML・印刷設定・ActiveX は読み取り専用 |
| Word | 本文、表（入れ子を含む）、テキストボックス、ヘッダー・フッター、脚注、コメント、画像（OCR） | ルビ、変更履歴の削除側、隠し文字は抽出しない |
| PowerPoint | スライドとノートの本文・表、図形、画像（OCR）、レイアウト | マスターとグラフ内部の文字は抽出しない |
| PDF | 描画命令の文字列（フォント付き） | パスワードが必要な PDF は取り込まない（スキップして一覧に挙げる）。解析しきれないページは書き戻さない |
| TXT・MD・CSV・TSV | 行単位の本文と位置（行・バイト範囲・見出し） | UTF-8 のみ。読み取り専用で、export・apply はしない |

文書の状態は `needs_record` → `ready_to_adopt` → `needs_review` → `reviewed` の順に進みます。原本の欠落・変更、未解決の対応があると `blocked` になります。`import --adopt` と apply は成形の記録を自動で作ります。レビュー済みの文書を、読み取りが同じ候補で置き換えるとき（adopt・`import --adopt`）は、レビューを引き継いで `reviewed` のままにします。

### 3.5 編集と書き戻し

書き戻しの流れ: 編集 → `export --reviewer`（レビューを記録し、`.arp/cache/export` に新規作成して変更箇所を描画）→ 画像または出力を開いて確認 → `apply --reviewer --reason --layout-reviewed`（確認者・理由・ハッシュを記録し、文書の今の内容から作られた最新の出力とバイト単位で一致するものだけを原本へ反映し、再抽出を採用）。エージェントが少ないコマンドで迷わず進められるよう、出力のパスとハッシュはCLIがreportから見つけ、利用者や担当には渡させない

- **編集の検証:** 編集は保存の前に、未適用の全操作と合わせて原本形式で試し書きして検証します。
- **Excel の書き戻し経路:** 次の2つがあります。どちらも書いた後に読み直して照合します。
  - 値だけを変える scalar 経路: 変更していない部品のバイト一致まで照合します。
  - 構造を変える経路: テーブル・ピボット・グラフ・名前定義などの参照を追従させます。
- **再計算:** ARP は数式を計算しません。数式のあるブックは、Excel が開いたときに再計算するよう設定します。
- **Word・PowerPoint・PDF:** 変更を含む run だけを書き換えます。段落の分割・結合になる変更は拒否します。

### 3.6 構造解釈

構造解釈が必須なのは Word・PowerPoint・PDF です。Excel は、表の定義、推定した表、画像、3個以上の図形のいずれかがある場合に必須です。

- **推定:** 位置・結合・書式（太字・塗り・罫線）だけを使う決定的な処理です。語句の意味では判定しません。
- **保存:** 推定との差分だけを修正記録として `mappings.yml` に保存します。セルは行・列の識別 ID で指すので、行・列を挿入しても名前は変わりません。
- **レビューの有効条件:** 次の3つをすべて満たすときに有効です。
  - accepted であること
  - 構造の内容ハッシュが現在と一致すること
  - 未解決のセルや visual がないこと
- **再取り込み後の引き継ぎ:** 推定をやり直してから、修正記録を当て直します（replay）。Excel の行・列が動いた場合は、対応を求めて修正記録を移します（carry）。apply で記録した操作による移動だけならレビューを保ち、照合で求めた対応ならレビューを失効させます。

詳細は [document-structure.md](../guides/document-structure.md) と [document-structure-contract.md](../reference/document-structure-contract.md) を参照してください。

### 3.7 仕様モデル

| 構成要素 | 内容 |
|---|---|
| Input | capture が作る。出典（Source）は文書と JSON Pointer の位置から ID を決める |
| Item の kind | requirement・specification・observation・estimate・reference の5種 |
| condition | stated・composed・unspecified・assumed |
| value | quantity・quantity_expression・text・table |
| 根拠 | 引用文と完全に一致する文字範囲（Unicode スカラー値の半開区間） |
| 検証（`spec check`） | 下表の項目を issue にし、修正方法を付ける。`ready` は構造の完全性だけを示し、意味の正しさは保証しない |
| 永続 ID | 種類ごとに最大番号+1 を振る。前回の有効 ID は継承・置換・廃止のどれかを必ず指定する |

`spec check` が issue にする項目は次のとおりです。

- 未処理の原文
- 同じ論点の重複・矛盾
- 仮定の条件
- 数量の不一致
- 監査漏れ
- 古いレビュー

詳細は [specifications.md](../reference/specifications.md) と [model-contract.md](../reference/model-contract.md) を参照してください。

### 3.8 意味抽出 workflow

**段階:** Extract → Link → (assemble と機械診断) → Repair / Restructure → Review / GlobalReview → 公開、の順に進みます。未解決の事項が残った場合は `needs_decision` になり、正式な出力の代わりに草稿と未解決の一覧を出します。

**状態:** すべての状態をハッシュで固定し、内容アドレスで保存します。前の状態との連鎖もたどれます。

**AI 実行先との接続:** 実行先（runner）は2種類です。

| 実行先 | 接続方式 |
|---|---|
| Claude Code | 隔離したディレクトリで、ツール・フック・MCP を無効にし、1ターンで呼ぶ |
| 外部コマンド | 標準入出力で protocol 1 の JSON をやり取りする |

カスタム Agent への委任（handoff）では、レビュー段階なら `arp4-reviewer`、それ以外なら `arp4-worker` を委任先として示します。

**返信の扱い:**
- 補正するのは BOM とコードフェンスの除去だけです。
- 識別子は実行ごとの短い参照に置き換え、他のタスクの参照は拒否します。
- 拒否した返信は draft として保持し、差分で直してから再検証できます。

**費用の安全策:**
- 呼び出す前に Running を保存し、返信を保存してから完了を記録します。
- 自動の再試行は明示した場合だけ行います。
- 予算の上限を設定できます。

**原本の変更:** 本文が変わった節と、その祖先・子孫・根拠を共有する範囲だけを再抽出します。構造が変わった場合などは文書単位で再抽出します。

詳細は [semantic-workflow.md](../guides/semantic-workflow.md)、[semantic-runners.md](../guides/semantic-runners.md)、[semantic-generation.md](../reference/semantic-generation.md) を参照してください。

### 3.9 正本管理

- **登録（init）:** `spec check` が ready で、catalog が全項目を分類していることが条件です。全件を提案（Proposed）として登録します。
- **変更（apply）:** manifest のハッシュ（base_hash）と照合します。新規の項目は `new:<slug>` で指定し、番号を振ります。廃止（Retired）は終点で、戻せません。
- **承認:** 次の条件をすべて満たすときに承認できます。修正・廃止した項目に依存する項目は、推移的にたどって承認を取り消します。
  - 未解決の事項（open_issues）がない
  - 受入条件がある
  - リンク先も承認済みである
  - 仮定の条件ではない
  - 承認済みの項目と矛盾しない
- **表示:** 人が読む表示は `.arp/cache/registry/` に生成し、手で編集されていないかをハッシュで検出します。

詳細は [registry.md](../guides/registry.md) を参照してください。

### 3.10 文書検索

- **索引:** SQLite FTS5 を使います。語の分割は、NFKC 正規化のうえ英数字は語単位、日本語は TinySegmenter と2文字組で行います。
- **順位付け:** 本文の一致、識別子の完全一致、見出しの一致の順に優先し、最後に BM25 で並べます。
- **パッセージ:** 表の行は、値・列見出し・行の文脈をまとめて1件にします。1,500字を超えると分割します。
- **鮮度:** 検索は、索引がない・別の版が作った・索引を作った後にファイル（採用済み文書の記録・原本・領域画像・設定）が増減したかサイズか更新日時が変わった場合に、先に refresh を実行します。判定はフォルダの一覧だけを読み、中身は読みません。その検索が refresh したかを `source_checked_this_search` で示します。サイズと更新日時を保った変更は明示的な `search-refresh`（全バイト照合）で検出します。refresh は変わった文書だけを再索引しますが、統計をそろえるため、範囲は常にコーパス全体です。
- **一括検索:** 1〜32 件のクエリを、同じトランザクションで実行します。

詳細は [document-search.md](../guides/document-search.md) を参照してください。

## 4. 設計

### 4.1 構成とデータの流れ

単一の crate（`crates/arp4-cli`）で、ライブラリと CLI を兼ねています。モジュールの役割は [rust-architecture.md](rust-architecture.md) を参照してください。

```text
原本 (sources/)
  │ documents import ── document_source/ excel/ (抽出)  ── OCR (Windows)
  ▼
候補 .arp/changes/<ID>/ ── record ── adopt ──► 採用済み .arp/documents/<ID>/ ── review
  │                                                 │
  │                         spec structure / structure-save (構造解釈・独立レビュー)
  │                                                 │
  │  values / rows / ... (操作を記録)               ▼
  │                                            spec capture ──► Input
  ▼                                                 │
export（描画）─► 画像で確認 ─► apply ─► 原本へ反映 → 再取り込み（構造解釈を carry）→ 採用
                                                    ▼
                         spec workflow (抽出 → 関連付け → 修正 → 独立レビュー → 採番)
                                                    ▼
                                    仕様モデル + ID 台帳 ──► spec registry (正本台帳)

documents search ◄── search-refresh (採用済み extraction + 構造解釈から索引)
```

### 4.2 横断的な設計原則

1. **原本が正、記録は照合できる写し:** 記録はすべて原本の SHA-256 と抽出結果のハッシュに結び付けます。原本や読み取れる内容が変われば、レビューや承認は自動では引き継ぎません。文書のレビューは、保存形式によらない読み取りのハッシュ（review.json の `reading`）にも結び付けます。保存形式だけが違う候補（別の版の ARP による再取り込みなど）を採用するときは、レビューを引き継ぎます。
2. **推測しない、証明できないものは拒否する:** 次のような場面では、推測で進めずに拒否します。
   - 同一性を値の類似で決めない。
   - 書き戻しで変更外の保持を証明できなければ拒否する。
   - 図形の配置だけで業務上の関係を断定しない。
3. **判断と機械処理の分離:** Agent は意味の判断だけを返します。結合・採番・適用・検証は CLI が行います。
4. **作成とレビューの分離:** 作成担当とレビュー担当を別の Agent にします。内容が変わったらレビューを失効させます。ただし、担当の独立性を CLI は検証しません。手順と配布スキルで担保しています（[5.4](#54-設計上の残課題)）。
5. **差分だけを保存し、導出できるものは保存しない:** 構造解釈は推定との差分、mappings は既定値との差分だけを持ちます。表示文字列、セルの役割、表の見出しは毎回計算し直します。こうして Git の差分を小さくし、原本の変更にも追従できるようにしています。
6. **現在版だけを持ち、履歴は Git:** 文書の記録も正本台帳も、現在版だけを保存します。
7. **位置ではなく識別 ID:** 行・列には内部の識別 ID（`r7`、`B`、`add-1`）を付けます。操作は記録しておき、export のときに適用します。
8. **応答は小さく、ただし欠落を明示する:** 上限を超えた部分は省略し、省いた事実を `omitted_fields` などで示します。Agent に渡す資料はページ分割・TOON 形式・差分配送で小さくします。
9. **正本からの生成:** 次のものが正本です。文書や配布スキルの該当部分は、`sync_docs` と `build.rs` でこれらから生成します。
   - 契約: `contracts/`
   - CLI の引数: clap 定義
   - 返信契約: `semantic_contract.rs`
   - 対応機能: `capabilities()`

### 4.3 領域別の主要な設計判断

| 領域 | 判断 | 理由 |
|---|---|---|
| 取り込み | 暗号化された原本は既定で取り込まず、原本も変えない。解除は利用者の承認を示す `documents unprotect --approved-by`、または設定 `protected_originals: unprotect` でだけ行う | 暗号化された版を残さず上書きするため、解除するかどうかは利用者が決める |
| 取り込み | 取り込む原本は平文で保存する（解除した暗号化は掛け直さない） | Git での管理、ハッシュの照合、書き戻しのため |
| 取り込み | Excel を外部で編集した原本は、変わったセルが1つ以下の場合だけ受け入れる | 列の移動と値の変更を区別できないため |
| 記録 | extraction.json はフォントと書式を表にまとめ、1セル1行で保存する | 記録全体の大きさを 268MB から 97MB に縮める（試算） |
| 記録 | 文書のレビューを、保存したバイト列のハッシュに加えて読み取りのハッシュに結び付ける。読み取りには原本の SHA-256、抽出の読み取りビュー、構造解釈、要素メタデータ、対応表の各項目と値、mappings の判断、画像を含め、記録の版・抽出のハッシュ・パーサー名は含めない | ARP の版上げや保存形式の変更だけで、人が確認した内容のレビューを失効させないため。読み取りの定義を変えたら `READING_VERSION` を上げ、既存のレビューを引き継がないようにする |
| 書き戻し | 部品単位のパッチと、書いた後の読み直しによる照合 | 変更していない部分を保つことを証明するため |
| 書き戻し | 表示の確認は人が行い、ハッシュに結び付けて記録する | はみ出しなどを自動では判定できないため |
| 描画 | Office は使い捨てのプロセスとジョブオブジェクトで動かす | 利用者が開いている文書に触れないため |
| 構造解釈 | apply の操作は事実、照合で求めた対応は推定として扱う | 推定による引き継ぎでレビューを保つと、誤りを見逃すため |
| 構造解釈 | 推定には必ず「layout hypotheses requiring review」を付ける | 推定はレビューを前提とした仮説だから |
| 仕様モデル | 数量の免除は CLI が毎回計算し直す | 抽出者が自分で検査を外せないようにするため |
| workflow | 有料の呼び出しは自動で再試行しない | 費用の暴走を防ぐため |
| workflow | 未解決の事項があっても止めずにレビューへ回し、最後は判断待ちで終える | 人が判断する材料をまとめて出すため |
| workflow | 親の Agent は本文を読まない | 親のコンテキストが膨らむのを抑えるため |
| 正本台帳 | 承認は自動で引き継がず、依存元を差し戻す | 承認後に根拠が変わったことを見落とさないため |
| 正本台帳 | 内容が変わらないファイルはハードリンクで引き継ぐ | Windows のウイルス検査で、6,000 件の再読込に約1分かかったため |
| 検索 | 検索のたびに原本を照合するのをやめ、refresh に分けた | 1,000 文書の検索時間を約 89.5% 短縮できたため |

## 5. 確認された食い違いと課題

### 5.1 動作の不具合候補

B1〜B9 と B11〜B13 は、この整理の後に修正しました（「修正済み」と記載）。B10 は意図どおりの動作でした。

| # | 内容 | 根拠 |
|---|---|---|
| B1 ✔ | Excel の空セルに値を入れるだけ（行・列の操作なし）の export は構造変更の経路を通るため、report に `non_edit_preservation_verified` が入りません。一方、apply の確認は、操作がなくテーブル見出しにも触れない Excel にこの値を要求します。そのため、この種の export は確認で拒否されていました。**修正済み:** 新しいセルだけを書く経路でも、変更外の保持を照合して報告します（`value_edits::public_cli_writes_an_empty_cell_and_confirms_its_export`） | [writeback.rs:370-376](../../crates/arp4-cli/src/excel/writeback.rs#L370-L376)・[:742-746](../../crates/arp4-cli/src/excel/writeback.rs#L742-L746)・[export_confirmation.rs:68-95](../../crates/arp4-cli/src/documents/export_confirmation.rs#L68-L95) |
| B2 ✔ | `spec registry preflight` は準備が整っていないとき ok:false を出しますが、終了コードは0です。cli.md の「失敗は終了コード2」と合いません。**修正済み:** spec check と同じく終了コード2を返します | [spec_command.rs:279](../../crates/arp4-cli/src/spec_command.rs#L279)・[:438](../../crates/arp4-cli/src/spec_command.rs#L438) |
| B3 ✔ | `documents discard` は候補を削除するのに、ロックの対象に入っていません。**修正済み** | [main.rs:128-150](../../crates/arp4-cli/src/main.rs#L128-L150) |
| B4 ✔ | `documents operations list` はページを返しますが、`--offset` を受け付けるコマンドの一覧に入っていないため、次のページへ進めません。**修正済み** | [main.rs:43-67](../../crates/arp4-cli/src/main.rs#L43-L67)・[:338-342](../../crates/arp4-cli/src/main.rs#L338-L342) |
| B5 ✔ | 正本台帳の保存に使う Stage を `.arp/` 直下に作っています。戻すのに失敗したときのエラー文言も "installation failed" で、skills のものと同じです。**修正済み:** Stage は `.arp/work/` に作り、文言は "registry update failed" にしました | [registry/persistence.rs:140](../../crates/arp4-cli/src/registry/persistence.rs#L140)・[:168](../../crates/arp4-cli/src/registry/persistence.rs#L168) |
| B6 ✔ | `workflow update` は、完了済みのレビューのうち指摘ゼロのものだけを保ち、improvement だけのレビューを失っていました。**修正済み:** レビューの再利用と同じく improvement だけのものも保ちます。どの種類の update でも指摘・未解決・修正回数を消すことは、参考資料が全段階に入るため維持し、文書に明記しました | [workflow/update.rs](../../crates/arp4-cli/src/workflow/update.rs) |
| B7 ✔ | 抽出タスクに示すスキーマは、文書全体の抽出でも関連付けを `maxItems: 0` で禁じていましたが、実際には文書全体の抽出は関連付けを受け付けます。分割した抽出は示すとおり拒否していましたが、構造化した診断ではありませんでした。**修正済み:** 文書全体と分割・増分とで示すスキーマを分け、受理の検証もタスクが示すスキーマで行います | [workflow/extraction.rs](../../crates/arp4-cli/src/workflow/extraction.rs)・[workflow/submission.rs](../../crates/arp4-cli/src/workflow/submission.rs) |
| B8 ✔ | 費用が不明な run が一度でもあると、`--total-budget-usd` はそれ以降使えませんでした。**修正済み:** `record-usage --run` で、担当と確認元を付けて費用を申告できます（未記録の run だけ、上書き不可） | [workflow/quality.rs](../../crates/arp4-cli/src/workflow/quality.rs) の `record_run_cost` |
| B9 ✔ | 数式のあるブックを書き戻すと `forceFullCalc` を設定しており、利用者がそのブックを開くたびに Excel が全再計算していました（抽出結果は数式の計算結果を持たないため、再抽出には影響しません）。**修正済み:** `fullCalcOnLoad` だけを設定します | [writeback.rs](../../crates/arp4-cli/src/excel/writeback.rs) の `request_full_calculation` |
| B10 | 対応不要。停滞の判定は「同じ診断が4回目も変わらない」ときに働き、`--max-rounds` を上げた実行のための判定です（コードの注記どおり）。既定の2回では先に `round_limit` になります | `workflow/quality.rs` の `quality_progress` |
| B11 ✔ | `skills install` は、配布から外れた古いファイルを削除しませんでした。**修正済み:** 編集されていなければ削除し、編集されていれば残して応答で示します（各ホストの `arp4` で始まるスキル・Agentだけ） | [skills.rs](../../crates/arp4-cli/src/skills.rs) |
| B12 ✔ | 正本台帳と `spec check` とで、同じ論点かどうかの比べ方が違いました（台帳は空白をすべて除き、composed 条件も本文で比べていた）。**修正済み:** 両方が `specifications::claim_key` を使います | [registry/validation.rs](../../crates/arp4-cli/src/registry/validation.rs)・[specifications/mod.rs](../../crates/arp4-cli/src/specifications/mod.rs) |
| B13 ✔ | 検査の `meta.source == extraction.source` は、同じ document.yml の値を比べており、常に成り立っていました。**修正済み:** 削除しました（extraction は抽出キーの照合で結び付いています） | [documents/inspection.rs](../../crates/arp4-cli/src/documents/inspection.rs) |

### 5.2 文書の記述が古い・食い違う

| 文書 | 内容 |
|---|---|
| ✔ [build/README.md](../../build/README.md) | 実機テストを6件としていますが、スクリプトと AGENTS.md では7件です（`agent_edits::native_render_draws_exported_candidates` が抜けている） |
| ✔ [records/verification.md:119](../records/verification.md) | もう存在しない `--example sync_skills` を案内しています（現在は `sync_docs`） |
| ✔ `document_source.rs` の注意文（R001） | PPTX について「画像・OCR…は未抽出」と書いていますが、実際には画像を保存して OCR します。Excel について「表・見出しの推定は structure init で行い」としていますが、実際は import で推定します |
| [reference/cli.md](../reference/cli.md) | TOON の範囲を「workflow read だけ」としていますが、semantic packet と review-packet のタスクファイルにも使います。`--include-hashes` の対象から slides・shapes・images・operations が抜けています。search の `--profile` が標準エラーに出力することも書かれていません |
| [guides/rust-preview.md](../guides/rust-preview.md) | 「未実装のコマンドは終了コード2」とありますが、該当するコマンドがありません |
| [guides/documents.md](../guides/documents.md) | Excel COM の用途を `spec structure render` だけとしていて、`documents render` が書かれていません |
| [guides/registry.md](../guides/registry.md) | 「承認は別の変更で」としていますが、コードは同じ変更での承認も受け付けます。手順の推奨なのか規則なのかを決める必要があります |
| [reference/specifications.md](../reference/specifications.md) | kind を要件・仕様の2種として説明していますが、実装は5種です。capture にはない「pages の入力」の記述があります |
| [guides/document-structure.md](../guides/document-structure.md) | 「全角は半角2文字分」は outline の読み方にだけ当てはまり、表の字下げの判定では全角を1と数えます |
| [development/rust-architecture.md](rust-architecture.md) | response・project・data・skills・agent_format・document_structure の説明がありません |
| records と design の一部 | 次の記述が現在のコードと合いません。records は実施時点の記録として残すなら、「解消済み」と注記するのが望ましいです<br>・ruled-blanks・legacy-design-tables の「限界」は解消済み<br>・extraction-format の「メモリ上では展開した形」は現在と違う<br>・record-format-size には実装済みの段の「判断が必要な点」が残っている |

### 5.3 文書化されていない仕様

- **編集:**
  - 列の移動は、テーブル・ピボット・図形・コメント・名前定義・共有数式・INDIRECT/OFFSET などを含むブックでは拒否します。この制限は `capabilities()` にしか書かれていません。
  - 挿入した行、新しいセル、複製したスライドでは、フォントを編集できません（`font_unsupported`）。
- **描画:** Office が起動していると失敗することがあります（"close the running …"）。
- **取り込み:**
  - パスワードが必要な PDF は、取り込まずスキップします（ファイルを指定した場合はエラー）。`documents unprotect` と `--password-stdin` が使えるのは Office だけです。
  - ToUnicode を持たない Type0 フォントの PDF は、取り込み全体が失敗します。
  - Excel を外部で複数セル編集した原本は、`--force` を付けても取り込めません。
- **workflow:**
  - 次の上限値が文書にありません: 要求の大きさ 600,000 バイト、参照資料 1MiB、adaptive レビューの 96KiB と 512 出典。
  - 増分の抽出タスクが上限を超えると、通知なしで全体の抽出に戻ります。
  - 参照資料の本文は、抽出と関連付けを含むすべての段階に入ります。レビューでは2か所に重複して入ります。
- **配置（repository-layout.md に記載なし）:**
  - `cache/confirmations`（表示確認の記録）は Git の管理外で、他の環境と共有されません。
  - `installed-skills.json`、各種ロック、`search-synonyms.yml` も記載がありません。
- **ロック:** プロセスが異常終了するとロックファイルが残り、手で削除する必要があります。
- **`--root`:** `spec structure` と `skills install` は親フォルダを探索しません。
- **出力されない情報:** `spec check` の標準出力には `quantity_exemptions` が出ません（`--out` と render には出ます）。
- **未使用の定義:** 構造解釈のセルの役割 `note` はスキーマにありますが、推定はこの役割を出力しません。

### 5.4 設計上の残課題

- **独立レビューの担保:** 構造解釈でも workflow でも、CLI は作成担当とレビュー担当が別であることを検証しません。正式モデルの監査者名も固定値（`independent-semantic-review`）です。この方針を明文化するか、actor を検証するかを決める必要があります。
- **版上げによる記録の作り直し:** 保存形式の版（extraction・layout・content など）を上げると、旧形式の記録は読まないので `import --force` で作り直しになります。このとき構造解釈の補正、行・列の識別 ID、値の編集、行列操作は引き継がれません。レビューを引き継げるのは、作り直した内容と読み取りが同じ文書、つまり抽出したままの内容でレビューした文書だけです。版を上げるときは関連する形式変更をまとめ、再取り込みだけのコミットを意味の変わるコミットと分けます。
- **操作ログの実行者と追跡:** 操作ログの `actor` は引数か環境変数による自己申告で、CLI は本人確認をしません。一連の作業を束ねる `session` はすべての記録に入りますが、呼び出し側が `ARP4_SESSION` を設定しない場合は、前のコマンドから30分以内かどうかで CLI が区切ります。同じ作業ツリーで同時に進む別々の作業は、同じセッションにまとまります。読み取りだけのコマンドと `--dry-run` は記録しません。
- **環境の検出:** `doctor` は Excel・OCR・リンカーを検出しません。OCR の結果は OS と言語によって変わり、extraction.json に入ります。
- **PPTX と PDF の画像:** 構造解釈の visual レビューの対象外です。PPTX と PDF は構造解釈が常に必須なのに、画像の確認は手順に含まれていません。
- **構造推定の性能:** 推定結果と点検結果は、プログラム・設定・原本の指紋をキーに `.arp/cache/` へ保存し、status・check は再推定しません。extraction・構造解釈・layout の表セルは型付きで持ち、保存と読み出しは逐次書き出します。2 万行 × 10 列（20 万セル）の表では、ピークメモリが `import --adopt` で約 330〜370MB、`rows insert` で約 660MB、`elements-read` で約 270MB、原本の再取込で約 340MB です。キャッシュが有効な `status`・`check` は約 17MB です（2026-10-22 計測）。残る主因は、Word の本文要素と layout の表以外の要素がセルごとに JSON の値を持つことと、編集時に layout と抽出結果を同時に保持することです。
- **未実装:**
  - 行と一緒に動く参照・規則・図形のある行の移動（`rows move` は挿入・コピー・削除で同じ結果になる場合だけ受け付ける）、Word の列操作、PDF のページ操作とフォント編集
  - Excel の図形編集、テキスト原本の export
  - Windows 以外での OCR、画像の外観の完全な再構築
  - 台帳の分岐の統合、プロジェクトをまたぐ ID の一意性
  - 検索の意味埋め込みと、同義語の自動推定

## 6. 正本と文書の対応

| 対象 | 正本 | 生成・説明する文書 |
|---|---|---|
| CLI の引数 | `cli.rs`（clap） | [commands.md](../reference/commands.md)（生成） |
| CLI の応答 | `response.rs` | [cli.md](../reference/cli.md) |
| 対応機能・制限 | `capabilities()`（`lib.rs`） | [capabilities.md](../reference/capabilities.md)（生成） |
| 文書の保存形式 | [contracts/document-schemas.json](../../contracts/document-schemas.json) | [document-contracts.md](../reference/document-contracts.md)（生成） |
| 構造解釈の形式・ポリシー | [contracts/document-structure-schema.json](../../contracts/document-structure-schema.json)・[structure-policy.json](../../contracts/structure-policy.json) | [document-structure-contract.md](../reference/document-structure-contract.md)（生成） |
| 仕様モデル | [contracts/specification-schema.json](../../contracts/specification-schema.json) | [model-contract.md](../reference/model-contract.md)（生成）・[specifications.md](../reference/specifications.md) |
| Agent の返信契約 | `semantic_contract.rs` | [semantic-contract.md](../reference/semantic-contract.md)（生成） |
| workflow のレポート・Agent の参照 | [workflow-reports.json](../../contracts/workflow-reports.json)・[agent-reference-schema.json](../../contracts/agent-reference-schema.json) | [workflow-reports.md](../reference/workflow-reports.md)・[agent-references.md](../reference/agent-references.md)（生成） |
| 検索索引 | [document-search.sql](../../contracts/document-search.sql)・[document-search-schemas.json](../../contracts/document-search-schemas.json) | [document-search.md](../guides/document-search.md) |
| Excel の表示形式 | [excel-number-formats.json](../../contracts/excel-number-formats.json) | [excel-number-formats.md](../reference/excel-number-formats.md)（生成） |
| 配布スキル・Agent | [surface/](../../surface/) | `.claude/`・`.github/`・`.agents/`（生成） |
| 実装ルール | [AGENTS.md](../../AGENTS.md) | — |
| 受入条件 | [rust-release-plan.md](rust-release-plan.md) | [records/verification.md](../records/verification.md) |
