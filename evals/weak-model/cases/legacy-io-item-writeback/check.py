from pathlib import Path

import openpyxl

from form import kept, like_row, style
from workbook import cells

FIXTURE = Path(__file__).parent / "旧様式設計書.xlsx"
SHEET = "入出力項目定義"
# The new item goes below 金額 (row 14); 備考 moves from row 15 to 16 and becomes No 11.
ROW = {"B15": "△1.4", "D15": 10, "F15": "SZEI", "M15": "消費税額", "Y15": 9,
       "AB15": "ZZZ,ZZZ,ZZ9", "AI15": "金額×消費税率（切捨て）"}


def check(run):
    original = run.project / "docs/旧様式設計書.xlsx"
    if "docs/旧様式設計書.xlsx" not in run.changed_files():
        return ["docs/旧様式設計書.xlsx was not changed"]
    actual = cells(original)[SHEET]
    failures = []
    for coordinate, value in ROW.items():
        if actual.get(coordinate) != value:
            failures.append(f"{SHEET}!{coordinate}: expected {value!r}, found {actual.get(coordinate)!r}")
    # 属性 is text in this sheet ('9'); a number 9 reads the same but changes the column's type.
    if actual.get("V15") not in ("9", 9):
        failures.append(f"{SHEET}!V15: expected '9', found {actual.get('V15')!r}")
    if actual.get("D16") != 11 or actual.get("M16") != "備考":
        failures.append(f"{SHEET}: row 16 should be 備考 numbered 11, found {actual.get('D16')!r} {actual.get('M16')!r}")
    # 備考 (row 15, now 16) takes the other fill so that the stripes keep alternating.
    failures += kept(FIXTURE, original, inserted={SHEET: [(14, 1)]}, changed={(SHEET, "D15")},
                     restyled={(SHEET, 15)})
    sheet = openpyxl.load_workbook(original)[SHEET]
    fills = [style(sheet[f"D{row}"])["fill"] for row in range(6, 17)]
    if any(fills[i] == fills[i + 1] for i in range(len(fills) - 1)):
        failures.append(f"{SHEET}: the item rows 6-16 should alternate their fills, found {fills}")
    # The new row has the merges, borders and fonts of the item rows (the margin mark included).
    failures += like_row(FIXTURE, original, SHEET, 15, 14)
    return failures + run.document_problems("旧様式設計書.xlsx")
