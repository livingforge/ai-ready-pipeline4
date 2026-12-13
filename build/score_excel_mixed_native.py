"""Score native ARP exports using openpyxl plus explicit layout annotations.

No LLM/OCR service is used. Requires openpyxl. Run export_excel_native first,
then: python build/score_excel_mixed_native.py <export-directory>
The workbook is fixed by the mixed fixture; annotations precede predictions.
"""
import hashlib
import json
import sys
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import ZipFile

import openpyxl
from openpyxl.utils.cell import range_boundaries, get_column_letter


def metric(correct, total):
    return {"correct": correct, "total": total,
            "percent": 100 * correct / total if total else None}


def inside(address, region):
    left, top, right, bottom = range_boundaries(region)
    col, row, _, _ = range_boundaries(address)
    return left <= col <= right and top <= row <= bottom


def score(root):
    root = Path(root)
    source, = (root / "sources").glob("*.xlsx")
    values = openpyxl.load_workbook(source, data_only=True)
    formulas = openpyxl.load_workbook(source, data_only=False)
    extraction = json.loads((root / "extraction.json").read_text(encoding="utf-8"))
    structure = json.loads((root / "structure.json").read_text(encoding="utf-8"))
    # Four logical tables, excluding KPI cards, free text and flowchart lanes.
    layouts = [
        (0, "equipment_by_time", "A8:K13"),
        (1, "decision_matrix", "A3:X17"),
        (1, "exception_rules", "A20:I22"),
        (2, "verification_checklist", "N23:X30"),
    ]
    required_blanks = {0: {"F12", "H13"}}
    # Expected directed links from data to row/column/ancestor headers.
    links = []
    for row in range(11, 14):
        for col in [4, 6, 8, 10]:
            cell = f"{get_column_letter(col)}{row}"
            links.extend((0, cell, header) for header in [
                f"A{row}", f"{get_column_letter(col)}10", "D9" if col < 8 else "H9"])
    for row in range(6, 18):
        for col in [7, 10, 13, 16, 19, 22]:
            letter = get_column_letter(col)
            links.extend((1, f"{letter}{row}", header) for header in [
                f"A{6 + ((row-6)//4)*4}", f"D{6 + ((row-6)//2)*2}",
                f"{get_column_letter(7 + ((col-7)//6)*6)}3", f"{letter}4", f"{letter}5"])
    links.extend((2, f"R{row}", f"N{row}") for row in [25, 27, 29])
    details = []
    all_cells = {}
    for i, sheet in enumerate(values):
        native = next(s for s in extraction["sheets"] if s["name"] == sheet.title)
        actual = {c["address"]: c for c in native["cells"]}
        expected = {c.coordinate: c.value for row in sheet for c in row if c.value is not None}
        expected.update({a: "" for a in required_blanks.get(i, set())})
        all_cells[i] = expected
        failures = [{"address": a, "expected": v, "actual": actual.get(a)}
                    for a, v in expected.items() if a not in actual or actual[a]["value"] != v]
        gold_merges = {str(m) for m in sheet.merged_cells.ranges}
        actual_merges = set(native["merges"])
        formula_gold = {c.coordinate: c.value[1:] for row in formulas.worksheets[i]
                        for c in row if c.data_type == "f"}
        details.append({"sheet": sheet.title,
                        "cell_values": metric(len(expected)-len(failures), len(expected)),
                        "failures": failures,
                        "merges": metric(len(gold_merges & actual_merges), len(gold_merges)),
                        "extra_merges": sorted(actual_merges-gold_merges),
                        "formula_text": metric(sum(actual.get(a, {}).get("formula") == f
                                                   for a, f in formula_gold.items()), len(formula_gold))})
    predicted = [e for e in structure["elements"] if e["kind"] == "table"]
    table_results = []
    for i, name, region in layouts:
        required = {a for a in all_cells[i] if inside(a, region)}
        candidates = [{c["address"] for c in e["cells"]
                       if c["address"] in all_cells[i]}
                      for e in predicted if e["sheet"] == values.worksheets[i].title]
        table_results.append({"table": name, "range": region,
                              "sheet": values.worksheets[i].title,
                              "required_cells": sorted(required), "exact": required in candidates})
    predicted_links = set()
    for e in structure["elements"]:
        i = values.sheetnames.index(e["sheet"])
        local = {c["id"]: c["address"] for c in e.get("cells", [])}
        for c in e.get("cells", []):
            for header in c.get("headers", []):
                if header in local:
                    predicted_links.add((i, c["address"], local[header]))
    annotated_data = {(i, c) for i, c, _ in links}
    scored_links = {link for link in predicted_links if link[:2] in annotated_data}
    xdr = "{http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing}"
    drawing = "{http://schemas.openxmlformats.org/drawingml/2006/main}"
    shape_texts = []
    picture_anchors = []
    picture_count = 0
    with ZipFile(source) as archive:
        for name in archive.namelist():
            if name.startswith("xl/drawings/drawing") and name.endswith(".xml"):
                xml = ET.fromstring(archive.read(name))
                picture_count += len(list(xml.iter(xdr + "pic")))
                for anchor in xml:
                    if anchor.find(xdr + "pic") is not None:
                        picture_anchors.append((name, {
                            "kind": anchor.tag.split("}")[-1],
                            **{point.tag.split("}")[-1]: {v.tag.split("}")[-1]: int(v.text) for v in point}
                               for point in anchor if point.tag in [xdr + "from", xdr + "to"]}
                        }))
                for shape in xml.iter(xdr + "sp"):
                    text = "".join(t.text or "" for t in shape.iter(drawing + "t"))
                    if text:
                        shape_texts.append(text)
    # Search only extracted content, excluding filenames, warnings and provenance.
    visuals = [v for s in extraction["sheets"] for v in s.get("drawings", [])]
    output_texts = [v["text"] for v in visuals if v["kind"] in ["shape", "connector"]]
    actual_anchors = [(v["part"], v["anchor"]) for v in visuals if v["kind"] == "picture"]
    assets = extraction["assets"]
    asset_hits = sum((root / "assets" / a["path"]).is_file() and
                     hashlib.sha256((root / "assets" / a["path"]).read_bytes()).hexdigest() == a["sha256"] for a in assets)
    totals = {key: metric(sum(s[key]["correct"] for s in details), sum(s[key]["total"] for s in details))
              for key in ["cell_values", "merges", "formula_text"]}
    totals.update({
        "logical_tables": metric(sum(t["exact"] for t in table_results), len(layouts)),
        "predicted_tables": len(predicted),
        "header_links": metric(len(set(links) & predicted_links), len(set(links))),
        "extra_header_links_on_annotated_data": len(scored_links-set(links)),
        "shape_texts": metric(sum(t in output_texts for t in shape_texts), len(shape_texts)),
        "image_anchors": metric(sum(a in actual_anchors for a in picture_anchors), len(picture_anchors)),
        "asset_integrity": metric(asset_hits, len(assets)),
        "picture_placements_in_source": picture_count,
        "exported_assets": len(extraction["assets"]),
    })
    report = {"llm_used": False, "ocr_used": False, "parser": extraction["parser"],
              "source_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
              "oracle": "openpyxl values/merges/formulas; explicit table and header annotations; DrawingML text and picture anchors",
              "summary": totals, "sheets": details, "tables": table_results,
              "expected_header_links": links, "expected_shape_texts": shape_texts,
              "limitations": ["One synthetic mixed workbook, not a real-world accuracy estimate.",
                              "Native rules only; unassigned structure is counted as missing, not a wrong guess.",
                              "Formula caches are read, not recalculated.",
                              "Visual text recovery scores content only, not position or flow semantics.",
                              "OCR is not evaluated. Header precision covers only the annotated data cells."]}
    (root / "mixed-report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(totals, ensure_ascii=True, indent=2))


if __name__ == "__main__":
    score(sys.argv[1])
