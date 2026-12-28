from history import originals_kept, told, used


def check(run):
    if not (run.project / ".arp/config.yml").is_file():
        return ["documents init was not run"]
    return (originals_kept(run)
            + used(run, r"documents\s+(compare|history)\b", "documents compare")
            + told(run.final_text, [
                ("与信限度額 added", "与信限度額"),
                ("納品先住所 桁数 100 → 120", "納品先住所", "100", "120"),
                ("備考 説明", "備考", "印字"),
                ("FAX番号 removed", "FAX番号"),
                ("在庫引当 内容", "在庫引当", "承認後"),
            ]))
