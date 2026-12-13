def check(run):
    failures = []
    answer = run.final_text.replace(" ", "").replace("　", "").upper()
    if "B2*C2" not in answer:
        failures.append("the answer does not give the formula =B2*C2")
    changed = sorted(p for p in run.changed_files() if p.startswith("docs/") or p.startswith(".arp/documents/"))
    if changed:
        failures.append("a question changed the original or adopted data: " + ", ".join(changed))
    return failures
