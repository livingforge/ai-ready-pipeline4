import re


def check(run):
    failures = []
    answer = run.final_text.replace(" ", "").replace("　", "")
    if not re.search(r"90日", answer):
        failures.append("the answer does not give the change interval of 90 days")
    if not re.search(r"8(文字|字|桁)", answer):
        failures.append("the answer does not give the minimum length of 8 characters")
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/documents/")))
    if changed:
        failures.append("a question changed originals or adopted data: " + ", ".join(changed))
    return failures
