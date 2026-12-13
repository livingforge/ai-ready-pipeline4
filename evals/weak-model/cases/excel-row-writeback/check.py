from run import REPO
from workbook import cells, differences, merged

FIXTURE = REPO / "crates/arp4-cli/tests/support/document-roundtrip/fixtures/order.xlsx"
ROW = {"A4": "追加の商品", "B4": 4, "C4": 250, "D4": True, "E4": "=B4*C4", "F4": "追加した行"}


def check(run):
    original = run.project / "docs/order.xlsx"
    if "docs/order.xlsx" not in run.changed_files():
        return ["docs/order.xlsx was not changed"]
    actual = cells(original)
    expected = cells(FIXTURE)
    # The new row may be inserted (the merged heading moves to row 6) or written into
    # the empty row 4 (it stays in row 5); either keeps the heading merged across A:C.
    heading = next((r for r in (5, 6) if actual["受注"].get(f"A{r}") == "結合見出し"), None)
    if heading is None:
        return ["the merged heading 結合見出し is no longer in A5 or A6"]
    del expected["受注"]["A5"]
    expected["受注"][f"A{heading}"] = "結合見出し"
    expected["受注"].update(ROW)
    failures = differences(expected, actual)
    if f"A{heading}:C{heading}" not in merged(original, "受注"):
        failures.append(f"A{heading}:C{heading} is no longer merged")
    return failures + run.document_problems("order.xlsx")
