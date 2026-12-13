from pathlib import Path

from form import kept, like_row
from workbook import cells, merged, only_changed

NAME = "テーブル定義書_受注.xlsx"
FIXTURE = Path(__file__).parent.parent / "design-revision-history-writeback" / NAME
LIST, TABLE, HISTORY = "テーブル一覧", "T_JUCHU", "改訂履歴"
# The new table goes below T_JUCHU_MEISAI (row 8), inside the 受注 subsystem whose name is
# merged down C7:H9 (now C7:H10); the tables after it become 4-9, across the section row.
# The index goes below IX_T_JUCHU_02 (rows 35-37) as a two-row group like IX_T_JUCHU_01
# (rows 33-34); version 1.3 goes below 1.2 (rows 10-11) as a two-row group like it.
EXPECTED = {
    LIST: {"A9": 3, "I9": "T_JUCHU_HAISO", "S9": "受注配送", "AB9": "トラン", "AF9": "受注ごとの配送先と配送希望日",
           "AZ9": 0, "BE9": 50000, "BJ9": "7年", "A10": 4, "I10": "T_JUCHU_RIREKI", "A11": 5, "A12": 6,
           "A14": 7, "A15": 8, "A16": 9},
    TABLE: {"A38": 4, "C38": "IX_T_JUCHU_03", "O38": "INDEX", "V38": 1, "Y38": "KOKYAKU_CD", "AK38": "ASC",
            "AP38": "顧客別・区分別の集計用", "V39": 2, "Y39": "JUCHU_KBN", "AK39": "ASC", "A41": "■備考"},
    HISTORY: {"A12": "1.3", "D12": "2026/12/12", "J12": "テーブル一覧", "V12": "T_JUCHU_HAISO を追加",
              "AV12": "山田", "BA12": "鈴木", "J13": "T_JUCHU", "V13": "インデックス IX_T_JUCHU_03 を追加"},
    "表紙": {"R12": "1.3"},
}
SPACED = {(HISTORY, "V12"), (HISTORY, "V13")}
EMPTY = {LIST: ["C9"], TABLE: ["S38", "A39", "C39", "O39", "AP39"], HISTORY: ["A13", "D13", "AV13", "BA13"]}
GROUP_MERGES = {LIST: ["C7:H10"], TABLE: ["A38:B39", "C38:N39", "O38:R39", "S38:U39", "AP38:BC39"],
                HISTORY: ["A12:C13", "D12:I13", "AV12:AZ13", "BA12:BE13"]}
INSERTED = {LIST: [(8, 1)], TABLE: [(37, 2)], HISTORY: [(11, 2)]}
CHANGED = {(LIST, f"A{row}") for row in (9, 10, 11, 13, 14, 15)} | {("表紙", "R12")}


def check(run):
    failures = only_changed(run, NAME)
    if failures and f"docs/{NAME} was not changed" in failures:
        return failures
    path = run.project / "docs" / NAME
    book = cells(path)
    for sheet, values in EXPECTED.items():
        for coordinate, value in values.items():
            found = book[sheet].get(coordinate)
            # The request spaces the names; the history's own entries do not, and either is right.
            if (sheet, coordinate) in SPACED and isinstance(found, str):
                found, value = found.replace(" ", ""), value.replace(" ", "")
            if found != value:
                failures.append(f"{sheet}!{coordinate}: expected {value!r}, found {book[sheet].get(coordinate)!r}")
    for sheet, coordinates in EMPTY.items():
        for coordinate in coordinates:
            if book[sheet].get(coordinate) is not None:
                failures.append(f"{sheet}!{coordinate}: expected empty, found {book[sheet][coordinate]!r}")
    for sheet, merges in GROUP_MERGES.items():
        have = set(merged(path, sheet))
        for merge in merges:
            if merge not in have:
                failures.append(f"{sheet}: merge {merge} missing")
    failures += kept(FIXTURE, path, inserted=INSERTED, changed=CHANGED)
    # The new table's subsystem cell lies inside the merge C7:H10, checked above.
    failures += like_row(FIXTURE, path, LIST, 9, 8, columns=(1, 2))
    failures += like_row(FIXTURE, path, LIST, 9, 8, columns=(9, 65))
    for sheet, new_row, model_row in ((TABLE, 38, 33), (TABLE, 39, 34), (HISTORY, 12, 10), (HISTORY, 13, 11)):
        failures += like_row(FIXTURE, path, sheet, new_row, model_row)
    return failures + run.document_problems(NAME)
