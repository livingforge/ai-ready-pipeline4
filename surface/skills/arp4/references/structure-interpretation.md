# 構造解釈の整理と独立レビュー

原本の表・本文・図・画像をまとめて確認し、読み取りの誤り（表と本文の区分、複数図形の関係、画像OCR）を直して構造解釈を整える進め方。文書の値や書式を直す依頼、要件・仕様の抽出は別の作業とする。構造解釈が必要かどうかと、原本が変わったときの引継ぎは [構造解釈の要否と引継ぎ](structure.md)。

親Agentは準備・割当・保存を行い、原本との照合は担当へ委任する。操作の詳細と契約は利用環境の `arp4 spec structure --help`、`arp4 documents structure-read --help` から取得する。

## 担当のカスタムAgent

照合は、構造解釈の作成担当 `arp4-structure-worker` と独立レビュー担当 `arp4-structure-reviewer` が行う。この2つは既定では導入されない。ホストの一覧になければ、利用者の了承を得て `arp4 skills install --root <project> --agent <対応先> --custom-agents structure` で導入し、ホストの再読込手順を確認する（`<対応先>` の選択肢は `arp4 skills install --help`）。

## 進め方

1. 対象文書と作業ルートを確定し、採用済み文書は `documents structure-read <文書ID>`（文書全体を書く。`--sheet` はない。`--out` も付けない: 作業ビューは `.arp/work/structure/<文書ID>.yml` に書かれ、応答の `structure` がそのパスで、これが以下の `<整理YAML>`。保存に成功すると削除される。原本フォルダやプロジェクトのルートには置かない）、単独の抽出結果は `spec structure init --extraction <抽出JSON> --out <整理YAML>` で作業ビューを用意する。応答で原本・抽出結果の版と既存の解釈・レビュー状態を確認する。`documents structure-read` の応答の `delegate` が、担当の名前（`worker`・`reviewer`）、担当へ渡す抽出JSONのパス（`extraction`）、担当が導入されているホスト（`installed`）を示す。`delegate.missing` があれば担当はどのホストにも導入されていないので、ここで止まり、読み取りは未確認であると利用者に伝えて導入の了承を求める。親が自分で整理YAMLや抽出結果を読んで「正しく読めている」と答えない（抽出結果どうしの見比べは原本との照合にならない）。
2. `arp4-structure-worker` に構造解釈の作成・修正を担当させる。渡すのは使う実行ファイルのパス、作業ルート、抽出JSONと整理YAMLのパス、担当固有のactor、OCRの精度確認を行うかどうか、利用者が用意した原本由来PNGがあればそのパス。親は `spec structure read` の出力や画像を先読みせず、資料の要約も作らない。担当は `spec structure check` まで行い、未確認箇所と判断理由を返す。
3. 作成に参加していない `arp4-structure-reviewer` に、同じ実行ファイル・パスと別のactorを渡して原本・画像と整理結果の照合を担当させる。指摘があれば作成担当へ戻し、修正後に再びレビューへ渡す。acceptedの記録はレビュー担当が行う。
4. 採用済み文書または候補への反映が依頼範囲に含まれる場合、レビュー済みビューを `documents structure-save` で保存する。本文の要素分割と位置対応も更新される。本文の値は保持される。未適用の行列操作がある場合は先に適用する。後続の意味抽出が必要なら、その後に `spec capture` を実行する。構造変更後は以前のcaptureや進行中workflowへ自動反映されないため、再captureして更新する。

担当が未確認として返した箇所は、文書・シート・セルまたはvisual IDと理由を添えて利用者へ報告する。CLIの `check` 成功とレビューのacceptedは、実際に確認した範囲についての記録であり、未確認箇所の正しさを保証しない。

## 担当を起動できない環境

ホストに委任の機能がなければ、導入した [作成担当の定義]({{agent:arp4-structure-worker}}) を読み、その手順と基準に従って親が作成・修正を行う。作成者自身の点検を独立レビューとして記録しない。レビューは [レビュー担当の定義]({{agent:arp4-structure-reviewer}}) に従う独立した担当セッションへ引き継ぐ。
