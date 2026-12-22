def check(run):
    failures = []
    answer = run.final_text.replace(" ", "").replace("　", "")
    if "翌営業日" not in answer:
        failures.append("the answer does not give the deadline of the next business day")
    if "出荷指示" not in answer:
        failures.append("the answer does not give the other deadline, before the shipping instruction")
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/documents/")))
    if changed:
        failures.append("a question changed originals or adopted data: " + ", ".join(changed))
    return failures
