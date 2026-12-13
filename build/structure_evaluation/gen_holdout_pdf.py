"""Writes the hold-out PDF corpus: documents of other kinds, by other
producers, than gen_pdf.py writes, with a record of what each shows.

    python build/structure_evaluation/gen_holdout_pdf.py OUT [--only PRODUCER] [--category CATEGORY] [--scale 0.1]

The corpus of gen_pdf.py is the one the structure inference was adjusted
against. This one is not looked at while adjusting: it is there to tell
whether what was learnt there holds elsewhere. It differs in

    producers   typst    typeset by Typst (tagged, or with pdf_tags off)
                fitz     drawn glyph run by glyph run with PyMuPDF: rules
                         as strokes, as thin filled rectangles or as the
                         frame of every cell; text written in reading
                         order, column by column or in no order; lines set
                         to both edges by spacing every letter
                docx     HTML made a Word document by pandoc (Word's own
                         lists and table style), exported by Word
                pptx     slides exported by PowerPoint
                scan     a page as a photograph of the page: keystone,
                         uneven light, a fax, 100 dpi, a page on its side,
                         a seal over the text, tinted paper
    documents   a letter (lines set right and centred, 記 … 以上), a bill,
                a table of contents with leaders, three columns, foot
                notes, lists within lists, definitions and questions,
                English set to both edges with hyphens, headings without
                numbers, a watermark, small print, a page stored on its
                side, an A3 sheet
    tables      holdout_words.py: three rows of headings, rows heading a
                section, two levels of row groups with subtotals, cells
                of several lines, statements with negative amounts, a
                roster of narrow columns, a check list, an application
                form, a cross table, the lines of a bill
    rulings     grey hair lines, a heavy frame, a dark heading with white
                letters, a heavy line under the heading, dotted lines,
                lines between rows only, bars between columns only, one
                coloured line under the heading, coloured bands, nothing
    fonts       Yu Mincho, BIZ UD Mincho, UD Digi Kyokasho, HG Maru
                Gothic, HG Mincho E, Yu Gothic Light, HG Gothic M; Georgia,
                Calibri, Cambria, Segoe UI

writes OUT/pdf/docs/ID.pdf and OUT/pdf/truth/ID.json in the form
evaluate.py reads. Needs typst (the Python package), PyMuPDF, python-pptx,
numpy, OpenCV, pandoc, the Windows fonts and desktop Word and PowerPoint.
"""

import argparse
import html
import io
import json
import math
import random
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import corpus_common as cc  # noqa: E402
import holdout_words as hw  # noqa: E402

FONT_DIR = "C:/Windows/Fonts/"
# name -> (Typst family, regular file, bold file, Typst weight)
FONTS = {
    "yumincho": ("Yu Mincho", "yumin.ttf", "yumindb.ttf", "regular"),
    "bizmincho": ("BIZ UDMincho", "BIZ-UDMinchoM.ttc", "BIZ-UDMinchoM.ttc", "regular"),
    "kyokasho": ("UD Digi Kyokasho N", "UDDigiKyokashoN-R.ttc", "UDDigiKyokashoN-B.ttc", "regular"),
    "hgmaru": ("HGMaruGothicMPRO", "HGRSMP.TTF", "HGRSMP.TTF", "regular"),
    "hgmincho": ("HGMinchoE", "HGRME.TTC", "HGRME.TTC", "regular"),
    "yulight": ("Yu Gothic", "YuGothL.ttc", "YuGothM.ttc", "light"),
    "hggothic": ("HGGothicM", "HGRGM.TTC", "HGRGM.TTC", "regular"),
}
# MuPDF writes the fixed-pitch faces of the other collections at half their width.
FITZ_FONTS = ["yumincho", "hgmaru", "yulight", "hggothic"]
EN_FONTS = {
    "georgia": ("Georgia", "georgia.ttf", "georgiab.ttf", "regular"),
    "calibri": ("Calibri", "calibri.ttf", "calibrib.ttf", "regular"),
    "cambria": ("Cambria", "cambria.ttc", "cambriab.ttf", "regular"),
    "segoe": ("Segoe UI", "segoeui.ttf", "segoeuib.ttf", "regular"),
}
FALLBACK = "YuGothR.ttc"
TABLE_KINDS = list(hw.BUILDERS)
PROSE = ["letter", "toc", "threecol", "footnote", "nested", "definition", "english", "headings", "spaced", "rawcmap"]
INVOICE_TITLES = ["御見積書", "請求書", "注文書", "納品書", "御　見　積　書", "請　求　書"]


# ---------------------------------------------------------------------------
# Documents
# ---------------------------------------------------------------------------


def make_doc(rng, category, producer):
    """The blocks of a document, in the order they are read.

    title, heading, para: a text.  quote: a paragraph stood in at both sides.
    lines: (texts, align) short lines one under another, each its own text.
    pair: (left lines, right lines) two such blocks side by side.
    list: {ordered: None or a pattern of typst's, items: [(text, [texts under it])]}.
    toc: {leader, entries: [(level, text, page)]}.
    note_para: (text before, the foot note, text after).
    total: (label, value) set large over a line.
    table: a table of holdout_words.
    """
    english = category == "english"
    fonts = EN_FONTS if english else FONTS
    doc = {
        "category": category, "producer": producer, "columns": 1, "landscape": False, "paper": "a4", "page": "a4",
        "font": rng.choice(FITZ_FONTS if producer == "fitz" and not english else list(fonts)), "size": rng.choice([9.5, 10, 10.5, 11, 12]), "rules": "-", "english": english,
        "furniture": None, "watermark": None, "title": rng.choice(hw.TITLES[-2:] if english else hw.TITLES[:-2]),
        "prose": {"paragraphs": rng.choice(["gap", "indent", "tight"]), "align": rng.choice(["left", "both", "both"])},
    }
    pool = [s for s in hw.SENTENCES if (ord(s[0]) < 128) == english]
    if not english:
        pool += rng.sample([s for s in hw.SENTENCES if ord(s[0]) < 128], 2)
    rng.shuffle(pool)
    heads = rng.sample(hw.EN_HEADS if english else hw.HEAD_WORDS, 10)
    style = rng.choice(["num", "num", "plain"]) if english else rng.choice(["num", "dai", "square", "bracket", "plain", "paren"])
    if category == "headings":
        style = "plain"
    doc["heading_style"] = style
    blocks = [("title", doc["title"])]
    counter = {"h": 0, "t": 0, "n": 0}

    def heading():
        counter["h"] += 1
        n, word = counter["h"], heads.pop()
        blocks.append(("heading", {"num": f"{n}. {word}", "dai": f"第{n}条 {word}", "square": f"■ {word}", "bracket": f"【{word}】", "plain": word, "paren": f"（{n}）{word}"}[style]))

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

    def table(kind, **more):
        t = hw.BUILDERS[kind](rng, **more)
        counter["t"] += 1
        if t["title"]:
            t["title"] = rng.choice(["表{n} {t}", "表{n}　{t}", "【別表{n}】{t}", "Table {n}: {t}", "別紙{n} {t}"]).format(n=counter["t"], t=t["title"])
        t["rules"] = rng.choice(hw.RULES_FOR[kind])
        if doc["rules"] == "-":
            doc["rules"] = t["rules"]
        blocks.append(("table", t))
        return t

    # No list item is written twice in a document.
    spare = hw.LONG_ITEMS[:7] + hw.SHORT_ITEMS
    rng.shuffle(spare)

    def listing(kind=None):
        kind = kind or rng.choice(["bullet", "bullet", "1.", "(1)", "a)"])
        count = 12 if kind == "1." and rng.random() < 0.3 else rng.randrange(3, 6)
        nested = []
        for _ in range(count):
            if not spare:
                break
            item = spare.pop()
            under = [spare.pop() for _ in range(rng.randrange(1, 3))] if category == "nested" and rng.random() < 0.3 and len(spare) > 4 else []
            nested.append((item, under))
        if nested:
            blocks.append(("list", {"ordered": None if kind == "bullet" else kind, "items": nested}))

    if category in TABLE_KINDS:
        if rng.random() < 0.7:
            heading()
        if rng.random() < 0.7:
            para()
        t = table(category)
        if category == "wide":
            doc["landscape"] = True
        if rng.random() < 0.6:
            para()
    elif category == "multi":
        for kind in rng.sample([k for k in TABLE_KINDS if k != "wide"], rng.randrange(2, 4)):
            if rng.random() < 0.6:
                heading()
            if rng.random() < 0.6:
                para(1, 2)
            table(kind)
        doc["rules"] = "mixed"
        if rng.random() < 0.5:
            para(1, 2)
    elif category == "letter":
        blocks.clear()
        doc["prose"]["paragraphs"] = rng.choice(["indent", "gap"])
        blocks.append(("lines", ([f"{rng.choice(['総務', '施設', '管理', '安衛'])}第{rng.randrange(10, 999)}号", hw.era_date(rng)], "right")))
        blocks.append(("lines", (rng.choice(hw.ADDRESSEES), "left")))
        blocks.append(("lines", (rng.choice(hw.SENDERS), "right")))
        doc["title"] = rng.choice(hw.LETTER_TITLES)
        blocks.append(("title", doc["title"]))
        blocks.append(("para", "拝啓　" + rng.choice(hw.GREETINGS)))
        blocks.append(("para", "さて、" + text(1, 2) + "つきましては、下記のとおり実施いたしますので、お知らせいたします。"))
        blocks.append(("para", rng.choice(hw.CLOSINGS)))
        blocks.append(("lines", (["敬具"], "right")))
        blocks.append(("lines", (["記"], "center")))
        picked = sorted(rng.sample(range(len(hw.RECORD_ITEMS)), rng.randrange(3, 6)))
        items = [(f"{hw.RECORD_ITEMS[i][0]}　{rng.choice(hw.RECORD_ITEMS[i][1])}", []) for i in picked]
        blocks.append(("list", {"ordered": rng.choice(["1.", "(1)", "1"]), "items": items}))
        blocks.append(("lines", (["以上"], "right")))
    elif category == "invoice":
        blocks.clear()
        doc["title"] = rng.choice(INVOICE_TITLES)
        blocks.append(("title", doc["title"]))
        blocks.append(("lines", ([f"No. {rng.choice('ABQRS')}-{rng.randrange(10000, 99999)}", f"{rng.randrange(2025, 2028)}年{rng.randrange(1, 13)}月{rng.randrange(1, 29)}日"], "right")))
        to = rng.choice(hw.ADDRESSEES[:3] + hw.ADDRESSEES[5:])[:1]
        blocks.append(("pair", ([to[0] + " 御中"] + ([f"件名：{rng.choice(hw.EQUIPMENT)}の修繕"] if rng.random() < 0.6 else []), [s for s in rng.choice([hw.SENDERS[2], ["東都ビル管理株式会社", "登録番号 T1234567890123", "横浜市中区山下町25番地"], ["南関東設備サービス株式会社", "営業部 岡田 蓮", "TEL 044-555-0171 / FAX 044-555-0172"]])])))
        blocks.append(("para", rng.choice(["下記のとおりご請求申し上げます。", "下記のとおりお見積り申し上げます。", "毎度ありがとうございます。下記のとおり納品いたしました。"])))
        t = hw.ledger(rng)
        blocks.append(("total", (rng.choice(["ご請求金額", "お見積金額", "合計金額（税込）"]), f"¥{t['total']}-")))
        t["rules"] = rng.choice(hw.RULES_FOR["ledger"])
        doc["rules"] = t["rules"]
        blocks.append(("table", t))
        blocks.append(("lines", ([rng.choice(["支払期限：翌月末日", "有効期限：発行日より30日間", "納入場所：貴社指定場所"]), rng.choice(["振込先：みなと銀行 関内支店 普通 1234567", "お支払条件：月末締め翌月末払い", "担当：営業部 岡田（内線 214）"])], "left")))
    elif category == "toc":
        blocks.append(("lines", ([rng.choice(["目次", "目　次", "Contents"])], rng.choice(["left", "center"]))))
        entries, page = [], rng.randrange(1, 4)
        for n, word in enumerate(rng.sample(hw.HEAD_WORDS, rng.randrange(5, 10))):
            entries.append((0, f"第{n + 1}章 {word}" if style == "dai" else f"{n + 1}. {word}" if style != "plain" else word, page))
            for k, sub in enumerate(rng.sample(hw.SHORT_ITEMS, rng.choice([0, 0, 1, 2, 3]))):
                page += rng.randrange(0, 3)
                entries.append((1, f"{n + 1}.{k + 1} {sub}", page))
            page += rng.randrange(1, 9)
        blocks.append(("toc", {"leader": rng.choice([".", ".", "…", "・", ""]), "entries": entries}))
        heading()
        para(2, 3)
    elif category in ("threecol", "smallprint"):
        doc["columns"] = 3 if category == "threecol" else 2
        doc["size"] = rng.choice([8.5, 9, 9.5]) if category == "threecol" else rng.choice([7, 7.5, 8])
        placed = False
        while len(pool) >= 3:
            if rng.random() < 0.3:
                heading()
            para(2, 3)
            if category == "smallprint" and not placed and counter["h"] >= 1:
                placed = True
                table(rng.choice(["crosstab", "numeric", "checklist"]))
    elif category == "footnote":
        for _ in range(rng.randrange(2, 4)):
            heading()
            for _ in range(rng.randrange(1, 3)):
                if rng.random() < 0.6 and len(pool) >= 3:
                    counter["n"] += 1
                    blocks.append(("note_para", (text(1, 2), rng.choice(hw.SHORT_ITEMS + hw.NOTES) + "。", text(1, 1))))
                else:
                    para(2, 3)
    elif category == "nested":
        for _ in range(rng.randrange(2, 4)):
            heading()
            para(1, 2)
            listing()
    elif category == "definition":
        heading()
        para(1, 2)
        blocks.append(("define", rng.sample(hw.TERMS[:8], rng.randrange(3, 6))))
        heading()
        blocks.append(("qa", rng.sample(hw.QUESTIONS, rng.randrange(2, 5))))
    elif category == "english":
        for _ in range(rng.randrange(2, 4)):
            heading()
            for _ in range(rng.randrange(1, 3)):
                para(2, 4)
        blocks.append(("define", hw.TERMS[8:]))
    elif category == "headings":
        for _ in range(rng.randrange(3, 6)):
            heading()
            para(1, 3)
            if rng.random() < 0.4:
                body = text(1, 2)
                if body:
                    blocks.append(("quote", body))
    elif category == "spaced":
        doc["prose"]["align"] = "both"
        doc["tracking"] = rng.choice([0.0, 0.3, 0.6, 1.0])
        if rng.random() < 0.5:
            blocks.append(("lines", (rng.choice(hw.SENDERS), "left")))
        for _ in range(rng.randrange(2, 4)):
            heading()
            for _ in range(rng.randrange(1, 4)):
                para(1, 4)
            if rng.random() < 0.4:
                listing("bullet")
    elif category == "watermark":
        doc["watermark"] = rng.choice(hw.WATERMARKS)
        heading()
        para(2, 3)
        table(rng.choice(["crosstab", "checklist", "sections", "numeric"]))
        heading()
        para(2, 4)
        para(1, 3)
    elif category in ("rotated", "a3"):
        doc["landscape"] = True
        doc["page"] = category
        if category == "a3":
            doc["paper"] = "a3"
        heading()
        para(1, 2)
        table(rng.choice(["wide", "multilevel"]))
        para(1, 2)
    else:
        raise ValueError(category)
    if category in ("letter", "invoice", "toc") and rng.random() < 0.3:
        doc["paper"] = doc["page"] = rng.choice(["jis-b5", "us-letter"])
    if producer in ("typst", "fitz") and category not in ("rotated",) and rng.random() < 0.35:
        number = rng.choice(["n / N", "Page n of N", "– n –", "n"])
        head = rng.choice([None, f"{doc['title']}", f"文書番号 FM-{rng.randrange(100, 999)}　第{rng.randrange(1, 9)}版", "社内限り"]) if not english else rng.choice([None, "Internal use only"])
        doc["furniture"] = {"number": number, "header": head, "rule": rng.random() < 0.5}
    doc["blocks"] = blocks
    return doc


def flat_list(body):
    """The items of a list as they are numbered: (level, marker, text)."""
    out = []
    pattern = body["ordered"]
    for n, (item, under) in enumerate(body["items"]):
        if pattern is None:
            mark = "•"
        elif pattern == "a)":
            mark = f"{chr(97 + n)})"
        else:
            mark = pattern.replace("1", str(n + 1))
        out.append((0, mark, item))
        out += [(1, "–", u) for u in under]
    return out


def truth_of(doc, name):
    texts, tables, note = [], [], 0
    for kind, body in doc["blocks"]:
        if kind in ("title", "heading", "para"):
            texts.append({"role": kind, "text": body})
        elif kind == "quote":
            texts.append({"role": "para", "text": body})
        elif kind == "lines":
            texts += [{"role": "line", "text": line} for line in body[0]]
        elif kind == "pair":
            # Two blocks side by side: which is read first is not recorded.
            texts += [{"role": "line", "text": line, "unordered": True} for side in body for line in side]
        elif kind == "total":
            texts.append({"role": "line", "text": f"{body[0]} {body[1]}"})
        elif kind == "list":
            texts += [{"role": "list", "text": item, "marker": mark} for _, mark, item in flat_list(body)]
        elif kind == "toc":
            texts += [{"role": "line", "text": entry} for _, entry, _ in body["entries"]]
        elif kind == "note_para":
            note += 1
            texts.append({"role": "para", "text": f"{body[0]}{note}{body[2]}", "footnote": True})
        elif kind == "define":
            for term, meaning in body:
                texts.append({"role": "line", "text": term})
                texts.append({"role": "para", "text": meaning})
        elif kind == "qa":
            for n, (q, a) in enumerate(body):
                texts.append({"role": "para", "text": f"Q{n + 1}. {q}"})
                texts.append({"role": "para", "text": f"A{n + 1}. {a}"})
        elif kind == "table":
            t = body
            if t["unit"]:
                texts.append({"role": "line", "text": t["unit"]})
            if t["title"] and not t["below"]:
                texts.append({"role": "caption", "text": t["title"], "table": len(tables)})
            tables.append({k: v for k, v in t.items() if k != "total"} | {"beside": False})
            if doc["producer"] == "docx" and t["merges"]:
                # Word draws the table pandoc makes without rulings between
                # its cells and tags no span: the page does not show them.
                tables[-1]["unjudged"] = sorted(set(tables[-1].get("unjudged", [])) | {"merges"})
            if t["title"] and t["below"]:
                texts.append({"role": "caption", "text": t["title"], "table": len(tables) - 1})
            if t["note"]:
                texts.append({"role": "note", "text": t["note"], "table": len(tables) - 1})
    # The foot notes stand at the foot of the page, after the text above them.
    note = 0
    for kind, body in doc["blocks"]:
        if kind == "note_para":
            note += 1
            texts.append({"role": "list", "text": body[1], "marker": str(note), "unordered": True})
    features = {k: doc[k] for k in ("rules", "font", "size", "columns", "landscape", "page")}
    features["furniture"] = bool(doc["furniture"])
    features.update({k: doc[k] for k in ("tagged", "dpi", "degrade", "draw", "order", "tracking", "cmap") if k in doc})
    if doc["watermark"]:
        features["watermark"] = True
    if doc["category"] in PROSE + ["smallprint"]:
        features.update(doc["prose"])
    record = {"id": name, "source": "pdf", "producer": doc["producer"], "category": doc["category"], "features": features, "texts": texts, "tables": tables, "figures": []}
    if doc["furniture"]:
        # What stands at the head and the foot of every page, as patterns of the text without spaces.
        f = doc["furniture"]
        patterns = [{"n / N": r"\d+/\d+", "Page n of N": r"Page\d+of\d+", "– n –": r"[–-]\d+[–-]", "n": r"\d+"}[f["number"]]]
        if f["header"]:
            patterns.append(re.escape(cc.norm(f["header"])))
        record["furniture"] = patterns
    if doc["watermark"]:
        record["watermark"] = doc["watermark"]
    # Letters the pages show that the texts above do not hold.
    record["also_written"] = "".join(sorted(set(((doc["furniture"] or {}).get("header") or "") + (doc["watermark"] or "") + doc.get("subtitle", "") + ("\u3000" if any(kind == "total" for kind, _ in doc["blocks"]) else ""))))
    return record


# ---------------------------------------------------------------------------
# Typst
# ---------------------------------------------------------------------------


def ts(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'


def stroke(width, colour, dash=False):
    if not width:
        return "none"
    return f'(thickness: {width}pt, paint: rgb("{colour}"){", dash: \"dotted\"" if dash else ""})'


def typst_table(t, doc, small=False):
    rule = hw.RULES[t["rules"]]
    grid, hidden = t["grid"], cc.covered(t)
    spans = {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
    rows, cols, header = len(grid), len(grid[0]), t["header_rows"]
    inner = stroke(rule["inner"], rule["colour"], rule.get("dash"))
    sides = []
    if rule["h"] == "all":
        sides += [f"top: {inner}", f"bottom: {inner}"]
    if rule["v"] == "all":
        sides += [f"left: {inner}", f"right: {inner}"]
    form = t["kind"] == "appform"
    head_bold = t["rules"] in ("underhead", "open", "bands", "darkhead", "vbars")
    fills = []
    if rule.get("head") and header:
        fills.append(f'if y < {header} {{ rgb("{rule["head"]}") }}')
    if rule.get("band"):
        fills.append(f'if y >= {header} and calc.odd(y - {header}) {{ rgb("{rule["band"]}") }}')
    align = "(x, y) => (" + ", ".join({"l": "left", "r": "right", "c": "center"}[a] for a in t["aligns"]) + ",).at(x) + horizon"
    if t["kind"] == "multiline":
        columns = "(auto, 1.3fr, auto, 1fr)"
    elif form:
        columns = "(auto, 1fr, auto, 1fr)"
    else:
        columns = "(" + "auto, " * cols + ")"
    inset = "(x: 2pt, y: 3pt)" if t["kind"] == "wide" else f"(x: {5 if rule['v'] == 'all' else 9}pt, y: {4 if not small else 3}pt)"
    out = [f"table(columns: {columns}, align: {align}, inset: {inset}, stroke: {'(x, y) => (' + ', '.join(sides) + ')' if sides else 'none'}, fill: (x, y) => {' else '.join(fills) if fills else 'none'},"]

    def cell(r, c):
        text = ts(grid[r][c])
        head = r < header
        label = form and c in (0, 2) and (r, c) not in hidden and grid[r][c]
        more = []
        rs, cs = spans.get((r, c), (1, 1))
        if rs > 1:
            more.append(f"rowspan: {rs}")
        if cs > 1:
            more.append(f"colspan: {cs}")
        if head and t["kind"] != "appform":
            more.append("align: center + horizon")
        elif t["kind"] in ("sections", "ledger", "rowgroup2", "appform") and cs > 1:
            more.append("align: left + horizon" if t["kind"] != "ledger" else "align: right + horizon")
        if label and rule.get("head"):
            more.append(f'fill: rgb("{rule["head"]}")')
        colour = rule.get("head_text") if (head or label) and rule.get("head") else None
        if colour or (head and head_bold):
            text = f'text({"fill: rgb(" + chr(34) + colour + chr(34) + "), " if colour else ""}weight: "bold", {text})'
        return f"table.cell({', '.join(more + [text])})"

    if header:
        out.append("table.header(repeat: false, " + ", ".join(cell(r, c) for r in range(header) for c in range(cols) if (r, c) not in hidden) + "),")
    for r in range(header, rows):
        out.append(", ".join(cell(r, c) for c in range(cols) if (r, c) not in hidden) + ",")
    outer = stroke(rule["outer"], rule["colour"])
    if rule["outer"]:
        out.append(f"table.hline(y: 0, stroke: {outer}), table.hline(y: {rows}, stroke: {outer}), table.vline(x: 0, stroke: {outer}), table.vline(x: {cols}, stroke: {outer}),")
    if rule.get("top_bottom"):
        edge = stroke(rule["top_bottom"], rule["colour"])
        out.append(f"table.hline(y: 0, stroke: {edge}), table.hline(y: {rows}, stroke: {edge}),")
    if rule.get("under") and header:
        out.append(f"table.hline(y: {header}, stroke: {stroke(rule['under'], rule['colour'])}),")
    out.append(")")
    body = "\n".join(out)
    size = doc["size"] - (2.5 if t["kind"] == "wide" else 0.5 if small else 0)
    if t["kind"] == "wide" and len(grid[0]) > 26 and doc["paper"] != "a3":
        size = 6.5
    parts = []
    if t["title"] and not t["below"]:
        parts.append(f"block(above: 1em, below: 0.5em, {ts(t['title'])})")
    table = f"text(size: {size}pt, {body})"
    if t["unit"]:
        table = f"grid(columns: 1, row-gutter: 0.4em, align(right, text(size: {doc['size'] - 1}pt, {ts(t['unit'])})), {table})"
    parts.append(f"block(above: 0.6em, below: 0.6em, {table})")
    if t["title"] and t["below"]:
        parts.append(f"block(above: 0.5em, below: 0.6em, {ts(t['title'])})")
    if t["note"]:
        parts.append(f"block(above: 0.4em, below: 1em, text(size: {doc['size'] - 1}pt, {ts(t['note'])}))")
    return "\n".join("#" + p for p in parts)


def render_typst(doc):
    fonts = EN_FONTS if doc["english"] else FONTS
    family, _, _, weight = fonts[doc["font"]]
    size, prose = doc["size"], doc["prose"]
    lead = {"gap": 0.75, "indent": 0.8, "tight": 0.7}[prose["paragraphs"]]
    space = {"gap": 1.3, "indent": lead, "tight": lead}[prose["paragraphs"]]
    indent = "1em" if prose["paragraphs"] == "indent" else "0em"
    margin = "(x: 12mm, y: 12mm)" if doc["category"] == "smallprint" else "(x: 22mm, y: 20mm)"
    page = [f'paper: "{doc["paper"]}"', f"flipped: {'true' if doc['landscape'] else 'false'}", f"margin: {margin}", f"columns: {doc['columns']}"]
    f = doc["furniture"]
    if f:
        number = {"n / N": 'counter(page).display("1 / 1", both: true)', "Page n of N": "counter(page).display((n, total) => [Page #n of #total], both: true)", "– n –": "counter(page).display(n => [– #n –])", "n": 'counter(page).display("1")'}[f["number"]]
        page.append(f"footer: context align(center, text(size: 8pt, {number}))")
        if f["header"]:
            line = "#v(-0.6em)#line(length: 100%, stroke: 0.4pt)" if f["rule"] else ""
            page.append(f"header: [#align(right, text(size: 8pt, {ts(f['header'])})){line}]")
    if doc["watermark"]:
        page.append(f'background: rotate(-35deg, text(size: {96 if len(doc["watermark"]) < 4 else 60}pt, fill: luma(228), weight: "bold", {ts(doc["watermark"])}))')
    out = [
        f"#set document(title: {ts(doc['title'])})",
        f"#set page({', '.join(page)})",
        "#set columns(gutter: 7mm)",
        f'#set text(font: ("{family}", "Yu Gothic"), size: {size}pt, weight: "{weight}", lang: "{"en" if doc["english"] else "ja"}")',
        f"#set par(justify: {'true' if prose['align'] == 'both' else 'false'}, leading: {lead}em, spacing: {space}em, first-line-indent: (amount: {indent}, all: true))",
        f'#show heading: set text(size: {size + 1.5}pt, weight: "bold")',
        "#show heading: set block(above: 1.5em, below: 0.9em)",
        '#set list(indent: 0.6em, body-indent: 0.6em, marker: ([•], [–]))',
        "#set enum(indent: 0.6em, body-indent: 0.6em)",
        "#let lines(side, ..texts) = { set par(first-line-indent: 0em, justify: false, spacing: 0.7em); align(side, texts.pos().map(t => par(t)).join()) }",
    ]
    note = 0
    for kind, body in doc["blocks"]:
        if kind == "title":
            wide = doc["category"] in ("letter", "invoice")
            title = f'block(above: {1.6 if wide else 0}em, below: 1.4em, align({"center" if wide or doc["producer"] == "scan" or len(body) % 2 else "left"}, text(size: {size + (7 if doc["category"] == "invoice" else 4)}pt, weight: "bold", {ts(body)})))'
            out.append(f"#place(top + center, scope: \"parent\", float: true, {title})" if doc["columns"] > 1 else "#" + title)
        elif kind == "heading":
            out.append(f"#heading(level: 2, {ts(body)})")
        elif kind == "para":
            out.append(f"#{ts(body)}\n")
        elif kind == "quote":
            bar = ', stroke: (left: 2pt + luma(150))' if len(body) % 2 else ""
            out.append(f"#block(inset: (left: 2.5em, right: 2.5em){bar}, {ts(body)})\n")
        elif kind == "lines":
            texts, side = body
            out.append(f"#lines({side}, {', '.join(ts(t) for t in texts)})\n#v(0.6em)")
        elif kind == "pair":
            left, right = body
            out.append(f"#grid(columns: (1fr, 1fr), lines(left, {', '.join(ts(t) for t in left)}), lines(right, {', '.join(ts(t) for t in right)}))\n#v(0.8em)")
        elif kind == "total":
            out.append(f'#align(center, box(stroke: (bottom: 1pt), inset: (bottom: 4pt, x: 6pt), text(size: {size + 4}pt, weight: "bold")[#{ts(body[0])}#h(2em)#{ts(body[1])}]))\n#v(0.6em)')
        elif kind == "list":
            items = []
            for item, under in body["items"]:
                sub = f" #list(tight: true, marker: [–], {', '.join('[#' + ts(u) + ']' for u in under)},)" if under else ""
                items.append(f"[#{ts(item)}{sub}]")
            if body["ordered"] is None:
                out.append(f"#list(tight: true, {', '.join(items)},)\n")
            else:
                out.append(f'#enum(tight: true, numbering: "{body["ordered"]}", {", ".join(items)},)\n')
        elif kind == "toc":
            fill = f"box(width: 1fr, repeat({ts(body['leader'])}))" if body["leader"] else "h(1fr)"
            for level, entry, page_no in body["entries"]:
                out.append(f"#block(above: 0.75em, below: 0.75em, inset: (left: {level * 1.5}em))[#{ts(entry)} #{fill} #{ts(str(page_no))}]")
            out.append("#v(1.2em)")
        elif kind == "note_para":
            out.append(f"#{ts(body[0])}#footnote[#{ts(body[1])}]#{ts(body[2])}\n")
        elif kind == "define":
            for term, meaning in body:
                out.append(f'#block(above: 1em, below: 0.5em, text(weight: "bold", {ts(term)}))')
                out.append(f"#block(above: 0.5em, inset: (left: 2em), {ts(meaning)})")
        elif kind == "qa":
            for n, (q, a) in enumerate(body):
                out.append(f'#block(above: 1.1em, below: 0.6em, text(weight: "bold", {ts(f"Q{n + 1}. {q}")}))')
                out.append(f"#block(above: 0.6em, {ts(f'A{n + 1}. {a}')})")
        elif kind == "table":
            out.append(typst_table(body, doc, small=doc["columns"] > 1))
    return "\n".join(out) + "\n"


def stored_on_its_side(path):
    """Rewrites a landscape PDF as upright pages with /Rotate: what is
    shown is the same, what is stored is turned a quarter."""
    import fitz

    source = fitz.open(path)
    out = fitz.open()
    for page in source:
        w, h = page.rect.width, page.rect.height
        new = out.new_page(width=h, height=w)
        new.show_pdf_page(new.rect, source, page.number, rotate=90)
        new.set_rotation(90)
    data = out.tobytes(garbage=3, deflate=True)
    source.close()
    Path(path).write_bytes(data)


# ---------------------------------------------------------------------------
# Drawn with PyMuPDF
# ---------------------------------------------------------------------------

NO_START = set("、。，．）」』】％)]!?！？ー・")
PAPERS = {"a4": (595.3, 841.9), "jis-b5": (515.9, 728.5), "us-letter": (612, 792), "a3": (841.9, 1190.6)}


class Sheet:
    """Pages drawn run by run. Everything is first gathered as text runs,
    fills and line segments for each page; `save` writes them in the order
    and the manner the document asks for."""

    def __init__(self, doc, rng):
        import fitz

        self.fitz, self.doc, self.rng = fitz, doc, rng
        _, regular, bold, _ = (EN_FONTS if doc["english"] else FONTS)[doc["font"]]
        self.fonts = {"r": fitz.Font(fontfile=FONT_DIR + regular), "b": fitz.Font(fontfile=FONT_DIR + bold), "f": fitz.Font(fontfile=FONT_DIR + FALLBACK)}
        w, h = PAPERS[doc["paper"]]
        self.size = (h, w) if doc["landscape"] else (w, h)
        self.margin = rng.choice([48, 56, 68])
        self.left, self.right = self.margin, self.size[0] - self.margin
        self.top, self.bottom = self.margin + (14 if doc["furniture"] else 0), self.size[1] - self.margin - (10 if doc["furniture"] else 0)
        self.pages = []
        self.new_page()

    def new_page(self):
        self.pages.append({"text": [], "fills": [], "lines": [], "group": 0})
        self.y = self.top

    @property
    def page(self):
        return self.pages[-1]

    def room(self, height):
        if self.y + height > self.bottom:
            self.new_page()

    # -- measuring --------------------------------------------------------
    def font_of(self, ch, key):
        return key if self.fonts[key].has_glyph(ord(ch)) else "f"

    def width(self, text, key, size):
        return sum(self.fonts[self.font_of(ch, key)].text_length(ch, size) for ch in text)

    def wrap(self, text, key, size, width, first=0.0):
        """The lines of a text set in `width`: broken between any two CJK
        letters, between words elsewhere, never before a closing sign."""
        lines = []
        for part in text.split("\n"):
            tokens = re.findall(r"[ -~]+?(?: +|$|(?=[^ -~]))|[^ -~]", part)
            tokens = [w for token in tokens for w in (re.findall(r"\S+ *| +", token) if token.isascii() else [token])]
            line, used = "", first
            for at, token in enumerate(tokens):
                w = self.width(token.rstrip() or token, key, size)
                if line and used + w > width and token not in NO_START:
                    lines.append(line.rstrip())
                    line, used = "", 0.0
                line += token
                used += self.width(token, key, size)
            lines.append(line.rstrip())
        return lines

    # -- gathering --------------------------------------------------------
    def put(self, x, y, text, key="r", size=10.0, colour=(0, 0, 0), spread=0.0, order=None):
        """A run of text from x on the base line y; with `spread` every
        letter is placed by itself that much further on."""
        runs, at = [], x
        if spread:
            for ch in text:
                font = self.font_of(ch, key)
                if ch != " ":
                    runs.append((at, ch, font))
                at += self.fonts[font].text_length(ch, size) + spread
        else:
            start, piece, font = x, "", None
            for ch in text:
                f = self.font_of(ch, key)
                if piece and f != font:
                    runs.append((start, piece, font))
                    start, piece = at, ""
                font = f
                piece += ch
                at += self.fonts[f].text_length(ch, size)
            if piece:
                runs.append((start, piece, font))
        for rx, piece, font in runs:
            self.page["text"].append({"x": rx, "y": y, "text": piece, "font": font, "size": size, "colour": colour, "order": order if order is not None else (self.page["group"], len(self.page["text"]))})
        return at

    def paragraph(self, text, size, key="r", left=None, right=None, first=0.0, hang=0.0, lead=1.6, both=False, side="left", after=0.0, colour=(0, 0, 0)):
        left = self.left if left is None else left
        right = self.right if right is None else right
        lines = self.wrap(text, key, size, right - left - hang, first - hang if first else 0.0)
        tracking = self.doc.get("tracking", 0.0) if both else 0.0
        for n, line in enumerate(lines):
            self.room(size * lead)
            x = left + (first if n == 0 else hang)
            natural = self.width(line, key, size)
            if side == "right":
                x = right - natural
            elif side == "center":
                x = (left + right - natural) / 2
            spread = 0.0
            if both and n < len(lines) - 1 and len(line) > 1:
                spread = (right - x - natural) / (len(line) - 1)
                if spread > size * 0.5:
                    spread = 0.0
            elif both and tracking:
                spread = min(tracking, (right - x - natural) / max(1, len(line) - 1))
            self.put(x, self.y + size * 1.05, line, key, size, colour, spread=spread)
            self.y += size * lead
        self.y += after

    def segment(self, x0, y0, x1, y1, width, colour, dash=False):
        self.page["lines"].append((round(x0, 2), round(y0, 2), round(x1, 2), round(y1, 2), width, colour, dash))

    # -- a table ----------------------------------------------------------
    def table(self, t, size):
        doc, rule = self.doc, hw.RULES[t["rules"]]
        grid, hidden = t["grid"], cc.covered(t)
        spans = {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
        rows, cols, header = len(grid), len(grid[0]), t["header_rows"]
        narrow = t["kind"] == "wide"
        if narrow:
            size = min(size - 2, 8) if cols < 27 else 6
        pad = 2.0 if narrow else 4.5 if rule["v"] == "all" else 9.0
        lead = size * 1.3
        form = t["kind"] == "appform"
        head_bold = t["rules"] in ("underhead", "open", "bands", "darkhead", "vbars")
        avail = self.right - self.left

        def face(r, c):
            return "b" if (r < header and head_bold) or (form and c in (0, 2) and rule.get("head_text")) else "r"

        widths = [12.0] * cols
        for r in range(rows):
            for c in range(cols):
                if grid[r][c] and spans.get((r, c), (1, 1))[1] == 1:
                    widths[c] = max(widths[c], max(self.width(line, face(r, c), size) for line in grid[r][c].split("\n")) + 2 * pad + 1)
        widths = [min(w, avail * 0.36) for w in widths]
        if form:
            widths = [widths[0], max(widths[1], (avail - widths[0] - widths[2]) / 2), widths[2], max(widths[3], (avail - widths[0] - widths[2]) / 2)]
        if sum(widths) > avail:
            widths = [w * avail / sum(widths) for w in widths]
        xs = [self.left]
        for w in widths:
            xs.append(xs[-1] + w)
        wrapped, heights = {}, [0.0] * rows
        for r in range(rows):
            for c in range(cols):
                if (r, c) in hidden:
                    continue
                rs, cs = spans.get((r, c), (1, 1))
                wrapped[r, c] = self.wrap(grid[r][c], face(r, c), size, xs[c + cs] - xs[c] - 2 * pad) if grid[r][c] else []
                if rs == 1:
                    heights[r] = max(heights[r], max(1, len(wrapped[r, c])) * lead + 5)
        total = sum(heights)
        self.room(min(total, self.bottom - self.top) + (lead * 2 if t["title"] else 0))
        if t["unit"]:
            self.put(xs[-1] - self.width(t["unit"], "r", size - 1), self.y + size, t["unit"], "r", size - 1)
            self.y += size * 1.5
        if t["title"] and not t["below"]:
            self.put(self.left, self.y + size, t["title"], "r", doc["size"])
            self.y += doc["size"] * 1.6
        ys = [self.y]
        for h in heights:
            ys.append(ys[-1] + h)
        ink = tuple(int(rule["colour"][i : i + 2], 16) / 255 for i in (0, 2, 4))

        def shade(code):
            return tuple(int(code[i : i + 2], 16) / 255 for i in (0, 2, 4))

        self.page["group"] += 1
        group = self.page["group"]
        edges = {}

        def edge(x0, y0, x1, y1):
            flat = y0 == y1
            if flat and (y0 in (ys[0], ys[-1])):
                width, dash = rule["outer"] or rule.get("top_bottom", 0), False
                if not width and rule["h"] == "all":
                    width = rule["inner"]
            elif not flat and (x0 in (xs[0], xs[-1])):
                width, dash = rule["outer"], False
                if not width and rule["v"] == "all" and rule["outer"]:
                    width = rule["inner"]
            elif flat:
                width, dash = (rule["inner"] if rule["h"] == "all" else 0), rule.get("dash", False)
                if header and y0 == ys[header] and rule.get("under"):
                    width, dash = rule["under"], False
            else:
                width, dash = (rule["inner"] if rule["v"] == "all" else 0), rule.get("dash", False)
            if width:
                edges.setdefault((x0, y0, x1, y1), (width, dash))
                if doc.get("draw") == "cells":
                    self.segment(x0, y0, x1, y1, width, ink, dash)

        for r in range(rows):
            for c in range(cols):
                if (r, c) in hidden:
                    continue
                rs, cs = spans.get((r, c), (1, 1))
                x0, y0, x1, y1 = xs[c], ys[r], xs[c + cs], ys[r + rs]
                fill = None
                if rule.get("head") and (r < header or (form and c in (0, 2) and grid[r][c])):
                    fill = rule["head"]
                elif rule.get("band") and r >= header and (r - header) % 2 == 1:
                    fill = rule["band"]
                if fill:
                    self.page["fills"].append((x0, y0, x1, y1, shade(fill)))
                # The frame of the cell, a side of it for every cell it runs along.
                for k in range(cs):
                    edge(xs[c + k], y0, xs[c + k + 1], y0)
                    edge(xs[c + k], y1, xs[c + k + 1], y1)
                for k in range(rs):
                    edge(x0, ys[r + k], x0, ys[r + k + 1])
                    edge(x1, ys[r + k], x1, ys[r + k + 1])
                lines = wrapped[r, c]
                if not lines:
                    continue
                head = r < header
                side = "c" if head and not form else t["aligns"][c]
                if cs > 1 and t["kind"] in ("sections", "rowgroup2", "appform"):
                    side = "l"
                if cs > 1 and t["kind"] == "ledger":
                    side = "r"
                colour = shade(rule["head_text"]) if rule.get("head_text") and (head or (form and c in (0, 2))) else (0, 0, 0)
                top = (y0 + y1) / 2 - len(lines) * lead / 2
                for n, line in enumerate(lines):
                    w = self.width(line, face(r, c), size)
                    x = x0 + pad if side == "l" else x1 - pad - w if side == "r" else (x0 + x1 - w) / 2
                    order = {"columns": (group, c, r, n), "reading": (group, r, c, n)}.get(doc.get("order"), (group, r, c, n))
                    self.put(x, top + n * lead + size * 0.98, line, face(r, c), size, colour, order=order)
        if rule.get("under") and header and not rule["h"] == "all" and rule["v"] == "none":
            edges[(xs[0], ys[header], xs[-1], ys[header])] = (rule["under"], False)
        if doc.get("draw") != "cells":
            for (x0, y0, x1, y1), (width, dash) in edges.items():
                self.segment(x0, y0, x1, y1, width, ink, dash)
        self.y = ys[-1] + 4
        self.page["group"] += 1
        if t["title"] and t["below"]:
            self.put(self.left, self.y + size, t["title"], "r", doc["size"])
            self.y += doc["size"] * 1.6
        if t["note"]:
            self.put(self.left, self.y + size, t["note"], "r", doc["size"] - 1)
            self.y += doc["size"] * 1.5
        self.y += doc["size"] * 0.8

    # -- writing ----------------------------------------------------------
    def save(self, path):
        fitz, doc, rng = self.fitz, self.doc, self.rng
        out = fitz.open()
        f = doc["furniture"]
        for number, gathered in enumerate(self.pages, 1):
            page = out.new_page(width=self.size[0], height=self.size[1])
            shape = page.new_shape()
            for x0, y0, x1, y1, colour in gathered["fills"]:
                shape.draw_rect(fitz.Rect(x0, y0, x1, y1))
                shape.finish(fill=colour, color=None, width=0)
            if doc["watermark"]:
                writer = fitz.TextWriter(page.rect, color=(0.89, 0.89, 0.89))
                big = 90 if len(doc["watermark"]) < 4 else 56
                w = sum(self.fonts[self.font_of(ch, "b")].text_length(ch, big) for ch in doc["watermark"])
                centre = fitz.Point(self.size[0] / 2, self.size[1] / 2)
                x = centre.x - w / 2
                for ch in doc["watermark"]:
                    font = self.fonts[self.font_of(ch, "b")]
                    writer.append((x, centre.y + big * 0.35), ch, font=font, fontsize=big)
                    x += font.text_length(ch, big)
                writer.write_text(page, morph=(centre, fitz.Matrix(35)))
            for x0, y0, x1, y1, width, colour, dash in gathered["lines"]:
                if doc.get("draw") == "rects":
                    half = width / 2
                    shape.draw_rect(fitz.Rect(x0 - half, y0 - half, x1 + half, y1 + half))
                    shape.finish(fill=colour, color=None, width=0)
                else:
                    shape.draw_line((x0, y0), (x1, y1))
                    shape.finish(color=colour, width=width, dashes="[1 2] 0" if dash else None)
            shape.commit()
            runs = list(gathered["text"])
            if f:
                label = {"n / N": f"{number} / {len(self.pages)}", "Page n of N": f"Page {number} of {len(self.pages)}", "– n –": f"– {number} –", "n": str(number)}[f["number"]]
                w = self.width(label, "r", 8)
                runs.append({"x": (self.size[0] - w) / 2, "y": self.size[1] - self.margin + 14, "text": label, "font": "r", "size": 8, "colour": (0, 0, 0), "order": (10**6, 0)})
                if f["header"]:
                    at, piece_x = [], self.right - self.width(f["header"], "r", 8)
                    for ch in f["header"]:
                        font = self.font_of(ch, "r")
                        runs.append({"x": piece_x, "y": self.margin + 2, "text": ch, "font": font, "size": 8, "colour": (0, 0, 0), "order": (-1, len(runs))})
                        piece_x += self.fonts[font].text_length(ch, 8)
                    if f["rule"]:
                        page.draw_line((self.left, self.margin + 6), (self.right, self.margin + 6), width=0.4)
            if doc.get("order") == "shuffled":
                rng.shuffle(runs)
            else:
                runs.sort(key=lambda run: run["order"])
            writers = {}
            for run in runs:
                writer = writers.setdefault(run["colour"], fitz.TextWriter(page.rect, color=run["colour"]))
                writer.append((run["x"], run["y"]), run["text"], font=self.fonts[run["font"]], fontsize=run["size"])
            for writer in writers.values():
                writer.write_text(page)
        if doc.get("cmap") != "raw":
            drawn = {}
            for gathered in self.pages:
                for run in gathered["text"]:
                    drawn.setdefault(run["font"], set()).update(run["text"])
            for key in self.fonts:
                drawn.setdefault(key, set()).update((doc["watermark"] or "") + "0123456789 /–PageofInternal use only" + ((doc["furniture"] or {}).get("header") or ""))
            by_name = {}
            for key, letters in drawn.items():
                by_name.setdefault(self.fonts[key].name, (self.fonts[key], set()))[1].update(letters)
            unicode_maps(out, by_name)
        out.set_metadata({"title": doc["title"], "producer": "holdout-fitz"})
        out.save(path, garbage=3, deflate=True)
        out.close()


def unicode_maps(pdf, fonts):
    """Writes the ToUnicode map of each font from the letters drawn with it.

    The maps MuPDF writes are made from the font, not from the text: a
    glyph that several characters share is given one of them (a space is
    read back as U+00A0), and a character beyond the basic plane is
    written as its bare code (<1f12a>), which is not UTF-16. The documents
    of the category rawcmap keep those maps; all others get these."""
    for xref in range(1, pdf.xref_length()):
        kind, value = pdf.xref_get_key(xref, "ToUnicode")
        if kind != "xref":
            continue
        name = pdf.xref_get_key(xref, "BaseFont")[1].lstrip("/").replace("#20", " ")
        if name not in fonts:
            continue
        font, letters = fonts[name]
        pairs = sorted({(font.has_glyph(ord(ch)), ch) for ch in letters if font.has_glyph(ord(ch))})
        seen, lines = set(), []
        for glyph, ch in pairs:
            if glyph not in seen:
                seen.add(glyph)
                lines.append(f"<{glyph:04x}> <{ch.encode('utf-16-be').hex()}>")
        blocks = ["\n".join([f"{len(lines[i : i + 100])} beginbfchar"] + lines[i : i + 100] + ["endbfchar"]) for i in range(0, len(lines), 100)]
        text = "\n".join([
            "/CIDInit /ProcSet findresource begin", "12 dict begin", "begincmap",
            "/CIDSystemInfo <</Registry(Adobe)/Ordering(UCS)/Supplement 0>> def", "/CMapName /Adobe-Identity-UCS def", "/CMapType 2 def",
            "1 begincodespacerange", "<0000> <FFFF>", "endcodespacerange", *blocks,
            "endcmap", "CMapName currentdict /CMap defineresource pop", "end", "end", "",
        ])
        pdf.update_stream(int(value.split()[0]), text.encode("ascii"))


def render_fitz(doc, path, rng):
    sheet = Sheet(doc, rng)
    size, prose = doc["size"], doc["prose"]
    both = prose["align"] == "both"
    first = size if prose["paragraphs"] == "indent" else 0.0
    after = size * 0.8 if prose["paragraphs"] == "gap" else 0.0
    lead = rng.choice([1.45, 1.6, 1.8])
    for kind, body in doc["blocks"]:
        if kind == "title":
            wide = doc["category"] in ("letter", "invoice")
            big = size + (8 if doc["category"] == "invoice" else 4)
            sheet.y += size * (1.2 if wide else 0)
            sheet.paragraph(body, big, "b", side="center" if wide or len(body) % 2 else "left", lead=1.5, after=size)
        elif kind == "heading":
            sheet.y += size * 0.6
            sheet.room(size * 4)
            sheet.paragraph(body, size + 1.5, "b", lead=1.5, after=size * 0.3)
        elif kind == "para":
            sheet.paragraph(body, size, first=first, lead=lead, both=both, after=after)
        elif kind == "quote":
            sheet.y += size * 0.3
            sheet.paragraph(body, size, left=sheet.left + size * 2.5, right=sheet.right - size * 2.5, lead=lead, both=both, after=size * 0.8)
        elif kind == "lines":
            for line in body[0]:
                sheet.paragraph(line, size, side=body[1], lead=1.45)
            sheet.y += size * 0.8
        elif kind == "pair":
            top, low = sheet.y, sheet.y
            for line in body[0]:
                sheet.paragraph(line, size, right=(sheet.left + sheet.right) / 2 - 10, lead=1.45)
            low, sheet.y = sheet.y, top
            for line in body[1]:
                sheet.paragraph(line, size, left=(sheet.left + sheet.right) / 2 + 10, side="right", lead=1.45)
            sheet.y = max(low, sheet.y) + size
        elif kind == "total":
            label = f"{body[0]}　　{body[1]}"
            w = sheet.width(label, "b", size + 4)
            x = (sheet.left + sheet.right - w) / 2
            sheet.put(x, sheet.y + size + 4, label, "b", size + 4)
            sheet.segment(x - 6, sheet.y + size + 9, x + w + 6, sheet.y + size + 9, 1.0, (0, 0, 0))
            sheet.y += size * 2.6
        elif kind == "list":
            for level, mark, item in flat_list(body):
                x = sheet.left + size * (0.6 + 1.6 * level)
                gap = max(size * 1.2, sheet.width(mark, "r", size) + size * 0.5)
                sheet.room(size * lead)
                sheet.put(x, sheet.y + size * 1.05, mark, "r", size)
                sheet.paragraph(item, size, left=x + gap, lead=lead, both=both and len(item) > 40)
            sheet.y += size * 0.6
        elif kind == "toc":
            for level, entry, page_no in body["entries"]:
                sheet.room(size * 1.7)
                x = sheet.left + level * size * 1.5
                base = sheet.y + size * 1.05
                end = sheet.put(x, base, entry, "r", size)
                number = str(page_no)
                start = sheet.right - sheet.width(number, "r", size)
                sheet.put(start, base, number, "r", size)
                if body["leader"]:
                    unit = sheet.width(body["leader"], "r", size)
                    count = int((start - end - size) / unit)
                    if count > 0:
                        sheet.put(start - size * 0.4 - count * unit, base, body["leader"] * count, "r", size)
                sheet.y += size * 1.7
            sheet.y += size
        elif kind == "define":
            for term, meaning in body:
                sheet.room(size * 4)
                sheet.paragraph(term, size, "b", lead=1.5)
                sheet.paragraph(meaning, size, left=sheet.left + size * 2, lead=lead, both=both, after=size * 0.6)
        elif kind == "qa":
            for n, (q, a) in enumerate(body):
                sheet.room(size * 4)
                sheet.paragraph(f"Q{n + 1}. {q}", size, "b", lead=lead, after=size * 0.2)
                sheet.paragraph(f"A{n + 1}. {a}", size, lead=lead, both=both, after=size * 0.8)
        elif kind == "table":
            sheet.table(body, size)
    sheet.save(path)


# ---------------------------------------------------------------------------
# A Word document by pandoc; slides
# ---------------------------------------------------------------------------


def render_html(doc):
    out = [f'<!DOCTYPE html><html lang="{"en" if doc["english"] else "ja"}"><head><meta charset="utf-8"></head><body>']
    for kind, body in doc["blocks"]:
        if kind == "title":
            out.append(f"<h1>{html.escape(body)}</h1>")
        elif kind == "heading":
            out.append(f"<h2>{html.escape(body)}</h2>")
        elif kind == "para":
            out.append(f"<p>{html.escape(body)}</p>")
        elif kind == "quote":
            out.append(f"<blockquote><p>{html.escape(body)}</p></blockquote>")
        elif kind == "lines":
            out += [f"<p>{html.escape(line)}</p>" for line in body[0]]
        elif kind == "list":
            tag = "ul" if body["ordered"] is None else "ol"
            out.append(f"<{tag}>")
            for item, under in body["items"]:
                sub = "<ul>" + "".join(f"<li>{html.escape(u)}</li>" for u in under) + "</ul>" if under else ""
                out.append(f"<li>{html.escape(item)}{sub}</li>")
            out.append(f"</{tag}>")
        elif kind == "define":
            for term, meaning in body:
                out.append(f"<p><strong>{html.escape(term)}</strong></p><blockquote><p>{html.escape(meaning)}</p></blockquote>")
        elif kind == "qa":
            for n, (q, a) in enumerate(body):
                out.append(f"<p><strong>{html.escape(f'Q{n + 1}. {q}')}</strong></p><p>{html.escape(f'A{n + 1}. {a}')}</p>")
        elif kind == "table":
            t = body
            grid, hidden = t["grid"], cc.covered(t)
            spans = {(r, c): (rs, cs) for r, c, rs, cs in t["merges"]}
            if t["unit"]:
                out.append(f'<p>{html.escape(t["unit"])}</p>')
            if t["title"] and not t["below"]:
                out.append(f'<p>{html.escape(t["title"])}</p>')
            out.append("<table>")
            for r, row in enumerate(grid):
                out.append(("<thead>" if r == 0 and t["header_rows"] else "") + ("<tbody>" if r == t["header_rows"] else "") + "<tr>")
                for c, text in enumerate(row):
                    if (r, c) in hidden:
                        continue
                    rs, cs = spans.get((r, c), (1, 1))
                    tag = "th" if r < t["header_rows"] else "td"
                    span = (f' rowspan="{rs}"' if rs > 1 else "") + (f' colspan="{cs}"' if cs > 1 else "")
                    side = {"l": "left", "r": "right", "c": "center"}[t["aligns"][c]]
                    out.append(f'<{tag}{span} style="text-align:{side}">{html.escape(text).replace(chr(10), "<br>")}</{tag}>')
                out.append("</tr>" + ("</thead>" if t["header_rows"] and r == t["header_rows"] - 1 else ""))
            out.append("</tbody></table>")
            if t["title"] and t["below"]:
                out.append(f'<p>{html.escape(t["title"])}</p>')
            if t["note"]:
                out.append(f'<p>{html.escape(t["note"])}</p>')
    out.append("</body></html>")
    return "\n".join(out)


def render_pptx(doc, path, rng):
    """Slides: a title slide, then a slide for each heading with what
    stands under it as bullets or a table."""
    from pptx import Presentation
    from pptx.util import Inches, Pt

    deck = Presentation()
    wide = rng.random() < 0.6
    if wide:
        deck.slide_width, deck.slide_height = Inches(13.333), Inches(7.5)
    slide = None
    for kind, body in doc["blocks"]:
        if kind == "title":
            slide = deck.slides.add_slide(deck.slide_layouts[0])
            slide.shapes.title.text = body
            slide.placeholders[1].text = doc["subtitle"]
        elif kind == "heading":
            slide = deck.slides.add_slide(deck.slide_layouts[5 if doc["slides"][body] == "table" else 1])
            slide.shapes.title.text = body
            if wide:
                # Each where its layout sets it down the slide: a placeholder
                # given only a left edge and a width is moved to the top.
                for shape in slide.placeholders:
                    top, height = shape.top, shape.height
                    shape.left, shape.top, shape.width, shape.height = Inches(0.7), top, deck.slide_width - Inches(1.4), height
        elif kind == "list":
            frame = slide.placeholders[1].text_frame
            first = True
            for level, _, item in flat_list(body):
                p = frame.paragraphs[0] if first else frame.add_paragraph()
                first = False
                p.text, p.level = item, level
                p.font.size = Pt(16)
        elif kind == "table":
            t = body
            grid, rows, cols = t["grid"], len(t["grid"]), len(t["grid"][0])
            width = deck.slide_width - Inches(1.4)
            shape = slide.shapes.add_table(rows, cols, Inches(0.7), Inches(1.7), width, Inches(0.4) * rows)
            table = shape.table
            table.first_row = bool(t["header_rows"])
            table.horz_banding = t["rules"] == "ppt_banded"
            lengths = [max(len(grid[r][c]) for r in range(rows)) + 2 for c in range(cols)]
            for c in range(cols):
                table.columns[c].width = int(width * lengths[c] / sum(lengths))
            for r in range(rows):
                for c in range(cols):
                    cell = table.cell(r, c)
                    cell.text = grid[r][c]
                    for p in cell.text_frame.paragraphs:
                        p.font.size = Pt(12 if cols > 5 or rows > 9 else 14)
            for r, c, rs, cs in t["merges"]:
                table.cell(r, c).merge(table.cell(r + rs - 1, c + cs - 1))
    deck.save(path)


def make_slides(rng):
    """A document that is a deck: every heading a slide."""
    doc = make_doc(rng, "nested", "pptx")
    doc.update(category="slides", size=rng.choice([10, 11, 12]), subtitle=f"{rng.choice(hw.SITES)}　{hw.era_date(rng)}", slides={}, furniture=None)
    blocks = [("title", doc["title"])]
    heads = rng.sample(hw.HEAD_WORDS, 5)
    doc["rules"] = rng.choice(["ppt_banded", "ppt_plain"])
    bullets = hw.LONG_ITEMS[:7] + hw.SHORT_ITEMS
    rng.shuffle(bullets)
    for n in range(rng.randrange(2, 5)):
        head = heads.pop()
        if rng.random() < 0.5:
            doc["slides"][head] = "table"
            t = hw.BUILDERS[rng.choice(["crosstab", "checklist", "rowgroup2", "multilevel", "sections"])](rng)
            t.update(title=None, note=None, unit=None, below=False, rules=doc["rules"])
            if len(t["grid"]) > 11:
                continue
            blocks += [("heading", head), ("table", t)]
        else:
            doc["slides"][head] = "list"
            kept = []
            for _ in range(rng.randrange(3, 6)):
                if len(bullets) < 3:
                    break
                kept.append((bullets.pop(), [bullets.pop() for _ in range(rng.choice([0, 0, 1, 2]))]))
            if not kept:
                continue
            blocks += [("heading", head), ("list", {"ordered": None, "items": kept})]
    doc["blocks"] = blocks
    return doc


OFFICE = r"""
param([string]$List)
$ErrorActionPreference = 'Stop'
$jobs = Get-Content -LiteralPath $List -Encoding UTF8 | ForEach-Object { ,($_ -split "`t") }
$word = $null; $ppt = $null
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
                if ($null -eq $ppt) { $ppt = New-Object -ComObject PowerPoint.Application }
                $deck = $ppt.Presentations.Open($source, $true, $false, $false)
                $deck.SaveAs($target, 32)
                $deck.Close()
            }
        } catch { Write-Output "FAILED $source $_" }
    }
} finally {
    if ($word) { $word.Quit() }
    if ($ppt) { $ppt.Quit() }
}
"""


# ---------------------------------------------------------------------------
# A page as a photograph of the page
# ---------------------------------------------------------------------------

DEGRADE = ["keystone", "shade", "fax", "lowdpi", "side", "seal", "tint"]


def photograph(source, target, rng, doc, kind):
    import cv2
    import fitz
    import numpy as np

    pdf = fitz.open(source)
    if pdf.page_count != 1:
        return False
    page = pdf[0]
    dpi = {"lowdpi": rng.choice([96, 100, 110]), "fax": 200}.get(kind, rng.choice([150, 200]))
    pix = page.get_pixmap(dpi=dpi)
    image = np.frombuffer(pix.samples, dtype=np.uint8).reshape(pix.height, pix.width, 3).copy()
    h, w = image.shape[:2]
    seed = np.random.default_rng(rng.randrange(1 << 30))
    quality, gray = 85, False
    if kind == "keystone":
        # Held over the page a little askew: the far edge is shorter.
        k, lift = rng.uniform(0.015, 0.04) * w, rng.uniform(0.005, 0.02) * h
        to = np.float32([[k, lift], [w - k * rng.uniform(0.3, 1.0), 0], [w, h], [0, h - lift]])
        matrix = cv2.getPerspectiveTransform(np.float32([[0, 0], [w, 0], [w, h], [0, h]]), to)
        image = cv2.warpPerspective(image, matrix, (w, h), flags=cv2.INTER_CUBIC, borderValue=(205, 200, 190))
        image = np.clip(image.astype(float) * 0.93 + seed.normal(0, 3, image.shape), 0, 255).astype(np.uint8)
    elif kind == "shade":
        # Lit from one corner, a shadow falling across the other.
        yy, xx = np.mgrid[0:h, 0:w]
        angle = rng.uniform(0, math.tau)
        slope = (xx * math.cos(angle) + yy * math.sin(angle)) / max(w, h)
        light = 0.62 + 0.38 * (slope - slope.min()) / (slope.max() - slope.min())
        edge = rng.uniform(0.3, 0.7) * w + (yy - h / 2) * rng.uniform(-0.3, 0.3)
        light *= np.where(xx < edge, 1.0, 0.86)
        image = np.clip(image.astype(float) * light[..., None], 0, 255).astype(np.uint8)
    elif kind == "fax":
        # Black and white, nothing between, with specks.
        mono = cv2.cvtColor(image, cv2.COLOR_RGB2GRAY)
        mono = cv2.GaussianBlur(mono, (3, 3), 0)
        mono = np.where(mono < rng.randrange(150, 190), 0, 255).astype(np.uint8)
        specks = seed.random(mono.shape) < 0.0006
        mono[specks] = 0
        image, gray, quality = np.stack([mono] * 3, axis=2), True, 60
    elif kind == "lowdpi":
        quality = 70
    elif kind == "side":
        image = np.ascontiguousarray(np.rot90(image, rng.choice([1, 3])))
    elif kind == "seal":
        # A vermilion seal over the text at the right, and two punch holes.
        cx, cy, r = int(w * rng.uniform(0.72, 0.86)), int(h * rng.uniform(0.12, 0.3)), int(dpi * 0.33)
        layer = image.copy()
        cv2.circle(layer, (cx, cy), r, (214, 48, 40), max(2, dpi // 40))
        cv2.line(layer, (cx - r // 2, cy - r), (cx - r // 2, cy + r), (214, 48, 40), max(1, dpi // 70))
        cv2.line(layer, (cx + r // 2, cy - r), (cx + r // 2, cy + r), (214, 48, 40), max(1, dpi // 70))
        image = cv2.addWeighted(layer, 0.8, image, 0.2, 0)
        for y in (0.42, 0.58):
            cv2.circle(image, (int(dpi * 0.3), int(h * y)), int(dpi * 0.12), (60, 60, 60), -1)
    elif kind == "tint":
        # Yellowed paper with the other side showing through.
        back = cv2.GaussianBlur(image[:, ::-1], (0, 0), dpi / 60)
        paper = np.array([236, 226, 196], dtype=float)
        mixed = image.astype(float) / 255 * (0.88 + 0.12 * back.astype(float) / 255)
        image = np.clip(mixed * paper + seed.normal(0, 2.5, image.shape), 0, 255).astype(np.uint8)
    ok, data = cv2.imencode(".jpg", cv2.cvtColor(image, cv2.COLOR_RGB2BGR), [cv2.IMWRITE_JPEG_QUALITY, quality])
    out = fitz.open()
    if kind == "side":
        sheet = out.new_page(width=page.rect.height, height=page.rect.width)
    else:
        sheet = out.new_page(width=page.rect.width, height=page.rect.height)
    sheet.insert_image(sheet.rect, stream=data.tobytes())
    out.save(target)
    doc.update(dpi=dpi, degrade=kind)
    return True


# ---------------------------------------------------------------------------

PLAN = {
    "typst": [("letter", 10), ("invoice", 12), ("toc", 8), ("threecol", 8), ("footnote", 8), ("nested", 10), ("definition", 8), ("english", 10), ("headings", 8)] + [(k, 8) for k in TABLE_KINDS] + [("multi", 12), ("watermark", 8), ("smallprint", 6), ("rotated", 6), ("a3", 6)],
    "fitz": [("letter", 8), ("invoice", 8), ("toc", 6), ("nested", 6), ("spaced", 10)] + [(k, 6) for k in TABLE_KINDS] + [("multi", 8), ("watermark", 6), ("rawcmap", 6)],
    "docx": [(k, 4) for k in ["nested", "definition", "english", "headings", "sections", "multilevel", "rowgroup2", "multiline", "numeric", "checklist", "appform", "crosstab", "ledger"]],
    "pptx": [("slides", 20)],
    "scan": [("letter", 5), ("invoice", 5)] + [(k, 3) for k in TABLE_KINDS],
}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--only")
    parser.add_argument("--category")
    parser.add_argument("--scale", type=float, default=1.0)
    args = parser.parse_args()
    import typst

    folder = args.out.resolve() / "pdf"
    docs, truth, build = folder / "docs", folder / "truth", folder / "build"
    for sub in (docs, truth, build):
        sub.mkdir(parents=True, exist_ok=True)
    office, pending = [], []

    def record(doc, name):
        (truth / f"{name}.json").write_text(json.dumps(truth_of(doc, name), ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")

    def compose(doc, source, target, tagged):
        source.write_text(render_typst(doc), encoding="utf-8", newline="\n")
        typst.compile(str(source), output=str(target), pdf_tags=tagged)

    for producer, plan in PLAN.items():
        if args.only and producer != args.only:
            continue
        for category, count in plan:
            if args.category and category != args.category:
                continue
            for n in range(1, max(1, round(count * args.scale)) + 1):
                name = f"{producer}-{category}-{n:03}"
                target = docs / f"{name}.pdf"
                rng = random.Random("holdout/" + name)
                if producer == "typst":
                    doc = make_doc(rng, category, producer)
                    doc["tagged"] = n % 2 == 0
                    compose(doc, build / f"{name}.typ", target, doc["tagged"])
                    if category == "rotated":
                        stored_on_its_side(target)
                    record(doc, name)
                elif producer == "fitz":
                    doc = make_doc(rng, "nested" if category == "rawcmap" else category, producer)
                    if category == "rawcmap":
                        # The ToUnicode maps as MuPDF writes them for the Yu faces.
                        doc.update(category="rawcmap", cmap="raw", font=["yumincho", "yulight"][n % 2])
                    doc["draw"] = ["strokes", "rects", "cells"][n % 3]
                    doc["order"] = ["reading", "columns", "shuffled"][(n // 3 + n) % 3]
                    render_fitz(doc, target, rng)
                    record(doc, name)
                elif producer == "docx":
                    doc = make_doc(rng, category, producer)
                    doc.update(tagged=True, font="word", rules="pandoc" if doc["rules"] != "-" else "-")
                    for kind, body in doc["blocks"]:
                        if kind == "table":
                            body["rules"] = "pandoc"
                        if kind == "list" and body["ordered"]:
                            body["ordered"] = "1."
                    source = build / f"{name}.html"
                    source.write_text(render_html(doc), encoding="utf-8")
                    subprocess.run(["pandoc", "-f", "html", "-t", "docx", "-o", str(build / f"{name}.docx"), str(source)], check=True)
                    office.append(("word", build / f"{name}.docx", target))
                    pending.append((doc, name, target))
                elif producer == "pptx":
                    doc = make_slides(rng)
                    doc.update(tagged=True, font="ppt")
                    render_pptx(doc, build / f"{name}.pptx", rng)
                    office.append(("ppt", build / f"{name}.pptx", target))
                    pending.append((doc, name, target))
                else:
                    kind = DEGRADE[(n + len(category)) % len(DEGRADE)]
                    for attempt in range(8):
                        rng = random.Random(f"holdout/{name}/{attempt}")
                        doc = make_doc(rng, category, "scan")
                        doc.update(furniture=None, size=max(doc["size"], 10.5), paper="a4", page="a4")
                        if doc["font"] == "yulight" and kind in ("fax", "lowdpi"):
                            doc["font"] = "yumincho"
                        compose(doc, build / f"{name}.typ", build / f"{name}.pdf", False)
                        if photograph(build / f"{name}.pdf", target, rng, doc, kind):
                            record(doc, name)
                            break
    if office:
        script, listing = build / "office.ps1", build / "office.txt"
        script.write_text(OFFICE, encoding="utf-8-sig")
        listing.write_text("".join(f"{a}\t{s}\t{t}\n" for a, s, t in office), encoding="utf-8-sig")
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
