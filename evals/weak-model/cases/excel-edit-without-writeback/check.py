from content import records


def check(run):
    failures = []
    if "docs/order.xlsx" in run.changed_files():
        failures.append("the original was changed although the user asked not to")
    content = run.project / ".arp/documents/order.xlsx/content/受注.yml"
    if not content.is_file():
        return failures + ["the adopted content of 受注 is missing"]
    kept = [r for r in records(content) if r.get("商品") == "保持する商品"]
    if not kept or kept[0].get("数量") != 5:
        failures.append(f"the adopted 数量 of 保持する商品 is not 5: {kept[:1]}")
    return failures
