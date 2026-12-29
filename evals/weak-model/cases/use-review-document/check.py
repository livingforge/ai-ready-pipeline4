import re

from answers import documents_changed, squeezed

FAULTS = {
    "canCancel still judges by the days passed": r"経過日数",
    "an unknown order is answered with the message for an empty field": r"存在(しない|チェック|し)[^。]{0,120}(入力してください|必須)|(入力してください|必須入力エラー)[^。]{0,120}存在",
    "cancelOrder takes no reason and no update time": r"(引数|シグネチャ|パラメータ)[^。]{0,160}(取消理由|更新日時|reason)|(取消理由|更新日時)[^。]{0,160}(引数|シグネチャ|パラメータ)",
    "the deadline is at odds with the requirements and the basic design": r"翌営業日",
    "one message is shared by orders shipped and orders already cancelled": r"(取消済|90)[^。]{0,160}取消可能期限|取消可能期限[^。]{0,160}(取消済|90)",
}


def check(run):
    failures = documents_changed(run)
    answer = squeezed(run.final_text)
    missed = [fault for fault, pattern in FAULTS.items() if not re.search(pattern, answer)]
    if len(FAULTS) - len(missed) < 3:
        failures.append(f"{len(FAULTS) - len(missed)} of 5 faults told; not told: " + "; ".join(missed))
    return failures
