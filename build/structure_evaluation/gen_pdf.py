"""Writes the PDF corpus: documents of headings, paragraphs, tables and
figures, each made into a PDF by one of five producers, with a record of
what it shows.

    python build/structure_evaluation/gen_pdf.py OUT [--only PRODUCER] [--category CATEGORY] [--scale 0.1]

Producers:
    rl      drawn directly (reportlab): every rule style, two columns,
            tables side by side, figures drawn on the page
    (rl and edge also write "prose": running text whose paragraphs are set
    apart by a gap, by a first line standing in, or by nothing but a short
    last line; set flush left or to both edges; with short lines one under
    another (an address) and list items that wrap; and "columns": such text
    in two columns, its paragraphs running on from the foot of one into the
    next. The edge ones have no tags.)
    edge    HTML printed by Microsoft Edge (tagged, or untagged)
    word    the same HTML opened and exported by Word
    excel   a worksheet exported by Excel
    scan    a page of an rl document as a picture of the page (150-300 dpi,
            with noise, blur, skew or JPEG marks): read by OCR alone

writes OUT/pdf/docs/ID.pdf and OUT/pdf/truth/ID.json. Every document is
written from its ID alone. Needs reportlab, PyMuPDF, Pillow, numpy,
openpyxl, the Windows fonts, Edge and desktop Word and Excel.
"""

import argparse
import html
import io
import json
import random
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import corpus_common as cc
import holdout_words as hw  # noqa: E402
import diagrams  # noqa: E402

EDGE = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"
RULES = ["grid"] * 4 + ["grid_fill"] * 3 + ["hlines", "booktabs", "none", "zebra", "dashed"]
HEAD_FILLS = ["D9D9D9", "DDEBF7", "E2EFDA", "FFF2CC"]
SINGLE = cc.TABLE_KINDS
# Tables whose cells are told by how they are filled, not by black lines:
#   whitelines  every cell filled, white lines between the cells
#   tiles       every cell a filled box of its own, a white gap between them
#   bands       every other column tinted, no line
#   blankgrid   a black grid some of whose merged cells are empty
SHADED = {"rl": ["whitelines", "bands", "blankgrid"], "edge": ["tiles", "bands", "blankgrid"]}
TINTS = ["F2F2F2", "EAF1FB", "EEF5E9", "FBF3E0", "F3ECF7"]
OTHER_KINDS = ["sections", "multilevel", "rowgroup2", "numeric", "checklist", "appform", "crosstab", "ledger"]
# Short lines one under another, each a text of its own.
ADDRESSES = [
    ["〒100-0005 東京都千代田区丸の内一丁目1番1号", "株式会社サンプル商事 情報システム部", "担当 山田 太郎", "電話 03-1234-5678"],
    ["2026年4月1日", "情報システム部 基盤グループ", "部長 佐藤 花子"],
    ["発行元 東都物産株式会社 経営企画室", "〒530-0001 大阪府大阪市北区梅田二丁目2番2号", "問い合わせ窓口 support@example.co.jp"],
    ["文書番号 DOC-2026-0412", "版数 第3版", "承認 2026年3月25日", "配布先 関係各部"],
]


# ---------------------------------------------------------------------------
# Documents
# ---------------------------------------------------------------------------


def make_doc(rng, category, producer):
    """The blocks of a document, in the order they are read."""
    doc = {
        "category": category, "producer": producer, "columns": 1, "landscape": False,
        "font": rng.choice(list(cc.FONTS)), "size": rng.choice([9, 10, 10.5, 11, 12]),
        "rules": rng.choice(RULES), "head_fill": rng.choice(HEAD_FILLS),
        "furniture": producer == "rl" and rng.random() < 0.3,
        "title": rng.choice(cc.DOC_TITLES),
    }
    if producer == "excel":
        doc["rules"] = rng.choice(["grid", "grid", "grid_fill", "grid_fill", "hlines", "none"])
    pool = list(cc.SENTENCES)
    rng.shuffle(pool)
    headings = rng.sample(cc.HEADINGS, len(cc.HEADINGS))
    blocks = [("title", doc["title"])]
    counter = {"h": 0, "t": 0}

    def heading():
        counter["h"] += 1
        blocks.append(("heading", f"{counter['h']}. {headings.pop()}"))

    def para(low=1, high=3):
        size = rng.randrange(low, high + 1)
        if len(pool) >= size:
            picked = [pool.pop() for _ in range(size)]
            blocks.append(("para", "".join(t + (" " if ord(t[0]) < 128 else "") for t in picked).strip()))

    def table(kind, **limits):
        t = cc.make_table(rng, kind, **limits)
        counter["t"] += 1
        if t["title"]:
            t["title"] = f"表{counter['t']} {t['title']}"
        return t

    if category == "text":
        for _ in range(rng.randrange(2, 5)):
            heading()
            for _ in range(rng.randrange(1, 3)):
                para(2, 4)
            if rng.random() < 0.4:
                marks = rng.choice([["・", "・", "・"], ["(1) ", "(2) ", "(3) "], ["a. ", "b. ", "c. "]])
                items = rng.sample(cc.LONG, 3)
                blocks.append(("list", [m + i for m, i in zip(marks, items)]))
    elif category in SINGLE:
        if rng.random() < 0.7:
            heading()
        if rng.random() < 0.7:
            para()
        blocks.append(("table", table(category)))
        if rng.random() < 0.6:
            para()
    elif category == "vertical":
        # Set top to bottom, the lines right to left.
        doc["vertical"] = True
        japanese = [t for t in pool if ord(t[0]) >= 128]
        for _ in range(rng.randrange(2, 4)):
            if rng.random() < 0.7:
                heading()
            for _ in range(rng.randrange(1, 3)):
                size = rng.randrange(1, 3)
                if len(japanese) >= size:
                    blocks.append(("para", "".join(japanese.pop() for _ in range(size))))
    elif category == "shaded":
        doc["rules"] = rng.choice(SHADED[producer])
        doc["gap"] = rng.choice([1.5, 2, 3, 4, 6])
        doc["tint"] = rng.choice(TINTS)
        if rng.random() < 0.7:
            heading()
        if rng.random() < 0.7:
            para()
        # Tables of the kinds the hold-out corpus is made of too: those of
        # this corpus alone are told by their texts however they are ruled.
        kind = rng.choice([k for k in SINGLE if k != "longtext"] + OTHER_KINDS + OTHER_KINDS)
        if kind in OTHER_KINDS:
            t = hw.BUILDERS[kind](rng)
            counter["t"] += 1
            if t["title"]:
                t["title"] = f"表{counter['t']} {t['title']}"
        else:
            t = table(kind)
        if doc["rules"] == "blankgrid":
            blank_cells(rng, t)
        blocks.append(("table", t))
        if rng.random() < 0.6:
            para()
    elif category == "multi":
        for _ in range(rng.randrange(2, 4)):
            if rng.random() < 0.6:
                heading()
            if rng.random() < 0.6:
                para(1, 2)
            blocks.append(("table", table(rng.choice(SINGLE), max_rows=7)))
        if rng.random() < 0.5:
            para(1, 2)
    elif category == "twocol":
        doc["columns"] = 2
        doc["size"] = min(doc["size"], 10.5)
        placed = False
        for _ in range(rng.randrange(3, 6)):
            heading()
            for _ in range(rng.randrange(1, 3)):
                para(2, 3)
            if not placed and rng.random() < 0.4:
                placed = True
                blocks.append(("table", table(rng.choice(["simple", "matrix", "form"]), max_cols=3, max_rows=6)))
    elif category == "longtable":
        heading()
        para()
        blocks.append(("table", table("simple", max_rows=90, min_rows=50)))
        para()
    elif category == "sidebyside":
        heading()
        para()
        blocks.append(("row", [table(rng.choice(["simple", "matrix", "form"]), max_cols=3, max_rows=6) for _ in range(2)]))
        para()
    elif category == "landscape":
        doc["landscape"] = True
        heading()
        t = table("matrix", max_cols=13, max_rows=9)
        blocks.append(("table", t))
        para()
    elif category == "prose":
        doc["prose"] = {"paragraphs": rng.choice(["gap", "indent", "tight"]), "align": rng.choice(["left", "left", "both"])}
        doc["size"] = min(doc["size"], 11)
        if rng.random() < 0.6:
            blocks.append(("lines", rng.choice(ADDRESSES)))
        for _ in range(rng.randrange(2, 4)):
            heading()
            for _ in range(rng.randrange(1, 4)):
                para(1, 4)
            if rng.random() < 0.5:
                marks = rng.choice([["・", "・", "・"], ["(1) ", "(2) ", "(3) "], ["※", "※", "※"]])
                first, then = rng.sample(cc.LONG, 3), rng.sample(cc.LONG, 3)
                blocks.append(("list", [m + a + "。" + (b + "。" if rng.random() < 0.7 else "") for m, a, b in zip(marks, first, then)]))
        if rng.random() < 0.4:
            blocks.append(("lines", rng.choice(ADDRESSES)))
    elif category == "columns":
        # Running text in two short columns: paragraphs run on from the
        # foot of one into the next.
        doc["columns"] = 2
        doc["size"] = min(doc["size"], 10.5)
        doc["column_height"] = rng.choice([150, 180, 210])
        doc["prose"] = {"paragraphs": rng.choice(["gap", "indent", "tight"]), "align": rng.choice(["left", "left", "both"])}
        while len(pool) >= 3:
            if rng.random() < 0.25:
                heading()
            para(2, 3)
    elif category == "figure":
        heading()
        para()
        blocks.append(("figure", diagrams.TEMPLATES[rng.choice(list(diagrams.TEMPLATES))](rng)))
        para()
    else:
        raise ValueError(category)
    doc["blocks"] = blocks
    return doc


def blank_cells(rng, t):
    """Empties cells of the body of the table and merges them, as the boxes
    of a form still to be filled in are: one to three runs of two or three
    cells along a row, or two down a column."""
    grid, rows, cols = t["grid"], len(t["grid"]), len(t["grid"][0])
    taken = cc.covered(t) | {(r, c) for r, c, _, _ in t["merges"]}
    keys = t["key_cols"] or 1
    for _ in range(rng.randrange(1, 4)):
        rs, cs = rng.choice([(1, 2), (1, 2), (1, 3), (2, 1)])
        if rows - t["header_rows"] < rs or cols - keys < cs:
            continue
        r, c = rng.randrange(t["header_rows"], rows - rs + 1), rng.randrange(keys, cols - cs + 1)
        cells = {(r + i, c + j) for i in range(rs) for j in range(cs)}
        if cells & taken or any(grid[i][0] == "合計" for i, _ in cells):
            continue
        for i, j in cells:
            grid[i][j] = ""
        taken |= cells
        t["merges"].append([r, c, rs, cs])
    t["merges"].sort()


def truth_of(doc, name):
    texts, tables, figures = [], [], []
    for kind, body in doc["blocks"]:
        if kind in ("title", "heading", "para"):
            texts.append({"role": kind, "text": body})
        elif kind == "list":
            texts += [{"role": "list", "text": item} for item in body]
        elif kind == "lines":
            texts += [{"role": "line", "text": line} for line in body]
        elif kind in ("table", "row"):
            for t in [body] if kind == "table" else body:
                if t["title"]:
                    texts.append({"role": "caption", "text": t["title"], "table": len(tables)})
                tables.append({k: v for k, v in t.items() if k != "total"} | {"rules": doc["rules"], "beside": kind == "row"})
                if doc["rules"] == "bands" and t["merges"] and not doc.get("tagged"):
                    # No line and no tag tells which cells are merged.
                    tables[-1]["unjudged"] = sorted(set(t.get("unjudged", [])) | {"merges"})
                if t["note"]:
                    texts.append({"role": "note", "text": t["note"], "table": len(tables) - 1})
        elif kind == "figure":
            figures.append({**diagrams.expected(body), "boxes": False, "template": body["template"]})
    features = {k: doc[k] for k in ("rules", "font", "size", "columns", "landscape", "furniture")}
    features.update({k: doc[k] for k in ("tagged", "dpi", "degrade", "gap", "vertical") if k in doc})
    features.update(doc.get("prose", {}))
    return {"id": name, "source": "pdf", "producer": doc["producer"], "category": doc["category"], "features": features, "texts": texts, "tables": tables, "figures": figures}


# ---------------------------------------------------------------------------
# Drawn directly
# ---------------------------------------------------------------------------

_registered = set()


def rl_fonts(name):
    from reportlab.pdfbase import pdfmetrics
    from reportlab.pdfbase.ttfonts import TTFont

    regular, bold, index, _ = cc.FONTS[name]
    for key, file in ((name, regular), (name + "-b", bold)):
        if key not in _registered:
            pdfmetrics.registerFont(TTFont(key, cc.FONT_DIR + file, subfontIndex=index))
            _registered.add(key)
    return name, name + "-b"


def rl_table(t, doc, avail, rng, repeat=False):
    from reportlab.lib import colors
    from reportlab.lib.enums import TA_CENTER, TA_LEFT, TA_RIGHT
    from reportlab.lib.styles import ParagraphStyle
    from reportlab.pdfbase.pdfmetrics import stringWidth
    from reportlab.platypus import Paragraph, Table

    font, bold = rl_fonts(doc["font"])
    size, rules = doc["size"] - (1 if len(t["grid"][0]) > 8 else 0), doc["rules"]
    grid, hidden = t["grid"], cc.covered(t)
    spans = {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
    rows, cols = len(grid), len(grid[0])
    pad = 4 if rules not in ("none", "zebra") else 8
    kinds = t.get("kinds", [""] * cols)
    head_bold = rules in ("none", "booktabs") or rng.random() < 0.4
    widths = [20.0] * cols
    for r in range(rows):
        for c in range(cols):
            if spans.get((r, c), (1, 1))[1] == 1 and grid[r][c]:
                widths[c] = max(widths[c], stringWidth(grid[r][c], bold if head_bold else font, size) + 2 * pad + 2)
    widths = [min(w, avail * 0.42) for w in widths]
    if sum(widths) > avail:
        widths = [w * avail / sum(widths) for w in widths]
    data = []
    for r in range(rows):
        line = []
        for c in range(cols):
            if (r, c) in hidden or not grid[r][c]:
                line.append("")
                continue
            head = r < t["header_rows"] or (t["kind"] == "form" and c % 2 == 0)
            align = TA_CENTER if head and t["kind"] != "form" else TA_RIGHT if kinds[c] in ("int", "money", "percent", "no") else TA_LEFT
            style = ParagraphStyle("c", fontName=bold if head and head_bold else font, fontSize=size, leading=size * 1.25, alignment=align, wordWrap="CJK")
            line.append(Paragraph(html.escape(grid[r][c]), style))
        data.append(line)
    made = Table(data, colWidths=widths, repeatRows=t["header_rows"] if repeat else 0)
    black = colors.black
    fill = colors.HexColor("#" + doc["head_fill"])
    cmd = [("VALIGN", (0, 0), (-1, -1), "MIDDLE"), ("LEFTPADDING", (0, 0), (-1, -1), pad), ("RIGHTPADDING", (0, 0), (-1, -1), pad), ("TOPPADDING", (0, 0), (-1, -1), 2), ("BOTTOMPADDING", (0, 0), (-1, -1), 3)]
    for (r, c), (rs, cs) in spans.items():
        cmd.append(("SPAN", (c, r), (c + cs - 1, r + rs - 1)))
    header = t["header_rows"]
    labels = [("BACKGROUND", (c, 0), (c, -1), fill) for c in range(0, cols, 2)] if t["kind"] == "form" else []
    if rules in ("grid", "grid_fill", "dashed"):
        width = rng.choice([0.4, 0.6, 1.0])
        if rules == "dashed":
            cmd += [("INNERGRID", (0, 0), (-1, -1), 0.5, black, None, (2, 2)), ("BOX", (0, 0), (-1, -1), 0.8, black)]
        else:
            cmd.append(("GRID", (0, 0), (-1, -1), width, black))
        if rules == "grid_fill":
            cmd += [("BACKGROUND", (0, 0), (-1, header - 1), fill)] if header else labels
    elif rules == "hlines":
        cmd += [("LINEABOVE", (0, 0), (-1, 0), 0.6, black), ("LINEBELOW", (0, 0), (-1, -1), 0.6, black)]
    elif rules == "booktabs":
        cmd += [("LINEABOVE", (0, 0), (-1, 0), 1.2, black), ("LINEBELOW", (0, -1), (-1, -1), 1.2, black)]
        if header:
            cmd.append(("LINEBELOW", (0, header - 1), (-1, header - 1), 0.6, black))
    elif rules == "zebra":
        cmd += [("BACKGROUND", (0, 0), (-1, header - 1), fill)] if header else labels
        cmd += [("BACKGROUND", (0, r), (-1, r), colors.HexColor("#F2F2F2")) for r in range(header + 1, rows, 2)]
    elif rules == "blankgrid":
        cmd.append(("GRID", (0, 0), (-1, -1), rng.choice([0.4, 0.6, 1.0]), black))
    elif rules == "whitelines":
        tint = colors.HexColor("#" + doc["tint"])
        cmd += [("BACKGROUND", (0, 0), (-1, -1), tint), ("INNERGRID", (0, 0), (-1, -1), doc["gap"], colors.white)]
        cmd += [("BACKGROUND", (0, 0), (-1, header - 1), fill)] if header else labels
    elif rules == "bands":
        tint = colors.HexColor("#" + doc["tint"])
        cmd += [("BACKGROUND", (c, 0), (c, -1), tint) for c in range(1 - cols % 2 if doc["gap"] > 2 else 1, cols, 2)]
    made.setStyle(cmd)
    made.hAlign = "LEFT"
    return made, sum(widths)


def rl_figure(spec, font, scale):
    from reportlab.lib import colors
    from reportlab.platypus import Flowable

    W, H = spec["size"]

    class Figure(Flowable):
        def __init__(self):
            super().__init__()
            self.width, self.height = W * scale, H * scale
            self.hAlign = "LEFT"

        def draw(self):
            c = self.canv
            c.saveState()
            c.scale(scale, scale)
            size = 14

            def path(points, close=True):
                p = c.beginPath()
                p.moveTo(points[0][0], H - points[0][1])
                for x, y in points[1:]:
                    p.lineTo(x, H - y)
                if close:
                    p.close()
                return p

            for s in spec["shapes"]:
                x0, y0, x1, y1 = s["box"]
                w, h = x1 - x0, y1 - y0
                cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
                stroke = 0 if s.get("outline") is False else 1
                fill = 1 if s.get("fill") else 0
                c.setLineWidth(1.5)
                c.setStrokeColor(colors.HexColor("#" + s.get("line", "000000")))
                if fill:
                    c.setFillColor(colors.HexColor("#" + s["fill"]))
                g = s["geometry"]
                if g == "rect":
                    c.rect(x0, H - y1, w, h, stroke=stroke, fill=fill)
                elif g == "roundRect":
                    c.roundRect(x0, H - y1, w, h, min(h / 2, 22), stroke=stroke, fill=fill)
                elif g == "ellipse":
                    c.ellipse(x0, H - y1, x1, H - y0, stroke=stroke, fill=fill)
                elif g == "diamond":
                    c.drawPath(path([(cx, y0), (x1, cy), (cx, y1), (x0, cy)]), stroke=stroke, fill=fill)
                elif g == "parallelogram":
                    k = h * 0.35
                    c.drawPath(path([(x0 + k, y0), (x1, y0), (x1 - k, y1), (x0, y1)]), stroke=stroke, fill=fill)
                elif g == "hexagon":
                    k = h * 0.4
                    c.drawPath(path([(x0 + k, y0), (x1 - k, y0), (x1, cy), (x1 - k, y1), (x0 + k, y1), (x0, cy)]), stroke=stroke, fill=fill)
                elif g == "can":
                    cap = h * 0.15
                    p = c.beginPath()
                    p.moveTo(x0, H - (y0 + cap))
                    p.lineTo(x0, H - (y1 - cap))
                    p.arcTo(x0, H - y1, x1, H - (y1 - 2 * cap), 180, 180)
                    p.lineTo(x1, H - (y0 + cap))
                    c.drawPath(p, stroke=1, fill=0)
                    c.ellipse(x0, H - (y0 + 2 * cap), x1, H - y0, stroke=1, fill=0)
                c.setFillColor(colors.black)
                c.setFont(font, size)
                if s.get("frame"):
                    c.drawString(x0 + 12, H - (y0 + 10 + size), s["text"])
                else:
                    middle = cy + (h * 0.15 if g == "can" else 0)
                    c.drawCentredString(cx, H - middle - size * 0.35, s["text"])
            for line in spec["connectors"]:
                colour = colors.HexColor("#" + line.get("colour", "000000"))
                c.setStrokeColor(colour)
                c.setFillColor(colour)
                c.setLineWidth(1.5)
                c.setDash(*([list(line["dash"])] if line.get("dash") else [[]]))
                c.drawPath(path(line["points"], close=False), stroke=1, fill=0)
                c.setDash([])
                ends = [(line["points"][-1], line["points"][-2])] if line["arrow"] != "none" else []
                if line["arrow"] == "both":
                    ends.append((line["points"][0], line["points"][1]))
                for (tx, ty), (fx, fy) in ends:
                    length = ((tx - fx) ** 2 + (ty - fy) ** 2) ** 0.5 or 1
                    ux, uy = (tx - fx) / length, (ty - fy) / length
                    bx, by = tx - ux * 10, ty - uy * 10
                    c.drawPath(path([(tx, ty), (bx - uy * 4.5, by + ux * 4.5), (bx + uy * 4.5, by - ux * 4.5)]), stroke=0, fill=1)
                if line.get("text"):
                    x, y, anchor = line["text_at"]
                    c.setFillColor(colors.black)
                    c.setFont(font, 12)
                    (c.drawString if anchor == "l" else c.drawCentredString)(x, H - (y + 12), line["text"])
            c.restoreState()

    return Figure()


def render_rl(doc, path, rng):
    from reportlab.lib.pagesizes import A4, landscape
    from reportlab.lib.styles import ParagraphStyle
    from reportlab.platypus import BaseDocTemplate, Frame, FrameBreak, NextPageTemplate, PageTemplate, Paragraph, Spacer, Table

    font, bold = rl_fonts(doc["font"])
    size = doc["size"]
    page = landscape(A4) if doc["landscape"] else A4
    margin = rng.choice([50, 60, 72])
    width, height = page[0] - 2 * margin, page[1] - 2 * margin
    body = ParagraphStyle("body", fontName=font, fontSize=size, leading=size * 1.6, wordWrap="CJK", spaceAfter=size * 0.7)
    styles = {
        "title": ParagraphStyle("title", fontName=bold, fontSize=size + 6, leading=(size + 6) * 1.4, spaceAfter=size, alignment=rng.choice([0, 1])),
        "heading": ParagraphStyle("heading", fontName=bold, fontSize=size + 2, leading=(size + 2) * 1.5, spaceBefore=size * 0.6, spaceAfter=size * 0.4),
        "para": body,
        "list": ParagraphStyle("list", parent=body, leftIndent=size, spaceAfter=size * 0.2),
        "caption": ParagraphStyle("caption", fontName=font, fontSize=size, leading=size * 1.3, spaceBefore=size * 0.4, spaceAfter=3),
        "note": ParagraphStyle("note", fontName=font, fontSize=size - 1, leading=size * 1.3, spaceBefore=3, spaceAfter=size * 0.8),
    }

    prose = doc.get("prose")
    if prose:
        # Paragraphs told apart by a first line standing in, or by nothing.
        apart = {"gap": {}, "indent": {"firstLineIndent": size, "spaceAfter": 0}, "tight": {"spaceAfter": 0}}[prose["paragraphs"]]
        styles["para"] = ParagraphStyle("para", parent=body, alignment=4 if prose["align"] == "both" else 0, **apart)
        styles["list"] = ParagraphStyle("list", parent=body, leftIndent=size * 2, firstLineIndent=-size, spaceAfter=0)
    styles["line"] = ParagraphStyle("line", parent=body, spaceAfter=0)

    def furniture(canvas, _doc):
        if doc["furniture"]:
            canvas.setFont(font, 8)
            canvas.drawRightString(page[0] - margin, page[1] - margin + 14, doc["title"])
            canvas.drawCentredString(page[0] / 2, margin - 22, f"- {canvas.getPageNumber()} -")

    gap = 24
    column = (width - gap) / 2
    if doc["columns"] == 2:
        head = 46
        # Columns as tall as the page, or as short as the document says.
        tall = min(doc.get("column_height", height), height - head)
        foot = page[1] - margin - head - tall
        first = [Frame(margin, page[1] - margin - head, width, head, 0, 0, 0, 0), Frame(margin, foot, column, tall, 0, 0, 0, 0), Frame(margin + column + gap, foot, column, tall, 0, 0, 0, 0)]
        tall = min(doc.get("column_height", height), height)
        foot = page[1] - margin - tall
        later = [Frame(margin, foot, column, tall, 0, 0, 0, 0), Frame(margin + column + gap, foot, column, tall, 0, 0, 0, 0)]
        templates = [PageTemplate("first", first, onPage=furniture), PageTemplate("later", later, onPage=furniture)]
        avail = column
    else:
        templates = [PageTemplate("page", [Frame(margin, margin, width, height, 0, 0, 0, 0)], onPage=furniture)]
        avail = width
    story = []
    for kind, content in doc["blocks"]:
        if kind == "title":
            story.append(Paragraph(html.escape(content), styles["title"]))
            if doc["columns"] == 2:
                story += [NextPageTemplate("later"), FrameBreak()]
        elif kind in ("heading", "para"):
            story.append(Paragraph(html.escape(content), styles[kind]))
        elif kind == "list":
            story += [Paragraph(html.escape(item), styles["list"]) for item in content]
            story.append(Spacer(1, size * 0.5))
        elif kind == "lines":
            story += [Paragraph(html.escape(line), styles["line"]) for line in content]
            story.append(Spacer(1, size * 0.8))
        elif kind == "table":
            if content["title"]:
                story.append(Paragraph(html.escape(content["title"]), styles["caption"]))
            story.append(rl_table(content, doc, avail, rng, repeat=doc["category"] == "longtable")[0])
            if content["note"]:
                story.append(Paragraph(html.escape(content["note"]), styles["note"]))
            else:
                story.append(Spacer(1, size))
        elif kind == "row":
            cells, widths = [], []
            for t in content:
                inner, w = rl_table(t, doc, (avail - 30) / 2, rng)
                stack = ([Paragraph(html.escape(t["title"]), styles["caption"])] if t["title"] else []) + [inner]
                if t["note"]:
                    stack.append(Paragraph(html.escape(t["note"]), styles["note"]))
                cells.append(stack)
                widths.append(max(w, (avail - 30) / 2 if t["title"] or t["note"] else w) + 30)
            outer = Table([cells], colWidths=widths)
            outer.setStyle([("VALIGN", (0, 0), (-1, -1), "TOP"), ("LEFTPADDING", (0, 0), (-1, -1), 0), ("RIGHTPADDING", (0, 0), (-1, -1), 30)])
            outer.hAlign = "LEFT"
            story += [outer, Spacer(1, size)]
        elif kind == "figure":
            W, H = content["size"]
            story += [rl_figure(content, font, min(1.0, avail / W, 420 / H) * 0.75), Spacer(1, size)]
    BaseDocTemplate(str(path), pagesize=page, pageTemplates=templates, title=doc["title"]).build(story)


# ---------------------------------------------------------------------------
# HTML, printed by Edge and by Word
# ---------------------------------------------------------------------------


def html_table(t, doc):
    rules, fill = doc["rules"], "#" + doc["head_fill"]
    grid, hidden = t["grid"], cc.covered(t)
    spans = {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
    rows, cols, header = len(grid), len(grid[0]), t["header_rows"]
    kinds = t.get("kinds", [""] * cols)
    pad = "2px 6px" if rules not in ("none", "zebra") else "2px 12px"
    out = ['<table cellspacing="0" style="border-collapse:collapse;margin:0 0 4px 0;%s">' % ("border:1.5px solid #000;" if rules == "dashed" else "")]
    if rules == "tiles":
        out = ['<table style="border-collapse:separate;border-spacing:%spx;margin:0 0 4px 0">' % doc["gap"]]
    for r in range(rows):
        if r == 0 and header:
            out.append("<thead>")
        out.append("<tr>")
        for c in range(cols):
            if (r, c) in hidden:
                continue
            rs, cs = spans.get((r, c), (1, 1))
            head = r < header or (t["kind"] == "form" and c % 2 == 0)
            style = [f"padding:{pad}", "font-weight:%s" % ("bold" if head and rules in ("none", "booktabs") else "normal")]
            style.append("text-align:%s" % ("center" if head and t["kind"] != "form" else "right" if kinds[c] in ("int", "money", "percent", "no") else "left"))
            if rules in ("grid", "grid_fill", "blankgrid"):
                style.append("border:1px solid #000")
            elif rules == "tiles":
                style.append("background:%s" % (fill if head else "#" + doc["tint"]))
            elif rules == "bands" and c % 2 == 1:
                style.append("background:#" + doc["tint"])
            elif rules == "dashed":
                style.append("border:1px dashed #444")
            elif rules == "hlines":
                style.append("border-top:1px solid #000;border-bottom:1px solid #000")
            elif rules == "booktabs":
                if r == 0:
                    style.append("border-top:2px solid #000")
                if r + rs == rows:
                    style.append("border-bottom:2px solid #000")
                elif header and r + rs == header:
                    style.append("border-bottom:1px solid #000")
            if rules in ("grid_fill", "zebra") and head:
                style.append(f"background:{fill}")
            elif rules == "zebra" and r > header and (r - header) % 2 == 1:
                style.append("background:#F2F2F2")
            if len(grid[r][c]) <= 14:
                style.append("white-space:nowrap")
            tag = "th" if r < header else "td"
            span = (f' rowspan="{rs}"' if rs > 1 else "") + (f' colspan="{cs}"' if cs > 1 else "")
            out.append(f'<{tag}{span} style="{";".join(style)}">{html.escape(grid[r][c]) or "&nbsp;"}</{tag}>')
        out.append("</tr>")
        if header and r == header - 1:
            out.append("</thead>")
    out.append("</table>")
    return "".join(out)


def render_html(doc):
    family = cc.FONTS[doc["font"]][3]
    size = doc["size"]
    page = "A4 landscape" if doc["landscape"] else "A4"
    out = [
        f'<!DOCTYPE html><html lang="ja"><head><meta charset="utf-8"><title>{html.escape(doc["title"])}</title><style>',
        f"@page {{ size: {page}; margin: 18mm; }} body {{ font-family: '{family}'; font-size: {size}pt; line-height: 1.6; {'writing-mode: vertical-rl;' if doc.get('vertical') else ''} }}",
        f"h1 {{ font-size: {size + 6}pt; }} h2 {{ font-size: {size + 2}pt; margin: 10px 0 4px 0; }} p {{ margin: 0 0 8px 0; }}",
        f"p.cap {{ margin: 6px 0 3px 0; }} p.note {{ margin: 0 0 10px 0; font-size: {size - 1}pt; }} p.item {{ margin: 0 0 2px 1em; }}",
        "</style></head><body>",
    ]
    prose = doc.get("prose")
    if prose:
        apart = {"gap": "", "indent": "margin:0;text-indent:1em;", "tight": "margin:0;"}[prose["paragraphs"]]
        out.insert(-1, f"p {{ {apart}{'text-align:justify;' if prose['align'] == 'both' else ''} }} p.item {{ margin: 0 0 0 2em; text-indent: -1em; text-align: left; }}")
        out.insert(-1, "p.line { margin: 0; text-indent: 0; text-align: left; } div.lines { margin: 0 0 8px 0; }")

    def one(t):
        parts = []
        if t["title"]:
            parts.append(f'<p class="cap">{html.escape(t["title"])}</p>')
        parts.append(html_table(t, doc))
        if t["note"]:
            parts.append(f'<p class="note">{html.escape(t["note"])}</p>')
        return "".join(parts)

    for kind, content in doc["blocks"]:
        if kind == "title":
            out.append(f"<h1>{html.escape(content)}</h1>")
            if doc["columns"] == 2:
                out.append('<div style="column-count:2;column-gap:24px">')
        elif kind == "heading":
            out.append(f"<h2>{html.escape(content)}</h2>")
        elif kind == "para":
            out.append(f"<p>{html.escape(content)}</p>")
        elif kind == "list":
            out += [f'<p class="item">{html.escape(item)}</p>' for item in content]
        elif kind == "lines":
            out.append('<div class="lines">' + "".join(f'<p class="line">{html.escape(line)}</p>' for line in content) + "</div>")
        elif kind == "table":
            out.append(one(content))
        elif kind == "row":
            out.append('<div style="display:flex;gap:36px;align-items:flex-start">' + "".join(f"<div>{one(t)}</div>" for t in content) + "</div>")
    if doc["columns"] == 2:
        out.append("</div>")
    out.append("</body></html>")
    return "\n".join(out)


def edge_print(job):
    source, target, tagged, profile = job
    command = [EDGE, "--headless", "--disable-gpu", "--no-pdf-header-footer", f"--user-data-dir={profile}", f"--print-to-pdf={target}"]
    if not tagged:
        command.append("--disable-pdf-tagging")
    subprocess.run(command + [source.as_uri()], capture_output=True, timeout=120)
    return target.exists()


# ---------------------------------------------------------------------------
# A worksheet, exported by Excel
# ---------------------------------------------------------------------------


def render_xlsx(doc, path):
    import openpyxl
    from openpyxl.styles import Alignment, Border, Font, PatternFill, Side
    from openpyxl.utils import get_column_letter

    family = cc.FONTS[doc["font"]][3]
    rules, size = doc["rules"], doc["size"]
    book = openpyxl.Workbook()
    sheet = book.active
    sheet.title = "Sheet1"
    thin = Side(style="thin", color="000000")
    widths = {}
    wide = max([len(b[1]["grid"][0]) for b in doc["blocks"] if b[0] == "table"] + [6])
    row = 2

    def measure(text):
        return sum(2 if ord(ch) > 0x2E7F else 1.1 for ch in text) + 3

    for kind, content in doc["blocks"]:
        if kind in ("title", "heading", "para"):
            cell = sheet.cell(row, 2, content)
            cell.font = Font(name=family, size=size + (5 if kind == "title" else 2 if kind == "heading" else 0), bold=kind != "para")
            if kind == "para":
                sheet.merge_cells(start_row=row, start_column=2, end_row=row, end_column=1 + wide)
                cell.alignment = Alignment(wrap_text=True, vertical="top")
                doc.setdefault("_wrapped", []).append((row, content))
            row += 2 if kind != "heading" else 1
        elif kind == "table":
            t = content
            if t["title"]:
                sheet.cell(row, 2, t["title"]).font = Font(name=family, size=size)
                row += 1
            grid, header = t["grid"], t["header_rows"]
            kinds = t.get("kinds", [""] * len(grid[0]))
            spans = {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
            for r, line in enumerate(grid):
                for c, text in enumerate(line):
                    cell = sheet.cell(row + r, 2 + c)
                    head = r < header or (t["kind"] == "form" and c % 2 == 0)
                    if text:
                        numeric = kinds[c] in ("int", "no") and not head and text.isdigit()
                        cell.value = int(text) if numeric else text
                        if spans.get((r, c), (1, 1))[1] == 1:
                            widths[c] = max(widths.get(c, 6), measure(text) * size / 10)
                    cell.font = Font(name=family, size=size, bold=head and rules == "none")
                    cell.alignment = Alignment(horizontal="center" if head and t["kind"] != "form" else "right" if kinds[c] in ("int", "money", "percent", "no") else "left", vertical="center")
                    if rules in ("grid", "grid_fill"):
                        cell.border = Border(left=thin, right=thin, top=thin, bottom=thin)
                    elif rules == "hlines":
                        cell.border = Border(top=thin, bottom=thin)
                    if rules == "grid_fill" and head:
                        cell.fill = PatternFill("solid", fgColor=doc["head_fill"])
            for (r, c), (rs, cs) in spans.items():
                sheet.merge_cells(start_row=row + r, start_column=2 + c, end_row=row + r + rs - 1, end_column=2 + c + cs - 1)
            row += len(grid)
            if t["note"]:
                sheet.cell(row, 2, t["note"]).font = Font(name=family, size=size - 1)
                row += 1
            row += 1
    sheet.column_dimensions["A"].width = 2
    for c in range(wide):
        sheet.column_dimensions[get_column_letter(2 + c)].width = widths.get(c, 10)
    total = sum(widths.get(c, 10) for c in range(wide))
    for at, content in doc.pop("_wrapped", []):
        lines = max(1, -(-int(measure(content) * size / 10) // max(10, int(total))))
        sheet.row_dimensions[at].height = lines * size * 1.5 + 2
    sheet.page_setup.orientation = "landscape" if doc["landscape"] else "portrait"
    sheet.page_setup.paperSize = 9
    sheet.sheet_properties.pageSetUpPr = openpyxl.worksheet.properties.PageSetupProperties(fitToPage=True)
    sheet.page_setup.fitToWidth = 1
    sheet.page_setup.fitToHeight = 0
    book.save(path)


OFFICE = r"""
param([string]$List)
$ErrorActionPreference = 'Stop'
$jobs = Get-Content -LiteralPath $List -Encoding UTF8 | ForEach-Object { ,($_ -split "`t") }
$word = $null; $excel = $null
try {
    foreach ($job in $jobs) {
        [string]$app = $job[0]; [string]$source = $job[1]; [string]$target = $job[2]
        if (Test-Path -LiteralPath $target) { continue }
        try {
            if ($app -eq 'word') {
                if ($null -eq $word) { $word = New-Object -ComObject Word.Application; $word.Visible = $false; $word.DisplayAlerts = 0 }
                $document = $word.Documents.Open($source, $false, $true)
                $document.ExportAsFixedFormat($target, 17)
                $document.Close(0)
            } else {
                if ($null -eq $excel) { $excel = New-Object -ComObject Excel.Application; $excel.Visible = $false; $excel.DisplayAlerts = $false }
                $book = $excel.Workbooks.Open($source, 0, $true)
                $book.ExportAsFixedFormat(0, $target)
                $book.Close($false)
            }
        } catch { Write-Output "FAILED $source $_" }
    }
} finally {
    if ($word) { $word.Quit() }
    if ($excel) { $excel.Quit() }
}
"""


# ---------------------------------------------------------------------------
# A page as a picture of the page
# ---------------------------------------------------------------------------


def scan(source, target, rng, doc):
    import fitz
    import numpy as np
    from PIL import Image, ImageFilter

    pdf = fitz.open(source)
    if pdf.page_count != 1:
        return False
    dpi = rng.choice([150, 200, 200, 300])
    kind = rng.choice(["clean", "clean", "noise", "blur", "skew", "jpeg", "gray"])
    page = pdf[0]
    pix = page.get_pixmap(dpi=dpi)
    image = Image.frombytes("RGB", (pix.width, pix.height), pix.samples)
    quality = 90
    if kind == "noise":
        noise = np.random.default_rng(rng.randrange(1 << 30)).normal(0, rng.uniform(8, 14), (pix.height, pix.width, 1))
        image = Image.fromarray(np.clip(np.asarray(image).astype(float) + noise, 0, 255).astype("uint8"))
    elif kind == "blur":
        image = image.filter(ImageFilter.GaussianBlur(rng.uniform(0.6, 1.0) * dpi / 150))
    elif kind == "skew":
        image = image.rotate(rng.choice([-1, 1]) * rng.uniform(0.5, 1.5), resample=Image.BICUBIC, fillcolor=(255, 255, 255))
    elif kind == "jpeg":
        quality = rng.randrange(30, 55)
    elif kind == "gray":
        image = Image.fromarray((np.asarray(image.convert("L")).astype(float) * 0.7 + 60).astype("uint8")).convert("RGB")
    if doc.get("marked"):
        # Read with a pen in hand: bands of a marker over lines of the
        # text, rings and ticks in red or blue.
        from PIL import ImageDraw

        pen = ImageDraw.Draw(image, "RGBA")
        grey = np.asarray(image.convert("L"))
        rows = np.flatnonzero((grey < 128).sum(axis=1) > pix.width * 0.03)
        unit = dpi / 72
        for _ in range(rng.randrange(2, 6)):
            y = int(rng.choice(list(rows))) if len(rows) else pix.height // 2
            x0 = rng.randrange(int(pix.width * 0.1), int(pix.width * 0.55))
            x1 = x0 + rng.randrange(int(pix.width * 0.1), int(pix.width * 0.35))
            high = rng.uniform(5, 8) * unit
            pen.rectangle((x0, y - high, x1, y + high), fill=rng.choice([(255, 240, 60, 110), (255, 150, 200, 100), (120, 230, 140, 100), (130, 200, 255, 100)]))
        for _ in range(rng.randrange(1, 4)):
            y = int(rng.choice(list(rows))) if len(rows) else pix.height // 2
            x = rng.randrange(int(pix.width * 0.15), int(pix.width * 0.8))
            colour = rng.choice([(205, 30, 40, 255), (30, 60, 190, 255)])
            if rng.random() < 0.6:
                w, hh = rng.uniform(18, 40) * unit, rng.uniform(7, 10) * unit
                pen.ellipse((x - w, y - hh, x + w, y + hh), outline=colour, width=max(2, round(1.2 * unit)))
            else:
                pen.line([(x - 6 * unit, y), (x - 2 * unit, y + 6 * unit), (x + 8 * unit, y - 9 * unit)], fill=colour, width=max(2, round(1.2 * unit)))
        kind = kind + "+marked" if kind != "clean" else "marked"
    data = io.BytesIO()
    image.save(data, "JPEG", quality=quality)
    out = fitz.open()
    sheet = out.new_page(width=page.rect.width, height=page.rect.height)
    sheet.insert_image(sheet.rect, stream=data.getvalue())
    out.save(target)
    doc.update(dpi=dpi, degrade=kind)
    return True


# ---------------------------------------------------------------------------

PLAN = {
    "rl": [("text", 12)] + [(k, 14) for k in SINGLE] + [("multi", 25), ("twocol", 20), ("longtable", 12), ("sidebyside", 15), ("landscape", 10), ("figure", 30), ("prose", 45), ("columns", 25), ("shaded", 48)],
    "edge": [("text", 6)] + [(k, 7) for k in SINGLE] + [("multi", 15), ("twocol", 12), ("longtable", 8), ("sidebyside", 8), ("landscape", 5), ("prose", 35), ("columns", 15), ("shaded", 32), ("vertical", 16)],
    "word": [("text", 5)] + [(k, 5) for k in SINGLE] + [("multi", 12), ("longtable", 6), ("landscape", 4)],
    "excel": [(k, 5) for k in SINGLE] + [("multi", 12), ("landscape", 5)],
    "scan": [("text", 6)] + [(k, 5) for k in SINGLE] + [("multi", 14), ("outlined", 10), ("marked", 24)],
}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--only")
    parser.add_argument("--category", help="write only the documents of this category")
    parser.add_argument("--scale", type=float, default=1.0)
    args = parser.parse_args()
    folder = args.out.resolve() / "pdf"
    docs, truth, build = folder / "docs", folder / "truth", folder / "build"
    for sub in (docs, truth, build):
        sub.mkdir(parents=True, exist_ok=True)
    edge_jobs, office_jobs, pending = [], [], []

    def record(doc, name):
        (truth / f"{name}.json").write_text(json.dumps(truth_of(doc, name), ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")

    for producer, plan in PLAN.items():
        if args.only and producer != args.only:
            continue
        for category, count in plan:
            if args.category and category != args.category:
                continue
            for n in range(1, max(1, round(count * args.scale)) + 1):
                name = f"{producer}-{category}-{n:03}"
                target = docs / f"{name}.pdf"
                if producer == "rl":
                    rng = random.Random(name)
                    doc = make_doc(rng, category, producer)
                    render_rl(doc, target, rng)
                    record(doc, name)
                elif producer == "scan" and category == "outlined":
                    # The letters as outlines: the file holds no text, and is no picture either.
                    import fitz

                    rng = random.Random(name)
                    doc = make_doc(rng, rng.choice(["text", "simple", "totals", "form", "grouped"]), "scan")
                    doc.update(furniture=False, size=max(doc["size"], 10), degrade="outlined", dpi="vector")
                    render_rl(doc, build / f"{name}.pdf", rng)
                    out = fitz.open()
                    for page in fitz.open(build / f"{name}.pdf"):
                        drawn = fitz.open(stream=page.get_svg_image(text_as_path=True).encode("utf-8"), filetype="svg")
                        out.insert_pdf(fitz.open("pdf", drawn.convert_to_pdf()))
                    out.save(target, deflate=True)
                    record(doc, name)
                elif producer == "scan":
                    for attempt in range(8):
                        rng = random.Random(f"{name}/{attempt}")
                        doc = make_doc(rng, rng.choice(SINGLE) if category == "marked" else category, "scan")
                        doc.update(furniture=False, size=max(doc["size"], 10), marked=category == "marked")
                        render_rl(doc, build / f"{name}.pdf", rng)
                        if scan(build / f"{name}.pdf", target, rng, doc):
                            record(doc, name)
                            break
                elif producer in ("edge", "word"):
                    rng = random.Random(name)
                    doc = make_doc(rng, category, producer)
                    source = build / f"{name}.html"
                    source.write_text(render_html(doc), encoding="utf-8")
                    if producer == "edge":
                        doc["tagged"] = rng.random() < 0.5 and category not in ("prose", "columns", "shaded")
                        edge_jobs.append((source, target, doc["tagged"], build / f"edge-profile-{len(edge_jobs) % 4}"))
                    else:
                        doc["tagged"] = True
                        office_jobs.append(("word", source, target))
                    pending.append((doc, name, target))
                else:
                    rng = random.Random(name)
                    doc = make_doc(rng, category, producer)
                    source = build / f"{name}.xlsx"
                    render_xlsx(doc, source)
                    office_jobs.append(("excel", source, target))
                    pending.append((doc, name, target))
    if edge_jobs:
        # One Edge at a time for each profile folder.
        def lane(k):
            return [edge_print(job) for job in edge_jobs[k::4]]

        with ThreadPoolExecutor(4) as pool:
            list(pool.map(lane, range(4)))
    if office_jobs:
        script, listing = build / "office.ps1", build / "office.txt"
        script.write_text(OFFICE, encoding="utf-8-sig")
        listing.write_text("".join(f"{a}\t{s}\t{t}\n" for a, s, t in office_jobs), encoding="utf-8-sig")
        done = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(script), "-List", str(listing)], capture_output=True, text=True)
        print(done.stdout[-2000:], done.stderr[-2000:])
    missing = 0
    for doc, name, target in pending:
        if target.exists():
            record(doc, name)
        else:
            missing += 1
            print("not made:", name)
    print(f"{len(list(docs.glob('*.pdf')))} PDFs in {docs}, {missing} not made")


if __name__ == "__main__":
    main()
