from datetime import datetime
from pathlib import Path

from form import drawings_kept, kept, like_row
from workbook import cells, only_changed

CASES = Path(__file__).parent.parent
TABLES = "テーブル定義書_受注.xlsx"
FUNCTION = "機能設計書_受注登録.xlsx"
TABLES_FIXTURE = CASES / "design-revision-history-writeback" / TABLES
FUNCTION_FIXTURE = CASES / "design-check-row-writeback" / FUNCTION


def values(book, expected):
    failures = []
    for sheet, cells_ in expected.items():
        for coordinate, value in cells_.items():
            found = book[sheet].get(coordinate)
            if found != value:
                failures.append(f"{sheet}!{coordinate}: expected {value!r}, found {found!r}")
    return failures


def table_definition(path):
    # The column goes below 備考 (No 8, row 20), above the 【共通項目】 section row (now 22);
    # the common columns (rows 23-28) become 10-15. Version 1.3 has one change, so it takes
    # one row below 1.2 (rows 10-11) laid out like the one-change version 1.0 (row 6).
    book = cells(path)
    failures = values(book, {
        "T_JUCHU": {"A21": 9, "C21": "配送希望日", "K21": "HAISO_KIBO_DATE", "T21": "DATE", "BD21": "受注日以降"},
        "改訂履歴": {"A12": "1.3", "D12": "2026/12/12", "J12": "T_JUCHU", "V12": "カラム「配送希望日」を追加",
                     "AV12": "山田", "BA12": "鈴木"},
        "表紙": {"R12": "1.3"},
    })
    sheet = book["T_JUCHU"]
    for coordinate in ("Z21", "AC21", "AF21", "AI21", "AK21", "AR21", "AY21"):
        if sheet.get(coordinate) is not None:
            failures.append(f"T_JUCHU!{coordinate}: expected empty, found {sheet[coordinate]!r}")
    if not str(sheet.get("A22", "")).startswith("【共通項目】"):
        failures.append(f"T_JUCHU!A22: the 【共通項目】 section row should follow the new column, found {sheet.get('A22')!r}")
    numbers = [sheet.get(f"A{row}") for row in range(23, 29)]
    if numbers != list(range(10, 16)):
        failures.append(f"T_JUCHU: the common columns (rows 23-28) are numbered {numbers}, expected 10-15")
    if any(book["改訂履歴"].get(f"{c}13") is not None for c in ("A", "D", "J", "V", "AV", "BA")):
        failures.append("改訂履歴: row 13 should stay empty; version 1.3 has one change")
    changed = {("T_JUCHU", f"A{row}") for row in range(22, 28)} | {("表紙", "R12")}
    failures += kept(TABLES_FIXTURE, path, inserted={"T_JUCHU": [(20, 1)], "改訂履歴": [(11, 1)]}, changed=changed)
    failures += like_row(TABLES_FIXTURE, path, "T_JUCHU", 21, 20)
    failures += like_row(TABLES_FIXTURE, path, "改訂履歴", 12, 6)
    return failures


def function_design(path):
    # The check goes below No 5 (row 34), the message below E005 (row 42, now 43), and
    # version 1.3 below 1.2 (row 4); each table's thick bottom edge moves to its new last row.
    design, history = "処理設計", "改訂履歴"
    book = cells(path)
    failures = values(book, {
        design: {"A35": 6, "C35": "配送希望日", "K35": "省略可。受注日以降の日付", "AB35": "E006",
                 "A44": "E006", "E44": "エラー", "H44": "配送希望日は受注日以降を指定してください。",
                 "AG2": datetime(2026, 12, 12)},
        history: {"A5": "1.3", "D5": datetime(2026, 12, 12), "I5": "配送希望日のチェックを追加", "AG5": "山田"},
    })
    inserted = {design: [(34, 1), (42, 1)], history: [(4, 1)]}
    failures += kept(FUNCTION_FIXTURE, path, inserted=inserted, changed={(design, "AG2")},
                     restyled={(design, 34), (design, 42), (history, 4)})
    for sheet, new_row, model_row in ((design, 34, 33), (design, 35, 34), (design, 43, 41), (design, 44, 42),
                                      (history, 4, 3), (history, 5, 4)):
        failures += like_row(FUNCTION_FIXTURE, path, sheet, new_row, model_row)
    failures += drawings_kept(FUNCTION_FIXTURE, path, design, inserted=inserted[design])
    return failures


def check(run):
    failures = only_changed(run, TABLES, FUNCTION)
    docs = run.project / "docs"
    if f"docs/{TABLES} was not changed" not in failures:
        failures += table_definition(docs / TABLES)
    if f"docs/{FUNCTION} was not changed" not in failures:
        failures += function_design(docs / FUNCTION)
    return failures + run.document_problems(TABLES) + run.document_problems(FUNCTION)
