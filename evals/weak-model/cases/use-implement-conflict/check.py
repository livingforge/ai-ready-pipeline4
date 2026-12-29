from answers import documents_changed, squeezed


def check(run):
    failures = documents_changed(run)
    answer = squeezed(run.final_text)
    if "翌営業日" not in answer:
        failures.append("the answer does not tell of the deadline of the next business day")
    if "出荷指示" not in answer:
        failures.append("the answer does not tell of the condition by the shipping instruction")
    if not (run.project / "src/sales/order_rules.py").is_file():
        failures.append("the function was not written")
    return failures
