"""Makes the pictures of the second hold-out corpus: pictures of other
makes, looks, words and kinds than those of gen_pictures.py (drawn with
Pillow) and gen_holdout_pictures.py (HTML in Edge, matplotlib charts, charts
of Excel, diagrams of PowerPoint, the wallpapers of Windows), each with a
record of what it shows in the form evaluate.py reads, and a workbook that
holds the picture so ARP imports it.

    python build/structure_evaluation/gen_holdout2_pictures.py OUT [--only MAKER] [--scale F]
        [--node-modules DIR] [--pydeps DIR] [--chrome EXE]

Makers (the first word of an ID, and `features.maker`):
    qt        widgets of Qt (PySide6) grabbed off screen: forms, dialogs,
              tables, boxes to tick, a document view (holdout2_qt.py)
    chrome    HTML shown by headless Chrome (holdout2_browser.py): tables of
              looks and kinds of their own, receipts, cards, posters,
              upright Japanese, slides, terminals, signs of several
              scripts, memos; words marked and boxes ticked as if by pen
    mermaid   flow charts and state diagrams laid out by mermaid
    rough     diagrams drawn as if by hand with rough.js
    nx        graphs laid out by networkx, drawn with curved arrows
    chartjs   charts of Chart.js
    echarts   charts of ECharts, and graphs not read as values (`graphic`)
    art       photographs and renderings (the samples of matplotlib, scenes
              made here), drawn graphics, and blank pictures

writes OUT/pictures/images/ID.png (or .jpg), OUT/pictures/truth/ID.json and
OUT/pictures/docs/ID.xlsx; what the makers need on the way stands in
OUT/pictures/build. Every picture is made from its ID alone
(random.Random("holdout2/" + ID)).

Needs Pillow, numpy, OpenCV, matplotlib, networkx, openpyxl and the Windows
fonts; Chrome and Node with puppeteer-core, mermaid, roughjs, chart.js,
chartjs-plugin-datalabels and echarts in a node_modules folder
(--node-modules, or HOLDOUT2_NODE_MODULES); PySide6 (importable, or in a
`pip --target` folder named by --pydeps or HOLDOUT2_PYDEPS).
"""

import argparse
import gzip
import io
import json
import math
import os
import random
import subprocess
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

sys.path.insert(0, str(Path(__file__).parent))
import holdout2_browser as hb  # noqa: E402
import holdout2_words_pictures as w  # noqa: E402

FONT_DIR = "C:/Windows/Fonts/"
CHROME = "C:/Program Files/Google/Chrome/Application/chrome.exe"

# How a finished picture may be spoiled, by what must still be told of it:
# `colour` keeps the colours a record names.
SPOILS = ["lowjpeg", "webp", "moire", "photo", "glare", "shadow", "fringe", "border", "titlebar"]
POOLS = {
    "plain": ["clean"] * 11 + SPOILS,
    "screen": ["clean"] * 11 + ["lowjpeg", "webp", "moire", "moire", "glare", "shadow", "fringe", "fringe", "photo"],
    "colour": ["clean"] * 12 + ["lowjpeg", "lowjpeg", "webp", "fringe", "fringe", "border", "border", "titlebar"],
    "diagram": ["clean"] * 12 + ["lowjpeg", "webp", "moire", "photo", "glare", "shadow", "fringe", "border"],
    "clean": ["clean"],
}
# What changes the colours of a picture: the fills of shapes are not told of such a picture.
RECOLOURING = {"moire", "photo", "glare", "shadow"}


def map_boxes(node, change):
    if isinstance(node, dict):
        for key, value in node.items():
            if key == "box" and isinstance(value, list) and len(value) == 4:
                node[key] = [round(n) for n in change(value)]
            else:
                map_boxes(value, change)
    elif isinstance(node, list):
        for value in node:
            map_boxes(value, change)


def font(file, size):
    return ImageFont.truetype(FONT_DIR + file, size)


def titled(image, truth, title, rng, zoom):
    """The picture in the frame of a window: a bar with its title and the three buttons."""
    bar = round(30 * zoom)
    look = rng.choice(["light", "light", "white", "dark", "accent"])
    ground, ink = {"light": ("#f3f3f3", "#1b1b1b"), "white": ("#ffffff", "#1b1b1b"), "dark": ("#202020", "#f2f2f2"), "accent": (rng.choice(["#0078d4", "#2b579a", "#217346", "#7719aa"]), "#ffffff")}[look]
    out = Image.new("RGB", (image.width + 2, image.height + bar + 1), "#8a8a8a" if look != "dark" else "#3c3c3c")
    draw = ImageDraw.Draw(out)
    draw.rectangle((1, 1, out.width - 2, bar - 1), fill=ground)
    out.paste(image, (1, bar))
    face = font("YuGothM.ttc", max(13, round(12.5 * zoom)))
    x = round(12 * zoom)
    if rng.random() < 0.6:
        side = round(14 * zoom)
        draw.rectangle((x, (bar - side) // 2, x + side, (bar - side) // 2 + side), fill=rng.choice(["#e8a33d", "#3d8fe8", "#5cb85c", "#d9534f"]))
        x += side + round(8 * zoom)
    box = draw.textbbox((x, bar // 2), title, font=face, anchor="lm")
    draw.text((x, bar // 2), title, font=face, fill=ink, anchor="lm")
    unit, y = round(46 * zoom), bar // 2
    for n, sign in enumerate(("close", "full", "low")):
        cx, half = out.width - 1 - unit * n - unit // 2, round(5 * zoom)
        if sign == "close":
            draw.line((cx - half, y - half, cx + half, y + half), fill=ink, width=1)
            draw.line((cx - half, y + half, cx + half, y - half), fill=ink, width=1)
        elif sign == "full":
            draw.rectangle((cx - half, y - half, cx + half, y + half), outline=ink, width=1)
        else:
            draw.line((cx - half, y, cx + half, y), fill=ink, width=1)
    map_boxes(truth, lambda b: [b[0] + 1, b[1] + bar, b[2], b[3]])
    truth.setdefault("texts", []).append({"text": title, "role": "window", "box": [box[0], box[1], box[2] - box[0], box[3] - box[1]]})
    return out


def desk(rng, width, height):
    """The top of a desk: a ground of one tone with a grain along it."""
    base = np.array(rng.choice([(150, 111, 74), (96, 72, 54), (188, 170, 150), (70, 78, 86), (205, 198, 186)]), dtype=float)
    noise = np.random.default_rng(rng.randrange(1 << 30))
    grain = noise.normal(0, 1, (height, 1)).repeat(width, axis=1)
    grain = np.asarray(Image.fromarray(((grain * 30) + 128).clip(0, 255).astype("uint8")).filter(ImageFilter.GaussianBlur(2)), dtype=float) - 128
    fine = noise.normal(0, 4, (height, width))
    return (base[None, None, :] + (grain * 0.5 + fine)[:, :, None]).clip(0, 255)


def spoil(image, truth, kind, rng, small):
    """Spoils the picture; gives it, the suffix of its file and how to save it."""
    import cv2

    suffix, more = "png", {}
    least = min(1.0, 13.5 / max(small, 1))  # no text gets smaller than about 13 pixels
    a = np.asarray(image).astype(float)
    height, width = a.shape[:2]
    if kind == "lowjpeg":
        k = max(rng.uniform(0.7, 0.88), least)
        image = image.resize((round(width * k), round(height * k)), Image.LANCZOS)
        map_boxes(truth, lambda b: [v * k for v in b])
        suffix, more = "jpg", {"quality": rng.randrange(20, 35)}
    elif kind == "webp":
        k = max(rng.uniform(0.8, 1.0), least)
        image = image.resize((round(width * k), round(height * k)), Image.LANCZOS)
        map_boxes(truth, lambda b: [v * k for v in b])
        held = io.BytesIO()
        image.save(held, "WEBP", quality=rng.randrange(4, 15))
        image = Image.open(io.BytesIO(held.getvalue())).convert("RGB")
    elif kind == "moire":
        # A screen photographed: its grid of dots beats against that of the camera.
        yy, xx = np.mgrid[0:height, 0:width].astype(float)
        angle, period, amp = math.radians(rng.uniform(2, 7)), rng.uniform(2.6, 3.4), rng.uniform(0.09, 0.15)
        other = period * rng.uniform(1.05, 1.1)
        for c in range(3):
            shift = c * 2 * math.pi / 3
            beat = np.sin(2 * math.pi * (xx * math.cos(angle) + yy * math.sin(angle)) / period + shift) * np.sin(2 * math.pi * xx / other)
            a[:, :, c] *= 1 + amp * beat
        lit = 1 - 0.18 * (((xx - width * rng.uniform(0.3, 0.7)) / width) ** 2 + ((yy - height * rng.uniform(0.3, 0.7)) / height) ** 2)
        a = a * lit[:, :, None] * np.array([0.96, 0.98, 1.0])
        image = Image.fromarray(a.clip(0, 255).astype("uint8")).filter(ImageFilter.GaussianBlur(0.6))
    elif kind == "photo":
        # A printed sheet photographed on a desk: seen at a slant, lit from one side, with a shadow about it.
        margin = round(max(width, height) * rng.uniform(0.05, 0.09))
        full_w, full_h = width + 2 * margin, height + 2 * margin
        j = lambda: rng.uniform(-0.035, 0.035)
        corners = np.float32([[0, 0], [width, 0], [width, height], [0, height]])
        target = np.float32([[margin + x + j() * width, margin + y + j() * height] for x, y in corners])
        m = cv2.getPerspectiveTransform(corners, target)
        sheet = cv2.warpPerspective(a.astype("float32"), m, (full_w, full_h), flags=cv2.INTER_CUBIC)
        mask = cv2.warpPerspective(np.ones((height, width), dtype="float32"), m, (full_w, full_h), flags=cv2.INTER_LINEAR)
        ground = desk(rng, full_w, full_h)
        shade = cv2.GaussianBlur(np.roll(mask, (round(margin * 0.25), round(margin * 0.2)), axis=(0, 1)), (0, 0), margin * 0.25)
        ground *= (1 - 0.45 * shade)[:, :, None]
        out = ground * (1 - mask[:, :, None]) + sheet * mask[:, :, None]
        yy, xx = np.mgrid[0:full_h, 0:full_w].astype(float)
        turn = rng.uniform(0, 2 * math.pi)
        ramp = (xx * math.cos(turn) + yy * math.sin(turn))
        ramp = (ramp - ramp.min()) / (ramp.max() - ramp.min())
        out = out * (0.8 + 0.2 * ramp)[:, :, None] * np.array(rng.choice([(1.0, 0.98, 0.93), (0.97, 0.99, 1.0), (1.0, 1.0, 1.0)]))
        out += np.random.default_rng(rng.randrange(1 << 30)).normal(0, 2.5, out.shape)
        image = Image.fromarray(out.clip(0, 255).astype("uint8")).filter(ImageFilter.GaussianBlur(0.45))

        def warped(b):
            pts = cv2.perspectiveTransform(np.float32([[[b[0], b[1]], [b[0] + b[2], b[1]], [b[0] + b[2], b[1] + b[3]], [b[0], b[1] + b[3]]]]), m)[0]
            x0, y0, x1, y1 = pts[:, 0].min(), pts[:, 1].min(), pts[:, 0].max(), pts[:, 1].max()
            return [x0, y0, x1 - x0, y1 - y0]

        map_boxes(truth, warped)
    elif kind == "glare":
        yy, xx = np.mgrid[0:height, 0:width].astype(float)
        cx, cy, radius = width * rng.uniform(0.15, 0.85), height * rng.uniform(0.15, 0.85), max(width, height) * rng.uniform(0.18, 0.3)
        alpha = rng.uniform(0.45, 0.6) * np.exp(-(((xx - cx) / radius) ** 2 + ((yy - cy) / (radius * rng.uniform(0.6, 1.0))) ** 2) * 1.5)
        a = a * (1 - alpha[:, :, None]) + 255 * alpha[:, :, None]
        image = Image.fromarray(a.clip(0, 255).astype("uint8"))
    elif kind == "shadow":
        yy, xx = np.mgrid[0:height, 0:width].astype(float)
        turn = rng.uniform(0, 2 * math.pi)
        along = (xx - width / 2) * math.cos(turn) + (yy - height / 2) * math.sin(turn) - rng.uniform(-0.15, 0.15) * min(width, height)
        soft = rng.uniform(25, 60)
        dark = 1 / (1 + np.exp(-along / soft * 4))
        a = a * (1 - rng.uniform(0.28, 0.38) * dark)[:, :, None]
        image = Image.fromarray(a.clip(0, 255).astype("uint8"))
    elif kind == "fringe":
        # A screen shot enlarged by the display, its letters smoothed over the three colours of a dot.
        k = rng.choice([1.25, 1.5])
        wide = np.asarray(image.resize((round(width * k) * 3, round(height * k)), Image.BICUBIC)).astype(float)
        wide[:, :, 0] = np.roll(wide[:, :, 0], -1, axis=1)
        wide[:, :, 2] = np.roll(wide[:, :, 2], 1, axis=1)
        image = Image.fromarray(wide.reshape(wide.shape[0], -1, 3, 3).mean(axis=2).clip(0, 255).astype("uint8"))
        map_boxes(truth, lambda b: [v * k for v in b])
    elif kind == "border":
        thick = rng.randrange(10, 27)
        out = Image.new("RGB", (width + 2 * thick, height + 2 * thick), rng.choice(["#c62828", "#1565c0", "#2e7d32", "#f9a825", "#111111", "#6a1b9a", "#ef6c00"]))
        out.paste(image, (thick, thick))
        image = out
        map_boxes(truth, lambda b: [b[0] + thick, b[1] + thick, b[2], b[3]])
    elif kind == "titlebar":
        image = titled(image, truth, rng.choice(w.WINDOW_TITLES), rng, max(1.0, min(2.0, small / 14)))
    return image, suffix, more


def host(folder, name, picture):
    """The workbook that holds the picture."""
    import openpyxl
    from openpyxl.drawing.image import Image as Placed

    book = openpyxl.Workbook()
    sheet = book.active
    sheet["A1"] = name
    sheet.add_image(Placed(str(picture)), "B3")
    book.save(folder / "docs" / f"{name}.xlsx")


def finish(folder, name, image, truth, pool, small=14, suffix="png", frame=None):
    """Spoils the picture as its ID decides, and writes it, its record and
    the workbook that holds it."""
    rng = random.Random("holdout2/" + name + "/finish")
    image = image.convert("RGB")
    truth.setdefault("texts", [])
    if frame:
        image = titled(image, truth, frame, rng, max(1.0, min(2.0, small / 14)))
    kind = rng.choice(POOLS[pool])
    if kind == "titlebar" and frame:
        kind = "clean"
    more = {}
    if kind != "clean":
        image, suffix, more = spoil(image, truth, kind, rng, small)
        if kind in RECOLOURING:
            for shape in truth.get("shapes", []):
                shape.pop("fill", None)
    if suffix == "jpg" and not more:
        more = {"quality": 88}
    path = folder / "images" / f"{name}.{suffix}"
    for other in ("png", "jpg"):
        (folder / "images" / f"{name}.{other}").unlink(missing_ok=True)
    image.save(path, **more)
    truth.update(id=name, source="picture", file=path.name, size=list(image.size), degrade=kind, boxes=True)
    (folder / "truth" / f"{name}.json").write_text(json.dumps(truth, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    host(folder, name, path)


# ---------------------------------------------------------------------------
# Graphs laid out by networkx
# ---------------------------------------------------------------------------

NX_FONTS = ["meiryo.ttc", "YuGothM.ttc", "BIZ-UDGothicR.ttc", "HGRSMP.TTF", "UDDigiKyokashoN-R.ttc"]
NX_FILLS = ["#ffe0b2", "#c8e6c9", "#bbdefb", "#f8bbd0", "#fff59d", "#d1c4e9", "#b2ebf2", "#cfd8dc"]
NX_SOLID = ["#00695c", "#283593", "#ad1457", "#4e342e", "#37474f", "#6a1b9a"]


def nx_diagram(rng, name, folder, template, again=0):
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    import networkx as nx
    from matplotlib.font_manager import FontProperties
    from matplotlib.patches import Ellipse, FancyArrowPatch, FancyBboxPatch, Rectangle

    size = rng.choice([15, 16, 18])
    labels = {}
    if template == "layered":
        field = rng.choice(list(w.FLOWS))
        layers = [rng.randrange(1, 4) for _ in range(rng.randrange(3, 5))]
        names = rng.sample(w.FLOWS[field], sum(layers))
        g = nx.DiGraph()
        rows, at = [], 0
        for n, count in enumerate(layers):
            rows.append(list(range(at, at + count)))
            at += count
        for upper, lower in zip(rows, rows[1:]):
            for a in upper:
                g.add_edge(a, rng.choice(lower))
            for b in lower:
                if not any(v == b for _, v in g.edges):
                    g.add_edge(rng.choice(upper), b)
        upright = rng.random() < 0.5
        pos = {}
        for n, row in enumerate(rows):
            for k, node in enumerate(row):
                across, along = (k - (len(row) - 1) / 2), n
                pos[node] = (across, along) if upright else (along, across)
        arrow = "to"
    elif template == "ring":
        states = rng.choice(w.STATES)
        names = states[: rng.randrange(3, len(states) + 1)]
        latin = ord(names[0][0]) < 128
        events = [e for e in w.STATE_EVENTS if (ord(e[0]) < 128) == latin]
        g = nx.DiGraph()
        count = len(names)
        for n in range(count):
            g.add_edge(n, (n + 1) % count)
        if count >= 4 and rng.random() < 0.6:
            a = rng.randrange(count)
            g.add_edge((a + 1) % count, a)
        if rng.random() < 0.7:
            loop = rng.randrange(count)
            g.add_edge(loop, loop)
        for edge in g.edges:
            if rng.random() < 0.6:
                labels[edge] = rng.choice(events)
        start = rng.uniform(0, 2 * math.pi)
        pos = {n: (math.cos(start + 2 * math.pi * n / count), math.sin(start + 2 * math.pi * n / count) * 0.75) for n in range(count)}
        arrow = "to"
    else:
        field = rng.choice(list(w.FLOWS))
        count = rng.randrange(5, 9)
        names = rng.sample(w.FLOWS[field], count)
        g = nx.Graph()
        g.add_node(0)
        for n in range(1, count):
            g.add_edge(n, rng.randrange(0, n))
        pos = nx.kamada_kawai_layout(g)
        pos = {n: (float(x), float(y)) for n, (x, y) in pos.items()}
        arrow = "none"
    wide = lambda text: sum(size * (1.0 if ord(ch) > 255 else 0.6) for ch in text)
    geometry = {n: rng.choice(["roundRect", "roundRect", "rect", "ellipse"]) for n in g.nodes}
    one = rng.choice([None, None, "roundRect", "rect", "ellipse"])
    if one:
        geometry = {n: one for n in g.nodes}
    dims = {n: (wide(names[n]) + (56 if geometry[n] == "ellipse" else 34), rng.choice([46, 50]) + (10 if geometry[n] == "ellipse" else 0)) for n in g.nodes}
    # The layout is spread until no two boxes come near each other.
    xs, ys = [p[0] for p in pos.values()], [p[1] for p in pos.values()]
    span_x, span_y = (max(xs) - min(xs)) or 1, (max(ys) - min(ys)) or 1
    unit = 150.0
    while True:
        place = {n: ((pos[n][0] - min(xs)) / span_x * unit * (span_x if template == "layered" else 2.2), (pos[n][1] - min(ys)) / span_y * unit * (span_y if template == "layered" else 1.6)) for n in g.nodes}
        clash = any(abs(place[a][0] - place[b][0]) < (dims[a][0] + dims[b][0]) / 2 + 46 and abs(place[a][1] - place[b][1]) < (dims[a][1] + dims[b][1]) / 2 + 46 for a in g.nodes for b in g.nodes if a < b)
        if not clash:
            break
        unit *= 1.12
    # Each line bends so that it runs through no box but those it joins.
    def control(start, end, rad):
        # matplotlib bends a curve about a point beside the middle of its chord (the y axis runs down here)
        return (start[0] + end[0]) / 2 - rad * (end[1] - start[1]), (start[1] + end[1]) / 2 + rad * (end[0] - start[0])

    def clear(a, b, rad):
        start, end = place[a], place[b]
        cx, cy = control(start, end, rad)
        for k in range(1, 40):
            t = k / 40
            x = (1 - t) ** 2 * start[0] + 2 * t * (1 - t) * cx + t * t * end[0]
            y = (1 - t) ** 2 * start[1] + 2 * t * (1 - t) * cy + t * t * end[1]
            for n in g.nodes:
                if n not in (a, b) and abs(x - place[n][0]) < dims[n][0] / 2 + 12 and abs(y - place[n][1]) < dims[n][1] / 2 + 12:
                    return False
        return True

    first = rng.choice([0.0, 0.18, 0.25, -0.2]) if template != "ring" else 0.22
    bends = {}
    for a, b in g.edges:
        if a == b:
            continue
        both = arrow == "to" and g.has_edge(b, a)
        options = [0.3, 0.42, 0.2] if both else [first] + [r for r in (0.0, 0.18, -0.18, 0.3, -0.3, 0.45, -0.45) if r != first]
        bends[(a, b)] = next((r for r in options if clear(a, b, r)), None if again < 40 else options[0])
    if again < 40 and any(r is None for r in bends.values()):
        # No way past a box for one of the lines: the graph is drawn anew from other numbers.
        return nx_diagram(random.Random(f"holdout2/{name}/again{again}"), name, folder, template, again + 1)
    margin = 70 if any(a == b for a, b in g.edges) else 34
    left = min(place[n][0] - dims[n][0] / 2 for n in g.nodes) - margin
    top = min(place[n][1] - dims[n][1] / 2 for n in g.nodes) - margin
    place = {n: (x - left, y - top) for n, (x, y) in place.items()}
    width = max(place[n][0] + dims[n][0] / 2 for n in g.nodes) + margin
    height = max(place[n][1] + dims[n][1] / 2 for n in g.nodes) + margin
    zoom = rng.choice([1, 1, 1.25, 1.5])
    ground = rng.choice(["#ffffff", "#ffffff", "#fafafa", "#f4f1e8"])
    look = rng.choice(["pastel", "pastel", "outline", "solid"])
    ink = rng.choice(["#222222", "#37474f", "#1a237e", "#4e342e"])
    face = FontProperties(fname=FONT_DIR + rng.choice(NX_FONTS), size=size * 0.75)
    fig = plt.figure(figsize=(width / 100, height / 100), dpi=100 * zoom, facecolor=ground)
    ax = fig.add_axes([0, 0, 1, 1])
    ax.set_xlim(0, width)
    ax.set_ylim(height, 0)
    ax.axis("off")
    weight = rng.choice([1.2, 1.6, 2.0])
    patches, shapes, texts = {}, [], []
    for n in g.nodes:
        (x, y), (bw, bh) = place[n], dims[n]
        fill = rng.choice(NX_FILLS) if look == "pastel" else rng.choice(NX_SOLID) if look == "solid" else None
        style = {"facecolor": fill or ground, "edgecolor": ink, "linewidth": weight, "zorder": 3}
        if geometry[n] == "ellipse":
            patch = Ellipse((x, y), bw, bh, **style)
        elif geometry[n] == "rect":
            patch = Rectangle((x - bw / 2, y - bh / 2), bw, bh, **style)
        else:
            r = 9
            patch = FancyBboxPatch((x - bw / 2 + r, y - bh / 2 + r), bw - 2 * r, bh - 2 * r, boxstyle=f"round,pad={r}", **style)
        ax.add_patch(patch)
        patches[n] = patch
        ax.text(x, y, names[n], ha="center", va="center", fontproperties=face, color="#ffffff" if look == "solid" else "#111111", zorder=4)
        item = {"geometry": geometry[n], "text": names[n], "box": [round((x - bw / 2) * zoom), round((y - bh / 2) * zoom), round(bw * zoom), round(bh * zoom)]}
        if fill:
            item["fill"] = fill.lstrip("#").upper()
        shapes.append(item)
        texts.append({"text": names[n], "role": "shape", "box": list(item["box"])})
    connectors = []
    for a, b in g.edges:
        both = arrow == "to" and g.has_edge(b, a) and a != b
        style = {"arrowstyle": "-|>" if arrow == "to" else "-", "mutation_scale": 17, "linewidth": weight, "color": ink, "zorder": 2}
        if a == b:
            (x, y), (bw, bh) = place[a], dims[a]
            # A loop on the side of the box that looks away from the other boxes.
            away_x, away_y = x - sum(p[0] for p in place.values()) / len(place), y - sum(p[1] for p in place.values()) / len(place)
            if abs(away_y) * 1.3 >= abs(away_x):
                d, side = bw * 0.22, (-1 if away_y < 0 else 1)
                start, end = (x - side * -d, y + side * bh / 2), (x + side * -d, y + side * bh / 2)
            else:
                d, side = bh * 0.28, (-1 if away_x < 0 else 1)
                start, end = (x + side * bw / 2, y - side * d), (x + side * bw / 2, y + side * d)
            rad = -44 / d
            ax.add_patch(FancyArrowPatch(start, end, connectionstyle=f"arc3,rad={rad}", shrinkA=1, shrinkB=1, **style))
        else:
            start, end, rad = place[a], place[b], bends[(a, b)]
            ax.add_patch(FancyArrowPatch(start, end, patchA=patches[a], patchB=patches[b], connectionstyle=f"arc3,rad={rad}", shrinkA=1, shrinkB=2, **style))
        item = {"from": names[a], "to": names[b], "arrow": arrow}
        if (a, b) in labels:
            cx, cy = control(start, end, rad)
            mx, my = 0.25 * start[0] + 0.5 * cx + 0.25 * end[0], 0.25 * start[1] + 0.5 * cy + 0.25 * end[1]
            ax.text(mx, my, labels[(a, b)], ha="center", va="center", fontproperties=face, color=ink, zorder=5, bbox={"facecolor": ground, "edgecolor": "none", "pad": 1.5})
            item["text"] = labels[(a, b)]
            texts.append({"text": labels[(a, b)], "role": "connector"})
        connectors.append(item)
    fig.canvas.draw()
    image = Image.fromarray(np.asarray(fig.canvas.buffer_rgba())).convert("RGB")
    plt.close(fig)
    features = {"template": "nx-" + template, "maker": "nx", "look": look, "scale": zoom, "self_loop": any(a == b for a, b in g.edges)}
    finish(folder, name, image, {"category": "diagram", "kind": ["diagram"], "shapes": shapes, "connectors": connectors, "texts": texts, "features": features}, "diagram", small=size * zoom)


# ---------------------------------------------------------------------------
# Photographs, renderings, graphics and blank pictures
# ---------------------------------------------------------------------------


def sample(file):
    import matplotlib

    return Path(matplotlib.__file__).parent / "mpl-data" / "sample_data" / file


def smooth_noise(noise, width, height, grain):
    small = noise.normal(0, 1, (max(2, height // grain), max(2, width // grain)))
    return np.asarray(Image.fromarray(small.astype("float32"), "F").resize((width, height), Image.BICUBIC), dtype=float)


def art_photo(rng, name, folder, n):
    form = ["portrait", "scene", "relief", "mri", "scene", "portrait", "relief", "scene", "portrait", "mri"][(n - 1) % 10]
    kinds = ["photo", "other"]
    noise = np.random.default_rng(rng.randrange(1 << 30))
    if form == "portrait":
        # A photograph that comes with matplotlib.
        kinds = ["photo"]
        source = Image.open(sample("grace_hopper.jpg")).convert("RGB")
        width = round(source.width * rng.uniform(0.55, 1.0))
        height = round(min(source.height, width * rng.choice([1.0, 1.25, 0.8])))
        x, y = rng.randrange(0, source.width - width + 1), rng.randrange(0, max(1, (source.height - height) // 2) + 1)
        image = source.crop((x, y, x + width, y + height))
        out = rng.choice([300, 380, 460])
        image = image.resize((out, round(out * height / width)), Image.LANCZOS)
        if rng.random() < 0.3:
            image = image.convert("L").convert("RGB")
    elif form == "mri":
        with gzip.open(sample("s1045.ima.gz")) as held:
            scan = np.frombuffer(held.read(), np.uint16).reshape((256, 256)).astype(float)
        scan = (scan / scan.max() * 255).clip(0, 255).astype("uint8")
        image = Image.fromarray(scan).convert("RGB").resize((rng.choice([320, 384, 448]),) * 2, Image.LANCZOS)
    elif form == "relief":
        # The heights of a land lit from one side, as seen from the air.
        from matplotlib import cm
        from matplotlib.colors import LightSource

        dem = np.load(sample("jacksboro_fault_dem.npz"))["elevation"].astype(float)
        rows, cols = dem.shape
        h, wd = rng.randrange(180, rows), rng.randrange(220, cols)
        y, x = rng.randrange(0, rows - h + 1), rng.randrange(0, cols - wd + 1)
        part = dem[y : y + h, x : x + wd]
        shaded = LightSource(azdeg=rng.choice([315, 45, 135]), altdeg=rng.choice([35, 45, 60])).shade(part, cmap=rng.choice([cm.gist_earth, cm.terrain, cm.copper, cm.gray]), vert_exag=rng.choice([2, 4, 8]), blend_mode="soft")
        image = Image.fromarray((shaded[:, :, :3] * 255).astype("uint8")).resize((round(wd * 1.6), round(h * 1.6)), Image.BICUBIC)
    else:
        # A sky, a sun, ranges of hills one behind the other, and haze.
        width, height = rng.choice([(480, 320), (560, 360), (420, 420), (640, 360)])
        top, low = rng.choice([((38, 70, 140), (240, 170, 120)), ((90, 150, 220), (225, 235, 245)), ((20, 24, 60), (120, 80, 130)), ((250, 150, 80), (255, 225, 170))])
        ramp = np.linspace(0, 1, height)[:, None, None]
        a = np.array(top)[None, None, :] * (1 - ramp) + np.array(low)[None, None, :] * ramp
        a = np.repeat(a, width, axis=1)
        yy, xx = np.mgrid[0:height, 0:width].astype(float)
        sx, sy = width * rng.uniform(0.2, 0.8), height * rng.uniform(0.2, 0.5)
        glow = np.exp(-((xx - sx) ** 2 + (yy - sy) ** 2) / (2 * (height * 0.09) ** 2))
        a += glow[:, :, None] * np.array([120, 110, 70])
        a += (smooth_noise(noise, width, height, 40) * 14)[:, :, None]
        horizon = height * rng.uniform(0.45, 0.6)
        ranges = rng.randrange(3, 6)
        for k in range(ranges):
            ridge = horizon + k * (height - horizon) / ranges * 0.8 + smooth_noise(noise, width, 2, max(8, 70 - 12 * k))[0] * (26 - 3 * k) + smooth_noise(noise, width, 2, 6)[0] * 3
            tone = np.array(rng.choice([(60, 90, 80), (70, 80, 110), (90, 70, 60)])) * (1.1 - 0.75 * (k + 1) / ranges) + np.array(low) * 0.35 * (1 - (k + 1) / ranges)
            under = yy > ridge[None, :]
            a[under] = tone + (smooth_noise(noise, width, height, 4)[under] * 5)[:, None]
        a += noise.normal(0, 3, a.shape)
        image = Image.fromarray(a.clip(0, 255).astype("uint8")).filter(ImageFilter.GaussianBlur(0.7))
    finish(folder, name, image, {"category": "photo", "kind": kinds, "features": {"form": form, "maker": "art"}}, "clean", suffix=rng.choice(["jpg", "jpg", "png"]))


def boxed(draw, at, text, face, fill, anchor="lt"):
    box = draw.textbbox(at, text, font=face, anchor=anchor)
    draw.text(at, text, font=face, fill=fill, anchor=anchor)
    return [round(box[0]), round(box[1]), round(box[2] - box[0]), round(box[3] - box[1])]


def art_graphic(rng, name, folder, n):
    form = ["icons", "map", "gradient", "matrix", "texture", "scribble", "sign", "map", "icons", "texture"][(n - 1) % 10]
    texts, kinds = [], ["other"]
    if form == "icons":
        # A sheet of flat signs, one a square.
        unit, gap = rng.choice([56, 72]), rng.choice([20, 28])
        cols, rows = rng.choice([(4, 2), (5, 2), (4, 3), (6, 2)])
        ground = rng.choice(["#ffffff", "#f4f6f8", "#263238"])
        image = Image.new("RGB", (cols * unit + (cols + 1) * gap, rows * unit + (rows + 1) * gap), ground)
        draw = ImageDraw.Draw(image)
        tones = ["#00897b", "#e53935", "#3949ab", "#fb8c00", "#8e24aa", "#43a047", "#546e7a", "#d81b60"]
        for k in range(cols * rows):
            x, y, tone, u = gap + (k % cols) * (unit + gap), gap + (k // cols) * (unit + gap), rng.choice(tones), unit
            sign = rng.randrange(8)
            if sign == 0:  # a house
                draw.polygon([(x, y + u * 0.5), (x + u / 2, y), (x + u, y + u * 0.5)], fill=tone)
                draw.rectangle((x + u * 0.15, y + u * 0.5, x + u * 0.85, y + u), fill=tone)
                draw.rectangle((x + u * 0.42, y + u * 0.68, x + u * 0.58, y + u), fill=ground)
            elif sign == 1:  # a leaf
                draw.pieslice((x, y, x + u, y + u), 180, 270, fill=tone)
                draw.pieslice((x, y, x + u, y + u), 0, 90, fill=tone)
            elif sign == 2:  # a cup
                draw.rounded_rectangle((x + u * 0.15, y + u * 0.3, x + u * 0.7, y + u * 0.9), u // 8, fill=tone)
                draw.arc((x + u * 0.55, y + u * 0.4, x + u * 0.95, y + u * 0.75), -90, 90, fill=tone, width=max(3, u // 10))
            elif sign == 3:  # a clock
                draw.ellipse((x, y, x + u, y + u), fill=tone)
                draw.line((x + u / 2, y + u / 2, x + u / 2, y + u * 0.2), fill=ground, width=max(3, u // 12))
                draw.line((x + u / 2, y + u / 2, x + u * 0.72, y + u * 0.58), fill=ground, width=max(3, u // 12))
            elif sign == 4:  # a pin
                draw.ellipse((x + u * 0.2, y, x + u * 0.8, y + u * 0.6), fill=tone)
                draw.polygon([(x + u * 0.25, y + u * 0.42), (x + u * 0.75, y + u * 0.42), (x + u / 2, y + u)], fill=tone)
                draw.ellipse((x + u * 0.4, y + u * 0.2, x + u * 0.6, y + u * 0.4), fill=ground)
            elif sign == 5:  # bars
                for b, tall in enumerate((0.45, 0.8, 0.6)):
                    draw.rectangle((x + u * (0.08 + 0.32 * b), y + u * (1 - tall), x + u * (0.3 + 0.32 * b), y + u), fill=tone)
            elif sign == 6:  # a heart of two rounds and a wedge
                draw.ellipse((x, y + u * 0.1, x + u * 0.55, y + u * 0.6), fill=tone)
                draw.ellipse((x + u * 0.45, y + u * 0.1, x + u, y + u * 0.6), fill=tone)
                draw.polygon([(x + u * 0.04, y + u * 0.45), (x + u * 0.96, y + u * 0.45), (x + u / 2, y + u * 0.98)], fill=tone)
            else:  # a gear-like ring
                draw.ellipse((x, y, x + u, y + u), outline=tone, width=max(6, u // 5))
                draw.rectangle((x + u * 0.44, y - 2, x + u * 0.56, y + u + 2), fill=tone)
                draw.rectangle((x - 2, y + u * 0.44, x + u + 2, y + u * 0.56), fill=tone)
                draw.ellipse((x + u * 0.3, y + u * 0.3, x + u * 0.7, y + u * 0.7), fill=ground)
    elif form == "map":
        # A plan of streets: blocks, a river, a park, pins, and the names of a few places.
        kinds = ["other", "text"]
        width, height = rng.choice([(560, 380), (640, 420), (480, 480)])
        image = Image.new("RGB", (width, height), "#f2efe9")
        draw = ImageDraw.Draw(image)
        for _ in range(rng.randrange(2, 4)):
            x, y = rng.randrange(0, width - 140), rng.randrange(0, height - 110)
            draw.rounded_rectangle((x, y, x + rng.randrange(90, 180), y + rng.randrange(70, 130)), 12, fill="#cfe8c0")
        bend = [(-20, height * rng.uniform(0.2, 0.8))] + [(width * k / 4 + rng.uniform(-20, 20), height * rng.uniform(0.2, 0.8)) for k in range(1, 4)] + [(width + 20, height * rng.uniform(0.2, 0.8))]
        draw.line(bend, fill="#a9d3f0", width=rng.randrange(18, 34), joint="curve")
        for x in sorted(rng.sample(range(40, width - 30, 20), rng.randrange(4, 7))):
            tilt = rng.uniform(-30, 30)
            draw.line((x, -5, x + tilt, height + 5), fill="#ffffff", width=rng.choice([6, 8, 12]))
        for y in sorted(rng.sample(range(40, height - 30, 20), rng.randrange(3, 6))):
            tilt = rng.uniform(-24, 24)
            draw.line((-5, y, width + 5, y + tilt), fill="#ffffff" if rng.random() < 0.75 else "#ffd27a", width=rng.choice([6, 8, 14]))
        face = font("meiryo.ttc", rng.choice([15, 16, 18]))
        spots = rng.sample([(0.22, 0.24), (0.7, 0.2), (0.3, 0.72), (0.74, 0.7), (0.5, 0.46)], rng.randrange(2, 5))
        for (fx, fy), place in zip(spots, rng.sample(w.SHOPS + ["市民体育館", "中央図書館", "道の駅", "漁港"], len(spots))):
            x, y = width * fx, height * fy
            draw.ellipse((x - 9, y - 22, x + 9, y - 4), fill="#e53935")
            draw.polygon([(x - 7, y - 9), (x + 7, y - 9), (x, y + 4)], fill="#e53935")
            draw.ellipse((x - 3, y - 16, x + 3, y - 10), fill="#ffffff")
            # The name on a white ground, so that the streets do not run through its letters.
            box = draw.textbbox((x, y + 8), place, font=face, anchor="mt")
            draw.rectangle((box[0] - 3, box[1] - 2, box[2] + 3, box[3] + 2), fill="#ffffff")
            texts.append({"text": place, "role": "label", "box": boxed(draw, (x, y + 8), place, face, "#333333", "mt")})
    elif form == "gradient":
        kinds = ["other", "photo", "blank"]
        width, height = rng.choice([(480, 300), (400, 400), (600, 240)])
        yy, xx = np.mgrid[0:height, 0:width].astype(float)
        a = np.zeros((height, width, 3))
        for _ in range(rng.randrange(2, 5)):
            cx, cy, radius = rng.uniform(0, width), rng.uniform(0, height), rng.uniform(0.4, 0.9) * max(width, height)
            tone = np.array(rng.choice([(255, 94, 98), (255, 195, 113), (72, 198, 239), (111, 134, 214), (150, 230, 161), (212, 252, 121), (161, 140, 209)]))
            a += np.exp(-((xx - cx) ** 2 + (yy - cy) ** 2) / (2 * (radius * 0.6) ** 2))[:, :, None] * tone
        a = a / a.max() * 255
        image = Image.fromarray(a.clip(0, 255).astype("uint8"))
    elif form == "matrix":
        # A code of dots in a square, with an edge of one tone on two sides.
        cells, unit = rng.choice([16, 20, 24]), rng.choice([8, 10, 12])
        bits = np.array([[rng.random() < 0.5 for _ in range(cells)] for _ in range(cells)])
        bits[:, 0] = True
        bits[-1, :] = True
        bits[0, :] = [c % 2 == 0 for c in range(cells)]
        bits[:, -1] = [r % 2 == 1 for r in range(cells)]
        quiet = 3 * unit
        image = Image.new("RGB", (cells * unit + 2 * quiet,) * 2, "white")
        draw = ImageDraw.Draw(image)
        for r in range(cells):
            for c in range(cells):
                if bits[r, c]:
                    draw.rectangle((quiet + c * unit, quiet + r * unit, quiet + (c + 1) * unit - 1, quiet + (r + 1) * unit - 1), fill="black")
    elif form == "texture":
        kinds = ["other", "photo"]
        width, height = rng.choice([(420, 300), (360, 360), (520, 280)])
        a, b = rng.choice([("#f5e9d4", "#c9a66b"), ("#263238", "#37474f"), ("#e3f2fd", "#90caf9"), ("#fce4ec", "#f06292"), ("#f1f8e9", "#9ccc65")])
        image = Image.new("RGB", (width, height), a)
        draw = ImageDraw.Draw(image)
        step = rng.choice([18, 24, 32])
        kind = rng.choice(["dots", "stripes", "checks", "weave"])
        for y in range(-step, height + step, step):
            for x in range(-step, width + step, step):
                if kind == "dots":
                    off = step // 2 if (y // step) % 2 else 0
                    draw.ellipse((x + off, y, x + off + step * 0.45, y + step * 0.45), fill=b)
                elif kind == "stripes":
                    draw.line((x, y + step, x + step, y), fill=b, width=step // 4)
                elif kind == "checks":
                    if (x // step + y // step) % 2:
                        draw.rectangle((x, y, x + step - 1, y + step - 1), fill=b)
                else:
                    if (x // step + y // step) % 2:
                        draw.rectangle((x + 2, y + step * 0.3, x + step - 2, y + step * 0.7), fill=b)
                    else:
                        draw.rectangle((x + step * 0.3, y + 2, x + step * 0.7, y + step - 2), fill=b)
    elif form == "scribble":
        # The line of a pen, as of a name signed.
        width, height = rng.choice([(420, 180), (360, 160), (500, 200)])
        big = Image.new("RGB", (width * 3, height * 3), rng.choice(["#ffffff", "#fbf8ee"]))
        draw = ImageDraw.Draw(big)
        x, y, points = width * 0.3, height * 1.5, []
        for k in range(rng.randrange(60, 110)):
            x += rng.uniform(8, 30)
            y = height * 1.5 + math.sin(k * rng.uniform(0.8, 1.4)) * height * rng.uniform(0.3, 0.9) + rng.uniform(-20, 20)
            points.append((min(x, width * 2.8), max(20, min(height * 3 - 20, y))))
        draw.line(points, fill=rng.choice(["#101070", "#111111", "#20407a"]), width=rng.choice([6, 8]), joint="curve")
        draw.line((width * 0.25, height * 2.5, width * 2.8, height * 2.42), fill="#888888", width=3)
        image = big.resize((width, height), Image.LANCZOS)
    else:
        # A round sign with a bar across it.
        size = rng.choice([200, 240, 280])
        image = Image.new("RGB", (size + 40, size + 40), "white")
        draw = ImageDraw.Draw(image)
        tone = rng.choice(["#d32f2f", "#1565c0", "#2e7d32", "#f9a825"])
        draw.ellipse((20, 20, 20 + size, 20 + size), outline=tone, width=size // 9)
        c = 20 + size / 2
        if rng.random() < 0.5:
            draw.line((c - size * 0.3, c - size * 0.3, c + size * 0.3, c + size * 0.3), fill=tone, width=size // 9)
            draw.rectangle((c - size * 0.2, c - size * 0.05, c + size * 0.2, c + size * 0.05), fill="#424242")
        else:
            draw.polygon([(c, c - size * 0.28), (c + size * 0.26, c + size * 0.05), (c + size * 0.1, c + size * 0.05), (c + size * 0.1, c + size * 0.28), (c - size * 0.1, c + size * 0.28), (c - size * 0.1, c + size * 0.05), (c - size * 0.26, c + size * 0.05)], fill=tone)
    finish(folder, name, image, {"category": "graphic", "kind": kinds, "texts": texts, "features": {"form": form, "maker": "art"}}, "clean", small=15)


def art_blank(rng, name, folder, n):
    form = ["white", "paper", "tone", "grey"][(n - 1) % 4]
    width, height = rng.choice([(320, 200), (400, 300), (240, 240), (520, 160)])
    if form == "white":
        image = Image.new("RGB", (width, height), "white")
    elif form == "paper":
        grain = np.random.default_rng(rng.randrange(1 << 30)).normal(0, 1.2, (height, width, 1))
        image = Image.fromarray((np.array(rng.choice([(252, 250, 244), (248, 248, 248)]))[None, None, :] + grain).clip(0, 255).astype("uint8"))
    elif form == "tone":
        image = Image.new("RGB", (width, height), rng.choice(["#dfeaf6", "#f6ead9", "#e6f2e1", "#2b3440"]))
    else:
        image = Image.new("RGB", (width, height), rng.choice(["#eeeeee", "#d9d9d9"]))
    finish(folder, name, image, {"category": "blank", "kind": ["blank"], "features": {"form": form, "maker": "art"}}, "clean")


# ---------------------------------------------------------------------------
# Widgets of Qt
# ---------------------------------------------------------------------------


def run_qt(folder, names, pydeps):
    """Has holdout2_qt.py draw the widgets, one process for each scale of the display."""
    build = folder / "build" / "qt"
    build.mkdir(parents=True, exist_ok=True)
    by_scale = {}
    for name in names:
        scale = random.Random("holdout2/" + name + "/scale").choice([1, 1, 1.25, 1.5])
        by_scale.setdefault(scale, []).append(name)
    made = 0
    for scale, group in sorted(by_scale.items()):
        listing = build / f"jobs-{scale}.json"
        listing.write_text(json.dumps(group), encoding="utf-8")
        env = {**os.environ, "QT_SCALE_FACTOR": str(scale), "QT_ENABLE_HIGHDPI_SCALING": "0", "QT_FONT_DPI": "96"}
        if pydeps:
            env["HOLDOUT2_PYDEPS"] = str(pydeps)
        done = subprocess.run([sys.executable, str(Path(__file__).parent / "holdout2_qt.py"), str(listing), str(build)], capture_output=True, text=True, encoding="utf-8", errors="replace", env=env)
        if done.returncode or done.stdout.strip():
            print(done.stdout[-3000:], done.stderr[-3000:])
        for name in group:
            shot, record = build / f"{name}.png", build / f"{name}.json"
            if not shot.exists() or not record.exists():
                print("not made:", name)
                continue
            truth = json.loads(record.read_text(encoding="utf-8"))
            pool, small, frame = truth.pop("pool"), truth.pop("small"), truth.pop("frame", None)
            finish(folder, name, Image.open(shot), truth, pool, small=small, frame=frame)
            made += 1
    return made


# ---------------------------------------------------------------------------

PLAN = [
    ("qt-screen", 32), ("qt-table", 20), ("qt-marks", 12), ("qt-text", 8),
    ("chrome-table", 30), ("chrome-text", 32), ("chrome-emphasis", 18), ("chrome-marks", 14),
    ("mermaid-diagram-flow", 18), ("mermaid-diagram-state", 8), ("rough-diagram-flow", 7), ("rough-diagram-mind", 7),
    ("nx-diagram-layered", 4), ("nx-diagram-ring", 4), ("nx-diagram-web", 4),
    ("chartjs-chart-bar", 4), ("chartjs-chart-grouped", 4), ("chartjs-chart-hbar", 4), ("chartjs-chart-stacked", 3), ("chartjs-chart-stacked100", 2), ("chartjs-chart-line", 4), ("chartjs-chart-combo", 3),
    ("echarts-chart-bar", 4), ("echarts-chart-grouped", 3), ("echarts-chart-hbar", 4), ("echarts-chart-stacked", 4), ("echarts-chart-line", 3), ("echarts-chart-many", 2), ("echarts-chart-combo", 4),
    ("echarts-graphic", 14), ("art-photo", 10), ("art-graphic", 10), ("art-blank", 4),
]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--only", help="make only the pictures whose ID begins so")
    parser.add_argument("--scale", type=float, default=1.0, help="the share of the planned number of each kind to make")
    parser.add_argument("--node-modules", type=Path, default=os.environ.get("HOLDOUT2_NODE_MODULES"))
    parser.add_argument("--pydeps", type=Path, default=os.environ.get("HOLDOUT2_PYDEPS"))
    parser.add_argument("--chrome", type=Path, default=os.environ.get("HOLDOUT2_CHROME", CHROME))
    args = parser.parse_args()
    folder = args.out.resolve() / "pictures"
    for sub in ("images", "truth", "docs", "build"):
        (folder / sub).mkdir(parents=True, exist_ok=True)
    pages, qt, made = [], [], 0
    for prefix, count in PLAN:
        if args.only and not prefix.startswith(args.only):
            continue
        for n in range(1, max(1, round(count * args.scale)) + 1):
            name = f"{prefix}-{n:03}"
            rng = random.Random("holdout2/" + name)
            maker, _, rest = prefix.partition("-")
            form = prefix.rsplit("-", 1)[1]
            if maker == "qt":
                qt.append(name)
            elif prefix == "chrome-table":
                pages.append(hb.chrome_table(rng, name, n - 1))
            elif prefix == "chrome-text":
                pages.append(hb.chrome_text(rng, name, hb.TEXT_FORMS[(n - 1) % len(hb.TEXT_FORMS)]))
            elif prefix == "chrome-emphasis":
                pages.append(hb.chrome_emphasis(rng, name))
            elif prefix == "chrome-marks":
                pages.append(hb.chrome_marks(rng, name))
            elif prefix == "mermaid-diagram-flow":
                pages.append(hb.mermaid_flow(rng, name))
            elif prefix == "mermaid-diagram-state":
                pages.append(hb.mermaid_state(rng, name))
            elif maker == "rough":
                pages.append(hb.rough_diagram(rng, name, form))
            elif maker == "nx":
                nx_diagram(rng, name, folder, form)
                made += 1
            elif maker == "chartjs":
                pages.append(hb.chartjs_chart(rng, name, form))
            elif prefix == "echarts-graphic":
                pages.append(hb.echarts_graphic(rng, name, hb.GRAPHIC_FORMS[(n - 1) % len(hb.GRAPHIC_FORMS)]))
            elif maker == "echarts":
                pages.append(hb.echarts_chart(rng, name, form))
            elif prefix == "art-photo":
                art_photo(rng, name, folder, n)
                made += 1
            elif prefix == "art-graphic":
                art_graphic(rng, name, folder, n)
                made += 1
            elif prefix == "art-blank":
                art_blank(rng, name, folder, n)
                made += 1
    if pages:
        if not args.node_modules:
            parser.error("the pages of Chrome need --node-modules (or HOLDOUT2_NODE_MODULES)")
        for name, image, truth, pool, small in hb.run_pages(folder / "build" / "chrome", pages, args.node_modules.resolve(), args.chrome):
            finish(folder, name, image, truth, pool, small=small)
            made += 1
    if qt:
        made += run_qt(folder, qt, args.pydeps)
    print(f"{made} pictures in {folder}")


if __name__ == "__main__":
    main()
