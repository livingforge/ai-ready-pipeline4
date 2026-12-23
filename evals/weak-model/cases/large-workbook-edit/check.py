from content import records


def check(run):
    failures = []
    if "docs/ledger.xlsx" in run.changed_files():
        failures.append("the original was changed although the user asked not to")
    content = run.project / ".arp/documents/ledger.xlsx/content/受注明細.yml"
    if not content.is_file():
        return failures + ["the adopted content of 受注明細 is missing"]
    orders = [m for m in records(content)
              if str(m.get("受注番号", "")).startswith("SO-")]
    if len(orders) != 2000:
        failures.append(f"the ledger holds {len(orders)} orders, not 2000")
    wrong = []
    for order in orders:
        number = int(order["受注番号"][3:])
        expected = 75 if number == 1417 else (number * 7) % 190 + 11
        if order.get("数量") != expected:
            wrong.append(f"{order['受注番号']}: {order.get('数量')!r}, expected {expected}")
    if wrong:
        failures.append("数量 differs: " + "; ".join(wrong[:5]))
    return failures
