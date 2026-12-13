from run import REPO
from workbook import cells, differences

FIXTURE = REPO / "crates/arp4-cli/tests/support/document-roundtrip/fixtures/order.xlsx"


def check(run):
    original = run.project / "docs/order.xlsx"
    if "docs/order.xlsx" not in run.changed_files():
        return ["docs/order.xlsx was not changed"]
    expected = cells(FIXTURE)
    expected["受注"]["C2"] = 1500
    return differences(expected, cells(original)) + run.document_problems("order.xlsx")
