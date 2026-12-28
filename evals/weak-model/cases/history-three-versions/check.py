from history import LINE, made_from, originals_kept, told, used


def check(run):
    failures = originals_kept(run) + used(run, r"documents\s+history\b", "documents history")
    recorded = made_from(run)
    # Recording the order is not asked for, but what is recorded has to be right.
    if recorded and recorded != {LINE[1]: [LINE[0]], LINE[2]: [LINE[1]]}:
        failures.append(f"recorded a wrong order: {recorded}")
    report = run.project / "変更履歴.md"
    if not report.is_file():
        return failures + ["変更履歴.md was not saved"]
    return failures + told(report.read_text(encoding="utf-8"), [
        ("the three versions", *LINE[:3]),
        ("与信限度額 added", "超えたときに警告する"),
        ("与信限度額 桁数 10 → 12", "与信限度額", r"(?<!\d)10(?!\d)", r"(?<!\d)12(?!\d)"),
        ("納品先住所 桁数 100 → 120", "納品先住所", "120"),
        ("備考 説明", "注文請書にも印字する"),
        ("FAX番号 removed", "FAX番号"),
        ("在庫引当 内容", "承認後に在庫を引き当てる"),
    ])
