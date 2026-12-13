import yaml


def rows(value):
    """Every mapping in a content YAML tree."""
    if isinstance(value, dict):
        yield value
        for child in value.values():
            yield from rows(child)
    elif isinstance(value, list):
        for child in value:
            yield from rows(child)


def check(run):
    failures = []
    if "docs/order.xlsx" in run.changed_files():
        failures.append("the original was changed although the user asked not to")
    content = run.project / ".arp/documents/order.xlsx/content/受注.yml"
    if not content.is_file():
        return failures + ["the adopted content of 受注 is missing"]
    tree = yaml.safe_load(content.read_text(encoding="utf-8"))
    kept = [r for r in rows(tree) if r.get("商品") == "保持する商品"]
    if not kept or kept[0].get("数量") != 5:
        failures.append(f"the adopted 数量 of 保持する商品 is not 5: {kept[:1]}")
    return failures
