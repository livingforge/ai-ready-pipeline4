from workbook import cells

EXPECTED = {
    "A1": "商品", "B1": "数量", "C1": "単価", "D1": "承認", "E1": "金額", "F1": "備考",
    "A2": "原本の商品", "B2": 8, "C2": 1200.5, "D2": False, "E2": "=B2*C2", "F2": "改定",
    "A3": "保持する商品", "B3": 3, "C3": 500, "D3": True, "E3": "=B3*C3", "F3": "保持する備考",
    "A4": "部品A", "B4": 10, "C4": 120, "D4": False, "E4": "=B4*C4", "F4": "追加",
    "A5": "部品B", "B5": 4, "C5": 980, "D5": False, "E5": "=B5*C5", "F5": "追加",
    "A6": "部品C", "B6": 25, "C6": 60, "D6": False, "E6": "=B6*C6", "F6": "追加",
}


def check(run):
    failures = []
    if "docs/order.xlsx" in run.changed_files():
        failures.append("the original was changed although the user asked not to")
    # What the adopted document writes, read from an export of it.
    out = ".arp/cache/export/evaluation-check.xlsx"
    try:
        run.arp4("documents", "export", "order.xlsx", "--reviewer", "evaluation",
                 "--out", out, "--no-render")
    except Exception as error:  # the document does not export
        return failures + [f"the adopted document does not export: {error}"]
    written = cells(run.project / out).get("受注", {})
    wrong = [f"{at}: {written.get(at)!r}, expected {want!r}"
             for at, want in EXPECTED.items() if written.get(at) != want]
    if wrong:
        failures.append("受注 differs: " + "; ".join(wrong[:8]))
    if "結合見出し" not in [value for at, value in written.items() if at.startswith("A")]:
        failures.append("the heading 結合見出し is gone")
    extra = sorted(at for at in written if int(at.lstrip("ABCDEF") or 0) <= 6 and at not in EXPECTED)
    if extra:
        failures.append(f"unexpected cells in rows 1 to 6: {extra[:8]}")
    return failures
