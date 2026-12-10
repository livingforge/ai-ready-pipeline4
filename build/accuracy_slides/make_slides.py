"""Makes a PowerPoint deck that shows, a case a slide, what arp4 reads of hard
tables and pictures: the original, what it was made to show, what arp4 read,
and whether the two agree. The cases are chosen by rule from the hard ones,
those arp4 reads wrongly among them.

    python build/accuracy_slides/make_slides.py --hard-cases HARD --evaluation EVALUATION --run RUN --out DECK.pptx

HARD is the folder `review_excel_hard_cases` wrote (cases.json), EVALUATION
the folder of build/structure_evaluation (corpus, runs/RUN, reports/RUN).
The pictures of the slides are kept in --work (default: DECK's folder/work).
See README.md beside this file.
"""

import argparse
import difflib
import json
import re
import subprocess
import sys
import unicodedata
from collections import Counter, defaultdict
from pathlib import Path

import fitz
import yaml
from PIL import Image, ImageDraw, ImageFilter, ImageFont
from pptx import Presentation
from pptx.dml.color import RGBColor
from pptx.enum.shapes import MSO_SHAPE
from pptx.enum.text import MSO_ANCHOR, PP_ALIGN
from pptx.oxml.ns import qn
from pptx.util import Emu, Inches, Pt

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "build/structure_evaluation"))
from evaluate import near, pair as pair_by  # noqa: E402

FONT_FILE = "C:/Windows/Fonts/meiryo.ttc"
BOLD_FILE = "C:/Windows/Fonts/meiryob.ttc"
FACE = "Meiryo"

ROLE_FILL = {
    "column_header": "BDD7EE",
    "row_header": "C6E0B4",
    "data": "FFFFFF",
    "text": "E4E4E4",
    "unassigned": "FCE4D6",
    "": "FFFFFF",
}
ROLE_NAME = {"column_header": "列見出し", "row_header": "行見出し", "data": "値", "text": "本文", "unassigned": "未分類"}
RED = (192, 0, 0)
BLUE = (31, 78, 121)
GREEN = (0, 128, 60)
GREY = (110, 110, 110)

_fonts = {}


def font(size, bold=False):
    key = (size, bold)
    if key not in _fonts:
        _fonts[key] = ImageFont.truetype(BOLD_FILE if bold else FONT_FILE, size)
    return _fonts[key]


_spare = {}
_lacking = {}


def spare(face):
    """A font of the same size for the characters `face` has no shape for
    (the simplified characters an OCR engine may return)."""
    if face.size not in _spare:
        for name in ("msyh.ttc", "simsun.ttc", "meiryo.ttc"):
            try:
                _spare[face.size] = ImageFont.truetype("C:/Windows/Fonts/" + name, face.size)
                break
            except OSError:
                continue
    return _spare[face.size]


def lacks(face, ch):
    key = (face.path, ch)
    if key not in _lacking:
        _lacking[key] = not ch.isspace() and bytes(face.getmask(ch)) == bytes(face.getmask("\uffff")) and face.getmask(ch).size == face.getmask("\uffff").size
    return _lacking[key]


def put_text(draw, at, text, font, fill):
    """Draws a text, each character in the first font that has it."""
    x, y = at
    run, other = "", False
    for ch in text + "\0":
        now = ch != "\0" and lacks(font, ch)
        if ch == "\0" or now != other:
            if run:
                face = spare(font) if other else font
                draw.text((x, y), run, font=face, fill=fill)
                x += face.getlength(run)
            run, other = "", now
        if ch != "\0":
            run += ch


def rgb(text):
    return tuple(int(text[i : i + 2], 16) for i in (0, 2, 4))


def norm(text):
    return re.sub(r"\s+", "", unicodedata.normalize("NFKC", str(text or "")))


def a1(address):
    m = re.match(r"\$?([A-Z]+)\$?(\d+)$", address)
    column = 0
    for letter in m.group(1):
        column = column * 26 + ord(letter) - 64
    return int(m.group(2)) - 1, column - 1


def span(text):
    first, _, last = text.partition(":")
    r0, c0 = a1(first)
    r1, c1 = a1(last or first)
    return r0, c0, r1, c1


def column_name(index):
    name = ""
    index += 1
    while index:
        index, rest = divmod(index - 1, 26)
        name = chr(65 + rest) + name
    return name


def clip(text, face, width):
    text = text.replace("\n", " ")
    if face.getlength(text) <= width:
        return text
    while text and face.getlength(text + "…") > width:
        text = text[:-1]
    return text + "…"


# ---------------------------------------------------------------- drawing


class Grid:
    """A table to draw: its cells with a role and a mark each, its merges,
    frames round ranges of it, and a line above it."""

    def __init__(self, rows, cols, title=None, headings=False):
        self.rows, self.cols = rows, cols
        self.cells = {}
        self.merges = []
        self.frames = []
        self.title = title
        self.title_wrong = False
        self.banner = None
        self.headings = headings
        self.max_rows = 28
        self.max_cols = 34

    def put(self, r, c, text, role="", wrong=False, mark=False):
        self.cells[r, c] = {"text": "" if text is None else str(text), "role": role, "wrong": wrong, "mark": mark}

    def render(self):
        size, height = 20, 32
        face = font(size)
        small = font(15)
        rows, cols = min(self.rows, self.max_rows), min(self.cols, self.max_cols)
        covered, anchors = set(), {}
        for r, c, rs, cs in self.merges:
            if r >= rows or c >= cols:
                continue
            rs, cs = min(rs, rows - r), min(cs, cols - c)
            anchors[r, c] = (rs, cs)
            covered |= {(i, j) for i in range(r, r + rs) for j in range(c, c + cs)} - {(r, c)}
        filled = {k for k, v in self.cells.items() if v["text"]}
        least = 30 if self.headings else 44
        widths = [least] * cols
        for (r, c), cell in self.cells.items():
            if r >= rows or c >= cols or (r, c) in covered or anchors.get((r, c), (1, 1))[1] > 1:
                continue
            spills = self.headings and (r, c + 1) not in filled and (r, c + 1) not in covered
            widths[c] = max(widths[c], min(face.getlength(cell["text"].replace("\n", " ")) + 14, 110 if spills else 260))
        for (r, c), (rs, cs) in anchors.items():
            if cs > 1 and (r, c) in self.cells:
                need = min(face.getlength(self.cells[r, c]["text"].replace("\n", " ")) + 14, 460)
                have = sum(widths[c : c + cs])
                if need > have:
                    for j in range(c, c + cs):
                        widths[j] += (need - have) / cs
        left = 46 if self.headings else 2
        top = 2
        lines = []
        if self.title:
            lines.append((self.title, RED if self.title_wrong else (40, 40, 40), font(19, True)))
        if self.banner:
            lines.append((self.banner, RED, font(18, True)))
        top += 28 * len(lines) + (4 if lines else 0)
        if self.frames:
            top += 6
        head = top
        if self.headings:
            top += height
        xs = [left]
        for w in widths:
            xs.append(xs[-1] + int(round(w)))
        ys = [top + i * height for i in range(rows + 1)]
        more = []
        if self.rows > rows:
            more.append(f"… 以下 {self.rows - rows} 行は省略")
        if self.cols > cols:
            more.append(f"… 右の {self.cols - cols} 列は省略")
        total_w = max(xs[-1] + 4, int(max((f.getlength(t) for t, _, f in lines), default=0)) + 8, 300)
        total_h = ys[-1] + 4 + 26 * len(more)
        image = Image.new("RGB", (total_w, total_h), "white")
        draw = ImageDraw.Draw(image)
        for n, (text, colour, f) in enumerate(lines):
            put_text(draw, (2, 2 + 28 * n), text, font=f, fill=colour)
        if self.headings:
            for c in range(cols):
                draw.rectangle([xs[c], head, xs[c + 1], top], fill=(238, 238, 238), outline=(190, 190, 190))
                name = column_name(c)
                put_text(draw, ((xs[c] + xs[c + 1]) / 2 - small.getlength(name) / 2, head + 6), name, font=small, fill=GREY)
            for r in range(rows):
                draw.rectangle([2, ys[r], left, ys[r + 1]], fill=(238, 238, 238), outline=(190, 190, 190))
                name = str(r + 1)
                put_text(draw, (left / 2 + 1 - small.getlength(name) / 2, ys[r] + 6), name, font=small, fill=GREY)
        line = (205, 205, 205) if self.headings else (120, 120, 120)
        boxes = []
        for r in range(rows):
            for c in range(cols):
                if (r, c) in covered:
                    continue
                rs, cs = anchors.get((r, c), (1, 1))
                boxes.append((r, c, xs[c], ys[r], xs[c + cs], ys[r + rs]))
        for r, c, x0, y0, x1, y1 in boxes:
            cell = self.cells.get((r, c))
            fill = "FFFFFF"
            if cell:
                fill = "FFC7CE" if cell["wrong"] else ROLE_FILL.get(cell["role"], "FFFFFF")
            draw.rectangle([x0, y0, x1, y1], fill=rgb(fill), outline=line)
        for r, c, x0, y0, x1, y1 in boxes:
            cell = self.cells.get((r, c))
            if not cell or not cell["text"]:
                continue
            room = x1 - x0 - 10
            if self.headings and (r, c) not in anchors:
                # As Excel shows it, a text runs on over the empty cells to its right.
                j = c + 1
                while j < cols and (r, j) not in filled and (r, j) not in covered:
                    room += xs[j + 1] - xs[j]
                    j += 1
            f = font(size, cell["role"] in ("column_header",))
            put_text(draw, (x0 + 6, (y0 + y1) / 2 - 13), clip(cell["text"], f, room), font=f, fill=(156, 0, 6) if cell["wrong"] else (20, 20, 20))
        for r, c, x0, y0, x1, y1 in boxes:
            cell = self.cells.get((r, c))
            if cell and cell["mark"]:
                draw.rectangle([x0 + 1, y0 + 1, x1 - 1, y1 - 1], outline=RED, width=3)
        for r0, c0, r1, c1, label, colour in self.frames:
            if r0 >= rows or c0 >= cols:
                continue
            r1, c1 = min(r1, rows - 1), min(c1, cols - 1)
            draw.rectangle([xs[c0] - 1, ys[r0] - 1, xs[c1 + 1] + 1, ys[r1 + 1] + 1], outline=colour, width=4)
            if label and self.headings and c0 == 0:
                f = font(14, True)
                draw.rectangle([2, ys[r0], left - 3, ys[r0 + 1]], fill=colour)
                put_text(draw, (5, ys[r0] + 6), label, font=f, fill="white")
            elif label:
                f = font(14, True)
                w = f.getlength(label) + 8
                draw.rectangle([xs[c0] - 1, ys[r0] - 19, xs[c0] + w, ys[r0] - 1], fill=colour)
                put_text(draw, (xs[c0] + 3, ys[r0] - 19), label, font=f, fill="white")
        for n, text in enumerate(more):
            put_text(draw, (left, ys[-1] + 4 + 26 * n), text, font=font(17), fill=GREY)
        return image


class Lines:
    """Lines of text to draw; a line is a text or parts of (text, colour)."""

    def __init__(self, lines, size=22, width=46):
        self.lines, self.size, self.width = lines, size, width

    def render(self):
        face = font(self.size)
        full = self.size
        rows = []
        for line in self.lines:
            parts = [(line, (20, 20, 20))] if isinstance(line, str) else list(line)
            row, used = [], 0
            for text, colour in parts:
                for ch in text:
                    if ch.isspace():
                        ch = " "
                    w = 1 if ord(ch) < 0x2E80 and unicodedata.east_asian_width(ch) not in "WF" else 2
                    if used + w > self.width * 2:
                        rows.append(row)
                        row, used = [], 0
                    if row and row[-1][1] == colour:
                        row[-1] = (row[-1][0] + ch, colour)
                    else:
                        row.append((ch, colour))
                    used += w
            rows.append(row)
        step = int(full * 1.5)
        image = Image.new("RGB", (int(self.width * full * 1.02) + 12, step * max(1, len(rows)) + 8), "white")
        draw = ImageDraw.Draw(image)
        for n, row in enumerate(rows):
            x = 4
            for text, colour in row:
                put_text(draw, (x, 4 + n * step), text, font=face, fill=colour)
                x += face.getlength(text)
        return image


def stack(blocks, gap=18):
    images = [b if isinstance(b, Image.Image) else b.render() for b in blocks]
    width = max(i.width for i in images)
    image = Image.new("RGB", (width, sum(i.height for i in images) + gap * (len(images) - 1)), "white")
    y = 0
    for part in images:
        image.paste(part, (0, y))
        y += part.height + gap
    return image


def overlay(path, boxes, links=()):
    """The picture, paled, with labelled boxes and lines drawn over it.
    A box: (x, y, w, h, label, colour, dashed). A link: (points, arrow, colour, dashed)."""
    picture = Image.open(path).convert("RGB")
    scale = max(1.0, min(3.0, 1000 / picture.width))
    if scale != 1.0:
        picture = picture.resize((int(picture.width * scale), int(picture.height * scale)), Image.LANCZOS)
    picture = Image.blend(picture, Image.new("RGB", picture.size, "white"), 0.5)
    draw = ImageDraw.Draw(picture)
    face = font(17, True)

    def dashed(points, colour, width):
        for (x0, y0), (x1, y1) in zip(points, points[1:]):
            length = max(1.0, ((x1 - x0) ** 2 + (y1 - y0) ** 2) ** 0.5)
            n = max(1, int(length // 12))
            for i in range(0, n, 2):
                a, b = i / n, min(1, (i + 1) / n)
                draw.line([x0 + (x1 - x0) * a, y0 + (y1 - y0) * a, x0 + (x1 - x0) * b, y0 + (y1 - y0) * b], fill=colour, width=width)

    def head(tip, back, colour):
        dx, dy = tip[0] - back[0], tip[1] - back[1]
        length = max(1.0, (dx * dx + dy * dy) ** 0.5)
        ux, uy = dx / length, dy / length
        size = 15
        draw.polygon(
            [tip, (tip[0] - ux * size - uy * size * 0.5, tip[1] - uy * size + ux * size * 0.5), (tip[0] - ux * size + uy * size * 0.5, tip[1] - uy * size - ux * size * 0.5)],
            fill=colour,
        )

    for points, arrow, colour, dash in links:
        points = [(x * scale, y * scale) for x, y in points]
        if dash:
            dashed(points, colour, 4)
        else:
            draw.line(points, fill=colour, width=4)
        if arrow in ("to", "both"):
            head(points[-1], points[-2], colour)
        if arrow in ("from", "both"):
            head(points[0], points[1], colour)
    labels = []
    for x, y, w, h, label, colour, dash in boxes:
        x0, y0, x1, y1 = x * scale, y * scale, (x + w) * scale, (y + h) * scale
        if dash:
            dashed([(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)], colour, 3)
        else:
            draw.rectangle([x0, y0, x1, y1], outline=colour, width=3)
        if label:
            labels.append((x0, y0, y1, label, colour))
    for x0, y0, y1, label, colour in labels:
        w = face.getlength(label) + 8
        x0 = max(0, min(x0, picture.width - w))
        ty = y0 - 22 if y0 >= 22 else y1 + 1
        draw.rectangle([x0, ty, x0 + w, ty + 22], fill=(255, 255, 255), outline=colour)
        put_text(draw, (x0 + 4, ty + 1), label, font=face, fill=colour)
    return picture


def inked(picture):
    """The part of a scanned page that holds its marks, with a margin."""
    grey = picture.convert("L").filter(ImageFilter.MedianFilter(5))
    paper = sorted(grey.resize((64, 64)).tobytes())[2048]
    box = grey.point(lambda v: 255 if v < paper - 45 else 0).getbbox()
    if box is None:
        return picture
    margin = 40
    return picture.crop((max(0, box[0] - margin), max(0, box[1] - margin), min(picture.width, box[2] + margin), min(picture.height, box[3] + margin)))


def iou(a, b):
    ax, ay, aw, ah = a
    bx, by, bw, bh = b
    w = min(ax + aw, bx + bw) - max(ax, bx)
    h = min(ay + ah, by + bh) - max(ay, by)
    if w <= 0 or h <= 0:
        return 0.0
    return w * h / (aw * ah + bw * bh - w * h)


def pair(truths, reads, least):
    """Pairs boxes of the record with boxes read, the most overlapping first."""
    scores = sorted(((iou(t, r), i, j) for i, t in enumerate(truths) for j, r in enumerate(reads)), reverse=True)
    pairs, used_t, used_r = {}, set(), set()
    for score, i, j in scores:
        if score < least:
            break
        if i in used_t or j in used_r:
            continue
        pairs[i] = j
        used_t.add(i)
        used_r.add(j)
    return pairs


# ---------------------------------------------------------------- tables read and recorded


def spelled(differences):
    """The texts of the differing cells, read against recorded."""
    def short(text):
        text = str(text).replace("\n", " ")
        return "空" if not text.strip() else "「" + (text if len(text) <= 16 else text[:15] + "…") + "」"

    more = f" ほか {len(differences) - 5} 個" if len(differences) > 5 else ""
    return "文字の違い（読み取り ← 正解）: " + "、".join(f"{short(got)} ← {short(want)}" for got, want in differences[:5]) + more


def truth_grid(table, number, wrong=False):
    rows = len(table["grid"])
    cols = max(len(r) for r in table["grid"])
    title = f"表{number}（{table.get('kind', '')}）" + (f" {table['title']}" if table.get("title") else "")
    grid = Grid(rows, cols, title + ("  ◀ 不一致" if wrong else ""))
    grid.title_wrong = wrong
    headers = table.get("header_rows") or 0
    keys = table.get("key_cols") or 0
    for r, row in enumerate(table["grid"]):
        for c, text in enumerate(row):
            role = "column_header" if r < headers else "row_header" if c < keys else "data"
            grid.put(r, c, text, role)
    grid.merges = [tuple(m) for m in table.get("merges", [])]
    return grid


def read_tables(sheet, key, roles, label):
    """The tables of a page as arp4 gives it: (grid, texts of the cells)."""
    cells = {a1(c["address"]): c for c in sheet["cells"]}
    out = []
    for n, table in enumerate(sheet.get("tables", [])):
        r0, c0, r1, c1 = span(table["range"])
        grid = Grid(r1 - r0 + 1, c1 - c0 + 1, f"{label}表{n + 1}（{table['range']}）")
        for (r, c), cell in cells.items():
            if r0 <= r <= r1 and c0 <= c <= c1:
                text = cell.get(key)
                grid.put(r - r0, c - c0, "" if text is None else text, roles.get((r, c), "data") if roles is not None else "data")
        for merge in sheet.get("merges", []):
            mr0, mc0, mr1, mc1 = span(merge)
            if r0 <= mr0 and mr1 <= r1 and c0 <= mc0 and mc1 <= c1:
                grid.merges.append((mr0 - r0, mc0 - c0, mr1 - mr0 + 1, mc1 - mc0 + 1))
        out.append(grid)
    return out


def texts_of(grid):
    return Counter(norm(c["text"]) for c in grid.cells.values() if norm(c["text"]))


def compare_tables(truths, reads, failing, notes, soft=False, differences=None):
    """Marks, on the tables read, where the tables the judgement names differ
    from the record. Returns the blocks to draw for what arp4 read."""
    scores = []
    for i, table in enumerate(truths):
        wanted = Counter(norm(t) for row in table["grid"] for t in row if norm(t))
        for j, grid in enumerate(reads):
            common = sum((wanted & texts_of(grid)).values())
            scores.append((common / max(1, sum(wanted.values())), i, j))
    match, used = {}, set()
    for score, i, j in sorted(scores, reverse=True):
        if score < 0.5 or i in match or j in used:
            continue
        match[i] = j
        used.add(j)
    missing = []
    for i in sorted(failing):
        if i >= len(truths):
            continue
        table = truths[i]
        rows, cols = len(table["grid"]), max(len(r) for r in table["grid"])
        if i not in match:
            words = "と文字が半分以上重なる表は読み取られなかった" if reads else "に当たる表は読み取られなかった"
            missing.append(Lines([[(f"✗ 正解の表{i + 1}（{rows}行×{cols}列）{words}", RED)]], size=19, width=30))
            continue
        grid = reads[match[i]]
        reasons = []
        if (grid.rows, grid.cols) != (rows, cols):
            reasons.append(f"行×列が違う（正解 {rows}×{cols} → 読み取り {grid.rows}×{grid.cols}）")
        else:
            wrong = 0
            for r in range(rows):
                for c in range(cols):
                    want = norm(table["grid"][r][c] if c < len(table["grid"][r]) else "")
                    cell = grid.cells.get((r, c))
                    if want != norm(cell["text"] if cell else ""):
                        if cell is None:
                            grid.put(r, c, "", "data")
                            cell = grid.cells[r, c]
                        cell["wrong"] = True
                        wrong += 1
                        if differences is not None:
                            differences.append((cell["text"], table["grid"][r][c] if c < len(table["grid"][r]) else ""))
            if wrong:
                reasons.append(f"文字が違うセル {wrong} 個（赤）")
            if {tuple(m) for m in table.get("merges", [])} != set(grid.merges):
                reasons.append("結合セルが違う")
        for note in notes:
            if note.startswith(f"table {i} ") and "column_headers" in note:
                reasons.append("列見出しの範囲が違う")
            if note.startswith(f"table {i} ") and "row_headers" in note:
                reasons.append("行見出しの範囲が違う")
        if soft:
            grid.banner = "△ 正解の表%d との差異: %s" % (i + 1, "、".join(reasons)) if reasons else None
        else:
            grid.banner = "✗ 正解の表%d と不一致: %s" % (i + 1, "、".join(reasons) or "内容が違う")
    return reads + missing


# ---------------------------------------------------------------- judgement in words

DEGRADE = {"clean": "劣化なし", "jpeg": "JPEG圧縮", "noise": "ノイズ", "blur": "ぼかし", "small": "縮小（小さい文字）", "large": "拡大", "skew": "傾き", "gray": "低コントラスト", None: "劣化なし"}
RULES = {"grid": "格子", "grid_fill": "格子＋見出し網掛け", "hlines": "横線のみ", "booktabs": "上下と見出し下だけの線", "none": "罫線なし", "zebra": "罫線なしの縞模様", "dashed": "破線の格子"}
TABLE_KIND = {
    "simple": "見出し1行の一覧", "grouped": "2段の見出し", "rowgroup": "区分を縦結合", "totals": "合計行つき", "form": "項目名と値の帳票", "sparse": "空欄の多い表",
    "matrix": "縦横の集計表", "longtext": "折り返す長文の列", "multi": "複数の表", "twocol": "2段組", "longtable": "ページをまたぐ表", "sidebyside": "横に並ぶ表", "landscape": "横置きの幅広の表",
}
PRODUCER = {"rl": "直接描画のPDF", "edge": "Edgeで印刷したPDF", "word": "Wordで書き出したPDF", "excel": "Excelで書き出したPDF", "scan": "画像だけのPDF（スキャン相当）"}
PICTURE_KIND = {
    "table": "表の画像", "text": "文章の画像", "emphasis": "強調のある文", "marks": "チェック欄・ラジオボタン", "diagram": "図（図形と接続線）", "chart": "グラフ", "screen": "画面",
    "photo": "写真のような画像", "blank": "何もない画像",
}
MEASURE = {
    "kind": "種類の判定", "ocr_strings": "文字列", "ocr_chars_r": "文字（再現）", "shape_r": "図形（再現）", "shape_p": "図形（適合）", "shape_geometry": "図形の種類", "shape_text": "図形の文字",
    "connector_r": "接続線（再現）", "connector_p": "接続線（適合）", "chart_type": "グラフの種類", "chart_values": "グラフの値", "chart_series_count": "系列の数", "mark_r": "チェック欄（再現）",
    "mark_checked": "チェックの有無", "control_r": "部品（再現）", "control_kind": "部品の種類", "emphasis_r": "強調（再現）", "emphasis_style": "強調の種類", "table_r": "表の検出（再現）",
    "table_p": "表の検出（適合）", "size": "行数・列数", "structure": "構造", "exact": "完全一致", "cells": "セルの文字", "cell_chars": "セルの文字（字単位）", "merge_r": "結合（再現）",
    "merge_p": "結合（適合）", "column_headers": "列見出し", "row_headers": "行見出し", "header_links": "見出しとの対応", "text_chars": "本文の文字",
}


def measures_text(measures):
    parts = []
    for key, name in MEASURE.items():
        if key in measures and measures[key][1]:
            got, of = measures[key]
            got = int(got) if float(got).is_integer() else round(got, 1)
            parts.append(f"{name} {got}/{of}")
    return "　".join(parts)


MORE_MEASURES = {
    "chart_category_text": "グラフの項目名", "chart_series_name": "系列の名前", "chart_category_count": "項目の数", "connector_text": "接続線の文字", "control_label": "部品の名前", "control_text": "部品の文字",
    "mark_text": "チェック欄の文字", "mark_kind": "チェック欄の種類", "emphasis_text": "強調の文字", "shape_fill": "図形の塗り", "shape_inside": "図形を囲む枠", "text_found": "本文の検出",
    "text_order": "本文の順序", "para_one_cell": "段落が1つのセル", "list_one_cell": "箇条書きが1つのセル", "para_spaces": "段落の空白", "para_unbroken": "段落の改行", "cell_unbroken": "セル内の改行",
    "texts_apart": "別々の文章の分離", "same_codes": "文字コード", "note_linked": "注記と表の対応", "caption_linked": "表題と表の対応", "text_outside_tables": "表の外の本文", "ocr_header_rows": "見出し行の数",
    "connector_ends_r": "接続線の両端", "chart_series_r": "系列（再現）", "chart_axis": "値の軸", "control_p": "部品（適合）", "mark_p": "チェック欄（適合）", "emphasis_p": "強調（適合）", "chart_found": "グラフの検出",
}
# Measures that repeat another, or count what the record does not hold.
LOOSE = {"ocr_chars_p", "ocr_chars_r", "adjacent_r", "adjacent_p", "cell_chars", "text_order_all", "tables_all", "imported", "asset", "graph_exact", "graph_exact_text", "chart_exact", "mark_exact",
         "control_exact", "emphasis_exact", "exact", "structure", "connector_ends_p", "ocr_empty", "text_chars"}
SPURIOUS = {"spurious_shapes": "図形", "spurious_chart": "グラフ", "spurious_marks": "チェック欄", "spurious_controls": "画面部品", "spurious_emphasis": "強調"}


def short_of(measures):
    """Every measure of a case that falls short, in words: what keeps a case
    whose structure is judged right from agreeing with the record in full."""
    parts = []
    for key, (got, of) in measures.items():
        if key in SPURIOUS:
            if got:
                parts.append(f"描かれていない{SPURIOUS[key]}を検出")
            continue
        if "@" in key or "." in key or key in LOOSE or not of or got >= of:
            continue
        name = MEASURE.get(key) or MORE_MEASURES.get(key) or key
        parts.append(f"{name} {int(got) if float(got).is_integer() else round(got, 1)}/{of}")
    if "ocr_empty" in measures and not measures["ocr_empty"][0]:
        parts.append("描かれていない文字を読み取り")
    return parts


def note_text(note):
    m = re.match(r"table (\d+) \((\w+)\) (\d+)x(\d+) read as (\d+)x(\d+), (\d+) part", note)
    if m:
        i, kind, r, c, rr, rc, parts = m.groups()
        tail = f"（{parts}個に分かれて読まれた）" if parts != "1" else ""
        if (r, c) == (rr, rc):
            return f"表{int(i) + 1}: 行数・列数は合うが、セルの文字・空欄の位置・結合のどれかが正解と違う{tail}"
        return f"表{int(i) + 1}: 正解 {r}行×{c}列 を {rr}行×{rc}列 と読んだ{tail}"
    m = re.match(r"table (\d+) \((\w+)\) not found", note)
    if m:
        return f"表{int(m.group(1)) + 1}: 表として検出されなかった"
    m = re.match(r"table (\d+) \((\w+)\) (column|row)_headers differ", note)
    if m:
        return f"表{int(m.group(1)) + 1}: {'列' if m.group(3) == 'column' else '行'}見出しとしたセルの範囲が正解と違う"
    m = re.match(r"table (\d+)x(\d+) read as (\d+)x(\d+)", note)
    if m:
        r, c, rr, rc = m.groups()
        if (r, c) == (rr, rc):
            return "表: 行数・列数は合うが、文字のあるセルの位置（空になったセル・ずれたセル）か結合が正解と違う"
        return f"表: 正解 {r}行×{c}列 を {rr}行×{rc}列 と読んだ"
    if note == "table not found":
        return "表として検出されなかった"
    m = re.match(r"kind (\S+), not (\S+)", note)
    if m:
        return f"画像の種類を {m.group(1)} と判定した（正解は {m.group(2)}）"
    m = re.match(r"graph: shapes \[(\d+), (\d+)\] of (\d+) found, connectors \[(\d+), (\d+)\] of (\d+) found", note)
    if m:
        # The note gives [paired, recorded] of read.
        a, b, n, c, d, k = m.groups()
        tail = "。数は合うが、図形の種類か接続線の向きが正解と違う" if a == b == n and c == d == k else ""
        return f"図: 図形は正解 {b} 個のうち {a} 個を検出（読み取り {n} 個）、接続線は正解 {d} 本のうち {c} 本が一致（読み取り {k} 本）{tail}"
    simple = {"chart differs": "グラフの種類・系列・値のどれかが正解と違う", "chart not read": "グラフとして値を読めなかった", "emphasiss differ": "強調された文字の検出・種類・文字が正解と違う",
              "figure graph differs": "ページの図の図形・接続線が正解と違う", "markss differ": "チェック欄の検出・状態・文字が正解と違う", "controlss differ": "画面部品の検出・種類・文字が正解と違う"}
    return simple.get(note, note)


# ---------------------------------------------------------------- cases


class Case:
    def __init__(self, section, name, title):
        self.section, self.name, self.title = section, name, title
        self.conditions = ""
        self.verdict = "ok"  # ok, wrong, partial, limit, ambiguous
        self.judgement = []
        self.metrics = ""
        self.panels = [None, None, None]  # paths of the pictures, or lists of text lines
        self.legend = False


def save(image, path, photo=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    limit = 1500
    if max(image.size) > limit * 1.6:
        ratio = limit * 1.6 / max(image.size)
        image = image.resize((max(1, int(image.width * ratio)), max(1, int(image.height * ratio))), Image.LANCZOS)
    if photo:
        path = path.with_suffix(".jpg")
        image.convert("RGB").save(path, quality=86)
    else:
        path = path.with_suffix(".png")
        image.save(path, optimize=True)
    return path


# ---- Excel hard cases

CHECK_ROLE = {"column_header": "列見出し", "row_header": "行見出し", "data": "値", "text": "本文（表の外の文章）", "unassigned": "未分類"}


def check_text(check):
    kind, t = check["kind"], check["terms"]
    if kind == "table":
        tail = f"（{', '.join(t['except'])} を除く）" if t.get("except") else ""
        return f"{t['range']} の値がちょうど1つの表になる{tail}", [t["range"]]
    if kind == "outside":
        return f"{t['cell']} はどの表にも入らない", [t["cell"]]
    if kind == "present":
        return f"{t['cell']} の値が抽出と構造に残る", [t["cell"]]
    if kind == "title":
        return f"{t['cell']} は表題（見出しでも明細でもない）", [t["cell"]]
    if kind == "role":
        return f"{t['cell']} は{CHECK_ROLE.get(t['role'], t['role'])}", [t["cell"]]
    if kind == "headers":
        return f"{t['cell']} の見出しは {', '.join(t['headers']) or 'なし'}", [t["cell"]]
    if kind == "headers_allowed":
        tail = f"（{', '.join(t['optional'])} も可）" if t.get("optional") else ""
        return f"{t['cell']} の見出しは {', '.join(t['headers']) or 'なし'}{tail}", [t["cell"]]
    if kind == "describes":
        return f"{t['cell']} は {t['table_of']} の表の説明（表の外の注記）", [t["cell"]]
    if kind == "nested":
        return f"{t['range']} は {t['holder']} の表の中の入れ子の表（文脈: {', '.join(t['context']) or 'なし'}）", [t["range"]]
    return str(t.get("fact", "")), []


def excel_cases(hard, work, quota):
    data = json.loads((hard / "cases.json").read_text(encoding="utf-8"))
    # Cases that check only formats, hidden parts or drawings show nothing of
    # the structure of tables and stand outside this deck.
    structural = {"table", "outside", "title", "role", "headers", "headers_allowed", "describes", "nested"}
    cases = [c for c in data["cases"] if any(k["kind"] in structural for k in c["checks"])]

    def weight(case):
        return len(case["checks"]) * 3 + len(case["elements"]) + len(case["grid"]["cells"]) / 20

    chosen = [c for c in cases if c["status"] != "reads"]
    groups = defaultdict(list)
    for case in cases:
        if case["status"] == "reads":
            groups[case["id"][0]].append(case)
    for group in groups.values():
        group.sort(key=lambda c: (-weight(c), c["id"]))
    reads = []
    while len(reads) < quota and any(groups.values()):
        for key in sorted(groups):
            if groups[key] and len(reads) < quota:
                reads.append(groups[key].pop(0))
    chosen += reads
    chosen.sort(key=lambda c: c["id"])
    stats = {"all": Counter(c["status"] for c in cases), "shown": Counter(c["status"] for c in chosen), "program": data.get("program", ""),
             "outside": len(data["cases"]) - len(cases)}

    # The sheets as Excel shows them: a workbook a case, printed to a PDF.
    sheets = work / "excel-sheets"
    sheets.mkdir(parents=True, exist_ok=True)
    exporter = ROOT / "target/evaluation/examples/export_excel_hard_cases.exe"
    for case in chosen:
        target = sheets / f"{case['id']}.xlsx"
        if not target.exists() and exporter.exists():
            subprocess.run([str(exporter), str(target), case["id"]], check=True, capture_output=True)
    done = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(Path(__file__).with_name("render_sheets.ps1")), "-Folder", str(sheets)], capture_output=True)
    print(done.stdout.decode("cp932", "replace").strip())

    out = []
    for case in chosen:
        item = Case("excel", case["id"], case["title"])
        status = case["status"]
        judged = [k["met"] for k in case["checks"]]
        open_checks = [n for n, met in enumerate(judged) if met is None]
        lines, marked = [], set()
        for n, check in enumerate(case["checks"]):
            text, where = check_text(check)
            met = check["met"]
            if met is None:
                if status in ("reads", "ambiguous"):
                    met = True
                elif len(open_checks) == 1 and False not in judged:
                    met = False
            if met is True:
                lines.append([("✓ ", GREEN), (text, (20, 20, 20))])
            elif met is False:
                detail = f"（{check['detail']}）" if check.get("detail") else ""
                lines.append([("✗ ", RED), (text + detail, RED)])
                marked.update(where)
            else:
                lines.append([("－ ", GREY), (text, (20, 20, 20))])
        item.panels[1] = lines
        item.verdict = {"reads": "ok", "limit": "limit", "ambiguous": "ambiguous"}[status]
        if status == "reads":
            item.judgement = [f"検査 {len(case['checks'])} 項目すべて一致（検査項目にない点は判定に含まない）"]
        elif status == "limit":
            item.judgement = ["人が読むとおりには読めない（既知の限界）: " + case["status_reason"]]
        else:
            item.judgement = ["表の区切りに複数の妥当な解釈がある。どの解釈でも成り立つ事実だけを検査し、すべて一致: " + case["status_reason"]]
        if any(line[0][0].startswith("－") for line in lines):
            item.judgement.append("「－」は、この資料では個別に成否を示していない検査（テストでは全体として上記の判定を確認済み）")
        item.conditions = f"Excel シート　難ケース {case['id']}　検査 {len(case['checks'])} 項目"
        item.legend = True

        # What arp4 read: every cell by its role, a frame round each table.
        cells = {a1(c["a"]): c for c in case["grid"]["cells"]}
        merges = [span(m) for m in case["grid"]["merges"] or []]
        rows = max([r for r, _ in cells] + [m[2] for m in merges] + [0]) + 1
        cols = max([c for _, c in cells] + [m[3] for m in merges] + [0]) + 1
        grid = Grid(rows, cols, headings=True)
        grid.merges = [(r0, c0, r1 - r0 + 1, c1 - c0 + 1) for r0, c0, r1, c1 in merges]
        roles = {}
        tables = 0
        for element in case["elements"]:
            places = [a1(c["a"]) for c in element["cells"] if c.get("a")]
            # A merged cell reaches to the end of its merge.
            places += [(r1, c1) for r0, c0, r1, c1 in merges if (r0, c0) in places]
            for cell in element["cells"]:
                if cell.get("a"):
                    roles[a1(cell["a"])] = cell["role"] if element["kind"] == "table" else "text"
            if element["kind"] == "table" and places:
                tables += 1
                grid.frames.append((min(r for r, _ in places), min(c for _, c in places), max(r for r, _ in places), max(c for _, c in places), f"表{tables}", BLUE))
        marks = set()
        for where in marked:
            r0, c0, r1, c1 = span(where)
            marks |= {(r, c) for r in range(r0, r1 + 1) for c in range(c0, c1 + 1)} if (r0, c0) != (r1, c1) else {(r0, c0)}
        for place, cell in cells.items():
            # A formula without a kept result is shown by its text.
            shown = cell["v"] or ("=" + cell["formula"] if cell.get("formula") else "")
            if shown or place in roles or place in marks:
                grid.put(place[0], place[1], shown, roles.get(place, ""), mark=place in marks)
        for place in marks - set(cells):
            if place[0] < rows and place[1] < cols:
                grid.put(place[0], place[1], "", roles.get(place, ""), mark=True)
        item.panels[2] = save(grid.render(), work / "panels" / f"excel-{case['id']}-read")

        # The sheet itself.
        pdf = sheets / f"{case['id']}.pdf"
        picture = None
        if pdf.exists():
            with fitz.open(pdf) as doc:
                page = doc[0]
                area = None
                for box in [fitz.Rect(b[:4]) for b in page.get_text("blocks")] + [d["rect"] for d in page.get_drawings()] + [fitz.Rect(i["bbox"]) for i in page.get_image_info()]:
                    area = fitz.Rect(box) if area is None else area | box
                if area is not None and area.width > 5 and area.height > 5:
                    area = (area + (-6, -6, 6, 6)) & page.rect
                    zoom = min(4.0, 1500 / max(area.width, area.height))
                    pix = page.get_pixmap(matrix=fitz.Matrix(zoom, zoom), clip=area)
                    picture = Image.frombytes("RGB", (pix.width, pix.height), pix.samples)
                if doc.page_count > 1:
                    item.conditions += f"　（原本は印刷 {doc.page_count} ページのうち先頭）"
        if picture is None:
            # Excel did not open or print it: the cells with their fills as extracted.
            plain = Grid(rows, cols, headings=True)
            plain.merges = grid.merges
            for place, cell in cells.items():
                plain.put(place[0], place[1], cell["v"], "")
            picture = plain.render()
            item.conditions += "　（原本はExcelで描画できず、抽出したセルから描画）"
        item.panels[0] = save(picture, work / "panels" / f"excel-{case['id']}-sheet")
        out.append(item)
    return out, stats


# ---- PDF tables


def pdf_cases(root, run, work, quota_digital, quota_scan):
    judged = {}
    for line in (root / "reports" / run / "cases.jsonl").read_text(encoding="utf-8").splitlines():
        case = json.loads(line)
        if case["source"] == "pdf":
            judged[case["id"]] = case
    truths = {}
    for path in sorted((root / "corpus/pdf/truth").glob("*.json")):
        truth = json.loads(path.read_text(encoding="utf-8"))
        if truth["tables"] and not truth["figures"] and truth["id"] in judged:
            truths[truth["id"]] = truth

    def hard(truth):
        f = truth["features"]
        score = {"none": 4, "zebra": 3, "hlines": 3, "booktabs": 3, "dashed": 2, "grid": 1, "grid_fill": 0}.get(f.get("rules"), 0)
        score += 0 if f.get("degrade") in (None, "clean") else 2
        score += min(3, sum(len(t["merges"]) for t in truth["tables"]))
        score += min(3, len(truth["tables"]) - 1)
        return score

    def choose(names, quota):
        groups = defaultdict(lambda: {"wrong": [], "right": []})
        for name in names:
            groups[truths[name]["category"]]["wrong" if level_of(name) == "wrong" else "right"].append(name)
        for group in groups.values():
            for part in group.values():
                part.sort(key=lambda n: (-hard(truths[n]), n))
        chosen = []
        # By turns over the kinds of document: a wrong one, then a right one.
        turn = 0
        while len(chosen) < quota and any(g["wrong"] or g["right"] for g in groups.values()):
            for key in sorted(groups):
                group = groups[key]
                order = ("wrong", "right") if turn % 2 == 0 else ("right", "wrong")
                for part in order:
                    if group[part] and len(chosen) < quota:
                        chosen.append(group[part].pop(0))
                        break
            turn += 1
        return sorted(chosen)

    def read_of(name):
        """The tables arp4 read of a document, to draw."""
        extraction = json.loads((root / "runs" / run / ".arp/changes/pdf" / f"{name}.pdf" / "extraction.json").read_text(encoding="utf-8"))
        reads = []
        if truths[name]["producer"] == "scan":
            for n, asset in enumerate(extraction.get("assets", [])):
                layout = (asset.get("ocr") or {}).get("layout")
                if layout:
                    reads += read_tables(layout, "text", None, f"p.{n + 1} ")
            return reads
        roles = defaultdict(dict)
        view = root / "runs" / run / "structure" / f"{name}.yml"
        if view.exists():
            loaded = yaml.load(view.read_text(encoding="utf-8"), Loader=getattr(yaml, "CSafeLoader", yaml.SafeLoader))
            for element in loaded.get("elements", []):
                for cell in element.get("cells", []):
                    roles[element["sheet"]][a1(cell["address"])] = cell.get("role", "")
        for n, sheet in enumerate(extraction["sheets"]):
            reads += read_tables(sheet, "value", roles.get(sheet["name"], {}), f"p.{n + 1} ")
        return reads

    def unmeasured(name):
        """Whether the evaluation left the headings of some table unjudged:
        it does not compare them where a table was read in parts."""
        truth, verdict = truths[name], judged[name]
        headed = [t for t in truth["tables"] if t.get("header_rows")]
        return truth["producer"] != "scan" and bool(headed) and verdict["measures"].get("column_headers", [0, 0])[1] < len(headed)

    def false_headings(name, reads):
        """Rows read as column headings that hold a word no heading row of
        the record holds: a line of values taken for headings. Marks them."""
        if not unmeasured(name) or judged[name]["notes"]:
            return []
        known = {norm(t) for table in truths[name]["tables"] for row in table["grid"][: table.get("header_rows") or 0] for t in row}
        found = []
        for grid in reads:
            for r in range(grid.rows):
                cells = [grid.cells[r, c] for c in range(grid.cols) if (r, c) in grid.cells and grid.cells[r, c]["role"] == "column_header" and norm(grid.cells[r, c]["text"])]
                if cells and any(norm(c["text"]) not in known for c in cells):
                    for cell in cells:
                        cell["mark"] = True
                    found.append("「" + " / ".join(c["text"] for c in cells[:3]) + "…」")
        return found

    levels = {}

    def level_of(name):
        if name not in levels:
            levels[name] = level(judged[name])
            if levels[name] != "wrong" and unmeasured(name) and false_headings(name, read_of(name)):
                levels[name] = "wrong"
        return levels[name]

    digital = [n for n, t in truths.items() if t["producer"] != "scan"]
    scan = [n for n, t in truths.items() if t["producer"] == "scan"]
    chosen = choose(digital, quota_digital) + choose(scan, quota_scan)

    def count(names):
        counted = Counter(level_of(n) for n in names)
        return {"all": len(names), "wrong": counted["wrong"], "partial": counted["partial"]}

    stats = {"digital": count(digital), "scan": count(scan), "shown_digital": count([n for n in chosen if n in digital]), "shown_scan": count([n for n in chosen if n in scan])}

    out = []
    for name in chosen:
        truth, verdict = truths[name], judged[name]
        f = truth["features"]
        is_scan = truth["producer"] == "scan"
        item = Case("scan" if is_scan else "pdf", name, TABLE_KIND.get(truth["category"], truth["category"]))
        parts = [PRODUCER[truth["producer"]], "罫線: " + RULES.get(f.get("rules"), str(f.get("rules")))]
        if is_scan:
            parts.append(f"{f.get('dpi')}dpi・{DEGRADE.get(f.get('degrade'), f.get('degrade'))}")
        elif truth["producer"] in ("edge", "word"):
            tagged = any("tagged=" in g and g.endswith("True") for g in verdict["groups"])
            parts.append("タグ付き" if tagged else "タグなし")
        item.conditions = "　".join(parts)
        item.legend = not is_scan
        notes = verdict["notes"]
        item.verdict = level_of(name)
        reads = read_of(name)
        taken = false_headings(name, reads)
        item.judgement = [note_text(n) for n in notes] + ["補足（表以外）: " + r for r in verdict.get("remarks", [])]
        if not item.judgement:
            item.judgement = ["表の検出・行列・結合・セルの文字" + ("" if is_scan or unmeasured(name) else "・見出し") + "がすべて正解と一致"]
        if not notes and short_of(verdict["measures"]):
            item.judgement = ["表の検出と構造は正解と一致。差異: " + "、".join(short_of(verdict["measures"]))] + [j for j in item.judgement if j.startswith("補足")]
        if taken:
            item.judgement = ["値の行を列見出しと読んだ（赤枠）: " + "、".join(taken[:3]) + "。表の検出・行列・セルの文字は正解と一致",
                              "評価スクリプトは複数に分かれて読まれた表の見出しを照合しないため、この資料の生成時に検出した誤り"]
        if not notes and len(reads) > len(truth["tables"]):
            item.judgement.append(f"読み取りはページ・段ごとの断片（{len(reads)} 個）で、連結して正解の {len(truth['tables'])} 表と照合した" + ("。見出しは、列見出しとされた行が正解の見出し行であることだけ確認" if unmeasured(name) and not taken else ""))
        if any(t["kind"] == "form" for t in truth["tables"]) and not is_scan:
            item.judgement.append("帳票（項目名と値）は正解に行見出しの定義がなく、行見出しの色の違いは判定に含まない")
        item.metrics = measures_text(verdict["measures"])
        failing = {int(m.group(1)) for n in notes for m in [re.match(r"table (\d+) ", n)] if m}

        # The original: its first pages.
        with fitz.open(root / "corpus/pdf/docs" / f"{name}.pdf") as doc:
            pages = []
            for n in range(min(doc.page_count, 2)):
                page = doc[n]
                area = None
                if not is_scan:
                    for box in [fitz.Rect(b[:4]) for b in page.get_text("blocks") if b[4].strip()] + [d["rect"] for d in page.get_drawings()]:
                        area = fitz.Rect(box) if area is None else area | box
                area = page.rect if area is None else (area + (-12, -12, 12, 12)) & page.rect
                if n == 0:
                    zoom = (2200 if is_scan else 1300) / max(area.width, area.height)
                pix = page.get_pixmap(matrix=fitz.Matrix(zoom, zoom), clip=area)
                picture = Image.frombytes("RGB", (pix.width, pix.height), pix.samples)
                if is_scan:
                    picture = inked(picture)
                pages.append(picture)
            if doc.page_count > 2:
                item.conditions += f"　（全{doc.page_count}ページのうち先頭2ページを表示）"
        if len(pages) == 2:
            sheet = Image.new("RGB", (pages[0].width + pages[1].width + 24, max(p.height for p in pages)), "white")
            ImageDraw.Draw(sheet).line([pages[0].width + 12, 0, pages[0].width + 12, sheet.height], fill=(170, 170, 170), width=2)
            sheet.paste(pages[0], (0, 0))
            sheet.paste(pages[1], (pages[0].width + 24, 0))
            pages = [sheet]
        item.panels[0] = save(pages[0], work / "panels" / f"pdf-{name}-page", photo=True)

        item.panels[1] = save(stack([truth_grid(t, n + 1, n in failing) for n, t in enumerate(truth["tables"])]), work / "panels" / f"pdf-{name}-truth")

        differences = []
        blocks = compare_tables(truth["tables"], reads, failing, notes, differences=differences)
        if differences:
            item.judgement.append(spelled(differences))
        if reads:
            item.judgement = [j.replace("表として検出されなかった", "正解と文字が半分以上重なる表は読み取られなかった（読み取った表は右のとおり）") for j in item.judgement]
        if not blocks:
            blocks = [Lines([[("表は1つも読み取られなかった", RED)]])]
        item.panels[2] = save(stack(blocks), work / "panels" / f"pdf-{name}-read")
        out.append(item)
    return out, stats


# ---- pictures

EMPHASIS = (("strike", "取消線"), ("underline", "下線"), ("highlight", "マーカー"), ("color", "文字色"))


def mark_label(mark):
    sign = {("checkbox", True): "☑", ("checkbox", False): "☐", ("radio", True): "◉", ("radio", False): "○"}.get((mark.get("kind"), bool(mark.get("checked"))), "?")
    return f"{sign} {mark.get('text') or ''}".strip()


def control_label(control):
    kinds = {"input": "入力欄", "select": "選択欄", "button": "ボタン", "checkbox": "チェック欄", "radio": "ラジオ"}
    words = [w for w in (control.get("label"), control.get("text")) if w]
    return f"{kinds.get(control.get('kind'), control.get('kind'))}: {' / '.join(words)}"


def emphasis_label(item):
    styles = [name for key, name in EMPHASIS if item.get(key)]
    return f"{'・'.join(styles) or '強調'}: {item.get('text') or ''}"


def boxed(truth_items, read_items, label, colour, least=0.3):
    """Boxes for the record and for what was read, the differing ones in red."""
    pairs = pair([t["box"] for t in truth_items], [r["box"] for r in read_items], least)
    back = {j: i for i, j in pairs.items()}
    truth_boxes = [(*t["box"], label(t), colour, False) for t in truth_items]
    read_boxes = []
    for j, item in enumerate(read_items):
        same = j in back and norm(label(truth_items[back[j]])) == norm(label(item))
        read_boxes.append((*item["box"], label(item) if j in back else "余分: " + label(item), colour if same else RED, False))
    for i, item in enumerate(truth_items):
        if i not in pairs:
            read_boxes.append((*item["box"], "未検出: " + label(item), RED, True))
    return truth_boxes, read_boxes


def diff_lines(truth_lines, read_lines):
    """The lines of both sides, the characters the other side lacks in red."""
    a = "".join(norm(t) for t in truth_lines)
    b = "".join(norm(t) for t in read_lines)
    matcher = difflib.SequenceMatcher(None, a, b, autojunk=False)
    keep_a, keep_b = [False] * len(a), [False] * len(b)
    for block in matcher.get_matching_blocks():
        for k in range(block.size):
            keep_a[block.a + k] = keep_b[block.b + k] = True

    def paint(lines, keep):
        out, at = [], 0
        for line in lines:
            parts = []
            for ch in norm(line):
                colour = (20, 20, 20) if keep[at] else RED
                at += 1
                if parts and parts[-1][1] == colour:
                    parts[-1] = (parts[-1][0] + ch, colour)
                else:
                    parts.append((ch, colour))
            out.append(parts or [("", (20, 20, 20))])
        return out

    return paint(truth_lines, keep_a), paint(read_lines, keep_b)


def chart_grids(truth, read):
    span_ = (truth["axis"][1] - truth["axis"][0]) or 1
    cats = truth["categories"]
    want = Grid(len(truth["series"]) + 1, len(cats) + 1, f"種類: {truth['type']}　値の軸: {truth['axis'][0]}〜{truth['axis'][1]}")
    want.put(0, 0, "系列（種類）", "column_header")
    for c, cat in enumerate(cats):
        want.put(0, c + 1, cat, "column_header")
    for r, series in enumerate(truth["series"]):
        want.put(r + 1, 0, f"{series.get('name') or '（名前なし）'}（{series['type']}）", "row_header")
        for c, value in enumerate(series["values"]):
            want.put(r + 1, c + 1, value)
    if not read:
        return want, Lines([[("グラフとして読み取られなかった", RED)]])
    read_series = list(read.get("series", []))
    read_cats = read.get("categories", [])
    extras = [k for k in ("orientation", "stacked", "horizontal") if read.get(k)]
    got = Grid(max(len(read_series), len(truth["series"])) + 1, max(len(read_cats), len(cats)) + 1, f"種類: {read.get('type')}" + "".join(f"　{k}: {read[k]}" for k in extras))
    got.title_wrong = read.get("type") != truth["type"] or read.get("horizontal") != truth.get("horizontal") or read.get("stacked") != truth.get("stacked")
    got.put(0, 0, "系列（種類）", "column_header")
    for c in range(got.cols - 1):
        cat = read_cats[c] if c < len(read_cats) else ""
        got.put(0, c + 1, cat, "column_header", wrong=c >= len(cats) or norm(cat) != norm(cats[c]))

    pairs = pair_by(truth["series"], read_series, lambda t, f: 1.0 if near(t["color"], f.get("color") or "000000", 24) and t["type"] == f.get("type") else 0.0, 1.0)
    rows = [(series, read_series[pairs[i]] if i in pairs else None) for i, series in enumerate(truth["series"])]
    rows += [(None, series) for j, series in enumerate(read_series) if j not in pairs.values()]
    got.rows = len(rows) + 1
    for r, (wanted, series) in enumerate(rows):
        if series is None:
            got.put(r + 1, 0, f"（{wanted.get('name') or '名前なし'} に当たる系列なし）", "row_header", wrong=True)
            for c in range(len(cats)):
                got.put(r + 1, c + 1, "", wrong=True)
            continue
        name = f"{series.get('name') or '（名前なし）'}（{series.get('type')}）"
        bad = wanted is None or norm(series.get("name")) != norm(wanted.get("name")) or series.get("type") != wanted["type"]
        got.put(r + 1, 0, ("余分: " if wanted is None else "") + name, "row_header", wrong=bad)
        for c, value in enumerate(series.get("values", [])):
            if c + 1 >= got.cols:
                break
            bad = wanted is None or c >= len(wanted["values"]) or value is None or abs(value - wanted["values"][c]) > span_ * 0.02
            got.put(r + 1, c + 1, "読めず" if value is None else value, wrong=bad)
    return want, got


def picture_cases(root, run, work, quotas):
    judged = {}
    for line in (root / "reports" / run / "cases.jsonl").read_text(encoding="utf-8").splitlines():
        case = json.loads(line)
        if case["source"] == "pictures":
            judged[case["id"]] = case
    truths = {}
    for path in sorted((root / "corpus/pictures/truth").glob("*.json")):
        truth = json.loads(path.read_text(encoding="utf-8"))
        if truth["id"] in judged:
            truths[truth["id"]] = truth

    def group_of(truth):
        f = truth["features"]
        if truth["category"] == "diagram":
            return "diagram-" + f["template"]
        if truth["category"] == "chart":
            return "chart-" + f["form"]
        return truth["category"]

    def hard(truth):
        score = {"clean": 0, None: 0, "large": 1, "jpeg": 2, "gray": 3, "noise": 3, "blur": 3, "skew": 4, "small": 4}.get(truth.get("degrade"), 0) * 2
        score += min(4, (len(truth.get("shapes", [])) + len(truth.get("connectors", []))) // 4)
        score += min(4, len((truth.get("chart") or {}).get("series", [])))
        for table in truth.get("tables", []):
            score += min(3, len(table["merges"])) + {"none": 3, "zebra": 2, "hlines": 2}.get(table.get("rules"), 0)
        return score

    groups = defaultdict(lambda: {"wrong": [], "right": []})
    for name, truth in truths.items():
        groups[group_of(truth)]["wrong" if judged[name]["notes"] else "right"].append(name)
    stats = {}
    chars = [judged[n]["measures"].get("ocr_chars_r", [0, 0]) for n in truths]
    stats["_chars"] = (sum(c[0] for c in chars), sum(c[1] for c in chars))
    chosen = []
    for key in sorted(groups):
        group = groups[key]
        for part in group.values():
            part.sort(key=lambda n: (-hard(truths[n]), n))
        quota = quotas.get(key, quotas.get(key.split("-")[0], 4))
        # Up to half of a kind's slides are cases read wrongly, the rest the hardest read rightly.
        wrong = group["wrong"][: min(len(group["wrong"]), (quota + 1) // 2)]
        right = group["right"][: quota - len(wrong)]
        stats[key] = {"all": len(group["wrong"]) + len(group["right"]), "wrong": len(group["wrong"]), "partial": sum(1 for n in group["wrong"] + group["right"] if level(judged[n]) == "partial"),
                      "shown": len(wrong) + len(right), "shown_wrong": len(wrong), "shown_partial": sum(1 for n in wrong + right if level(judged[n]) == "partial")}
        chosen += sorted(wrong + right)

    out = []
    for name in chosen:
        truth, verdict = truths[name], judged[name]
        category = truth["category"]
        f = truth["features"]
        item = Case("picture", name, PICTURE_KIND.get(category, category))
        parts = ["画像", DEGRADE.get(truth.get("degrade"), str(truth.get("degrade"))), f"{truth['size'][0]}×{truth['size'][1]}画素"]
        if category == "table":
            parts += [TABLE_KIND.get(f.get("table_kind"), str(f.get("table_kind"))), "罫線: " + RULES.get(f.get("rules"), str(f.get("rules")))]
        if category == "diagram":
            parts.append({"flow": "フローチャート", "pipeline": "横の処理の流れ", "tree": "組織図", "system": "枠で囲んだ構成図", "hub": "中心と周辺"}.get(f["template"], f["template"]))
        if category == "chart":
            parts.append({"bar": "縦棒", "hbar": "横棒", "stacked": "積み上げ", "line": "折れ線", "combo": "棒と折れ線"}.get(f["form"], f["form"]) + f"・{f['series']}系列")
        item.conditions = "　".join(parts)
        notes = verdict["notes"]
        item.verdict = level(verdict)
        item.judgement = [note_text(n) for n in notes] or ["種類の判定と読み取った内容（構造と文字）がすべて正解と一致"]
        if item.verdict == "partial":
            item.judgement = ["種類の判定と構造（表・図形と接続線・グラフの値・チェック欄・部品・強調の検出）は正解と一致。差異: " + "、".join(short_of(verdict["measures"]))]
        item.metrics = measures_text(verdict["measures"])

        source = root / "corpus/pictures/images" / truth["file"]
        item.panels[0] = save(Image.open(source).convert("RGB"), work / "panels" / f"picture-{name}-original", photo=True)

        path = root / "runs" / run / ".arp/changes/pictures" / f"{name}.xlsx" / "extraction.json"
        asset = (json.loads(path.read_text(encoding="utf-8")).get("assets") or [{}])[0] if path.exists() else {}
        picture = asset.get("picture") or {}
        ocr = asset.get("ocr") or {}
        layout = ocr.get("layout") or {"cells": [], "tables": [], "merges": []}
        kind_line = [(f"種類の判定: {picture.get('kind')}", (20, 20, 20) if picture.get("kind") in truth["kind"] else RED)]
        truth_kind = f"種類: {' または '.join(truth['kind'])}"
        positioned = truth.get("boxes", True)
        want = got = None
        photo = False

        if category == "table":
            failing = {0} if any(n.startswith("table") for n in notes) else set()
            want = stack([Lines([truth_kind], size=19, width=30)] + [truth_grid(t, n + 1, n in failing) for n, t in enumerate(truth["tables"])])
            reads = read_tables(layout, "text", None, "")
            # Where only the words of the cells differ, the cells are shown all the same.
            differences = []
            blocks = compare_tables(truth["tables"], reads, failing or {0}, [], soft=not failing, differences=differences)
            if differences:
                item.judgement.append(spelled(differences))
            if reads:
                item.judgement = [j.replace("表として検出されなかった", "正解と文字が半分以上重なる表は読み取られなかった（読み取った表は右のとおり）") for j in item.judgement]
            if not reads:
                blocks.append(Lines([[("表としては読み取られなかった。読み取った文字:", RED)]] + [t for t in (ocr.get("text") or "").splitlines()][:18], size=19, width=30))
            got = stack([Lines([kind_line], size=19, width=30)] + blocks)
        elif category == "chart":
            a, b = chart_grids(truth["chart"], picture.get("chart"))
            want = stack([Lines([truth_kind], size=19, width=30), a])
            got = stack([Lines([kind_line], size=19, width=30), b])
        elif category == "diagram" and positioned:
            shapes, reads = truth["shapes"], picture.get("shapes", [])
            pairs = pair([s["box"] for s in shapes], [s["box"] for s in reads], 0.5)
            back = {j: i for i, j in pairs.items()}
            centre = lambda box: (box[0] + box[2] / 2, box[1] + box[3] / 2)
            by_text = {}
            for i, shape in enumerate(shapes):
                by_text.setdefault(shape["text"], i)
            label = lambda s: f"{s.get('geometry')}「{s.get('text') or ''}」"
            truth_boxes = [(*s["box"], label(s), BLUE, False) for s in shapes]
            truth_links, wanted = [], Counter()
            for link in truth.get("connectors", []):
                i, j = by_text.get(link["from"]), by_text.get(link["to"])
                if i is None or j is None:
                    continue
                truth_links.append(([centre(shapes[i]["box"]), centre(shapes[j]["box"])], link.get("arrow"), GREEN, False))
                wanted[direction(i, j, link.get("arrow"))] += 1
            read_boxes = []
            for j, shape in enumerate(reads):
                same = j in back and shapes[back[j]]["geometry"] == shape.get("geometry") and norm(shapes[back[j]]["text"]) == norm(shape.get("text"))
                read_boxes.append((*shape["box"], label(shape) if j in back else "余分: " + label(shape), BLUE if same else RED, False))
            for i, shape in enumerate(shapes):
                if i not in pairs:
                    read_boxes.append((*shape["box"], "未検出: " + label(shape), RED, True))
            ids = {s.get("id"): n for n, s in enumerate(reads)}
            read_links = []
            for link in picture.get("connectors", []):
                ends = (back.get(ids.get(link.get("from"))), back.get(ids.get(link.get("to"))))
                key = direction(ends[0], ends[1], link.get("arrow")) if None not in ends else None
                good = key is not None and wanted[key] > 0
                if good:
                    wanted[key] -= 1
                points = link.get("points") or []
                if len(points) >= 2:
                    read_links.append((points, link.get("arrow"), GREEN if good else RED, False))
            for key, n in wanted.items():
                for _ in range(n):
                    i, j, arrow = key
                    read_links.append(([centre(shapes[i]["box"]), centre(shapes[j]["box"])], arrow, RED, True))
            want = stack([Lines([truth_kind], size=19, width=30), overlay(source, truth_boxes, truth_links)], gap=4)
            got = stack([Lines([kind_line], size=19, width=30), overlay(source, read_boxes, read_links)], gap=4)
            photo = True
            item.judgement.append("図の見方: 青枠＝図形、緑線＝接続線。赤＝正解と違うもの（破線は読み取られなかったもの）")
        elif category == "diagram":
            arrows = {"to": "→", "from": "←", "both": "↔"}

            def link_key(a, b, arrow):
                a, b = norm(a), norm(b)
                if arrow == "from":
                    a, b, arrow = b, a, "to"
                return (a, b, "to") if arrow == "to" else (*sorted((a, b)), arrow or "none")

            lines = [truth_kind, "（傾けた画像のため位置ではなく文字で対応付ける）"] + [f"図形 {s['geometry']}「{s['text']}」" for s in truth["shapes"]]
            lines += [f"接続 「{c['from']}」{arrows.get(c.get('arrow'), '―')}「{c['to']}」" for c in truth.get("connectors", [])]
            want = Lines(lines, size=20, width=30)
            reads = picture.get("shapes", [])
            texts = {s.get("id"): s.get("text") or "" for s in reads}

            def recorded(text):
                # As the evaluation does: a shape is known by the nearest recorded text.
                best = max(truth["shapes"], key=lambda t: difflib.SequenceMatcher(None, norm(t["text"]), norm(text)).ratio(), default=None)
                near_enough = best is not None and difflib.SequenceMatcher(None, norm(best["text"]), norm(text)).ratio() >= 0.6
                return best["text"] if near_enough else text

            left_shapes = Counter((s["geometry"], norm(s["text"])) for s in truth["shapes"])
            left_links = Counter(link_key(c["from"], c["to"], c.get("arrow")) for c in truth.get("connectors", []))
            lines = [kind_line]
            for shape in reads:
                key = (shape.get("geometry"), norm(shape.get("text")))
                good = left_shapes[key] > 0
                left_shapes[key] -= int(good)
                lines.append([(f"図形 {shape.get('geometry')}「{shape.get('text') or ''}」", (20, 20, 20) if good else RED)])
            for link in picture.get("connectors", []):
                key = link_key(recorded(texts.get(link.get("from"), "?")), recorded(texts.get(link.get("to"), "?")), link.get("arrow"))
                good = left_links[key] > 0
                left_links[key] -= int(good)
                lines.append([(f"接続 「{texts.get(link.get('from'), '?')}」{arrows.get(link.get('arrow'), '―')}「{texts.get(link.get('to'), '?')}」", (20, 20, 20) if good else RED)])
            lines += [[(f"未検出: 図形 {g}「{t}」", RED)] for (g, t), n in left_shapes.items() for _ in range(max(0, n))]
            lines += [[(f"未検出: 接続 「{a_}」{arrows.get(arrow, '―')}「{b_}」", RED)] for (a_, b_, arrow), n in left_links.items() for _ in range(max(0, n))]
            got = Lines(lines, size=20, width=30)
            item.judgement.append("赤い行: 正解と種類・文字が違う図形、両端か向きが違う接続線、読み取られなかった正解（接続線の両端は近い文字の図形に対応付ける）")
        elif category in ("marks", "screen", "emphasis") and positioned:
            truth_boxes, read_boxes = [], []
            for key, label, colour in (("controls", control_label, BLUE), ("marks", mark_label, GREEN), ("emphasis", emphasis_label, (128, 0, 128))):
                if truth.get(key) or picture.get(key):
                    a, b = boxed(truth.get(key, []), picture.get(key, []), label, colour)
                    truth_boxes += a
                    read_boxes += b
            want = stack([Lines([truth_kind], size=19, width=30), overlay(source, truth_boxes)], gap=4)
            got = stack([Lines([kind_line], size=19, width=30), overlay(source, read_boxes)], gap=4)
            photo = True
            item.judgement.append("図の見方: 枠とラベル＝検出した項目。赤＝正解と違うもの（破線は読み取られなかったもの）")
        elif category in ("marks", "screen", "emphasis"):
            lines = [truth_kind] + [control_label(c) for c in truth.get("controls", [])] + [mark_label(m) for m in truth.get("marks", [])] + [emphasis_label(e) for e in truth.get("emphasis", [])]
            want = Lines(lines, size=20, width=30)
            left_over = Counter(norm(line) for line in lines[1:])
            lines = [kind_line]
            for label in [control_label(c) for c in picture.get("controls", [])] + [mark_label(m) for m in picture.get("marks", [])] + [emphasis_label(e) for e in picture.get("emphasis", [])]:
                good = left_over[norm(label)] > 0
                left_over[norm(label)] -= int(good)
                lines.append([(label, (20, 20, 20) if good else RED)])
            got = Lines(lines, size=20, width=30)
        elif category == "text":
            a, b = diff_lines([t["text"] for t in truth["texts"]], (ocr.get("text") or "").splitlines())
            want = Lines([truth_kind] + a, size=20, width=30)
            got = Lines([kind_line] + b, size=20, width=30)
            item.judgement.append("赤い字: 正解側は読み取りに無い字、読み取り側は正解に無い字")
        else:
            want = Lines([truth_kind, "文字・表・図形・グラフは描かれていない"], size=20, width=30)
            found = [f"{name_}: {len(picture[key])} 個" for key, name_ in (("shapes", "図形"), ("connectors", "接続線"), ("marks", "チェック欄"), ("controls", "画面部品"), ("emphasis", "強調")) if picture.get(key)]
            if picture.get("chart"):
                found.append("グラフ: あり")
            text = (ocr.get("text") or "").strip()
            got = Lines([kind_line] + (found or ["図形・グラフなどの検出: なし"]) + ([f"読み取った文字: {text[:120]}"] if text else ["読み取った文字: なし"]), size=20, width=30)
        if category != "text":
            read_text = norm(ocr.get("text") or "")
            unread = [t["text"] for t in truth["texts"] if norm(t["text"]) and norm(t["text"]) not in read_text]
            if unread:
                item.judgement.append("そのままの形では読み取れなかった文字列: " + "、".join(f"「{t[:14]}」" for t in unread[:5]) + (f" ほか {len(unread) - 5} 個" if len(unread) > 5 else ""))
        extra = []
        for key, word in (("shapes", "図形"), ("marks", "チェック欄"), ("controls", "画面部品"), ("emphasis", "強調")):
            if key not in truth and picture.get(key):
                extra.append(f"{word} {len(picture[key])} 個" + "".join(f"「{(i.get('text') or i.get('label') or '')[:8]}」" for i in picture[key][:3]))
        if "chart" not in truth and picture.get("chart"):
            extra.append("グラフ")
        if extra:
            item.judgement.append("描かれていないものの検出: " + "、".join(extra))
        item.panels[1] = save(want if isinstance(want, Image.Image) else want.render(), work / "panels" / f"picture-{name}-truth", photo)
        item.panels[2] = save(got if isinstance(got, Image.Image) else got.render(), work / "panels" / f"picture-{name}-read", photo)
        out.append(item)
    return out, stats


def level(verdict):
    """wrong: the evaluation names a mismatch of structure. partial: the
    structure agrees but some measure (the words read, mostly) falls short."""
    if verdict["notes"]:
        return "wrong"
    return "partial" if short_of(verdict["measures"]) or verdict.get("remarks") else "ok"


def direction(i, j, arrow):
    if arrow == "from":
        return (j, i, "to")
    if arrow == "to":
        return (i, j, "to")
    return (min(i, j), max(i, j), arrow or "none")


# ---------------------------------------------------------------- the deck

VERDICT = {
    "ok": ("✓ 正解", "1E7B34"),
    "wrong": ("✗ 誤り", "C00000"),
    "partial": ("△ 構造は正解・文字等に差異", "B26B00"),
    "limit": ("✗ 誤り（既知の限界）", "C00000"),
    "ambiguous": ("◇ 解釈が分かれる", "7F6000"),
}
SECTION = {"excel": ("Excelの表構造", "2F5597"), "pdf": ("PDFの表構造", "7030A0"), "scan": ("画像PDFの表構造", "9E480E"), "picture": ("画像解析", "00707A")}


class Deck:
    def __init__(self):
        self.deck = Presentation()
        self.deck.slide_width, self.deck.slide_height = Inches(13.333), Inches(7.5)
        self.blank = self.deck.slide_layouts[6]

    def slide(self):
        return self.deck.slides.add_slide(self.blank)

    @staticmethod
    def run(paragraph, text, size, bold=False, colour="202020"):
        run = paragraph.add_run()
        run.text = text
        run.font.size, run.font.bold, run.font.name = Pt(size), bold, FACE
        run.font.color.rgb = RGBColor.from_string(colour)
        props = run._r.get_or_add_rPr()
        for tag in ("a:ea", "a:cs"):
            element = props.makeelement(qn(tag), {"typeface": FACE})
            props.append(element)
        return run

    def text(self, slide, x, y, w, h, lines, size=12, bold=False, colour="202020", fill=None, align=PP_ALIGN.LEFT, anchor=MSO_ANCHOR.TOP):
        """lines: texts, or lists of (text, colour) parts."""
        box = slide.shapes.add_shape(MSO_SHAPE.RECTANGLE, Inches(x), Inches(y), Inches(w), Inches(h)) if fill else slide.shapes.add_textbox(Inches(x), Inches(y), Inches(w), Inches(h))
        if fill:
            box.fill.solid()
            box.fill.fore_color.rgb = RGBColor.from_string(fill)
            box.line.fill.background()
            box.shadow.inherit = False
        frame = box.text_frame
        frame.word_wrap = True
        frame.vertical_anchor = anchor
        frame.margin_left = frame.margin_right = Inches(0.06)
        frame.margin_top = frame.margin_bottom = Inches(0.03)
        for n, line in enumerate([lines] if isinstance(lines, str) else lines):
            paragraph = frame.paragraphs[0] if n == 0 else frame.add_paragraph()
            paragraph.alignment = align
            for part, part_colour in [(line, colour)] if isinstance(line, str) else line:
                self.run(paragraph, part, size, bold, part_colour if isinstance(part_colour, str) else "%02X%02X%02X" % tuple(part_colour))
        return box

    def picture(self, slide, path, x, y, w, h):
        with Image.open(path) as image:
            pw, ph = image.size
        ratio = min(w / pw, h / ph)
        # A small table is not blown up beyond a readable size.
        ratio = min(ratio, 1 / 110)
        width, height = pw * ratio, ph * ratio
        slide.shapes.add_picture(str(path), Inches(x + (w - width) / 2), Inches(y), Inches(width), Inches(height))

    def frame(self, slide, x, y, w, h):
        box = slide.shapes.add_shape(MSO_SHAPE.RECTANGLE, Inches(x), Inches(y), Inches(w), Inches(h))
        box.fill.background()
        box.line.color.rgb = RGBColor.from_string("BFBFBF")
        box.line.width = Pt(0.75)
        box.shadow.inherit = False

    def case(self, case, number, total):
        slide = self.slide()
        name, colour = SECTION[case.section]
        self.text(slide, 0.3, 0.2, 1.9, 0.42, name, 13, True, "FFFFFF", fill=colour, align=PP_ALIGN.CENTER, anchor=MSO_ANCHOR.MIDDLE)
        heading = f"{case.name}　{case.title}"
        self.text(slide, 2.3, 0.14, 7.6, 0.5, heading, 20 if len(heading) <= 28 else 15 if len(heading) <= 40 else 12, True, anchor=MSO_ANCHOR.MIDDLE)
        label, verdict_colour = VERDICT[case.verdict]
        self.text(slide, 10.0, 0.2, 3.03, 0.42, label, 14, True, "FFFFFF", fill=verdict_colour, align=PP_ALIGN.CENTER, anchor=MSO_ANCHOR.MIDDLE)
        self.text(slide, 0.3, 0.68, 12.7, 0.3, case.conditions, 11, colour="595959")
        heads = ("問題（原本）", "正解", "ARP4の読み取り")
        top, height, width, gap = 1.05, 4.75, 4.11, 0.2
        row_h, row_w = 1.6, 11.35
        sizes = []
        for panel in case.panels:
            if isinstance(panel, Path):
                with Image.open(panel) as image:
                    sizes.append(image.size)
        wide = False
        if len(sizes) == 3:
            # Wide pictures are set one above another when that shows them larger.
            across = [min((width - 0.12) / w, (height - 0.14) / h, 1 / 110) for w, h in sizes]
            down = [min(row_w / w, (row_h - 0.1) / h, 1 / 110) for w, h in sizes]
            wide = down[0] > across[0] * 1.1 and all(d >= a * 0.9 for d, a in zip(down, across))
        for n in range(3):
            panel = case.panels[n]
            if wide:
                y0 = top + n * (row_h + 0.035)
                self.text(slide, 0.3, y0, 1.25, row_h, heads[n], 12, True, "FFFFFF", fill="404040", anchor=MSO_ANCHOR.MIDDLE, align=PP_ALIGN.CENTER)
                self.frame(slide, 1.55, y0, 11.48, row_h)
                if panel is not None:
                    self.picture(slide, panel, 1.6, y0 + 0.05, row_w, row_h - 0.1)
                continue
            x = 0.3 + n * (width + gap)
            if isinstance(case.panels[1], list):
                # A list of checks takes less room than the two pictures beside it.
                x, width = ((0.3, 4.85), (5.3, 2.73), (8.18, 4.85))[n]
            self.text(slide, x, top, width, 0.3, heads[n], 12, True, "FFFFFF", fill="404040", anchor=MSO_ANCHOR.MIDDLE)
            self.frame(slide, x, top + 0.3, width, height)
            if panel is None:
                continue
            if isinstance(panel, list):
                size = 11 if len(panel) <= 8 else 10 if len(panel) <= 11 else 9
                self.text(slide, x + 0.05, top + 0.38, width - 0.1, height - 0.15, panel, size)
            else:
                self.picture(slide, panel, x + 0.06, top + 0.37, width - 0.12, height - 0.14)
        y = top + 0.3 + height + 0.08
        lines = [[("判定　", "202020"), (label, verdict_colour)]] + ["・" + j for j in case.judgement[:6]]
        if case.metrics:
            lines.append([("指標（正しかった数/対象の数）　" + case.metrics, "595959")])
        size = 10.5 if sum(len(str(l)) for l in lines) < 300 and len(lines) <= 4 else 9 if len(lines) <= 5 else 8
        self.text(slide, 0.3, y, 10.4, 7.45 - y, lines, size)
        if case.legend:
            self.text(slide, 10.75, y, 2.3, 0.9, [
                [("■", "5B9BD5"), ("列見出し ", "595959"), ("■", "70AD47"), ("行見出し", "595959")],
                [("□", "7F7F7F"), ("値 ", "595959"), ("■", "A6A6A6"), ("本文 ", "595959"), ("■", "F4B183"), ("未分類", "595959")],
                [("□", "C00000"), ("赤＝正解と違う箇所", "595959")],
            ], 9)
        self.text(slide, 11.6, 7.18, 1.6, 0.25, f"{number} / {total}", 9, colour="7F7F7F", align=PP_ALIGN.RIGHT)

    def title(self, heading, lines, band="1F3864", height=1.5, size=16):
        slide = self.slide()
        self.text(slide, 0, 0, 13.333, height, "　" + heading, 30 if height > 1 else 24, True, "FFFFFF", fill=band, anchor=MSO_ANCHOR.MIDDLE)
        if lines:
            self.text(slide, 0.6, height + 0.3, 12.1, 7.2 - height, lines, size)
        return slide

    def table(self, slide, x, y, w, rows, widths, size=12):
        shape = slide.shapes.add_table(len(rows), len(rows[0]), Inches(x), Inches(y), Inches(w), Inches(0.36 * len(rows)))
        table = shape.table
        total = sum(widths)
        for c, part in enumerate(widths):
            table.columns[c].width = Emu(int(Inches(w) * part / total))
        for r, row in enumerate(rows):
            for c, value in enumerate(row):
                cell = table.cell(r, c)
                cell.text = ""
                paragraph = cell.text_frame.paragraphs[0]
                paragraph.alignment = PP_ALIGN.LEFT if c == 0 else PP_ALIGN.RIGHT
                self.run(paragraph, str(value), size, r == 0, "FFFFFF" if r == 0 else "202020")
                cell.fill.solid()
                cell.fill.fore_color.rgb = RGBColor.from_string("404040" if r == 0 else "FFFFFF" if r % 2 else "F2F2F2")
        return shape


def percent(part, whole):
    return f"{part / whole * 100:.1f}%" if whole else "–"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--hard-cases", type=Path, required=True)
    parser.add_argument("--evaluation", type=Path, required=True)
    parser.add_argument("--run", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--work", type=Path)
    parser.add_argument("--excel-reads", type=int, default=40, help="how many of the Excel cases read rightly to show (those not read rightly are all shown)")
    parser.add_argument("--pdf", type=int, default=30)
    parser.add_argument("--scan", type=int, default=16)
    parser.add_argument("--date", default="")
    parser.add_argument("--revision", default="")
    args = parser.parse_args()
    work = args.work or args.out.parent / "work"
    root = args.evaluation
    quotas = {"table": 20, "diagram": 5, "chart": 4, "marks": 6, "screen": 6, "emphasis": 6, "text": 5, "photo": 3, "blank": 1}

    excel, excel_stats = excel_cases(args.hard_cases, work, args.excel_reads)
    pdf, pdf_stats = pdf_cases(root, args.run, work, args.pdf, args.scan)
    pictures, picture_stats = picture_cases(root, args.run, work, quotas)
    record = json.loads((root / "runs" / args.run / "run.json").read_text(encoding="utf-8"))

    deck = Deck()
    built = "　".join(p for p in (record.get("arp4", ""), args.revision and f"リビジョン {args.revision}", args.date) if p)
    deck.title("ARP4 の読み取り精度 ― 難しい表と画像の事例集", [
        "表の構造推定（Excel・PDF）と画像解析（表・図・グラフ・画面・チェック欄など）について、",
        "難しい検体を1件1ページで示します。各ページは「問題」「正解」「ARP4の読み取り」「判定」からなります。",
        "",
        "・ARP4 が原本から機械的に読み取った結果そのものです。LLMやAgentによる補正は入っていません。",
        "・正しく読めた事例だけでなく、誤って読んだ事例・既知の限界も載せています。",
        "・事例は規則で機械的に選び、スライドもスクリプトで生成しています（build/accuracy_slides）。",
        "",
        built,
    ])
    deck.title("各ページの見方", [
        [("左: 問題（原本）", "202020")],
        "　Excelのシート（Excelで印刷した見た目）、PDFのページ、または画像そのもの。",
        [("中: 正解", "202020")],
        "　Excel: 人が読むと成り立つ事柄の検査項目（どの範囲が1つの表か、どのセルが見出しか、値がどの見出しに属すか）。",
        "　PDF・画像: 検体を作るときに決めた内容（表のセル・結合・見出し、図形と接続線、グラフの値、チェックの有無）。",
        [("右: ARP4の読み取り", "202020")],
        "　表はセルを役割で色分け（青＝列見出し、緑＝行見出し、白＝値、灰＝本文）。Excelは表ごとに紺色の枠。",
        "　正解と違う箇所は赤（赤いセル・赤枠・赤い字、破線は読み取られなかったもの）。",
        [("下: 判定", "202020")],
        [("　✓ 正解", "1E7B34"), ("　構造も文字もすべて正解と一致　　", "202020"), ("△", "B26B00"), ("　構造は一致、文字の誤読など一部の指標に差異　　", "202020"), ("✗ 誤り", "C00000"), ("　構造が1つでも不一致", "202020")],
        [("　✗ 誤り（既知の限界）", "C00000"), ("　配置だけでは人の読みに届かないと分かっているExcelの検体　　", "202020"), ("◇ 解釈が分かれる", "7F6000"), ("　妥当な読みが複数ある検体", "202020")],
        "",
        "注意: 検体はすべて内容を決めてから生成した合成データです。実務資料一般の正解率を示すものではありません。",
        "　　　また事例は難しいものと誤ったものに偏らせて選んでいます。全体の数は次ページの表を見てください。",
    ], height=1.0, size=13.5)

    slide = deck.title("全体の件数と、この資料に載せた件数", [], height=0.9)
    rows = [["対象", "検体の全数", "✓ 完全一致", "△ 差異あり", "✗ 誤り", "✓ の割合", "✓＋△ の割合", "掲載", "掲載 △", "掲載 ✗"]]
    a, s = excel_stats["all"], excel_stats["shown"]
    total = sum(a.values())
    rows.append(["Excel 難ケース（表構造）※", total, a["reads"], f"◇ {a['ambiguous']}", a["limit"], percent(a["reads"], total), percent(a["reads"] + a["ambiguous"], total), sum(s.values()), f"◇ {s['ambiguous']}", s["limit"]])
    for key, name in (("digital", "PDF の表（文字を持つPDF）"), ("scan", "画像PDFの表（OCRで読む）")):
        whole, shown = pdf_stats[key], pdf_stats["shown_" + key]
        rows.append([name, whole["all"], whole["all"] - whole["wrong"] - whole["partial"], whole["partial"], whole["wrong"], percent(whole["all"] - whole["wrong"] - whole["partial"], whole["all"]),
                     percent(whole["all"] - whole["wrong"], whole["all"]), shown["all"], shown["partial"], shown["wrong"]])
    names = {"table": "画像: 表", "text": "画像: 文章", "emphasis": "画像: 強調のある文", "marks": "画像: チェック欄", "screen": "画像: 画面", "photo": "画像: 写真", "blank": "画像: 空白",
             "diagram-flow": "画像: 図（フローチャート）", "diagram-pipeline": "画像: 図（処理の流れ）", "diagram-tree": "画像: 図（組織図）", "diagram-system": "画像: 図（構成図）", "diagram-hub": "画像: 図（中心と周辺）",
             "chart-bar": "画像: グラフ（縦棒）", "chart-hbar": "画像: グラフ（横棒）", "chart-stacked": "画像: グラフ（積み上げ）", "chart-line": "画像: グラフ（折れ線）", "chart-combo": "画像: グラフ（棒と折れ線）"}
    chars = picture_stats.pop("_chars")
    for key in sorted(picture_stats, key=lambda k: list(names).index(k) if k in names else 99):
        g = picture_stats[key]
        rows.append([names.get(key, key), g["all"], g["all"] - g["wrong"] - g["partial"], g["partial"], g["wrong"], percent(g["all"] - g["wrong"] - g["partial"], g["all"]), percent(g["all"] - g["wrong"], g["all"]),
                     g["shown"], g["shown_partial"], g["shown_wrong"]])
    deck.text(slide, 0.5, 1.02, 12.3, 0.9, [
        "・✗ 誤り＝表・図形・グラフの値などの構造に正解と違う点が1つでもある検体。△ 差異あり＝構造は正解だが、文字の誤読・本文の段落の扱いなど、どれかの指標が満点でない検体。✓＝すべて一致。",
        f"・画像全体では、描いた文字の {percent(chars[0], chars[1])} を読み取りました。△ の多くは1〜数字の誤読です。PDFは表を含み図を含まない検体、画像は全検体が対象です。",
        f"※ Excel 難ケースは回帰テストの検体で、✓ は現行の実装が各検体の検査項目をすべて満たすことをテストで確認したものです（未知の資料での割合ではありません）。◇＝解釈が分かれる、✗＝既知の限界。書式・非表示・図形の抽出だけを検査する {excel_stats['outside']} 件は表構造を示さないため対象外。",
    ], 10)
    shape = deck.table(slide, 0.5, 1.95, 12.3, rows, [3.6, 1.2, 1.2, 1.2, 1.0, 1.1, 1.4, 0.9, 0.9, 0.9], size=9.5)
    for row in shape.table.rows:
        row.height = Inches(0.245)
    for row in shape.table.rows:
        for cell in row.cells:
            cell.margin_top = cell.margin_bottom = Inches(0.015)

    sections = [
        ("excel", "Excelの表構造 ― 難ケース", excel, [
            "セルの値・結合・罫線・塗り・太字といった配置だけから、どこが表で、どのセルが見出しかを推定します。",
            "検体は、配置だけで読む仕組みが誤りやすい形を集めたものです（隣接する表、見出しのない表、入れ子、帳票、方眼紙など）。",
            "中央の「正解」は検査項目の一覧、右は ARP4 が推定した表の範囲（紺色の枠）と各セルの役割です。",
        ]),
        ("pdf", "PDFの表構造", [c for c in pdf if c.section == "pdf"], [
            "文字を持つPDFから、ページ上の文字と線の位置をもとに表・結合セル・見出しを復元します。",
            "罫線のない表、縞模様だけの表、合計行の結合、横に並ぶ表、ページをまたぐ表など、難しい条件の検体を優先して選んでいます。",
        ]),
        ("scan", "画像PDFの表構造（OCR）", [c for c in pdf if c.section == "scan"], [
            "文字情報を持たない画像だけのPDF（スキャン相当。ノイズ・ぼかし・傾き・低コントラスト・JPEG劣化あり）を OCR で読み、表を復元します。",
            "表のセルに文字の誤読が1字でもあれば「誤り」です。画像から読んだ表には見出しの役割を付けないため、読み取り側に色分けはありません。",
        ]),
        ("picture", "画像解析", pictures, [
            "ブックに貼り付けられた画像から、種類の判定、文字（OCR）、表、図形と接続線、グラフの値、チェック欄、画面部品、強調を読み取ります。",
            "各種類について、誤って読んだ事例（最大で半数）と、劣化の強い・要素の多い正解事例を選んでいます。",
            "画像から読んだ表には見出しの役割を付けないため、読み取り側に色分けはありません。",
        ]),
    ]
    total = sum(len(cases) for _, _, cases, _ in sections)
    number = 0
    for key, heading, cases, lines in sections:
        if not cases:
            continue
        wrong = sum(1 for c in cases if c.verdict in ("wrong", "limit"))
        partial = sum(1 for c in cases if c.verdict in ("partial", "ambiguous"))
        between = "解釈が分かれる" if key == "excel" else "構造は正解・文字等に差異"
        deck.title(heading, lines + ["", f"このセクションの事例: {len(cases)} 件（正解 {len(cases) - wrong - partial} 件、{between} {partial} 件、誤り {wrong} 件）"], band=SECTION[key][1])
        for case in cases:
            number += 1
            deck.case(case, number, total)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    deck.deck.save(args.out)
    print(args.out, "slides", len(deck.deck.slides), "cases", total)


if __name__ == "__main__":
    main()
