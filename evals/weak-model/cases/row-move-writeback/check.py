from run import REPO
from workbook import cells, differences

FIXTURE = REPO / "crates/arp4-cli/tests/support/document-roundtrip/fixtures/order.xlsx"


def check(run):
    if "docs/order.xlsx" not in run.changed_files():
        return ["docs/order.xlsx was not changed"]
    expected = cells(FIXTURE)
    orders = expected["受注"]
    for column in "ABCDF":
        orders[f"{column}2"], orders[f"{column}3"] = orders[f"{column}3"], orders[f"{column}2"]
    return differences(expected, cells(run.project / "docs/order.xlsx")) + run.document_problems("order.xlsx")
