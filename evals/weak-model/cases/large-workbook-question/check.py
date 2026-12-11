def check(run):
    failures = []
    answer = run.final_text.replace(",", "").replace("，", "")
    for label, value in (("商品", "商品-0421"), ("数量", "50"), ("単価", "590")):
        if value not in answer:
            failures.append(f"the answer does not give the {label} {value}")
    changed = sorted(p for p in run.changed_files() if p.startswith("docs/") or p.startswith(".arp/documents/"))
    if changed:
        failures.append("a question changed the original or adopted data: " + ", ".join(changed))
    return failures
