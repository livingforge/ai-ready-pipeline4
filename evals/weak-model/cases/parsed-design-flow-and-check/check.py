from datetime import datetime
from pathlib import Path

from form import drawings_kept, kept, like_row
from workbook import cells, only_changed

DOCUMENT = "機能設計書_受注登録.xlsx"
FIXTURE = Path(__file__).parent.parent / "design-check-row-writeback" / DOCUMENT
DESIGN, HISTORY = "処理設計", "改訂履歴"
# The check table's last record is row 34 and the message table's row 42; one record goes
# below each, so the new check is row 35 and the new message row 44 (42 moved to 43).
# Version 1.3 goes below 1.2 (row 4).
EXPECTED = {
    DESIGN: {"A35": 6, "C35": "単価", "K35": "0以上。省略時は商品マスタの標準単価", "AB35": "E006",
             "A44": "E006", "E44": "エラー", "H44": "単価は0以上で入力してください。",
             "AG2": datetime(2026, 12, 12)},
    HISTORY: {"A5": "1.3", "D5": datetime(2026, 12, 12), "I5": "在庫引当の保留出力と単価チェックを追加",
              "AG5": "山田"},
}
INSERTED = {DESIGN: [(34, 1), (42, 1)], HISTORY: [(4, 1)]}
TEXTS = {
    "フロー_在庫引当": "在庫引当・保留出力",
    "吹き出し_在庫引当": "在庫不足の明細は保留ファイルへ出力する。部分引当はしない。",
}


def check(run):
    failures = only_changed(run, DOCUMENT)
    if failures:
        return failures
    original = run.project / "docs" / DOCUMENT
    book = cells(original)
    for sheet, values in EXPECTED.items():
        for coordinate, value in values.items():
            found = book[sheet].get(coordinate)
            # A date typed as text reads the same but is no longer a date like the others.
            if found != value:
                failures.append(f"{sheet}!{coordinate}: expected {value!r}, found {found!r}")
    # The last record of each table had the table's thick bottom edge; it now belongs to
    # the new last record, and the former last record looks like the records above it.
    restyled = {(DESIGN, 34), (DESIGN, 42), (HISTORY, 4)}
    failures += kept(FIXTURE, original, inserted=INSERTED, changed={(DESIGN, "AG2")}, restyled=restyled)
    for sheet, new_row, model_row in (
        (DESIGN, 34, 33), (DESIGN, 35, 34), (DESIGN, 43, 41), (DESIGN, 44, 42),
        (HISTORY, 4, 3), (HISTORY, 5, 4),
    ):
        failures += like_row(FIXTURE, original, sheet, new_row, model_row)
    # The flowchart is above the tables: its step and callout change text only. The callout
    # beside the check table stays beside its rows; the screen picture moves down two rows.
    failures += drawings_kept(FIXTURE, original, DESIGN, inserted=INSERTED[DESIGN], changed_text=TEXTS)
    return failures + run.document_problems(DOCUMENT)
