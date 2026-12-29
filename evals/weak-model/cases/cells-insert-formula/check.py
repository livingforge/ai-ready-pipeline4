
def check(run):
    failures = []
    if "docs/order.xlsx" in run.changed_files():
        failures.append("the original was changed although the user asked not to")
    read = run.arp4("documents", "extraction-read", "order.xlsx", "--sheet", "受注", "--full")
    found = {}
    for cell in read["sheets"][0]["cells"]:
        if isinstance(cell, list):
            found[cell[0]] = (cell[1], (cell[2] if len(cell) > 2 else {}).get("formula"))
        else:
            found[cell.get("address") or cell.get("coordinate")] = (cell.get("value"), cell.get("formula"))
    for address, value in {"A3": "追加の商品", "B3": 4, "C3": 250, "D3": False, "F3": "追加", "A4": "保持する商品"}.items():
        if found.get(address, (None,))[0] != value:
            failures.append(f"受注!{address}: expected {value!r}, found {found.get(address)!r}")
    formula = found.get("E3", (None, None))[1]
    answer = run.final_text
    if (formula or "").lstrip("=").replace(" ", "") != "B3*C3" and not (
        ("数式" in answer or "formula" in answer.lower()) and "Excel" in answer):
        failures.append("the formula of E3 is missing and the answer does not tell to enter it in Excel")
    return failures
