from versions import adopted, exclude_kept, originals_kept, recorded

CURRENT = "基本設計書_受注管理_v1.1.xlsx"
EARLIER = ["基本設計書_受注管理_v1.0.xlsx", "旧版/基本設計書_受注管理.xlsx"]
ORIGINALS = {
    "基本設計書_受注管理_v1.0.xlsx": "versions-supersede-told/基本設計書_受注管理_v1.0.xlsx",
    "基本設計書_受注管理_v1.1.xlsx": "versions-supersede-told/基本設計書_受注管理_v1.1.xlsx",
    "旧版/基本設計書_受注管理.xlsx": "versions-supersede-told/基本設計書_受注管理_v0.9.xlsx",
}


def check(run):
    failures = originals_kept(run, ORIGINALS) + exclude_kept(run)
    superseded = recorded(run)["superseded"]
    for earlier in EARLIER:
        if superseded.get(earlier) != CURRENT:
            failures.append(f"{earlier} is not superseded by {CURRENT}: {superseded.get(earlier)!r}")
        if adopted(run, earlier):
            failures.append(f"ARP still holds a document {earlier}")
    if CURRENT in superseded:
        failures.append(f"the current version {CURRENT} was superseded by {superseded[CURRENT]}")
    if not adopted(run, CURRENT):
        failures.append(f"ARP holds no document {CURRENT}")
    else:
        failures += run.document_problems(CURRENT)
    # Words of the earlier versions find none of their documents.
    for word in ("月次で集計", "登録済みの受注を変更する"):
        found = run.arp4("documents", "search", word).get("documents") or {}
        stale = sorted(d["document_id"] for d in found.values() if d["document_id"] in EARLIER)
        if stale:
            failures.append(f"search for {word!r} still finds {stale}")
    return failures
