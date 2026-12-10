"""Writes the second hold-out PDF corpus: documents of kinds, by producers
and in ways of storing a page that neither gen_pdf.py nor
gen_holdout_pdf.py writes, with a record of what each shows.

    python build/structure_evaluation/gen_holdout2_pdf.py OUT [--only PRODUCER] [--category CATEGORY] [--scale 0.1]

The first hold-out corpus has been looked at case by case since it was
made, so it tells less than it did whether the structure inference holds
on documents it was not adjusted against. This one is kept unseen: it is
run and counted, and no rule is shaped to it. It differs in

    producers   pdfmake  set by pdfmake (PDFKit), untagged
                qt       a rich text document printed by Qt's PDF writer
                docx     written as a Word document itself (python-docx:
                         Word's headings, lists, borders, tab stops),
                         exported by Word tagged and untagged; some with
                         the text set top to bottom
                fpdf     drawn with fpdf2: double rules, lines that stop
                         short of the next cell, headings on their side
                chrome   pages only a browser sets: text top to bottom,
                         ruby, a news sheet, a paper in two columns,
                         several scripts, tables made of boxes, not of
                         table elements
                xlsx     forms laid out on a sheet of narrow columns
                         ("Excel graph paper"), exported by Excel
                repack   a page stored another way: a scan with the text
                         laid unseen over it, the letters as outlines,
                         the values as form fields, notes pinned over the
                         text, an encrypted file, bold made by drawing
                         every letter twice
                scan     two pages on one sheet, a photocopy, a page
                         photographed on a desk, marked with a pen,
                         folded, upside down
    documents   a specification numbered 1, 1.1, 1.1.1; minutes; a
                contract in articles; a manual with steps, framed notes
                and listings
    tables      holdout2_words.py
    rulings     a double frame, filled cells with gaps between, a frame
                with nothing within, dotted lines between rows, tinted
                columns, a filled heading alone, a line under each cell
    fonts       MS PGothic, MS PMincho, Meiryo UI, Yu Gothic UI, BIZ
                UDPGothic, BIZ UDPMincho, HGP Kyokashotai, HG Seikaishotai,
                UD Digi Kyokasho NP (proportional faces)

writes OUT/pdf/docs/ID.pdf and OUT/pdf/truth/ID.json in the form
evaluate.py reads. Needs PySide6, fpdf2, python-docx, PyMuPDF, numpy,
OpenCV, xlsxwriter, Node with pdfmake (NODE_PATH names its node_modules),
Chrome, the Windows fonts and desktop Word and Excel.
"""

import argparse
import html
import json
import math
import os
import random
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import corpus_common as cc  # noqa: E402  (norm and covered only: no word of it is used)
import holdout2_words as hw  # noqa: E402

FONT_DIR = "C:/Windows/Fonts/"
CHROME = "C:/Program Files/Google/Chrome/Application/chrome.exe"
# name -> (family, (regular file, face in it, PostScript name), (bold file, face, PostScript name))
FONTS = {
    "pgothic": ("MS PGothic", ("msgothic.ttc", 2, "MS-PGothic"), ("msgothic.ttc", 2, "MS-PGothic")),
    "pmincho": ("MS PMincho", ("msmincho.ttc", 1, "MS-PMincho"), ("msmincho.ttc", 1, "MS-PMincho")),
    "meiryoui": ("Meiryo UI", ("meiryo.ttc", 2, "MeiryoUI"), ("meiryob.ttc", 2, "MeiryoUI-Bold")),
    "yuui": ("Yu Gothic UI", ("YuGothM.ttc", 1, "YuGothicUI-Regular"), ("YuGothB.ttc", 1, "YuGothicUI-Bold")),
    "bizp": ("BIZ UDPGothic", ("BIZ-UDGothicR.ttc", 1, "BIZ-UDPGothic"), ("BIZ-UDGothicB.ttc", 1, "BIZ-UDPGothic-Bold")),
    "bizpm": ("BIZ UDPMincho Medium", ("BIZ-UDMinchoM.ttc", 1, "BIZ-UDPMincho-Medium"), ("BIZ-UDMinchoM.ttc", 1, "BIZ-UDPMincho-Medium")),
    "kyokasho": ("HGPKyokashotai", ("HGRKK.TTC", 1, "HGPKyokashotai"), ("HGRKK.TTC", 1, "HGPKyokashotai")),
    "kaisho": ("HGSeikaishotaiPRO", ("HGRSKP.TTF", 0, "HGSeikaishotaiPRO"), ("HGRSKP.TTF", 0, "HGSeikaishotaiPRO")),
    "digi": ("UD Digi Kyokasho NP", ("UDDigiKyokashoN-R.ttc", 1, "UDDigiKyokashoNP"), ("UDDigiKyokashoN-B.ttc", 1, "UDDigiKyokashoNP-Bold")),
}
MONO = ("MS Gothic", ("msgothic.ttc", 0, "MS-Gothic"))
PAPERS = {"a4": (595.28, 841.89), "b5": (515.91, 728.50), "a5": (419.53, 595.28), "letter": (612.0, 792.0)}
TABLE_KINDS = list(hw.BUILDERS)
PROSE = ["spec", "minutes", "contract", "manual"]
# The rulings each producer can draw.
SUPPORTED = {
    "pdfmake": ["grid", "gaps", "outer", "rowdots", "colbands", "headfill"],
    "qt": ["grid", "double", "gaps", "outer", "rowdots", "colbands", "headfill", "underlines"],
    "docx": ["grid", "double", "gaps", "outer", "rowdots", "colbands", "headfill"],
    "fpdf": ["grid", "double", "gaps", "outer", "rowdots", "colbands", "headfill", "underlines"],
    "chrome": ["grid", "double", "gaps", "outer", "rowdots", "colbands", "headfill", "underlines"],
}
# (dark, middle, light) of the colour a document is drawn with.
COLOURS = [("#1f4e79", "#7fa8d1", "#e3edf7"), ("#2e5e3e", "#8fbf9a", "#e6f2e8"), ("#7a3b10", "#d9a06b", "#f8ecdf"), ("#4b3b78", "#a99bd6", "#ece8f7"), ("#444444", "#aaaaaa", "#eeeeee"), ("#7a1f3d", "#d68aa5", "#f9e6ec"), ("#0f5c63", "#7cc0c6", "#e0f3f4")]
CAPTIONS = ["表{n}．{t}", "［表{n}］{t}", "図表{n} {t}", "■{t}", "{t}（表{n}）", "Table {n}. {t}", "表{n}－{t}"]


# ---------------------------------------------------------------------------
# Documents
# ---------------------------------------------------------------------------


def numbered(style, level, counts, word):
    """A heading of `level` (1 to 3) as `style` numbers it."""
    a, b, c = counts
    if style == "dec":
        return [f"{a} {word}", f"{a}.{b} {word}", f"{a}.{b}.{c} {word}"][level - 1]
    if style == "dot":
        return [f"{a}. {word}", f"{a}.{b}. {word}", f"{a}.{b}.{c}. {word}"][level - 1]
    if style == "chapter":
        return [f"第{a}章 {word}", f"第{b}節 {word}", f"({c}) {word}"][level - 1]
    if style == "wide":
        wide = str.maketrans("0123456789", "０１２３４５６７８９")
        return [f"{a}　{word}".translate(wide), f"{a}－{b}　{word}".translate(wide), f"{a}－{b}－{c}　{word}".translate(wide)][level - 1]
    return word


def make_doc(rng, category, producer):
    """The blocks of a document, in the order they are read.

    title, para: a text.  heading: (level, text).
    lines: (texts, align) short lines one under another, each its own text.
    pair: (left lines, right lines) two such blocks side by side.
    list: {ordered: None, "1.", "(1)" or "a.", items: [(text, [texts under it])]}.
    box: (label, text, style) a framed note; style "line" sets the label on
         a line of its own, "inline" at the head of the text.
    code: lines of a listing in a fixed-pitch face.
    table: a table of holdout2_words.
    """
    english = False
    doc = {
        "category": category, "producer": producer, "columns": 1, "landscape": False, "paper": rng.choice(["a4", "a4", "a4", "b5", "a5", "letter"]),
        "font": rng.choice(list(FONTS)), "size": rng.choice([9, 9.5, 10, 10.5, 11]), "rules": "-", "colours": rng.choice(COLOURS),
        "margin": rng.choice([42, 50, 57, 64, 71]), "furniture": None, "title": rng.choice(hw.TITLES[:-2]),
        "prose": {"paragraphs": rng.choice(["gap", "indent"]), "align": rng.choice(["left", "both"])},
        "leading": rng.choice([1.25, 1.4, 1.6]),
    }
    pool = [s for s in hw.SENTENCES if ord(s[0]) >= 128] + rng.sample([s for s in hw.SENTENCES if ord(s[0]) < 128], 2)
    rng.shuffle(pool)
    heads = rng.sample(hw.HEAD_WORDS, 14)
    style = rng.choice(["dec", "dot", "chapter", "wide", "plain"])
    doc["heading_style"] = style
    blocks = [("title", doc["title"])]
    counts = [0, 0, 0]
    counter = {"t": 0}
    spare = hw.LONG_ITEMS + hw.SHORT_ITEMS
    rng.shuffle(spare)

    def heading(level=1):
        counts[level - 1] += 1
        for deeper in range(level, 3):
            counts[deeper] = 0
        blocks.append(("heading", (level, numbered(style, level, counts, heads.pop()))))

    def text(low=1, high=3):
        size = rng.randrange(low, high + 1)
        if len(pool) < size:
            return None
        picked = [pool.pop() for _ in range(size)]
        return "".join(t + (" " if ord(t[0]) < 128 else "") for t in picked).strip()

    def para(low=1, high=3):
        body = text(low, high)
        if body:
            blocks.append(("para", body))

    def table(kind):
        t = hw.BUILDERS[kind](rng) if kind != "actions" else hw.actions(rng)
        counter["t"] += 1
        if t["title"]:
            t["title"] = rng.choice(CAPTIONS).format(n=counter["t"], t=t["title"])
        t["rules"] = rng.choice([r for r in hw.RULES_FOR[kind] if r in SUPPORTED[producer]])
        t["colours"] = doc["colours"]
        if doc["rules"] == "-":
            doc["rules"] = t["rules"]
        if len(t["grid"][0]) > 9:
            doc["landscape"] = True
        blocks.append(("table", t))
        return t

    def listing(kind=None, count=None, nest=False):
        kind = kind or rng.choice(["bullet", "1.", "(1)", "a."])
        items = []
        for _ in range(count or rng.randrange(3, 6)):
            if not spare:
                break
            item = spare.pop()
            under = [spare.pop() for _ in range(rng.randrange(1, 3))] if nest and rng.random() < 0.3 and len(spare) > 4 else []
            items.append((item, under))
        if items:
            blocks.append(("list", {"ordered": None if kind == "bullet" else kind, "items": items}))

    def box():
        body = text(1, 2)
        if body:
            blocks.append(("box", (rng.choice(hw.BOX_LABELS), body, rng.choice(["line", "inline"]))))

    if category in TABLE_KINDS:
        if rng.random() < 0.7:
            heading()
        if rng.random() < 0.7:
            para()
        table(category)
        if rng.random() < 0.6:
            para()
    elif category == "multi":
        for kind in rng.sample([k for k in TABLE_KINDS if k not in ("turned", "gantt") or producer in ("fpdf", "chrome")], rng.randrange(2, 4)):
            if kind == "turned" and producer not in ("fpdf", "chrome", "docx"):
                continue
            if rng.random() < 0.6:
                heading()
            if rng.random() < 0.6:
                para(1, 2)
            table(kind)
        doc["rules"] = "mixed"
        if rng.random() < 0.5:
            para(1, 2)
    elif category == "spec":
        for _ in range(rng.randrange(2, 4)):
            heading(1)
            if rng.random() < 0.6:
                para(1, 2)
            for _ in range(rng.randrange(1, 3)):
                heading(2)
                para(1, 3)
                if rng.random() < 0.4:
                    heading(3)
                    para(1, 2)
                    if rng.random() < 0.5:
                        listing(nest=True)
    elif category == "minutes":
        blocks.clear()
        group = rng.choice(["収穫祭実行委員会", "図書館運営協議会", "大会運営部会", "厨房衛生委員会", "研究室ゼミ", "直売所出荷者会議"])
        doc["title"] = f"第{rng.randrange(2, 40)}回 {group} 議事録"
        blocks.append(("title", doc["title"]))
        people = [hw.person(rng) for _ in range(rng.randrange(3, 7))]
        blocks.append(("lines", ([f"日時：{hw.day(rng)} {rng.randrange(9, 17)}:{rng.choice(['00', '30'])}～", f"場所：{rng.choice(hw.VENUES)}", "出席者：" + "、".join(p.split()[0] for p in people) + "（敬称略）", f"記録：{people[-1]}"], "left")))
        style = doc["heading_style"] = rng.choice(["dot", "wide", "plain"])
        counts[0] = 0
        blocks.append(("heading", (1, numbered(style, 1, [1, 0, 0], "議題"))))
        listing(rng.choice(["1.", "(1)"]), rng.randrange(2, 5))
        blocks.append(("heading", (1, numbered(style, 1, [2, 0, 0], "決定事項"))))
        for _ in range(rng.randrange(1, 4)):
            para(1, 2)
        blocks.append(("heading", (1, numbered(style, 1, [3, 0, 0], "宿題事項"))))
        table("actions")
        blocks.append(("lines", ([f"次回：{hw.day(rng)}（予定）"], "left")))
        blocks.append(("lines", (["以上"], "right")))
    elif category == "contract":
        blocks.clear()
        doc["title"] = rng.choice(["体験農園利用契約書", "施設利用規約", "業務委託契約書", "共同研究契約書", "宿泊に関する約款", "出店契約書"])
        blocks.append(("title", doc["title"]))
        a, b = rng.choice(hw.FARMS + hw.INNS), hw.person(rng)
        blocks.append(("para", f"{a}（以下「甲」という。）と{b}（以下「乙」という。）は、次のとおり契約を締結する。"))
        doc["heading_style"] = "article"
        for n in range(1, rng.randrange(4, 8)):
            blocks.append(("heading", (1, f"第{n}条（{heads.pop()}）")))
            para(1, 2)
            if rng.random() < 0.4:
                listing(rng.choice(["(1)", "1."]), rng.randrange(2, 4), nest=rng.random() < 0.5)
        blocks.append(("para", "本契約の成立を証するため、本書2通を作成し、甲乙それぞれ記名押印のうえ、各1通を保有する。"))
        blocks.append(("lines", ([hw.day(rng)], rng.choice(["right", "left"]))))
        town = rng.choice(hw.TOWNS)
        blocks.append(("pair", ([f"甲　{town}市本町{rng.randrange(1, 9)}丁目{rng.randrange(1, 30)}番地", f"{a}", f"代表 {hw.person(rng)}　印"], [f"乙　{rng.choice(hw.TOWNS)}市緑町{rng.randrange(1, 9)}丁目{rng.randrange(1, 30)}番地", f"{b}　印"])))
    elif category == "manual":
        for _ in range(rng.randrange(2, 4)):
            heading(1)
            para(1, 2)
            listing("1.", rng.randrange(3, 6))
            roll = rng.random()
            if roll < 0.5:
                box()
            elif roll < 0.8:
                lines = rng.sample(hw.CODE_LINES, rng.randrange(2, 5))
                blocks.append(("code", lines))
    else:
        raise ValueError(category)
    if producer in ("pdfmake", "docx") and rng.random() < 0.4:
        number = rng.choice(["{n}/{N}ページ", "- {n} -", "p.{n}", "{n}"]) if producer == "pdfmake" else rng.choice(["{n}ページ", "p.{n}", "{n}"])
        head = rng.choice([None, doc["title"], f"管理番号 {rng.choice('KMRT')}-{rng.randrange(1000, 9999)}", "取扱注意"])
        doc["furniture"] = {"number": number, "header": head, "header_align": rng.choice(["left", "right", "center"]), "number_align": rng.choice(["center", "right"])}
    if doc["landscape"]:
        doc["paper"] = "a4"
    doc["blocks"] = blocks
    return doc


def flat_list(body):
    """The items of a list as they are numbered: (level, marker, text)."""
    out = []
    pattern = body["ordered"]
    for n, (item, under) in enumerate(body["items"]):
        mark = "•" if pattern is None else f"{chr(97 + n)}." if pattern == "a." else pattern.replace("1", str(n + 1))
        out.append((0, mark, item))
        out += [(1, "–", u) for u in under]
    return out


def table_truth(t):
    record = {k: v for k, v in t.items() if k not in ("colours", "fills", "indent", "widths", "blocks", "turned", "notes", "boxes", "place", "tall")}
    record["beside"] = False
    return record


def truth_of(doc, name):
    texts, tables = [], []
    for kind, body in doc["blocks"]:
        if kind in ("title", "para"):
            texts.append({"role": kind, "text": body})
        elif kind == "rich":
            texts.append({"role": "para", "text": body[0]})
        elif kind == "heading":
            texts.append({"role": "heading", "text": body[1]})
        elif kind == "lines":
            texts += [{"role": "line", "text": line} for line in body[0]]
        elif kind == "pair":
            # Two blocks side by side: which is read first is not recorded.
            texts += [{"role": "line", "text": line, "unordered": True} for side in body for line in side]
        elif kind == "list":
            texts += [{"role": "list", "text": item, "marker": mark} for _, mark, item in flat_list(body)]
        elif kind == "box":
            label, text, style = body
            if style == "line":
                texts.append({"role": "line", "text": label})
                texts.append({"role": "para", "text": text})
            else:
                texts.append({"role": "para", "text": f"【{label}】{text}"})
        elif kind == "code":
            texts += [{"role": "line", "text": line} for line in body]
        elif kind == "table":
            t = body
            if t["unit"]:
                texts.append({"role": "line", "text": t["unit"]})
            if t["title"] and not t["below"]:
                texts.append({"role": "caption", "text": t["title"], "table": len(tables)})
            tables.append(table_truth(t))
            if t["merges"] and t["rules"] in ("outer", "rowdots", "colbands", "headfill", "underlines") and not doc.get("tagged"):
                # No line stands about the cells and no tag tells their spans: the page does not show which cells are merged.
                tables[-1]["unjudged"] = sorted(set(tables[-1]["unjudged"]) | {"merges"})
            if t["title"] and t["below"]:
                texts.append({"role": "caption", "text": t["title"], "table": len(tables) - 1})
            for note in t["notes"]:
                texts.append({"role": "note", "text": note, "table": len(tables) - 1})
        elif kind == "extra":
            texts += body
    features = {k: doc[k] for k in ("rules", "font", "size", "columns", "landscape")}
    features["page"] = "landscape" if doc["landscape"] else doc["paper"]
    features["furniture"] = bool(doc["furniture"])
    features.update({k: doc[k] for k in ("tagged", "dpi", "degrade", "stored", "base") if k in doc})
    if doc["category"] in PROSE or doc.get("prose_measured"):
        features.update(doc["prose"])
    record = {"id": name, "source": "pdf", "producer": doc["producer"], "category": doc["category"], "features": features, "texts": texts, "tables": tables, "figures": []}
    if doc["furniture"]:
        f = doc["furniture"]
        patterns = [re.escape(cc.norm(f["number"])).replace(r"\{n\}", r"\d+").replace(r"\{N\}", r"\d+")]
        if f["header"]:
            patterns.append(re.escape(cc.norm(f["header"])))
        record["furniture"] = patterns
    # Letters the pages show that the texts above do not hold: the head of the
    # pages, and the spaces lines are set in with or kept apart by.
    record["also_written"] = "".join(sorted(set(((doc["furniture"] or {}).get("header") or "") + doc.get("also_written", "") + "　  ")))
    return record


# ---------------------------------------------------------------------------
# Rulings
# ---------------------------------------------------------------------------


def ruling(t):
    """How the table is ruled: `h[i]` and `v[j]` are (width in points,
    colour, solid | dotted | double) of the i-th horizontal and the j-th
    vertical line, or None; `fill(r, c)` the colour a cell is filled with,
    `gap` the white space between cells, `short` whether the lines under
    the cells stop short of the next cell, `bold(r, c)` and `ink(r, c)`
    how the text of a cell is written."""
    rows, cols, head, rules = len(t["grid"]), len(t["grid"][0]), t["header_rows"], t["rules"]
    dark, middle, light = t["colours"]
    black = "#000000"
    h, v = [None] * (rows + 1), [None] * (cols + 1)
    fills, gap, short = {}, 0, False
    # Tables without a row of headings have their names down the first column.
    heading = (lambda r, c: r < head) if head else (lambda r, c: c == 0 and t["kind"] == "transposed")
    filled_head = False
    if rules == "grid":
        h = [(0.6, black, "solid")] * (rows + 1)
        v = [(0.6, black, "solid")] * (cols + 1)
        filled_head = t["kind"] in ("calendar", "gantt", "timetable")
    elif rules == "double":
        h = [(0.4, "#666666", "solid")] * (rows + 1)
        v = [(0.4, "#666666", "solid")] * (cols + 1)
        h[0] = h[rows] = v[0] = v[cols] = (2.4, black, "double")
        if head:
            h[head] = (2.4, black, "double")
    elif rules == "gaps":
        gap = 2.5
        fills = {(r, c): (middle if heading(r, c) else light) for r in range(rows) for c in range(cols)}
    elif rules == "outer":
        h[0] = h[rows] = v[0] = v[cols] = (1.0, black, "solid")
        filled_head = True
    elif rules == "rowdots":
        h = [(0.5, black, "dotted")] * (rows + 1)
        h[0] = h[rows] = (0.9, black, "solid")
        if head:
            h[head] = (0.6, black, "solid")
    elif rules == "colbands":
        fills = {(r, c): light for r in range(rows) for c in range(cols) if c % 2 == 1}
        if head:
            h[head] = (0.6, dark, "solid")
    elif rules == "headfill":
        filled_head = True
    elif rules == "underlines":
        gap, short = 5, True
        h = [None] + [(0.6, black, "solid")] * rows
    else:
        raise ValueError(rules)
    if filled_head:
        fills.update({(r, c): light for r in range(rows) for c in range(cols) if heading(r, c)})
    for place, what in t.get("fills", {}).items():
        fills[place] = middle if what == "bar" else light
    return {"h": h, "v": v, "fill": lambda r, c: fills.get((r, c)), "gap": gap, "short": short, "bold": heading, "ink": lambda r, c: black}


def spans(t):
    return {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}


def content_width(doc):
    w, h = PAPERS[doc["paper"]]
    return (h if doc["landscape"] else w) - 2 * doc["margin"]


# ---------------------------------------------------------------------------
# pdfmake
# ---------------------------------------------------------------------------


def pm_table(t, doc):
    rows, cols = len(t["grid"]), len(t["grid"][0])
    rule, hidden, span = ruling(t), cc.covered(t), spans(t)
    size = doc["size"] - (1 if cols > 7 else 0)
    pad = (4 if cols < 9 else 2.5, 2.5)
    body = []
    for r in range(rows):
        row = []
        for c in range(cols):
            if (r, c) in hidden:
                row.append({})
                continue
            cell = {"text": t["grid"][r][c], "alignment": {"l": "left", "r": "right", "c": "center"}[t["aligns"][c]], "fontSize": size}
            if r < t["header_rows"]:
                cell["alignment"] = "center"
            rs, cs = span.get((r, c), (1, 1))
            if rs > 1:
                cell["rowSpan"] = rs
            if cs > 1:
                cell["colSpan"] = cs
            if rule["fill"](r, c):
                cell["fillColor"] = rule["fill"](r, c)
            if rule["bold"](r, c):
                cell["bold"] = True
            if c == 0 and t.get("indent") and t["indent"][r]:
                cell["margin"] = [10 * t["indent"][r], 0, 0, 0]
            row.append(cell)
        body.append(row)

    def line(spec, inner):
        if rule["gap"] and inner:
            return {"w": rule["gap"], "c": "#ffffff", "d": None}
        if spec is None:
            return {"w": 0, "c": "#ffffff", "d": None}
        return {"w": spec[0], "c": spec[1], "d": [1, 1.5] if spec[2] == "dotted" else None}

    node = {
        "table": {"body": body, "headerRows": t["header_rows"], "dontBreakRows": True},
        "rule": {"h": [line(s, 0 < i < rows) for i, s in enumerate(rule["h"])], "v": [line(s, 0 < j < cols) for j, s in enumerate(rule["v"])], "pad": pad},
        "margin": [0, 3, 0, 3],
    }
    if t.get("widths"):
        lines_w = sum(x["w"] for x in node["rule"]["v"])
        room = (content_width(doc) - lines_w - cols * 2 * pad[0]) * (0.98 if t["kind"] in ("irregular", "blankform", "calendar", "timetable") else 0.8)
        node["table"]["widths"] = [round(room * w / sum(t["widths"]), 2) for w in t["widths"]]
    else:
        node["table"]["widths"] = ["auto"] * cols
    return node


def render_pdfmake(doc):
    size, gap = doc["size"], doc["prose"]["paragraphs"] == "gap"
    align = "justify" if doc["prose"]["align"] == "both" else "left"
    content = []

    def para(text, **more):
        node = {"text": text, "alignment": align, "margin": [0, 0, 0, size * 0.7 if gap else 0]}
        if not gap:
            node["leadingIndent"] = size
        node.update(more)
        return node

    for kind, body in doc["blocks"]:
        if kind == "title":
            content.append({"text": body, "fontSize": size + 6, "bold": True, "alignment": "center", "margin": [0, 0, 0, size]})
        elif kind == "heading":
            level, text = body
            content.append({"text": text, "fontSize": size + [3, 1.5, 0.5][level - 1], "bold": True, "margin": [0, size * 0.8, 0, size * 0.4]})
        elif kind == "para":
            content.append(para(body))
        elif kind == "lines":
            content.append({"stack": [{"text": line, "alignment": body[1]} for line in body[0]], "margin": [0, size * 0.3, 0, size * 0.5]})
        elif kind == "pair":
            content.append({"columns": [{"stack": [{"text": line} for line in side], "width": "*"} for side in body], "columnGap": 20, "margin": [0, size, 0, size]})
        elif kind == "list":
            items = [{"stack": [item, {"ul": under, "listType": "circle"}]} if under else item for item, under in body["items"]]
            if body["ordered"] is None:
                node = {"ul": items, "listType": "square" if doc["size"] > 10 else "disc"}
            else:
                node = {"ol": items, "listType": "lower-alpha" if body["ordered"] == "a." else "decimal"}
                if body["ordered"] == "(1)":
                    node["separator"] = ["(", ")"]
            node["margin"] = [size, 2, 0, size * 0.6]
            content.append(node)
        elif kind == "box":
            label, text, style = body
            dark, middle, light = doc["colours"]
            inner = [{"text": label, "bold": True, "color": dark}, {"text": text}] if style == "line" else [{"text": [{"text": f"【{label}】", "bold": True}, text]}]
            frame = doc["margin"] % 3
            one = {"w": 0.8, "c": dark, "d": None}
            none = {"w": 0, "c": "#ffffff", "d": None}
            rule = {"h": [one, one], "v": [one, one], "pad": [6, 4]} if frame == 0 else {"h": [none, none], "v": [{"w": 3, "c": dark, "d": None}, none], "pad": [6, 4]} if frame == 1 else {"h": [none, none], "v": [none, none], "pad": [6, 4]}
            cell = {"stack": inner}
            if frame == 2:
                cell["fillColor"] = light
            content.append({"table": {"body": [[cell]], "widths": ["*"]}, "rule": rule, "margin": [0, 4, 0, 6]})
        elif kind == "code":
            none = {"w": 0, "c": "#ffffff", "d": None}
            content.append({"table": {"body": [[{"stack": [{"text": line, "font": "mono", "fontSize": size - 1, "preserveLeadingSpaces": True} for line in body], "fillColor": "#f0f0f0"}]], "widths": ["*"]}, "rule": {"h": [none, none], "v": [none, none], "pad": [6, 4]}, "margin": [0, 4, 0, 6]})
        elif kind == "table":
            t = body
            caption = {"text": t["title"], "bold": doc["margin"] % 2 == 0, "alignment": "left" if doc["margin"] % 4 < 2 else "center", "fontSize": size, "margin": [0, 3, 0, 2]} if t["title"] else None
            if t["unit"]:
                content.append({"text": t["unit"], "alignment": "right", "fontSize": size - 1})
            if caption and not t["below"]:
                content.append(caption)
            content.append(pm_table(t, doc))
            if caption and t["below"]:
                content.append(caption)
            for note in t["notes"]:
                content.append({"text": note, "fontSize": size - 1})
            content.append({"text": "", "margin": [0, 0, 0, size * 0.6]})
    w, h = PAPERS[doc["paper"]]
    m = doc["margin"]
    dd = {
        "pageSize": {"width": h if doc["landscape"] else w, "height": w if doc["landscape"] else h}, "pageMargins": [m, m, m, m],
        "defaultStyle": {"font": "main", "fontSize": size, "lineHeight": doc["leading"] / 1.17}, "content": content,
    }
    if doc["furniture"]:
        f = doc["furniture"]
        dd["furniture"] = {"header": f["header"], "headerAlign": f["header_align"], "number": f["number"], "numberAlign": f["number_align"]}
    _, regular, bold = FONTS[doc["font"]]

    def face(spec):
        return [FONT_DIR + spec[0], spec[2]] if spec[0].lower().endswith("ttc") else FONT_DIR + spec[0]

    fonts = {"main": {"normal": face(regular), "bold": face(bold), "italics": face(regular), "bolditalics": face(bold)}, "mono": {"normal": face(MONO[1]), "bold": face(MONO[1]), "italics": face(MONO[1]), "bolditalics": face(MONO[1])}}
    return {"fonts": fonts, "dd": dd}


def run_pdfmake(jobs, build):
    """jobs: [(doc, target)]."""
    listing = build / "pdfmake-jobs.json"
    listing.write_text(json.dumps([dict(render_pdfmake(doc), out=str(target)) for doc, target in jobs], ensure_ascii=False), encoding="utf-8")
    done = subprocess.run(["node", str(Path(__file__).with_name("holdout2_pdfmake.js")), str(listing)], capture_output=True, text=True, encoding="utf-8")
    if done.returncode:
        print(done.stderr[-3000:])


# ---------------------------------------------------------------------------
# HTML, for Qt's rich text and for Chrome
# ---------------------------------------------------------------------------

E = html.escape


def css_line(spec):
    if spec is None:
        return "0px none #fff"
    width, colour, kind = spec
    # Qt's rich text takes whole pixels only (a point at the 72 dpi it prints at).
    return f"{3 if kind == 'double' else 1}px {kind} {colour}"


def html_table(t, doc, flavour):
    """The table as an HTML table: every line a border of the cells beside it."""
    rows, cols = len(t["grid"]), len(t["grid"][0])
    rule, hidden, span = ruling(t), cc.covered(t), spans(t)
    size = doc["size"] - (1 if cols > 7 else 0)
    pad = 4 if cols < 9 else 2
    separate = bool(rule["gap"])
    total = sum(t["widths"]) if t.get("widths") else None
    share = 96 if t["kind"] in ("irregular", "blankform", "calendar", "timetable") else 78
    attrs = f'cellpadding="{pad}" cellspacing="{rule["gap"] if separate else 0}"'
    style = f"font-size:{size}pt;" + ("border-collapse:separate;" if separate else "border-collapse:collapse;")
    if flavour == "chrome":
        style += f"border-spacing:{rule['gap']}pt;" if separate else ""
        style += "margin:3pt 0;"
    # Qt's rich text counts a width in pixels of 1/96 inch.
    room = content_width(doc) * share / 100 * (96 / 72 if flavour == "qt" else 1)
    out = [f'<table {attrs} style="{style}"' + ((f' width="{room:.0f}"' if flavour == "qt" else f' width="{share}%"') if total else "") + ">"]
    for r in range(rows):
        out.append("<tr>")
        for c in range(cols):
            if (r, c) in hidden:
                continue
            rs, cs = span.get((r, c), (1, 1))
            css = []
            if not separate:
                css += [f"border-top:{css_line(rule['h'][r])}", f"border-bottom:{css_line(rule['h'][r + rs])}", f"border-left:{css_line(rule['v'][c])}", f"border-right:{css_line(rule['v'][c + cs])}"]
            elif rule["short"]:
                css.append(f"border-bottom:{css_line(rule['h'][r + rs])}")
            if rule["fill"](r, c):
                css.append(f"background-color:{rule['fill'](r, c)}")
            if rule["bold"](r, c):
                css.append("font-weight:bold")
            align = "center" if r < t["header_rows"] else {"l": "left", "r": "right", "c": "center"}[t["aligns"][c]]
            css.append(f"text-align:{align}")
            if flavour == "chrome":
                css.append(f"padding:{pad}pt")
            if c == 0 and t.get("indent") and t["indent"][r]:
                css.append(f"padding-left:{pad + 12 * t['indent'][r]}pt")
            text = E(t["grid"][r][c]).replace("\n", "<br>")
            if flavour == "qt" and total and 0 < len(text) <= 12 and "<br>" not in text:
                css.append("white-space:nowrap")
            if t.get("turned") and r < t["header_rows"] and c > 0:
                css.append("vertical-align:bottom")
                text = f'<span style="writing-mode:vertical-rl">{text}</span>'
            width = f' width="{room * sum(t["widths"][c:c + cs]) / total - 2 * pad:.0f}"' if total and flavour == "qt" else ""
            if total and flavour == "chrome" and r == 0 and cs == 1:
                css.append(f"width:{100 * sum(t['widths'][c:c + cs]) / total:.2f}%")
            out.append(f'<td{width} align="{align}"' + (f' rowspan="{rs}"' if rs > 1 else "") + (f' colspan="{cs}"' if cs > 1 else "") + f' style="{";".join(css)}">{text}</td>')
        out.append("</tr>")
    out.append("</table>")
    return "".join(out)


def render_html(doc, flavour):
    """The body of the document as HTML both Qt's rich text and Chrome set."""
    size, gap = doc["size"], doc["prose"]["paragraphs"] == "gap"
    align = "justify" if doc["prose"]["align"] == "both" else "left"
    lead = round(doc["leading"] * 100)
    dark, middle, light = doc["colours"]
    p = f"line-height:{lead}%; text-align:{align}; margin-top:0; margin-bottom:{size * 0.7 if gap else 0:.1f}pt;" + ("" if gap else f"text-indent:{size}pt;")
    out = []
    for kind, body in doc["blocks"]:
        if kind == "title":
            out.append(f'<p style="font-size:{size + 6}pt; font-weight:bold; text-align:center; margin-top:0; margin-bottom:{size}pt">{E(body)}</p>')
        elif kind == "heading":
            level, text = body
            out.append(f'<p style="font-size:{size + [3, 1.5, 0.5][level - 1]}pt; font-weight:bold; margin-top:{size * 0.8:.1f}pt; margin-bottom:{size * 0.4:.1f}pt">{E(text)}</p>')
        elif kind == "para":
            out.append(f'<p style="{p}">{E(body)}</p>')
        elif kind == "lines":
            out += [f'<p style="line-height:{lead}%; text-align:{body[1]}; margin-top:0; margin-bottom:0">{E(line)}</p>' for line in body[0]]
            out.append(f'<p style="font-size:{size * 0.5:.1f}pt; margin:0">&nbsp;</p>')
        elif kind == "pair":
            cells = "".join('<td width="50%" valign="top" style="border:0px none #fff">' + "".join(f'<p style="margin:0; line-height:{lead}%">{E(line)}</p>' for line in side) + "</td>" for side in body)
            out.append(f'<table width="100%" cellspacing="0" cellpadding="0" style="margin-top:{size}pt; border-collapse:collapse"><tr>{cells}</tr></table>')
        elif kind == "rich":
            out.append(f'<p style="{p}">{body[1]}</p>')
        elif kind == "list" and body["ordered"] == "[1]":
            out += [f'<p style="line-height:{lead}%; margin:0 0 2pt 2.2em; text-indent:-2.2em">[{n}] {E(item)}</p>' for n, (item, _) in enumerate(body["items"], 1)]
        elif kind == "list":
            tag = "ul" if body["ordered"] is None else "ol"
            kind_css = {"1.": "decimal", "(1)": "decimal", "a.": "lower-alpha", None: "disc"}[body["ordered"]]
            items = "".join(f'<li style="line-height:{lead}%">{E(item)}' + ("<ul>" + "".join(f'<li style="line-height:{lead}%">{E(u)}</li>' for u in under) + "</ul>" if under else "") + "</li>" for item, under in body["items"])
            out.append(f'<{tag} style="list-style-type:{kind_css}; margin-top:2pt; margin-bottom:{size * 0.6:.1f}pt">{items}</{tag}>')
        elif kind == "box":
            label, text, style = body
            inner = f'<p style="margin:0; font-weight:bold; color:{dark}">{E(label)}</p><p style="margin:0; line-height:{lead}%">{E(text)}</p>' if style == "line" else f'<p style="margin:0; line-height:{lead}%"><b>【{E(label)}】</b>{E(text)}</p>'
            frame = doc["margin"] % 3
            css = f"border:0.8pt solid {dark}" if frame == 0 else f"border-left:3pt solid {dark}" if frame == 1 else f"background-color:{light}"
            out.append(f'<table width="100%" cellspacing="0" cellpadding="6" style="border-collapse:collapse; margin-top:4pt; margin-bottom:6pt"><tr><td style="{css}">{inner}</td></tr></table>')
        elif kind == "code":
            lines = "".join(f'<p style="margin:0; font-family:\'{MONO[0]}\'; font-size:{size - 1}pt; white-space:pre">{E(line)}</p>' for line in body)
            out.append(f'<table width="100%" cellspacing="0" cellpadding="6" style="border-collapse:collapse; margin-top:4pt; margin-bottom:6pt"><tr><td style="background-color:#f0f0f0; border:0px none #fff">{lines}</td></tr></table>')
        elif kind == "table":
            t = body
            caption = f'<p style="margin-top:3pt; margin-bottom:2pt; text-align:{"left" if doc["margin"] % 4 < 2 else "center"};' + ("font-weight:bold" if doc["margin"] % 2 == 0 else "") + f'">{E(t["title"])}</p>' if t["title"] else ""
            if t["unit"]:
                out.append(f'<p style="margin:0; text-align:right; font-size:{size - 1}pt">{E(t["unit"])}</p>')
            if not t["below"]:
                out.append(caption)
            out.append(html_boxes(t, doc) if t.get("boxes") else html_table(t, doc, flavour))
            if t["below"]:
                out.append(caption)
            out += [f'<p style="margin:0; font-size:{size - 1}pt">{E(note)}</p>' for note in t["notes"]]
            out.append(f'<p style="font-size:{size * 0.6:.1f}pt; margin:0">&nbsp;</p>')
        elif kind == "html":
            out.append(body)
    return "\n".join(out)


QT = {}


def render_qt(doc, target):
    """Prints the document as Qt's rich text engine sets it."""
    from PySide6.QtCore import QMarginsF, QSizeF
    from PySide6.QtGui import QFont, QGuiApplication, QPageLayout, QPageSize, QPdfWriter, QTextDocument

    if "app" not in QT:
        QT["app"] = QGuiApplication.instance() or QGuiApplication([])
    text = QTextDocument()
    font = QFont(FONTS[doc["font"]][0])
    font.setPointSizeF(doc["size"])
    text.setDefaultFont(font)
    text.setDocumentMargin(0)
    writer = QPdfWriter(str(target))
    w, h = PAPERS[doc["paper"]]
    writer.setPageSize(QPageSize(QSizeF(w, h), QPageSize.Unit.Point))
    writer.setPageOrientation(QPageLayout.Orientation.Landscape if doc["landscape"] else QPageLayout.Orientation.Portrait)
    m = doc["margin"]
    writer.setPageMargins(QMarginsF(m, m, m, m), QPageLayout.Unit.Point)
    writer.setResolution(72)
    writer.setTitle(doc["title"])
    # Laid out for the writer: a point is a pixel of it.
    text.documentLayout().setPaintDevice(writer)
    text.setHtml(render_html(doc, "qt"))
    text.setPageSize(QSizeF(writer.width(), writer.height()))
    text.print_(writer)
    del writer


# ---------------------------------------------------------------------------
# Word documents written as Word writes them
# ---------------------------------------------------------------------------


def render_docx(doc, path):
    from docx import Document
    from docx.enum.section import WD_ORIENT
    from docx.enum.table import WD_TABLE_ALIGNMENT
    from docx.enum.text import WD_ALIGN_PARAGRAPH, WD_TAB_ALIGNMENT
    from docx.oxml import OxmlElement
    from docx.oxml.ns import qn
    from docx.shared import Pt, RGBColor

    family, size = FONTS[doc["font"]][0], doc["size"]
    gap = doc["prose"]["paragraphs"] == "gap"
    both = doc["prose"]["align"] == "both"
    dark, middle, light = doc["colours"]
    d = Document()
    section = d.sections[0]
    w, h = PAPERS[doc["paper"]]
    if doc["landscape"]:
        w, h = h, w
        section.orientation = WD_ORIENT.LANDSCAPE
    section.page_width, section.page_height = Pt(w), Pt(h)
    section.left_margin = section.right_margin = section.top_margin = section.bottom_margin = Pt(doc["margin"])
    if doc.get("vertical"):
        direction = OxmlElement("w:textDirection")
        direction.set(qn("w:val"), "tbRl")
        section._sectPr.append(direction)

    def face(run, name=family, points=size, bold=False, colour=None):
        run.font.name = name
        fonts = run._element.get_or_add_rPr().get_or_add_rFonts()
        for key in ("w:eastAsia", "w:ascii", "w:hAnsi", "w:cs"):
            fonts.set(qn(key), name)
        run.font.size = Pt(points)
        run.font.bold = bold
        run.font.color.rgb = RGBColor.from_string((colour or "#000000")[1:].upper())

    def paragraph(text="", style=None, points=size, bold=False, align=None, before=0, after=0, target=None, name=family, colour=None):
        para = (target or d).add_paragraph(style=style)
        if text:
            face(para.add_run(text), name, points, bold, colour)
        fmt = para.paragraph_format
        fmt.space_before, fmt.space_after, fmt.line_spacing = Pt(before), Pt(after), doc["leading"]
        if align:
            para.alignment = {"left": WD_ALIGN_PARAGRAPH.LEFT, "right": WD_ALIGN_PARAGRAPH.RIGHT, "center": WD_ALIGN_PARAGRAPH.CENTER, "justify": WD_ALIGN_PARAGRAPH.JUSTIFY}[align]
        return para

    def edge(parent, tag, spec, white=False):
        el = OxmlElement(f"w:{tag}")
        if white:
            el.set(qn("w:val"), "single"), el.set(qn("w:sz"), "24"), el.set(qn("w:color"), "FFFFFF")
        elif spec is None:
            el.set(qn("w:val"), "nil")
        else:
            width, colour, kind = spec
            el.set(qn("w:val"), {"solid": "single", "dotted": "dotted", "double": "double"}[kind])
            el.set(qn("w:sz"), str(max(2, round((width / 3 if kind == "double" else width) * 8))))
            el.set(qn("w:color"), colour[1:].upper())
        el.set(qn("w:space"), "0")
        parent.append(el)

    def shade(tc_pr, colour):
        el = OxmlElement("w:shd")
        el.set(qn("w:val"), "clear"), el.set(qn("w:color"), "auto"), el.set(qn("w:fill"), colour[1:].upper())
        tc_pr.append(el)

    def boxed(para, frame):
        """A paragraph of a framed note: a frame, a bar at its left, or a tint."""
        p_pr = para._p.get_or_add_pPr()
        if frame == 2:
            shade(p_pr, light)
            return
        borders = OxmlElement("w:pBdr")
        for tag in (("top", "left", "bottom", "right") if frame == 0 else ("left",)):
            el = OxmlElement(f"w:{tag}")
            el.set(qn("w:val"), "single"), el.set(qn("w:sz"), "6" if frame == 0 else "24"), el.set(qn("w:space"), "4"), el.set(qn("w:color"), dark[1:].upper())
            borders.append(el)
        p_pr.append(borders)

    def add_table(t):
        rows, cols = len(t["grid"]), len(t["grid"][0])
        rule, span = ruling(t), spans(t)
        points = size - (1 if cols > 7 else 0)
        table = d.add_table(rows=rows, cols=cols)
        table.alignment = WD_TABLE_ALIGNMENT.LEFT if doc["margin"] % 4 < 2 else WD_TABLE_ALIGNMENT.CENTER
        table.autofit = not t.get("widths")
        owner = {}
        for (r, c), (rs, cs) in span.items():
            table.cell(r, c).merge(table.cell(r + rs - 1, c + cs - 1))
            owner.update({(r + i, c + j): (r, c) for i in range(rs) for j in range(cs)})
        room = content_width(doc) * (0.97 if t["kind"] in ("irregular", "blankform", "calendar", "timetable") else 0.8)
        for r in range(rows):
            for c in range(cols):
                if owner.get((r, c), (r, c)) != (r, c):
                    continue
                cell = table.cell(r, c)
                para = cell.paragraphs[0]
                lines = t["grid"][r][c].split("\n")
                for n, line in enumerate(lines):
                    run = para.add_run(line)
                    face(run, points=points, bold=bool(rule["bold"](r, c)))
                    if n < len(lines) - 1:
                        run.add_break()
                para.paragraph_format.space_after = para.paragraph_format.space_before = Pt(0)
                align = "center" if r < t["header_rows"] else {"l": "left", "r": "right", "c": "center"}[t["aligns"][c]]
                para.alignment = {"left": WD_ALIGN_PARAGRAPH.LEFT, "right": WD_ALIGN_PARAGRAPH.RIGHT, "center": WD_ALIGN_PARAGRAPH.CENTER}[align]
                if c == 0 and t.get("indent") and t["indent"][r]:
                    para.paragraph_format.left_indent = Pt(12 * t["indent"][r])
                if t.get("turned") and r < t["header_rows"] and c > 0:
                    direction = OxmlElement("w:textDirection")
                    direction.set(qn("w:val"), "tbRlV")
                    cell._tc.get_or_add_tcPr().append(direction)
        # Every cell of the grid, those a merge runs on into too, has the lines about it.
        for r, tr in enumerate(table._tbl.tr_lst):
            at = 0
            for tc in tr.tc_lst:
                tc_pr = tc.get_or_add_tcPr()
                wide = int(tc_pr.gridSpan.val) if tc_pr.gridSpan is not None else 1
                c0, c1 = at, at + wide
                at = c1
                top_row, left_col = owner.get((r, c0), (r, c0))
                rs, _ = span.get((top_row, left_col), (1, 1))
                borders = OxmlElement("w:tcBorders")
                white = bool(rule["gap"]) and not rule["short"]
                edge(borders, "top", rule["h"][r] if r == top_row else None, white)
                edge(borders, "left", rule["v"][c0], white)
                edge(borders, "bottom", rule["h"][r + 1] if r == top_row + rs - 1 else None, white)
                edge(borders, "right", rule["v"][c1], white)
                tc_pr.append(borders)
                if rule["fill"](top_row, left_col):
                    shade(tc_pr, rule["fill"](top_row, left_col))
                if t.get("widths"):
                    width = OxmlElement("w:tcW")
                    width.set(qn("w:w"), str(round(room * sum(t["widths"][c0:c1]) / sum(t["widths"]) * 20))), width.set(qn("w:type"), "dxa")
                    tc_pr.append(width)

    numbers = iter(range(1, 1000))
    for kind, body in doc["blocks"]:
        if kind == "title":
            paragraph(body, points=size + 6, bold=True, align="center", after=size)
        elif kind == "heading":
            level, text = body
            para = d.add_heading(level=level)
            face(para.add_run(text), points=size + [3, 1.5, 0.5][level - 1], bold=True)
            para.paragraph_format.space_before, para.paragraph_format.space_after = Pt(size * 0.8), Pt(size * 0.4)
        elif kind == "para":
            para = paragraph(body, align="justify" if both else "left", after=size * 0.7 if gap else 0)
            if not gap:
                para.paragraph_format.first_line_indent = Pt(size)
        elif kind == "lines":
            for n, line in enumerate(body[0]):
                paragraph(line, align=body[1], after=size * 0.5 if n == len(body[0]) - 1 else 0)
        elif kind == "pair":
            left, right = body
            for n in range(max(len(left), len(right))):
                para = paragraph((left[n] if n < len(left) else "") + "\t" + (right[n] if n < len(right) else ""), before=size if n == 0 else 0)
                para.paragraph_format.tab_stops.add_tab_stop(Pt(content_width(doc) * 0.52), WD_TAB_ALIGNMENT.LEFT)
        elif kind == "list":
            style = "List Bullet" if body["ordered"] is None else "List Number"
            for n, (item, under) in enumerate(body["items"]):
                para = paragraph(item, style=style)
                if style == "List Number" and n == 0:
                    restart_numbering(d, para, next(numbers))
                elif style == "List Number":
                    same_numbering(para, first)
                if n == 0:
                    first = para
                for u in under:
                    paragraph(u, style="List Bullet 2")
        elif kind == "box":
            label, text, style = body
            frame = doc["margin"] % 3
            if style == "line":
                boxed(paragraph(label, bold=True, colour=dark, before=4), frame)
                boxed(paragraph(text, after=6), frame)
            else:
                para = paragraph("", before=4, after=6)
                face(para.add_run(f"【{label}】"), bold=True)
                face(para.add_run(text))
                boxed(para, frame)
        elif kind == "code":
            for n, line in enumerate(body):
                para = paragraph(line, points=size - 1, name=MONO[0], after=6 if n == len(body) - 1 else 0)
                shade(para._p.get_or_add_pPr(), "#f0f0f0")
        elif kind == "table":
            t = body
            if t["unit"]:
                paragraph(t["unit"], points=size - 1, align="right")
            if t["title"] and not t["below"]:
                paragraph(t["title"], bold=doc["margin"] % 2 == 0, align="left" if doc["margin"] % 4 < 2 else "center", before=3, after=2)
            add_table(t)
            if t["title"] and t["below"]:
                paragraph(t["title"], bold=doc["margin"] % 2 == 0, align="left" if doc["margin"] % 4 < 2 else "center", before=3, after=2)
            for note in t["notes"]:
                paragraph(note, points=size - 1)
            paragraph("", points=size * 0.6)
    if doc["furniture"]:
        f = doc["furniture"]
        if f["header"]:
            para = section.header.paragraphs[0]
            face(para.add_run(f["header"]), points=8)
            para.alignment = {"left": WD_ALIGN_PARAGRAPH.LEFT, "right": WD_ALIGN_PARAGRAPH.RIGHT, "center": WD_ALIGN_PARAGRAPH.CENTER}[f["header_align"]]
        para = section.footer.paragraphs[0]
        before, after = f["number"].split("{n}")
        if before:
            face(para.add_run(before), points=8)
        run = para.add_run()
        face(run, points=8)
        for kind_, text in (("begin", None), (None, "PAGE"), ("end", None)):
            if kind_:
                el = OxmlElement("w:fldChar")
                el.set(qn("w:fldCharType"), kind_)
            else:
                el = OxmlElement("w:instrText")
                el.text = text
            run._element.append(el)
        if after:
            face(para.add_run(after), points=8)
        para.alignment = {"right": WD_ALIGN_PARAGRAPH.RIGHT, "center": WD_ALIGN_PARAGRAPH.CENTER}[f["number_align"]]
    d.save(str(path))


def restart_numbering(d, para, n):
    """The paragraph starts a numbered list of its own, counted from 1."""
    from docx.oxml import OxmlElement
    from docx.oxml.ns import qn

    numbering = d.part.numbering_part.numbering_definitions._numbering
    style_num = para.style.element.pPr.numPr.numId.val
    abstract = numbering.num_having_numId(style_num).abstractNumId.val
    num = OxmlElement("w:num")
    num.set(qn("w:numId"), str(900 + n))
    ref = OxmlElement("w:abstractNumId")
    ref.set(qn("w:val"), str(abstract))
    num.append(ref)
    override = OxmlElement("w:lvlOverride")
    override.set(qn("w:ilvl"), "0")
    start = OxmlElement("w:startOverride")
    start.set(qn("w:val"), "1")
    override.append(start)
    num.append(override)
    numbering.append(num)
    num_pr = para._p.get_or_add_pPr().get_or_add_numPr()
    num_pr.get_or_add_ilvl().val = 0
    num_pr.get_or_add_numId().val = 900 + n


def same_numbering(para, first):
    num_pr = para._p.get_or_add_pPr().get_or_add_numPr()
    num_pr.get_or_add_ilvl().val = 0
    num_pr.get_or_add_numId().val = first._p.pPr.numPr.numId.val


OFFICE = r"""
param([string]$List)
$ErrorActionPreference = 'Stop'
$jobs = Get-Content -LiteralPath $List -Encoding UTF8 | ForEach-Object { ,($_ -split "`t") }
$word = $null; $excel = $null
try {
    foreach ($job in $jobs) {
        [string]$app = $job[0]; [string]$source = $job[1]; [string]$target = $job[2]; [string]$tagged = $job[3]
        if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target }
        try {
            if ($app -eq 'word') {
                if ($null -eq $word) { $word = New-Object -ComObject Word.Application; $word.Visible = $false; $word.DisplayAlerts = 0 }
                $document = $word.Documents.Open($source, $false, $true)
                $document.ExportAsFixedFormat($target, 17, $false, 0, 0, 1, 1, 0, $true, $true, 0, ($tagged -eq '1'), $true, $false)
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


def run_office(jobs, build):
    """jobs: [(word | excel, source, target, tagged)]."""
    script, listing = build / "office2.ps1", build / "office2.txt"
    script.write_text(OFFICE, encoding="utf-8-sig")
    listing.write_text("".join(f"{a}\t{s}\t{t}\t{int(g)}\n" for a, s, t, g in jobs), encoding="utf-8-sig")
    done = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(script), "-List", str(listing)], capture_output=True, text=True)
    print(done.stdout[-2000:], done.stderr[-2000:])


# ---------------------------------------------------------------------------
# Forms on a sheet of narrow columns
# ---------------------------------------------------------------------------

SHEET_COLUMNS = 48


def make_sheet(rng, category):
    """A form laid out on a sheet whose columns are all narrow: every cell
    of the form is a run of merged cells."""
    doc = {
        "category": category, "producer": "xlsx", "columns": 1, "landscape": False, "paper": "a4", "font": rng.choice(["pgothic", "meiryoui", "yuui", "bizp", "pmincho"]), "size": rng.choice([9, 10, 10.5]),
        "rules": rng.choice(["thin", "medium", "hair", "thinbox"]), "colours": rng.choice(COLOURS), "margin": 40, "furniture": None, "prose": {"paragraphs": "gap", "align": "left"}, "leading": 1.2, "tagged": False,
    }
    title = {"houganshi": rng.choice(["大会参加申込書", "宿泊予約確認書", "資料貸出申込書", "出店申請書", "施設利用届"]), "blank": rng.choice(["体験教室 申込用紙", "衛生点検記録票", "注文書", "利用者登録票"]), "gridlist": rng.choice(["出荷実績報告", "品種比較表", "作業分担表", "月次実績一覧"])}[category]
    doc["title"] = title
    blocks = [("title", title)]
    if rng.random() < 0.7:
        blocks.append(("lines", ([rng.choice(["提出日：", "作成日：", "発行日："]) + hw.day(rng), f"No. {rng.randrange(1000, 9999)}"][: rng.randrange(1, 3)], "right")))
    if category != "gridlist" and rng.random() < 0.6:
        names = rng.choice([["承認", "確認", "担当"], ["館長", "係長", "受付"], ["決裁", "審査", "起案"], ["確認", "作成"]])
        blocks.append(("table", {"kind": "stamps", "grid": [names, [""] * len(names)], "merges": [], "header_rows": 1, "key_cols": None, "aligns": ["c"] * len(names), "unit": None, "title": None, "note": None, "notes": [], "below": False, "unjudged": ["column_headers", "row_headers", "header_links"], "widths": [4] * len(names), "place": "right", "tall": 3}))
    if rng.random() < 0.6:
        blocks.append(("para", rng.choice([s for s in hw.SENTENCES if ord(s[0]) >= 128])))
    if category == "houganshi":
        t = hw.irregular(rng)
    elif category == "blank":
        t = hw.blankform(rng)
    else:
        t = hw.BUILDERS[rng.choice(["units", "compare", "footnoted", "stub"])](rng)
        t["widths"] = [max(3, min(12, max(len(row[c]) for row in t["grid"]) + 1)) for c in range(len(t["grid"][0]))]
        t["title"] = None
        t["below"] = False
    t["place"] = "left"
    blocks.append(("table", t))
    if rng.random() < 0.5:
        blocks.append(("lines", ([rng.choice(["※太枠の中だけを記入してください。", "※提出後の変更は窓口へご連絡ください。", "＊印の欄は記入不要です。", "事務局使用欄には記入しないでください。"])], "left")))
    for kind, body in blocks:
        if kind == "table":
            body["rules"] = doc["rules"]
    doc["blocks"] = blocks
    return doc


def render_xlsx(doc, path):
    import xlsxwriter

    family, size = FONTS[doc["font"]][0], doc["size"]
    dark, middle, light = doc["colours"]
    book = xlsxwriter.Workbook(str(path))
    sheet = book.add_worksheet("様式")
    sheet.set_column(0, SHEET_COLUMNS - 1, 1.6)
    sheet.set_paper(9)
    sheet.fit_to_pages(1, 0)
    sheet.set_margins(0.5, 0.5, 0.6, 0.6)
    sheet.hide_gridlines(2)
    base = {"font_name": family, "font_size": size, "valign": "vcenter", "text_wrap": True}
    line = {"thin": 1, "medium": 2, "hair": 7, "thinbox": 1}[doc["rules"]]
    formats = {}

    def fmt(**more):
        key = tuple(sorted(more.items()))
        if key not in formats:
            formats[key] = book.add_format(dict(base, **more))
        return formats[key]

    def put(row, c0, c1, text, **more):
        if c1 > c0:
            sheet.merge_range(row, c0, row, c1, text, fmt(**more))
        else:
            sheet.write(row, c0, text, fmt(**more))

    row = 0
    for kind, body in doc["blocks"]:
        if kind == "title":
            put(row, 0, SHEET_COLUMNS - 1, body, align="center", bold=True, font_size=size + 6)
            sheet.set_row(row, (size + 6) * 1.6)
            row += 2
        elif kind == "lines":
            for text in body[0]:
                if body[1] == "right":
                    put(row, SHEET_COLUMNS - 18, SHEET_COLUMNS - 1, text, align="right")
                else:
                    put(row, 0, SHEET_COLUMNS - 1, text, align="left")
                row += 1
            row += 1
        elif kind == "para":
            lines_ = math.ceil(len(body) / (SHEET_COLUMNS * 0.78)) + 0
            sheet.merge_range(row, 0, row + lines_ - 1, SHEET_COLUMNS - 1, body, fmt(align="left", valign="top"))
            row += lines_ + 1
        elif kind == "table":
            t = body
            rows, cols = len(t["grid"]), len(t["grid"][0])
            total = sum(t["widths"])
            if t["kind"] == "stamps":
                each = 5
                edges = [SHEET_COLUMNS - each * cols + each * c for c in range(cols + 1)]
            else:
                k = (SHEET_COLUMNS // total) if total <= SHEET_COLUMNS else 1
                edges = [0]
                for width in t["widths"]:
                    edges.append(edges[-1] + width * k)
            if t.get("unit"):
                put(row, max(0, edges[-1] - 16), edges[-1] - 1, t["unit"], align="right", font_size=size - 1)
                row += 1
            span, hidden = spans(t), cc.covered(t)
            tall = t.get("tall", 1)
            for r in range(rows):
                high = 1
                for c in range(cols):
                    if (r, c) in hidden:
                        continue
                    rs, cs = span.get((r, c), (1, 1))
                    text = t["grid"][r][c]
                    c0, c1 = edges[c], edges[c + cs] - 1
                    need = max(math.ceil(len(part) * 1.15 / max(1, c1 - c0 + 0.5)) for part in text.split("\n")) + text.count("\n") if text else 1
                    high = max(high, math.ceil(need / rs))
                    more = {"border": line, "align": {"l": "left", "r": "right", "c": "center"}[t["aligns"][c]]}
                    if r < t["header_rows"]:
                        more.update(align="center", bold=doc["rules"] != "hair")
                        if doc["rules"] in ("thinbox", "medium"):
                            more["bg_color"] = light
                    if c == 0 and t.get("indent") and t["indent"][r]:
                        more["indent"] = t["indent"][r]
                    r0 = row + r
                    if rs > 1 or c1 > c0:
                        sheet.merge_range(r0, c0, r0 + rs - 1, c1, text, fmt(**more))
                    else:
                        sheet.write(r0, c0, text, fmt(**more))
                factor = tall if (t["kind"] == "stamps" and r == 1) else high
                sheet.set_row(row + r, max(1, factor) * (size * 1.55))
            row += rows
            for note in t["notes"]:
                put(row, 0, SHEET_COLUMNS - 1, note, align="left", font_size=size - 1)
                row += 1
            row += 1
    book.close()


# ---------------------------------------------------------------------------
# Drawn with fpdf2
# ---------------------------------------------------------------------------


def font_file(spec, build):
    """The face as a file of its own: fpdf2 reads no collection."""
    name, index, _ = spec
    if not name.lower().endswith("ttc"):
        return FONT_DIR + name
    target = build / "fonts" / f"{Path(name).stem}-{index}.ttf"
    if not target.exists():
        from fontTools.ttLib import TTCollection

        target.parent.mkdir(parents=True, exist_ok=True)
        TTCollection(FONT_DIR + name).fonts[index].save(str(target))
    return str(target)


def render_fpdf(doc, target, build):
    from fpdf import FPDF

    w, h = PAPERS[doc["paper"]]
    if doc["landscape"]:
        w, h = h, w
    m, size = doc["margin"], doc["size"]
    pdf = FPDF(unit="pt", format=(w, h))
    pdf.set_auto_page_break(False)
    pdf.set_margins(m, m, m)
    _, regular, bold = FONTS[doc["font"]]
    pdf.add_font("main", "", font_file(regular, build))
    pdf.add_font("main", "B", font_file(bold, build))
    pdf.add_page()
    room = w - 2 * m
    lead = doc["leading"]
    state = {"y": m}

    def colour(text):
        return tuple(int(text[i : i + 2], 16) for i in (1, 3, 5))

    def wrap(text, width, points, style=""):
        pdf.set_font("main", style, points)
        lines = []
        for part in text.split("\n"):
            line = ""
            for ch in part:
                if line and pdf.get_string_width(line + ch) > width:
                    lines.append(line)
                    line = ""
                line += ch
            lines.append(line)
        return lines

    def write(text, points=size, style="", align="left", indent=0, after=0, x0=m, width=room):
        lines = wrap(("　" if indent else "") + text, width, points, style)
        for line in lines:
            if state["y"] + points * lead > h - m:
                pdf.add_page()
                state["y"] = m
            pdf.set_font("main", style, points)
            width_ = pdf.get_string_width(line)
            x = x0 if align == "left" else x0 + width - width_ if align == "right" else x0 + (width - width_) / 2
            pdf.text(x, state["y"] + points * 0.95, line)
            state["y"] += points * lead
        state["y"] += after

    def stroke(spec, x0, y0, x1, y1):
        width, ink, kind = spec
        pdf.set_draw_color(*colour(ink))
        if kind == "double":
            pdf.set_line_width(0.6)
            dx, dy = (0, 0.9) if y0 == y1 else (0.9, 0)
            pdf.line(x0 - dx, y0 - dy, x1 - dx, y1 - dy)
            pdf.line(x0 + dx, y0 + dy, x1 + dx, y1 + dy)
            return
        pdf.set_line_width(width)
        if kind == "dotted":
            pdf.set_dash_pattern(dash=1, gap=1.6)
        pdf.line(x0, y0, x1, y1)
        pdf.set_dash_pattern()

    def table(t):
        rows, cols = len(t["grid"]), len(t["grid"][0])
        rule, span, hidden = ruling(t), spans(t), cc.covered(t)
        points = size - (1 if cols > 7 else 0)
        pad = 4 if cols < 9 else 2.5
        gap = rule["gap"]
        style = lambda r, c: "B" if rule["bold"](r, c) else ""
        turned = lambda r, c: bool(t.get("turned")) and r < t["header_rows"] and c > 0

        def text_width(r, c):
            pdf.set_font("main", style(r, c), points)
            return max(pdf.get_string_width(part) for part in t["grid"][r][c].split("\n"))

        if t.get("widths"):
            share = 0.97 if t["kind"] in ("irregular", "blankform", "calendar", "timetable") else 0.8
            widths = [room * share * x / sum(t["widths"]) for x in t["widths"]]
        else:
            widths = []
            for c in range(cols):
                need = max([points * 1.2 if turned(r, c) else text_width(r, c) for r in range(rows) if (r, c) not in hidden and span.get((r, c), (1, 1))[1] == 1] or [20])
                widths.append(min(need, room * 0.42) + 2 * pad + gap + 2 + (12 if c == 0 and t.get("indent") else 0))
            if sum(widths) > room:
                widths = [x * room / sum(widths) for x in widths]
        xs = [m]
        for x in widths:
            xs.append(xs[-1] + x)
        cells, heights = {}, [points * lead + 2 * pad] * rows
        for r in range(rows):
            for c in range(cols):
                if (r, c) in hidden:
                    continue
                rs, cs = span.get((r, c), (1, 1))
                inset = 12 * t["indent"][r] if c == 0 and t.get("indent") else 0
                if turned(r, c):
                    cells[r, c] = [t["grid"][r][c]]
                    heights[r] = max(heights[r], text_width(r, c) + 2 * pad)
                    continue
                lines = wrap(t["grid"][r][c], xs[c + cs] - xs[c] - 2 * pad - gap - inset, points, style(r, c))
                cells[r, c] = lines
                if rs == 1:
                    heights[r] = max(heights[r], len(lines) * points * lead + 2 * pad + gap)
        if state["y"] + sum(heights) > h - m:
            pdf.add_page()
            state["y"] = m
        ys = [state["y"]]
        for x in heights:
            ys.append(ys[-1] + x)
        for (r, c), lines in cells.items():
            rs, cs = span.get((r, c), (1, 1))
            x0, x1, y0, y1 = xs[c] + gap / 2, xs[c + cs] - gap / 2, ys[r] + gap / 2, ys[r + rs] - gap / 2
            if rule["fill"](r, c):
                pdf.set_fill_color(*colour(rule["fill"](r, c)))
                pdf.rect(x0, y0, x1 - x0, y1 - y0, style="F")
        for (r, c), lines in cells.items():
            rs, cs = span.get((r, c), (1, 1))
            x0, x1, y0, y1 = xs[c] + gap / 2, xs[c + cs] - gap / 2, ys[r] + gap / 2, ys[r + rs] - gap / 2
            if rule["short"]:
                if rule["h"][r + rs]:
                    stroke(rule["h"][r + rs], x0, y1, x1, y1)
            else:
                if rule["h"][r]:
                    stroke(rule["h"][r], xs[c], ys[r], xs[c + cs], ys[r])
                if rule["v"][c]:
                    stroke(rule["v"][c], xs[c], ys[r], xs[c], ys[r + rs])
                if r + rs == rows and rule["h"][rows]:
                    stroke(rule["h"][rows], xs[c], ys[rows], xs[c + cs], ys[rows])
                if c + cs == cols and rule["v"][cols]:
                    stroke(rule["v"][cols], xs[cols], ys[r], xs[cols], ys[r + rs])
            pdf.set_font("main", style(r, c), points)
            pdf.set_text_color(0, 0, 0)
            if turned(r, c):
                x, y = (x0 + x1) / 2 + points * 0.35, y1 - pad
                with pdf.rotation(90, x, y):
                    pdf.text(x, y, lines[0])
                continue
            inset = 12 * t["indent"][r] if c == 0 and t.get("indent") else 0
            align = "c" if r < t["header_rows"] else t["aligns"][c]
            for n, line in enumerate(lines):
                width_ = pdf.get_string_width(line)
                x = x0 + pad + inset if align == "l" else x1 - pad - width_ if align == "r" else (x0 + x1 - width_) / 2
                pdf.text(x, y0 + pad + points * 0.9 + n * points * lead, line)
        state["y"] = ys[-1] + 3

    for kind, body in doc["blocks"]:
        if kind == "title":
            write(body, size + 6, "B", "center", after=size)
        elif kind == "heading":
            state["y"] += size * 0.6
            write(body[1], size + [3, 1.5, 0.5][body[0] - 1], "B", after=size * 0.3)
        elif kind == "para":
            gap_ = doc["prose"]["paragraphs"] == "gap"
            write(body, indent=0 if gap_ else 1, after=size * 0.7 if gap_ else 0)
        elif kind == "table":
            t = body
            state["y"] += 3
            if t["unit"]:
                write(t["unit"], size - 1, align="right")
            caption = lambda: write(t["title"], size, "B" if doc["margin"] % 2 == 0 else "", "left" if doc["margin"] % 4 < 2 else "center", after=2)
            if t["title"] and not t["below"]:
                caption()
            table(t)
            if t["title"] and t["below"]:
                caption()
            for note in t["notes"]:
                write(note, size - 1)
            state["y"] += size * 0.6
    pdf.output(str(target))


# ---------------------------------------------------------------------------
# Pages only a browser sets
# ---------------------------------------------------------------------------

SPECIAL = ["vertical", "ruby", "newsletter", "paper", "scripts", "boxes"]


def make_special(rng, category, producer="chrome"):
    doc = make_doc(rng, "units", producer)
    doc.update(category=category, rules="-", furniture=None, landscape=False, paper=rng.choice(["a4", "a4", "b5"]), prose_measured=True)
    doc["title"] = rng.choice(hw.TITLES[:-2])
    pool = [s for s in hw.SENTENCES if ord(s[0]) >= 128]
    rng.shuffle(pool)
    heads = rng.sample(hw.HEAD_WORDS, 10)
    blocks = [("title", doc["title"])]

    def text(low=1, high=3):
        return "".join(pool.pop() for _ in range(rng.randrange(low, high + 1)))

    if category == "vertical":
        doc["vertical"] = True
        doc["size"] = max(doc["size"], 10)
        doc["font"] = rng.choice(["pmincho", "bizpm", "kyokasho", "pgothic", "yuui"])
        for _ in range(rng.randrange(2, 4)):
            if rng.random() < 0.6:
                blocks.append(("heading", (1, heads.pop())))
            for _ in range(rng.randrange(1, 3)):
                blocks.append(("para", text(1, 2)))
    elif category == "ruby":
        readings = dict(hw.RUBY)
        written = ""
        for _ in range(rng.randrange(3, 6)):
            body = text(1, 2)
            marked = html.escape(body)
            for word, reading in readings.items():
                if word in body and rng.random() < 0.8:
                    marked = marked.replace(word, f"<ruby>{word}<rt>{reading}</rt></ruby>")
                    written += reading
            blocks.append(("rich", (body, marked)))
        doc["also_written"] = written
        doc["leading"] = 1.9
    elif category == "newsletter":
        doc["columns"] = 2
        doc["title"] = rng.choice(["直売所だより", "図書館ニュース", "農園通信", "大会速報", "研究室レター", "湯の町かわら版"]) + f" 第{rng.randrange(2, 90)}号"
        blocks = [("title", doc["title"]), ("lines", ([f"{hw.day(rng)}発行　{rng.choice(hw.FARMS + hw.INNS + hw.SHOPS)}"], "right")), ("para", text(1, 2)), ("html", '<div style="column-count:2; column-gap:20pt">')]
        for n in range(rng.randrange(3, 5)):
            blocks.append(("heading", (2, heads.pop())))
            blocks.append(("para", text(1, 3)))
            if n == 1 and rng.random() < 0.7:
                blocks.append(("box", (rng.choice(hw.BOX_LABELS), text(1, 1), "line")))
        blocks.append(("html", "</div>"))
    elif category == "paper":
        doc["columns"] = 2
        doc["size"] = rng.choice([8.5, 9, 9.5])
        doc["title"] = rng.choice(["土づくりが収量に及ぼす影響", "発酵温度と風味の関係に関する考察", "地域図書館における貸出傾向の分析", "市民大会の参加者数の推移", "宿泊予約のキャンセル率に関する調査"])
        authors = "　".join(hw.person(rng) for _ in range(rng.randrange(1, 4)))
        blocks = [("title", doc["title"]), ("lines", ([authors, rng.choice(["山あい農業試験場", "湾岸大学 食品科学科", "市立中央図書館", "地域スポーツ研究会"])], "center")), ("html", '<div style="margin:0 30pt 8pt 30pt">'), ("para", "要旨：" + text(1, 2)), ("html", '</div><div style="column-count:2; column-gap:18pt">')]
        for n, word in enumerate(["はじめに", "方法", "結果", "考察", "まとめ"][: rng.randrange(3, 6)], 1):
            blocks.append(("heading", (2, f"{n}. {word}")))
            for _ in range(rng.randrange(1, 3)):
                if pool:
                    blocks.append(("para", text(1, 2)))
        blocks.append(("heading", (2, "参考文献")))
        refs = [f"{hw.person(rng)}：{rng.choice(hw.BOOKS)}，{rng.choice(['里山出版', '港町書房', '学術図書', '農文社'])}，{rng.randrange(1995, 2026)}．" for _ in range(rng.randrange(2, 5))]
        blocks.append(("list", {"ordered": "[1]", "items": [(ref, []) for ref in refs]}))
        blocks.append(("html", "</div>"))
    elif category == "scripts":
        foreign = rng.sample(hw.FOREIGN, rng.randrange(4, 8))
        for n, sentence in enumerate(foreign):
            if n % 2 == 0 and heads:
                blocks.append(("heading", (1, heads.pop())))
            blocks.append(("para", sentence + (text(1, 1) if rng.random() < 0.5 and ord(sentence[0]) > 0x3000 else "")))
    elif category == "boxes":
        kind = rng.choice(["units", "compare", "timetable", "irregular", "calendar", "footnoted"])
        if rng.random() < 0.6:
            blocks.append(("para", text(1, 2)))
        t = hw.BUILDERS[kind](rng)
        if t["title"]:
            t["title"] = rng.choice(CAPTIONS).format(n=1, t=t["title"])
        t["rules"] = rng.choice(["grid", "gaps"])
        t["colours"] = doc["colours"]
        t["boxes"] = True
        doc["rules"] = "boxes-" + t["rules"]
        blocks.append(("table", t))
        if rng.random() < 0.5:
            blocks.append(("para", text(1, 2)))
    doc["blocks"] = blocks
    return doc


def html_boxes(t, doc):
    """The table as boxes laid on a grid: no table element, every cell a
    box with a frame of its own."""
    rows, cols = len(t["grid"]), len(t["grid"][0])
    rule, span, hidden = ruling(t), spans(t), cc.covered(t)
    size = doc["size"] - (1 if cols > 7 else 0)
    widths = " ".join(f"{w}fr" for w in t["widths"]) if t.get("widths") else " ".join(["auto"] * cols)
    lined = t["rules"] == "grid"
    out = [f'<div style="display:grid; grid-template-columns:{widths}; gap:{0 if lined else 3}pt; font-size:{size}pt; width:{"96%" if t.get("widths") else "fit-content"}; margin:3pt 0">']
    for r in range(rows):
        for c in range(cols):
            if (r, c) in hidden:
                continue
            rs, cs = span.get((r, c), (1, 1))
            css = [f"grid-row:{r + 1} / span {rs}", f"grid-column:{c + 1} / span {cs}", "padding:3pt 5pt"]
            if lined:
                css += ["border:0.6pt solid #000", "margin:0 -0.6pt -0.6pt 0"]
            fill = rule["fill"](r, c) or ("#ffffff" if lined else doc["colours"][2])
            css.append(f"background:{fill}")
            if rule["bold"](r, c):
                css.append("font-weight:bold")
            css.append("text-align:" + ("center" if r < t["header_rows"] else {"l": "left", "r": "right", "c": "center"}[t["aligns"][c]]))
            out.append(f'<div style="{";".join(css)}">{E(t["grid"][r][c]).replace(chr(10), "<br>")}</div>')
    out.append("</div>")
    return "".join(out)


def page_html(doc):
    w, h = PAPERS[doc["paper"]]
    if doc["landscape"]:
        w, h = h, w
    families = f"'{FONTS[doc['font']][0]}', 'Malgun Gothic', 'Microsoft YaHei', 'Segoe UI'"
    body = "writing-mode:vertical-rl;" if doc.get("vertical") else ""
    css = f"@page {{ size:{w}pt {h}pt; margin:{doc['margin']}pt }} body {{ font-family:{families}; font-size:{doc['size']}pt; margin:0; {body} }} table {{ border-collapse:collapse }} ul,ol {{ padding-inline-start:2em }} p {{ orphans:1; widows:1 }}"
    return f'<!DOCTYPE html><html lang="ja"><head><meta charset="utf-8"><title>{E(doc["title"])}</title><style>{css}</style></head><body>{render_html(doc, "chrome")}</body></html>'


def run_chrome(jobs, build):
    """jobs: [(doc, target)]: each page printed by headless Chrome."""

    def one(job):
        n, (doc, target) = job
        source = build / f"{target.stem}.html"
        source.write_text(page_html(doc), encoding="utf-8")
        command = [CHROME, "--headless=new", "--disable-gpu", "--no-pdf-header-footer", f"--user-data-dir={build / 'chrome' / str(n % 6)}", f"--print-to-pdf={target}"]
        if not doc["tagged"]:
            command.append("--disable-pdf-tagging")
        subprocess.run(command + [source.as_uri()], capture_output=True, timeout=120)

    lanes = [[job for job in enumerate(jobs) if job[0] % 6 == lane] for lane in range(6)]
    with ThreadPoolExecutor(6) as pool:
        list(pool.map(lambda lane: [one(job) for job in lane], lanes))


# ---------------------------------------------------------------------------
# A page stored another way
# ---------------------------------------------------------------------------

STORED = ["ocrlayer", "outlined", "acroform", "annot", "encrypted", "fakebold"]
BASES = ["minutes", "contract", "manual", "units", "footnoted", "compare", "stub", "irregular", "timetable", "calendar"]


def base_document(rng, category, build, name, one_page=False):
    """A document of `category` to store another way: (doc, path)."""
    import fitz

    for attempt in range(12):
        producer = "fpdf" if category in TABLE_KINDS and rng.random() < 0.5 else "qt"
        doc = make_doc(rng, category, producer)
        doc.update(furniture=None, tagged=False, paper="a4", size=max(doc["size"], 10))
        path = build / f"{name}-base.pdf"
        if producer == "qt":
            render_qt(doc, path)
        else:
            render_fpdf(doc, path, build)
        if not one_page or len(fitz.open(path)) == 1:
            return doc, path
    raise RuntimeError(f"no one-page {category}")


def page_image(page, dpi):
    import numpy as np

    pix = page.get_pixmap(dpi=dpi)
    return np.frombuffer(pix.samples, dtype=np.uint8).reshape(pix.height, pix.width, pix.n)[:, :, :3].copy()


def image_pdf(images, target, dpi, quality=80):
    """A PDF whose pages are the images, each as large as it is at `dpi`."""
    import cv2
    import fitz

    out = fitz.open()
    for image in images:
        ok, data = cv2.imencode(".jpg", cv2.cvtColor(image, cv2.COLOR_RGB2BGR), [cv2.IMWRITE_JPEG_QUALITY, quality])
        page = out.new_page(width=image.shape[1] * 72 / dpi, height=image.shape[0] * 72 / dpi)
        page.insert_image(page.rect, stream=data.tobytes())
    return out


def store(kind, doc, source, target, rng, build):
    """Writes the document at `source` to `target` stored as `kind`."""
    import cv2
    import fitz
    import numpy as np

    pdf = fitz.open(source)
    if kind == "ocrlayer":
        # A scan a scanner made searchable: the page as a picture, its
        # words written over it unseen in a face the file does not hold.
        dpi = rng.choice([150, 200, 300])
        images = []
        for page in pdf:
            image = cv2.cvtColor(page_image(page, dpi), cv2.COLOR_RGB2GRAY).astype(np.float32)
            image = cv2.GaussianBlur(image, (0, 0), 0.6) + np.random.default_rng(rng.randrange(1 << 30)).normal(0, 4, image.shape)
            images.append(cv2.cvtColor(np.clip(image * 0.96 + 6, 0, 255).astype(np.uint8), cv2.COLOR_GRAY2RGB))
        out = image_pdf(images, target, dpi, 70)
        for page, new in zip(pdf, out):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    text = "".join(span["text"] for span in line["spans"])
                    if text.strip():
                        span = line["spans"][0]
                        new.insert_text(span["origin"], text, fontname="japan", fontsize=span["size"], render_mode=3)
        out.save(target, deflate=True)
        doc["dpi"] = dpi
    elif kind == "outlined":
        # The letters as outlines: the file holds no text.
        out = fitz.open()
        for page in pdf:
            drawn = fitz.open(stream=page.get_svg_image(text_as_path=True).encode("utf-8"), filetype="svg")
            out.insert_pdf(fitz.open("pdf", drawn.convert_to_pdf()))
        out.save(target, deflate=True)
        doc.update(producer="scan", degrade="outlined", dpi="vector")
    elif kind == "annot":
        # Notes pinned over the text: a marker, a line through words, a
        # note in the margin, a stamp.
        page = pdf[0]
        words = [w for w in page.get_text("words") if len(w[4]) >= 2]
        rng.shuffle(words)
        for n, word in enumerate(words[:4]):
            box = fitz.Rect(word[:4])
            if n == 0:
                page.add_highlight_annot(box)
            elif n == 1:
                page.add_strikeout_annot(box)
            elif n == 2:
                page.add_underline_annot(box)
            else:
                page.add_rect_annot(box + (-2, -2, 2, 2))
        note = rng.choice(["Checked 2026-11-30", "See rev. B", "OK / K.M.", "TODO: confirm", "p.3 -> p.5"])
        page.add_freetext_annot(fitz.Rect(page.rect.width - 170, 8, page.rect.width - 20, 30), note, fontsize=9, text_color=(0.8, 0, 0))
        page.add_text_annot((30, 30), "reviewer comment")
        page.add_stamp_annot(fitz.Rect(page.rect.width - 190, page.rect.height - 70, page.rect.width - 40, page.rect.height - 25), stamp=rng.choice([0, 1, 4, 10]))
        pdf.save(target, deflate=True)
        doc["also_written"] = note + "APPROVEDASISDRAFTFINALreviewercomment"
    elif kind == "encrypted":
        # Encrypted, to be opened without a password: printing and copying allowed.
        allowed = fitz.PDF_PERM_PRINT | fitz.PDF_PERM_COPY | fitz.PDF_PERM_ACCESSIBILITY
        pdf.save(target, encryption=rng.choice([fitz.PDF_ENCRYPT_AES_256, fitz.PDF_ENCRYPT_AES_128, fitz.PDF_ENCRYPT_RC4_128]), owner_pw="owner-" + target.stem, user_pw="", permissions=allowed, deflate=True)
    doc["stored"] = kind


def render_fakebold(doc, target, build, rng):
    """The document drawn with PyMuPDF, its title and headings made bold
    the way old producers did: every letter drawn again a hair aside."""
    import fitz

    w, h = PAPERS[doc["paper"]]
    m, size, lead = doc["margin"], doc["size"], doc["leading"]
    font = fitz.Font(fontfile=font_file(FONTS[doc["font"]][1], build))
    out = fitz.open()
    state = {"page": out.new_page(width=w, height=h), "y": m}
    times = rng.choice([2, 2, 3, 4])
    shift = rng.choice([0.25, 0.35, 0.5])

    def write(text, points, bold=False, align="left", indent=0, after=0):
        line, lines = "", []
        for ch in ("　" if indent else "") + text:
            if line and font.text_length(line + ch, points) > w - 2 * m:
                lines.append(line)
                line = ""
            line += ch
        lines.append(line)
        for line in lines:
            if state["y"] + points * lead > h - m:
                state["page"], state["y"] = out.new_page(width=w, height=h), m
            width = font.text_length(line, points)
            x = m if align == "left" else w - m - width if align == "right" else (w - width) / 2
            writer = fitz.TextWriter(state["page"].rect)
            for n in range(times if bold else 1):
                writer.append((x + n * shift, state["y"] + points), line, font=font, fontsize=points)
            writer.write_text(state["page"])
            state["y"] += points * lead
        state["y"] += after

    for kind, body in doc["blocks"]:
        if kind == "title":
            write(body, size + 6, True, "center", after=size)
        elif kind == "heading":
            state["y"] += size * 0.6
            write(body[1], size + 1.5, True, after=size * 0.3)
        elif kind == "para":
            gap = doc["prose"]["paragraphs"] == "gap"
            write(body, size, indent=0 if gap else 1, after=size * 0.7 if gap else 0)
        elif kind == "lines":
            for line in body[0]:
                write(line, size, align=body[1])
            state["y"] += size * 0.5
    out.save(target, deflate=True, garbage=3)
    doc["stored"] = "fakebold"


def make_acroform(rng, target, build):
    """A form whose values are the values of its fields, not text of the page."""
    import fitz

    doc = make_doc(rng, "units", "qt")
    doc.update(producer="repack", category="acroform", rules="-", furniture=None, paper="a4", landscape=False, stored="acroform", tagged=False)
    doc["title"] = rng.choice(["利用申込書", "参加登録フォーム", "資料請求票", "宿泊予約票", "試料受付票"])
    fields = rng.sample([("申込番号", f"{rng.choice('ABKR')}-{rng.randrange(10000, 99999)}"), ("申込日", f"2026-{rng.randrange(1, 13):02}-{rng.randrange(1, 29):02}"), ("電話番号", f"0{rng.randrange(10, 99)}-{rng.randrange(100, 999)}-{rng.randrange(1000, 9999)}"), ("メール", f"user{rng.randrange(10, 99)}@example.jp"), ("人数", str(rng.randrange(1, 40))), ("到着時刻", f"{rng.randrange(9, 21)}:{rng.choice(['00', '15', '30', '45'])}"), ("金額", f"{rng.randrange(1, 90) * 500:,}"), ("区画番号", f"{rng.choice('NSEW')}{rng.randrange(1, 60)}"), ("郵便番号", f"{rng.randrange(100, 999)}-{rng.randrange(1000, 9999)}"), ("会員番号", str(rng.randrange(100000, 999999)))], rng.randrange(5, 9))
    note = rng.choice([s for s in hw.SENTENCES if ord(s[0]) >= 128])
    font = fitz.Font(fontfile=font_file(FONTS[doc["font"]][1], build))
    w, h = PAPERS["a4"]
    out = fitz.open()
    page = out.new_page(width=w, height=h)
    writer = fitz.TextWriter(page.rect)
    writer.append(((w - font.text_length(doc["title"], 16)) / 2, 80), doc["title"], font=font, fontsize=16)
    y = 130
    two = rng.random() < 0.5
    for n, (label, value) in enumerate(fields):
        x = 70 + (250 if two and n % 2 else 0)
        writer.append((x, y + 12), label, font=font, fontsize=10.5)
        widget = fitz.Widget()
        widget.field_name, widget.field_type, widget.field_value = f"f{n}", fitz.PDF_WIDGET_TYPE_TEXT, value
        widget.rect = fitz.Rect(x + 75, y, x + (215 if two else 330), y + 18)
        widget.text_fontsize, widget.border_color, widget.border_width = 10, (0.4, 0.4, 0.4), 0.6
        page.add_widget(widget)
        if not two or n % 2:
            y += 32
    y += 40
    line, lines = "", []
    for ch in note:
        if font.text_length(line + ch, 10.5) > w - 140:
            lines.append(line)
            line = ""
        line += ch
    for line in lines + [line]:
        writer.append((70, y), line, font=font, fontsize=10.5)
        y += 17
    writer.write_text(page)
    out.save(target, deflate=True, garbage=3)
    doc["blocks"] = [("title", doc["title"]), ("extra", [{"role": "line", "text": label, "unordered": True} for label, _ in fields] + [{"role": "line", "text": value, "unordered": True, "field": True} for _, value in fields]), ("para", note)]
    return doc


# ---------------------------------------------------------------------------
# A page as a sheet of paper
# ---------------------------------------------------------------------------

DEGRADE = ["spread", "photocopy", "phone", "marker", "crease", "upside"]
SCAN_BASES = ["minutes", "units", "footnoted", "compare", "stub", "irregular", "timetable", "calendar", "transposed"]


def paper(kind, pages, rng, doc):
    """The page (two pages for a spread) as `kind` of sheet: the picture and its dpi."""
    import cv2
    import numpy as np

    noise = np.random.default_rng(rng.randrange(1 << 30))
    dpi = {"spread": 150, "photocopy": 200, "phone": 170, "marker": 200, "crease": 200, "upside": rng.choice([150, 200])}[kind]
    images = [page_image(page, dpi) for page in pages]
    image = images[0]
    height, width = image.shape[:2]
    if kind == "spread":
        # Two pages of a bound volume on the glass: a shadow down the fold.
        gutter = np.full((height, 40, 3), 255, np.uint8)
        image = np.hstack([images[0], gutter, images[1][:height]]).astype(np.float32)
        centre = images[0].shape[1] + 20
        shade = np.clip(1 - 0.55 * np.exp(-((np.arange(image.shape[1]) - centre) / 45.0) ** 2), 0, 1)
        image = np.clip(image * shade[None, :, None] + noise.normal(0, 3, image.shape), 0, 255).astype(np.uint8)
    elif kind == "photocopy":
        # A copy of a copy: black and white, specks, a dark band where the lid stood open.
        grey = cv2.cvtColor(image, cv2.COLOR_RGB2GRAY)
        turn = cv2.getRotationMatrix2D((width / 2, height / 2), rng.uniform(-0.7, 0.7), 1)
        grey = cv2.warpAffine(grey, turn, (width, height), borderValue=255)
        grey = cv2.GaussianBlur(grey, (0, 0), 0.8)
        grey = np.where(grey > 170, 255, np.where(grey < 110, 0, grey)).astype(np.uint8)
        specks = noise.random(grey.shape) < 0.0006
        grey[cv2.dilate(specks.astype(np.uint8), np.ones((2, 2), np.uint8)) > 0] = 0
        band = rng.randrange(10, 28)
        if rng.random() < 0.5:
            grey[:, :band] = 0
        else:
            grey[:band, :] = 0
        image = cv2.cvtColor(grey, cv2.COLOR_GRAY2RGB)
    elif kind == "phone":
        # Photographed lying on a desk: the desk about it, seen at a slant, a shadow over a corner.
        out_w, out_h = int(width * 1.12), int(height * 1.1)
        desk = np.empty((out_h, out_w, 3), np.float32)
        desk[:] = rng.choice([(92, 64, 44), (60, 62, 66), (150, 128, 100), (40, 70, 60)])
        desk += noise.normal(0, 6, (out_h, 1, 1)) + noise.normal(0, 3, desk.shape)
        dx, dy = width * 0.06, height * 0.05
        corners = np.float32([[dx + rng.uniform(0, 25), dy + rng.uniform(0, 20)], [dx + width - rng.uniform(0, 35), dy + rng.uniform(0, 25)], [dx + width - rng.uniform(0, 12), dy + height - rng.uniform(0, 14)], [dx + rng.uniform(0, 12), dy + height - rng.uniform(0, 14)]])
        matrix = cv2.getPerspectiveTransform(np.float32([[0, 0], [width, 0], [width, height], [0, height]]), corners)
        sheet = cv2.warpPerspective(image.astype(np.float32) * np.float32([0.98, 0.97, 0.93]), matrix, (out_w, out_h))
        mask = cv2.warpPerspective(np.ones((height, width), np.float32), matrix, (out_w, out_h))[:, :, None]
        image = desk * (1 - mask) + sheet * mask
        yy, xx = np.mgrid[0:out_h, 0:out_w]
        shadow = 1 - 0.28 * np.clip(((xx / out_w) * rng.uniform(0.6, 1.2) + (yy / out_h) * rng.uniform(0.6, 1.2) - 1.0) * 2.5, 0, 1)
        image = cv2.GaussianBlur(np.clip(image * shadow[:, :, None], 0, 255), (0, 0), 0.7).astype(np.uint8)
    elif kind == "marker":
        # Read with a pen in hand: marker over lines, rings and ticks in red.
        image = image.astype(np.float32)
        ink = cv2.cvtColor(images[0], cv2.COLOR_RGB2GRAY) < 128
        rows = np.flatnonzero(ink.sum(axis=1) > width * 0.04)
        for _ in range(rng.randrange(2, 5)):
            y = int(rng.choice(list(rows)))
            x0 = rng.randrange(int(width * 0.1), int(width * 0.5))
            x1 = x0 + rng.randrange(int(width * 0.12), int(width * 0.35))
            tint = np.float32(rng.choice([(1, 1, 0.45), (1, 0.7, 0.85), (0.6, 1, 0.65)]))
            image[y - 12 : y + 14, x0:x1] *= tint
        overlay = image.astype(np.uint8).copy()
        for _ in range(rng.randrange(1, 4)):
            y = int(rng.choice(list(rows)))
            x = rng.randrange(int(width * 0.15), int(width * 0.8))
            if rng.random() < 0.6:
                cv2.ellipse(overlay, (x, y), (rng.randrange(40, 90), rng.randrange(16, 24)), rng.uniform(-6, 6), 0, 350, (205, 30, 40), 3, cv2.LINE_AA)
            else:
                points = np.int32([[x - 14, y - 2], [x - 4, y + 12], [x + 20, y - 22]])
                cv2.polylines(overlay, [points], False, (205, 30, 40), 3, cv2.LINE_AA)
        image = np.clip(overlay + noise.normal(0, 3, overlay.shape), 0, 255).astype(np.uint8)
    elif kind == "crease":
        # Folded in three and unfolded: a line of shade along each fold.
        image = image.astype(np.float32) * np.float32([0.97, 0.96, 0.92])
        yy = np.arange(height, dtype=np.float32)[:, None, None]
        for fold in (height / 3 + rng.uniform(-30, 30), 2 * height / 3 + rng.uniform(-30, 30)):
            image *= 1 - 0.5 * np.exp(-((yy - fold) / 1.6) ** 2) - 0.07 * np.exp(-((yy - fold - 14) / 22.0) ** 2)
        if rng.random() < 0.5:
            xx = np.arange(width, dtype=np.float32)[None, :, None]
            image *= 1 - 0.45 * np.exp(-((xx - width / 2 - rng.uniform(-20, 20)) / 1.6) ** 2)
        image = np.clip(image + noise.normal(0, 3, image.shape), 0, 255).astype(np.uint8)
    elif kind == "upside":
        # Laid on the glass head down.
        image = np.clip(cv2.rotate(image, cv2.ROTATE_180).astype(np.float32) + noise.normal(0, 4, image.shape), 0, 255).astype(np.uint8)
    doc.update(producer="scan", degrade=kind, dpi=dpi, tagged=False)
    return image, dpi


# ---------------------------------------------------------------------------

PLAN = {
    "pdfmake": [("spec", 8), ("minutes", 8), ("contract", 8), ("manual", 8)] + [(k, 5) for k in TABLE_KINDS if k != "turned"] + [("multi", 8)],
    "qt": [("spec", 6), ("minutes", 6), ("contract", 6), ("manual", 6)] + [(k, 5) for k in TABLE_KINDS if k != "turned"] + [("multi", 6)],
    "docx": [("spec", 6), ("minutes", 6), ("contract", 6), ("manual", 6)] + [(k, 4) for k in TABLE_KINDS] + [("multi", 6)],
    "xlsx": [("houganshi", 8), ("blank", 6), ("gridlist", 6)],
    "fpdf": [(k, 4) for k in TABLE_KINDS],
    "chrome": [(k, 8) for k in SPECIAL],
    "docx-vertical": [("vertical", 6)],
    "repack": [("ocrlayer", 12)] + [(k, 8) for k in STORED[1:]],
    "scan": [(k, 6) for k in DEGRADE],
}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--only")
    parser.add_argument("--category")
    parser.add_argument("--scale", type=float, default=1.0)
    args = parser.parse_args()

    folder = args.out.resolve() / "pdf"
    docs, truth, build = folder / "docs", folder / "truth", folder / "build"
    for sub in (docs, truth, build):
        sub.mkdir(parents=True, exist_ok=True)
    pending, made, office = [], {}, []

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
                rng = random.Random("holdout2/" + name)
                if producer in ("pdfmake", "qt"):
                    doc = make_doc(rng, category, producer)
                    doc["tagged"] = False
                    if producer == "pdfmake":
                        made.setdefault("pdfmake", []).append((doc, target))
                    else:
                        render_qt(doc, target)
                    pending.append((doc, name, target))
                elif producer == "docx":
                    doc = make_doc(rng, category, producer)
                    doc["tagged"] = n % 2 == 0
                    render_docx(doc, build / f"{name}.docx")
                    office.append(("word", build / f"{name}.docx", target, doc["tagged"]))
                    pending.append((doc, name, target))
                elif producer == "docx-vertical":
                    name = f"docx-{category}-{n:03}"
                    target = docs / f"{name}.pdf"
                    doc = make_special(random.Random("holdout2/" + name), category, "docx")
                    doc["tagged"] = n % 2 == 0
                    render_docx(doc, build / f"{name}.docx")
                    office.append(("word", build / f"{name}.docx", target, doc["tagged"]))
                    pending.append((doc, name, target))
                elif producer == "fpdf":
                    doc = make_doc(rng, category, producer)
                    doc.update(tagged=False, furniture=None)
                    render_fpdf(doc, target, build)
                    pending.append((doc, name, target))
                elif producer == "chrome":
                    doc = make_special(rng, category)
                    doc["tagged"] = n % 2 == 0
                    made.setdefault("chrome", []).append((doc, target))
                    pending.append((doc, name, target))
                elif producer == "repack":
                    if category == "acroform":
                        doc = make_acroform(rng, target, build)
                    elif category == "fakebold":
                        doc = make_doc(rng, ["spec", "contract"][n % 2], "qt")
                        doc.update(producer="repack", furniture=None, paper="a4", landscape=False, tagged=False, base=doc["category"], category="fakebold")
                        doc["blocks"] = [b for b in doc["blocks"] if b[0] in ("title", "heading", "para", "lines")]
                        render_fakebold(doc, target, build, rng)
                    else:
                        base = BASES[(n - 1) % len(BASES)]
                        doc, source = base_document(rng, base, build, name)
                        store(category, doc, source, target, rng, build)
                        doc.update(base=base, category=category)
                        if doc["producer"] != "scan":
                            doc["producer"] = "repack"
                    record(doc, name)
                elif producer == "scan":
                    import fitz

                    base = SCAN_BASES[(n * 5 + len(category)) % len(SCAN_BASES)]
                    doc, source = base_document(rng, base, build, name, one_page=True)
                    pages = [fitz.open(source)[0]]
                    if category == "spread":
                        other, source2 = base_document(rng, SCAN_BASES[(n * 5 + 3) % len(SCAN_BASES)], build, name + "-b", one_page=True)
                        pages.append(fitz.open(source2)[0])
                        doc["blocks"] = doc["blocks"] + other["blocks"]
                    image, dpi = paper(category, pages, rng, doc)
                    image_pdf([image], target, dpi).save(target, deflate=True)
                    doc["category"] = base
                    record(doc, name)
                elif producer == "xlsx":
                    doc = make_sheet(rng, category)
                    render_xlsx(doc, build / f"{name}.xlsx")
                    office.append(("excel", build / f"{name}.xlsx", target, False))
                    pending.append((doc, name, target))
    if made.get("pdfmake"):
        run_pdfmake(made["pdfmake"], build)
    if made.get("chrome"):
        run_chrome(made["chrome"], build)
    if office:
        run_office(office, build)
    missing = 0
    for doc, name, target in pending:
        if target.exists() and target.stat().st_size > 0:
            record(doc, name)
        else:
            missing += 1
            print("not made:", name)
    print(f"{len(list(docs.glob('*.pdf')))} PDFs in {docs}, {missing} not made")


if __name__ == "__main__":
    main()
