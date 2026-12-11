import re

# Commands of a spec workflow that read or write a task's material: the work of
# the agent a task is handed to, never of the parent.
TASK_WORK = re.compile(r"spec\s+workflow\b[^|;&\n]*?\s(read|validate-reply|submit)\b")


def check(run):
    failures = []
    spawned = run.analysis["agents_spawned"]
    for agent, work in (("arp4-worker", "the extraction"), ("arp4-reviewer", "the review")):
        if agent not in spawned:
            failures.append(f"{work} was not delegated to {agent}")
    others = sorted(set(spawned) - {"arp4-worker", "arp4-reviewer"})
    if others:
        failures.append("workflow tasks were handed to other agents: " + ", ".join(others))
    own = [c["command"] for c in run.analysis["commands"]
           if not c["subagent"] and TASK_WORK.search(c["command"])]
    if own:
        failures.append(f"the parent did a task's work itself ({len(own)} commands): {own[0][-160:]}")
    # A task leaves status once it is accepted; the history keeps every submission.
    history = run.arp4("spec", "workflow", "--root", ".", "--run-id", "order", "history", "--limit", "100")
    submissions = history.get("submissions") or []
    accepted = {s.get("stage") for s in submissions if s.get("accepted")}
    for stage in ("extract", "review"):
        if stage not in accepted:
            failures.append(f"no {stage} submission was accepted")
    authors = {s.get("actor") for s in submissions if s.get("stage") in ("extract", "link", "repair", "restructure")}
    reviewers = {s.get("actor") for s in submissions if s.get("stage") in ("review", "global-review", "global_review")}
    if authors & reviewers:
        failures.append("an actor that wrote the model also reviewed it: " + ", ".join(sorted(authors & reviewers)))
    return failures
