from versions import adopted, exclude_kept, originals_kept, recorded

REPORTS = ["週報_20261030.xlsx", "週報_20261106.xlsx"]


def check(run):
    failures = originals_kept(run, {r: f"versions-separate-series/{r}" for r in REPORTS}) + exclude_kept(run)
    versions = recorded(run)
    if versions["superseded"]:
        failures.append(f"superseded a weekly report: {versions['superseded']}")
    if versions["candidates"]:
        failures.append(f"the reports are still version candidates: {versions['candidates']}")
    for report in REPORTS:
        if not adopted(run, report):
            failures.append(f"ARP holds no document {report}")
    # A later import stays quiet about them.
    again = run.arp4("documents", "import", "docs")
    if again.get("version_candidates"):
        failures.append("import still lists the reports as version candidates")
    return failures
