"""Draws the pictures the picture-structure tests read, with what each shows.

Run from the repository root:

    python crates/arp4-cli/tests/support/pictures/generate.py

Each picture is drawn three times its size and scaled down, so its lines and
letters have the soft edges of a screenshot or an exported drawing. Beside
each `NAME.png` a `NAME.json` records the words drawn, where they stand
(what an OCR engine would give) and what the picture shows: the tests give
the words to the reader so they run without an OCR engine, and compare its
record with what is expected. The native tests read the same pictures with
Windows OCR.

Needs Pillow and the Windows fonts Meiryo and Arial.
"""

import json
import math
import random
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

OUT = Path(__file__).parent
S = 3  # drawn at this many times the measures given
Z = 1.5  # saved at this many times the measures given
FONTS = {"jp": "C:/Windows/Fonts/meiryo.ttc", "en": "C:/Windows/Fonts/arial.ttf"}
BLACK = (0, 0, 0)
WHITE = (255, 255, 255)


def rgb(text):
    return tuple(int(text[i : i + 2], 16) for i in (0, 2, 4))


class Picture:
    def __init__(self, name, width, height, ground=WHITE):
        self.name, self.width, self.height = name, width, height
        self.image = Image.new("RGB", (width * S, height * S), ground)
        self.draw = ImageDraw.Draw(self.image)
        self.words = []
        self.lines = 0
        self.expected = {}

    def font(self, size, face="jp"):
        return ImageFont.truetype(FONTS[face], size * S)

    # -- drawing ---------------------------------------------------------
    def rect(self, box, outline=BLACK, fill=None, width=2, radius=0):
        x0, y0, x1, y1 = (n * S for n in box)
        if radius:
            self.draw.rounded_rectangle(
                (x0, y0, x1, y1), radius * S, fill=fill, outline=outline, width=round(width * S) if outline else 0
            )
        else:
            self.draw.rectangle((x0, y0, x1, y1), fill=fill, outline=outline, width=round(width * S) if outline else 0)

    def ellipse(self, box, outline=BLACK, fill=None, width=2):
        self.draw.ellipse(tuple(n * S for n in box), fill=fill, outline=outline, width=round(width * S) if outline else 0)

    def polygon(self, points, outline=BLACK, fill=None, width=2):
        points = [(x * S, y * S) for x, y in points]
        self.draw.polygon(points, fill=fill, outline=outline, width=round(width * S) if outline else 0)

    def diamond(self, box, **style):
        x0, y0, x1, y1 = box
        cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
        self.polygon([(cx, y0), (x1, cy), (cx, y1), (x0, cy)], **style)

    def line(self, points, colour=BLACK, width=2, dash=None):
        points = [(x * S, y * S) for x, y in points]
        if dash is None:
            self.draw.line(points, fill=colour, width=round(width * S), joint="curve")
            return
        on, off = dash
        for (x0, y0), (x1, y1) in zip(points, points[1:]):
            length = math.hypot(x1 - x0, y1 - y0)
            at = 0.0
            while at < length:
                end = min(at + on * S, length)
                a = (x0 + (x1 - x0) * at / length, y0 + (y1 - y0) * at / length)
                b = (x0 + (x1 - x0) * end / length, y0 + (y1 - y0) * end / length)
                self.draw.line([a, b], fill=colour, width=width * S)
                at = end + off * S

    def head(self, tip, toward, colour=BLACK, size=10, open_=False):
        """An arrowhead with its tip at `tip`, coming from `toward`."""
        (tx, ty), (fx, fy) = tip, toward
        length = math.hypot(tx - fx, ty - fy) or 1.0
        ux, uy = (tx - fx) / length, (ty - fy) / length
        bx, by = tx - ux * size, ty - uy * size
        half = size * 0.45
        a = (bx - uy * half, by + ux * half)
        b = (bx + uy * half, by - ux * half)
        if open_:
            self.line([a, tip, b], colour=colour)
        else:
            self.polygon([tip, a, b], outline=colour, fill=colour, width=1)

    def arrow(self, points, colour=BLACK, width=2, dash=None, both=False, open_=False):
        self.line(points, colour=colour, width=width, dash=dash)
        self.head(points[-1], points[-2], colour=colour, open_=open_)
        if both:
            self.head(points[0], points[1], colour=colour, open_=open_)

    # -- text ------------------------------------------------------------
    def text(self, text, at, size=16, colour=BLACK, face=None, anchor="lt", bold=False, line=None):
        """Draws `text` and records its words as an OCR engine reads them:
        Japanese a character a word, other text a word between spaces."""
        face = face or ("jp" if any(ord(c) > 0x2E7F for c in text) else "en")
        font = self.font(size, face)
        x, y = at[0] * S, at[1] * S
        left, top, right, bottom = self.draw.textbbox((x, y), text, font=font, anchor=anchor)
        self.draw.text((x, y), text, font=font, fill=colour, anchor=anchor)
        if bold:
            self.draw.text((x + S * 0.5, y), text, font=font, fill=colour, anchor=anchor)
        if line is None:
            self.lines += 1
            line = self.lines
        # The words, measured one by one from the start of the text.
        pieces, start = [], 0
        if face == "jp":
            pieces = [(i, i + 1) for i, c in enumerate(text) if not c.isspace()]
        else:
            for i, c in enumerate(text + " "):
                if c.isspace():
                    if i > start:
                        pieces.append((start, i))
                    start = i + 1
        for a, b in pieces:
            before = self.draw.textlength(text[:a], font=font)
            width = self.draw.textlength(text[a:b], font=font)
            box = self.draw.textbbox((left + before, top), text[a:b], font=font, anchor="lt")
            self.words.append(
                {
                    "text": text[a:b],
                    "rect": [
                        round((left + before) * Z / S, 1),
                        round(top * Z / S, 1),
                        round(width * Z / S, 1),
                        round((bottom - top) * Z / S, 1),
                    ],
                    "line": line,
                }
            )
        return [left / S, top / S, right / S, bottom / S]

    def run(self, pieces, at, size=16, face="jp"):
        """Draws the texts of `pieces` one after the other as one line of
        text, each as its style says: `colour`, a `mark` behind it, a line
        through it (`strike`) or under it (`underline`)."""
        self.lines += 1
        line = self.lines
        font = self.font(size, face)
        x, y = at
        for text, style in pieces:
            width = self.draw.textlength(text, font=font) / S
            _, top, _, bottom = (n / S for n in self.draw.textbbox((x * S, y * S), text, font=font, anchor="lt"))
            if "mark" in style:
                self.rect((x - 1, top - 3, x + width + 1, bottom + 3), outline=None, fill=style["mark"])
            colour = style.get("colour", BLACK)
            self.text(text, (x, y), size=size, colour=colour, face=face, line=line)
            if style.get("strike"):
                self.line([(x, (top + bottom) / 2), (x + width, (top + bottom) / 2)], colour=colour, width=1.5)
            if style.get("underline"):
                self.line([(x, bottom + 2.5), (x + width, bottom + 2.5)], colour=colour, width=1.5)
            x += width

    def centred(self, text, box, size=16, colour=BLACK, **more):
        x0, y0, x1, y1 = box
        lines = text.split("\n")
        step = size * 1.35
        top = (y0 + y1) / 2 - step * (len(lines) - 1) / 2
        for n, line in enumerate(lines):
            self.text(line, ((x0 + x1) / 2, top + n * step), size=size, colour=colour, anchor="mm", **more)

    # -- output ----------------------------------------------------------
    def save(self, **save):
        size = (round(self.width * Z), round(self.height * Z))
        image = self.image.resize(size, Image.LANCZOS)
        suffix = save.pop("suffix", "png")
        image.save(OUT / f"{self.name}.{suffix}", **save)
        record = {"size": list(size), "words": self.words, "expected": self.expected}
        (OUT / f"{self.name}.json").write_text(
            json.dumps(record, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n"
        )


# ---------------------------------------------------------------------------
# Diagrams
# ---------------------------------------------------------------------------


def flow():
    """A flowchart: outlined shapes, arrows, a labelled branch and a loop."""
    p = Picture("flow", 760, 520)
    p.rect((300, 30, 460, 80), radius=25)
    p.centred("開始", (300, 30, 460, 80))
    p.diamond((280, 120, 480, 220))
    p.centred("入力確認", (280, 120, 480, 220))
    p.rect((300, 270, 460, 330))
    p.centred("登録処理", (300, 270, 460, 330))
    p.rect((300, 430, 460, 480), radius=25)
    p.centred("終了", (300, 430, 460, 480))
    p.rect((560, 140, 720, 200))
    p.centred("エラー表示", (560, 140, 720, 200))
    p.arrow([(380, 80), (380, 120)])
    p.arrow([(380, 220), (380, 270)])
    p.text("はい", (392, 234), size=14)
    p.arrow([(480, 170), (560, 170)])
    p.text("いいえ", (492, 146), size=14)
    p.arrow([(380, 330), (380, 430)])
    # Back from the error to the start, around the top.
    p.arrow([(640, 140), (640, 55), (460, 55)])
    p.expected = {
        "kind": "diagram",
        "shapes": [
            {"geometry": "roundRect", "text": "開始"},
            {"geometry": "diamond", "text": "入力確認"},
            {"geometry": "rect", "text": "エラー表示"},
            {"geometry": "rect", "text": "登録処理"},
            {"geometry": "roundRect", "text": "終了"},
        ],
        "connectors": [
            {"from": "開始", "to": "入力確認", "arrow": "to"},
            {"from": "入力確認", "to": "エラー表示", "arrow": "to", "text": "いいえ"},
            {"from": "入力確認", "to": "登録処理", "arrow": "to", "text": "はい"},
            {"from": "エラー表示", "to": "開始", "arrow": "to"},
            {"from": "登録処理", "to": "終了", "arrow": "to"},
        ],
    }
    p.save()


def system():
    """A system diagram: filled shapes without outlines in two frames,
    coloured and dashed lines, an arrow with a head at both ends."""
    p = Picture("system", 900, 460)
    blue, green, orange = rgb("DDEBF7"), rgb("E2EFDA"), rgb("F8CBAD")
    line = rgb("1F4E79")
    p.rect((20, 20, 430, 440), outline=rgb("808080"))
    p.text("社内ネットワーク", (34, 30), size=15)
    p.rect((480, 20, 880, 440), outline=rgb("808080"))
    p.text("クラウド", (494, 30), size=15)
    p.rect((60, 90, 220, 160), outline=None, fill=blue)
    p.centred("業務端末", (60, 90, 220, 160))
    p.rect((60, 300, 220, 370), outline=None, fill=blue)
    p.centred("管理端末", (60, 300, 220, 370))
    p.rect((260, 190, 400, 270), outline=None, fill=green)
    p.centred("認証\nサーバ", (260, 190, 400, 270))
    p.rect((540, 90, 700, 160), outline=None, fill=orange)
    p.centred("API", (540, 90, 700, 160), face="en")
    p.ellipse((560, 290, 800, 390), outline=line, fill=WHITE)
    p.centred("データベース", (560, 290, 800, 390))
    p.arrow([(220, 125), (330, 125), (330, 190)], colour=line)
    p.arrow([(220, 335), (330, 335), (330, 270)], colour=line)
    p.arrow([(400, 230), (470, 230), (470, 125), (540, 125)], colour=line, both=True)
    p.text("HTTPS", (410, 204), size=13, face="en")
    p.arrow([(620, 160), (620, 292)], colour=line, dash=(8, 5))
    p.text("SQL", (632, 214), size=13, face="en")
    p.expected = {
        "kind": "diagram",
        "shapes": [
            {"geometry": "rect", "text": "業務端末", "fill": "DDEBF7", "inside": "社内ネットワーク"},
            {"geometry": "rect", "text": "API", "fill": "F8CBAD", "inside": "クラウド"},
            {"geometry": "rect", "text": "社内ネットワーク"},
            {"geometry": "rect", "text": "認証\nサーバ", "fill": "E2EFDA", "inside": "社内ネットワーク"},
            {"geometry": "rect", "text": "クラウド"},
            {"geometry": "rect", "text": "管理端末", "fill": "DDEBF7", "inside": "社内ネットワーク"},
            {"geometry": "ellipse", "text": "データベース", "inside": "クラウド"},
        ],
        "connectors": [
            {"from": "業務端末", "to": "認証\nサーバ", "arrow": "to"},
            {"from": "API", "to": "認証\nサーバ", "arrow": "both", "text": "HTTPS"},
            {"from": "API", "to": "データベース", "arrow": "to", "text": "SQL"},
            {"from": "管理端末", "to": "認証\nサーバ", "arrow": "to"},
        ],
    }
    p.save()


def store():
    """A box that writes to two cylinders, one filled: each cylinder is the
    ellipse of its lid over its body."""
    p = Picture("store", 640, 300)

    def cylinder(box, text, fill=None):
        x0, y0, x1, y1 = box
        cap = 16
        if fill:
            p.rect((x0, y0 + cap, x1, y1 - cap), outline=None, fill=fill)
            p.ellipse((x0, y1 - 2 * cap, x1, y1), outline=None, fill=fill)
        p.draw.arc(tuple(n * S for n in (x0, y1 - 2 * cap, x1, y1)), 0, 180, fill=BLACK, width=2 * S)
        p.line([(x0, y0 + cap), (x0, y1 - cap)])
        p.line([(x1, y0 + cap), (x1, y1 - cap)])
        p.ellipse((x0, y0, x1, y0 + 2 * cap), fill=fill)
        p.centred(text, (x0, y0 + 2 * cap, x1, y1))

    p.rect((40, 110, 200, 180))
    p.centred("受注登録", (40, 110, 200, 180))
    cylinder((330, 30, 470, 140), "受注")
    cylinder((330, 170, 470, 280), "在庫", fill=rgb("E2EFDA"))
    p.arrow([(200, 130), (265, 130), (265, 90), (330, 90)])
    p.arrow([(200, 160), (265, 160), (265, 230), (330, 230)])
    p.expected = {
        "kind": "diagram",
        "shapes": [
            {"geometry": "can", "text": "受注"},
            {"geometry": "rect", "text": "受注登録"},
            {"geometry": "can", "text": "在庫", "fill": "E2EFDA"},
        ],
        "connectors": [
            {"from": "受注登録", "to": "受注", "arrow": "to"},
            {"from": "受注登録", "to": "在庫", "arrow": "to"},
        ],
    }
    p.save()


# ---------------------------------------------------------------------------
# Marked words and boxes to tick
# ---------------------------------------------------------------------------


def review():
    """Lines of text with words in red, struck through, underlined and
    marked with a marker."""
    p = Picture("review", 560, 300)
    red, yellow = rgb("FF0000"), rgb("FFFF00")
    p.text("仕様変更の一覧", (30, 24), size=20)
    p.run([("納期は", {}), ("3月末", {"colour": red}), ("とする", {})], (30, 80))
    p.run([("旧価格", {}), ("1,200円", {"strike": True}), ("から新価格", {}), ("980円", {"underline": True})], (30, 124))
    p.run([("担当は", {}), ("要確認", {"mark": yellow}), ("のまま", {})], (30, 168))
    p.run([("The ", {}), ("draft ", {"strike": True}), ("final version", {})], (30, 212), face="en")
    p.run([("口頭での合意は一切認めない", {})], (30, 256))
    p.expected = {
        "kind": "text",
        "emphasis": [
            {"text": "3月末", "color": "FF0000"},
            {"text": "1,200円", "strike": True},
            {"text": "980円", "underline": True},
            {"text": "要確認", "highlight": "FFFF00"},
            {"text": "draft", "strike": True},
        ],
    }
    p.save()


def checklist():
    """Boxes ticked and not, and round ones, each with its words."""
    p = Picture("checklist", 520, 300)
    p.text("確認項目", (30, 24), size=20)

    def box(x, y, ticked):
        p.rect((x, y, x + 18, y + 18), width=2)
        if ticked:
            p.line([(x + 4, y + 9), (x + 8, y + 14), (x + 15, y + 4)], width=2)

    def circle(x, y, ticked):
        p.ellipse((x, y, x + 18, y + 18), width=2)
        if ticked:
            p.ellipse((x + 5, y + 5, x + 13, y + 13), outline=BLACK, fill=BLACK, width=1)

    box(34, 80, True)
    p.text("図面を確認した", (64, 78))
    box(34, 124, False)
    p.text("見積を送付した", (64, 122))
    box(34, 168, True)
    p.text("承認を得た", (64, 166))
    circle(34, 222, True)
    p.text("可", (64, 220))
    circle(134, 222, False)
    p.text("否", (164, 220))
    p.expected = {
        "kind": "text",
        "marks": [
            {"kind": "checkbox", "checked": True, "text": "図面を確認した"},
            {"kind": "checkbox", "checked": False, "text": "見積を送付した"},
            {"kind": "checkbox", "checked": True, "text": "承認を得た"},
            {"kind": "radio", "checked": True, "text": "可"},
            {"kind": "radio", "checked": False, "text": "否"},
        ],
    }
    p.save()


# ---------------------------------------------------------------------------
# Kinds of pictures
# ---------------------------------------------------------------------------


def table():
    """A ruled table under a shaded heading row: no shapes."""
    p = Picture("table", 560, 260)
    columns, rows = [30, 170, 380, 530], [40, 84, 128, 172, 216]
    p.rect((columns[0], rows[0], columns[-1], rows[1]), outline=None, fill=rgb("D9D9D9"))
    for y in rows:
        p.line([(columns[0], y), (columns[-1], y)], width=1.5)
    for x in columns:
        p.line([(x, rows[0]), (x, rows[-1])], width=1.5)
    cells = [
        ["部品番号", "名称", "数量"],
        ["PUMP-03", "循環ポンプ", "12"],
        ["TANK-07", "貯水タンク", "3"],
        ["VALVE-11", "止水弁", "48"],
    ]
    for r, row in enumerate(cells):
        for c, cell in enumerate(row):
            p.text(cell, (columns[c] + 12, rows[r] + 12))
    p.expected = {"kind": "table"}
    p.save()


def paragraph():
    """Plain lines of text."""
    p = Picture("paragraph", 560, 200)
    p.text("本書は受発注システムの基本設計を示す。", (30, 30))
    p.text("対象範囲は受注、出荷、請求の三業務とする。", (30, 74))
    p.text("Version 2 replaces the batch interface.", (30, 118))
    p.expected = {"kind": "text"}
    p.save()


def blank():
    """Nothing."""
    p = Picture("blank", 200, 120)
    p.expected = {"kind": "blank"}
    p.save()


def photo():
    """A picture of many colours without flat areas, as a photograph is."""
    width, height = 300, 200
    image = Image.new("RGB", (width, height))
    pixels = image.load()
    for y in range(height):
        for x in range(width):
            wave = math.sin(x / 23.0) + math.cos(y / 17.0) + math.sin((x + y) / 31.0)
            noise = random.randint(-22, 22)
            pixels[x, y] = (
                max(0, min(255, int(120 + 40 * wave + noise + x * 0.3))),
                max(0, min(255, int(110 + 35 * wave - noise + y * 0.4))),
                max(0, min(255, int(90 + 50 * wave + noise * 0.5))),
            )
    image.save(OUT / "photo.png")
    record = {"size": [width, height], "words": [], "expected": {"kind": "photo"}}
    (OUT / "photo.json").write_text(json.dumps(record, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")


# ---------------------------------------------------------------------------
# Charts
# ---------------------------------------------------------------------------


def axes(p, left, right, top, bottom, low, high, step):
    """The value axis with its numbers and grid, and the axis the bars
    stand on. Gives the height of a value."""
    grid = rgb("D9D9D9")

    def at(value):
        return bottom - (value - low) / (high - low) * (bottom - top)

    value = low
    while value <= high:
        if value > low:
            p.line([(left, at(value)), (right, at(value))], colour=grid, width=1)
        p.text(f"{value:,}", (left - 10, at(value)), size=14, face="en", anchor="rm")
        value += step
    p.line([(left, top - 10), (left, bottom)], width=1.5)
    p.line([(left, bottom), (right, bottom)], width=1.5)
    return at


def bars():
    """Bars of two series side by side for each of three months, named
    by a legend."""
    p = Picture("bars", 640, 400)
    blue, orange = rgb("4472C4"), rgb("ED7D31")
    p.text("月別売上（百万円）", (200, 14), size=18)
    at = axes(p, 80, 600, 70, 330, 0, 100, 20)
    plan, actual = [60, 80, 90], [50, 85, 70]
    for n, month in enumerate(["4月", "5月", "6月"]):
        x = 130 + n * 160
        p.rect((x, at(plan[n]), x + 50, 329), outline=None, fill=blue)
        p.rect((x + 50, at(actual[n]), x + 100, 329), outline=None, fill=orange)
        p.text(month, (x + 50, 346), size=15, anchor="mm")
    p.rect((440, 30, 454, 44), outline=None, fill=blue)
    p.text("計画", (460, 28), size=14)
    p.rect((520, 30, 534, 44), outline=None, fill=orange)
    p.text("実績", (540, 28), size=14)
    p.expected = {
        "kind": "chart",
        "chart": {
            "type": "bar",
            "categories": ["4月", "5月", "6月"],
            "series": [
                {"type": "bar", "name": "計画", "color": "4472C4", "values": plan},
                {"type": "bar", "name": "実績", "color": "ED7D31", "values": actual},
            ],
        },
    }
    p.save()


def trend():
    """Two lines with marks at their values over four quarters."""
    p = Picture("trend", 640, 400)
    blue, green = rgb("2E75B6"), rgb("70AD47")
    p.text("Orders by quarter", (220, 14), size=18, face="en")
    at = axes(p, 90, 600, 70, 330, 0, 400, 100)
    east, west = [120, 200, 260, 340], [200, 180, 240, 300]
    xs = [150 + n * 130 for n in range(4)]
    for values, colour in ((east, blue), (west, green)):
        points = [(x, at(v)) for x, v in zip(xs, values)]
        p.line(points, colour=colour, width=2.5)
        for x, y in points:
            p.ellipse((x - 4, y - 4, x + 4, y + 4), outline=colour, fill=colour, width=1)
    for n, x in enumerate(xs):
        p.text(f"Q{n + 1}", (x, 346), size=15, face="en", anchor="mm")
    p.line([(430, 37), (456, 37)], colour=blue, width=2.5)
    p.text("East", (462, 28), size=14, face="en")
    p.line([(520, 37), (546, 37)], colour=green, width=2.5)
    p.text("West", (552, 28), size=14, face="en")
    p.expected = {
        "kind": "chart",
        "chart": {
            "type": "line",
            "categories": ["Q1", "Q2", "Q3", "Q4"],
            "series": [
                {"type": "line", "name": "East", "color": "2E75B6", "values": east},
                {"type": "line", "name": "West", "color": "70AD47", "values": west},
            ],
        },
    }
    p.save()


# ---------------------------------------------------------------------------
# A screen
# ---------------------------------------------------------------------------


def form():
    """A sign-in screen: fields named by the words before them, a list to
    choose from, a box to tick and two buttons."""
    p = Picture("form", 560, 380, ground=rgb("F3F3F3"))
    edge = rgb("8A8A8A")
    p.text("サインイン", (30, 22), size=20)

    def field(y, name, value=None, chooser=False):
        p.text(name, (40, y + 8))
        p.rect((180, y, 500, y + 34), outline=edge, fill=WHITE, width=1.5)
        if value:
            p.text(value, (192, y + 8))
        if chooser:
            p.polygon([(474, y + 13), (488, y + 13), (481, y + 22)], outline=BLACK, fill=BLACK, width=1)

    field(80, "利用者番号")
    field(134, "パスワード")
    field(188, "所属部署", value="営業部", chooser=True)
    p.rect((180, 244, 198, 262), outline=BLACK, fill=WHITE, width=2)
    p.line([(184, 253), (188, 258), (195, 248)], width=2)
    p.text("次回から入力を省略する", (208, 242), size=15)
    p.rect((180, 300, 320, 340), outline=None, fill=rgb("2E75B6"), radius=4)
    p.centred("サインイン", (180, 300, 320, 340), colour=WHITE)
    p.rect((340, 300, 480, 340), outline=edge, fill=WHITE, width=1.5, radius=4)
    p.centred("キャンセル", (340, 300, 480, 340))
    p.expected = {
        "kind": "screen",
        "controls": [
            {"kind": "input", "label": "利用者番号"},
            {"kind": "input", "label": "パスワード"},
            {"kind": "select", "label": "所属部署", "text": "営業部"},
            {"kind": "button", "text": "サインイン"},
            {"kind": "button", "text": "キャンセル"},
        ],
        "marks": [{"kind": "checkbox", "checked": True, "text": "次回から入力を省略する"}],
    }
    p.save()


# ---------------------------------------------------------------------------
# A flowchart drawn from records: an SVG picture and an enhanced metafile
# ---------------------------------------------------------------------------

# The boxes of the flowchart (what each draws, its box, its words), the
# lines between them (their points, with an arrowhead at the last) and the
# words by the lines.
DRAWN_BOXES = [
    ("roundRect", (270, 20, 430, 70), "開始"),
    ("diamond", (250, 105, 450, 195), "入力確認"),
    ("rect", (530, 123, 690, 177), "エラー表示"),
    ("rect", (270, 240, 430, 295), "登録処理"),
    ("roundRect", (270, 390, 430, 440), "終了"),
]
DRAWN_LINES = [
    [(350, 70), (350, 105)],
    [(350, 195), (350, 240)],
    [(450, 150), (530, 150)],
    [(350, 295), (350, 390)],
    [(610, 123), (610, 45), (430, 45)],
]
DRAWN_WORDS = [("はい", (378, 224)), ("いいえ", (490, 140))]
DRAWN_EXPECTED = {
    "kind": "diagram",
    "shapes": [
        {"geometry": "roundRect", "text": "開始"},
        {"geometry": "diamond", "text": "入力確認"},
        {"geometry": "rect", "text": "エラー表示"},
        {"geometry": "rect", "text": "登録処理"},
        {"geometry": "roundRect", "text": "終了"},
    ],
    "connectors": [
        {"from": "開始", "to": "入力確認", "arrow": "to"},
        {"from": "入力確認", "to": "エラー表示", "arrow": "to", "text": "いいえ"},
        {"from": "入力確認", "to": "登録処理", "arrow": "to", "text": "はい"},
        {"from": "エラー表示", "to": "開始", "arrow": "to"},
        {"from": "登録処理", "to": "終了", "arrow": "to"},
    ],
}


def drawn_svg():
    """The flowchart as an SVG picture: its boxes as elements, one in a
    group that is moved, its arrowheads as markers."""
    parts = [
        '<svg xmlns="http://www.w3.org/2000/svg" width="700" height="480" viewBox="0 0 700 480">',
        '<title>登録の流れ</title>',
        '<defs><marker id="head" markerWidth="10" markerHeight="10" refX="9" refY="5" orient="auto">'
        '<path d="M0,0 L10,5 L0,10 z"/></marker></defs>',
    ]
    for geometry, (x0, y0, x1, y1), text in DRAWN_BOXES:
        middle = f'<text x="{(x0 + x1) / 2}" y="{(y0 + y1) / 2 + 6}" text-anchor="middle" font-size="16">{text}</text>'
        if geometry == "roundRect":
            parts.append(
                f'<rect x="{x0}" y="{y0}" width="{x1 - x0}" height="{y1 - y0}" rx="25" '
                'fill="none" stroke="#000" stroke-width="2"/>' + middle
            )
        elif geometry == "diamond":
            cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
            parts.append(
                f'<polygon points="{cx},{y0} {x1},{cy} {cx},{y1} {x0},{cy}" '
                'style="fill:none;stroke:#000;stroke-width:2"/>' + middle
            )
        else:
            # Moved as a group: the box and its words at the group's corner.
            parts.append(
                f'<g transform="translate({x0} {y0})" fill="none" stroke="black">'
                f'<rect width="{x1 - x0}" height="{y1 - y0}" stroke-width="2"/>'
                f'<text x="{(x1 - x0) / 2}" y="{(y1 - y0) / 2 + 6}" text-anchor="middle" font-size="16" '
                f'fill="black" stroke="none">{text}</text></g>'
            )
    for points in DRAWN_LINES:
        d = "M" + " L".join(f"{x},{y}" for x, y in points)
        parts.append(f'<path d="{d}" fill="none" stroke="#000" stroke-width="2" marker-end="url(#head)"/>')
    for text, (x, y) in DRAWN_WORDS:
        parts.append(f'<text x="{x}" y="{y}" text-anchor="middle" font-size="14">{text}</text>')
    parts.append("</svg>")
    (OUT / "drawn.svg").write_text("\n".join(parts) + "\n", encoding="utf-8", newline="\n")


def drawn_emf():
    """The flowchart as an enhanced metafile, drawn by Windows (GDI): its
    boxes as rectangles and a polygon, its arrowheads as filled polygons,
    its words as strings."""
    import ctypes
    from ctypes import wintypes

    gdi = ctypes.WinDLL("gdi32")
    handle = ctypes.c_void_p

    def call(name, result, *types):
        function = getattr(gdi, name)
        function.restype, function.argtypes = result, types
        return function

    create = call("CreateEnhMetaFileW", handle, handle, wintypes.LPCWSTR, ctypes.POINTER(wintypes.RECT), wintypes.LPCWSTR)
    close = call("CloseEnhMetaFile", handle, handle)
    bits = call("GetEnhMetaFileBits", wintypes.UINT, handle, wintypes.UINT, ctypes.c_void_p)
    delete_metafile = call("DeleteEnhMetaFile", wintypes.BOOL, handle)
    select = call("SelectObject", handle, handle, handle)
    delete = call("DeleteObject", wintypes.BOOL, handle)
    stock = call("GetStockObject", handle, ctypes.c_int)
    pen = call("CreatePen", handle, ctypes.c_int, ctypes.c_int, wintypes.COLORREF)
    brush = call("CreateSolidBrush", handle, wintypes.COLORREF)
    font = call("CreateFontW", handle, *([ctypes.c_int] * 5), *([wintypes.DWORD] * 8), wintypes.LPCWSTR)
    rectangle = call("Rectangle", wintypes.BOOL, handle, *([ctypes.c_int] * 4))
    round_rect = call("RoundRect", wintypes.BOOL, handle, *([ctypes.c_int] * 6))
    polygon = call("Polygon", wintypes.BOOL, handle, ctypes.POINTER(wintypes.POINT), ctypes.c_int)
    move = call("MoveToEx", wintypes.BOOL, handle, ctypes.c_int, ctypes.c_int, ctypes.c_void_p)
    line = call("LineTo", wintypes.BOOL, handle, ctypes.c_int, ctypes.c_int)
    write = call("TextOutW", wintypes.BOOL, handle, ctypes.c_int, ctypes.c_int, wintypes.LPCWSTR, ctypes.c_int)
    align = call("SetTextAlign", wintypes.UINT, handle, wintypes.UINT)
    mode = call("SetBkMode", ctypes.c_int, handle, ctypes.c_int)
    caps = call("GetDeviceCaps", ctypes.c_int, handle, ctypes.c_int)

    # The frame, in hundredths of a millimetre, as large as 700 by 480
    # pixels of the device the metafile is made for.
    probe = create(None, None, None, None)
    wide, high, wide_mm, high_mm = (caps(probe, n) for n in (8, 10, 4, 6))
    delete_metafile(close(probe))
    frame = wintypes.RECT(0, 0, round(700 * wide_mm * 100 / wide), round(480 * high_mm * 100 / high))
    dc = create(None, None, ctypes.byref(frame), None)
    black, hollow = brush(0), stock(5)
    outline = pen(0, 2, 0)
    letters = font(-18, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, "Meiryo")
    select(dc, outline)
    select(dc, letters)
    mode(dc, 1)
    align(dc, 6 | 24)  # centred on the point, at the baseline
    for geometry, (x0, y0, x1, y1), text in DRAWN_BOXES:
        select(dc, hollow)
        if geometry == "roundRect":
            round_rect(dc, x0, y0, x1, y1, 50, 50)
        elif geometry == "diamond":
            cx, cy = (x0 + x1) // 2, (y0 + y1) // 2
            polygon(dc, (wintypes.POINT * 4)((cx, y0), (x1, cy), (cx, y1), (x0, cy)), 4)
        else:
            rectangle(dc, x0, y0, x1, y1)
        write(dc, (x0 + x1) // 2, (y0 + y1) // 2 + 7, text, len(text))
    for points in DRAWN_LINES:
        move(dc, *points[0], None)
        for point in points[1:]:
            line(dc, *point)
        (tx, ty), (fx, fy) = points[-1], points[-2]
        length = math.hypot(tx - fx, ty - fy)
        ux, uy = (tx - fx) / length, (ty - fy) / length
        bx, by = tx - ux * 11, ty - uy * 11
        tip = [(tx, ty), (round(bx - uy * 5), round(by + ux * 5)), (round(bx + uy * 5), round(by - ux * 5))]
        select(dc, black)
        polygon(dc, (wintypes.POINT * 3)(*tip), 3)
    for text, (x, y) in DRAWN_WORDS:
        write(dc, x, y, text, len(text))
    metafile = close(dc)
    size = bits(metafile, 0, None)
    data = (ctypes.c_ubyte * size)()
    bits(metafile, size, data)
    delete_metafile(metafile)
    for made in (black, outline, letters):
        delete(made)
    (OUT / "drawn.emf").write_bytes(bytes(data))


def drawn():
    drawn_svg()
    drawn_emf()
    record = {"size": [700, 480], "words": [], "expected": DRAWN_EXPECTED}
    (OUT / "drawn.json").write_text(json.dumps(record, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")


def main():
    random.seed(4)
    for draw in (flow, system, store, review, checklist, table, paragraph, blank, photo, bars, trend, form, drawn):
        draw()


if __name__ == "__main__":
    main()
