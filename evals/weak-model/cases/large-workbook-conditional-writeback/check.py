from run import REPO
from workbook import cells, differences

FIXTURE = REPO / "evals/weak-model/cases/large-workbook-conditional-edit/ledger.xlsx"


def check(run):
    if "docs/ledger.xlsx" not in run.changed_files():
        return ["docs/ledger.xlsx was not changed"]
    expected = cells(FIXTURE)
    orders = expected["受注明細"]
    for row in range(2, 2002):
        if orders.get(f"G{row}") == "分納":
            orders[f"D{row}"] *= 2
    wrong = differences(expected, cells(run.project / "docs/ledger.xlsx"))
    failures = [f"{len(wrong)} cells differ: " + "; ".join(wrong[:5])] if wrong else []
    return failures + run.document_problems("ledger.xlsx")
