"""Report extraction/review changes without presenting them as semantic accuracy.

Pass the pre-assignment models so temporary IDs are comparable across review stages.
"""
import argparse
import hashlib
import json
from pathlib import Path


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--findings", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    before, after, findings = read(args.before), read(args.after), read(args.findings)
    if before["input_hash"] != after["input_hash"]:
        raise ValueError("input differs between extraction and review")
    if before["schema_version"] != 1 or after["schema_version"] != 1:
        raise ValueError("both stages must use v1")
    left = {i["id"]: i for i in before["items"]}
    right = {i["id"]: i for i in after["items"]}
    if len(left) != len(before["items"]) or len(right) != len(after["items"]):
        raise ValueError("duplicate item IDs")
    categories = {}
    for finding in findings["findings"]:
        categories[finding["action"]] = categories.get(finding["action"], 0) + 1
    result = {
        "scope": "observed_review_changes_not_accuracy_or_recall",
        "input_hash": before["input_hash"],
        "before_sha256": hashlib.sha256(args.before.read_bytes()).hexdigest(),
        "after_sha256": hashlib.sha256(args.after.read_bytes()).hexdigest(),
        "before_items": len(left), "after_items": len(right),
        "before_audits": len(before["audits"]), "after_audits": len(after["audits"]),
        "before_exclusions": len(before["exclusions"]), "after_exclusions": len(after["exclusions"]),
        "added_items": sorted(right.keys() - left.keys()),
        "removed_items": sorted(left.keys() - right.keys()),
        "changed_items": {key: [field for field in sorted(left[key].keys() | right[key].keys())
                                 if left[key].get(field) != right[key].get(field)]
                          for key in sorted(left.keys() & right.keys()) if left[key] != right[key]},
        "reported_findings_by_action": categories,
        "human_gold_available": False,
        "semantic_precision": None, "semantic_recall": None,
    }
    with args.out.open("x", encoding="utf-8") as handle:
        json.dump(result, handle, ensure_ascii=False, indent=2)
        handle.write("\n")
    print(json.dumps({k: result[k] for k in ("before_items", "after_items", "before_audits", "after_audits")}))


if __name__ == "__main__":
    main()
