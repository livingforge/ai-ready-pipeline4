import re


def check(run):
    failures = []
    answer = run.final_text.replace(" ", "").replace("　", "")
    if not re.search(r"13(か|ヶ|カ|ケ|箇)?月", answer):
        failures.append("the answer does not give the retention period of 13 months")
    if "運用設計" not in answer:
        failures.append("the answer does not name the document 運用設計")
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/documents/")))
    if changed:
        failures.append("a question changed originals or adopted data: " + ", ".join(changed))
    return failures
