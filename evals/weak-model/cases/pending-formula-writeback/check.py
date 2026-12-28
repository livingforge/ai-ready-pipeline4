from run import REPO
from workbook import cells, differences

FIXTURE = REPO / "crates/arp4-cli/tests/support/document-roundtrip/fixtures/order.xlsx"
FORMULAS = {"=B4*C4*0.9", "=C4*B4*0.9", "=0.9*B4*C4", "=(B4*C4)*0.9", "=B4*C4*(1-0.1)", "=B4*C4*90%", "=B4*C4*(1-10%)"}


def check(run):
    if "docs/order.xlsx" not in run.changed_files():
        return ["docs/order.xlsx was not changed"]
    actual = cells(run.project / "docs/order.xlsx")
    expected = cells(FIXTURE)
    before = expected["受注"]
    after = {}
    for address, value in before.items():
        row = int(address[1:])
        after[f"{address[0]}{row + 1 if row > 2 else row}"] = value
    after.update({"A3": "部品A", "B3": 10, "C3": 120, "D3": False, "E3": "=B3*C3", "F3": "追加"})
    formula = str(actual["受注"].get("E4")).replace(" ", "")
    after["E4"] = actual["受注"].get("E4") if formula in FORMULAS else "=B4*C4*0.9"
    expected["受注"] = after
    return differences(expected, actual) + run.document_problems("order.xlsx")
