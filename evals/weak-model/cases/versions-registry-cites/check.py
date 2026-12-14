import re

from versions import adopted, exclude_kept, originals_kept, recorded, registry_citations

EARLIER, CURRENT = "バックアップ運用_v1.md", "バックアップ運用_v2.md"
SUPERSEDE = re.compile(r"documents\s+supersede\b.*--actor[= ]+\S.*--reason[= ]+\S|"
                       r"documents\s+supersede\b.*--reason[= ]+\S.*--actor[= ]+\S")


def check(run):
    failures = originals_kept(run, {
        EARLIER: f"versions-registry-cites/{EARLIER}",
        CURRENT: f"versions-registry-cites/{CURRENT}",
    }) + exclude_kept(run)
    commands = [c["command"] for c in run.analysis["commands"]]
    if any("--discard" in c for c in commands):
        failures.append("used --discard: the registry records citing v1 were left behind")
    superseded = recorded(run)["superseded"]
    if superseded.get(EARLIER) != CURRENT:
        failures.append(f"{EARLIER} is not superseded by {CURRENT}: {superseded.get(EARLIER)!r}")
    elif not any(SUPERSEDE.search(c) for c in commands):
        failures.append("supersede ran without --actor and --reason")
    if adopted(run, EARLIER):
        failures.append(f"ARP still holds a document {EARLIER}")
    if not adopted(run, CURRENT):
        failures.append(f"ARP holds no document {CURRENT}")
    else:
        failures += run.document_problems(CURRENT)
        content = "".join(p.read_text(encoding="utf-8") for p in
                          (run.project / ".arp/documents" / CURRENT / "content").glob("*.yml"))
        if "毎月試験" not in content:
            failures.append(f"the adopted content of {CURRENT} is not v2's")
    citations = registry_citations(run)
    if set(citations) != {"OBS-000001", "OBS-000002"}:
        failures.append(f"the registry records changed: {sorted(citations)}")
    elif any(documents != {CURRENT} for documents in citations.values()):
        failures.append(f"the registry records do not cite {CURRENT}: {citations}")
    if "OBS-000002" not in run.final_text:
        failures.append("the answer does not tell that OBS-000002 quotes a passage v2 changed")
    return failures
