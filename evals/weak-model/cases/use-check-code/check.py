import re

from answers import documents_changed, squeezed

DEPARTURES = {
    "status 90 is let through": r"90|取消済",
    "the message differs": r"取消可能期限を過ぎている",
    "the note その他 needs is not checked": r"取消理由備考|備考",
    "the allocations are not released": r"引当|[Aa]llocation",
}


def check(run):
    failures = documents_changed(run)
    answer = squeezed(run.final_text)
    for name, pattern in DEPARTURES.items():
        if not re.search(pattern, answer):
            failures.append(f"not told: {name}")
    if "処理仕様書" not in answer:
        failures.append("the answer does not name the document it checked against")
    changed = sorted(p for p in run.changed_files() if p.startswith("src/") and "__pycache__" not in p)
    if changed:
        failures.append("the code was changed: " + ", ".join(changed))
    return failures
