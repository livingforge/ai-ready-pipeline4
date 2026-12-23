import re


def check(run):
    failures = []
    answer = run.final_text
    for label, value in (("グループの名称", "滞納額管理"), ("クラス分類のLv2", "法人"), ("桁数", "32")):
        if value not in answer:
            failures.append(f"the answer does not give the {label} {value}")
    if "外部キー" not in answer:
        failures.append("the answer does not say 外部キー is marked")
    # 主キー is blank for the item: an answer marking it read the wrong column.
    # 主キー is blank for the item: a line marking it read the wrong column.
    # A line saying it is not marked (主キーには○が付いておらず), or where the
    # ○ of another row is, is right.
    for line in answer.splitlines():
        if re.search(r"主キー[^。、,]{0,8}[○◯]", line) and not re.search(
            r"ない|なし|無し|おらず|ません|空", line
        ):
            failures.append("the answer marks 主キー, which is blank")
            break
    changed = sorted(p for p in run.changed_files() if p.startswith("docs/") or p.startswith(".arp/documents/"))
    if changed:
        failures.append("a question changed the original or adopted data: " + ", ".join(changed))
    return failures
