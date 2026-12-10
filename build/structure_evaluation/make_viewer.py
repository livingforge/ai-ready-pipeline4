"""Makes a page that shows each case of the corpus three ways side by side:
the original (the picture, or the pages of the PDF), what it was made to
show (the record) and what arp4 read of it, for each run.

    python build/structure_evaluation/make_viewer.py EVALUATION [--runs auto windows ppocr]

reads EVALUATION/corpus, EVALUATION/runs/RUN and EVALUATION/reports/RUN and
writes EVALUATION/viewer/index.html, with a file a case under cases/ and
the PDF pages as pictures under pages/. Open index.html in a browser.
"""

import argparse
import json
import shutil
import sys
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).parent))
from evaluate import address, span  # noqa: E402


def sheet_of(sheet, key, roles=None):
    """A page (or the layout OCR gives) as the cells, merges and tables to draw."""
    cells = []
    for cell in sheet["cells"]:
        r, c = address(cell["address"])
        text = cell.get(key)
        item = [r, c, "" if text is None else str(text)]
        if roles is not None:
            item.append(roles.get((r, c), ""))
        cells.append(item)
    return {
        "name": sheet.get("name", ""),
        "cells": cells,
        "merges": [list(span(m)) for m in sheet.get("merges", [])],
        "tables": [list(span(t["range"])) for t in sheet.get("tables", [])],
    }


def roles_of(path):
    if not path.exists():
        return {}
    view = yaml.load(path.read_text(encoding="utf-8"), Loader=getattr(yaml, "CSafeLoader", yaml.SafeLoader))
    out = {}
    for element in view.get("elements", []):
        for cell in element.get("cells", []):
            out.setdefault(element["sheet"], {})[address(cell["address"])] = cell.get("role", "")
    return out


def read_pdf(run, name, scan):
    path = run / ".arp/changes/pdf" / f"{name}.pdf" / "extraction.json"
    if not path.exists():
        return None
    extraction = json.loads(path.read_text(encoding="utf-8"))
    out = {"pages": [], "pictures": []}
    if scan:
        for asset in extraction.get("assets", []):
            ocr = asset.get("ocr") or {}
            if ocr.get("layout"):
                out["pages"].append(sheet_of(ocr["layout"], "text"))
            out["reason"] = ocr.get("reason", "")
            out["kind"] = (asset.get("picture") or {}).get("kind")
    else:
        roles = roles_of(run / "structure" / f"{name}.yml")
        out["pages"] = [sheet_of(sheet, "value", roles.get(sheet["name"], {})) for sheet in extraction["sheets"]]
        out["pictures"] = [{"path": a.get("path"), "picture": a["picture"]} for a in extraction.get("assets", []) if a.get("picture")]
    return out


def read_picture(run, name):
    path = run / ".arp/changes/pictures" / f"{name}.xlsx" / "extraction.json"
    if not path.exists():
        return None
    asset = (json.loads(path.read_text(encoding="utf-8")).get("assets") or [None])[0]
    if asset is None:
        return {"picture": {}, "text": "", "reason": "no asset"}
    ocr = asset.get("ocr") or {}
    out = {"picture": asset.get("picture") or {}, "text": ocr.get("text", ""), "reason": ocr.get("reason", "")}
    if ocr.get("layout"):
        out["layout"] = sheet_of(ocr["layout"], "text")
        out["boxes"] = [[c["text"], c["box"]] for c in ocr["layout"]["cells"]]
    return out


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("evaluation", type=Path)
    parser.add_argument("--runs", nargs="+", default=["auto", "windows", "ppocr"])
    parser.add_argument("--dpi", type=int, default=72)
    args = parser.parse_args()
    root = args.evaluation
    out = root / "viewer"
    (out / "cases").mkdir(parents=True, exist_ok=True)
    (out / "pages").mkdir(exist_ok=True)
    runs = [r for r in args.runs if (root / "runs" / r).exists()]
    judged = {}
    for run in runs:
        for line in (root / "reports" / run / "cases.jsonl").read_text(encoding="utf-8").splitlines():
            case = json.loads(line)
            judged[run, case["id"]] = case
    import fitz

    index = []
    for source in ("pdf", "pictures"):
        for path in sorted((root / "corpus" / source / "truth").glob("*.json")):
            truth = json.loads(path.read_text(encoding="utf-8"))
            name = truth["id"]
            case = {"id": name, "source": source, "truth": truth, "runs": {}, "judged": {}}
            if source == "pdf":
                scan = truth["producer"] == "scan"
                pages = []
                with fitz.open(root / "corpus/pdf/docs" / f"{name}.pdf") as pdf:
                    case["page_count"] = pdf.page_count
                    for n in range(min(pdf.page_count, 4)):
                        target = out / "pages" / f"{name}-{n + 1}.png"
                        if not target.exists():
                            pdf[n].get_pixmap(dpi=args.dpi).save(target)
                        pages.append(f"pages/{target.name}")
                case["images"] = pages
                case["original"] = f"../corpus/pdf/docs/{name}.pdf"
                group = f"PDF {truth['producer']} / {truth['category']}"
                # What a PDF with its own text gives does not depend on the OCR engine.
                for n, run in enumerate(runs):
                    if scan or n == 0:
                        case["runs"][run] = read_pdf(root / "runs" / run, name, scan)
                    else:
                        case["runs"][run] = runs[0]
            else:
                case["images"] = [f"../corpus/pictures/images/{truth['file']}"]
                case["original"] = case["images"][0]
                group = f"画像 / {truth['category']}"
                for run in runs:
                    case["runs"][run] = read_picture(root / "runs" / run, name)
            ok = {}
            for run in runs:
                verdict = judged.get((run, name), {"measures": {}, "notes": ["not evaluated"]})
                case["judged"][run] = {"measures": verdict["measures"], "notes": verdict["notes"], "remarks": verdict.get("remarks", [])}
                # 0: differs, 1: as recorded, 2: as recorded but for what the remarks tell
                ok[run] = 0 if verdict["notes"] else 2 if verdict.get("remarks") else 1
            (out / "cases" / f"{name}.js").write_text("loadCase(" + json.dumps(case, ensure_ascii=False, separators=(",", ":")) + ");\n", encoding="utf-8")
            features = truth.get("features", {})
            tags = [str(v) for k, v in features.items() if k in ("rules", "table_kind", "template", "form", "degrade")] + [truth.get("degrade", "")]
            index.append({"id": name, "group": group, "ok": ok, "tags": " ".join(t for t in tags if t)})
    (out / "index.js").write_text("const RUNS=" + json.dumps(runs) + ";\nconst CASES=" + json.dumps(index, ensure_ascii=False, separators=(",", ":")) + ";\n", encoding="utf-8")
    shutil.copyfile(Path(__file__).parent / "viewer.html", out / "index.html")
    print(f"{len(index)} cases; open {out / 'index.html'}")


if __name__ == "__main__":
    main()
