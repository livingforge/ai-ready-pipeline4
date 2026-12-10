# ソース配布の構成

ARP はソース ZIP または固定した Git のタグ／コミットから各環境でビルドする。利用者とカスタム Agent の導入手順は `docs/guides/install.md` を正本とする。Windows 実行ファイル ZIP と依存クレートの追加 ZIP を作る経路は廃止する。

## 配布する範囲

ファイル単位の正本は `build/source-files.txt`。ディレクトリ丸ごとのコピーや未追跡ファイルの自動追加は行わない。新しいビルド入力・利用文書を追加した場合は、この一覧をレビューして更新する。

載せ忘れは `package_source` が拒否する。同梱する範囲（`package_source.rs` の `COVERED`。ビルド入力、利用文書、テストと検体、評価、CI、設計・開発文書）にあるファイルは、一覧に載せるか `EXCLUDED` に理由を添えて登録する。`EXCLUDED` で `/` で終わる名前はフォルダーで、その下をすべて除外する。Python が残す `__pycache__` は数えない。一覧・梱包・`--check` のいずれでも検査し、開発用フックはステージ済みまたは送信対象のソースで `--check` を実行してコミット・プッシュを止める。

| 区分 | 判断 |
|---|---|
| Cargo.toml、Cargo.lock、rust-toolchain.toml、.cargo/config.toml | ビルドと依存・ツールチェーン固定に必要 |
| crates/arp4-cli の manifest、build.rs、src | 本体をビルドするために必要。Excel 描画は Rust から Windows COM、OCR は Rust から WinRT を呼ぶ |
| contracts、surface の原稿 | ビルド時の埋め込み入力であり、カスタム Agent の入口にもなる |
| README、LICENSE、docs/guides、docs/reference | 導入・利用・契約の確認に必要 |
| third-party/ppocr | 画像の文字を読む PP-OCRv6 モデル2つと、その出所・ライセンス文書。ビルドには使わず、利用者が実行ファイルの隣の `ocr` フォルダに置く。置かなければ OCR は Windows のエンジンだけで動く |
| third-party/sudachidict | 画像の文字のうち形の似た字（「力」と「カ」、「末」と「未」、小さい「ュ」と大きい「ユ」）を語で見分けるための語の一覧（`src/ocr/words.lex` として埋め込み済み）の出所と、SudachiDict・UniDic のライセンス文書。実行ファイルを配布するときは `LICENSE-2.0.txt` と `LEGAL` を添える |
| third-party/unihan | 画像の文字の旧字体・異体字・日本語にない漢字を現在の漢字に読み替える対応表（`src/ocr/forms.rs` に埋め込み済み）の出所と、Unicode のライセンス文書。実行ファイルを配布するときは `LICENSE.txt` を添える |
| SOURCE.txt、SHA256SUMS | 梱包時に生成。ソースの出自と同梱ファイルのハッシュを記録 |
| crates/arp4-cli/tests、crates/arp4-cli/examples、tests | 統合テストとその検体（`crates/arp4-cli/tests/support`）、生成・梱包のツール。受け取った側でテストと `sync_docs -- --check` を再実行できるようにする |
| examples/from-documents | 取り込みと検索を試すための文書の見本（Excel・Word・PowerPoint・PDF・CSV）。テストと評価の1ケースも読む |
| evals | スキルとカスタム Agent をモデルに使わせる評価のケースと実行スクリプト |
| .github/workflows、.githooks、.config、build | CI の定義と、CI・フックが呼ぶスクリプト（互換方針、文書の同期、配布物の検証、実機 Office の試験）。計測と検体生成の道具も含む。計測の道具の一部は、同梱しない大きな検体を前提にする |
| CHANGELOG.md、SECURITY.md、docs/index.md、docs/development、docs/design、docs/records | 版と互換方針、脅威と防御、設計と試験の説明、実施時点の検証の記録、計測の要約 |
| build/benchmarks、docs/records/development | 開発時の計測値と、変更ごとの計測・比較の記録。量が多く経過の記録であるため同梱せず、要約（`docs/records/measurement-summary.md`）を同梱する。リポジトリで管理 |
| examples のうち from-documents 以外（kotonoha、excel-design-corpus、sales-corpus、complex-excel） | 計測と検証に使う大きな検体とサンプルアプリ。見本は1つで足り、テストは読まないため同梱しない。リポジトリで管理 |
| AGENTS.md、CLAUDE.md | 実装ルール。変更を加える人と開発用 Agent が従う |
| リポジトリ自身の `.arp/`、導入済みのスキル（`.claude/`・`.github/agents` など）、エディターの設定 | `surface/` から生成できるものと、開発機の設定。リポジトリで管理 |
| .git、target、.arp、作業データ、ログ、キャッシュ、認証情報 | 配布しない |
| Rust ツールチェーン、リンカー、依存クレート、ビルド済み実行ファイル | 標準ソース ZIP には含めない |

`build/source-files.txt` 自体も同梱する。テストは展開したソースで実行できる（`cargo nextest run --workspace --locked`、または `cargo test --workspace --locked`）。`examples/sales-corpus` の原本と `test_data/` は生成物で、リポジトリでも管理しない。dirty な ZIP はコミットだけで復元できないため、正式配布には使わない。

## 作成と検証

リポジトリルートで次を実行する。梱包処理は Rust で実装し、両 OS で同じコマンドを使う。

```text
cargo run --locked --example sync_docs -- --check
cargo run --locked --example package_source -- --list
cargo run --locked --example package_source
```

`target/source-distribution/` に版付き ZIP と隣接する `.sha256` を作る。出力先は引数で変更でき、既存 ZIP／チェックサムは上書きしない。列挙された入力の欠落、重複、リンクを拒否する。ファイルは現在の作業ツリーから取り込み、コミット ID と dirty 状態を記録する。ZIP 自体のハッシュと内部の `SHA256SUMS` は改変検出用であり、配布元の真正性の保証には信頼できる経路でのハッシュ取得が必要。

CI は Windows／Linux でリポジトリのテストと文書同期検査を行い、ZIP の展開後に内容・ハッシュを検査し、そのソースのみから release インストール、doctor、スキル導入、文書初期化を実行する。CI のテストはリポジトリで実行し、展開した ZIP でのテスト実行は CI に含めていない。ビット単位の実行ファイル再現性、開発環境のない OS への自動導入、実 Agent・Excel の受入試験は別途確認する。

## ローカル配布先の更新

配布用 Git チェックアウト（既定はリポジトリと同じ階層の `arp4-publish`）は次で更新する。

```powershell
./build/publish_source.ps1 [-Destination <配布用チェックアウト>]
```

ソースと配布先がクリーンであることを確認し、`sync_docs --check`、梱包、`test_source_distribution.ps1` による ZIP 単体からのビルド・導入を行う。すべて成功した場合だけ配布先の中身を ZIP で置き換えてコミットする。push は行わないため、差分を確認してから別途送信する。配布先を手作業で置き換えない。

オフライン環境への配布は標準手順の対象外。必要になった場合は Rust・リンカー・対象 OS の依存クレート・ライセンスを含む資材を別途設計する。
