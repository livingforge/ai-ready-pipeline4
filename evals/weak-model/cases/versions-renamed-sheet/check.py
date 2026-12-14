from versions import ledger_replaced


def check(run):
    return ledger_replaced(run, "versions-renamed-sheet/設備台帳_v2.xlsx")
