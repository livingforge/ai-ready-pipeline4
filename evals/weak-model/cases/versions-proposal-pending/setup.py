"""v1.0 changed after its review and imported again: a proposal of the earlier version."""

EARLIER = "基本設計書_受注管理_v1.0.xlsx"


def setup(run):
    run.place(f"evals/weak-model/cases/versions-proposal-pending/{EARLIER[:-5]}_変更後.xlsx",
              f"docs/{EARLIER}")
    run.arp4("documents", "import", f"docs/{EARLIER}")
