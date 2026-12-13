from pathlib import Path

from form import drawings_kept, kept

FIXTURE = Path(__file__).parent.parent / "design-check-row-writeback/機能設計書_受注登録.xlsx"
TEXTS = {
    "フロー_在庫引当": "在庫引当・保留出力",
    "吹き出し_在庫引当": "在庫不足の明細は保留ファイルへ出力する。部分引当はしない。",
}


def check(run):
    original = run.project / "docs/機能設計書_受注登録.xlsx"
    if "docs/機能設計書_受注登録.xlsx" not in run.changed_files():
        return ["docs/機能設計書_受注登録.xlsx was not changed"]
    failures = drawings_kept(FIXTURE, original, "処理設計", changed_text=TEXTS)
    failures += kept(FIXTURE, original)
    return failures + run.document_problems("機能設計書_受注登録.xlsx")
