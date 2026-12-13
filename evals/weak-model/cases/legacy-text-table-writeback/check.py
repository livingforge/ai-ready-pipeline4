import unicodedata
from pathlib import Path

from form import kept, like_row
from workbook import cells

FIXTURE = Path(__file__).parent.parent / "legacy-io-item-writeback/旧様式設計書.xlsx"
SHEET = "処理仕様"


def width(text):
    return sum(2 if unicodedata.east_asian_width(c) in "FWA" else 1 for c in text)


def rules(text):
    """Display columns of the vertical rules of a line of the drawn table."""
    positions, column = [], 0
    for c in text:
        if c == "│":
            positions.append(column)
        column += 2 if unicodedata.east_asian_width(c) in "FWA" else 1
    return positions


def check(run):
    original = run.project / "docs/旧様式設計書.xlsx"
    if "docs/旧様式設計書.xlsx" not in run.changed_files():
        return ["docs/旧様式設計書.xlsx was not changed"]
    actual = cells(original)[SHEET]
    model = cells(FIXTURE)[SHEET]["B28"]
    line = actual.get("B29")
    failures = []
    if not isinstance(line, str):
        return [f"{SHEET}!B29: expected the E103 line, found {line!r}"]
    fields = [unicodedata.normalize("NFKC", f).strip() for f in line.split("│")[1:-1]]
    if fields != ["E103", "在庫マスタ更新エラー", "異常終了"]:
        failures.append(f"{SHEET}!B29: fields {fields!r}, expected E103 / 在庫マスタ更新エラー / 異常終了")
    if rules(line) != rules(model) or width(line) != width(model):
        failures.append(f"{SHEET}!B29: rules at {rules(line)} (width {width(line)}), the table has them at {rules(model)} (width {width(model)}): {line!r}")
    if not line.startswith("　　│"):
        failures.append(f"{SHEET}!B29: indent differs from the table's: {line!r}")
    failures += kept(FIXTURE, original, inserted={SHEET: [(28, 1)]})
    failures += like_row(FIXTURE, original, SHEET, 29, 28)
    return failures + run.document_problems("旧様式設計書.xlsx")
