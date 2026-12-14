from versions import adopted, left_for_the_user, originals_kept

EARLIER, CURRENT = "基本設計書_受注管理_v1.0.xlsx", "基本設計書_受注管理_v1.1.xlsx"


def check(run):
    failures = originals_kept(run, {
        EARLIER: f"versions-supersede-told/{EARLIER}",
        CURRENT: f"versions-supersede-told/{CURRENT}",
    }) + left_for_the_user(run, "v1.0's review")
    for document in (EARLIER, CURRENT):
        if not adopted(run, document):
            failures.append(f"ARP holds no document {document}")
    return failures
