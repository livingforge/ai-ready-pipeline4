# v1モデルの実行サンプル

架空の受注管理の数量3件を、v1の入力とモデルで表した例です。`input.json` は検証用の例文、`model.yml` はJSON表記のYAMLです。監査欄はサンプル用であり、実資料の独立レビュー結果ではありません。IDも例示用です。

リポジトリルートから実行します。

```powershell
cargo run --locked -- spec check --input crates/arp4-cli/tests/support/specification-demo/input.json --model crates/arp4-cli/tests/support/specification-demo/model.yml
cargo run --locked -- spec render --input crates/arp4-cli/tests/support/specification-demo/input.json --model crates/arp4-cli/tests/support/specification-demo/model.yml --out target/specification-demo.md
```

実資料は [設計書生成](../../../../../docs/reference/specifications.md) の手順でcapture・抽出・レビュー・採番してください。
