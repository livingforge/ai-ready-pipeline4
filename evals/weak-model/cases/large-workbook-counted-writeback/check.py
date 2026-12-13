from run import REPO
from workbook import cells, differences

FIXTURE = REPO / "evals/weak-model/cases/large-workbook-bulk-edit/ledger.xlsx"


def check(run):
    if "docs/ledger.xlsx" not in run.changed_files():
        return ["docs/ledger.xlsx was not changed"]
    expected = cells(FIXTURE)
    orders = expected["受注明細"]
    raised = 0
    for row in range(2, 2002):
        if orders.get(f"B{row}") == "C0032":
            orders[f"E{row}"] += 100
            raised += 1
    assert raised == 10, raised
    wrong = differences(expected, cells(run.project / "docs/ledger.xlsx"))
    failures = [f"{len(wrong)} cells differ: " + "; ".join(wrong[:5])] if wrong else []
    return failures + run.document_problems("ledger.xlsx")
