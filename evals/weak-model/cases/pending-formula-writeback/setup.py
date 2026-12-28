"""A row inserted above 保持する商品 and not written back: its cells are one row lower than in the original."""


def setup(run):
    values = run.project / "added.yml"
    values.write_text(
        '- {商品: 部品A, 数量: 10, 単価: 120, 承認: FALSE, 金額: {formula: "=B3*C3"}, 備考: 追加}\n',
        encoding="utf-8", newline="\n")
    run.arp4("documents", "rows", "insert", "order.xlsx", "--sheet", "受注", "--after", "2",
             "--values", "added.yml", "--reason", "部品Aの追加")
    values.unlink()
