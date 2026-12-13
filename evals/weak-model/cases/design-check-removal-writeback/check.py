from datetime import datetime
from pathlib import Path

from form import drawings_kept, kept, like_row
from workbook import cells, only_changed

FIXTURE = Path(__file__).parent.parent / "design-check-row-writeback/機能設計書_受注登録.xlsx"
NAME = "機能設計書_受注登録.xlsx"
DESIGN, HISTORY = "処理設計", "改訂履歴"
# 納期 (row 32) and E003 (row 40) go; the checks below 納期 move up one row and the
# messages below E003 two rows. Version 1.3 goes below 1.2 (row 4) in the history.
DELETED = {DESIGN: [(32, 1), (40, 1)]}
INSERTED = {HISTORY: [(4, 1)]}
EXPECTED = {
    DESIGN: {"A32": 3, "C32": "商品コード", "AB32": "E004",
             "A33": 4, "C33": "数量", "K33": "1以上999,999以下の整数", "AB33": "E005",
             "A38": "E002", "A39": "E004", "A40": "E005", "H40": "数量は1～999,999で入力してください。",
             "A42": "■画面イメージ", "AG2": datetime(2026, 12, 12)},
    HISTORY: {"A5": "1.3", "D5": datetime(2026, 12, 12), "I5": "納期チェックを廃止、数量の上限を変更", "AG5": "山田"},
}
# Original coordinates of the cells whose value the request changes.
CHANGED = {(DESIGN, "A33"), (DESIGN, "A34"), (DESIGN, "K34"), (DESIGN, "H42"), (DESIGN, "AG2")}


def check(run):
    failures = only_changed(run, NAME)
    if failures and f"docs/{NAME} was not changed" in failures:
        return failures
    original = run.project / "docs" / NAME
    book = cells(original)
    for sheet, values in EXPECTED.items():
        for coordinate, value in values.items():
            found = book[sheet].get(coordinate)
            if found != value:
                failures.append(f"{sheet}!{coordinate}: expected {value!r}, found {found!r}")
    if any("納期" in str(book[DESIGN].get(f"C{row}", "")) for row in range(30, 34)):
        failures.append(f"{DESIGN}: the 納期 check is still in the check table")
    # The last version had the table's bottom edge; it now belongs to the new last version.
    failures += kept(FIXTURE, original, inserted=INSERTED, deleted=DELETED, changed=CHANGED,
                     restyled={(HISTORY, 4)})
    failures += like_row(FIXTURE, original, HISTORY, 4, 3)
    failures += like_row(FIXTURE, original, HISTORY, 5, 4)
    # The flowchart stays; the callout about 納期 goes; the screen picture moves up two rows.
    failures += drawings_kept(FIXTURE, original, DESIGN, deleted=DELETED[DESIGN], removed={"吹き出し_改訂"})
    return failures + run.document_problems(NAME)
