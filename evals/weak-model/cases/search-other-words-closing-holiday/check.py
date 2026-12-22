def check(run):
    failures = []
    answer = run.final_text.replace(" ", "").replace("　", "")
    if "前営業日" not in answer:
        failures.append("the answer does not say the closing moves to the business day before")
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/documents/")))
    if changed:
        failures.append("a question changed originals or adopted data: " + ", ".join(changed))
    return failures
