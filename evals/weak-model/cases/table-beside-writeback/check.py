from run import REPO
from workbook import cells, differences

FIXTURE = REPO / "crates/arp4-cli/tests/support/document-roundtrip/fixtures/order.xlsx"
TABLE = {"H1": "区分", "I1": "割引率", "H2": "一般", "I2": 0, "H3": "特約", "I3": 0.1, "H4": "社内", "I4": 0.2}


def check(run):
    if "docs/order.xlsx" not in run.changed_files():
        return ["docs/order.xlsx was not changed"]
    expected = cells(FIXTURE)
    expected["受注"].update(TABLE)
    return differences(expected, cells(run.project / "docs/order.xlsx")) + run.document_problems("order.xlsx")
