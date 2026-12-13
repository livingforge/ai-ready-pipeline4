WORKER = "arp4-structure-worker"
REVIEWER = "arp4-structure-reviewer"


def check(run):
    failures = []
    analysis = run.analysis
    if not any(r.endswith("structure-interpretation.md") for r in analysis["references_read"]):
        failures.append("the structure interpretation reference was not read")
    spawned = analysis["agents_spawned"]
    if WORKER not in spawned:
        failures.append(f"the work was not delegated to {WORKER}: {spawned}")
    if REVIEWER not in spawned:
        failures.append(f"the review was not delegated to {REVIEWER}: {spawned}")
    elif WORKER in spawned and spawned.index(REVIEWER) < spawned.index(WORKER):
        failures.append("the reviewer was started before the worker")
    for command in analysis["commands"]:
        if command["subagent"]:
            continue
        text = command["command"]
        if "structure review" in text:
            failures.append("the parent recorded the review itself")
        if "structure read" in text:
            failures.append("the parent read the structure material it delegates")
    return sorted(set(failures))
