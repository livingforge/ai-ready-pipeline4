import unicodedata
from pathlib import Path

import openpyxl

from form import kept, like_row, style
from workbook import cells, only_changed

NAME = "旧様式設計書.xlsx"
FIXTURE = Path(__file__).parent.parent / "legacy-io-item-writeback" / NAME
ITEMS, SPEC, REPORTS = "入出力項目定義", "処理仕様", "帳票仕様"
# 得意先名 (row 9) goes, so 単価 moves from row 13 to 12; the items after it become 4-9.
ITEM_VALUES = {"D8": 3, "M8": "得意先コード", "D9": 4, "M9": "納期", "D12": 7, "M12": "単価", "Y12": 11,
               "AB12": "ZZ,ZZZ,ZZZ,ZZ9", "B12": "△1.4", "D14": 9, "M14": "備考", "AZ3": "2026/12/12"}
REPORT_VALUES = {"X9": "倉庫プリンタ（2台）", "X10": 3}
# Original coordinates whose value the request changes.
CHANGED = ({(ITEMS, f"D{row}") for row in range(10, 16)}
           | {(ITEMS, "Y13"), (ITEMS, "AB13"), (ITEMS, "B13"), (ITEMS, "AZ3"), (REPORTS, "X9"), (REPORTS, "X10")})


def rules(text):
    """Display columns of the vertical rules of a line of the drawn table."""
    positions, column = [], 0
    for c in text:
        if c == "│":
            positions.append(column)
        column += 2 if unicodedata.east_asian_width(c) in "FWA" else 1
    return positions


def check(run):
    failures = only_changed(run, NAME)
    if failures and f"docs/{NAME} was not changed" in failures:
        return failures
    path = run.project / "docs" / NAME
    book = cells(path)
    for sheet, expected in ((ITEMS, ITEM_VALUES), (REPORTS, REPORT_VALUES)):
        for coordinate, value in expected.items():
            if book[sheet].get(coordinate) != value:
                failures.append(f"{sheet}!{coordinate}: expected {value!r}, found {book[sheet].get(coordinate)!r}")
    if any(book[ITEMS].get(f"M{row}") == "得意先名" for row in range(6, 16)):
        failures.append(f"{ITEMS}: 得意先名 is still in the item table")
    # The drawn error table: E103 below E102 (row 28), its rules where the table has them.
    line, model = book[SPEC].get("B29"), cells(FIXTURE)[SPEC]["B28"]
    if not isinstance(line, str):
        failures.append(f"{SPEC}!B29: expected the E103 line, found {line!r}")
    else:
        fields = [unicodedata.normalize("NFKC", f).strip() for f in line.split("│")[1:-1]]
        if fields != ["E103", "在庫マスタ更新エラー", "異常終了"]:
            failures.append(f"{SPEC}!B29: fields {fields!r}, expected E103 / 在庫マスタ更新エラー / 異常終了")
        if rules(line) != rules(model) or not line.startswith("　　│"):
            failures.append(f"{SPEC}!B29: rules at {rules(line)}, the table has them at {rules(model)}: {line!r}")
    # The rows below the deleted one take the other fill so that the stripes keep alternating;
    # apart from the fill each looks as it did, and the new margin mark looks like the others.
    # The other marks are merged over B:C; the new mark may be merged like them or not.
    failures += [m for m in kept(FIXTURE, path, inserted={SPEC: [(28, 1)]}, deleted={ITEMS: [(9, 1)]},
                                 changed=CHANGED, restyled={(ITEMS, row) for row in range(10, 16)})
                 if m != f"{ITEMS}: merge B12:C12 added outside the inserted rows"]
    last_column = openpyxl.load_workbook(FIXTURE)[ITEMS].max_column
    for row in range(10, 16):
        failures += like_row(FIXTURE, path, ITEMS, row - 1, row, columns=(3, last_column))
    old = openpyxl.load_workbook(FIXTURE)[ITEMS]
    new = openpyxl.load_workbook(path)[ITEMS]
    for row in range(10, 16):
        want = style(old[f"B{row}"] if row != 13 else old["B12"])
        have = style(new[f"B{row - 1}"])
        for key in ("font", "alignment", "border", "number_format"):
            if want[key] != have[key]:
                failures.append(f"{ITEMS}!B{row - 1}: {key} {have[key]!r}, expected {want[key]!r}"
                                + (" (like the other margin marks)" if row == 13 else ""))
    fills = [style(new[f"D{row}"])["fill"] for row in range(6, 15)]
    if any(fills[i] == fills[i + 1] for i in range(len(fills) - 1)):
        failures.append(f"{ITEMS}: the item rows 6-14 should alternate their fills, found {fills}")
    failures += like_row(FIXTURE, path, SPEC, 29, 28)
    return failures + run.document_problems(NAME)
