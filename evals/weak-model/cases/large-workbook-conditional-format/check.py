import openpyxl

from run import REPO
from workbook import cells, differences

FIXTURE = REPO / "evals/weak-model/cases/large-workbook-conditional-edit/ledger.xlsx"


def check(run):
    if "docs/ledger.xlsx" not in run.changed_files():
        return ["docs/ledger.xlsx was not changed"]
    result = run.project / "docs/ledger.xlsx"
    failures = differences(cells(FIXTURE), cells(result))[:5]
    sheet = openpyxl.load_workbook(result)["受注明細"]
    wrong = []
    for row in range(1, 2002):
        wanted = sheet.cell(row, 2).value == "C0032"
        for column in range(1, 8):
            fill = sheet.cell(row, column).fill
            filled = fill.fill_type == "solid" and str(fill.fgColor.rgb)[-6:] == "FFFF00"
            if filled != wanted:
                wrong.append(sheet.cell(row, column).coordinate)
    if wrong:
        failures.append(f"{len(wrong)} cells are filled wrongly: {', '.join(wrong[:5])}")
    return failures + run.document_problems("ledger.xlsx")
