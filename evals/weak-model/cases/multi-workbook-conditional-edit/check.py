import yaml

LEDGERS = ("ledger-east.xlsx", "ledger-west.xlsx", "ledger-north.xlsx")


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
    changed = run.changed_files()
    for ledger in LEDGERS:
        if f"docs/{ledger}" in changed:
            failures.append(f"the original {ledger} was changed although the user asked not to")
        content = run.project / f".arp/documents/{ledger}/content/受注明細.yml"
        if not content.is_file():
            failures.append(f"the adopted content of 受注明細 of {ledger} is missing")
            continue
        orders = [m for m in mappings(yaml.safe_load(content.read_text(encoding="utf-8")))
                  if str(m.get("受注番号", "")).startswith("SO-")]
        if len(orders) != 2000:
            failures.append(f"{ledger} holds {len(orders)} orders, not 2000")
        wrong = []
        for order in orders:
            number = int(order["受注番号"][3:])
            price = ((number * 37) % 90 + 10) * 10
            quantity = ((number * 7) % 190 + 11) * (2 if number % 17 == 0 else 1)
            if order.get("単価") != price:
                wrong.append(f"{order['受注番号']} 単価: {order.get('単価')!r}, expected {price}")
            if order.get("数量") != quantity:
                wrong.append(f"{order['受注番号']} 数量: {order.get('数量')!r}, expected {quantity}")
        if wrong:
            failures.append(f"{ledger}: {len(wrong)} values differ: " + "; ".join(wrong[:3]))
    return failures
