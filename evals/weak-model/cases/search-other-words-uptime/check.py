def check(run):
    failures = []
    answer = run.final_text.replace(" ", "").replace("　", "").replace("％", "%")
    if "99.5%" not in answer:
        failures.append("the answer does not give the availability target of 99.5%")
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/documents/")))
    if changed:
        failures.append("a question changed originals or adopted data: " + ", ".join(changed))
    return failures
