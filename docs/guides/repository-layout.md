# 導入先リポジトリのフォルダ管理

対象はARPを導入する開発リポジトリです。ARP本体のソース配置や配布ZIPの構成とは区別します。ARP自身の開発リポジトリも同じ設定を使います。

## 保存先と正本

```text
repository/
  src/・tests/                      既存コード・テスト
  docs/                             文書原本（sources。例: docs/xxx/yyy/仕様.xlsx）
    .gitattributes                  改行を変換させない（* -text）
  .arp/
    config.yml                      共有設定
    versions.yml                    版の組についての利用者の回答（あるときだけ）
    search-synonyms.yml             検索の用語辞書（利用者が作る）
    ocr-words.yml                   画像の文字を読むための語（documents ocr-words --add）
    skills.json                     導入したスキルの設定（--shell など）
    local.yml                       このマシンだけの設定（Git対象外）
    README.md                       このフォルダの読み方・検索・変更のコマンドを示す案内（init が作り、利用者の変更は保つ）
    .gitignore
    .gitattributes                  改行を変換させない（* -text）
    documents/<文書ID>/             文書IDは原本のsourcesからの相対パス（例: xxx/yyy/仕様.xlsx/）
      document.yml                  原本の相対パス・ハッシュ（この文書の記録で唯一の原本ハッシュ）と、抽出結果のハッシュ
      content/*.yml                 AIが参照・編集する内容
      layout.yml                    本文要素と原本位置の対応（documents elements-read で読む）
      mappings.yml                  構造操作・構造修正と、既定と異なる原本位置への対応
      formation.json・prompt.txt    成形時の判断記録
      review.json                   現在内容のレビュー
      assets/                       原本から取り出した画像。EMF・WMF は原本にだけあり、置かない
    changes/<文書ID>/               取込・再取込候補。文書ごとに1つで、採用時に削除
    extractions/<ハッシュ>.json      原本の抽出結果（documents extraction-read で読む。原本のパス・ハッシュは持たない）。
                                    内容が同じ原本の文書・候補は1つのファイルを共有する
    registry/
      registry.json                 現在状態・ID・現在の変更理由
      records/*.json                要件・仕様・関連・受入条件
      evidence/*.json               現在項目・判断が参照する抽出入力
      archive/judgments.json        初回抽出時の除外・監査・判断
    log/
      operations-<年>-<月>.jsonl    操作ログ。文書を変更したコマンドを1行ずつ追記（documents log で読む。Git対象外）
    cache/                          出力・閲覧用文書・画像の読み取り結果など（Git対象外）
    work/                           実行状態・一時処理（Git対象外）
    view/                           documents view のページ（Git対象外）
    approvals/                      documents approve の承認（Git対象外）
    *.lock                          更新の排他に使うロック（rust-documents.lock・skills.lock・registry.lock。Git対象外）
```

ロックは OS のファイルロックで、ファイルがあることではなく、実行中のプロセスがそのファイルを開いてロックしていることで排他します。プロセスがどう終わっても（強制終了でも）OS がロックを解くので、ファイルが残っていても次のコマンドは止まりません。ファイルは消さずに残します。`.arp/.gitignore` の `/*.lock` でGitから外します。この行は `documents init` が書き、以前に作ったプロジェクトでも、ロックを取る最初の更新で追加します。以前の版でロックファイルをコミットしてしまった場合は、`git rm --cached .arp/*.lock` で管理から外します。

文書本文の正本は元のOffice等のファイルです。ARPはそのコピーを保存しません。文書IDはsourcesフォルダからの原本の相対パス（拡張子込み）で、`.arp/documents/` と `.arp/changes/` は原本のフォルダ構造をそのまま映します。フォルダ名やファイル名に識別用のハッシュは付けません。原本ハッシュは `document.yml` の中で変更検出に使います。抽出結果・`layout.yml`・本文・`mappings.yml` は原本ハッシュを持たないため（構造解釈の修正記録があればその対象の版だけを持つ）、内容を変えずに保存し直した原本を再importしても、変わるのは `document.yml` の原本ハッシュと成形記録（`formation.json`）の内容ハッシュの2行だけです。

### 原本の移動・リネーム・削除

文書IDは記録のフォルダ名だけでなく、`document.yml` と候補の `proposal.json`、本文と構造解釈のレビューが束ねるハッシュ、registryが出典を指すID（文書IDと位置のハッシュ）にも入っています。原本を動かすときは、これらをまとめて書き換えるCLIを使い、原本・記録を手で動かしません。

`documents move <移動元> <移動先> --actor <担当> --reason <理由>` は、文書1つまたはフォルダ（配下の文書すべて）を移動・リネームします。

- sourcesの中の原本を移動します。フォルダは中の文書でないファイルごと移動します。移動先に別のファイルがあれば拒否します。文書1つの移動先は、ファイル名まで含む新しい文書IDです。形式は拡張子で決まるため、拡張子を変える移動と、拡張子のない移動先は `format_changed` で拒否します（`.htm` と `.html` は互いに変えられます）。原本を先にエクスプローラーやGitで動かしていた場合は、新しいパスにある原本を使います（応答の `original` が `already_moved`）。動かした原本を先に別の文書として取り込んでいても、その文書に編集やレビューなどがなければ取り除き、移動した文書を置きます。大文字小文字だけの変更もできます。
- `.arp/documents/`・`.arp/changes/` の記録を移動し、`document.yml` の文書IDと原本パス、候補の文書IDを書き換えます。候補が採用済み文書を基にしていれば、移動後の採用済み文書を基にします。
- 本文のレビューと成形記録、構造解釈のレビューは、移動前に現在の内容に対するものだった場合に限り、移動後の同じ内容に付け替えます（応答の `reviewed`・`structure_review`）。内容は変わらないため、レビューのやり直しは不要です。構造解釈のレビューが移動前の内容に対するものでなければ `lapsed` を返します。原本も同時に編集されていた場合は、続く再取込が、変更に応じてレビューを引き継ぐか（`kept`）、やり直しを求めます（`pending`）。
- registryがあり、その根拠の入力（evidence）が移動する文書を含む場合は、その入力を新しい文書IDで取り込んだ場合と同じ内容の入力に置き換え、引用している記録の evidence を付け替えます。文書の版と引用する文字列は変わらないため承認は維持します。1つのリビジョンとして `--actor`・`--reason` を記録し、`last_change.moved_documents` に旧ID→新ID、`last_change.repointed` に付け替えた記録を残します。初回登録の判断記録（archive の judgments）が参照する入力は残します。
- 進行中のworkflow（`.arp/work/workflow/`）の入力が移動する文書を含む場合は拒否します。workflowは開始時の入力を持ち続け、完了後の確定結果は旧IDを引用するためです。先に完了させてください。続けない実行は、利用者がその実行のフォルダ（`.arp/work/workflow/<run-id>/`。Git対象外）を削除すれば移動できます。終わったworkflow（完了・`needs_decision`）と、別の版のarp4で始めたためこの実行ファイルでは続けられないworkflowが含む場合は拒否せず、応答の `workflows` に示します。`documents remove`・`documents supersede` も同じです。
- 途中の手順が失敗した場合は、原本・記録・registryを移動前の状態に戻します。
- 検索索引は次の検索が自動で更新します。
- HTMLのページを別のフォルダへ移動し、そのページが相対パスで画像を指している場合は、応答の `reimport` に示します。画像の読み先が変わるため `documents import <パス> --force` で取り込み直します。

`documents import` は、記録のない新しいパスの原本が、原本の見つからない1つの文書が取り込んだときと同じバイト列である場合、手で移動した原本とみなして取り込まず、`moved`（`from`・`to`）として返します。ファイルを直接指定したときは `original_moved` で拒否します。別文書として取り込むと移動で引き継げなくなるためです。同じ内容の新しい原本がsourcesに複数ある場合は推測せず、通常どおり取り込みます。

`documents remove <文書IDまたはフォルダ>` は文書と候補の記録を削除します。原本が残っている文書の削除は拒否し、`--delete-originals` を付けると原本も削除します。取り込み後に編集され、取り込んでいない変更を持つ原本は削除を拒否します。registryの記録が削除した文書を引用している場合は `registry_entries` に記録IDと文書を返すので、`spec registry apply` で廃止するか、別の文書を根拠にします。registryの根拠の入力は自己完結しているため、削除後も検証は通ります。


Windowsで使えない名前（末尾の `.`・空白、`CON` 等の予約名）と、既存の文書と大文字小文字だけが異なるパスは取込時に拒否します。フォルダの取り込みでは、使えない名前のファイル・フォルダとリンクを理由付きで `failed` に挙げ、他の原本は取り込みます。

パスの長さは、その clone の実際の場所で判定します。ARP自体は長さの制限なく読み書きします。制限するのは、WindowsでGit管理下にあり、Gitが長いパスを有効にしていない（`core.longpaths` が `true` でない）場合だけです。このとき、原本または記録（`.arp/documents/<文書ID>/` 以下）の絶対パスがファイル258文字・フォルダ247文字（UTF-16の単位数）を超える原本は取込と `documents move` を拒否し、シート・スライドの追加も `path_too_long` で拒否します。これはGit for Windows 2.45で測った、`git add` とチェックアウトが扱える長さです。超えたファイルは警告1行だけでコミットから漏れるか、取り出せません。Gitの管理外の `.arp/cache/` 等は判定しません。

判定は今の clone の場所によるため、より長いフォルダに clone する利用者は取り出せないことがあります。Windowsで共有するプロジェクトでは、各 clone で `git config core.longpaths true` を設定してください（Git for Windowsのインストール時に長いパスを有効にした場合は、システム設定で有効になっています）。Officeでの描画と数式の計算は書き出し候補を一時フォルダへコピーして開くため、プロジェクトの場所に左右されません。IRM・秘密度ラベルの解除は原本を `.arp/work/` にコピーしてOfficeで開くため、プロジェクトが深い場所にあると、Officeが開けるパスの長さを超えて失敗することがあります。

抽出結果と編集用YAMLは原本位置の検証と変更案の表現に用途を分けています。原本と独立した二つの正本として編集し続ける運用にはしません。
要件・仕様の解釈、除外理由、レビューは機械的に再生成できるとは限らないため、共有データとして保持します。

原本・コード・`.arp/` の共有データをGit管理します。過去版の全体コピー、原本スナップショット、独自の変更履歴配列は保存しません。現在の項目または判断が参照する抽出入力は根拠として必要なため保持します。過去状態の根拠はそのGitコミットで確認します。
ARPは自動コミットしません。`work/` の実行ログ・再開情報と `log/` の操作ログはローカルの記録で、共有すべき判断の唯一の保存先にしないでください。強制終了したコマンドの変更を次のコマンドが元に戻すための写しも `work/` に置くので、途中で止まった直後に `work/` を削除しないでください。

## 操作ログ

文書を変更したコマンドは、終了時に `.arp/log/operations-<年>-<月>.jsonl` へ1行ずつ記録されます。途中で強制終了したコマンドは、次のコマンドが記録します。誰がいつ何を実行し、どう終わったかを、あとから確かめるための記録です。

```text
arp4 documents log                 # 新しい順に一覧
arp4 documents log 設計/仕様.xlsx    # その文書、その下の文書、それを含むフォルダーを名指ししたコマンドだけ
arp4 documents log --outcome refused --outcome failed   # 拒否・失敗で終わったものだけ
arp4 documents log --session <セッション>   # 1つのセッションのコマンドだけ
arp4 documents log --since 2026-12-10      # その時刻（UTC の日付、または日時）以降だけ
arp4 documents log --since 2026-12-10 --summary   # 一覧の代わりに件数を返す
```

| 項目 | 内容 |
|---|---|
| `at` | コマンドが終了した時刻（UTC、秒まで）。`interrupted` の記録では、終了した時刻が分からないので、始めた時刻 |
| `command`・`arguments` | 実行したコマンドと、そのコマンドライン。500文字を超える引数はそこで切ります。文書の本文などを運ぶ引数の値は記録しません（下記） |
| `document` | コマンドが名指しした文書かフォルダーのID。原本のパスや `.arp/documents/<文書ID>` で名指しした場合も、文書IDで記録します。全部の文書を対象にしたコマンド（`--all`、`sources` のフォルダー全体の取り込みなど）には入らないので、IDを指定した一覧には出ません。移動した文書の移動前の記録は、移動元のIDで調べます |
| `other_documents` | ほかに名指しした文書ID。`move` の移動先、`supersede` の `--by`、`versions` に並べた残りの版、変換で拡張子が変わった後のID |
| `actor` | 実行者。`--reviewer`・`--actor`・`--approved-by` の値、なければコマンドに渡したファイルの `actor`（`documents values` と `spec registry apply` の要求、`documents edit` の手順のうち最初に書いたもの、`spec registry init` と `spec semantic finalize --registry` の目録）、`documents apply` は `export` が記録した確認者、どれもなければ環境変数 `ARP4_ACTOR`。名前を受け取るオプションのない編集（`rows`・`format` など）の実行者を残すには、`ARP4_ACTOR` を設定します |
| `session`・`session_source` | 一連の作業のコマンドをまとめて追うための ID。すべての記録に入ります。呼び出し側が環境変数 `ARP4_SESSION` を設定していればその値（`session_source` は `given`）、設定していなければ CLI が発行した ID（`issued`）です |
| `run` | `spec workflow` のコマンドが再開した実行（`--run-id`、省略時は `current`）。その実行の履歴（`spec workflow history`）と突き合わせる鍵です |
| `outcome` | `done`（成功）、`refused`（`code` のある理由で拒否し、何も書いていない）、`failed`（それ以外のエラーで終了、または `ok: false` の応答。何も書く前に終わったエラーも含む）、`interrupted`（結果を記録する前にプロセスが終わった。変更は済んでいることも、していないこともある） |
| `code`・`detail` | 拒否のコードと、失敗の説明（あるときだけ） |
| `milliseconds` | 実行にかかった時間（ミリ秒）。`interrupted` の記録にはありません |
| `schema_version`・`id` | 記録の形式の版と、記録のID |
| `version` | 実行した arp4 の版 |

- 記録するのは、初期化、取り込み、形式の変換、編集、候補の記録（`record`）、採用、レビュー、承認、構造解釈の保存（`structure-save`）、書き出し候補の作成と確認（`export` の `--out`・`--reviewer`）、書き戻し、移動、削除、候補の破棄、版の組の回答と引き継ぎ、OCRの語の追加、保護の解除、スキルの導入と更新です。`spec` のコマンドのうち、構造解釈を変えるもの（`spec structure` の init・render・region・review・edit）、workflow の実行を進めるもの（`spec workflow` の init・advance・submit・update・run・recover・retry・record-usage・compact・export）、台帳を作る・変えるもの（`spec registry` の init・apply、`spec semantic finalize --registry`）も記録します。拒否や失敗で終わった試みも残します。コマンドラインを読み取れなかったもの（`invalid_arguments`）は残しません。
- 記録はコマンドの終わりに書きます。強制終了したコマンドは、実行中に `.arp/work/` に置いた控えから、次に実行した変更のコマンドか `documents log` が `interrupted` として記録します。文書と正本台帳の途中までの変更は、次に実行したコマンドが元に戻します。変更を終えたあとに終了したコマンドの変更は残るので、やり直す前に `documents status` で文書を確かめます。`.arp/work/` を削除すると、控えもなくなります。
- 検索や読み取りだけのコマンドと `--dry-run` は記録しません。
- パスワードは標準入力から読むので、コマンドラインにもログにも残りません。
- 文書の本文、数式、返信、外部プログラムへの引数を運ぶオプション（`--text`・`--formula`・`--value1`・`--value2`・`--tooltip`・`--description`・`--json`・`--arg`・`--list`・`--prompt`・`--prompt-title`・`--error`・`--error-title`）の値は、文字数と SHA-256 の先頭（`<22 characters, sha256 …>`）に置き換えて記録します。同じ値なら同じ表記になるので、値を知っていれば照合できます。`--url` の値は、スキームとホストだけを残します。対象や実行者を名指しするオプションと `--reason` の値は、そのまま記録します。
- CLI が発行するセッションは、前のコマンドの終了から30分以内に次のコマンドが終われば引き継ぎ、それを過ぎると新しい ID にします。前の記録が呼び出し側の指定したセッション（`given`）だった場合は引き継ぎません。自動の実行など、作業の区切りを確実に分けたいときは `ARP4_SESSION` を設定してください。
- 変更された内容そのものはログに持ちません。内容の差分は Git の履歴で確かめます。ログは、その差分をコマンドと実行者に結び付けます。
- ログは Git の対象外です。`.arp/.gitignore` の `/log/` で外します。この行は `documents init` が書き、以前に作ったプロジェクトでも、次に記録を書くときに追加します。ログはコマンドを実行した作業フォルダにだけ残り、ほかの利用者の clone には届きません。
- 以前の版でコミットしたログは、`git rm -r --cached .arp/log` で管理から外します。外すまでは、コミット済みのファイルへの追記が Git の差分に出ます。
- ログを Git で共有するプロジェクトでは、`.arp/.gitignore` の `/log/` より後ろに `!/log/` の行を足します（`/log/` の行を消しても、次の記録で追加されます）。別々のブランチで増えた行を併合時に両方残すには、`.arp/.gitattributes` に `/log/*.jsonl merge=union` も足します。
- 書いている途中で終了したコマンドの記録など、読めない行があっても、ほかの記録は読めます。`documents log` は読めない行を `failed` に、ファイル（`file`）・行番号（`line`）・理由（`reason`）で示します。
- 形式は `operation-record` 契約です（`arp4 documents schema operation-record`）。

意味抽出 workflow は、これとは別に実行ごとの履歴を持ちます（`spec workflow history`）。モデルの呼び出しと、外部からの提出を記録します。操作ログの `run` が同じ実行を指すので、どのコマンドがその履歴を進めたかを突き合わせられます。

### 記録を書けなかったとき

記録の追記は3回まで試みます。それでも書けなかった場合、コマンドは次のように知らせます。

- 標準エラーに JSON を1行出します。`code` は `operation_log_not_written`、`message` は書けなかった理由、`record` は書けなかった記録そのものです。標準エラーを収集していれば、記録は失われません。
- コマンド自体が成功していた場合は、終了コード 3 で終わります。標準出力の応答は成功のままです。**変更は済んでいるので、同じコマンドをやり直さないでください。** ログの置き場所（`.arp/log`）に書き込めるようにしてから、作業を続けます。
- コマンド自体が拒否・失敗で終わった場合も、標準エラーに同じ JSON を出します。終了コードは 2 のままです。

### 監視につなぐ

異常を見つける仕組みは ARP の外に置きます。接続点は次の4つです。

| 接続点 | 得られるもの | 使い方 |
|---|---|---|
| ファイル `.arp/log/operations-<年>-<月>.jsonl` | 1行が1つの JSON。追記だけされ、行の形式は `operation-record` 契約で固定 | ログ収集の仕組みでそのまま追う |
| `arp4 documents log --since <時刻> --summary` | その時刻以降の記録の件数。結果別（`outcomes`）、拒否の理由別（`refusals`）、実行者別（`actors`）、実行者のない件数（`without_actor`）、セッション数（`sessions`）。読めない行があれば `failed` | 定期的に実行し、前回の実行時刻を `--since` に渡して、しきい値と比べる |
| `arp4 documents log --outcome refused --outcome failed` | 拒否と失敗の記録そのもの | 件数が増えたときに、どのコマンドがなぜ止まったかを読む |
| 終了コード 3 と標準エラーの `operation_log_not_written` | 記録を書けなかったこと、書けなかった記録 | コマンドを呼ぶ側で終了コードを見る。標準エラーを収集する |

見る値の例です。

- `refusals` の `approval_required`：承認のない書き戻しの試み。
- `refusals` の同じ理由が続けて増える：Agent が同じ拒否を繰り返している。
- `without_actor`：実行者を名乗らない変更。
- `outcomes` の `failed`：エラーで終わったコマンド。
- `outcomes` の `interrupted`：強制終了したコマンド。`--since` は始めた時刻と比べるので、前回の確認より前に始めたものは入りません。`--outcome interrupted` ですべてを読めます。

何を異常とみなすかの判定（しきい値）は ARP では行いません。

## 設定とパス

```yaml
schema_version: '1'
sources: docs
agent_read_format: toon
```

`arp4 documents init` が `.arp/config.yml` と内部の `.gitignore` を作成します。原本の配置は `documents init --sources specifications` のように変更できます。原本の置き場所はプロジェクトのルートの下のフォルダで、ルート自体は指定できません。初期化で既存の原本、AGENTS.md、エディタ設定は変更しません。

作成する `config.yml` には、変更できる設定をすべて既定値で書き出します。内容は契約 `project-config` の `default` から組み立てるので、契約に設定を追加すると初期の `config.yml` にも現れます。既存の `config.yml` は書き換えません。書かれていない設定は既定値で動作します。

<!-- generated:initial-config:start -->

```yaml
# documents init が作成する .arp/config.yml
agent_read_format: toon
apply_approval: reviewer
assets:
  max_aspect_ratio: 20
  max_picture_mib: 256
binary_originals: skip
exclude: []
external_references: refuse
max_text_original_mib: 128
ocr_engine: auto
picture_folders: []
protected_originals: skip
schema_version: "1"
sources: docs
```

<!-- generated:initial-config:end -->

各設定に書ける値と既定値は次のとおりです。働きは以下の各段落を、`ocr_engine` は [構造解釈](document-structure.md) を参照してください。設定の説明の全文は [文書保存形式の契約](../reference/document-contracts.md) の `project-config` にあります。

<!-- generated:settings:start -->

| 設定 | 値 | 既定値 |
| --- | --- | --- |
| `agent_read_format` | `toon`・`json` | `toon` |
| `apply_approval` | `reviewer`・`person` | `reviewer` |
| `assets.max_aspect_ratio` | 1 以上の数値、または `null` | `20` |
| `assets.max_picture_mib` | 1〜512 の数値 | `256` |
| `binary_originals` | `skip`・`convert` | `skip` |
| `exclude` | 文字列のリスト | `[]` |
| `external_references` | `refuse`・`allow` | `refuse` |
| `max_text_original_mib` | 1〜512 の数値 | `128` |
| `ocr_engine` | `auto`・`windows`・`ppocr` | `auto` |
| `picture_folders` | 文字列のリスト | `[]` |
| `protected_originals` | `skip`・`unprotect` | `skip` |
| `schema_version` | `"1"` |  |
| `sources` | 文字列 | `documents init` の `--sources` |

<!-- generated:settings:end -->

原本へ書き戻す前に人の承認を求めるかどうかは `apply_approval` で決めます。既定の `reviewer` では、`documents apply` に確認者・理由・レイアウト確認済みを指定すれば書き戻せます。Agentがレビューから書き戻しまで続けて行えます。`person` にすると、書き戻しの前に利用者の承認が必要になります。利用者が自分の端末で `arp4 documents approve <文書ID> --approved-by <名前>` を実行し、表示に従って文書IDを入力します。このコマンドは端末のないプロセスからは拒否されるので、Agentは利用者に実行を依頼して待ちます。承認はその時点の内容に対するもので、承認後に編集すると無効になり、書き戻しに使うと消えます。承認の記録は `.arp/approvals/` に置き、Gitでは管理しません（承認コマンドの実行は操作ログに残ります）。利用者が判断して設定し、Agentには書き換えさせません。

```yaml
# .arp/config.yml
# 既定は reviewer
apply_approval: person
```

文書の外へ届く編集の扱いは `external_references` で決めます。既定の `refuse` では、別のブックを読む数式、DDEのリンク、関数 `WEBSERVICE`・`IMAGE`・`RTD`・`HYPERLINK`・`CALL`・`REGISTER.ID`、セルからURLへのリンクを書く編集を、保存前に拒否します。開いた人のマシンから情報が送られる経路になるためです。原本に元からある数式とリンクはそのまま残り、行の移動にも付いていきます。`allow` にすると、これらを書けます。利用者が判断して設定し、Agentには書き換えさせません。

```yaml
# .arp/config.yml
# 既定は refuse
external_references: allow
```

HTMLのページが相対パスで指す画像ファイルは、取り込み元フォルダ（sources）の中にあるものだけを読みます。画像を別のフォルダに置くときは、そのフォルダを `picture_folders` に書きます。プロジェクト内のフォルダは `.arp/config.yml` に、プロジェクトの外のフォルダ（共有ドライブなど）はGit管理外の `.arp/local.yml` に書きます。`local.yml` はそのマシンだけの設定で、絶対パスや `../` も書けます。存在しないフォルダは無視するので、ほかのマシンではその画像がassetsに入りません。

```yaml
# .arp/config.yml
picture_folders:
- shared/images
```

```yaml
# .arp/local.yml（Git管理外）
picture_folders:
- D:/share/manual-images
```

sourcesの中で文書として扱わないファイル・フォルダは、`exclude` に正規表現（Rustの `regex` の構文）で書きます。各パターンはsourcesからの相対パス（区切りは `/`）のどこかに一致すれば除外します。フォルダはパスの末尾に `/` を付けて照合し、一致したフォルダは配下ごと除外します。大文字小文字を区別しないときは `(?i)` を付けます。

```yaml
# .arp/config.yml
exclude:
# どの階層の「旧版」フォルダも
- '(^|/)旧版/'
# sources直下の draft フォルダだけ
- '^draft/$'
# 拡張子
- '(?i)\.bak\.docx$'
# 名前が「メモ」で始まるファイル
- '(^|/)メモ[^/]*$'
```

フォルダの取り込みは除外した原本を飛ばし、`skipped` にも挙げません。除外したファイル・フォルダを `documents import` に直接指定したとき、および `documents move` の移動先が除外に該当するときは、一致したパターンを示して拒否します。設定より前に取り込んだ文書が除外に該当する場合、フォルダの取り込みはそれらを `excluded` に挙げます。`documents remove <文書ID>` で記録を削除でき、原本はそのまま残ります（応答の `kept_originals`）。YAMLでは `\` をそのまま書けるよう、パターンを単引用符で囲みます。

### 同じ文書の版違い

sourcesには、同じ文書の版違いが並ぶことがあります（`基本設計書v1.0.xlsx` と `基本設計書v1.1.xlsx`、`旧版/基本設計書.xlsx` と `基本設計書.xlsx`）。両方を取り込むと、検索に新旧の同じ記述が並び、旧版を読んだり編集したりする原因になります。場所や名前の規則で旧版を決められる場合は `exclude` を使い、個別に決める場合は次の手順を使います。

取り込みは版違いの候補を挙げますが、どれが現行かは決めません。名前の版や日付が新しくても、承認済みの版が古いほうであったり、派生した別の文書であったりするためです。

- `documents import` の応答の `version_candidates`（フォルダでは範囲内の全候補、ファイルではその原本を含む組）と `arp4 documents versions [フォルダ]` が、候補の組を返します。組にするのは、形式が同じで、パスの違いが版の表記だけの原本です。版の表記は、`v1.1`・`ver2`・`rev.B`・`1.2`（区切りに挟まれた小数点つきの数）・`第2版`・`第2稿`・`初版`・`初稿`・`最新`・`最終`・`確定`・`修正`・`訂正`・`暫定`・`改訂`・`改定`・`旧`・`新`・`仮`・`案`・`ドラフト`・`コピー`・`バックアップ`・`(1)`・`final`・`fix`・`draft`・`old`・`new`・`latest`・`bak`・`backup`・`copy`・日付（`20240401`、`2024-04-01`、`2024年4月1日`）と、名前全体が版の表記であるフォルダ（`旧版`・`old`・`v1.0`・`20240401`）および `archive`・`archives`・`history`・`過去`・`過去分`・`過去版`・`履歴`・`アーカイブ`・`保管` のフォルダです。全角・半角と大文字・小文字は区別しません。`資料1` と `資料2` のような番号や、`最終報告書`・`旧システム移行計画` のような題名の一部は版の表記として扱いません。
- 各組は `documents`（文書ID、見つけた表記 `markers`、取り込み済みか `imported`）と `basis` を持ちます。`basis` は、違いが日付だけなら `date`、それ以外は `version` です。日付だけが違う名前は連番の別文書（議事録、月報）にも使われるので、取り込み済みの文書の本文が半分以上違う組は候補にしません。取り込み済みの文書が2つ以上あれば `similarity`（隣り合う2文書が共通して持つ本文の行の割合の最小値、0〜1）も返します。
- 版の間で何が変わったかは `arp4 documents compare <旧版> <新版>` で調べます。名前が似ていない原本も、取り込んでいない原本も比べられます（[2つの原本の比較](documents.md#2つの原本の比較)）。同じ版から別々に編集した2つは、`--base <もとの版>` を付けて比べます。版が3つ以上あるときは、`arp4 documents versions --order <最も古い版>... <最新版>`（枝を合わせた版は `--made <版> --from <もとの版>...`）でもとの版を記録し、`arp4 documents history <版>` でまとめて調べます（[版をまたぐ変更履歴](documents.md#版をまたぐ変更履歴)）。
- 現行版を決めたら `arp4 documents supersede <旧版> --by <現行版>`（文書IDまたはパス）で記録します。旧版の原本はそのまま残ります。以後、旧版は `exclude` に一致する原本と同じ扱いです。フォルダの取り込みは飛ばして `skipped` にも挙げず、直接の取り込みと、その場所への `documents move` は拒否します。3つ以上の版があるときは、旧版ごとに現行版を指定します。
- 旧版の採用済み文書が、取り込み直しでは戻らない作業を持つ場合は、その文書を現行版の文書にします。作業とは、記録した構造解釈（`structure`）、現在の内容へのレビュー（`review`）、担当による成形（`formation`）、registryからの引用（`registry`）で、応答の `carried` が該当するものを挙げます。旧版の原本に書き戻していない編集は、行やセルが違う現行版へは引き継げません。編集が残っている間は `edits_not_written` で拒否し、何も変えません。書き戻してから指定し直すか、`--discard` で捨てます。旧版の `.arp/documents/<文書ID>/assets` に、どの操作も使っていないファイルを置いてあるときも拒否します。別の場所へ移してから指定し直します。
  - 記録は現行版の文書IDへ移り、registryの引用も現行版を指します（引用があるときは `--actor` と `--reason` が必要で、registryの改訂に記録します）。
  - 現行版の原本は、その文書の候補として取り込みます。採用済みの内容は旧版のままなので、`documents diff <現行版> --proposal` が版の間の変更を示します。確認してadoptします（候補を編集しなければrecordは不要）。
  - 構造解釈は、2つの版の行・列を値で照合して引き継ぎます（応答の `structure`。照合の方法と引き継ぐ内容は[構造解釈の手引き](document-structure.md)）。Excelでは行・列の識別IDも同じ照合で引き継ぎ、応答の `alignment` が `aligned` になります。シートの名前や並びが違う場合は照合できないので `not_aligned` と理由を返し、識別IDは位置から付け直し、構造解釈の修正記録はセル番地で照合します。
  - 現行版が先に取り込まれていた場合、作業を持たないその記録は旧版の記録に置き換わります。現行版も作業（書き戻していない編集を含む）を持つとき、旧版に未採用の候補があるとき、2つの版の形式が違うときは拒否し、何も変えません。
- 旧版の採用済み文書が作業を持たず、候補も取り込んだままなら、文書と候補を削除します。`--discard` を付けると、作業や編集を持つ文書も削除します（registryがその文書を引用していれば `registry_entries` に挙げます）。どちらの場合も、現行版の文書はその編集を含めてそのまま残ります。
- 取り消すときは `arp4 documents supersede <旧版> --restore` です。その原本は次の取り込みの対象に戻ります。
- 候補が別々の文書だった場合は `arp4 documents versions --separate <文書ID>...` で記録します。記録した原本は候補に挙がらなくなります。

記録は `.arp/versions.yml` に置き、Gitで管理します（形式は `arp4 documents schema versions`）。`documents move` でフォルダや文書を移すと、記録の文書IDも追随します。現行版の文書を `documents remove` で削除すると、その版が置き換えていた旧版を応答の `still_superseded` に挙げます。旧版は外れたままなので、取り込み直すものは `--restore` します。`documents versions` の `superseded` は、原本がなくなった旧版に `missing`、現行版の原本がなくなったものに `by_missing` を付けます。

版の表記は名前だけで判定し、原本の更新日時やファイルの中の版数は読みません。

開くのに保護の解除が要る原本（パスワード・IRM・秘密度ラベルで暗号化されたOffice文書、パスワードが要るPDF、暗号化した本体を案内ページで包んだPDF）の扱いは `protected_originals` で決めます。既定の `skip` では、importはこれらを取り込まず原本も変えません（フォルダの取り込みでは `skipped` に `protection` 付きで挙げます）。`documents protected` で一覧し、利用者が承認した原本だけ `documents unprotect --approved-by <承認者>` で暗号化を解除してから取り込みます。`unprotect` にすると、importがOffice文書の暗号化を解除し、原本を暗号化なしで上書きしてから取り込みます。PDFの暗号化はどちらでも解除しません。暗号化された版は残らないため、利用者が判断して設定し、Agentには書き換えさせません。

```yaml
# .arp/config.yml
# 既定は skip
protected_originals: unprotect
```

バイナリ形式のOffice文書（`.xls` / `.xlsb` / `.xlt` / `.doc` / `.dot` / `.ppt` / `.pot` / `.pps`）の扱いは `binary_originals` で決めます。既定の `skip` では、importはこれらを取り込まず原本も変えません（フォルダの取り込みでは `skipped` に挙げ、直接指定するとエラーにします）。利用者が承認した原本だけ `documents convert --approved-by <承認者>` でOpen XML形式に変換してから取り込みます。`convert` にすると、importがデスクトップ版Office（Windows）で同じ変換を行ってから取り込みます。変換後のファイルは同じ名前で拡張子だけが変わり（マクロを含むファイルは `.xlsm` / `.docm` / `.pptm`）、元のバイナリ形式のファイルは残りません。変換後のファイルがIRM・秘密度ラベルで暗号化される環境では、`protected_originals: unprotect` も設定した場合だけ保護を解除して取り込み、それ以外は変換をエラーにします。利用者が判断して設定し、Agentには書き換えさせません。

```yaml
# .arp/config.yml
# 既定は skip
binary_originals: convert
```

変換に失敗した原本は元のまま残り、エラー（フォルダでは `failed`）の `stage` に失敗した段階が入ります。`check` は、Officeは保存を終えたのに、保存されたファイルがOpen XMLでなかったことを示します。原本のIRM・秘密度ラベルが引き継がれた場合や、保存時に自動で暗号化する設定・ソフトがある環境で起きます。利用者が保護の解除も承認した原本は、`documents convert` に `--unprotect` を付けてやり直します。解除できない場合（`stage: unprotect`）や、パスワード・保存時に暗号化するソフトが原因の場合は、外す権限のある人がOfficeから保護なしのOpen XML形式で保存し、それを取り込みます。

PDFのページが描く画像と図のうち、長辺が短辺の20倍を超えるものは、罫線や帯などの飾りとみなして `assets/` に保存しません（保存しなかったページと件数は抽出の注意事項に記録します）。倍率は `assets.max_aspect_ratio` で変えられ、`null` にすると縦横比では除外しません。設定を変えても原本が変わらない文書は再取込されないので、`documents import --force` で取り込み直します。

```yaml
# .arp/config.yml
assets:
  # 長辺と短辺の比。既定は 20。null で除外しない
  max_aspect_ratio: 40
```

HTMLのページが表示する画像（相対パスで指すファイルとdata URL）とWord文書の画像は、既定で256 MiBまで `assets/` に保存します。これを超える画像は保存も文字の読み取りもせず、抽出の注意事項に挙げます。文書の本文とリンクはそのまま取り込みます。上限は `assets.max_picture_mib`（MiB単位の整数、1〜512）で変えられ、上げたあとは `documents import --force` で取り込み直します。PowerPointとExcelの画像は図形が参照するため、この設定の対象外です。

```yaml
# .arp/config.yml
assets:
  # 画像1件のMiB。既定は 256。最大 512
  max_picture_mib: 64
```

テキスト系の原本（`.txt` / `.md` / `.csv` / `.tsv` / `.html` / `.htm`）は、既定で128 MiBまで取り込みます。これを超える原本は取り込まず、フォルダの取り込みでは `failed` にサイズと上限を挙げます。上限は `max_text_original_mib`（MiB単位の整数、1〜512）で変えられます。`documents convert` も、UTF-8にした結果がこの上限を超える原本は変換せず、原本を変えません。上限を上げるほど、大きなページの取り込みにメモリと時間がかかります。目安として、リンクを含む段落が続く100 MiBのHTMLで、取り込みに約35秒、メモリが約1.5 GB、`.arp/documents/` の記録が約330 MiB（いずれも2026-12-07時点）で、どれもおおむね原本の大きさに比例します。取り込み済みの文書の閲覧・編集・書き出しは、あとから上限を下げても続けられます。上げたあとは、取り込めなかった原本をもう一度 `documents import` します。

```yaml
# .arp/config.yml
# 原本1件のMiB。既定は 128。最大 512
max_text_original_mib: 256
```

画像の文字の読み取りで使うプロジェクトの語は `.arp/ocr-words.yml` に登録します。形の似た字の取り違えを語で見分けるための一覧で、書き方と候補の出し方は [構造解釈のガイド](document-structure.md) の「文字を読むエンジンの使い分け」にあります。

読む範囲を広げると、そのフォルダの画像が取込時に `.arp/documents/` へ写され、Gitで共有されます。利用者が判断して設定し、Agentには書き換えさせません。設定を変えても原本が変わらない文書は再取込されないので、`documents import --force` で取り込み直します。`.arp/.gitignore` の `/local.yml` は `documents init` が書き、以前に作ったプロジェクトでも `local.yml` を初めて読むときに追加します。

ARPは原本と `.arp/` の記録をバイト列のハッシュで照合します。Gitが改行を変換すると、コミットやcloneの時点で原本のCRLFがLFに変わる、または記録ファイルがCRLFになり、原本の変更や記録の不整合として検出されます。Windowsの既定の `core.autocrlf=true` や、リポジトリの `* text=auto eol=lf` が該当します。このため `documents init` はsourcesフォルダと `.arp/` の `.gitattributes` に `* -text` を追記します。下位フォルダの `.gitattributes` はリポジトリルートの指定より優先されるため、コード等の改行設定は変わりません。既存の `.gitattributes` の内容は残し、行が無い場合だけ追記します。削除しないでください。

設定と保存済み原本参照はリポジトリルートからの相対パスです。絶対パスや `../` による外部の参照は設定に保存しません（マシンごとの `.arp/local.yml` は例外で、Gitで共有しません）。リポジトリを移動しても内部の参照が成立します。CLIに直接指定する実行ファイル等には絶対パスも使えます。

`documents`・`spec workflow`・`spec registry`・`spec semantic` の `--root` はリポジトリルートです。省略時は `.arp/config.yml` を親へ探索し、Gitルート（worktreeの `.git` ファイルも含む）を越えません。`spec structure` の `--root` は省略時に現在のフォルダで、親へは探索しません。`arp4 upgrade` も省略時は `.arp/config.yml` を親へ探索し、プロジェクトの下のどのフォルダからでもプロジェクト全体をそろえます。見つからなければ現在のフォルダのスキルを対象にし、そこにもスキルがなければ、プロジェクトがないことを伝えて終わります。`skills install` は新しく導入する先を決めるコマンドなので、省略時は現在のフォルダで、親へは探索しません。
importの相対パスはリポジトリ基準で、そこに存在しない場合は設定のsourcesを基準に探します。原本はsourcesの中に置きます。sourcesの外のファイルは取り込めません。prompt・outやspecの入力引数は起動位置が基準です。管理対象のパスはリンクや外部への脱出を拒否します。

workflowの作業先は `.arp/work/workflow/<run-id>/`、既定IDはcurrentです。出力は `.arp/cache/output/` に固定します。別worktreeとは作業状態を共有しません。

## 原本への変更反映

1. importで原本を抽出し、`.arp/changes/<文書ID>/` の候補のYAMLと対応表を確認・編集します。
2. adopt（候補を編集した場合はrecordしてからadopt）の後は `.arp/documents/<文書ID>/` を使用します。採用した候補は削除します。採用時点では未レビューで、確認後にreviewを記録します。
3. 現在データをGitへコミットし、以後の文書差分は `documents diff <ID>` でHEADと比較します。候補のdiffは現在データとの比較です。
4. `documents export <ID>` で反映計画を確認します。`--reviewer <担当> --out <出力>` でレビューを記録して出力し、描画された画像（または出力）を開いてレイアウトを確認したら、`documents apply <ID> --reviewer <担当> --reason <確認した範囲・結果> --layout-reviewed` で原本へ反映します。
5. `documents apply <ID>` で確認した候補を元ファイルへ反映し（未確認なら拒否）、再抽出した内容をそのまま採用します（`state` は `adopted`。record・adoptは不要）。採用できなかったときは候補を残し、理由を応答の `adoption` に示すので、解決してから `documents adopt` を実行します。出力が原本と同じなら原本を書き換えず候補も作らず、`unchanged` を返します。再抽出した内容は、レビューを引き継げた場合（`review: "kept"`）を除いて未レビューです。

原本ハッシュが変わっていたら古い対応で書き戻しません。未対応・曖昧な対応は未反映として扱います。原本を変えずに出力する場合は `export --out <repo>/.arp/cache/export/<新規名>` を使います。
要件・仕様の現在版は `spec registry apply --change <JSON>` で更新し、Gitへコミットします。生成した閲覧文書は `spec registry render` で `.arp/cache/registry/` に出力します。

## 契約の版

製品は `1.0.0-alpha.1` です。各保存形式の版は契約の `schema_version` が正本で、本文（`content`）は11、`layout.yml`（`document-layout`）は14、抽出結果（`extraction`）は8、構造解釈の修正記録は2、レビュー（`review`）は2、ほかの保存形式・入力・モデル・workflow状態・Agent向け契約は1です。一覧は [文書保存形式の契約](../reference/document-contracts.md) を参照してください。共有設定は `.arp/config.yml` を使用します。semantic finalizeの直接採用は `--registry --project <名称>` を使い、実行ディレクトリから探索したプロジェクトの `.arp/registry/` に保存します。

## 対応範囲

Office/PDFの変換・書き戻しの形式上の制約は [文書操作と対応範囲](documents.md) を参照してください。テキスト・Markdown・CSV・TSVは原本を直接編集して再取込します。共通処理用の確認用YAMLは派生データであり、本文の編集や書き戻しには使いません。[文書操作](documents.md)を参照してください。
registryの変更からOfficeへの変更案を自動生成する機能、コード・テストとの自動対応は含みません。文書YAMLで対応変更を作り、review・applyで反映します。
