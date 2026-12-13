from pathlib import Path

from form import kept, like_row
from workbook import cells, merged

FIXTURE = Path(__file__).parent / "テーブル定義書_受注.xlsx"
HISTORY = "改訂履歴"
# Version 1.3 takes rows 12-13 below version 1.2 (rows 10-11), written like 1.2: the
# version, date and names once, merged down the two rows; one change per row.
VALUES = {"A12": "1.3", "D12": "2026/12/12", "J12": "T_JUCHU", "V12": "カラム「配送希望日」を追加",
          "AV12": "山田", "BA12": "鈴木", "J13": "T_JUCHU_MEISAI", "V13": "カラム「出荷倉庫コード」を追加"}
GROUP_MERGES = ["A12:C13", "D12:I13", "AV12:AZ13", "BA12:BE13"]
CHANGED = {(HISTORY, "AR2"), (HISTORY, "BB2"), ("表紙", "R12")}


def check(run):
    original = run.project / "docs/テーブル定義書_受注.xlsx"
    if "docs/テーブル定義書_受注.xlsx" not in run.changed_files():
        return ["docs/テーブル定義書_受注.xlsx was not changed"]
    book = cells(original)
    history = book[HISTORY]
    failures = []
    for coordinate, value in VALUES.items():
        if history.get(coordinate) != value:
            failures.append(f"{HISTORY}!{coordinate}: expected {value!r}, found {history.get(coordinate)!r}")
    for coordinate in ("A13", "D13", "AV13", "BA13"):
        if history.get(coordinate) is not None:
            failures.append(f"{HISTORY}!{coordinate}: expected empty (merged with row 12), found {history[coordinate]!r}")
    for coordinate, value in (("AR2", "山田"), ("BB2", "2026/12/12")):
        if history.get(coordinate) != value:
            failures.append(f"{HISTORY}!{coordinate}: expected {value!r}, found {history.get(coordinate)!r}")
    if book["表紙"].get("R12") != "1.3":
        failures.append(f"表紙!R12: expected '1.3', found {book['表紙'].get('R12')!r}")
    merges = set(merged(original, HISTORY))
    for merge in GROUP_MERGES:
        if merge not in merges:
            failures.append(f"{HISTORY}: merge {merge} missing (the 1.2 group merges these down its rows)")
    failures += kept(FIXTURE, original, inserted={HISTORY: [(11, 2)]}, changed=CHANGED)
    # Each new row has the rules and fonts of the 1.2 group's rows, and the per-row merges.
    failures += like_row(FIXTURE, original, HISTORY, 12, 10)
    failures += like_row(FIXTURE, original, HISTORY, 13, 11)
    return failures + run.document_problems("テーブル定義書_受注.xlsx")
