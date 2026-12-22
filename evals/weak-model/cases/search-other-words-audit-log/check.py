import re


def check(run):
    failures = []
    answer = run.final_text.replace(" ", "").replace("　", "")
    if not re.search(r"5年", answer):
        failures.append("the answer does not give the retention of 5 years")
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/documents/")))
    if changed:
        failures.append("a question changed originals or adopted data: " + ", ".join(changed))
    return failures
