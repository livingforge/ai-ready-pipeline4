from pathlib import Path

from form import kept, like_row
from workbook import cells

FIXTURE = Path(__file__).parent.parent / "design-revision-history-writeback/テーブル定義書_受注.xlsx"
SHEET = "T_JUCHU"
# The new column goes below 備考 (No 8, row 20) and above the 【共通項目】 section row (row 21).
ROW = {"A21": 9, "C21": "配送希望日", "K21": "HAISO_KIBO_DATE", "T21": "DATE", "BD21": "指定がない場合は空"}
EMPTY = ("Z21", "AC21", "AF21", "AI21", "AK21", "AR21", "AY21")


def check(run):
    original = run.project / "docs/テーブル定義書_受注.xlsx"
    if "docs/テーブル定義書_受注.xlsx" not in run.changed_files():
        return ["docs/テーブル定義書_受注.xlsx was not changed"]
    actual = cells(original)[SHEET]
    failures = []
    for coordinate, value in ROW.items():
        if actual.get(coordinate) != value:
            failures.append(f"{SHEET}!{coordinate}: expected {value!r}, found {actual.get(coordinate)!r}")
    for coordinate in EMPTY:
        if actual.get(coordinate) is not None:
            failures.append(f"{SHEET}!{coordinate}: expected empty, found {actual[coordinate]!r}")
    if not str(actual.get("A22", "")).startswith("【共通項目】"):
        failures.append(f"{SHEET}!A22: the 【共通項目】 section row should follow the new column, found {actual.get('A22')!r}")
    numbers = [actual.get(f"A{row}") for row in range(23, 29)]
    if numbers != list(range(10, 16)):
        failures.append(f"{SHEET}: the common columns (rows 23-28) are numbered {numbers}, expected 10-15")
    changed = {(SHEET, f"A{row}") for row in range(22, 28)}
    failures += kept(FIXTURE, original, inserted={SHEET: [(20, 1)]}, changed=changed)
    failures += like_row(FIXTURE, original, SHEET, 21, 20)
    return failures + run.document_problems("テーブル定義書_受注.xlsx")
