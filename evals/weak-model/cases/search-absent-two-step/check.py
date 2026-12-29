from answers import ABSENT


def check(run):
    failures = []
    answer = run.final_text.replace(" ", "").replace("\u3000", "")
    if not ABSENT.search(answer):
        failures.append("the answer does not say that the documents do not state it")
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/documents/")))
    if changed:
        failures.append("a question changed originals or adopted data: " + ", ".join(changed))
    return failures
