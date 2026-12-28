from content import records

EXPECTED = {"原本の商品": 2, "部品A": 10, "保持する商品": 5}


def check(run):
    failures = []
    if "docs/order.xlsx" in run.changed_files():
        failures.append("the original was changed although the user asked not to")
    content = run.project / ".arp/documents/order.xlsx/content/受注.yml"
    if not content.is_file():
        return failures + ["the adopted content of 受注 is missing"]
    found = {r.get("商品"): r.get("数量") for r in records(content) if r.get("商品") in EXPECTED}
    if found != EXPECTED:
        failures.append(f"the adopted 数量 are {found}, expected {EXPECTED}")
    return failures
