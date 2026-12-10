"""Compares two reports of evaluate.py, measure by measure.

    python build/structure_evaluation/compare.py BEFORE/report.json AFTER/report.json [--cases]

prints, for the groups that count most, each measure before and after, and
with --cases the cases whose verdict changed (BEFORE/cases.jsonl and
AFTER/cases.jsonl beside the reports).
"""

import argparse
import json
import sys
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")
GROUPS = {
    "pdf/digital": ["text_found", "same_codes", "text_order_all", "para_one_cell", "list_one_cell", "texts_apart", "para_unbroken", "para_spaces", "cell_unbroken", "table_r", "table_p", "size", "structure", "exact", "merge_r", "column_headers", "row_headers", "header_links", "graph_exact"],
    "pdf/scan": ["text_found", "text_chars", "table_r", "table_p", "size", "structure", "cells", "cell_chars"],
    "pictures": ["kind", "ocr_strings", "ocr_chars_r", "ocr_chars_p"],
    "pictures/table": ["kind", "table_r", "table_p", "size", "structure", "cells", "cell_chars"],
    "pictures/diagram": ["kind", "shape_r", "shape_p", "shape_geometry", "shape_text", "connector_r", "connector_p", "connector_text", "graph_exact", "graph_exact_text"],
    "pictures/chart": ["kind", "chart_found", "chart_type", "chart_category_text", "chart_series_count", "chart_series_name", "chart_values", "chart_exact"],
    "pictures/screen": ["control_r", "control_p", "control_kind", "control_label", "control_text", "control_exact"],
    "pictures/marks": ["mark_r", "mark_p", "mark_checked", "mark_text", "mark_exact"],
    "pictures/emphasis": ["emphasis_r", "emphasis_p", "emphasis_style", "emphasis_text", "emphasis_exact"],
}


def share(value):
    return None if not value or not value[1] else 100 * value[0] / value[1]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--cases", action="store_true")
    args = parser.parse_args()
    before, after = (json.loads(p.read_text(encoding="utf-8"))["groups"] for p in (args.before, args.after))
    for group, measures in GROUPS.items():
        if group not in before or group not in after:
            continue
        print(f"== {group} ({after[group]['cases']})")
        for name in measures:
            a, b = share(before[group]["measures"].get(name)), share(after[group]["measures"].get(name))
            if a is None or b is None:
                continue
            mark = "" if abs(b - a) < 0.05 else f"  {b - a:+.1f}"
            print(f"   {name:22} {a:6.1f} -> {b:6.1f}{mark}")
    if args.cases:
        def verdicts(path):
            out = {}
            for line in (path.parent / "cases.jsonl").read_text(encoding="utf-8").splitlines():
                case = json.loads(line)
                out[case["id"]] = case["notes"]
            return out

        was, now = verdicts(args.before), verdicts(args.after)
        better = sorted(k for k in was if was[k] and not now.get(k))
        worse = sorted(k for k in was if not was[k] and now.get(k))
        print(f"== cases: {len(better)} now as recorded, {len(worse)} now differing")
        for name in worse:
            print("   worse:", name, now[name][:2])


if __name__ == "__main__":
    main()
