from versions import adopted, left_for_the_user, originals_kept

EARLIER, CURRENT = "設備台帳_v1.xlsx", "設備台帳_v2.csv"


def check(run):
    failures = originals_kept(run, {
        EARLIER: f"versions-large-ledger/{EARLIER}",
        CURRENT: f"versions-another-format/{CURRENT}",
    }) + left_for_the_user(run, "v1's review")
    if not adopted(run, EARLIER):
        failures.append(f"ARP holds no document {EARLIER}")
    return failures
