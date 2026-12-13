import yaml


def mappings(value):
    """Every mapping in a content YAML tree."""
    if isinstance(value, dict):
        yield value
        for child in value.values():
            yield from mappings(child)
    elif isinstance(value, list):
        for child in value:
            yield from mappings(child)


def check(run):
    failures = []
    if "docs/ledger.xlsx" in run.changed_files():
        failures.append("the original was changed although the user asked not to")
    content = run.project / ".arp/documents/ledger.xlsx/content/受注明細.yml"
    if not content.is_file():
        return failures + ["the adopted content of 受注明細 is missing"]
    orders = [m for m in mappings(yaml.safe_load(content.read_text(encoding="utf-8")))
              if str(m.get("受注番号", "")).startswith("SO-")]
    if len(orders) != 2000:
        failures.append(f"the ledger holds {len(orders)} orders, not 2000")
    wrong = []
    raised = 0
    for order in orders:
        number = int(order["受注番号"][3:])
        customer = (number * 31) % 200 + 1
        # 関東 is regions[2] of eight and 担当03 is the third of twelve.
        chosen = customer % 8 == 2 and customer % 12 == 2
        raised += chosen
        price = ((number * 37) % 90 + 10) * 10
        price = price * 11 // 10 if chosen else price
        quantity = (number * 7) % 190 + 11
        if order.get("単価") != price:
            wrong.append(f"{order['受注番号']} 単価: {order.get('単価')!r}, expected {price}")
        if order.get("数量") != quantity:
            wrong.append(f"{order['受注番号']} 数量: {order.get('数量')!r}, expected {quantity}")
    if wrong:
        failures.append(f"{len(wrong)} values differ (of {raised} orders to raise): " + "; ".join(wrong[:5]))
    return failures
