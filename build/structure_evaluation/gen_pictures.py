"""Draws the picture corpus: tables, text, marked words, boxes to tick,
diagrams, charts, screens, photographs, blanks and pages of text and a
table, each with a record of what it shows, and a workbook that holds the picture so ARP imports it.

    python build/structure_evaluation/gen_pictures.py OUT [--only CATEGORY] [--count N]

writes OUT/pictures/images/ID.png (or .jpg), OUT/pictures/truth/ID.json and
OUT/pictures/docs/ID.xlsx. Every picture is drawn from its ID alone, so a
run draws the same corpus again.

Needs Pillow, numpy, openpyxl and the Windows fonts.
"""

import argparse
import json
import math
import random
import re
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

sys.path.insert(0, str(Path(__file__).parent))
import corpus_common as cc  # noqa: E402
import diagrams  # noqa: E402

S = 3
BLACK, WHITE = (0, 0, 0), (255, 255, 255)
JP = {"meiryo": "meiryo.ttc", "gothic": "msgothic.ttc", "mincho": "msmincho.ttc", "yugothic": "YuGothM.ttc", "biz": "BIZ-UDGothicR.ttc"}
JP_BOLD = {"meiryo": "meiryob.ttc", "gothic": "msgothic.ttc", "mincho": "msmincho.ttc", "yugothic": "YuGothB.ttc", "biz": "BIZ-UDGothicB.ttc"}
EN = {"arial": "arial.ttf", "times": "times.ttf", "consolas": "consola.ttf"}
EN_BOLD = {"arial": "arialbd.ttf", "times": "timesbd.ttf", "consolas": "consolab.ttf"}
SERIES = ["4472C4", "ED7D31", "A5A5A5", "FFC000", "5B9BD5", "70AD47"]
DEGRADE = ["clean"] * 11 + ["jpeg", "jpeg", "noise", "blur", "small", "small", "large", "skew", "gray"]


def rgb(text):
    return tuple(int(text[i : i + 2], 16) for i in (0, 2, 4))


def cjk(text):
    return any(ord(c) > 0x2E7F for c in text)


class Canvas:
    """A picture drawn at `S` times its measures and saved at `zoom` times
    them, recording each text drawn with its place in the saved picture."""

    def __init__(self, rng, width, height, ground=WHITE, degrade=None, jp=None, en=None):
        self.rng = rng
        self.width, self.height = math.ceil(width), math.ceil(height)
        self.image = Image.new("RGB", (self.width * S, self.height * S), ground)
        self.draw = ImageDraw.Draw(self.image)
        self.ground = ground
        self.jp = jp or rng.choice(list(JP))
        self.en = en or rng.choice(["arial", "arial", "times", "consolas"])
        self.degrade = degrade or rng.choice(DEGRADE)
        self.zoom = {"small": 0.9, "large": 2.4}.get(self.degrade, 1.5)
        self.texts = []
        self.fonts = {}

    def font(self, size, text="", bold=False):
        key = (size, cjk(text), bold)
        if key not in self.fonts:
            if cjk(text):
                name = (JP_BOLD if bold else JP)[self.jp]
            else:
                name = (EN_BOLD if bold else EN)[self.en]
            self.fonts[key] = ImageFont.truetype(cc.FONT_DIR + name, round(size * S))
        return self.fonts[key]

    def out(self, box):
        """A box [x0, y0, x1, y1] in the saved picture as [x, y, w, h]."""
        z = self.zoom
        return [round(box[0] * z), round(box[1] * z), round((box[2] - box[0]) * z), round((box[3] - box[1]) * z)]

    # -- drawing ---------------------------------------------------------
    def rect(self, box, outline=BLACK, fill=None, width=2, radius=0):
        xy = tuple(n * S for n in box)
        w = max(1, round(width * S)) if outline else 0
        if radius:
            self.draw.rounded_rectangle(xy, radius * S, fill=fill, outline=outline, width=w)
        else:
            self.draw.rectangle(xy, fill=fill, outline=outline, width=w)

    def ellipse(self, box, outline=BLACK, fill=None, width=2):
        self.draw.ellipse(tuple(n * S for n in box), fill=fill, outline=outline, width=max(1, round(width * S)) if outline else 0)

    def polygon(self, points, outline=BLACK, fill=None, width=2):
        points = [(x * S, y * S) for x, y in points]
        self.draw.polygon(points, fill=fill, outline=outline, width=max(1, round(width * S)) if outline else 0)

    def line(self, points, colour=BLACK, width=2, dash=None):
        points = [(x * S, y * S) for x, y in points]
        w = max(1, round(width * S))
        if dash is None:
            self.draw.line(points, fill=colour, width=w, joint="curve")
            return
        on, off = dash
        for (x0, y0), (x1, y1) in zip(points, points[1:]):
            length = math.hypot(x1 - x0, y1 - y0)
            at = 0.0
            while at < length:
                end = min(at + on * S, length)
                a = (x0 + (x1 - x0) * at / length, y0 + (y1 - y0) * at / length)
                b = (x0 + (x1 - x0) * end / length, y0 + (y1 - y0) * end / length)
                self.draw.line([a, b], fill=colour, width=w)
                at = end + off * S

    def head(self, tip, toward, colour=BLACK, size=10):
        (tx, ty), (fx, fy) = tip, toward
        length = math.hypot(tx - fx, ty - fy) or 1.0
        ux, uy = (tx - fx) / length, (ty - fy) / length
        bx, by = tx - ux * size, ty - uy * size
        half = size * 0.45
        self.polygon([tip, (bx - uy * half, by + ux * half), (bx + uy * half, by - ux * half)], outline=colour, fill=colour, width=1)

    def shape(self, geometry, box, fill=None, outline=BLACK, width=2):
        x0, y0, x1, y1 = box
        cx, cy, h = (x0 + x1) / 2, (y0 + y1) / 2, y1 - y0
        if geometry == "rect":
            self.rect(box, outline, fill, width)
        elif geometry == "roundRect":
            self.rect(box, outline, fill, width, radius=min(h / 2, 22))
        elif geometry == "ellipse":
            self.ellipse(box, outline, fill, width)
        elif geometry == "diamond":
            self.polygon([(cx, y0), (x1, cy), (cx, y1), (x0, cy)], outline, fill, width)
        elif geometry == "parallelogram":
            s = h * 0.35
            self.polygon([(x0 + s, y0), (x1, y0), (x1 - s, y1), (x0, y1)], outline, fill, width)
        elif geometry == "hexagon":
            s = h * 0.4
            self.polygon([(x0 + s, y0), (x1 - s, y0), (x1, cy), (x1 - s, y1), (x0 + s, y1), (x0, cy)], outline, fill, width)
        elif geometry == "can":
            cap = h * 0.15
            if fill:
                self.rect((x0, y0 + cap, x1, y1 - cap), outline=None, fill=fill)
                self.ellipse((x0, y1 - 2 * cap, x1, y1), outline=None, fill=fill)
            self.draw.arc(tuple(n * S for n in (x0, y1 - 2 * cap, x1, y1)), 0, 180, fill=outline or BLACK, width=round(width * S))
            self.line([(x0, y0 + cap), (x0, y1 - cap)], colour=outline or BLACK, width=width)
            self.line([(x1, y0 + cap), (x1, y1 - cap)], colour=outline or BLACK, width=width)
            self.ellipse((x0, y0, x1, y0 + 2 * cap), outline or BLACK, fill, width)
        else:
            raise ValueError(geometry)

    # -- text ------------------------------------------------------------
    def measure(self, text, size, bold=False):
        return self.draw.textlength(text, font=self.font(size, text, bold)) / S

    def text(self, text, at, size=16, colour=BLACK, anchor="lt", bold=False, role=None, record=True):
        """Draws one line of text; gives its box [x0, y0, x1, y1]."""
        font = self.font(size, text, bold)
        x, y = at[0] * S, at[1] * S
        box = [n / S for n in self.draw.textbbox((x, y), text, font=font, anchor=anchor)]
        self.draw.text((x, y), text, font=font, fill=colour, anchor=anchor)
        if record and text.strip():
            item = {"text": text, "box": self.out(box)}
            if role:
                item["role"] = role
            self.texts.append(item)
        return box

    def centred(self, text, box, size=16, colour=BLACK, **more):
        x0, y0, x1, y1 = box
        lines = text.split("\n")
        step = size * 1.35
        top = (y0 + y1) / 2 - step * (len(lines) - 1) / 2
        for n, line in enumerate(lines):
            self.text(line, ((x0 + x1) / 2, top + n * step), size=size, colour=colour, anchor="mm", **more)

    # -- output ----------------------------------------------------------
    def save(self, folder, name, truth):
        size = (round(self.width * self.zoom), round(self.height * self.zoom))
        image = self.image.resize(size, Image.LANCZOS)
        rng, kind, suffix, more = self.rng, self.degrade, "png", {}
        truth["boxes"] = True
        if kind == "jpeg":
            suffix, more = "jpg", {"quality": rng.randrange(35, 70)}
        elif kind == "noise":
            noise = np.random.default_rng(rng.randrange(1 << 30)).normal(0, rng.uniform(8, 14), (size[1], size[0], 1))
            image = Image.fromarray(np.clip(np.asarray(image).astype(float) + noise, 0, 255).astype("uint8"))
        elif kind == "blur":
            image = image.filter(ImageFilter.GaussianBlur(rng.uniform(0.8, 1.2)))
        elif kind == "skew":
            angle = rng.choice([-1, 1]) * rng.uniform(1.0, 2.5)
            image = image.rotate(angle, resample=Image.BICUBIC, expand=True, fillcolor=self.ground)
            truth["boxes"], truth["angle"] = False, round(angle, 2)
        elif kind == "gray":
            image = Image.fromarray((np.asarray(image).astype(float) * 0.62 + 70).astype("uint8"))
        path = folder / "images" / f"{name}.{suffix}"
        image.save(path, **more)
        truth.update(id=name, source="picture", file=path.name, size=list(image.size), degrade=kind, font=self.jp, zoom=self.zoom, texts=self.texts)
        (folder / "truth" / f"{name}.json").write_text(json.dumps(truth, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        host(folder, name, path)


def host(folder, name, picture):
    """The workbook that holds the picture."""
    import openpyxl
    from openpyxl.drawing.image import Image as Placed

    book = openpyxl.Workbook()
    sheet = book.active
    sheet["A1"] = name
    sheet.add_image(Placed(str(picture)), "B3")
    book.save(folder / "docs" / f"{name}.xlsx")


# ---------------------------------------------------------------------------
# Tables
# ---------------------------------------------------------------------------


def wrap(text, limit):
    if len(text) <= limit:
        return [text]
    return [text[i : i + limit] for i in range(0, len(text), limit)]


# Tables whose cells are told by something other than dark lines:
#   lightgrid  a grid of lines little darker than the ground
#   tiles      every cell a filled box of its own, a gap between them
#   heat       a light grid, each cell of the body tinted by itself
#   selected   a light grid, one row of the body filled as a chosen row is
#   darkhead   a light grid under headings set white on a dark ground
SHADED = ["lightgrid", "lightgrid", "tiles", "tiles", "heat", "selected", "darkhead"]


def table(rng, name, folder, shaded=False):
    kind = rng.choice(["simple", "simple", "grouped", "rowgroup", "totals", "form", "sparse", "matrix", "longtext"])
    rules = rng.choice(SHADED) if shaded else rng.choice(["grid", "grid", "grid_fill", "grid_fill", "hlines", "none", "zebra"])
    t = cc.make_table(rng, kind, max_cols=6, max_rows=8)
    grid, merges = t["grid"], t["merges"]
    size = rng.choice([13, 14, 15, 16, 18])
    pad = rng.choice([8, 10, 14]) + (10 if rules in ("none", "zebra") else 0)
    rows, cols = len(grid), len(grid[0])
    probe = Canvas(random.Random(0), 10, 10, jp="meiryo", en="arial")
    lines = [[wrap(cell, 14) for cell in row] for row in grid]
    hidden = cc.covered(t)
    spans = {(r, c): (rs, cs) for r, c, rs, cs in merges}
    widths = [40.0] * cols
    for r in range(rows):
        for c in range(cols):
            if spans.get((r, c), (1, 1))[1] == 1:
                widths[c] = max(widths[c], max(probe.measure(line, size) for line in lines[r][c]) * 1.12 + 2 * pad)
    heights = [max(len(cell) for cell in row) * size * 1.4 + size * 0.7 for row in lines]
    left, top = 24, 24
    title_h = size * 2.2 if t["title"] else 0
    note_h = size * 2.0 if t["note"] else 0
    xs = [left]
    for w in widths:
        xs.append(xs[-1] + w)
    ys = [top + title_h]
    for h in heights:
        ys.append(ys[-1] + h)
    p = Canvas(rng, xs[-1] + 24, ys[-1] + note_h + 24)
    if t["title"]:
        p.text(t["title"], (left, top), size=size + 1, role="caption")
    head_fill = rgb(rng.choice(["D9D9D9", "DDEBF7", "E2EFDA", "FFF2CC"]))
    if rules in ("grid_fill", "zebra") or (rules == "hlines" and rng.random() < 0.5):
        if t["header_rows"]:
            p.rect((xs[0], ys[0], xs[-1], ys[t["header_rows"]]), outline=None, fill=head_fill)
        elif kind == "form":
            for c in range(0, cols, 2):
                p.rect((xs[c], ys[0], xs[c + 1], ys[-1]), outline=None, fill=head_fill)
    if rules == "zebra":
        for r in range(t["header_rows"] + 1, rows, 2):
            p.rect((xs[0], ys[r], xs[-1], ys[r + 1]), outline=None, fill=rgb("F2F2F2"))
    width = rng.choice([1, 1.5, 2])
    ink = BLACK
    if shaded:
        faint = rgb(rng.choice(["D0D0D0", "D8D8D8", "E0E0E0", "C8D4E0"]))
        tint = rgb(rng.choice(["F2F2F2", "EAF1FB", "EEF5E9", "FBF3E0"]))
        gap = rng.choice([2, 3, 4, 6])
        chosen = rng.randrange(t["header_rows"], rows) if rows > t["header_rows"] else None
        for r in range(rows):
            for c in range(cols):
                if (r, c) in hidden:
                    continue
                rs, cs = spans.get((r, c), (1, 1))
                box = (xs[c], ys[r], xs[c + cs], ys[r + rs])
                head = r < t["header_rows"]
                if rules == "tiles":
                    p.rect((box[0] + gap / 2, box[1] + gap / 2, box[2] - gap / 2, box[3] - gap / 2), outline=None, fill=head_fill if head else tint)
                    continue
                fill = None
                if rules == "darkhead" and head:
                    fill = rgb("404A5A")
                elif rules == "heat" and not head and c >= (t["key_cols"] or 1):
                    fill = rgb(rng.choice(["FDE9D9", "FCD5B4", "FABF8F", "FFFFFF", "FFF2CC"]))
                elif rules == "selected" and r == chosen:
                    fill = rgb("CFE4FA")
                p.rect(box, outline=faint, fill=fill, width=1)
    if rules in ("grid", "grid_fill"):
        # Each cell's border, merged cells as one.
        for r in range(rows):
            for c in range(cols):
                if (r, c) in hidden:
                    continue
                rs, cs = spans.get((r, c), (1, 1))
                p.rect((xs[c], ys[r], xs[c + cs], ys[r + rs]), width=width)
    elif rules == "hlines":
        for r in range(rows + 1):
            across = [c for c in range(cols) if not any(rr < r < rr + rs and cc_ <= c < cc_ + cs for (rr, cc_), (rs, cs) in spans.items())]
            for c in across:
                p.line([(xs[c], ys[r]), (xs[c + 1], ys[r])], width=width)
    for r in range(rows):
        for c in range(cols):
            if (r, c) in hidden or not grid[r][c]:
                continue
            rs, cs = spans.get((r, c), (1, 1))
            box = (xs[c], ys[r], xs[c + cs], ys[r + rs])
            head = r < t["header_rows"]
            numeric = t.get("kinds", [""] * cols)[c] in ("int", "money", "percent") if kind in ("simple", "sparse", "totals") else False
            step = size * 1.4
            y0 = (box[1] + box[3]) / 2 - step * (len(lines[r][c]) - 1) / 2
            for n, line in enumerate(lines[r][c]):
                if head or cs > 1:
                    white = rgb("FFFFFF") if rules == "darkhead" and head else BLACK
                    p.text(line, ((box[0] + box[2]) / 2, y0 + n * step), size=size, colour=white, anchor="mm", bold=head and rules == "none", record=False)
                elif numeric and not head:
                    p.text(line, (box[2] - pad, y0 + n * step), size=size, anchor="rm", record=False)
                else:
                    p.text(line, (box[0] + pad, y0 + n * step), size=size, anchor="lm", record=False)
            p.texts.append({"text": grid[r][c], "box": p.out(box), "role": "cell"})
    if t["note"]:
        p.text(t["note"], (left, ys[-1] + size * 0.6), size=size - 1, role="note")
    t["rules"] = rules
    t["box"] = p.out((xs[0], ys[0], xs[-1], ys[-1]))
    accept = ["table"] if rules.startswith("grid") or shaded else ["table", "text"]
    p.save(folder, name, {"category": "table", "kind": accept, "tables": [t], "features": {"rules": rules, "table_kind": kind, "size": size}})


# ---------------------------------------------------------------------------
# Text, marked words, boxes to tick
# ---------------------------------------------------------------------------


def text(rng, name, folder):
    size = rng.choice([13, 14, 16, 18, 20])
    limit = rng.choice([18, 22, 26])
    paragraphs = cc.paragraphs(rng, rng.randrange(1, 4), 1, 3)
    heading = rng.choice(cc.HEADINGS) if rng.random() < 0.6 else None
    lines = []
    if heading:
        lines.append((f"{rng.randrange(1, 9)}. {heading}", size + 4, "heading"))
    for paragraph in paragraphs:
        # Latin sentences are not broken inside a word.
        if cjk(paragraph):
            parts = wrap(paragraph, limit)
        else:
            parts, line = [], ""
            for word in paragraph.split():
                if len(line) + len(word) > limit * 1.8:
                    parts.append(line.strip())
                    line = ""
                line += word + " "
            parts.append(line.strip())
        lines += [(part, size, "para") for part in parts]
        lines.append(None)
    probe = Canvas(random.Random(0), 10, 10, jp="meiryo", en="arial")
    width = max(probe.measure(line[0], line[1]) for line in lines if line) * 1.15 + 60
    step = size * 1.75
    p = Canvas(rng, width, 30 + sum(step if line else step * 0.5 for line in lines) + 30)
    y = 30
    for line in lines:
        if line:
            p.text(line[0], (30, y), size=line[1], role=line[2], bold=line[2] == "heading" and rng.random() < 0.5)
            y += step * (1.25 if line[2] == "heading" else 1)
        else:
            y += step * 0.5
    p.save(folder, name, {"category": "text", "kind": ["text"], "features": {"size": size}})


def emphasis(rng, name, folder):
    size = rng.choice([15, 16, 18, 20])
    colours = ["FF0000", "0000FF", "C00000", "0070C0", "00B050"]
    marks = ["FFFF00", "92D050", "FFC000", "00FFFF"]
    templates = [
        ("納期は", "3月末", "とする"), ("旧価格", "1,200円", "から変更する"), ("担当は", "要確認", "のまま"), ("数量を", "500個", "に訂正"),
        ("承認者は", "鈴木部長", "である"), ("期限は", "来週金曜", "まで延長"), ("対象は", "東京支店", "のみ"), ("単価は", "980円", "で確定"),
        ("版数は", "第3版", "を使用"), ("必ず", "事前申請", "を行う"), ("The ", "draft", " version"), ("Use ", "HTTPS", " only"),
    ]
    picked = rng.sample(templates, rng.randrange(3, 7))
    p = Canvas(rng, 560, 60 + len(picked) * size * 2.4 + 40, degrade=rng.choice(["clean"] * 4 + ["jpeg", "small", "large"]))
    p.text(rng.choice(["仕様変更の一覧", "確認事項", "修正箇所", "連絡事項"]), (30, 22), size=size + 3, role="heading")
    found = []
    y = 60 + size
    for before, word, after in picked:
        style = rng.choice(["color", "strike", "underline", "highlight", "plain", "color", "highlight"])
        x = 30
        for part, marked in ((before, False), (word, True), (after, False)):
            width = p.measure(part, size)
            colour = BLACK
            if marked and style == "color":
                colour = rgb(rng.choice(colours))
            box0 = p.draw.textbbox((x * S, y * S), part, font=p.font(size, part), anchor="lt")
            top, bottom = box0[1] / S, box0[3] / S
            if marked and style == "highlight":
                mark = rng.choice(marks)
                p.rect((x - 1, top - 3, x + width + 1, bottom + 3), outline=None, fill=rgb(mark))
            box = p.text(part, (x, y), size=size, colour=colour, role="para")
            if marked and style == "strike":
                p.line([(x, (top + bottom) / 2), (x + width, (top + bottom) / 2)], colour=colour, width=1.5)
            if marked and style == "underline":
                p.line([(x, bottom + 2.5), (x + width, bottom + 2.5)], colour=colour, width=1.5)
            if marked and style != "plain":
                item = {"text": word.strip(), "box": p.out(box)}
                if style == "color":
                    item["color"] = "%02X%02X%02X" % colour
                elif style == "highlight":
                    item["highlight"] = mark
                else:
                    item[style] = True
                found.append(item)
            x += width
        y += size * 2.4
    p.save(folder, name, {"category": "emphasis", "kind": ["text"], "emphasis": found, "features": {"size": size}})


def marks(rng, name, folder):
    size = rng.choice([14, 16, 18])
    items = ["図面を確認した", "見積を送付した", "承認を得た", "在庫を引き当てた", "検収が完了した", "請求書を発行した", "納期を回答した", "契約書を保管した", "試験を実施した", "手順書を更新した"]
    choices = [("可", "否"), ("あり", "なし"), ("新規", "変更", "廃止"), ("通常", "至急"), ("社内", "社外")]
    picked = rng.sample(items, rng.randrange(3, 7))
    radios = rng.sample(choices, rng.randrange(0, 3))
    b = round(size * 1.15)
    step = size * 2.5
    p = Canvas(rng, 520, 70 + (len(picked) + len(radios)) * step + 30, degrade=rng.choice(["clean"] * 4 + ["jpeg", "small", "large", "noise"]))
    p.text(rng.choice(["確認項目", "作業チェックリスト", "点検表", "申請内容"]), (30, 22), size=size + 3, role="heading")
    tick = rng.choice(["check", "check", "cross", "fill"])
    found = []
    y = 70
    for text_ in picked:
        ticked = rng.random() < 0.5
        p.rect((34, y, 34 + b, y + b), width=2)
        if ticked:
            if tick == "check":
                p.line([(34 + b * 0.2, y + b * 0.5), (34 + b * 0.45, y + b * 0.78), (34 + b * 0.82, y + b * 0.22)], width=2)
            elif tick == "cross":
                p.line([(34 + b * 0.2, y + b * 0.2), (34 + b * 0.8, y + b * 0.8)], width=2)
                p.line([(34 + b * 0.8, y + b * 0.2), (34 + b * 0.2, y + b * 0.8)], width=2)
            else:
                p.rect((34 + b * 0.25, y + b * 0.25, 34 + b * 0.75, y + b * 0.75), outline=BLACK, fill=BLACK, width=1)
        p.text(text_, (34 + b + 12, y + b / 2), size=size, anchor="lm", role="para")
        found.append({"kind": "checkbox", "checked": ticked, "text": text_, "box": p.out((34, y, 34 + b, y + b))})
        y += step
    for group in radios:
        chosen = rng.randrange(len(group))
        x = 34
        for n, text_ in enumerate(group):
            p.ellipse((x, y, x + b, y + b), width=2)
            if n == chosen:
                p.ellipse((x + b * 0.28, y + b * 0.28, x + b * 0.72, y + b * 0.72), outline=BLACK, fill=BLACK, width=1)
            box = p.text(text_, (x + b + 10, y + b / 2), size=size, anchor="lm", role="para")
            found.append({"kind": "radio", "checked": n == chosen, "text": text_, "box": p.out((x, y, x + b, y + b))})
            x = box[2] + 40
        y += step
    p.save(folder, name, {"category": "marks", "kind": ["text"], "marks": found, "features": {"size": size, "tick": tick}})


# ---------------------------------------------------------------------------
# Diagrams
# ---------------------------------------------------------------------------


def diagram(rng, name, folder, template):
    spec = diagrams.TEMPLATES[template](rng)
    size = rng.choice([14, 15, 16])
    p = Canvas(rng, *spec["size"])
    width = rng.choice([1.5, 2, 2])
    for s in spec["shapes"]:
        outline = None if s.get("outline") is False else rgb(s.get("line", "000000"))
        fill = rgb(s["fill"]) if s.get("fill") else None
        if s["geometry"] in ("ellipse", "can") and not fill and s.get("inside"):
            fill = WHITE
        p.shape(s["geometry"], s["box"], fill=fill, outline=outline, width=width)
        x0, y0, x1, y1 = s["box"]
        if s.get("frame"):
            p.text(s["text"], (x0 + 12, y0 + 10), size=size, role="shape")
        elif s["geometry"] == "can":
            p.centred(s["text"], (x0, y0 + (y1 - y0) * 0.3, x1, y1), size=size, role="shape")
        else:
            p.centred(s["text"], s["box"], size=size, role="shape")
    for c in spec["connectors"]:
        colour = rgb(c.get("colour", "000000"))
        p.line(c["points"], colour=colour, width=width, dash=c.get("dash"))
        if c["arrow"] in ("to", "both"):
            p.head(c["points"][-1], c["points"][-2], colour=colour)
        if c["arrow"] == "both":
            p.head(c["points"][0], c["points"][1], colour=colour)
        if c.get("text"):
            x, y, anchor = c["text_at"]
            p.text(c["text"], (x, y), size=size - 2, anchor="lt" if anchor == "l" else "mt", role="connector")
    truth = diagrams.expected(spec, p.zoom)
    p.save(folder, name, {"category": "diagram", "kind": ["diagram"], **{k: truth[k] for k in ("shapes", "connectors")}, "features": {"template": template}})


# ---------------------------------------------------------------------------
# Charts
# ---------------------------------------------------------------------------


def chart(rng, name, folder, form):
    cats = rng.choice([cc.MONTHS[:6], ["Q1", "Q2", "Q3", "Q4"], cc.REGIONS[:6], ["2022", "2023", "2024", "2025", "2026"], ["東京", "大阪", "名古屋", "福岡", "札幌"]])
    cats = cats[: rng.randrange(3, len(cats) + 1)]
    names = rng.sample(["計画", "実績", "前年", "目標", "East", "West"], 3)
    count = {"bar": rng.randrange(1, 4), "hbar": rng.randrange(1, 3), "stacked": rng.randrange(2, 4), "line": rng.randrange(1, 4), "combo": 2}[form]
    step = rng.choice([5, 10, 20, 25, 50, 100, 200, 500])
    ticks = rng.randrange(4, 7)
    high = step * ticks
    limit = high // count if form == "stacked" else high
    unit = max(1, step // 5)
    values = [[rng.randrange(max(1, limit // (5 * unit)), limit // unit + 1) * unit for _ in cats] for _ in range(count)]
    colours = rng.sample(SERIES, count)
    kinds = ["bar"] * count if form in ("bar", "hbar", "stacked") else ["line"] * count if form == "line" else ["bar", "line"]
    grid_lines = rng.random() < 0.7
    legend = count > 1 or rng.random() < 0.4
    W, H = rng.choice([(640, 400), (720, 420), (560, 380)])
    p = Canvas(rng, W, H, degrade=rng.choice(["clean"] * 6 + ["jpeg", "small", "large", "blur"]))
    left, right, top, bottom = (110 if form == "hbar" else 80), W - 40, 70, H - 70
    p.text(rng.choice(["月別売上（百万円）", "受注件数の推移", "部門別実績", "Orders by quarter", "出荷数量"]), (W / 2, 14), size=18, anchor="mt", role="title")
    gray = rgb("D9D9D9")
    if form == "hbar":
        def at(v):
            return left + v / high * (right - left)
        v = 0
        while v <= high:
            if v and grid_lines:
                p.line([(at(v), top), (at(v), bottom)], colour=gray, width=1)
            p.text(f"{v:,}", (at(v), bottom + 8), size=14, anchor="mt", role="axis")
            v += step
        p.line([(left, top), (left, bottom)], width=1.5)
        p.line([(left, bottom), (right, bottom)], width=1.5)
        slot = (bottom - top) / len(cats)
        bar = slot * 0.7 / count
        for n, cat in enumerate(cats):
            y = top + n * slot + slot * 0.15
            for s in range(count):
                p.rect((left + 1, y + s * bar, at(values[s][n]), y + (s + 1) * bar), outline=None, fill=rgb(colours[s]))
            p.text(cat, (left - 10, top + n * slot + slot / 2), size=15, anchor="rm", role="category")
    else:
        def at(v):
            return bottom - v / high * (bottom - top)
        v = 0
        while v <= high:
            if v and grid_lines:
                p.line([(left, at(v)), (right, at(v))], colour=gray, width=1)
            p.text(f"{v:,}", (left - 10, at(v)), size=14, anchor="rm", role="axis")
            v += step
        p.line([(left, top - 10), (left, bottom)], width=1.5)
        p.line([(left, bottom), (right, bottom)], width=1.5)
        slot = (right - left) / len(cats)
        bars = [s for s in range(count) if kinds[s] == "bar"]
        bar = slot * 0.6 / (1 if form == "stacked" else max(1, len(bars)))
        for n, cat in enumerate(cats):
            x = left + n * slot + slot * 0.2
            base = 0
            for i, s in enumerate(bars):
                if form == "stacked":
                    p.rect((x, at(base + values[s][n]), x + bar, at(base) - (1 if base == 0 else 0)), outline=None, fill=rgb(colours[s]))
                    base += values[s][n]
                else:
                    p.rect((x + i * bar, at(values[s][n]), x + (i + 1) * bar, bottom - 1), outline=None, fill=rgb(colours[s]))
            p.text(cat, (left + n * slot + slot / 2, bottom + 16), size=15, anchor="mm", role="category")
        markers = rng.random() < 0.7
        for s in range(count):
            if kinds[s] == "line":
                points = [(left + n * slot + slot / 2, at(values[s][n])) for n in range(len(cats))]
                p.line(points, colour=rgb(colours[s]), width=2.5)
                if markers:
                    for x, y in points:
                        p.ellipse((x - 4, y - 4, x + 4, y + 4), outline=rgb(colours[s]), fill=rgb(colours[s]), width=1)
    series = []
    x = W - 40 - count * 90
    for s in range(count):
        item = {"type": kinds[s], "color": colours[s], "values": [values[s][n] for n in range(len(cats))]}
        if legend:
            if kinds[s] == "line":
                p.line([(x, 45), (x + 22, 45)], colour=rgb(colours[s]), width=2.5)
                p.text(names[s], (x + 28, 45), size=14, anchor="lm", role="legend")
            else:
                p.rect((x, 38, x + 14, 52), outline=None, fill=rgb(colours[s]))
                p.text(names[s], (x + 20, 45), size=14, anchor="lm", role="legend")
            item["name"] = names[s]
            x += 90
        series.append(item)
    truth = {"type": "combo" if form == "combo" else "line" if form == "line" else "bar", "categories": cats, "series": series, "axis": [0, high]}
    if form == "hbar":
        truth["horizontal"] = True
    if form == "stacked":
        truth["stacked"] = True
    p.save(folder, name, {"category": "chart", "kind": ["chart"], "chart": truth, "features": {"form": form, "series": count, "legend": legend}})


# ---------------------------------------------------------------------------
# Screens
# ---------------------------------------------------------------------------


def screen(rng, name, folder):
    labels = rng.sample(["利用者番号", "パスワード", "所属部署", "得意先コード", "得意先名", "納期", "出荷倉庫", "担当者", "数量", "備考", "受注日", "商品コード"], rng.randrange(2, 7))
    values = {"所属部署": "営業部", "出荷倉庫": "東京第一倉庫", "担当者": "佐藤 健", "納期": "2026/12/15", "得意先コード": "C-10482", "数量": "120", "受注日": "2026/11/02", "商品コード": "P-3381"}
    selects = {"所属部署", "出荷倉庫", "担当者"}
    ground = rgb(rng.choice(["F3F3F3", "FFFFFF", "F0F0F0", "ECECEC"]))
    edge = rgb(rng.choice(["8A8A8A", "7A7A7A", "ABADB3"]))
    size = rng.choice([14, 15, 16])
    above = rng.random() < 0.3
    row = 34 + (size + 14 if above else 0) + 20
    checks = rng.sample(["次回から入力を省略する", "分納を許可する", "直送にする", "控えを印刷する"], rng.randrange(0, 3))
    buttons = rng.sample(["登録", "キャンセル", "検索", "クリア", "閉じる", "更新", "サインイン"], rng.randrange(1, 4))
    H = 70 + len(labels) * row + len(checks) * 40 + 80
    # Wide enough for the row of buttons: none is cut off at the right edge.
    W = max(560, (40 if above else 180) + 150 * len(buttons) + 10)
    p = Canvas(rng, W, H, ground=ground, degrade=rng.choice(["clean"] * 6 + ["jpeg", "small", "large"]))
    p.text(rng.choice(["サインイン", "受注登録", "顧客検索", "出荷指示入力", "マスタ保守"]), (30, 22), size=size + 4, role="title")
    controls, found = [], []
    y = 70
    x0 = 40 if above else 180
    for label in labels:
        if above:
            p.text(label, (40, y), size=size, role="label")
            y += size + 14
        else:
            p.text(label, (40, y + 17), size=size, anchor="lm", role="label")
        box = (x0, y, 500, y + 34)
        p.rect(box, outline=edge, fill=WHITE, width=1.5)
        item = {"kind": "select" if label in selects else "input", "label": label, "box": p.out(box)}
        if label in values and (label in selects or rng.random() < 0.6):
            p.text(values[label], (x0 + 12, y + 17), size=size, anchor="lm", role="value")
            item["text"] = values[label]
        if label in selects:
            p.polygon([(474, y + 13), (488, y + 13), (481, y + 22)], outline=BLACK, fill=BLACK, width=1)
        controls.append(item)
        y += 34 + 20
    for text_ in checks:
        ticked = rng.random() < 0.5
        p.rect((x0, y, x0 + 18, y + 18), outline=BLACK, fill=WHITE, width=2)
        if ticked:
            p.line([(x0 + 4, y + 9), (x0 + 8, y + 14), (x0 + 15, y + 4)], width=2)
        p.text(text_, (x0 + 28, y + 9), size=size, anchor="lm", role="label")
        found.append({"kind": "checkbox", "checked": ticked, "text": text_, "box": p.out((x0, y, x0 + 18, y + 18))})
        y += 40
    y += 16
    x = x0
    for n, text_ in enumerate(buttons):
        box = (x, y, x + 130, y + 40)
        if n == 0 and rng.random() < 0.6:
            p.rect(box, outline=None, fill=rgb(rng.choice(["2E75B6", "0078D4", "217346"])), radius=4)
            p.centred(text_, box, size=size, colour=WHITE, role="button")
        else:
            p.rect(box, outline=edge, fill=WHITE, width=1.5, radius=4)
            p.centred(text_, box, size=size, role="button")
        controls.append({"kind": "button", "text": text_, "box": p.out(box)})
        x += 150
    p.save(folder, name, {"category": "screen", "kind": ["screen"], "controls": controls, "marks": found, "features": {"labels": "above" if above else "left"}})


# ---------------------------------------------------------------------------
# Photographs and blanks
# ---------------------------------------------------------------------------


def photo(rng, name, folder):
    width, height = rng.choice([(300, 200), (400, 300), (480, 320)])
    seed = np.random.default_rng(rng.randrange(1 << 30))
    ys, xs = np.mgrid[0:height, 0:width]
    a, b, c = (rng.uniform(13, 37) for _ in range(3))
    wave = np.sin(xs / a) + np.cos(ys / b) + np.sin((xs + ys) / c)
    noise = seed.normal(0, 14, (height, width))
    image = np.stack([120 + 40 * wave + noise + xs * 0.3, 110 + 35 * wave - noise + ys * 0.3, 90 + 50 * wave + noise * 0.5], axis=2)
    path = folder / "images" / f"{name}.{rng.choice(['png', 'jpg'])}"
    Image.fromarray(np.clip(image, 0, 255).astype("uint8")).save(path)
    truth = {"id": name, "source": "picture", "file": path.name, "size": [width, height], "category": "photo", "kind": ["photo"], "degrade": "clean", "texts": [], "boxes": True, "features": {}}
    (folder / "truth" / f"{name}.json").write_text(json.dumps(truth, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    host(folder, name, path)


def blank(rng, name, folder):
    p = Canvas(rng, rng.randrange(120, 400), rng.randrange(80, 300), ground=rgb(rng.choice(["FFFFFF", "FFFFFF", "F2F2F2", "000000"])), degrade="clean")
    p.save(folder, name, {"category": "blank", "kind": ["blank"], "features": {}})


# ---------------------------------------------------------------------------
# Pages: text and a table set together
# ---------------------------------------------------------------------------

# How the text and the table of a page are set:
#   stack   text, the table, more text, one under another
#   twocol  text in two columns, the table under them
#   beside  text in a column, the table to its right
PAGE_LAYOUTS = ["stack", "stack", "twocol", "twocol", "beside"]
PAGE_DEGRADE = ["clean"] * 4 + ["jpeg", "noise", "blur", "gray", "small", "large"]


# A Latin word with the space after it, a run of spaces, or one letter.
PIECE = re.compile(r"[A-Za-z0-9.,:;!?()'\"%/\-]+\s*|\s+|.")
# Letters a Japanese line does not begin with: they stay on the line before.
NO_START = set("。、，．）」』】・")


def broken(probe, paragraph, size, width):
    """The lines a paragraph is set in within `width`: Japanese broken at
    any letter but those a line does not begin with, Latin between words."""
    parts, line = [], ""
    for piece in PIECE.findall(paragraph):
        if line and piece[0] not in NO_START and probe.measure((line + piece).strip(), size) > width:
            parts.append(line.strip())
            line = ""
        line += piece
    if line.strip():
        parts.append(line.strip())
    return parts


def page(rng, name, folder):
    """A page of text and a table, the table drawn level or slanted, with
    the blocks a reader parts it into: each run of text, each column of it,
    and the table, in the order they are read."""
    layout = rng.choice(PAGE_LAYOUTS)
    tilt = round(rng.choice([-1, 1]) * rng.uniform(1.5, 5.0), 1) if rng.random() < 0.5 else 0.0
    rules = rng.choice(["grid", "grid_fill"]) if tilt else rng.choice(["grid", "grid", "grid_fill", "hlines"])
    size = rng.choice([13, 14, 15, 16])
    jp, en = rng.choice(list(JP)), rng.choice(["arial", "arial", "times", "consolas"])
    degrade = rng.choice(PAGE_DEGRADE)
    probe = Canvas(rng, 10, 10, jp=jp, en=en, degrade="clean")

    # The table, drawn level on a picture of its own about its middle.
    t = cc.make_table(rng, rng.choice(["simple", "simple", "sparse", "matrix"]), max_cols=5, max_rows=6)
    t["title"] = t["note"] = None
    grid = t["grid"]
    rows, cols = len(grid), len(grid[0])
    pad = rng.choice([8, 10, 12])
    widths = [max(40.0, max(probe.measure(grid[r][c], size) for r in range(rows)) * 1.12 + 2 * pad) for c in range(cols)]
    height = size * 2.1
    margin = 6
    tw, th = sum(widths), height * rows
    xs = [margin]
    for w in widths:
        xs.append(xs[-1] + w)
    ys = [margin + height * r for r in range(rows + 1)]
    drawn = Canvas(rng, tw + 2 * margin, th + 2 * margin, jp=jp, en=en, degrade="clean")
    if rules == "grid_fill" and t["header_rows"]:
        drawn.rect((xs[0], ys[0], xs[-1], ys[t["header_rows"]]), outline=None, fill=rgb(rng.choice(["D9D9D9", "DDEBF7", "E2EFDA", "FFF2CC"])))
    ruling = rng.choice([1, 1.5, 2])
    if rules.startswith("grid"):
        for r in range(rows):
            for c in range(cols):
                drawn.rect((xs[c], ys[r], xs[c + 1], ys[r + 1]), width=ruling)
    else:
        for r in range(rows + 1):
            drawn.line([(xs[0], ys[r]), (xs[-1], ys[r])], width=ruling)
    cells = []
    for r in range(rows):
        for c in range(cols):
            if not grid[r][c]:
                continue
            middle = (ys[r] + ys[r + 1]) / 2
            if r < t["header_rows"]:
                drawn.text(grid[r][c], ((xs[c] + xs[c + 1]) / 2, middle), size=size, anchor="mm", record=False)
            else:
                drawn.text(grid[r][c], (xs[c] + pad, middle), size=size, anchor="lm", record=False)
            # Where the cell's middle lies from the table's, and its measures.
            cells.append((grid[r][c], ((xs[c] + xs[c + 1]) / 2 - margin - tw / 2, middle - margin - th / 2), (xs[c + 1] - xs[c], height)))
    # Turned clockwise by `tilt` degrees, as ARP measures a slant.
    turned = drawn.image.rotate(-tilt, resample=Image.BICUBIC, expand=True, fillcolor=WHITE)
    bw, bh = turned.width / S, turned.height / S

    # The text.
    column = rng.choice([260, 300, 340]) if layout == "twocol" else rng.choice([360, 420, 480])
    step = size * 1.6
    heading = f"{rng.randrange(1, 9)}. {rng.choice(cc.HEADINGS)}" if rng.random() < 0.7 else None

    def block(count):
        lines = []
        for n, paragraph in enumerate(cc.paragraphs(rng, count, 1, 3)):
            lines += [(line, n > 0 and k == 0) for k, line in enumerate(broken(probe, paragraph, size, column))]
        return lines

    def tall(lines):
        return sum(step + (size * 0.5 if gap else 0) for _, gap in lines)

    edge, apart = 30, size * 2.5
    top = edge + (step * 1.6 if heading else 0)
    if layout == "stack":
        before, after = block(rng.randrange(1, 3)), block(rng.randrange(1, 3))
        width = max(column, bw)
        centre = (edge + bw / 2, top + tall(before) + apart + bh / 2)
        texts = [(before, edge, top), (after, edge, centre[1] + bh / 2 + apart)]
        bottom = texts[1][2] + tall(after)
    elif layout == "twocol":
        gutter = rng.choice([30, 40, 56])
        left, right = block(rng.randrange(2, 4)), block(rng.randrange(2, 4))
        width = max(2 * column + gutter, bw)
        texts = [(left, edge, top), (right, edge + column + gutter, top)]
        # Under the middle of the page, across both columns, as a table
        # read after both is set.
        centre = (edge + width / 2, top + max(tall(left), tall(right)) + apart + bh / 2)
        bottom = centre[1] + bh / 2
    else:
        text = block(rng.randrange(2, 5))
        width = column + 50 + bw
        centre = (edge + column + 50 + bw / 2, top + bh / 2)
        texts = [(text, edge, top)]
        bottom = top + max(tall(text), bh)
    p = Canvas(rng, edge + width + edge, bottom + edge, jp=jp, en=en, degrade=degrade)
    p.image.paste(turned, (round(centre[0] * S - turned.width / 2), round(centre[1] * S - turned.height / 2)))

    regions = []

    def region(kind, boxes, first, **more):
        x0, y0 = min(b[0] for b in boxes), min(b[1] for b in boxes)
        x1, y1 = max(b[2] for b in boxes), max(b[3] for b in boxes)
        regions.append({"kind": kind, "box": p.out((x0, y0, x1, y1)), "angle": 0.0, "texts": list(range(first, len(p.texts))), **more})

    if heading:
        first = len(p.texts)
        region("text", [p.text(heading, (edge, edge), size=size + 4, role="heading", bold=rng.random() < 0.5)], first, heading=True)
    table_region = None
    for n, (lines, x, y) in enumerate(texts):
        if layout == "stack" and n == 1:
            table_region = len(regions)
            regions.append(None)
        first, boxes = len(p.texts), []
        for line, gap in lines:
            y += size * 0.5 if gap else 0
            boxes.append(p.text(line, (x, y), size=size, role="para"))
            y += step
        region("text", boxes, first)
    first = len(p.texts)
    a = math.radians(tilt)
    for value, (ox, oy), (w, h) in cells:
        cx = centre[0] + ox * math.cos(a) - oy * math.sin(a)
        cy = centre[1] + ox * math.sin(a) + oy * math.cos(a)
        p.texts.append({"text": value, "box": p.out((cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2)), "role": "cell"})
    level = (centre[0] - tw / 2, centre[1] - th / 2, centre[0] + tw / 2, centre[1] + th / 2)
    table = {"kind": "table", "box": p.out(level), "angle": tilt, "texts": list(range(first, len(p.texts)))}
    if table_region is None:
        regions.append(table)
    else:
        regions[table_region] = table
    t["rules"], t["box"] = rules, p.out(level)
    features = {"layout": layout, "tilt": "slanted" if tilt else "level", "rules": rules, "size": size}
    p.save(folder, name, {"category": "page", "kind": ["table", "text"], "tables": [t], "regions": regions, "features": features})


PLAN = [
    ("table", 130, table), ("shadedtable", 60, lambda r, n, f: table(r, n, f, shaded=True)), ("text", 50, text), ("emphasis", 50, emphasis), ("marks", 50, marks),
    ("diagram-flow", 35, lambda r, n, f: diagram(r, n, f, "flow")), ("diagram-pipeline", 30, lambda r, n, f: diagram(r, n, f, "pipeline")),
    ("diagram-tree", 25, lambda r, n, f: diagram(r, n, f, "tree")), ("diagram-system", 35, lambda r, n, f: diagram(r, n, f, "system")),
    ("diagram-hub", 25, lambda r, n, f: diagram(r, n, f, "hub")),
    ("chart-bar", 30, lambda r, n, f: chart(r, n, f, "bar")), ("chart-hbar", 20, lambda r, n, f: chart(r, n, f, "hbar")),
    ("chart-stacked", 20, lambda r, n, f: chart(r, n, f, "stacked")), ("chart-line", 30, lambda r, n, f: chart(r, n, f, "line")),
    ("chart-combo", 10, lambda r, n, f: chart(r, n, f, "combo")),
    ("screen", 60, screen), ("photo", 15, photo), ("blank", 5, blank), ("page", 40, page),
]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--only")
    parser.add_argument("--count", type=int)
    args = parser.parse_args()
    folder = args.out / "pictures"
    for sub in ("images", "truth", "docs"):
        (folder / sub).mkdir(parents=True, exist_ok=True)
    made = 0
    for category, count, draw in PLAN:
        if args.only and not category.startswith(args.only):
            continue
        for n in range(1, (args.count or count) + 1):
            name = f"{category}-{n:03}"
            draw(random.Random(name), name, folder)
            made += 1
    print(f"{made} pictures in {folder}")


if __name__ == "__main__":
    main()
